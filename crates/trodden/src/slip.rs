//! Finds commands that were wrong in themselves, and the ones that did the
//! same work a moment later. A test that fails because of the code is no slip.

use std::sync::LazyLock;

use agent_sessions::shell::{self, Simple};
use agent_sessions::{Action, EventKind, Session, actions};
use regex::{Captures, Regex};
use serde_json::Value;

use crate::miss::{WINDOW, folder, normalize, tokens};
use crate::order::{MANAGERS, Order};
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
    /// Some command here has no such flag, and the output does not say which.
    Doubt,
}

fn patterns(list: &[&str]) -> Vec<Regex> {
    list.iter().map(|pattern| Regex::new(pattern).expect("a valid pattern")).collect()
}

/// How each tool says that it has no such script, target or subcommand.
static NO_NAME: LazyLock<Vec<(&[&str], Vec<Regex>)>> = LazyLock::new(|| {
    vec![
        (
            MANAGERS,
            patterns(&[
                r#"Missing script: "?([\w:.@/-]+)"?"#,
                r#"Script not found "([\w:.@/-]+)""#,
                r#"Couldn't find a script named "([\w:.@/-]+)""#,
                r#"Command "([\w:.@/-]+)" not found"#,
                r#"Unknown command: "([\w:.@/-]+)""#,
            ]),
        ),
        (&["make"], patterns(&[r"No rule to make target ['`]([\w:./-]+)'"])),
        (&["just"], patterns(&[r"[Jj]ustfile does not contain recipe [`']([\w:./-]+)[`']"])),
        (&["cargo"], patterns(&[r"no (?:test|bin|example|bench) target named `([\w-]+)`", r"no such (?:sub)?command: `([\w-]+)`"])),
        (&["task"], patterns(&[r#"Task "([\w:./-]+)" (?:does not exist|not found)"#])),
    ]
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
        r"unexpected argument '--?([\w-]+)",
        r"unknown switch `([A-Za-z])'",
        r"unknown shorthand flag: '([A-Za-z])' in -",
        r#"(?i)\b(?:unknown|unrecognized|invalid|illegal) (?:option|argument|flag)s?:? ['"`]?-([A-Za-z])(?:['"`\s]|$)"#,
        r#"(?i)\b(?:unknown|unrecognized|invalid) (?:option|argument|flag)s?:? ['"`]?(?:--)?([A-Za-z][\w-]+)"#,
        r#"Option "(?:--)?([\w-]+)" was replaced"#,
    ])
});

/// How the C library says it, for the program it names: `cat: illegal option -- A`.
static NO_LETTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?m)^(?:\S*/)?([\w.+-]+): (?:illegal|invalid|unknown|unrecognized) option -- ['"`]?([A-Za-z])['"]?\s*$"#).expect("a valid pattern"));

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

/// Why an order of this line could not work, when the output says so.
fn fault(line: &Line, order: &Order, text: &str) -> Option<Fault> {
    if never_ran(order, text) {
        return None;
    }
    let letter = || NO_LETTER.captures_iter(text).filter(|hit| hit[1] == order.tool).find_map(|hit| order.flag(&hit[2]));
    if let Some(flag) = letter() {
        return Some(Fault::Flag(flag));
    }
    let mut doubt = false;
    for hit in NO_FLAG.iter().flat_map(|pattern| pattern.captures_iter(text)) {
        let Some(flag) = order.flag(&hit[1]) else { continue };
        match blames(line, order, text, &hit) {
            Some(true) => return Some(Fault::Flag(flag)),
            Some(false) => {}
            None => doubt = true,
        }
    }
    if doubt {
        return Some(Fault::Doubt);
    }
    if order.piped {
        return None;
    }
    if order.name.as_deref().is_some_and(|name| NO_NAME.iter().any(|(programs, patterns)| programs.contains(&order.program()) && says(patterns, text, name))) {
        return Some(Fault::Name);
    }
    if order.is_manager() && OTHER_MANAGER.is_match(text) {
        return Some(Fault::Manager);
    }
    (says(&NO_PROGRAM, text, order.program()) || (!order.is_plain() && order.name.is_none() && says(&NO_PROGRAM, text, &order.tool))).then_some(Fault::Program)
}

/// Whether a message about an unknown flag is about this order, which has the
/// flag. Few of them name their program, so `None` says that it may be about
/// another command of the line.
fn blames(line: &Line, order: &Order, text: &str, hit: &Captures) -> Option<bool> {
    let found = hit.get(0).expect("the whole match");
    let start = text[..found.start()].rfind('\n').map_or(0, |at| at + 1);
    let speaker = text[start..].split(':').next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    // Only git puts a name between these two quotes.
    let git = found.as_str().contains('`') && text[hit.get(1).map_or(0, |name| name.end())..].starts_with('\'');
    let speaks = |other: &Order| other.tool == speaker || (git && other.tool == "git");
    let having = || line.orders.iter().map(|(other, _)| other).filter(|other| other.flag(&hit[1]).is_some());
    let named = having().any(speaks);
    if named && !speaks(order) {
        return Some(false);
    }
    let own = order.with_flag(&hit[1]);
    let alone = having().filter(|other| !named || speaks(other)).all(|other| other.with_flag(&hit[1]) == own);
    (alone && (named || !line.others.iter().any(|word| is_flag(word, &hit[1])))).then_some(true)
}

/// Whether a typed word is the flag of this name, or holds its letter.
fn is_flag(word: &str, name: &str) -> bool {
    match word.strip_prefix("--") {
        Some(long) => long.split('=').next() == Some(name),
        None => name.len() == 1 && word.starts_with('-') && word.contains(name),
    }
}

/// Whether the program that was to start it is not installed. Then the output
/// says nothing about the command behind it.
fn never_ran(order: &Order, text: &str) -> bool {
    order.wrappers.iter().any(|wrapper| says(&NO_PROGRAM, text, wrapper))
}

fn wanted(order: &Order, fault: &Fault) -> String {
    match fault {
        Fault::Flag(flag) => order.with_flag(flag),
        Fault::Name | Fault::Manager | Fault::Program | Fault::Doubt => order.display(),
    }
}

/// What a command may destroy, publish or skip. Someone decided that once; a
/// sign would have every later agent do it.
const RISKY: &[&str] = &[
    "dangerously", "delete", "deploy", "destroy", "drop", "force", "hard", "insecure", "prod", "production", "publish", "purge", "release", "reset", "skip",
    "unsafe", "verify", "wipe",
];

/// The same for a flag alone: these words write where the command only read.
const WRITES: &[&str] = &["amend", "apply", "clean", "commit", "discard", "exec", "fix", "install", "move", "output", "overwrite", "place", "prune", "push", "remove", "update", "upgrade", "write"];

/// Whether a flag of one letter only changes what is read or shown. The letter
/// itself does not tell, so only those of well-known tools are ever taught.
fn is_harmless(order: &Order, letter: char) -> bool {
    // In one tool or another: forced, deleting, unchecked or unasked.
    if matches!(letter, 'f' | 'd' | 'D' | 'k' | 'y') {
        return false;
    }
    match order.tool.as_str() {
        "cat" | "ls" | "grep" | "egrep" | "fgrep" | "rg" | "ag" | "head" | "tail" | "wc" | "cut" | "tr" | "nl" | "od" | "hexdump" | "strings" | "stat" | "du" | "df" | "ps" | "diff" | "comm" | "uniq" | "jq" => true,
        // `-o` names a file to write.
        "sort" | "tree" => !matches!(letter, 'o' | 'R'),
        "sed" => matches!(letter, 'E' | 'l' | 'n' | 'r' | 's' | 'u' | 'z'),
        "date" => matches!(letter, 'I' | 'j' | 'r' | 'R' | 'u' | 'v'),
        "git" => match order.name.as_deref() {
            // `git grep -O` opens what it finds.
            Some("blame" | "describe" | "diff" | "grep" | "log" | "ls-files" | "ls-tree" | "rev-parse" | "shortlog" | "show" | "status") => letter != 'O',
            // Neither touches a branch that exists.
            Some("switch") => letter == 'c',
            Some("checkout") => letter == 'b',
            _ => false,
        },
        _ => false,
    }
}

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
        let meant = tokens(flag);
        let harmless = |flag: &&str| match flag.strip_prefix('-').filter(|letters| letters.chars().all(char::is_alphabetic)) {
            Some(letters) => letters.chars().all(|letter| is_harmless(next, letter)),
            None => !tokens(flag).iter().any(|word| WRITES.contains(&word.as_str()) && !meant.contains(word)),
        };
        return next.instead_of(failed, flag).filter(harmless).map(|flag| next.with_flag(flag));
    }
    if next.piped {
        return None;
    }
    let swapped = || next.is_manager() && next.program() != failed.program() && next.name == failed.name && next.folder == failed.folder;
    let fits = match fault {
        Fault::Manager => swapped(),
        Fault::Program if failed.is_manager() => swapped(),
        Fault::Program => next.program() != failed.program() && failed.same_tool(next) || failed.same_purpose(next),
        Fault::Name => failed.same_purpose(next),
        Fault::Flag(_) | Fault::Doubt => false,
    };
    (fits && shown != failed.display()).then_some(shown)
}

/// The orders of one call inside `repo`, and whether each one's own end shows.
struct Line {
    orders: Vec<(Order, bool)>,
    /// The words of the commands that are left out there.
    others: Vec<String>,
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
    // The parser leaves it out, but without it nothing behind it runs.
    let sudo = script.split_whitespace().any(|word| word == "sudo");
    let order = |at: usize, command: &Simple| {
        let dir = normalize(&folder(&cwd, command.cd.as_deref())?);
        let inside = repo.relative(&dir)?.to_string_lossy().into_owned();
        let words: Vec<String> = command.words.iter().map(|word| word.trim_matches(['(', ')']).to_owned()).filter(|word| !word.is_empty()).collect();
        let shows = !hidden && !commands.get(at + 1).is_some_and(|next| next.piped);
        let mut order = Order::parse(&words, &inside)?;
        order.wrappers.extend(sudo.then(|| "sudo".to_owned()));
        for at in (1..=at).rev().take_while(|at| commands[*at].piped) {
            order.fed_by(&commands[at - 1].words);
        }
        Some((order, shows))
    };
    let (mut orders, mut others) = (Vec::new(), Vec::new());
    for (at, command) in commands.iter().enumerate() {
        match order(at, command) {
            Some(order) => orders.push(order),
            None => others.extend(command.words.iter().cloned()),
        }
    }
    Some(Line { orders, others, simple })
}

/// The commands of the call at `at` that could not work.
pub fn slipped(session: &Session, at: usize, repo: &Repo) -> Vec<String> {
    let (Some((text, _)), Some(line)) = (session.result_of(at), line(session, at, repo)) else { return Vec::new() };
    let mut out: Vec<String> = faults(&line, text).iter().filter(|(_, fault)| !matches!(fault, Fault::Doubt)).map(|(order, fault)| wanted(order, fault)).collect();
    out.dedup();
    out
}

fn faults<'a>(line: &'a Line, text: &str) -> Vec<(&'a Order, Fault)> {
    // Then the message may come from another machine.
    if !line.simple || line.orders.iter().any(|(order, _)| matches!(order.program(), "ssh" | "docker" | "podman" | "kubectl")) {
        return Vec::new();
    }
    line.orders.iter().filter_map(|(order, _)| fault(line, order, text).map(|fault| (order, fault))).collect()
}

/// The orders of a call that surely worked.
fn worked(session: &Session, at: usize, repo: &Repo) -> Vec<Order> {
    let Some((text, false)) = session.result_of(at) else { return Vec::new() };
    let Some(line) = line(session, at, repo).filter(|line| line.simple) else { return Vec::new() };
    if UNFINISHED.is_match(text) || line.orders.iter().any(|(order, _)| fault(&line, order, text).is_some()) {
        return Vec::new();
    }
    let calm = || !text.trim().is_empty() && !TROUBLE.is_match(&NO_TROUBLE.replace_all(text, ""));
    line.orders.into_iter().filter(|(order, shows)| (*shows || calm()) && !never_ran(order, text)).map(|(order, _)| order).collect()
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
        let faults = faults(&line, text);
        // After a failure the rest of the line may never have started.
        let stopped = error && (!faults.is_empty() || UNFINISHED.is_match(text) || NO_PROGRAM.iter().any(|pattern| pattern.is_match(text)));
        if !stopped {
            let failed: Vec<String> = faults.iter().map(|(order, fault)| wanted(order, fault)).collect();
            let names: Vec<String> = line.orders.iter().filter(|(order, shows)| !never_ran(order, text) && (*shows || !order.hushed)).flat_map(|(order, _)| order.names()).filter(|name| !failed.contains(name) && !faults.iter().any(|(order, _)| order.names().contains(name))).collect();
            if !names.is_empty() {
                runs.push(Run { names, when: when.clone() });
            }
        }
        for (order, fault) in faults.into_iter().filter(|(_, fault)| !matches!(fault, Fault::Doubt)) {
            let name = wanted(order, &fault);
            let known = slips.iter().position(|slip| slip.wanted == name);
            if known.is_some_and(|known| slips[known].landing.is_some()) {
                continue;
            }
            let (landing, calls, bytes) = follow(session, at, repo, order, &fault);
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
            EventKind::User(_) | EventKind::Notice(_) | EventKind::Compaction { .. } => break,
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
    fn a_flag_of_one_letter_is_a_flag_too() {
        for (failed, text, next, wanted, landing) in [
            ("cat -A a.ts", "cat: illegal option -- A\nusage: cat [-belnstuv]", "cat -vet a.ts", "cat -A", "cat -vet"),
            ("sed -n 1,5p a.ts | cat -A | head -3", "cat: illegal option -- A", "sed -n 2,9p a.ts | cat -et", "cat -A", "cat -et"),
            ("grep -Pn x a.ts", "grep: invalid option -- P", "grep -En x a.ts", "grep -P", "grep -En"),
            ("sort -V a.txt", "sort: invalid option -- 'V'", "sort --version-sort a.txt", "sort -V", "sort --version-sort"),
            ("git log -Z a.ts", "error: unknown switch `Z'", "git log -p a.ts", "git log -Z", "git log -p"),
        ] {
            assert_eq!(learned(&[(failed, text, true), (next, "a", false)]), pair(wanted, landing), "{failed}");
        }
        let cat = |next: &str| learned(&[("cat -A a.ts", "cat: illegal option -- A", true), (next, "a", false)]);
        for next in ["cat -vet b.ts", "cat a.ts", "cat -v -e a.ts", "cat -Av a.ts", "head -vet a.ts"] {
            assert_eq!(cat(next), [("cat -A".to_owned(), None)], "{next}");
        }
        // Another program on the line has the flag, a file only speaks of it.
        assert_eq!(learned(&[("cat -A a.ts; ls -A", "cat: illegal option -- A", false)]), [("cat -A".to_owned(), None)]);
        assert!(learned(&[("cat -A notes.txt", "it said: cat: illegal option -- A once", false)]).is_empty());
    }

    #[test]
    fn no_risky_flag_of_one_letter_is_taught() {
        for (failed, letter, next) in [
            ("git push -z origin", "z", "git push -f origin"),
            ("git clean -z src", "z", "git clean -fx src"),
            ("rm -z src", "z", "rm -r src"),
            ("rm -z src", "z", "rm -vf src"),
            ("git branch -z old", "z", "git branch -D old"),
            ("git commit -z a.ts", "z", "git commit -n a.ts"),
            ("curl -z example.com", "z", "curl -sk example.com"),
            ("sed -r s/a/b/ a.ts", "r", "sed -Ei s/a/b/ a.ts"),
        ] {
            let program = failed.split(' ').next().unwrap();
            let found = learned(&[(failed, &format!("{program}: illegal option -- {letter}"), true), (next, "ok", false)]);
            assert_eq!(found.iter().map(|(_, landing)| landing.clone()).collect::<Vec<_>>(), [None], "{next}");
        }
    }

    #[test]
    fn a_letter_is_taught_only_where_it_is_known_to_be_harmless() {
        for (failed, letter, next) in [
            ("git switch -b x", "b", "git switch -C x"),
            ("git switch -B x", "B", "git switch -C x"),
            ("git checkout -c x", "c", "git checkout -B x"),
            ("git branch -z old", "z", "git branch -M old"),
            ("git clean -z src", "z", "git clean -X src"),
            ("git stash -z src", "z", "git stash -u src"),
            ("sed -z s/a/b/ a.ts", "z", "sed -I s/a/b/ a.ts"),
            ("yq -w .a a.yml", "w", "yq -i .a a.yml"),
            ("sort -z a.txt", "z", "sort -o a.txt"),
            ("sed -z s/a/b/ a.ts", "z", "sed --in-place s/a/b/ a.ts"),
            ("biome -z a.ts", "z", "biome --write a.ts"),
        ] {
            assert_eq!(learned(&[(failed, &format!("error: unknown switch `{letter}'"), true), (next, "ok", false)]).pop().unwrap().1, None, "{next}");
        }
        let switch = learned(&[("git switch -b x", "error: unknown switch `b'", true), ("git switch -c x", "Switched to a new branch 'x'", false)]);
        assert_eq!(switch, pair("git switch -b", "git switch -c"));
    }

    #[test]
    fn a_flag_is_put_down_to_the_command_that_lacks_it() {
        const GIT: &str = "error: unknown switch `b'\nusage: git switch";
        let wanted = |command: &str, text: &str| learned(&[(command, text, false)]).into_iter().map(|(wanted, _)| wanted).collect::<Vec<_>>();
        for (command, text, blamed) in [
            ("git switch -b x; ls -b a.txt", GIT, &["git switch -b"][..]),
            ("ls -b a.txt; git switch -b x", GIT, &["git switch -b"]),
            ("git switch -b x; git branch -b y", GIT, &[]),
            ("mkdir -p out && npx vitest -p a.ts", "error: unknown option '-p'", &[]),
            ("mkdir -p out && npx vitest -p a.ts", "vitest: unknown option '-p'", &["npx vitest -p"]),
            ("vitest -p a.ts; vitest -p b.ts", "error: unknown option '-p'", &["vitest -p"]),
            ("foo --all; bar --all", "error: unknown option '--all'", &[]),
            ("foo --all; bar --most", "error: unknown option '--all'", &["foo --all"]),
            ("cd /elsewhere && foo -p; cd /r && bar -p", "error: unknown option '-p'", &[]),
        ] {
            assert_eq!(wanted(command, text), blamed, "{command}");
        }
        let runs = slips(&session(&[("git switch -b x; ls -b a.txt; pwd", GIT, false), ("mkdir -p out; foo -p a", "error: unknown option '-p'", false)]), &Repo::open(Path::new(REPO))).1;
        let names: Vec<String> = runs.into_iter().flat_map(|run| run.names).collect();
        assert!(names.contains(&"ls -b".to_owned()) && !names.iter().any(|name| name.starts_with("git") || name.starts_with("foo") || name.starts_with("mkdir")), "{names:?}");
    }

    #[test]
    fn a_missing_name_is_put_down_to_the_tool_that_says_so() {
        for (command, text, blamed) in [
            ("npm run check; make check", "npm error Missing script: \"check\"", "npm run check"),
            ("npm run check; make check", "make: *** No rule to make target 'check'.  Stop.", "make check"),
            ("just check; cargo check", "error: Justfile does not contain recipe `check`", "just check"),
        ] {
            assert_eq!(learned(&[(command, text, false)]), [(blamed.to_owned(), None)], "{command}");
        }
    }

    #[test]
    fn a_command_behind_a_missing_wrapper_never_ran() {
        let runs = |command: &str, text: &str| slips(&session(&[(command, text, false)]), &Repo::open(Path::new(REPO))).1.into_iter().flat_map(|run| run.names).collect::<Vec<_>>();
        assert!(runs("timeout 60 npm start 2>&1 | tail -5", "(eval):1: command not found: timeout").is_empty());
        assert_eq!(runs("gtimeout 9 npm start; npm run x", "zsh: command not found: gtimeout\nok"), ["npm run x", "npm"]);
        assert_eq!(runs("timeout 60 npm start; foo", "zsh: command not found: foo"), ["npm start", "npm"]);
        assert!(runs("cat -A a.ts 2>/dev/null | head -3; ls > /dev/null 2>&1", "a").is_empty(), "nobody would have seen it fail");
        assert_eq!(runs("npm start 2>/dev/null", "a"), ["npm start", "npm"], "its end shows");
    }

    #[test]
    fn a_command_that_started_is_remembered() {
        let (_, runs) = slips(&session(&[("npm test", "1 failed", true), ("npm run lint && npm run x", "Missing script: \"lint\"", true), ("npm run y", "Permission denied", true), ("npm run z; echo $?", "This Bash command contains multiple operations. The following part requires approval: echo $?", true)]), &Repo::open(Path::new(REPO)));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].names, ["npm test", "npm"]);
    }
}
