//! Finds the places an agent went looking and found nothing, and where it
//! ended up instead.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions, shell};
use regex::Regex;
use serde::Serialize;

/// How many tool calls after a miss may still count as the same search.
const WINDOW: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A path that is not there.
    Path,
    /// A search that matched nothing.
    Search,
    /// A script or target the project does not define.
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
    /// The file or command that answers it by name.
    pub landing: Option<String>,
    /// Every file opened on the way, with the calls and bytes spent by then.
    pub visited: Vec<Stop>,
    /// Tool calls spent between the miss and the landing, the miss included.
    pub calls: usize,
    /// Tool output read on the way.
    pub bytes: usize,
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

static MISSING_GLOB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)no matches found: (\S+)").expect("a valid pattern"));

static MISSING_COMMAND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"Missing script: "?([\w:.@/-]+)"?"#,
        r#"Script not found "([\w:.@/-]+)""#,
        r#"Couldn't find a script named "([\w:.@/-]+)""#,
        r"No rule to make target ['`]([\w:./-]+)'",
        r"[Jj]ustfile does not contain recipe [`']([\w:./-]+)[`']",
        r"no (?:test|bin|example|bench) target named `([\w-]+)`",
        r#"Task "([\w:./-]+)" (?:does not exist|not found)"#,
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).expect("a valid pattern"))
    .collect()
});

static NOT_FOUND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(does not exist|no such file|file not found|not found:|not found at|ENOENT|cannot find|path not found)").expect("a valid pattern")
});

static NOTHING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:<[^>]+>)?\s*(?:exit code:? 1|\(?no output\)?|\(?no content\)?|no (?:files|matches|results)(?: were)? found\.?|found 0 (?:files|matches|results).*|0 matches.*|\(.*completed with no output\))?\s*(?:</[^>]+>)?\s*$")
        .expect("a valid pattern")
});

/// Resolves `.` and `..` without touching the disk.
fn normalize(path: &Path) -> PathBuf {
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
fn folder(cwd: &Path, cd: Option<&str>) -> Option<PathBuf> {
    let Some(cd) = cd else { return Some(cwd.to_path_buf()) };
    if cd.contains(['$', '`', '*']) || cd == "-" {
        return None;
    }
    match cd.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            Some(PathBuf::from(std::env::var_os("HOME")?).join(rest.trim_start_matches('/')))
        }
        Some(_) => None,
        None => Some(cwd.join(cd)),
    }
}

/// `path` as seen from the repository root, when it lies inside it.
fn inside(repo: &Path, cwd: &Path, path: &str) -> Option<String> {
    let path = path.trim().trim_end_matches('/');
    if path.is_empty() || path.starts_with('~') || path.contains(['$', '*', '{', '<', '\n']) {
        return None;
    }
    let absolute = normalize(&cwd.join(path));
    let relative = absolute.strip_prefix(repo).ok()?.to_string_lossy().into_owned();
    // Dependencies, build output and git internals are not the project's map.
    let noise = ["node_modules", "target", ".git", "dist", ".next", "build", ".venv", "__pycache__"];
    let ours = !relative.is_empty() && !Path::new(&relative).components().any(|part| noise.iter().any(|name| part.as_os_str() == *name));
    ours.then_some(relative)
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

/// How well a file answers what was wanted: 0 means not at all.
fn affinity(wanted: &str, landing: &str) -> usize {
    let name = |path: &str| Path::new(path).file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    let generic = |name: &str| tokens(name).is_empty();
    let same_name = !generic(wanted) && name(wanted) == name(landing) && !generic(&name(wanted));
    tokens(wanted).intersection(&tokens(landing)).count() * 2 + usize::from(same_name) * 5
}

// A pattern this long without a word break is a key or a hash, not a question.
fn looks_secret(pattern: &str) -> bool {
    pattern.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| run.len() >= 24 && run.chars().any(|c| c.is_ascii_digit()))
}

fn plain(pattern: &str) -> String {
    pattern.replace("\\b", "").replace("\\(", "(").replace("\\.", ".").trim_matches(['^', '$']).to_owned()
}

/// The pattern of a script that is one search and nothing else.
fn lone_search(script: &str) -> Option<String> {
    let (commands, _) = shell::parse(script);
    let own: Vec<_> = commands.iter().filter(|command| !command.piped).collect();
    let [command] = own.as_slice() else { return None };
    let words = &command.words;
    match words[0].as_str() {
        "rg" | "grep" | "ag" => {
            // `rg --files` and `-v` do not ask for a text.
            if words.iter().any(|word| word == "--files" || word == "-v") {
                return None;
            }
            let explicit = words.iter().position(|word| word == "-e").and_then(|at| words.get(at + 1));
            explicit.or_else(|| words[1..].iter().find(|word| !word.starts_with('-'))).cloned()
        }
        "find" | "fd" => {
            let named = words.iter().position(|word| matches!(word.as_str(), "-name" | "-iname" | "-path")).and_then(|at| words.get(at + 1));
            named.cloned().map(|name| name.replace('*', ""))
        }
        _ => None,
    }
}

/// What the call at `at` looked for and did not find.
pub fn missed(session: &Session, at: usize, repo: &Path) -> Vec<(Kind, String)> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    found_missing(session, at, repo, name, input)
}

fn found_missing(session: &Session, at: usize, repo: &Path, name: &str, input: &serde_json::Value) -> Vec<(Kind, String)> {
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
            Action::Search { pattern, path, .. } => {
                // A search inside a file that is not there misses the file.
                let target = path.as_deref().and_then(|path| inside(repo, &cwd, path)).filter(|path| !repo.join(path).exists());
                if let Some(target) = target.filter(|_| NOTHING.is_match(text) || NOT_FOUND.is_match(text)) {
                    out.push((Kind::Path, target));
                    continue;
                }
                let scope = path.is_none_or(|path| inside(repo, &cwd, &path).is_some() || normalize(&cwd.join(&path)) == repo);
                if scope && cwd.starts_with(repo) && NOTHING.is_match(text) {
                    out.push((Kind::Search, plain(&pattern)));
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
                if !base("").is_some_and(|root| normalize(&root).starts_with(repo)) {
                    continue;
                }
                for hit in MISSING_GLOB.captures_iter(text) {
                    // An unquoted `--include=*.ts` is a quoting slip, not a guess.
                    if !hit[1].starts_with('-') && !hit[1].contains('$') {
                        out.push((Kind::Search, hit[1].to_owned()));
                    }
                }
                for pattern in MISSING_COMMAND.iter() {
                    out.extend(pattern.captures_iter(text).map(|hit| (Kind::Command, hit[1].to_owned())));
                }
                if NOTHING.is_match(text) {
                    out.extend(lone_search(&command).map(|pattern| (Kind::Search, plain(&pattern))));
                }
            }
            _ => {}
        }
    }
    out.retain(|(_, wanted)| wanted.len() > 2 && wanted.len() < 160 && !wanted.contains('\n') && !looks_secret(wanted));
    out.sort();
    out.dedup();
    out
}

/// The repository files a call read successfully.
fn opened(session: &Session, at: usize, repo: &Path) -> Vec<String> {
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

/// The next command of the same runner that did exist (`pnpm test`).
fn ran(session: &Session, at: usize, wanted: &str) -> Option<String> {
    const RUNNERS: &[&str] = &["pnpm", "npm", "yarn", "bun", "make", "just", "cargo", "task", "turbo"];
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return None };
    let (text, _) = session.result_of(at)?;
    if MISSING_COMMAND.iter().any(|pattern| pattern.is_match(text)) {
        return None;
    }
    actions(name, input).into_iter().find_map(|action| {
        let Action::Shell { command } = action else { return None };
        let commands = shell::parse(&command).0;
        let hit = commands.iter().find(|command| {
            RUNNERS.contains(&command.words[0].as_str())
                && command.words.len() > 1
                && !command.words.iter().any(|word| word == wanted)
                && (affinity(wanted, &command.words[1..].join(" ")) > 0
                    || command.words.iter().any(|word| wanted.starts_with(word.as_str()) && word.len() > 2))
        })?;
        Some(hit.words.iter().take_while(|word| !word.contains(['>', '&'])).take(4).cloned().collect::<Vec<_>>().join(" "))
    })
}

/// Every miss in a session that concerns `repo`.
pub fn misses(session: &Session, repo: &Path) -> Vec<Miss> {
    let mut out: Vec<Miss> = Vec::new();
    for (at, event) in session.events.iter().enumerate() {
        let EventKind::Call { name, input, .. } = &event.kind else { continue };
        for (kind, wanted) in found_missing(session, at, repo, name, input) {
            if out.iter().any(|miss| miss.wanted == wanted && miss.kind == kind) {
                continue;
            }
            // Text the agent had already seen, wrote or removed: it is checking
            // that something is gone, not looking for it.
            if kind == Kind::Search && known_before(session, at, &wanted) {
                continue;
            }
            // Looking before creating is good manners, not a wrong turn.
            if kind == Kind::Path && written_later(session, at, repo, &wanted) {
                continue;
            }
            out.push(follow(session, at, repo, kind, wanted));
        }
    }
    out
}

fn known_before(session: &Session, at: usize, wanted: &str) -> bool {
    session.events[..at].iter().any(|event| match &event.kind {
        EventKind::Result { text, .. } | EventKind::User(text) => text.contains(wanted),
        EventKind::Call { input, .. } => input.to_string().contains(wanted),
        _ => false,
    })
}

fn written_later(session: &Session, at: usize, repo: &Path, wanted: &str) -> bool {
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

fn follow(session: &Session, at: usize, repo: &Path, kind: Kind, wanted: String) -> Miss {
    let mut calls = 1;
    let first = session.result_of(at).map_or(0, |(text, _)| text.len());
    let mut bytes = first;
    // The same call may have opened the right file beside the wrong one.
    let here = if kind == Kind::Command { Vec::new() } else { opened(session, at, repo) };
    let mut visited: Vec<Stop> = here.into_iter().map(|path| Stop { path, calls, bytes }).collect();
    for next in at + 1..session.events.len() {
        match &session.events[next].kind {
            EventKind::User(_) | EventKind::Compaction => break,
            EventKind::Call { .. } => {
                if calls > WINDOW {
                    break;
                }
                if kind == Kind::Command {
                    if let Some(command) = ran(session, next, &wanted) {
                        return Miss { kind, wanted, landing: Some(command), visited, calls, bytes };
                    }
                } else {
                    for path in opened(session, next, repo) {
                        if !visited.iter().any(|stop| stop.path == path) {
                            visited.push(Stop { path, calls, bytes });
                        }
                    }
                }
                calls += 1;
                bytes += session.result_of(next).map_or(0, |(text, _)| text.len());
            }
            _ => {}
        }
    }
    // The first of the best matches by name; `max_by_key` alone keeps the last.
    let named = visited.iter().rev().map(|stop| (affinity(&wanted, &stop.path), stop)).filter(|(score, _)| *score > 0).max_by_key(|(score, _)| *score);
    let (landing, calls, bytes) = match named {
        Some((_, stop)) => (Some(stop.path.clone()), stop.calls, stop.bytes),
        // Nobody arrived by name; the sure cost is only the miss itself.
        None => (None, 1, first),
    };
    Miss { kind, wanted, landing, visited, calls, bytes }
}

/// Every repository file a session opened.
pub fn footprint(session: &Session, repo: &Path) -> BTreeSet<String> {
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
            misses(&Session { agent: "x".into(), id: "s".into(), cwd: Some(self.1), sidechain: false, events: self.0 }, &repo)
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
    fn guessed_scripts_land_on_real_ones() {
        let dir = repo();
        let found = Script::new(dir.path())
            .call("Bash", json!({"command": "pnpm test:unit"}), "ERR_PNPM_NO_SCRIPT  Missing script: test:unit", true)
            .call("Bash", json!({"command": "cat package.json"}), "{}", false)
            .call("Bash", json!({"command": "pnpm test 2>&1 | tail"}), "ok", false)
            .misses();
        assert_eq!(found[0].kind, Kind::Command);
        assert_eq!(found[0].landing.as_deref(), Some("pnpm test"));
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
    fn words_ignore_case_style_and_plural() {
        assert_eq!(tokens("useAuthTokens.ts"), tokens("use/auth-token"));
    }
}
