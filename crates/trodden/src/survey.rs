//! Adds up misses across sessions into the lines agents keep walking.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::process::Command;

use agent_sessions::map_sessions;
use serde::Serialize;

use crate::miss::{Kind, Miss, footprint, misses, tokens};

/// One thing agents wanted, walked by one or more sessions.
#[derive(Debug, Serialize)]
pub struct Line {
    pub kind: Kind,
    /// The guess most sessions made.
    pub wanted: String,
    /// Other spellings of the same guess.
    pub also: Vec<String>,
    pub landing: Option<String>,
    /// The landing shares no word with the guess: only the crowd shows it.
    pub by_crowd: bool,
    pub sessions: usize,
    pub agents: BTreeSet<String>,
    /// Extra tool calls spent, over all sessions.
    pub calls: usize,
    pub bytes: usize,
    /// The path existed once: agents remember an older layout.
    pub ghost: bool,
}

#[derive(Debug, Serialize)]
pub struct Survey {
    pub sessions: usize,
    pub unreadable: usize,
    pub agents: BTreeMap<String, usize>,
    pub lines: Vec<Line>,
}

/// One session's misses, and every file it opened.
struct Walk {
    agent: String,
    misses: Vec<Miss>,
    footprint: BTreeSet<String>,
}

pub fn survey(repo: &Path) -> Survey {
    let (walks, unreadable) = map_sessions(repo, |session| {
        let walk = Walk { agent: session.agent.clone(), misses: misses(session, repo), footprint: footprint(session, repo) };
        // A session that only stood above the repository says nothing about it.
        let inside = session.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(repo));
        (inside || !walk.misses.is_empty()).then_some(walk)
    });
    let mut agents = BTreeMap::new();
    for walk in &walks {
        *agents.entry(walk.agent.clone()).or_default() += 1;
    }
    Survey { sessions: walks.len(), unreadable, agents, lines: lines(&walks, repo, &deleted(repo)) }
}

/// `src/lib/Auth.ts`, `**/auth*` and `auth` are one question: where is auth?
pub fn subject(kind: Kind, wanted: &str) -> (bool, String) {
    let name = Path::new(wanted).file_name().map_or(wanted.into(), |name| name.to_string_lossy());
    let stem = name.split('.').find(|part| !tokens(part).is_empty()).unwrap_or_default();
    let words = tokens(stem).into_iter().collect::<Vec<_>>().join(" ");
    let command = kind == Kind::Command;
    // Without a telling word the guess stands for itself.
    (command, if words.is_empty() || command { wanted.to_owned() } else { words })
}

/// A folder nearly every project has. What walkers opened next says what they
/// were after that day, not what the folder is called here.
fn commonplace(wanted: &str) -> bool {
    let name = wanted.trim_end_matches(['/', '*']).rsplit('/').next().unwrap_or_default();
    matches!(name, "src" | "lib" | "libs" | "app" | "apps" | "packages" | "source" | "sources" | "server" | "client" | "components" | "utils" | "test" | "tests" | "docs")
}

/// The file most of these walkers opened and few of the others did. A file
/// everybody opens is a crossroads, not an answer.
fn crowd(walks: &[Walk], here: &BTreeMap<usize, Vec<&Miss>>) -> Option<String> {
    let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
    for found in here.values() {
        let stops: BTreeSet<&str> = found.iter().flat_map(|miss| &miss.visited).map(|stop| stop.path.as_str()).collect();
        for stop in stops {
            *votes.entry(stop).or_default() += 1;
        }
    }
    let others: Vec<&Walk> = walks.iter().enumerate().filter(|(at, _)| !here.contains_key(at)).map(|(_, walk)| walk).collect();
    // Whoever gave up without opening anything has no vote.
    let arrived = here.values().filter(|found| found.iter().any(|miss| !miss.visited.is_empty())).count();
    let score = |path: &str, count: usize| {
        let elsewhere = others.iter().filter(|walk| walk.footprint.contains(path)).count();
        count as f64 / arrived as f64 - elsewhere as f64 / others.len().max(1) as f64
    };
    votes
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(path, count)| (score(path, count), path))
        .filter(|(score, _)| *score >= 0.5)
        .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(a.1)))
        .map(|(_, path)| path.to_owned())
}

fn most_common<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    // The first name wins a tie.
    counts.into_iter().rev().max_by_key(|(_, count)| *count).map(|(name, _)| name.to_owned())
}

fn lines(walks: &[Walk], repo: &Path, ghosts: &HashSet<String>) -> Vec<Line> {
    let mut groups: BTreeMap<(bool, String), BTreeMap<usize, Vec<&Miss>>> = BTreeMap::new();
    for (at, walk) in walks.iter().enumerate() {
        for miss in &walk.misses {
            // Someone has built it since, so the guess is right now.
            if miss.kind == Kind::Path && repo.join(&miss.wanted).exists() {
                continue;
            }
            groups.entry(subject(miss.kind, &miss.wanted)).or_default().entry(at).or_default().push(miss);
        }
    }
    let mut out: Vec<Line> = groups.into_values().filter_map(|here| line(walks, &here, repo, ghosts)).collect();
    out.sort_by(|a, b| (b.sessions, b.landing.is_some(), b.calls).cmp(&(a.sessions, a.landing.is_some(), a.calls)).then_with(|| a.wanted.cmp(&b.wanted)));
    out
}

fn line(walks: &[Walk], here: &BTreeMap<usize, Vec<&Miss>>, repo: &Path, ghosts: &HashSet<String>) -> Option<Line> {
    let all = || here.values().flatten();
    // A real path says more than a pattern, so paths name the line.
    let kind = all().map(|miss| miss.kind).min()?;
    let wanted = most_common(all().filter(|miss| miss.kind == kind).map(|miss| miss.wanted.as_str()))?;
    let also: BTreeSet<&str> = all().map(|miss| miss.wanted.as_str()).filter(|name| *name != wanted).collect();
    let exists = |landing: &String| kind == Kind::Command || repo.join(landing).exists();
    let named = most_common(all().filter_map(|miss| miss.landing.as_deref())).filter(exists);
    let by_crowd = named.is_none();
    let landing = named.or_else(|| crowd(walks, here).filter(|landing| exists(landing) && !commonplace(&wanted)));
    // One session's spellings are one walk: count its longest, not their sum.
    let cost = |miss: &Miss| {
        let stop = miss.visited.iter().find(|stop| Some(&stop.path) == landing.as_ref());
        stop.map_or((miss.calls, miss.bytes), |stop| (stop.calls, stop.bytes))
    };
    let costs = here.values().filter_map(|found| found.iter().map(|miss| cost(miss)).max());
    let (calls, bytes) = costs.fold((0, 0), |sum, cost| (sum.0 + cost.0, sum.1 + cost.1));
    Some(Line {
        ghost: all().any(|miss| miss.kind == Kind::Path && ghosts.contains(&miss.wanted)),
        by_crowd: by_crowd && landing.is_some(),
        also: also.into_iter().map(str::to_owned).collect(),
        sessions: here.len(),
        agents: here.keys().map(|at| walks[*at].agent.clone()).collect(),
        kind,
        wanted,
        landing,
        calls,
        bytes,
    })
}

/// Files and folders the repository's history has deleted or moved away.
fn deleted(repo: &Path) -> HashSet<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["log", "--no-renames", "--diff-filter=D", "--name-only", "--relative", "--format="])
        .output();
    let mut out = HashSet::new();
    for line in output.iter().filter(|output| output.status.success()).flat_map(|output| output.stdout.split(|byte| *byte == b'\n')) {
        let path = String::from_utf8_lossy(line);
        for folder in Path::new(path.as_ref()).ancestors().filter(|folder| !folder.as_os_str().is_empty()) {
            out.insert(folder.to_string_lossy().into_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miss::Stop;

    fn miss(kind: Kind, wanted: &str, landing: Option<&str>, visited: &[&str]) -> Miss {
        let visited = visited.iter().enumerate().map(|(at, path)| Stop { path: (*path).into(), calls: at + 2, bytes: 100 }).collect();
        Miss { kind, wanted: wanted.into(), landing: landing.map(Into::into), visited, calls: 1, bytes: 10 }
    }

    fn walk(agent: &str, misses: Vec<Miss>) -> Walk {
        let footprint = misses.iter().flat_map(|miss| &miss.visited).map(|stop| stop.path.clone()).collect();
        Walk { agent: agent.into(), misses, footprint }
    }

    fn repo(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        dir
    }

    #[test]
    fn spellings_of_one_guess_become_one_line() {
        let dir = repo(&["guard-auth.ts", "built.ts"]);
        let found = lines(
            &[
                walk("claude", vec![miss(Kind::Path, "src/auth.ts", Some("guard-auth.ts"), &["guard-auth.ts"]), miss(Kind::Path, "built.ts", None, &[])]),
                walk("codex", vec![miss(Kind::Search, "**/auth*", None, &[]), miss(Kind::Path, "src/auth.ts", None, &[])]),
            ],
            dir.path(),
            &HashSet::from(["src/auth.ts".to_owned()]),
        );
        assert_eq!(found.len(), 1, "a guess that exists now is dropped");
        assert_eq!((found[0].wanted.as_str(), found[0].sessions, found[0].agents.len()), ("src/auth.ts", 2, 2));
        assert_eq!(found[0].also, ["**/auth*"]);
        assert!(found[0].ghost && !found[0].by_crowd);
    }

    #[test]
    fn the_crowd_finds_a_landing_with_another_name() {
        let dir = repo(&["gatekeeper.ts", "till.ts", "start.ts"]);
        let auth = || walk("a", vec![miss(Kind::Path, "auth.ts", None, &["start.ts", "gatekeeper.ts"])]);
        let pay = || walk("b", vec![miss(Kind::Path, "payment.ts", None, &["start.ts", "till.ts"])]);
        let found = lines(&[auth(), pay(), auth(), pay()], dir.path(), &HashSet::new());
        let landings: Vec<_> = found.iter().map(|line| (line.wanted.as_str(), line.landing.as_deref().unwrap(), line.by_crowd)).collect();
        assert_eq!(landings, [("auth.ts", "gatekeeper.ts", true), ("payment.ts", "till.ts", true)], "start.ts is a crossroads");
        assert_eq!(found[0].calls, 6, "the cost runs until the landing");
    }

    #[test]
    fn a_commonplace_folder_gets_no_sign() {
        let dir = repo(&["till.ts"]);
        let look = |wanted| walk("a", vec![miss(Kind::Path, wanted, None, &["till.ts"])]);
        let landing = |wanted| lines(&[look(wanted), look(wanted)], dir.path(), &HashSet::new())[0].landing.clone();
        assert_eq!((landing("src"), landing("web/components/")), (None, None));
        assert_eq!(landing("src/payment.ts").as_deref(), Some("till.ts"));
    }

    #[test]
    fn one_walker_is_no_crowd() {
        let dir = repo(&["gatekeeper.ts"]);
        let found = lines(&[walk("a", vec![miss(Kind::Path, "auth.ts", None, &["gatekeeper.ts"])])], dir.path(), &HashSet::new());
        assert_eq!(found[0].landing, None);
    }
}
