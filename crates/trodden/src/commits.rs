//! The commits a talk led to: found in what its calls answered, and shown
//! only while git still has them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

use agent_sessions::words::{cut, hide, line};
use agent_sessions::{Action, EventKind, Session, actions, pages, shell};
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git;
use crate::miss::{folder, normalize};
use crate::repo::Repo;

/// How long a start may wait for git to say which of them it still has.
const PATIENCE: Duration = Duration::from_secs(1);
/// A commit that was made again keeps its date. One with the same subject this many seconds away is another one.
const NEAR: i64 = 10 * 60;
/// So many of one talk are looked for, and so many of them told.
const LOOKED: usize = 5;
const TOLD: usize = 3;

/// A commit as the session saw it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Commit {
    pub at: String,
    /// The repository inside a folder of projects, or nothing for the project itself.
    pub place: String,
    /// As much of it as the answer showed. Empty when git was told to be quiet.
    pub hash: String,
    pub subject: String,
}

/// The commits that one call made.
pub fn made(session: &Session, at: usize, repo: &Repo) -> Vec<Commit> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let cwd = session.cwd_at(at).cloned().unwrap_or_else(|| repo.to_path_buf());
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut subject = String::new();
    let own = name.to_lowercase().contains("commit");
    if !own && !speaks_of_commit(input) {
        return Vec::new();
    }
    if own {
        let place = ["path", "repo", "repo_path", "cwd", "directory"].iter().find_map(|key| input[key].as_str()).unwrap_or(".");
        dirs.push(cwd.join(place));
        subject = ["message", "title", "subject"].iter().find_map(|key| input[key].as_str()).unwrap_or_default().to_owned();
    } else {
        for command in actions(name, input).into_iter().filter_map(|action| if let Action::Shell { command } = action { Some(command) } else { None }) {
            for part in shell::parse(&command).0 {
                let Some(dir) = commits_in(&part, &cwd) else { continue };
                dirs.push(dir);
                subject = message(&part.words, &command).unwrap_or(subject);
            }
        }
    }
    let Some(last) = dirs.last() else { return Vec::new() };
    let Some((answer, failed)) = session.result_of(at) else { return Vec::new() };
    let mut seen = if own { named(answer) } else { shown(answer) };
    if seen.is_empty() && !failed && !subject.is_empty() {
        seen.push((String::new(), String::new()));
    }
    let time = session.events[at].at.clone().unwrap_or_default();
    let commit = |(at, (hash, told)): (usize, (String, String))| {
        let dir = normalize(dirs.get(at).unwrap_or(last));
        let place = repo.relative(&dir)?;
        let subject = if told.is_empty() { subject.lines().next().unwrap_or_default() } else { &told };
        Some(Commit { at: time.clone(), place: repo.owner(&place.to_string_lossy()), hash, subject: line(subject) })
    };
    seen.into_iter().enumerate().filter_map(commit).collect()
}

/// Most calls do not, and to read each command line takes time.
fn speaks_of_commit(input: &Value) -> bool {
    match input {
        Value::String(text) => text.contains("commit"),
        Value::Array(list) => list.iter().any(speaks_of_commit),
        Value::Object(fields) => fields.values().any(speaks_of_commit),
        _ => false,
    }
}

/// The folder in which a command makes a commit, when it is one that does.
fn commits_in(command: &shell::Simple, cwd: &Path) -> Option<PathBuf> {
    let mut words = command.words.iter().map(String::as_str);
    let mut dir = folder(cwd, command.cd.as_deref())?;
    if words.next()? != "git" {
        return None;
    }
    loop {
        match words.next()? {
            "commit" => return Some(dir),
            "-C" => dir = folder(&dir, words.next())?,
            "-c" => {
                words.next();
            }
            option if option.starts_with('-') => {}
            _ => return None,
        }
    }
}

/// What a commit was called, by its `-m`. One that comes from a heredoc stands in the script.
fn message(words: &[String], script: &str) -> Option<String> {
    static HEREDOC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"commit[^\n]*<<-?\s*['"]?\w+['"]?[^\n]*\n\s*([^\n]+)"#).expect("a valid pattern"));
    let at = words.iter().position(|word| word == "--message" || word.starts_with('-') && !word.starts_with("--") && word.ends_with('m'))?;
    let text = words.get(at + 1)?;
    if text.contains("$(") || text.contains('\u{1}') { HEREDOC.captures(script).map(|found| found[1].to_owned()) } else { Some(text.clone()) }
}

/// The commits in what git prints: `[main 1a2b3c4] Round the total once`.
fn shown(answer: &str) -> Vec<(String, String)> {
    static MADE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*\[[^\]\n]+ ([0-9a-f]{7,40})\] (.+)$").expect("a valid pattern"));
    MADE.captures_iter(answer).map(|found| (found[1].to_owned(), found[2].to_owned())).collect()
}

/// The commit that a tool of its own names in its answer.
fn named(answer: &str) -> Vec<(String, String)> {
    static HASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)"?\b(?:commit|sha|hash|oid)(?:[_ ]?(?:sha|hash|id|oid))?"?\s*[:=]?\s*"?([0-9a-f]{7,40})\b"#).expect("a valid pattern"));
    let known = shown(answer);
    if !known.is_empty() {
        return known;
    }
    HASH.captures(answer).map(|found| (found[1].to_owned(), String::new())).into_iter().collect()
}

/// A commit as git has it today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// The name of its repository in a folder of several.
    place: String,
    hash: String,
    at: i64,
    day: String,
    subject: String,
}

/// Size and time of the files that change with each commit, rebase, branch or tag.
type Stamp = Vec<(u64, SystemTime)>;

/// What git said about the commits of one repository, which holds until that repository changes.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Page {
    stamp: Stamp,
    said: Vec<(Commit, Option<Kept>)>,
}

/// The stamp of a repository. A linked worktree has none, and git is asked each time.
fn stamp(repo: &Path) -> Option<Stamp> {
    let of = |name: &str| {
        let about = repo.join(".git").join(name).metadata().ok()?;
        Some((about.len(), about.modified().ok()?))
    };
    let log = of("logs/HEAD")?;
    Some(std::iter::once(log).chain(["packed-refs", "refs/heads", "refs/tags"].into_iter().filter_map(of)).collect())
}

/// What git still has of some commits.
#[derive(Debug, Default)]
pub struct Standing(BTreeMap<Commit, Kept>);

impl Standing {
    /// Asks each repository that has changed since the last time once about all the commits these talks made there.
    pub fn of<'a>(root: &Path, talks: impl Iterator<Item = &'a [Commit]>) -> Self {
        let mut places: BTreeMap<&str, BTreeSet<&Commit>> = BTreeMap::new();
        for commit in talks.flat_map(|commits| &commits[commits.len().saturating_sub(LOOKED)..]) {
            places.entry(&commit.place).or_default().insert(commit);
        }
        if places.is_empty() {
            return Self::default();
        }
        let file = pages::store("trodden-commits", root);
        let mut book: BTreeMap<String, Page> = std::fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let known = |place: &str, commits: &BTreeSet<&Commit>| {
            let page = book.get(place)?;
            let same = stamp(&root.join(place))? == page.stamp && commits.iter().all(|commit| page.said.iter().any(|(known, _)| known == *commit));
            same.then(|| page.said.clone())
        };
        let (old, new): (Vec<_>, Vec<_>) = places.into_iter().map(|(place, commits)| (known(place, &commits), place, commits)).partition(|(known, ..)| known.is_some());
        let end = Instant::now() + PATIENCE;
        let asked: Vec<(String, Page)> = new.into_par_iter().map(|(_, place, commits)| (place.to_owned(), Page { stamp: stamp(&root.join(place)).unwrap_or_default(), said: still(root, place, &commits, end) })).collect();
        let said = old.into_iter().filter_map(|(said, ..)| said).flatten().chain(asked.iter().flat_map(|(_, page)| page.said.clone()));
        let standing = Self(said.filter_map(|(commit, kept)| Some((commit, kept?))).collect());
        // What was cut short is not known, and without the store git is only asked again.
        if !asked.is_empty() && Instant::now() < end {
            book.extend(asked);
            if let Err(error) = serde_json::to_string(&book).map_err(Into::into).and_then(|text| pages::write(&file, &text)) {
                eprintln!("trodden-commits: {error:#}");
            }
        }
        standing
    }

    /// The commits of one talk on one line, the newest first.
    pub fn line(&self, commits: &[Commit]) -> Option<String> {
        let mut kept: Vec<&Kept> = Vec::new();
        for commit in commits.iter().rev().filter_map(|commit| self.0.get(commit)) {
            // One that was made again was seen twice, and one in many repositories is told once.
            if !kept.iter().any(|known| known.hash == commit.hash || known.subject == commit.subject) {
                kept.push(commit);
            }
        }
        let more = kept.len().saturating_sub(TOLD);
        let more = if more > 0 { format!("; and {more} more") } else { String::new() };
        let told: Vec<String> = kept.iter().take(TOLD).map(|kept| format!("{}{} {} {}", kept.hash.get(..7).unwrap_or(&kept.hash), kept.place, kept.day, kept.subject)).collect();
        (!told.is_empty()).then(|| told.join("; ") + &more)
    }
}

/// Those of the commits that a branch or a tag still leads to. One that was
/// rebased or amended is known by its subject and its date.
fn still(root: &Path, place: &str, commits: &BTreeSet<&Commit>, end: Instant) -> Vec<(Commit, Option<Kept>)> {
    // The commits are in the order of their time. A clock may differ a little from that of the log.
    let Some(first) = commits.first().and_then(|commit| seconds(&commit.at)) else { return Vec::new() };
    let since = format!("--since={}", first - NEAR);
    let log = git::output(&root.join(place), &["log", "--branches", "--remotes", "--tags", "HEAD", &since, "--date=short", "--format=%H%x09%at%x09%ad%x09%s"], end).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let own = place.rsplit('/').next().filter(|name| !name.is_empty()).map(|name| format!(" in {name}")).unwrap_or_default();
    let read = |line: &str| {
        let mut parts = line.splitn(4, '\t').map(str::to_owned);
        Some(Kept { place: own.clone(), hash: parts.next()?, at: parts.next()?.parse().ok()?, day: parts.next()?, subject: cut(&hide(&parts.next()?), 100) })
    };
    let kept: Vec<Kept> = log.lines().filter_map(read).collect();
    let find = |commit: &Commit| {
        let subject = cut(&hide(&commit.subject), 100);
        let own = kept.iter().find(|kept| !commit.hash.is_empty() && kept.hash.starts_with(&commit.hash));
        let again = || {
            let at = seconds(&commit.at)?;
            kept.iter().filter(|kept| kept.subject == subject && (kept.at - at).abs() <= NEAR).min_by_key(|kept| (kept.at - at).abs())
        };
        own.or_else(again).cloned()
    };
    commits.iter().map(|commit| ((*commit).clone(), find(commit))).collect()
}

/// A time of a log as git counts it, in seconds since the first of 1970.
fn seconds(at: &str) -> Option<i64> {
    let number = |from: usize, to: usize| at.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    // March is the first month, so that a leap day is the last of its year.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + (month * 153 + 2) / 5 + day - 719_469;
    let zone = at.get(19..).and_then(|rest| rest.rfind(['+', '-']).map(|sign| &rest[sign..]));
    let zone = zone.and_then(|zone| Some((zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?) * if zone.starts_with('-') { -60 } else { 60 }));
    Some(days * 86_400 + number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)? - zone.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use agent_sessions::Event;
    use serde_json::json;

    use super::*;

    fn call(name: &str, input: Value, answer: &str, error: bool) -> Vec<Commit> {
        let event = |kind| Event { cwd: None, at: Some("2026-12-01T10:00:00.120Z".into()), kind };
        let events = vec![event(EventKind::Call { id: "c".into(), name: name.into(), input }), event(EventKind::Result { call: "c".into(), text: answer.into(), error })];
        let session = Session { agent: "claude".into(), id: "s".into(), cwd: Some("/repo".into()), sidechain: false, conversation: None, events };
        made(&session, 0, &Repo::open(Path::new("/repo")))
    }

    #[test]
    fn a_commit_is_read_from_the_answer_or_from_its_message() {
        let run = |command: &str, answer: &str, error: bool| call("Bash", json!({ "command": command }), answer, error).into_iter().map(|commit| (commit.hash, commit.subject)).collect::<Vec<_>>();
        let one = |hash: &str, subject: &str| vec![(hash.to_owned(), subject.to_owned())];
        assert_eq!(run("git add . && git commit -m \"Round once\"", "[main 1a2b3c4] Round once\n 1 file changed", false), one("1a2b3c4", "Round once"));
        assert_eq!(run("git commit -F note.txt", "[main (root-commit) 1a2b3c4] Begin\n", false), one("1a2b3c4", "Begin"));
        assert_eq!(run("git -C /repo -c user.name=dev commit -qam 'Round once'", "", false), one("", "Round once"));
        assert_eq!(run("git commit -q -m \"$(cat <<'EOF'\nRound once\n\nThe tax was off.\nEOF\n)\"", "", false), one("", "Round once"));
        assert!(run("git commit -m 'Round once'", "nothing to commit", true).is_empty());
        assert!(run("git log --grep commit", "commit 1a2b3c4", false).is_empty());
        assert!(run("git -C /other commit -m 'Round once'", "[main 1a2b3c4] Round once", false).is_empty(), "that is another project");
    }

    #[test]
    fn a_tool_of_its_own_says_what_it_committed() {
        let full = "4eaf6b5dbe1fb58ad98b9f03f00000000000000a";
        let answer = json!({ "snapshot": "c5".repeat(32), "commit": full }).to_string();
        let made = call("mcp__repo__git_commit", json!({ "path": "/repo", "message": "Round once\n\nThe tax was off." }), &answer, false);
        assert_eq!((made[0].hash.as_str(), made[0].subject.as_str()), (full, "Round once"));
    }

    #[test]
    fn a_time_is_read_with_its_zone() {
        assert_eq!(seconds("2026-12-27T14:18:04.123Z"), Some(1_798_381_084));
        assert_eq!(seconds("2026-12-27T17:18:04+03:00"), Some(1_798_381_084));
        assert_eq!(seconds("yesterday"), None);
    }

    #[test]
    fn only_what_git_still_has_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let run = std::process::Command::new("git").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_AUTHOR_DATE", "2026-12-01T10:00:00Z").env("GIT_COMMITTER_DATE", "2026-12-01T10:00:00Z")
                .arg("-C").arg(dir.path()).args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]).args(args).output().unwrap();
            String::from_utf8(run.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        let commit = |subject: &str| {
            git(&["commit", "-q", "--allow-empty", "-m", subject]);
            Commit { at: "2026-12-01T10:00:02Z".into(), place: String::new(), hash: git(&["rev-parse", "HEAD"]), subject: subject.into() }
        };
        let first = commit("Begin");
        let again = commit("Round once");
        git(&["commit", "-q", "--amend", "--allow-empty", "-m", "Round once", "-m", "The tax was off."]);
        let gone = commit("Try a cache");
        git(&["reset", "-q", "--hard", "HEAD~1"]);
        let quiet = Commit { hash: String::new(), ..again.clone() };
        let commits = [first.clone(), again.clone(), quiet, gone.clone()];
        let line = Standing::of(dir.path(), std::iter::once(&commits[..])).line(&commits).unwrap();
        let now = git(&["rev-parse", "HEAD"]);
        assert_eq!(line, format!("{} 2026-12-01 Round once; {} 2026-12-01 Begin", &now[..7], &first.hash[..7]));
        assert!(!again.hash.starts_with(&now[..7]), "it was made again");
        assert_eq!(Standing::of(dir.path(), std::iter::once(&commits[3..])).line(&commits[3..]), None);
    }
}
