//! A command line reduced to what may be learned from it: which tool ran which
//! script, where. Arguments never leave this module, so whatever an agent put
//! on a command line cannot end up in a sign.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::miss::{looks_secret, tokens};

/// Package managers that run the scripts of a `package.json`.
pub const MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
/// Tools that run a named target from a file of their own.
const TARGETS: &[&str] = &["make", "just", "task"];
/// Tools whose first word says what they do.
const LAYERED: &[&str] = &["git", "docker", "docker-compose", "podman", "go", "gh", "kubectl", "helm", "terraform", "deno", "dotnet", "mvn", "gradle", "swift", "mix", "rails", "composer", "bundle", "poetry", "uv"];
/// `<tool> run <command>` starts another tool.
const LAUNCHERS: &[&str] = &["uv", "poetry", "pipenv", "pdm", "rye", "hatch"];
/// What a package manager does itself, whatever scripts there are.
const BUILT_IN: &[&str] = &[
    "install", "i", "ci", "add", "remove", "rm", "uninstall", "update", "up", "upgrade", "audit", "outdated", "publish", "pack", "link", "unlink", "init", "create", "list", "ls",
    "why", "view", "info", "config", "cache", "store", "version", "login", "whoami", "deploy", "prune", "dedupe", "rebuild", "root", "bin", "help", "patch", "import", "fetch", "pm", "approve-builds",
];
/// Flags that choose the package or folder a command is about.
const SCOPES: &[&str] = &["--filter", "-F", "--dir", "-C", "--prefix", "--cwd", "--workspace"];

/// Names of tools and scripts that mean the same work.
const WORK: &[(&str, &[&str])] = &[
    ("test", &["test", "tests", "jest", "vitest", "pytest", "mocha", "ava", "rspec", "phpunit", "nextest"]),
    ("lint", &["lint", "eslint", "oxlint", "clippy", "ruff", "stylelint"]),
    ("format", &["format", "fmt", "prettier", "rustfmt", "gofmt"]),
    ("types", &["types", "tsc", "typecheck", "mypy", "pyright"]),
    ("build", &["build", "compile", "bundle"]),
    ("serve", &["serve", "dev", "start"]),
];

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\./)?[@.\w][\w:.@/+-]{0,47}$").expect("a valid pattern"));

/// Only a plain name may be written down: no value, address or key.
fn safe(word: &str) -> bool {
    // An address with a user in it is `user@host`; a package's @ comes first or before a version.
    let address = word.contains("//") || word.contains("..") || word.split_once('@').is_some_and(|(user, host)| user.contains(':') || (!user.is_empty() && !host.starts_with(|c: char| c.is_ascii_digit()) && host.contains(['.', ':'])));
    WORD.is_match(word) && !address && !looks_secret(word) && !word.split(['-', '_', '.', ':', '/']).any(opaque)
}

/// A run of letters and digits mixed together is a key more often than a name.
fn opaque(run: &str) -> bool {
    let digits = run.chars().filter(char::is_ascii_digit).count();
    run.len() >= 12 && digits >= 2
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// The folder it ran in, from the repository root; empty at the root.
    pub folder: String,
    /// The words that name it. The rest of the line is left out.
    words: Vec<String>,
    /// The script, target or subcommand.
    pub name: Option<String>,
    /// The tool that does the work: `jest` in `npx jest`.
    pub tool: String,
    /// Long flags without their values, `-- --flag` when behind a `--`.
    flags: BTreeSet<String>,
    /// Flags of one letter as they were typed, alone or together: `-A`, `-vet`.
    letters: BTreeSet<String>,
    /// What it was about. Only compared with another order, never shown.
    matter: BTreeSet<String>,
    /// The programs that were to start it, such as `timeout`.
    pub wrappers: Vec<String>,
    /// It read another command's output. Then only its flags say something.
    pub piped: bool,
    /// Its complaints were thrown away, so silence does not mean it ran.
    pub hushed: bool,
}

impl Order {
    /// Reads one simple command, or nothing when it is not safe to repeat.
    pub fn parse(words: &[String], folder: &str) -> Option<Self> {
        let line = words.join(" ").replace("> ", ">");
        let hushed = line.contains("2>/dev/null") || line.contains("&>/dev/null") || (line.contains(">/dev/null") && line.contains("2>&1"));
        if !folder.is_empty() && !folder.split('/').all(|part| safe(part) && !part.starts_with('.')) {
            return None;
        }
        let words = bare(words);
        let own = unwrapped(&words);
        let mut order = Self::read(own)?;
        order.folder = folder.to_owned();
        order.hushed = hushed;
        order.wrappers = words[..words.len() - own.len()].iter().filter(|word| WRAPPERS.contains(word)).map(|word| (*word).to_owned()).collect();
        order.words.iter().all(|word| safe(word) || SCOPES.contains(&word.as_str()) || matches!(word.as_str(), "-m" | "--test" | "--bin" | "--example" | "--bench")).then_some(order)
    }

    /// The order behind a name made by [`Order::display`].
    pub fn from_display(text: &str) -> Option<Self> {
        let (folder, rest) = match text.strip_prefix("cd ").and_then(|rest| rest.split_once(" && ")) {
            Some((folder, rest)) => (folder, rest),
            None => ("", text),
        };
        Self::parse(&rest.split_whitespace().map(str::to_owned).collect::<Vec<_>>(), folder)
    }

    fn read(words: &[&str]) -> Option<Self> {
        let (program, rest) = words.split_first()?;
        let make = |named: Vec<&str>, name: Option<&str>, tool: &str, rest: &[&str]| Self {
            folder: String::new(),
            words: named.into_iter().map(str::to_owned).collect(),
            name: name.map(str::to_owned),
            tool: tool.rsplit('/').next().unwrap_or(tool).to_owned(),
            flags: flags(rest),
            letters: letters(rest),
            matter: matter(rest),
            wrappers: Vec::new(),
            piped: false,
            hushed: false,
        };
        let launched = |prefix: &[&str], rest: &[&str]| {
            let mut inner = Self::read(rest)?;
            inner.words.splice(0..0, prefix.iter().map(|word| (*word).to_owned()));
            // The launcher answers for the call, not the tool behind it.
            inner.name = None;
            Some(inner)
        };
        if MANAGERS.contains(program) || TARGETS.contains(program) {
            return Self::script(program, rest, &make, &launched);
        }
        match *program {
            "npx" | "bunx" | "pnpx" => {
                let at = rest.iter().position(|word| !matches!(*word, "-y" | "--yes" | "--no" | "--no-install" | "--bun"))?;
                if rest[at].starts_with('-') { None } else { launched(&[program], &rest[at..]) }
            }
            _ if LAUNCHERS.contains(program) && rest.first() == Some(&"run") => {
                if rest.get(1)?.starts_with('-') { None } else { launched(&[program, "run"], &rest[1..]) }
            }
            "bundle" if rest.first() == Some(&"exec") => launched(&[program, "exec"], &rest[1..]),
            "cargo" => {
                let at = rest.iter().position(|word| !word.starts_with('+'))?;
                let sub = rest[at];
                if sub.starts_with('-') {
                    return None;
                }
                let tail = &rest[at + 1..];
                let own = tail.iter().take_while(|word| **word != "--").count();
                let target = tail[..own].windows(2).find(|pair| matches!(pair[0], "--test" | "--bin" | "--example" | "--bench"));
                Some(match target {
                    Some(pair) => make(vec![program, sub, pair[0], pair[1]], Some(pair[1]), program, tail),
                    None => make(vec![program, sub], Some(sub), program, tail),
                })
            }
            _ if numbered(program, "python") && rest.first() == Some(&"-m") => {
                let module = rest.get(1)?;
                Some(make(vec![program, "-m", module], None, module, &rest[2..]))
            }
            _ if LAYERED.contains(program) => {
                let sub = rest.first().filter(|word| word.chars().all(|c| c.is_ascii_lowercase() || c == '-') && !word.starts_with('-'));
                Some(make(std::iter::once(*program).chain(sub.copied()).collect(), sub.copied(), program, rest))
            }
            _ => Some(make(vec![program], None, program, rest)),
        }
    }

    fn script(program: &str, rest: &[&str], make: &impl Fn(Vec<&str>, Option<&str>, &str, &[&str]) -> Self, launched: &impl Fn(&[&str], &[&str]) -> Option<Self>) -> Option<Self> {
        let manager = MANAGERS.contains(&program);
        let mut named = vec![program];
        let mut explicit = false;
        let mut at = 0;
        while let Some(word) = rest.get(at).copied() {
            at += 1;
            if SCOPES.contains(&word) {
                named.extend([word, rest.get(at).copied()?]);
                at += 1;
            } else if word.starts_with('-') || (!manager && word.contains('=')) {
                // A flag we do not know may take the next word with it; then
                // the name is wrong and matches no error message.
                if SCOPES.iter().any(|scope| word.starts_with(&format!("{scope}="))) || word == "-f" {
                    return None;
                }
            } else if manager && matches!(word, "run" | "run-script") && !explicit {
                explicit = true;
            } else if program == "yarn" && word == "workspace" && !explicit {
                named.extend([word, rest.get(at).copied()?]);
                at += 1;
            } else if manager && !explicit && matches!(word, "exec" | "dlx" | "x") {
                let tool = rest[at..].iter().position(|word| *word != "--")? + at;
                named.push(word);
                return if rest[tool].starts_with('-') { None } else { launched(&named, &rest[tool..]) };
            } else {
                // `npm run test` is `npm test`, and `pnpm run x` is `pnpm x`.
                let short = match program {
                    "npm" => matches!(word, "test" | "start"),
                    "bun" => false,
                    _ => !BUILT_IN.contains(&word),
                };
                if explicit && !short {
                    named.push("run");
                }
                named.push(word);
                return Some(make(named, Some(word), program, &rest[at..]));
            }
        }
        (!manager).then(|| make(named, None, program, &[]))
    }

    pub fn program(&self) -> &str {
        &self.words[0]
    }

    /// Notes what a command before it in the pipe was about.
    pub fn fed_by(&mut self, words: &[String]) {
        self.piped = true;
        self.matter.extend(matter(bare(words).get(1..).unwrap_or_default()));
    }

    pub fn is_manager(&self) -> bool {
        MANAGERS.contains(&self.program())
    }

    /// Whether other words than the program's name say what ran.
    pub fn is_plain(&self) -> bool {
        self.words.len() == 1 && !self.program().contains('/')
    }

    /// The command as a sign may show it.
    pub fn display(&self) -> String {
        let words = self.words.join(" ");
        // A bare tool is the same tool in every folder.
        if self.folder.is_empty() || (self.name.is_none() && !self.program().contains('/')) { words } else { format!("cd {} && {words}", self.folder) }
    }

    /// The command with one of its flags.
    pub fn with_flag(&self, flag: &str) -> String {
        format!("{} {flag}", self.display())
    }

    /// The flag as it was used here, when it was. One letter may stand among others.
    pub fn flag(&self, name: &str) -> Option<String> {
        if name.len() == 1 {
            return self.has_letter(name).then(|| format!("-{name}"));
        }
        self.flags.iter().find(|flag| flag.trim_start_matches(['-', ' ']) == name).cloned()
    }

    fn has_letter(&self, letter: &str) -> bool {
        self.letters.iter().any(|flag| flag[1..].contains(letter))
    }

    /// Every name under which this order may have failed before.
    pub fn names(&self) -> Vec<String> {
        let mut out = if self.piped { Vec::new() } else { vec![self.display(), self.program().to_owned()] };
        out.extend(self.flags.iter().map(|flag| self.with_flag(flag)));
        out.extend(self.letters.iter().flat_map(|flag| flag[1..].chars()).map(|letter| self.with_flag(&format!("-{letter}"))));
        out
    }

    /// The one flag here that replaces `wrong`: renamed, or behind a `--`.
    pub fn instead_of<'a>(&'a self, failed: &'a Self, wrong: &str) -> Option<&'a str> {
        if self.display() != failed.display() || self.flags.contains(wrong) {
            return None;
        }
        if let Some(letter) = wrong.strip_prefix('-').filter(|letter| letter.len() == 1) {
            return self.instead_of_letter(failed, letter);
        }
        let bare = |flag: &str| flag.trim_start_matches(['-', ' ']).to_owned();
        let (name, words) = (bare(wrong), tokens(wrong));
        let mut fits = self.flags.difference(&failed.flags).filter(|flag| bare(flag) == name || (!words.is_empty() && (tokens(flag).is_subset(&words) && !tokens(flag).is_empty() || words.is_subset(&tokens(flag)))));
        fits.next().filter(|_| fits.next().is_none()).map(String::as_str)
    }

    /// A letter has no words to compare, so both orders have to be about the
    /// same thing, and one flag has to be all that is new.
    fn instead_of_letter<'a>(&'a self, failed: &'a Self, wrong: &str) -> Option<&'a str> {
        if self.has_letter(wrong) || self.matter.is_disjoint(&failed.matter) {
            return None;
        }
        let new = self.letters.iter().filter(|flag| flag[1..].chars().any(|letter| !failed.has_letter(letter.encode_utf8(&mut [0; 4]))));
        let mut new = new.chain(self.flags.difference(&failed.flags));
        new.next().filter(|_| new.next().is_none()).map(String::as_str)
    }

    /// What the order is for: `test` and `unit` in `pnpm test:unit`.
    fn purpose(&self) -> BTreeSet<String> {
        let known = |word: &str| WORK.iter().find(|(_, names)| names.contains(&word)).map(|(work, _)| (*work).to_owned());
        match &self.name {
            // Two words for one thing: `check-types` and `type-check` are `types`.
            Some(name) if matches!(name.as_str(), "check-types" | "type-check" | "types:check" | "check:types") => BTreeSet::from(["types".to_owned()]),
            // The words after `cargo test --test` are about the target alone.
            Some(name) => name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).map(|word| known(&word).unwrap_or(word)).collect(),
            None => known(&self.tool).into_iter().collect(),
        }
    }

    /// Whether both do the same work, one of them maybe more exactly:
    /// `test` and `test:unit`, but not `test:unit` and `test:e2e`.
    pub fn same_purpose(&self, other: &Self) -> bool {
        // A cargo target is answered by another cargo target only.
        if self.target() != other.target() {
            return false;
        }
        let (a, b) = (self.purpose(), other.purpose());
        !a.is_empty() && !b.is_empty() && (a.is_subset(&b) || b.is_subset(&a))
    }

    fn target(&self) -> Option<&str> {
        (self.program() == "cargo" && self.words.len() == 4).then(|| self.words[2].as_str())
    }

    /// Whether `other` starts the very tool that was not there, some other way.
    pub fn same_tool(&self, other: &Self) -> bool {
        let (program, next) = (self.program(), other.program());
        self.words != other.words && (self.tool == other.tool || (self.is_plain() && (numbered(next, program) || other.words.starts_with(&program.split('-').map(str::to_owned).collect::<Vec<_>>()))))
    }

    /// Whether the project still defines it. `None` when only running it could tell.
    pub fn stands(&self, repo: &Path) -> Option<bool> {
        let folder = repo.join(&self.folder);
        if !folder.is_dir() {
            return Some(false);
        }
        if let Some(path) = Some(self.program()).filter(|program| program.contains('/')) {
            // What an install puts there says nothing about the repository.
            let installed = path.split('/').any(|part| part != "." && (part.starts_with('.') || matches!(part, "node_modules" | "venv" | "vendor" | "target" | "build" | "dist")));
            return (!installed).then(|| folder.join(path).exists());
        }
        let name = self.name.as_deref()?;
        let mut folder = folder;
        for pair in self.words.windows(2).filter(|pair| SCOPES.contains(&pair[0].as_str())) {
            match pair[0].as_str() {
                "-C" | "--dir" | "--prefix" | "--cwd" => folder = folder.join(&pair[1]),
                _ => return None,
            }
        }
        if self.words.iter().any(|word| word == "workspace") {
            return None;
        }
        let up = || folder.ancestors().take_while(|dir| dir.starts_with(repo));
        match self.program() {
            _ if self.is_manager() => {
                let explicit = self.words.iter().any(|word| word == "run");
                let runs_scripts = explicit || self.program() != "npm" || matches!(name, "test" | "start");
                let own = !explicit && (BUILT_IN.contains(&name) || (self.program() == "bun" && name == "test"));
                if !runs_scripts || own || name.contains(['/', '.']) {
                    return None;
                }
                let Some(package) = up().find_map(|dir| std::fs::read_to_string(dir.join("package.json")).ok()) else { return Some(false) };
                let package: Value = serde_json::from_str(&package).ok()?;
                if package["scripts"].get(name).is_some() {
                    return Some(true);
                }
                // `npm start` runs server.js, and `pnpm x` runs what a package installed.
                let fallback = if self.program() == "npm" { name == "start" } else { !explicit && installs(up(), name) };
                (!fallback).then_some(false)
            }
            "make" => defined(&["GNUmakefile", "makefile", "Makefile"], std::iter::once(folder.as_path()), |line| {
                if line.starts_with("include") || line.starts_with("-include") || line.starts_with(['%', '$']) {
                    return None;
                }
                let targets = line.split_once(':').filter(|(_, rest)| !line.starts_with(['\t', ' ', '#', '.']) && !rest.starts_with('=')).map(|(targets, _)| targets);
                Some(targets.is_some_and(|targets| targets.split_whitespace().any(|target| target == name)))
            }),
            "just" => defined(&["justfile", "Justfile", ".justfile"], up(), |line| {
                if line.starts_with("import") || line.starts_with("mod ") {
                    return None;
                }
                let line = line.strip_prefix("alias ").unwrap_or(line).trim_start_matches('@');
                Some(line.strip_prefix(name).is_some_and(|rest| rest.starts_with([':', ' ']) && rest.contains(':')))
            }),
            "task" => defined(&["Taskfile.yml", "Taskfile.yaml", "taskfile.yml"], up(), |line| {
                if line.starts_with("includes:") {
                    return None;
                }
                Some(line.starts_with(' ') && line.trim().split(": ").next().is_some_and(|key| key.trim_end_matches(':').trim_matches(['"', '\'']) == name))
            }),
            _ => None,
        }
    }
}

/// Whether a sign that leads somewhere is still true, as far as files can tell.
pub fn stands(command: &str, repo: &Path) -> bool {
    Order::from_display(command).and_then(|order| order.stands(repo)) != Some(false)
}

/// Whether the project defines the command that was wrong by now.
pub fn works_again(wanted: &str, landing: Option<&str>, repo: &Path) -> bool {
    let Some(order) = Order::from_display(wanted) else { return false };
    // With the same script on both sides it was the package manager, or the
    // flag, that was wrong. The script says nothing about those.
    let same = landing.and_then(Order::from_display).is_some_and(|landing| landing.name == order.name && landing.folder == order.folder);
    !same && order.flags.is_empty() && order.letters.is_empty() && order.stands(repo) == Some(true)
}

/// Looks for a target in the first of these files. A line that brings in
/// targets from elsewhere answers `None`: then absence proves nothing.
fn defined<'a>(files: &[&str], mut folders: impl Iterator<Item = &'a Path>, names: impl Fn(&str) -> Option<bool>) -> Option<bool> {
    let text = folders.find_map(|dir| files.iter().find_map(|file| std::fs::read_to_string(dir.join(file)).ok()));
    let Some(text) = text else { return Some(false) };
    let lines: Vec<Option<bool>> = text.lines().map(names).collect();
    if lines.contains(&Some(true)) {
        return Some(true);
    }
    (!lines.contains(&None)).then_some(false)
}

/// Whether a package here may bring a program of this name.
fn installs<'a>(mut folders: impl Iterator<Item = &'a Path>, name: &str) -> bool {
    WORK.iter().any(|(work, names)| *work != name && names.contains(&name) && !matches!(name, "tests" | "fmt" | "typecheck" | "compile" | "bundle" | "dev" | "start"))
        || folders.any(|dir| {
            let package: Value = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
            let depends = |key: &str| package[key].as_object().is_some_and(|all| all.keys().any(|package| package.contains(name)));
            dir.join("node_modules/.bin").join(name).exists() || depends("dependencies") || depends("devDependencies")
        })
}

/// `python3.12` is a numbered `python`.
fn numbered(program: &str, base: &str) -> bool {
    program.strip_prefix(base).is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// The words without redirections.
pub fn bare(words: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut skip = false;
    for word in words.iter().map(String::as_str) {
        let redirect = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&').starts_with(['>', '<']);
        if !std::mem::take(&mut skip) && !redirect {
            out.push(word);
        }
        skip = redirect && word.ends_with(['>', '<']);
    }
    out
}

/// The words of a command behind whatever only starts it, without redirections.
pub fn behind(words: &[String]) -> Vec<&str> {
    unwrapped(&bare(words)).to_vec()
}

/// Programs that only start another one.
const WRAPPERS: &[&str] = &["time", "command", "nohup", "env", "timeout", "gtimeout"];

/// The command behind `CI=1 timeout 60 ...`. Assignments may hold secrets and
/// go first of all.
fn unwrapped<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    while let Some((first, rest)) = words.split_first() {
        let assigns = first.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        words = match *first {
            _ if assigns => rest,
            "timeout" | "gtimeout" => rest.iter().position(|word| word.starts_with(|c: char| c.is_ascii_digit())).map_or(&[], |at| &rest[at + 1..]),
            wrapper if WRAPPERS.contains(&wrapper) => rest,
            _ => break,
        };
    }
    words
}

fn flags(words: &[&str]) -> BTreeSet<String> {
    static FLAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^--[A-Za-z][A-Za-z-]{1,30}$").expect("a valid pattern"));
    let behind = words.iter().position(|word| *word == "--").unwrap_or(words.len());
    let name = |word: &&str| word.split('=').next().filter(|flag| FLAG.is_match(flag)).map(str::to_owned);
    let own = words[..behind].iter().filter_map(name);
    own.chain(words[behind..].iter().filter_map(name).map(|flag| format!("-- {flag}"))).collect()
}

/// Flags of one letter, alone or a few together. A longer run, or one that
/// repeats a letter, may be a value: `-uroot`.
fn letters(words: &[&str]) -> BTreeSet<String> {
    let flag = |word: &&&str| {
        let run = word.strip_prefix('-').unwrap_or_default();
        (1..=3).contains(&run.len()) && run.chars().enumerate().all(|(at, letter)| letter.is_ascii_alphabetic() && !run[..at].contains(letter))
    };
    words.iter().take_while(|word| **word != "--").filter(flag).map(|word| (*word).to_owned()).collect()
}

/// The files and values among the words of a command.
fn matter(words: &[&str]) -> BTreeSet<String> {
    words.iter().filter(|word| !word.starts_with('-') && word.contains(char::is_alphabetic)).map(|word| (*word).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_sessions::shell;

    fn order(script: &str) -> Option<Order> {
        Order::parse(&shell::parse(script).0[0].words, "")
    }

    fn shown(script: &str) -> Option<String> {
        order(script).map(|order| order.display())
    }

    #[test]
    fn only_the_name_of_a_command_is_kept() {
        for (script, name) in [
            ("npm run test -- --grep 'a secret'", "npm test"),
            ("API_KEY=abc123 timeout 60 pnpm --filter web run test:unit src/a.ts 2>&1", "pnpm --filter web test:unit"),
            ("npm run lint > out.txt", "npm run lint"),
            ("npx -y jest --token=abc", "npx jest"),
            ("uv run pytest tests/a.py", "uv run pytest"),
            ("python3 -m pytest -x", "python3 -m pytest"),
            ("curl -H 'Authorization: Bearer abc' https://user:pw@example.com", "curl"),
            ("make -C api check V=1", "make -C api check"),
            ("cargo +nightly test --test end_to_end", "cargo test --test end_to_end"),
        ] {
            assert_eq!(shown(script).as_deref(), Some(name), "{script}");
        }
    }

    #[test]
    fn a_name_that_may_be_a_secret_is_refused() {
        for script in [
            "npm run https://user:pw@example.com/x",
            "make user:pw@example.com",
            "npm run sk-9f8e7d6c5b4a3210",
            "pnpm --filter=$TOKEN test",
            "npm run deploy/ghp1a2b3c4d5e6f7a8b9c0d1e2f",
            "sudo-9f8e7d6c5b4a3210 x",
        ] {
            assert_eq!(shown(script), None, "{script}");
        }
    }

    #[test]
    fn a_display_reads_back_as_itself() {
        for text in ["cd web && pnpm test:unit", "npm run lint", "uv run pytest", "pnpm --filter web test", "make -C api check"] {
            assert_eq!(Order::from_display(text).unwrap().display(), text);
        }
    }

    #[test]
    fn purposes_may_differ_in_detail_but_not_in_kind() {
        let same = |a: &str, b: &str| order(a).unwrap().same_purpose(&order(b).unwrap());
        assert!(same("npm test", "pnpm test:unit") && same("npm run typecheck", "npx tsc --noEmit") && same("npm start", "npm run serve"));
        assert!(same("cargo test --test auth", "cargo test --test auth_flow"));
        assert!(!same("npm run test:unit", "npm run test:e2e") && !same("npm test", "npm run build") && !same("npm test", "ls"));
        assert!(!same("cargo test --test auth", "npm run auth"));
    }

    #[test]
    fn knows_what_the_project_defines() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| std::fs::write(dir.path().join(file), text).unwrap();
        std::fs::create_dir(dir.path().join("web")).unwrap();
        write("package.json", r#"{"scripts":{"test:unit":"x"},"devDependencies":{"drizzle-kit":"1"}}"#);
        write("Makefile", "CC := gcc\nall check: dep\n\techo\n");
        write("justfile", "set shell := ['sh']\n@fmt arg='x':\n  echo\n");
        write("Taskfile.yml", "version: '3'\ntasks:\n  lint:\n    cmds: [x]\n");
        let stands = |text: &str| Order::from_display(text).unwrap().stands(dir.path());
        for there in ["pnpm test:unit", "npm run test:unit", "cd web && npm run test:unit", "make check", "just fmt", "task lint"] {
            assert_eq!(stands(there), Some(true), "{there}");
        }
        for gone in ["npm test", "pnpm test:e2e", "cd api && npm run test:unit", "make CC", "make test", "just lint", "task test", "./scripts/x.sh"] {
            assert_eq!(stands(gone), Some(false), "{gone}");
        }
        for unknown in ["pnpm drizzle-kit", "pnpm tsc", "npm start", "pnpm install", "pnpm --filter web test", "uv run pytest", "python3", ".venv/bin/pytest"] {
            assert_eq!(stands(unknown), None, "{unknown}");
        }
        write("Makefile", "include common.mk\n");
        assert_eq!(stands("make test"), None, "another file may define it");
    }
}
