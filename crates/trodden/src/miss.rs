//! Finds the places an agent went looking and found nothing, and where it
//! ended up instead.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions, shell};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::repo::Repo;
use crate::stop::stops;

/// How many tool calls after a miss may still count as the same search.
pub const WINDOW: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A path that is not there.
    Path,
    /// A search for files by name that matched nothing.
    #[serde(rename(serialize = "search"))]
    Name,
    /// A search for a text that matched nothing.
    Search,
    /// A command that could not work here; see [`crate::slip`].
    Command,
}

/// A file a walker opened after a miss.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub path: String,
    pub calls: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Miss {
    pub kind: Kind,
    pub wanted: String,
    /// The file that answers it by name.
    pub landing: Option<String>,
    /// Every file opened on the way, with the calls and bytes spent by then.
    pub visited: Vec<Stop>,
    /// The files its answer pointed to, in that order, when the answer came soon.
    pub cited: Vec<String>,
    /// Tool calls spent between the miss and the landing, the miss included.
    pub calls: usize,
    /// Tool output read on the way.
    pub bytes: usize,
    /// The call's own id and time: a resumed session repeats them.
    pub call: Option<(String, String)>,
}

static MISSING_PATH: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?m)^(?:\S+: )?(?:cat|ls|sed|head|tail|rg|grep|wc|bat|stat|nl|awk|find|less|diff|cp|mv|node|jq|tree): (?:cannot (?:access|open|stat) |can't read |can't open file )?['"‘]?([^\n:'"’]+)['"’]?(?: for reading)?: (?:IO error for operation on [^:]+: )?No such file or directory"#,
        r"(?m)\bcd:(?:\d+:)? no such file or directory: (\S+)",
        r"(?m)\bcd: ([^\n:]+): No such file or directory",
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).expect("a valid pattern"))
    .collect()
});

static CITED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w@.+\[\]()/-]*\w\.\w+").expect("a valid pattern"));

static NOT_FOUND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(does not exist|no such file|file not found|not found:|not found at|ENOENT|cannot find|path not found)").expect("a valid pattern")
});

static NOTHING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:<[^>]+>)?\s*(?:exit code:? 1|\(?no output\)?|\(?no content\)?|no (?:files|matches|results)(?: were)? found\.?|found 0 (?:files|matches|results).*|0 matches.*|\(.*completed with no output\))?\s*(?:</[^>]+>)?\s*$")
        .expect("a valid pattern")
});

/// Resolves `.` and `..` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// The folder a `cd` leads to, unless only the shell could have known.
pub fn folder(cwd: &Path, cd: Option<&str>) -> Option<PathBuf> {
    let Some(cd) = cd else { return Some(cwd.to_path_buf()) };
    if cd.contains(['$', '`', '*']) || cd == "-" {
        return None;
    }
    match cd.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            Some(PathBuf::from(std::env::var_os("HOME")?).join(rest.trim_start_matches('/')))
        }
        Some(_) => None,
        None => {
            let there = cwd.join(cd);
            // A hook runs after the call, when the shell may already be there.
            let arrived = cwd.ends_with(normalize(Path::new(cd))) && !there.exists();
            Some(if arrived { cwd.to_path_buf() } else { there })
        }
    }
}

/// `path` as seen from the repository root, when it lies inside it.
fn inside(repo: &Repo, cwd: &Path, path: &str) -> Option<String> {
    let path = path.trim().trim_end_matches('/');
    if path.is_empty() || path.starts_with('~') || path.contains(['$', '*', '{', '<']) || !is_tellable(path) {
        return None;
    }
    let absolute = normalize(&cwd.join(path));
    let relative = repo.relative(&absolute)?.to_string_lossy().into_owned();
    // Dependencies, build output and git internals are not the project's map.
    let noise = ["node_modules", "target", ".git", "dist", ".next", "build", ".venv", "__pycache__"];
    let ours = !relative.is_empty() && !Path::new(&relative).components().any(|part| noise.iter().any(|name| part.as_os_str() == *name));
    ours.then_some(relative)
}

/// The place a word of a command surely means: without its first wildcard and
/// what follows the last `/` before it.
fn place(cwd: &Path, word: &str) -> Option<PathBuf> {
    let fixed = word.find(['*', '?', '[', '{']).map_or(word, |end| &word[..word[..end].rfind('/').map_or(0, |at| at + 1)]);
    folder(cwd, Some(fixed)).map(|place| normalize(&place))
}

/// Whether a file pattern looks inside the repository. The shell also takes a
/// web address with a `?` for a pattern.
fn looks_inside(repo: &Repo, cwd: &Path, pattern: &str) -> bool {
    let address = pattern.contains("://") || pattern.split_once('?').is_some_and(|(_, query)| query.contains('='));
    !address && place(cwd, pattern).is_some_and(|place| repo.relative(&place).is_some())
}

/// A file pattern as seen from the repository root, when it starts at the
/// root of the disk.
fn shortened(repo: &Repo, pattern: &str) -> String {
    repo.relative(Path::new(pattern)).map_or_else(|| pattern.to_owned(), |path| path.to_string_lossy().into_owned())
}

/// Whether a name search leaves nothing open: a path, without wildcards.
fn exact(pattern: &str) -> bool {
    pattern.contains('/') && !pattern.contains(['*', '?', '[', '{'])
}

/// The words in a name: `useAuthToken.ts` and `auth-token` share two.
pub fn tokens(text: &str) -> BTreeSet<String> {
    const EMPTY: &[&str] = &[
        "src", "lib", "app", "index", "main", "mod", "test", "tests", "spec", "the", "and", "for", "ts", "tsx", "js", "jsx", "rs", "py", "go", "md",
        "json", "css", "file", "files", "function", "const", "class", "export", "import", "from", "return", "page", "components", "utils", "packages",
    ];
    let mut out = BTreeSet::new();
    let mut current = String::new();
    let mut upper = false;
    let mut keep = |word: &mut String| {
        let word = std::mem::take(word).to_lowercase();
        if word.len() > 2 && !EMPTY.contains(&word.as_str()) {
            out.insert(word.strip_suffix('s').filter(|stem| stem.len() > 3).unwrap_or(&word).to_owned());
        }
    };
    for c in text.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && !upper) {
            keep(&mut current);
        }
        if c.is_alphanumeric() {
            current.push(c);
        }
        upper = c.is_uppercase();
    }
    keep(&mut current);
    out
}

/// The folders a path goes through, and the name it ends in.
fn split(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches(['/', '*']);
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The part of a file's name that says something: `auth` of `auth.service.ts`.
/// The ending says nothing, many files share it.
pub fn telling(name: &str) -> &str {
    let name = name.strip_prefix('.').unwrap_or(name);
    let own = name.rsplit_once('.').map_or(name, |(own, _)| own);
    own.split('.').find(|part| !tokens(part).is_empty()).unwrap_or_default()
}

/// The name of a file up to its first dot, or up to the second for a hidden one.
pub fn stem(name: &str) -> String {
    name.strip_prefix('.').unwrap_or(name).split('.').next().unwrap_or_default().trim_matches('*').to_lowercase()
}

/// A file that many folders have, each its own.
pub fn everywhere(name: &str) -> bool {
    const STEMS: &[&str] = &["index", "main", "mod", "lib", "init", "__init__", "page", "layout", "route", "readme"];
    // With another ending these are names like any other.
    const NAMES: &[&str] = &[
        "package", "package.json", "package-lock.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", "yarn.lock", "bun.lock", "tsconfig.json", "cargo.toml",
        "cargo.lock", "pyproject.toml", "requirements.txt", "go.mod", "go.sum", "makefile", "dockerfile", "docker-compose.yml", "docker-compose.yaml",
        "compose.yml", "compose.yaml", "license", "license.md", "license.txt", "changelog.md", "contributing.md", "agents.md", "claude.md", "gemini.md",
        "skill.md", ".gitignore", ".gitattributes", ".dockerignore", ".editorconfig", ".npmrc", ".nvmrc", ".github", ".vscode", ".idea", ".husky",
        ".claude", ".codex", ".cursor", ".agents",
    ];
    let plain = name.replace('*', "").to_lowercase();
    let ending_only = plain.split('.').count() <= 2 || telling(name).is_empty();
    (STEMS.contains(&stem(name).as_str()) && ending_only) || NAMES.contains(&plain.as_str()) || plain.starts_with(".env")
}

/// A name nearly every project has, or none at all as in `*.yml`. What walkers
/// opened next says what they were after that day, not where this one is.
pub fn commonplace(kind: Kind, wanted: &str) -> bool {
    const FOLDERS: &[&str] = &[
        "src", "lib", "libs", "app", "apps", "packages", "source", "sources", "server", "client", "components", "utils", "test", "tests", "docs",
        "scripts", "examples", "public", "assets", "workflows",
    ];
    let (_, name) = split(wanted);
    kind != Kind::Search && (!stem(name).contains(char::is_alphanumeric) || everywhere(name) || FOLDERS.contains(&name))
}

/// The repository inside this folder that a guess is about, if it says so.
pub fn owner(repo: &Repo, kind: Kind, wanted: &str) -> String {
    if kind == Kind::Search { String::new() } else { repo.owner(wanted) }
}

/// How well a file answers what was wanted: 0 means not at all.
fn affinity(kind: Kind, wanted: &str, landing: &str) -> usize {
    let shared = |a: &str, b: &str| tokens(a).intersection(&tokens(b)).count();
    let ((folders, name), (others, other)) = (split(wanted), split(landing));
    let same_name = name.eq_ignore_ascii_case(other);
    let fits = if kind == Kind::Search {
        shared(wanted, landing) > 0
    } else if commonplace(kind, wanted) {
        // One README does not answer for another, unless the folders say that
        // both are about the same thing: the nearest one with a telling name.
        let mut near = folders.rsplit('/').take_while(|folder| !folder.contains('*'));
        let about = near.find(|folder| !commonplace(Kind::Path, folder) && !tokens(folder).is_empty());
        let deeper = !folders.is_empty() && landing.ends_with(&format!("/{wanted}"));
        same_name && (deeper || about.is_some_and(|about| shared(about, others) > 0))
    } else {
        same_name || shared(telling(name), landing) > 0
    };
    if fits { shared(wanted, landing) * 2 + usize::from(same_name) * 5 } else { 0 }
}

// A pattern this long without a word break is a key or a hash, not a question.
pub fn looks_secret(pattern: &str) -> bool {
    pattern.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| run.len() >= 24 && run.chars().any(|c| c.is_ascii_digit()))
}

/// Whether an answer may show this name. A line break or a backtick in it would
/// let whoever named the file write the rest of the answer.
pub fn is_tellable(name: &str) -> bool {
    !name.contains(|c: char| c.is_control() || matches!(c, '`' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

fn plain(pattern: &str) -> String {
    pattern.replace("\\b", "").replace("\\(", "(").replace("\\.", ".").trim_matches(['^', '$']).to_owned()
}

/// The pattern of a script that is one search in the repository and nothing else.
fn lone_search(script: &str, outside: impl Fn(&str) -> bool) -> Option<(Kind, String)> {
    let (commands, _) = shell::parse(script);
    let own: Vec<_> = commands.iter().filter(|command| !command.piped).collect();
    let [command] = own.as_slice() else { return None };
    let words = &command.words;
    let pattern = match words[0].as_str() {
        "rg" | "grep" | "ag" => {
            // `rg --files` and `-v` do not ask for a text.
            if words.iter().any(|word| word == "--files" || word == "-v") {
                return None;
            }
            let explicit = words.iter().position(|word| word == "-e").and_then(|at| words.get(at + 1));
            explicit.or_else(|| words[1..].iter().find(|word| !word.starts_with('-')))
        }
        "find" | "fd" => {
            words.iter().position(|word| matches!(word.as_str(), "-name" | "-iname" | "-path")).and_then(|at| words.get(at + 1))
        }
        _ => None,
    }?;
    // `2> /dev/null` is no place to search.
    let place = |at: usize| words[at] != *pattern && words[at].starts_with(['/', '~', '.']) && !words[at - 1].ends_with('>');
    if (1..words.len()).any(|at| place(at) && outside(&words[at])) {
        return None;
    }
    let by_name = matches!(words[0].as_str(), "find" | "fd");
    Some(if by_name { (Kind::Name, pattern.replace('*', "")) } else { (Kind::Search, pattern.clone()) })
}

/// What the call at `at` looked for and did not find.
pub fn missed(session: &Session, at: usize, repo: &Repo) -> Vec<(Kind, String)> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    found_missing(session, at, repo, name, input)
}

fn found_missing(session: &Session, at: usize, repo: &Repo, name: &str, input: &serde_json::Value) -> Vec<(Kind, String)> {
    let Some((text, error)) = session.result_of(at) else { return Vec::new() };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut out = Vec::new();
    let done = actions(name, input);
    let several = done.iter().filter(|action| matches!(action, Action::Read { .. })).count() > 1;
    for action in done {
        match action {
            Action::Read { path } => {
                // One answer for several files says which of them is not there.
                let named = || text.lines().any(|line| line.contains(&path) && NOT_FOUND.is_match(line));
                let alone = || text.len() < 2000 && (error || !text.contains('\n')) && NOT_FOUND.is_match(text);
                if if several { named() } else { alone() } {
                    out.extend(inside(repo, &cwd, &path).map(|path| (Kind::Path, path)));
                }
            }
            // Asking for one exact path by name is opening it, more politely.
            Action::Search { pattern, path, names: true } if exact(&pattern) => {
                let missed = inside(repo, &path.map_or_else(|| cwd.clone(), |path| cwd.join(path)), &pattern).filter(|wanted| !repo.join(wanted).exists());
                out.extend(missed.filter(|_| NOTHING.is_match(text) || NOT_FOUND.is_match(text)).map(|wanted| (Kind::Path, wanted)));
            }
            Action::Search { pattern, path, names } => {
                // A search inside a file that is not there misses the file.
                let target = path.as_deref().and_then(|path| inside(repo, &cwd, path)).filter(|path| !repo.join(path).exists());
                if let Some(target) = target.filter(|_| NOTHING.is_match(text) || NOT_FOUND.is_match(text)) {
                    out.push((Kind::Path, target));
                    continue;
                }
                let within = path.as_deref().map_or_else(|| cwd.clone(), |path| normalize(&cwd.join(path)));
                let scope = path.is_none_or(|path| inside(repo, &cwd, &path).is_some() || repo.checkouts().contains(&within));
                let ours = scope && repo.relative(&cwd).is_some() && (!names || looks_inside(repo, &within, &pattern));
                if ours && NOTHING.is_match(text) {
                    out.push(if names { (Kind::Name, shortened(repo, &plain(&pattern))) } else { (Kind::Search, plain(&pattern)) });
                }
            }
            Action::Shell { command } => {
                let (commands, _) = shell::parse(&command);
                let moved = commands.iter().rev().find_map(|command| command.cd.clone());
                let base = |path: &str| {
                    let own = commands.iter().find(|command| command.words.iter().any(|word| word == path)).and_then(|command| command.cd.clone());
                    folder(&cwd, own.as_deref().or(moved.as_deref()))
                };
                for pattern in MISSING_PATH.iter() {
                    for hit in pattern.captures_iter(text) {
                        // Only paths the agent typed; a program's own errors are not its guess.
                        let typed = command.contains(&hit[1]);
                        out.extend(typed.then(|| inside(repo, &base(&hit[1])?, &hit[1])).flatten().map(|path| (Kind::Path, path)));
                    }
                }
                let ours = |dir: PathBuf| repo.relative(&normalize(&dir)).is_some();
                if !base("").is_some_and(ours) {
                    continue;
                }
                for stop in stops(&command, text) {
                    // An unquoted `--include=*.ts` is a quoting slip, not a guess.
                    let slip = stop.pattern.starts_with('-') || stop.pattern.contains('$');
                    let dir = folder(&cwd, stop.cd.as_deref().or(moved.as_deref()));
                    if !slip && dir.is_some_and(|dir| looks_inside(repo, &dir, &stop.pattern)) {
                        out.push((Kind::Name, shortened(repo, &stop.pattern)));
                    }
                }
                if NOTHING.is_match(text) {
                    // What only the shell could know is taken to be in here.
                    let outside = |word: &str| base(word).and_then(|dir| place(&dir, word)).is_some_and(|place| repo.relative(&place).is_none());
                    out.extend(lone_search(&command, outside).map(|(kind, pattern)| (kind, plain(&pattern))));
                }
            }
            _ => {}
        }
    }
    out.retain(|(_, wanted)| wanted.len() > 2 && wanted.len() < 160 && !wanted.contains(char::is_control) && !looks_secret(wanted));
    out.sort();
    out.dedup();
    out
}

/// The repository a search looked in, when it was only one.
pub fn searched(session: &Session, at: usize, repo: &Repo) -> Option<PathBuf> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return None };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut places = Vec::new();
    for action in actions(name, input) {
        match action {
            Action::Search { path, .. } => places.push(path.map_or_else(|| cwd.clone(), |path| cwd.join(path))),
            Action::Shell { command } => {
                for command in shell::parse(&command).0 {
                    let Some(dir) = folder(&cwd, command.cd.as_deref()) else { continue };
                    let named: Vec<PathBuf> = command.words.iter().skip(1).filter_map(|word| place(&dir, word)).filter(|path| path != &dir && path.exists()).collect();
                    places.extend(if named.is_empty() { vec![dir] } else { named });
                }
            }
            _ => {}
        }
    }
    // Seen from a file inside it, a folder counts as its own repository.
    let owners: BTreeSet<String> = places.iter().filter_map(|place| Some(repo.owner(&repo.relative(&normalize(place))?.join("_").to_string_lossy()))).collect();
    let only = owners.first().filter(|owner| owners.len() == 1 && !owner.is_empty()).map(|owner| repo.join(owner));
    only.or_else(|| repo.join(".git").exists().then(|| repo.to_path_buf()))
}

/// The repository files a call wrote. A script names them in its text, where
/// the shell sees no path.
pub fn changed(session: &Session, at: usize, repo: &Repo) -> Vec<String> {
    static WRITES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<<|\bsed -i|\bperl -\S*i|\btee\b|[^0-9&>-]>>? ?[\w./]").expect("a valid pattern"));
    static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w@./-]+\.\w{1,6}\b").expect("a valid pattern"));
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut out = Vec::new();
    for action in actions(name, input) {
        match action {
            Action::Write { path, .. } => out.extend(inside(repo, &cwd, &path)),
            Action::Shell { command } if WRITES.is_match(&command) => {
                let mut dirs = vec![cwd.clone()];
                dirs.extend(shell::parse(&command).0.iter().filter_map(|part| folder(&cwd, part.cd.as_deref())));
                dirs.dedup();
                out.extend(NAMED.find_iter(&command).filter_map(|found| dirs.iter().rev().filter_map(|dir| inside(repo, dir, found.as_str())).find(|path| repo.join(path).is_file())));
            }
            _ => {}
        }
    }
    out.retain(|path| repo.join(path).is_file());
    out
}

/// The folder a call ran in, and those its commands went to, as seen from the repository.
pub fn folders(session: &Session, at: usize, repo: &Repo) -> (Option<PathBuf>, Vec<PathBuf>) {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return (None, Vec::new()) };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let within = |place: PathBuf| repo.relative(&normalize(&place)).map(Path::to_path_buf);
    let mut out = Vec::new();
    for action in actions(name, input) {
        let Action::Shell { command } = action else { continue };
        for command in shell::parse(&command).0 {
            let Some(dir) = folder(&cwd, command.cd.as_deref()) else { continue };
            let other = command.words.iter().position(|word| word == "-C").filter(|_| command.words[0] == "git").and_then(|at| folder(&dir, Some(command.words.get(at + 1)?)));
            out.extend(other.or_else(|| command.cd.is_some().then_some(dir)).and_then(within));
        }
    }
    (within(cwd), out)
}

/// The repository files a call read successfully.
pub fn opened(session: &Session, at: usize, repo: &Repo) -> Vec<String> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut out = Vec::new();
    let mut made = Vec::new();
    for action in actions(name, input) {
        match action {
            // A file written whole was made here, not found here.
            Action::Write { path, removed, .. } if removed.is_empty() => made.extend(inside(repo, &cwd, &path)),
            Action::Read { path } | Action::Write { path, .. } => out.extend(inside(repo, &cwd, &path)),
            Action::Shell { command } => {
                for command in shell::parse(&command).0 {
                    let Some(dir) = folder(&cwd, command.cd.as_deref()) else { continue };
                    for word in command.words.iter().skip(1).filter(|word| !word.starts_with('-') && word.contains(['.', '/'])) {
                        out.extend(inside(repo, &dir, word));
                    }
                }
            }
            _ => {}
        }
    }
    out.retain(|path| !made.contains(path) && repo.join(path).is_file());
    out
}

/// Every miss in a session that concerns `repo`.
pub fn misses(session: &Session, repo: &Repo) -> Vec<Miss> {
    let mut out: Vec<Miss> = Vec::new();
    for (at, event) in session.events.iter().enumerate() {
        let EventKind::Call { id, name, input } = &event.kind else { continue };
        for (kind, wanted) in found_missing(session, at, repo, name, input) {
            if out.iter().any(|miss| miss.wanted == wanted && miss.kind == kind) {
                continue;
            }
            // Text the agent had already seen, wrote or removed: it is checking
            // that something is gone, not looking for it.
            if kind != Kind::Path && known_before(session, at, &wanted) {
                continue;
            }
            // Looking before creating is good manners, not a wrong turn.
            if kind == Kind::Path && written_later(session, at, repo, &wanted) {
                continue;
            }
            let call = event.at.clone().map(|time| (id.clone(), time));
            out.push(Miss { call, ..follow(session, at, repo, kind, wanted) });
        }
    }
    out
}

fn known_before(session: &Session, at: usize, wanted: &str) -> bool {
    session.events[..at].iter().any(|event| match &event.kind {
        EventKind::Result { text, .. } | EventKind::User(text) | EventKind::Notice(text) => text.contains(wanted),
        EventKind::Call { input, .. } => input.to_string().contains(wanted),
        _ => false,
    })
}

fn written_later(session: &Session, at: usize, repo: &Repo, wanted: &str) -> bool {
    (at..session.events.len()).any(|next| {
        let EventKind::Call { name, input, .. } = &session.events[next].kind else { return false };
        let cwd = session.cwd_at(next).cloned().unwrap_or_else(|| repo.to_path_buf());
        actions(name, input).iter().any(|action| match action {
            Action::Write { path, .. } => inside(repo, &cwd, path).is_some_and(|path| path == wanted || path.starts_with(&format!("{wanted}/"))),
            Action::Shell { command } => {
                let makes = ["mkdir", "touch", "cp ", "mv ", "> "].iter().any(|word| command.contains(word));
                next > at && makes && command.contains(wanted)
            }
            _ => false,
        })
    })
}

fn follow(session: &Session, at: usize, repo: &Repo, kind: Kind, wanted: String) -> Miss {
    let mut calls = 1;
    let first = session.result_of(at).map_or(0, |(text, _)| text.len());
    let mut bytes = first;
    // A guess that names one of several repositories in a folder is not
    // answered by another one.
    let owner = owner(repo, kind, &wanted);
    let opened = |at: usize| opened(session, at, repo).into_iter().filter(|path| owner.is_empty() || owner == repo.owner(path));
    // The same call may have opened the right file beside the wrong one.
    let mut visited: Vec<Stop> = opened(at).map(|path| Stop { path, calls, bytes }).collect();
    let mut answer = None;
    for next in at + 1..session.events.len() {
        match &session.events[next].kind {
            EventKind::User(_) | EventKind::Notice(_) | EventKind::Compaction { .. } => break,
            EventKind::Call { .. } => {
                answer = None;
                if calls > WINDOW {
                    break;
                }
                for path in opened(next) {
                    if !visited.iter().any(|stop| stop.path == path) {
                        visited.push(Stop { path, calls, bytes });
                    }
                }
                calls += 1;
                bytes += session.result_of(next).map_or(0, |(text, _)| text.len());
            }
            // Only what stands after the last call is the answer.
            EventKind::Agent(text) => answer = Some((next, text)),
            _ => {}
        }
    }
    let mut cited = answer.map_or_else(Vec::new, |(at, text)| cited(session, at, repo, text, &visited));
    cited.retain(|path| owner.is_empty() || owner == repo.owner(path));
    // The first of the best matches by name; `max_by_key` alone keeps the last.
    let named = visited.iter().rev().map(|stop| (affinity(kind, &wanted, &stop.path), stop)).filter(|(score, _)| *score > 0).max_by_key(|(score, _)| *score);
    let (landing, calls, bytes) = match named {
        Some((_, stop)) => (Some(stop.path.clone()), stop.calls, stop.bytes),
        // Nobody arrived by name; the sure cost is only the miss itself.
        None => (None, 1, first),
    };
    Miss { kind, wanted, landing, visited, cited, calls, bytes, call: None }
}

/// The repository files a text points to. An agent often finds the answer in
/// the output of a search and never opens the file, but it says where it is.
fn cited(session: &Session, at: usize, repo: &Repo, text: &str, visited: &[Stop]) -> Vec<String> {
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut out: Vec<String> = Vec::new();
    for hit in CITED.find_iter(text) {
        let whole = inside(repo, &cwd, hit.as_str()).filter(|path| repo.join(path).is_file());
        // A file it had opened may go by its name alone.
        let short = || {
            let mut same = visited.iter().filter(|stop| Path::new(&stop.path).ends_with(hit.as_str()));
            same.next().filter(|_| same.next().is_none()).map(|stop| stop.path.clone())
        };
        if let Some(path) = whole.or_else(short).filter(|path| !out.contains(path)) {
            out.push(path);
        }
    }
    out
}

/// Every repository file a session opened.
pub fn footprint(session: &Session, repo: &Repo) -> BTreeSet<String> {
    (0..session.events.len()).flat_map(|at| opened(session, at, repo)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_sessions::Event;
    use serde_json::{Value, json};

    struct Script(Vec<Event>, PathBuf);

    impl Script {
        fn new(repo: &Path) -> Self {
            Self(Vec::new(), repo.to_path_buf())
        }
        fn call(mut self, name: &str, input: Value, text: &str, error: bool) -> Self {
            let id = self.0.len().to_string();
            for kind in [
                EventKind::Call { id: id.clone(), name: name.into(), input },
                EventKind::Result { call: id, text: text.into(), error },
            ] {
                self.0.push(Event { cwd: Some(self.1.clone()), at: None, kind });
            }
            self
        }
        fn misses(self) -> Vec<Miss> {
            let repo = self.1.clone();
            misses(&Session { agent: "x".into(), id: "s".into(), cwd: Some(self.1), sidechain: false, conversation: None, events: self.0 }, &Repo::open(&repo))
        }
    }

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in ["server/session/auth-guard.ts", "README.md"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        dir
    }

    #[test]
    fn one_call_may_miss_a_file_and_open_another() {
        let dir = repo();
        std::fs::write(dir.path().join("door.ts"), "x").unwrap();
        let found = Script::new(dir.path())
            .call("read_files", json!({"files": [{"path": "src/auth.js"}, {"path": "door.ts"}]}), "Error: ENOENT: no such file or directory, stat 'src/auth.js'\nexport const door = 1;", false)
            .misses();
        assert_eq!(found.iter().map(|miss| miss.wanted.as_str()).collect::<Vec<_>>(), ["src/auth.js"]);
        assert_eq!(found[0].visited.iter().map(|stop| stop.path.as_str()).collect::<Vec<_>>(), ["door.ts"]);
    }

    #[test]
    fn a_path_asked_for_by_name_counts_even_when_the_prompt_named_it() {
        let dir = repo();
        let mut script = Script::new(dir.path());
        script.0.push(Event { cwd: None, at: None, kind: EventKind::User("Open src/middleware/auth.js".into()) });
        let found = script
            .call("glob", json!({"pattern": "src/middleware/auth.js"}), "No files found", false)
            .call("glob", json!({"pattern": "server/session/auth-guard.ts"}), "No files found", false)
            .misses();
        assert_eq!(found.iter().map(|miss| (miss.kind, miss.wanted.as_str())).collect::<Vec<_>>(), [(Kind::Path, "src/middleware/auth.js")]);
    }

    #[test]
    fn a_guess_lands_where_the_agent_ends_up() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("Read", json!({"file_path": dir.path().join("src/lib/auth.ts")}), "File does not exist.", true)
            .call("Bash", json!({"command": "ls server"}), "session", false)
            .call("Bash", json!({"command": "cd server && cat session/auth-guard.ts"}), "x", false)
            .misses();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].wanted, "src/lib/auth.ts");
        assert_eq!(found[0].landing.as_deref(), Some("server/session/auth-guard.ts"));
        assert_eq!(found[0].calls, 2);
    }

    #[test]
    fn the_answer_says_where_it_was() {
        let dir = repo();
        let repo = Repo::open(dir.path());
        let ask = |after: Vec<EventKind>| {
            let script = Script::new(dir.path()).call("Bash", json!({"command": "cat src/auth.ts; grep -rn limit ."}), "cat: src/auth.ts: No such file or directory\nserver/gatekeeper.ts:3:limit", false);
            let mut events = script.0;
            events.extend(after.into_iter().map(|kind| Event { cwd: Some(dir.path().into()), at: None, kind }));
            misses(&Session { agent: "x".into(), id: "s".into(), cwd: Some(dir.path().into()), sidechain: false, conversation: None, events }, &repo)[0].cited.clone()
        };
        let says = |text: &str| EventKind::Agent(text.into());
        let look = || EventKind::Call { id: "9".into(), name: "Read".into(), input: json!({"file_path": "server/gatekeeper.ts"}) };
        std::fs::create_dir_all(dir.path().join("server")).unwrap();
        std::fs::write(dir.path().join("server/gatekeeper.ts"), "").unwrap();
        assert_eq!(ask(vec![says("40 requests (`server/gatekeeper.ts:3`). `src/auth.ts` does not exist.")]), ["server/gatekeeper.ts"], "it was never opened");
        assert_eq!(ask(vec![look(), says("See gatekeeper.ts.")]), ["server/gatekeeper.ts"], "opened before, so its name will do");
        assert!(ask(vec![says("Maybe server/gatekeeper.ts."), look()]).is_empty(), "a thought on the way is no answer");
        assert!(ask(vec![EventKind::User("no".into()), says("server/gatekeeper.ts")]).is_empty(), "that answers something else");
    }

    #[test]
    fn a_file_the_agent_made_is_no_landing() {
        let dir = repo();
        let made = dir.path().join("README.md");
        let found = Script::new(dir.path())
            .call("Read", json!({"file_path": dir.path().join("docs/intro.md")}), "File does not exist.", true)
            .call("Write", json!({"file_path": made, "content": "x"}), "ok", false)
            .misses();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].landing, None);
        assert!(found[0].visited.is_empty());
    }

    #[test]
    fn shell_errors_resolve_against_cd() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("shell", json!({"command": "cd server && cat auth.ts; rg guard middleware"}), "cat: auth.ts: No such file or directory\nrg: middleware: No such file or directory (os error 2)", true)
            .misses();
        let wanted: Vec<&str> = found.iter().map(|miss| miss.wanted.as_str()).collect();
        assert_eq!(wanted, ["server/auth.ts", "server/middleware"]);
    }

    #[test]
    fn a_shell_that_has_arrived_does_not_go_there_twice() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("app/src");
        std::fs::create_dir_all(&src).unwrap();
        for (from, cd, to) in [(dir.path(), "app/src", src.as_path()), (&src, "app/src", &src), (&src, "./src/", &src)] {
            assert_eq!(folder(from, Some(cd)).map(|found| normalize(&found)).as_deref(), Some(to), "{cd}");
        }
        std::fs::create_dir_all(src.join("src")).unwrap();
        assert_eq!(folder(&src, Some("src")), Some(src.join("src")), "a folder of the same name inside");
    }

    #[test]
    fn checking_that_something_is_gone_is_not_a_miss() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("Bash", json!({"command": "cat README.md"}), "uses oldHelper", false)
            .call("Bash", json!({"command": "rg oldHelper"}), "", false)
            .call("Bash", json!({"command": "rg rateLimiter"}), "Exit code 1", true)
            .misses();
        assert_eq!(found.iter().map(|miss| miss.wanted.as_str()).collect::<Vec<_>>(), ["rateLimiter"]);
    }

    #[test]
    fn looking_before_creating_is_not_a_miss() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("Bash", json!({"command": "cat docs/plan.md"}), "cat: docs/plan.md: No such file or directory", true)
            .call("Write", json!({"file_path": "docs/plan.md", "content": "x"}), "ok", false)
            .misses();
        assert!(found.is_empty());
    }

    #[test]
    fn paths_outside_the_repository_are_ignored() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("Bash", json!({"command": "cat /etc/nope ../other/x.ts node_modules/a/b.js"}), "cat: /etc/nope: No such file or directory\ncat: ../other/x.ts: No such file or directory\ncat: node_modules/a/b.js: No such file or directory", true)
            .misses();
        assert!(found.is_empty());
    }

    #[test]
    fn a_pattern_for_something_else_is_no_miss() {
        let dir = repo();
        let shell = |command: &str, text: &str| Script::new(dir.path()).call("Bash", json!({ "command": command }), text, true).misses().len();
        assert_eq!(shell("gh api repos/o/r/commits?per_page=5", "zsh: no matches found: repos/o/r/commits?per_page=5"), 0, "a web address");
        assert_eq!(shell("ls /opt/other/*.toml", "zsh: no matches found: /opt/other/*.toml"), 0);
        assert_eq!(shell("ls server/*.toml", "zsh: no matches found: server/*.toml"), 1);
        assert_eq!((shell("find /opt/other -name limiter", ""), shell("find server -name limiter", "")), (0, 1));
        for command in [
            "find . -name 'limiter*' -not -path './node_modules/*'",
            "grep -rn limiter . 2> /dev/null",
            "grep -n limiter ./server/*.ts",
            &format!("grep -n limiter {}/server/*.ts", dir.path().display()),
        ] {
            assert_eq!(shell(command, ""), 1, "{command}");
        }
        let whole = Script::new(dir.path()).call("Glob", json!({ "pattern": dir.path().join("**/limiter*") }), "No files found", false).misses();
        assert_eq!((whole[0].kind, whole[0].wanted.as_str()), (Kind::Name, "**/limiter*"));
        let glob = |pattern: &str| Script::new(dir.path()).call("Glob", json!({ "pattern": pattern }), "No files found", false).misses().len();
        assert_eq!((glob("/opt/other/**/limiter*"), glob("**/limiter*")), (0, 1));
        let grep = |path: &str| Script::new(dir.path()).call("Grep", json!({ "pattern": "limiter", "path": path }), "No matches found", false).misses().len();
        std::fs::create_dir_all(dir.path().join("node_modules/web")).unwrap();
        assert_eq!((grep("node_modules/web"), grep("server"), grep(".")), (0, 1, 1));
    }

    #[test]
    fn only_the_shell_says_that_a_pattern_matched_nothing() {
        let dir = repo();
        let shell = |command: &str, text: &str| Script::new(dir.path()).call("Bash", json!({ "command": command }), text, false).misses().iter().map(|miss| miss.wanted.clone()).collect::<Vec<_>>();
        assert!(shell("cat server/notes.txt", "it said no matches found: server/*.toml once").is_empty());
        assert!(shell("cat server/notes.txt", "zsh: no matches found: server/*.toml").is_empty(), "nobody typed it");
        assert!(shell("tail ci.log; ls server/*.toml", "job zsh: no matches found: server/*.toml").is_empty());
        for line in ["zsh: no matches found:", "zsh:1: no matches found:", "(eval):12: no matches found:"] {
            assert_eq!(shell("cat README.md; ls server/*.toml", &format!("x\n{line} server/*.toml\ny")), ["server/*.toml"], "{line}");
        }
        assert_eq!(shell("ls server/{a,b}/*.toml", "(eval):1: no matches found: server/a/*.toml"), ["server/a/*.toml"], "as the shell read it");
    }

    #[test]
    fn a_landing_answers_the_name_not_its_folder() {
        let fits = |wanted: &str, landing: &str| affinity(Kind::Path, wanted, landing) > 0;
        assert!(fits("src/auth.ts", "server/session/auth-guard.ts") && fits("src/db.ts", "server/db.ts"));
        assert!(!fits("billing/.config/types", "billing/.config/plugin.json"), "only the folder is the same");
        assert!(!fits("shop-web/data/README.md", "shop-web/trials/README.md") && !fits("shop/.github/workflows", "shop/package.json"));
        assert!(fits("docs/auth/README.md", "guides/auth/README.md"), "a README about the same thing");
        assert!(fits("src/agents.ts", "server/agents/run.ts") && !fits("shop/AGENTS.md", "shop/server/agents/run.ts"));
        assert!(!fits("shop/packages/*/package.json", "shop/shop-sdk/package.json") && !fits("tailwind.config.js", "postcss.config.js"));
        for (wanted, landing) in [
            ("src/license.ts", "server/billing/license.ts"),
            ("src/package.service.ts", "src/shipping/package.service.ts"),
            ("web/Cargo.tsx", "web/freight/Cargo.tsx"),
            ("app/invoices/[id]/page.tsx", "app/(dashboard)/invoices/[id]/page.tsx"),
            ("crates/parser/src/lib.rs", "crates/core/parser/src/lib.rs"),
            (".storybook/main.ts", "apps/web/.storybook/main.ts"),
            (".mcp.json", "config/.mcp.json"),
        ] {
            assert!(fits(wanted, landing), "{wanted}");
        }
        for (wanted, landing) in [(".github/workflows/ci.yml", "docker/compose.yml"), ("src/App.vue", "client/Login.vue"), ("package.json", "web/package.json")] {
            assert!(!fits(wanted, landing), "{wanted}: many files share an ending");
        }
        let text = |pattern: &str, landing: &str| affinity(Kind::Search, pattern, landing) > 0;
        assert!(text("fetch.*Invoice", "server/billing/invoice.ts") && text("/api/invoices/:id", "server/routes/invoices.ts"));
    }

    #[test]
    fn work_in_another_worktree_counts_here() {
        let dir = repo();
        let inner = dir.path().join(".trees/one");
        std::fs::create_dir_all(dir.path().join(".git/worktrees/one")).unwrap();
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(dir.path().join(".git/worktrees/one/gitdir"), inner.join(".git").to_str().unwrap()).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let found = Script::new(&root)
            .call("Read", json!({ "file_path": root.join(".trees/one/src/auth.ts") }), "File does not exist.", true)
            .call("Read", json!({ "file_path": root.join(".trees/one/server/session/auth-guard.ts") }), "x", false)
            .misses();
        assert_eq!((found[0].wanted.as_str(), found[0].landing.as_deref()), ("src/auth.ts", Some("server/session/auth-guard.ts")));
    }

    #[test]
    fn words_ignore_case_style_and_plural() {
        assert_eq!(tokens("useAuthTokens.ts"), tokens("use/auth-token"));
    }
}
