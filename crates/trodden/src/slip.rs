//! Finds commands that were wrong in themselves, and the ones that did the
//! same work a moment later. A test that fails because of the code is no slip.

use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions, shell};
use regex::Regex;
use serde_json::Value;

use crate::miss::{WINDOW, folder, normalize, tokens};
use crate::order::Order;
use crate::repo::Repo;

/// A command that could not work here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slip {
    pub wanted: String,
    /// The command of the same purpose that worked next.
    pub landing: Option<String>,
    pub calls: usize,
    pub bytes: usize,
    pub when: When,
    /// The call's own id: a resumed session repeats it.
    pub call: String,
}

/// A command that did start, under every name it could have failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub names: Vec<String>,
    pub when: When,
}

/// A place in a session, and the time when the log knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub at: usize,
    pub time: Option<String>,
}

#[derive(Debug)]
enum Fault {
    /// No script, target or subcommand of this name.
    Name,
    /// The program is not installed.
    Program,
    /// The project wants another package manager.
    Manager,
    /// No such flag; it is kept as it was typed.
    Flag(String),
}

fn patterns(list: &[&str]) -> Vec<Regex> {
    list.iter().map(|pattern| Regex::new(pattern).expect("a valid pattern")).collect()
}

static NO_NAME: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    patterns(&[
        r#"Missing script: "?([\w:.@/-]+)"?"#,
        r#"Script not found "([\w:.@/-]+)""#,
        r#"Couldn't find a script named "([\w:.@/-]+)""#,
        r#"Command "([\w:.@/-]+)" not found"#,
        r#"Unknown command: "([\w:.@/-]+)""#,
        r"No rule to make target ['`]([\w:./-]+)'",
        r"[Jj]ustfile does not contain recipe [`']([\w:./-]+)[`']",
        r"no (?:test|bin|example|bench) target named `([\w-]+)`",
        r#"Task "([\w:./-]+)" (?:does not exist|not found)"#,
        r"no such (?:sub)?command: `([\w-]+)`",
    ])
});

static NO_PROGRAM: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    patterns(&[
        r"(?m)\bcommand not found: ([\w.+/-]+)\s*$",
        r"(?m)(?:^|[\s/])(?:ba|z|da)?sh: (?:line )?(?:\d+: )?([\w.+/-]+): (?:command )?not found\s*$",
        r"(?m)python[\w.]*: No module named ([\w.]+)",
    ])
});

static NO_FLAG: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    patterns(&[
        r"unexpected argument '--([\w-]+)",
        r#"(?i)\b(?:unknown|unrecognized|invalid) (?:option|argument|flag)s?:? ['"`]?(?:--)?([A-Za-z][\w-]+)"#,
        r#"Option "(?:--)?([\w-]+)" was replaced"#,
    ])
});

static OTHER_MANAGER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"This project is configured to use (?:npm|pnpm|yarn|bun)\b|This project's package\.json defines "packageManager""#).expect("a valid pattern"));

/// Words of a failure that a pipe or a later command may have hidden.
static TROUBLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:\w*error|errors|fail|fails|failed|failures?|fatal|panicked|not found|no such|cannot|usage:)\b").expect("a valid pattern"));
static NO_TROUBLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:0|no) (?:errors?|failed|failures?|fail)\b|\bfail(?:ed|ures)?:? 0\b").expect("a valid pattern"));
/// The call says nothing about its command: refused, cut short, or still going.
static UNFINISHED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bdenied\b|rejected|doesn't want to|interrupted|timed out|running in (?:the )?background|blocked|requires? approval|be checked before it runs|permission to use").expect("a valid pattern"));

fn says(patterns: &[Regex], text: &str, name: &str) -> bool {
    patterns.iter().any(|pattern| pattern.captures_iter(text).any(|hit| &hit[1] == name))
}

/// Why this order could not work, when the output says so.
fn fault(order: &Order, text: &str) -> Option<Fault> {
    let flag = NO_FLAG.iter().flat_map(|pattern| pattern.captures_iter(text)).find_map(|hit| order.flag(hit.get(1)?.as_str()));
    if let Some(flag) = flag {
        return Some(Fault::Flag(flag.to_owned()));
    }
    if order.name.as_deref().is_some_and(|name| says(&NO_NAME, text, name)) {
        return Some(Fault::Name);
    }
    if order.is_manager() && OTHER_MANAGER.is_match(text) {
        return Some(Fault::Manager);
    }
    (says(&NO_PROGRAM, text, order.program()) || (!order.is_plain() && order.name.is_none() && says(&NO_PROGRAM, text, &order.tool))).then_some(Fault::Program)
}

fn wanted(order: &Order, fault: &Fault) -> String {
    match fault {
        Fault::Flag(flag) => order.with_flag(flag),
        Fault::Name | Fault::Manager | Fault::Program => order.display(),
    }
}

/// What a command may destroy, publish or skip. Someone decided that once; a
/// sign would have every later agent do it.
const RISKY: &[&str] = &[
    "dangerously", "delete", "deploy", "destroy", "drop", "force", "hard", "insecure", "prod", "production", "publish", "purge", "release", "reset", "skip",
    "unsafe", "verify", "wipe",
];

/// The command to learn when `next` is what `failed` should have been.
fn answers(failed: &Order, fault: &Fault, next: &Order) -> Option<String> {
    // A command may be meant to deploy, but no flag that dares is worth a sign.
    let meant = tokens(&failed.display());
    let dares = |shown: &String| tokens(shown).iter().any(|word| RISKY.contains(&word.as_str()) && !meant.contains(word));
    answer(failed, fault, next).filter(|shown| !dares(shown))
}

fn answer(failed: &Order, fault: &Fault, next: &Order) -> Option<String> {
    let shown = next.display();
    if let Fault::Flag(flag) = fault {
        return next.instead_of(failed, flag).map(|flag| next.with_flag(flag));
    }
    let swapped = || next.is_manager() && next.program() != failed.program() && next.name == failed.name && next.folder == failed.folder;
    let fits = match fault {
        Fault::Manager => swapped(),
        Fault::Program if failed.is_manager() => swapped(),
        Fault::Program => next.program() != failed.program() && failed.same_tool(next) || failed.same_purpose(next),
        Fault::Name | Fault::Flag(_) => failed.same_purpose(next),
    };
    (fits && shown != failed.display()).then_some(shown)
}

/// The orders of one call inside `repo`, and whether each one's own end shows.
struct Line {
    orders: Vec<(Order, bool)>,
    /// Nothing in it that only a real shell could follow.
    simple: bool,
}

fn line(session: &Session, at: usize, repo: &Repo) -> Option<Line> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return None };
    let scripts: Vec<String> = actions(name, input).into_iter().filter_map(|action| if let Action::Shell { command } = action { Some(command) } else { None }).collect();
    let [script] = scripts.as_slice() else { return None };
    let mut cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    // Codex names the folder beside the command.
    let parsed = input.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
    if let Some(dir) = parsed.as_ref().unwrap_or(input).get("workdir").and_then(Value::as_str) {
        cwd = cwd.join(dir);
    }
    let (commands, _) = shell::parse(script);
    let control = |word: &str| matches!(word, "if" | "then" | "else" | "for" | "while" | "until" | "do" | "case" | "function" | "!" | "{" | "[" | "[[") || word.starts_with('(') || word.ends_with(')');
    let simple = !script.contains("$(") && !script.contains('`') && !commands.iter().any(|command| command.words.iter().any(|word| word.starts_with('(')) || control(&command.words[0]));
    let script = script.trim();
    let hidden = script.contains([';', '\n']) || script.contains("||") || script.ends_with('&') || script.replace("&&", "").contains("& ");
    let orders = commands.iter().enumerate().filter(|(_, command)| !command.piped).filter_map(|(at, command)| {
        let dir = normalize(&folder(&cwd, command.cd.as_deref())?);
        let inside = repo.relative(&dir)?.to_string_lossy().into_owned();
        let words: Vec<String> = command.words.iter().map(|word| word.trim_matches(['(', ')']).to_owned()).filter(|word| !word.is_empty()).collect();
        let shows = !hidden && !commands.get(at + 1).is_some_and(|next| next.piped);
        Some((Order::parse(&words, &inside)?, shows))
    });
    Some(Line { orders: orders.collect(), simple })
}

/// The commands of the call at `at` that could not work.
pub fn slipped(session: &Session, at: usize, repo: &Repo) -> Vec<String> {
    let mut out: Vec<String> = faults(session, at, repo).iter().map(|(order, fault)| wanted(order, fault)).collect();
    out.dedup();
    out
}

fn faults(session: &Session, at: usize, repo: &Repo) -> Vec<(Order, Fault)> {
    let Some((text, _)) = session.result_of(at) else { return Vec::new() };
    let Some(line) = line(session, at, repo).filter(|line| line.simple) else { return Vec::new() };
    // Then the message may come from another machine.
    if line.orders.iter().any(|(order, _)| matches!(order.program(), "ssh" | "docker" | "podman" | "kubectl")) {
        return Vec::new();
    }
    line.orders.into_iter().filter_map(|(order, _)| fault(&order, text).map(|fault| (order, fault))).collect()
}

/// The orders of a call that surely worked.
fn worked(session: &Session, at: usize, repo: &Repo) -> Vec<Order> {
    let Some((text, false)) = session.result_of(at) else { return Vec::new() };
    let Some(line) = line(session, at, repo).filter(|line| line.simple) else { return Vec::new() };
    if UNFINISHED.is_match(text) || line.orders.iter().any(|(order, _)| fault(order, text).is_some()) {
        return Vec::new();
    }
    let calm = || !text.trim().is_empty() && !TROUBLE.is_match(&NO_TROUBLE.replace_all(text, ""));
    line.orders.into_iter().filter(|(_, shows)| *shows || calm()).map(|(order, _)| order).collect()
}

/// Every slip in a session, and every command that did start.
pub fn slips(session: &Session, repo: &Repo) -> (Vec<Slip>, Vec<Run>) {
    let mut slips: Vec<Slip> = Vec::new();
    let mut runs = Vec::new();
    for (at, event) in session.events.iter().enumerate() {
        let EventKind::Call { id, .. } = &event.kind else { continue };
        let Some((text, error)) = session.result_of(at) else { continue };
        let Some(line) = line(session, at, repo) else { continue };
        let when = When { at, time: event.at.clone() };
        let faults = if line.simple { faults(session, at, repo) } else { Vec::new() };
        // After a failure the rest of the line may never have started.
        let stopped = error && (!faults.is_empty() || UNFINISHED.is_match(text) || NO_PROGRAM.iter().any(|pattern| pattern.is_match(text)));
        if !stopped {
            let failed: Vec<String> = faults.iter().map(|(order, fault)| wanted(order, fault)).collect();
            let names: Vec<String> = line.orders.iter().flat_map(|(order, _)| order.names()).filter(|name| !failed.contains(name) && !faults.iter().any(|(order, _)| order.names().contains(name))).collect();
            if !names.is_empty() {
                runs.push(Run { names, when: when.clone() });
            }
        }
        for (order, fault) in faults {
            let name = wanted(&order, &fault);
            let known = slips.iter().position(|slip| slip.wanted == name);
            if known.is_some_and(|known| slips[known].landing.is_some()) {
                continue;
            }
            let (landing, calls, bytes) = follow(session, at, repo, &order, &fault);
            match known {
                Some(known) => {
                    let slip = &mut slips[known];
                    (slip.landing, slip.calls, slip.bytes) = (landing, slip.calls + calls, slip.bytes + bytes);
                }
                None => slips.push(Slip { wanted: name, landing, calls, bytes, when: when.clone(), call: id.clone() }),
            }
        }
    }
    (slips, runs)
}

/// The next command of the same purpose that worked, before the user spoke again.
fn follow(session: &Session, at: usize, repo: &Repo, failed: &Order, fault: &Fault) -> (Option<String>, usize, usize) {
    let mut calls = 1;
    let first = session.result_of(at).map_or(0, |(text, _)| text.len());
    let mut bytes = first;
    for next in at + 1..session.events.len() {
        match &session.events[next].kind {
            EventKind::User(_) | EventKind::Compaction => break,
            EventKind::Call { .. } => {
                if calls > WINDOW {
                    break;
                }
                if let Some(landing) = worked(session, next, repo).iter().find_map(|order| answers(failed, fault, order)) {
                    return (Some(landing), calls, bytes);
                }
                calls += 1;
                bytes += session.result_of(next).map_or(0, |(text, _)| text.len());
            }
            _ => {}
        }
    }
    (None, 1, first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use agent_sessions::Event;
    use serde_json::json;

    const REPO: &str = "/r";

    fn session(calls: &[(&str, &str, bool)]) -> Session {
        let mut events = Vec::new();
        for (at, (command, text, error)) in calls.iter().enumerate() {
            let id = at.to_string();
            events.push(EventKind::Call { id: id.clone(), name: "Bash".into(), input: json!({ "command": command }) });
            events.push(EventKind::Result { call: id, text: (*text).into(), error: *error });
        }
        let events = events.into_iter().map(|kind| Event { cwd: Some(REPO.into()), at: None, kind }).collect();
        Session { agent: "x".into(), id: "s".into(), cwd: Some(REPO.into()), sidechain: false, conversation: None, events }
    }

    fn learned(calls: &[(&str, &str, bool)]) -> Vec<(String, Option<String>)> {
        slips(&session(calls), &Repo::open(Path::new(REPO))).0.into_iter().map(|slip| (slip.wanted, slip.landing)).collect()
    }

    fn pair(wanted: &str, landing: &str) -> Vec<(String, Option<String>)> {
        vec![(wanted.into(), Some(landing.into()))]
    }

    #[test]
    fn a_wrong_command_lands_on_the_one_that_worked() {
        const NPM: &str = "Exit code 1\nnpm error Missing script: \"test\"";
        for (failed, text, next, wanted, landing) in [
            ("npm test", NPM, "pnpm test:unit", "npm test", "pnpm test:unit"),
            ("cd web && npm test 2>&1 | tail -5", NPM, "cd web && pnpm test:unit", "cd web && npm test", "cd web && pnpm test:unit"),
            ("pytest -x", "(eval):1: command not found: pytest", "uv run pytest tests/a.py", "pytest", "uv run pytest"),
            ("python a.py", "bash: line 1: python: command not found", "python3 a.py", "python", "python3"),
            ("python3 -m pytest", "/usr/bin/python3: No module named pytest", "uv run pytest", "python3 -m pytest", "uv run pytest"),
            ("yarn build", "sh: yarn: command not found", "npm run build", "yarn build", "npm run build"),
            ("npm install x", "This project is configured to use pnpm", "pnpm install", "npm install", "pnpm install"),
            ("cargo test --nocapture", "error: unexpected argument '--nocapture' found", "cargo test -- --nocapture", "cargo test --nocapture", "cargo test -- --nocapture"),
            ("pnpm jest --testPathPattern=a", "Option \"testPathPattern\" was replaced by \"--testPathPatterns\".", "pnpm jest --testPathPatterns=a", "pnpm jest --testPathPattern", "pnpm jest --testPathPatterns"),
        ] {
            assert_eq!(learned(&[(failed, text, true), ("cat package.json", "{}", false), (next, "3 passed, 0 failed", false)]), pair(wanted, landing), "{failed}");
        }
    }

    #[test]
    fn a_sign_never_leads_to_a_command_that_dares_more() {
        for (failed, text, next) in [
            ("npm run db", "npm error Missing script: \"db\"", "npm run db:reset"),
            ("npm run web", "npm error Missing script: \"web\"", "npm run deploy:web"),
            ("git push --skip-verify", "error: unknown option `skip-verify'", "git push --no-verify"),
        ] {
            assert_eq!(learned(&[(failed, text, true), (next, "done", false)]), [(failed.to_owned(), None)], "{next}");
        }
        let deploy = ("npm run deploy", "npm error Missing script: \"deploy\"", true);
        assert_eq!(learned(&[deploy, ("npm run deploy:web", "done", false)]), pair("npm run deploy", "npm run deploy:web"), "it was meant");
    }

    #[test]
    fn a_failure_of_the_code_teaches_nothing() {
        for text in ["Exit code 1\nTests: 1 failed, 3 passed", "error[E0425]: cannot find value `x`", "sh: vite: command not found", "npm error Missing script: \"build:css\""] {
            assert!(learned(&[("npm test", text, true), ("pnpm test:unit", "ok", false)]).is_empty(), "{text}");
        }
        // Reading about a failure is not one.
        assert!(learned(&[("ssh box pytest; pytest", "bash: line 1: pytest: command not found", true), ("uv run pytest", "ok", false)]).is_empty());
        assert!(learned(&[("cat ci.log", "npm error Missing script: \"test\"", false), ("pnpm test", "ok", false)]).is_empty());
    }

    #[test]
    fn a_doubtful_answer_is_no_answer() {
        const LOST: (&str, &str, bool) = ("npm test", "npm error Missing script: \"test\"", true);
        for next in [
            ("pnpm test:unit", "1 failed", true),
            ("pnpm test:unit 2>&1 | tail -3", "Tests: 1 failed", false),
            ("pnpm test:unit; echo done", "Error: no config\ndone", false),
            ("pnpm test:unit", "Command running in background with ID: 1", false),
            ("out=$(pnpm test:unit)", "", false),
            ("pnpm build", "ok", false),
            ("ls", "a", false),
        ] {
            assert_eq!(learned(&[LOST, next]), [("npm test".to_owned(), None)], "{next:?}");
        }
        assert_eq!(learned(&[LOST, ("pnpm test:unit 2>&1 | tail -3", "5 passed, 0 failed", false)]), pair("npm test", "pnpm test:unit"));
    }

    #[test]
    fn nothing_but_the_names_is_learned() {
        let found = learned(&[
            ("TOKEN=hunter2 npm run e2e -- --key=hunter2", "npm error Missing script: \"e2e\"", true),
            ("TOKEN=hunter2 pnpm test:e2e https://me:hunter2@example.com --key hunter2", "ok", false),
        ]);
        assert_eq!(found, pair("npm run e2e", "pnpm test:e2e"));
    }

    #[test]
    fn a_command_that_started_is_remembered() {
        let (_, runs) = slips(&session(&[("npm test", "1 failed", true), ("npm run lint && npm run x", "Missing script: \"lint\"", true), ("npm run y", "Permission denied", true), ("npm run z; echo $?", "This Bash command contains multiple operations. The following part requires approval: echo $?", true)]), &Repo::open(Path::new(REPO)));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].names, ["npm test", "npm"]);
    }
}
