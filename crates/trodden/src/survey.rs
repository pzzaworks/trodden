//! Adds up misses across sessions into the lines agents keep walking.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::thread::{Scope, ScopedJoinHandle};

use agent_sessions::{EventKind, map_sessions};
use serde::{Deserialize, Serialize};

use crate::closed::{self, refused, rules};
use crate::git;
use crate::miss::{Kind, Miss, commonplace, footprint, misses, owner, telling, tokens};
use crate::moves::moves;
use crate::order::{stands, works_again};
use crate::repo::Repo;
use crate::slip::{Run, Slip, When, slips};
use crate::stop;

/// One thing agents wanted, walked by one or more sessions.
#[derive(Debug, Serialize)]
pub struct Line {
    pub kind: Kind,
    /// The guess most sessions made.
    pub wanted: String,
    /// Other spellings of the same guess.
    pub also: Vec<String>,
    pub landing: Option<String>,
    /// The landing is where git says the wanted path went.
    pub moved: bool,
    /// The landing shares no word with the guess: only the crowd shows it.
    pub by_crowd: bool,
    /// Sessions that made the guess. For a command with a landing, only those
    /// that made this very correction.
    pub sessions: usize,
    /// Which sessions these are, to count them once across lines.
    #[serde(skip)]
    pub walkers: BTreeSet<usize>,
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
    /// Old paths whose place today git knows, wanted by an agent or not.
    #[serde(serialize_with = "count")]
    pub moves: BTreeMap<String, String>,
    /// How often zsh did not start a command, when the owner should hear of it.
    pub stopped: Option<Stopped>,
    /// Commands the agent's settings refuse, the most often tried first.
    pub closed: Vec<Closed>,
}

/// Commands that zsh stopped because a pattern matched no file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stopped {
    pub commands: usize,
    pub conversations: usize,
    /// The agents it happened to. Another one may run its commands in bash.
    pub agents: BTreeSet<String>,
}

/// A command refused by a rule, and the conversations that ran into it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Closed {
    pub command: String,
    pub conversations: usize,
}

fn count<S: serde::Serializer>(moves: &BTreeMap<String, String>, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_u64(moves.len() as u64)
}

/// One conversation's misses, and every file it opened.
#[derive(Clone, Default)]
struct Walk {
    agent: String,
    misses: Vec<Miss>,
    footprint: BTreeSet<String>,
    slips: Vec<Slip>,
    runs: Vec<Run>,
    /// Commands that never started, for each call. A copy has the same calls.
    stopped: BTreeMap<Call, usize>,
    refused: BTreeMap<Call, Vec<String>>,
}

/// A call's own id and time.
type Call = (String, Option<String>);

pub fn survey(repo: &Repo) -> Survey {
    // Git answers while the sessions are read: both take their time.
    let (parts, unreadable, (moves, ghosts)) = std::thread::scope(|scope| {
        let histories = Histories { repo, asked: Mutex::default() };
        histories.ask(scope, String::new());
        let (parts, unreadable) = read(repo, |walk| {
            for miss in walk.misses.iter().filter(|miss| miss.kind == Kind::Path) {
                histories.ask(scope, repo.owner(&miss.wanted));
            }
        });
        (parts, unreadable, histories.answers())
    });
    let walks = conversations(parts);
    let mut agents = BTreeMap::new();
    for walk in &walks {
        *agents.entry(walk.agent.clone()).or_default() += 1;
    }
    Survey { sessions: walks.len(), unreadable, agents, lines: lines(&walks, repo, &ghosts, &moves), moves, stopped: halts(&walks).filter(|_| !stop::settled()), closed: closed(&walks) }
}

/// Every session that says something about `repo`, and how many could not be
/// read. `seen` hears of each one at once.
fn read(repo: &Repo, seen: impl Fn(&Walk) + Sync) -> (Vec<Part>, usize) {
    let rules = rules(repo);
    map_sessions(repo.checkouts(), |session| {
        let (slips, runs) = slips(session, repo);
        let calls = || session.events.iter().enumerate().filter_map(|(at, event)| if let EventKind::Call { id, .. } = &event.kind { Some((at, (id.clone(), event.at.clone()))) } else { None });
        let stopped = calls().map(|(at, call)| (call, stop::count(session, at, repo))).filter(|(_, count)| *count > 0).collect();
        // Another agent has settings of its own.
        let ruled = calls().filter(|_| session.agent == closed::AGENT && !rules.is_empty());
        let refused = ruled.map(|(at, call)| (call, refused(session, at, &rules))).filter(|(_, names)| !names.is_empty()).collect();
        let walk = Walk { agent: session.agent.clone(), misses: misses(session, repo), footprint: footprint(session, repo), slips, runs, stopped, refused };
        seen(&walk);
        // A session that only stood above the repository says nothing about it.
        let inside = session.cwd.as_deref().is_some_and(|cwd| repo.relative(cwd).is_some());
        (inside || !walk.misses.is_empty() || !walk.slips.is_empty() || !walk.stopped.is_empty()).then(|| Part { id: session.id.clone(), conversation: session.conversation().to_owned(), walk })
    })
}

/// What one setting would end, when more than one conversation met it.
fn halts(walks: &[Walk]) -> Option<Stopped> {
    let met: Vec<&Walk> = walks.iter().filter(|walk| !walk.stopped.is_empty()).collect();
    let agents = || met.iter().map(|walk| walk.agent.clone()).collect();
    (met.len() >= 2).then(|| Stopped { commands: met.iter().flat_map(|walk| walk.stopped.values()).sum(), conversations: met.len(), agents: agents() })
}

/// The commands that a rule refused in more than one conversation.
fn closed(walks: &[Walk]) -> Vec<Closed> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for walk in walks {
        for name in walk.refused.values().flatten().map(String::as_str).collect::<BTreeSet<_>>() {
            *counts.entry(name).or_default() += 1;
        }
    }
    let mut out: Vec<Closed> = counts.into_iter().filter(|(_, count)| *count >= 2).map(|(command, conversations)| Closed { command: command.to_owned(), conversations }).collect();
    out.sort_by_key(|closed| std::cmp::Reverse(closed.conversations));
    out
}

/// Where paths went, and which are gone.
type History = (BTreeMap<String, String>, HashSet<String>);

/// What git knows about this folder, and about each repository inside it where
/// a session missed a path. Every one is asked once.
struct Histories<'scope> {
    repo: &'scope Repo,
    asked: Mutex<BTreeMap<String, ScopedJoinHandle<'scope, History>>>,
}

impl<'scope> Histories<'scope> {
    fn ask(&self, scope: &'scope Scope<'scope, '_>, owner: String) {
        let repo = self.repo;
        let mut asked = self.asked.lock().expect("no thread stops while it asks");
        asked.entry(owner.clone()).or_insert_with(|| scope.spawn(move || history(repo, &owner)));
    }

    fn answers(self) -> History {
        let (mut moves, mut ghosts) = History::default();
        for asked in self.asked.into_inner().expect("no thread stops while it asks").into_values() {
            let (moved, gone) = asked.join().unwrap_or_default();
            moves.extend(moved);
            ghosts.extend(gone);
        }
        (moves, ghosts)
    }
}

/// The history of one repository, its paths as seen from the folder.
fn history(repo: &Repo, owner: &str) -> History {
    let place = repo.join(owner);
    let seen = |path: String| if owner.is_empty() { path } else { format!("{owner}/{path}") };
    let moves = moves(&place).into_iter().map(|(old, new)| (seen(old), seen(new))).collect();
    (moves, deleted(&place).into_iter().map(seen).collect())
}

/// What one transcript holds, and the names its conversation goes by.
struct Part {
    id: String,
    conversation: String,
    walk: Walk,
}

/// Puts the parts of each conversation together. Subagents look for what their
/// conversation looks for, so ten of them that guess alike are not ten
/// sessions, and neither is a resumed session that starts with a copy.
fn conversations(parts: Vec<Part>) -> Vec<Walk> {
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    // Each part points to an earlier one of the same conversation, or to itself.
    let mut first: Vec<usize> = Vec::new();
    for (at, Part { id, conversation, walk }) in parts.iter().enumerate() {
        first.push(at);
        // A Codex log is named after its time and its id; others name only the id.
        let name = |id: &str| (walk.agent.clone(), id.get(id.len().saturating_sub(36)..).unwrap_or(id).to_owned());
        let copied = walk.misses.iter().filter_map(|miss| miss.call.clone());
        let slipped = walk.slips.iter().filter_map(|slip| Some((slip.call.clone(), slip.when.time.clone()?)));
        let others = walk.stopped.keys().chain(walk.refused.keys()).filter_map(|(call, time)| Some((call.clone(), time.clone()?)));
        for key in [name(id), name(conversation)].into_iter().chain(copied).chain(slipped).chain(others) {
            let (own, other) = (root(&first, at), root(&first, *seen.entry(key).or_insert(at)));
            first[own.max(other)] = own.min(other);
        }
    }
    let mut walks: BTreeMap<usize, Walk> = BTreeMap::new();
    for (at, part) in parts.into_iter().enumerate() {
        match walks.entry(root(&first, at)) {
            Entry::Vacant(place) => {
                place.insert(part.walk);
            }
            Entry::Occupied(mut place) => {
                let walk = place.get_mut();
                walk.misses.extend(part.walk.misses);
                walk.footprint.extend(part.walk.footprint);
                walk.slips.extend(part.walk.slips);
                walk.runs.extend(part.walk.runs);
                walk.stopped.extend(part.walk.stopped);
                walk.refused.extend(part.walk.refused);
            }
        }
    }
    walks.into_values().collect()
}

fn root(first: &[usize], mut at: usize) -> usize {
    while first[at] != at {
        at = first[at];
    }
    at
}

/// `src/lib/Auth.ts`, `**/auth*` and `auth` are one question: where is auth?
/// In a folder of several repositories it is one question for each of them.
pub fn subject(repo: &Repo, kind: Kind, wanted: &str) -> (bool, String, String) {
    if kind == Kind::Command {
        return (true, String::new(), wanted.to_owned());
    }
    let name = Path::new(wanted).file_name().map_or(wanted.into(), |name| name.to_string_lossy());
    let words = tokens(if kind == Kind::Search { wanted } else { telling(&name) }).into_iter().collect::<Vec<_>>().join(" ");
    // Without a telling word the guess stands for itself.
    (false, owner(repo, kind, wanted), if words.is_empty() || commonplace(kind, wanted) { wanted.to_owned() } else { words })
}

/// The file that most of the answers pointed to. When two are named equally
/// often, the one named first is what the answer was about.
fn pointed(here: &BTreeMap<usize, Vec<&Miss>>) -> Option<String> {
    let mut votes: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut answered = 0;
    for found in here.values() {
        let named: BTreeSet<&str> = found.iter().flat_map(|miss| &miss.cited).map(String::as_str).collect();
        let first: BTreeSet<&str> = found.iter().filter_map(|miss| miss.cited.first()).map(String::as_str).collect();
        answered += usize::from(!named.is_empty());
        for path in named {
            let (all, before) = votes.entry(path).or_default();
            *all += 1;
            *before += usize::from(first.contains(path));
        }
    }
    let best = *votes.values().max()?;
    let mut leaders = votes.iter().filter(|(_, count)| **count == best);
    let (path, _) = leaders.next().filter(|_| leaders.next().is_none())?;
    (best.0 >= 2 && best.0 * 2 > answered).then(|| (*path).to_owned())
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
    let mut found: Vec<(f64, &str)> = votes.into_iter().filter(|(_, count)| *count >= 2).map(|(path, count)| (score(path, count), path)).filter(|(score, _)| *score >= 0.5).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Files that were always opened together do not say which one was meant,
    // and a wrong sign costs more than none.
    let tied = found.len() > 1 && found[0].0.total_cmp(&found[1].0).is_eq();
    found.first().filter(|_| !tied).map(|(_, path)| (*path).to_owned())
}

/// What each conversation says, once each.
fn votes<'a>(here: &BTreeMap<usize, Vec<&'a Miss>>, say: impl Fn(&'a Miss) -> Option<&'a str>) -> Vec<&'a str> {
    here.values().flat_map(|found| found.iter().filter_map(|miss| say(miss)).collect::<BTreeSet<_>>()).collect()
}

fn most_common<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    // The first name wins a tie.
    counts.into_iter().rev().max_by_key(|(_, count)| *count).map(|(name, _)| name.to_owned())
}

/// The commands that were wrong, each with the one command that most of the
/// sessions used instead. Two sessions have to agree on it: a wrong command is
/// run, not only read, so one session is not enough even for `--min 1`.
fn commands(walks: &[Walk], repo: &Path) -> Vec<Line> {
    let mut groups: BTreeMap<&str, BTreeMap<usize, &Slip>> = BTreeMap::new();
    for (at, walk) in walks.iter().enumerate() {
        for slip in &walk.slips {
            // One part of a conversation may have given up where another went on.
            let kept = groups.entry(&slip.wanted).or_default().entry(at).or_insert(slip);
            if kept.landing.is_none() {
                *kept = slip;
            }
        }
    }
    groups.into_iter().filter(|(wanted, here)| !ran_later(walks, wanted, here)).filter_map(|(wanted, here)| command(walks, wanted, here, repo)).collect()
}

/// Whether the command did run after it had failed. Then it was the moment
/// that was wrong, not the command. A log without times counts as later.
fn ran_later(walks: &[Walk], wanted: &str, here: &BTreeMap<usize, &Slip>) -> bool {
    let later = |walk: usize, run: &When| {
        here.iter().any(|(at, slip)| match (&run.time, &slip.when.time) {
            // The parts of one conversation count their calls separately.
            (Some(run), Some(slip)) if *at != walk || run != slip => run > slip,
            _ => *at != walk || run.at > slip.when.at,
        })
    };
    walks.iter().enumerate().any(|(at, walk)| walk.runs.iter().any(|run| run.names.iter().any(|name| name == wanted) && later(at, &run.when)))
}

fn command(walks: &[Walk], wanted: &str, mut here: BTreeMap<usize, &Slip>, repo: &Path) -> Option<Line> {
    let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
    for landing in here.values().filter_map(|slip| slip.landing.as_deref()) {
        *votes.entry(landing).or_default() += 1;
    }
    let all: usize = votes.values().sum();
    let landing = votes.into_iter().find(|(_, count)| *count >= 2 && count * 2 > all).map(|(landing, _)| landing.to_owned());
    if works_again(wanted, landing.as_deref(), repo) {
        return None;
    }
    let landing = landing.filter(|landing| stands(landing, repo));
    if landing.is_some() {
        here.retain(|_, slip| slip.landing == landing);
    }
    Some(Line {
        kind: Kind::Command,
        wanted: wanted.to_owned(),
        also: Vec::new(),
        landing,
        moved: false,
        by_crowd: false,
        sessions: here.len(),
        agents: here.keys().map(|at| walks[*at].agent.clone()).collect(),
        calls: here.values().map(|slip| slip.calls).sum(),
        bytes: here.values().map(|slip| slip.bytes).sum(),
        walkers: here.into_keys().collect(),
        ghost: false,
    })
}

fn lines(walks: &[Walk], repo: &Repo, ghosts: &HashSet<String>, moves: &BTreeMap<String, String>) -> Vec<Line> {
    let mut groups: BTreeMap<(bool, String, String), BTreeMap<usize, Vec<&Miss>>> = BTreeMap::new();
    for (at, walk) in walks.iter().enumerate() {
        for miss in &walk.misses {
            // Someone has built it since, so the guess is right now.
            if miss.kind == Kind::Path && repo.join(&miss.wanted).exists() {
                continue;
            }
            groups.entry(subject(repo, miss.kind, &miss.wanted)).or_default().entry(at).or_default().push(miss);
        }
    }
    let mut out: Vec<Line> = groups.into_values().filter_map(|here| line(walks, &here, repo, ghosts, moves)).collect();
    out.extend(commands(walks, repo));
    out.sort_by(|a, b| (b.sessions, b.landing.is_some(), b.calls).cmp(&(a.sessions, a.landing.is_some(), a.calls)).then_with(|| a.wanted.cmp(&b.wanted)));
    out
}

fn line(walks: &[Walk], here: &BTreeMap<usize, Vec<&Miss>>, repo: &Repo, ghosts: &HashSet<String>, moves: &BTreeMap<String, String>) -> Option<Line> {
    let all = || here.values().flatten();
    // A real path says more than a pattern, so paths name the line.
    let kind = all().map(|miss| miss.kind).min()?;
    let wanted = most_common(votes(here, |miss| (miss.kind == kind).then_some(miss.wanted.as_str())).into_iter())?;
    let also: BTreeSet<&str> = all().map(|miss| miss.wanted.as_str()).filter(|name| *name != wanted).collect();
    let exists = |landing: &String| repo.join(landing).exists();
    // What git saw is surer than where the sessions went.
    let moved = moves.get(&wanted).filter(|_| kind == Kind::Path).cloned();
    let was_moved = moved.is_some();
    let landings = votes(here, |miss| miss.landing.as_deref());
    // Sessions that meant different repositories agree on nothing.
    let agreed = landings.iter().map(|landing| repo.owner(landing)).collect::<BTreeSet<_>>().len() < 2;
    let named = moved.or_else(|| most_common(landings.into_iter()).filter(|landing| agreed && exists(landing)));
    let by_crowd = named.is_none();
    let landing = named.or_else(|| pointed(here).or_else(|| crowd(walks, here)).filter(|landing| exists(landing) && !commonplace(kind, &wanted)));
    // One session's spellings are one walk: count its longest, not their sum.
    let cost = |miss: &Miss| {
        let stop = miss.visited.iter().find(|stop| Some(&stop.path) == landing.as_ref());
        stop.map_or((miss.calls, miss.bytes), |stop| (stop.calls, stop.bytes))
    };
    let costs = here.values().filter_map(|found| found.iter().map(|miss| cost(miss)).max());
    let (calls, bytes) = costs.fold((0, 0), |sum, cost| (sum.0 + cost.0, sum.1 + cost.1));
    Some(Line {
        ghost: all().any(|miss| miss.kind == Kind::Path && ghosts.contains(&miss.wanted)),
        moved: was_moved,
        by_crowd: by_crowd && landing.is_some(),
        walkers: here.keys().copied().collect(),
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
    let output = git::command(repo, &["log", "--no-renames", "--diff-filter=D", "--name-only", "--relative", "--format="]).output();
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
        Miss { kind, wanted: wanted.into(), landing: landing.map(Into::into), visited, cited: Vec::new(), calls: 1, bytes: 10, call: None }
    }

    fn lines(walks: &[Walk], repo: &Path, ghosts: &HashSet<String>, moves: &BTreeMap<String, String>) -> Vec<Line> {
        super::lines(walks, &Repo::open(repo), ghosts, moves)
    }

    fn walk(agent: &str, misses: Vec<Miss>) -> Walk {
        let footprint = misses.iter().flat_map(|miss| &miss.visited).map(|stop| stop.path.clone()).collect();
        Walk { agent: agent.into(), misses, footprint, ..Walk::default() }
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
                walk("codex", vec![miss(Kind::Name, "**/auth*", None, &[]), miss(Kind::Path, "src/auth.ts", None, &[])]),
            ],
            dir.path(),
            &HashSet::from(["src/auth.ts".to_owned()]), &BTreeMap::new());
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
        let found = lines(&[auth(), pay(), auth(), pay()], dir.path(), &HashSet::new(), &BTreeMap::new());
        let landings: Vec<_> = found.iter().map(|line| (line.wanted.as_str(), line.landing.as_deref().unwrap(), line.by_crowd)).collect();
        assert_eq!(landings, [("auth.ts", "gatekeeper.ts", true), ("payment.ts", "till.ts", true)], "start.ts is a crossroads");
        assert_eq!(found[0].calls, 6, "the cost runs until the landing");
    }

    #[test]
    fn files_opened_together_are_told_apart_by_the_answer() {
        let dir = repo(&["till.ts", "till.test.ts", "tax.ts"]);
        let look = |cited: &[&str]| walk("a", vec![Miss { cited: cited.iter().map(|path| (*path).into()).collect(), ..miss(Kind::Path, "payment.ts", None, &["till.test.ts", "till.ts"]) }]);
        let landing = |walks: &[Walk]| lines(walks, dir.path(), &HashSet::new(), &BTreeMap::new())[0].landing.clone();
        let other = || walk("a", vec![]);
        assert_eq!(landing(&[look(&[]), look(&[]), other()]), None, "nothing tells the two apart");
        assert_eq!(landing(&[look(&["till.ts"]), look(&["till.ts", "till.test.ts"]), other()]).as_deref(), Some("till.ts"));
        assert_eq!(landing(&[look(&["till.ts", "tax.ts"]), look(&["till.ts", "tax.ts"])]).as_deref(), Some("till.ts"), "named first");
        assert_eq!(landing(&[look(&["till.ts"]), look(&["tax.ts"])]), None, "they disagree");
        assert_eq!(landing(&[look(&["tax.ts"]), look(&["tax.ts"])]).as_deref(), Some("tax.ts"), "nobody opened it");
    }

    #[test]
    fn a_commonplace_folder_gets_no_sign() {
        let dir = repo(&["till.ts"]);
        let look = |wanted| walk("a", vec![miss(Kind::Path, wanted, None, &["till.ts"])]);
        let landing = |wanted| lines(&[look(wanted), look(wanted)], dir.path(), &HashSet::new(), &BTreeMap::new())[0].landing.clone();
        assert_eq!((landing("src"), landing("web/components/")), (None, None));
        assert_eq!(landing("src/payment.ts").as_deref(), Some("till.ts"));
    }

    #[test]
    fn every_folder_has_its_own_readme() {
        let dir = repo(&["start.ts"]);
        let look = |wanted| walk("a", vec![miss(Kind::Path, wanted, None, &["start.ts"])]);
        let looks = ["data/README.md", "data/README.md", "notes/README.md", "web/.env", "tools/.env"].map(look);
        let found = lines(&looks, dir.path(), &HashSet::new(), &BTreeMap::new());
        let found: Vec<_> = found.iter().map(|line| (line.wanted.as_str(), line.sessions, line.landing.as_deref())).collect();
        assert_eq!(found, [("data/README.md", 2, None), ("notes/README.md", 1, None), ("tools/.env", 1, None), ("web/.env", 1, None)]);
    }

    #[test]
    fn repositories_in_one_folder_do_not_answer_for_each_other() {
        let dir = repo(&[]);
        for path in ["shop/.git", "blog/.git"] {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        std::fs::write(dir.path().join("shop/gatekeeper.ts"), "").unwrap();
        let shop = || walk("a", vec![miss(Kind::Path, "shop/auth.ts", None, &["shop/gatekeeper.ts"])]);
        let blog = || walk("a", vec![miss(Kind::Path, "blog/auth.ts", None, &[])]);
        let found = lines(&[shop(), blog(), shop(), blog()], dir.path(), &HashSet::new(), &BTreeMap::new());
        let found: Vec<_> = found.iter().map(|line| (line.wanted.as_str(), line.sessions, line.landing.as_deref())).collect();
        assert_eq!(found, [("shop/auth.ts", 2, Some("shop/gatekeeper.ts")), ("blog/auth.ts", 2, None)]);
    }

    fn part(id: &str, conversation: &str, walk: Walk) -> Part {
        Part { id: id.into(), conversation: conversation.into(), walk }
    }

    #[test]
    fn one_conversation_is_one_session() {
        let guess = |call: &str| walk("a", vec![Miss { call: Some((call.into(), "1".into())), ..miss(Kind::Path, "auth.ts", None, &["gatekeeper.ts"]) }]);
        let counts = |parts| conversations(parts).iter().map(|walk| walk.misses.len()).collect::<Vec<_>>();
        let helpers = [part("helper", "child", guess("x")), part("child", "main", guess("y")), part("main", "main", guess("z")), part("other", "other", guess("v"))];
        assert_eq!(counts(helpers.into()), [3, 1], "a subagent and its own subagent");
        assert_eq!(counts(vec![part("one", "one", guess("x")), part("two", "two", guess("x"))]), [2], "a resumed session copies the earlier one");
        // The copy is no witness against its original.
        let dir = repo(&["gatekeeper.ts"]);
        let all = [("one", "x"), ("two", "y"), ("three", "x"), ("four", "x")].map(|(id, call)| part(id, id, guess(call)));
        let found = lines(&conversations(all.into()), dir.path(), &HashSet::new(), &BTreeMap::new());
        assert_eq!((found[0].sessions, found[0].landing.as_deref()), (2, Some("gatekeeper.ts")));
    }

    #[test]
    fn a_part_that_gave_up_does_not_hide_the_answer() {
        let dir = repo(&[]);
        std::fs::write(dir.path().join("package.json"), r#"{"scripts":{"test:unit":"x"}}"#).unwrap();
        let talk = |id: &str, time: &str| [(id.to_owned(), Some("npm run test:unit"), format!("{time}1")), (format!("{id}-helper"), None, format!("{time}2"))].map(|(own, landing, time)| part(&own, id, slipped("npm test", landing, &time, &[])));
        let parts = talk("one", "1").into_iter().chain(talk("two", "2")).collect();
        let found = commands(&conversations(parts), dir.path());
        assert_eq!((found[0].landing.as_deref(), found[0].sessions), (Some("npm run test:unit"), 2));
    }

    #[test]
    fn a_guess_that_names_no_repository_is_answered_by_one_that_all_agree_on() {
        let dir = repo(&[]);
        for path in ["shop/shop/.git", "blog/.git"] {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        for file in ["shop/shop/cart.ts", "blog/cart.ts"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let look = |wanted, landing| walk("a", vec![miss(Kind::Path, wanted, Some(landing), &[landing])]);
        let landing = |walks: [Walk; 2]| lines(&walks, dir.path(), &HashSet::new(), &BTreeMap::new())[0].landing.clone();
        assert_eq!(landing([look("shop/cart.ts", "shop/shop/cart.ts"), look("shop/cart.ts", "shop/shop/cart.ts")]).as_deref(), Some("shop/shop/cart.ts"));
        assert_eq!(landing([look("src/cart.ts", "shop/shop/cart.ts"), look("src/cart.ts", "blog/cart.ts")]), None);
    }

    #[test]
    fn one_walker_is_no_crowd() {
        let dir = repo(&["gatekeeper.ts"]);
        let found = lines(&[walk("a", vec![miss(Kind::Path, "auth.ts", None, &["gatekeeper.ts"])])], dir.path(), &HashSet::new(), &BTreeMap::new());
        assert_eq!(found[0].landing, None);
    }

    #[test]
    fn stops_and_refusals_count_once_for_each_conversation() {
        let call = |id: &str| (id.to_owned(), Some(format!("time-{id}")));
        let walk = |stopped: &[(&str, usize)], refused: &[&str]| Walk {
            agent: "a".into(),
            stopped: stopped.iter().map(|(id, count)| (call(id), *count)).collect(),
            refused: refused.iter().map(|id| (call(id), vec!["pkill".to_owned()])).collect(),
            ..Walk::default()
        };
        let seen = |parts: Vec<Part>| {
            let walks = conversations(parts);
            (halts(&walks).map(|stopped| (stopped.commands, stopped.conversations)), closed(&walks).iter().map(|closed| (closed.command.clone(), closed.conversations)).collect::<Vec<_>>())
        };
        let one = || part("one", "one", walk(&[("x", 2)], &["r"]));
        assert_eq!(seen(vec![one()]), (None, vec![]));
        assert_eq!(seen(vec![one(), part("copy", "copy", walk(&[("x", 2), ("y", 1)], &["r"]))]), (None, vec![]), "a resumed session is no second one");
        assert_eq!(seen(vec![one(), part("helper", "one", walk(&[("z", 1)], &["s"]))]), (None, vec![]), "nor is a subagent");
        assert_eq!(seen(vec![one(), part("two", "two", walk(&[("z", 1)], &["s", "t"]))]), (Some((3, 2)), vec![("pkill".to_owned(), 2)]));
    }

    /// A session that slipped at its start and ran something before or after.
    fn slipped(wanted: &str, landing: Option<&str>, time: &str, ran: &[(&str, &str)]) -> Walk {
        let when = |at: usize, time: &str| When { at, time: Some(time.into()) };
        let slip = Slip { wanted: wanted.into(), landing: landing.map(Into::into), calls: 2, bytes: 10, when: when(5, time), call: format!("call-{time}") };
        let runs = ran.iter().map(|(name, time)| Run { names: vec![(*name).into()], when: when(if *time > slip.when.time.as_deref().unwrap() { 9 } else { 1 }, time) }).collect();
        Walk { agent: "a".into(), slips: vec![slip], runs, ..Walk::default() }
    }

    fn answers(walks: &[Walk], repo: &Path) -> Vec<(String, Option<String>, usize)> {
        let parts = walks.iter().enumerate().map(|(at, walk)| part(&at.to_string(), &at.to_string(), walk.clone())).collect();
        commands(&conversations(parts), repo).into_iter().map(|line| (line.wanted, line.landing, line.sessions)).collect()
    }

    #[test]
    fn a_correction_needs_two_sessions_that_agree() {
        let dir = repo(&[]);
        let npm = |landing, time| slipped("npm test", Some(landing), time, &[]);
        let to = |landing: Option<&str>, sessions| vec![("npm test".to_owned(), landing.map(str::to_owned), sessions)];
        std::fs::write(dir.path().join("package.json"), r#"{"scripts":{"test:unit":"x","test:all":"x"}}"#).unwrap();
        assert_eq!(answers(&[npm("pnpm test:unit", "1")], dir.path()), to(None, 1));
        assert_eq!(answers(&[npm("pnpm test:unit", "1"), npm("pnpm test:unit", "1")], dir.path()), to(None, 1), "a copy of one session");
        assert_eq!(answers(&[npm("pnpm test:unit", "1"), npm("pnpm test:all", "2")], dir.path()), to(None, 2));
        let three = [npm("pnpm test:unit", "1"), npm("pnpm test:unit", "2"), npm("pnpm test:all", "3")];
        assert_eq!(answers(&three, dir.path()), to(Some("pnpm test:unit"), 2), "only those who agree count");
        std::fs::write(dir.path().join("package.json"), r#"{"scripts":{"test:all":"x"}}"#).unwrap();
        assert_eq!(answers(&three, dir.path()), to(None, 3), "the script is gone");
        std::fs::write(dir.path().join("package.json"), r#"{"scripts":{"test":"x","test:unit":"x"}}"#).unwrap();
        assert!(answers(&three, dir.path()).is_empty(), "the guess is right now");
    }

    #[test]
    fn a_command_that_ran_later_was_not_wrong() {
        let dir = repo(&[]);
        let walks = |ran: &[(&str, &str)]| [slipped("pytest", Some("uv run pytest"), "2", ran), slipped("pytest", Some("uv run pytest"), "3", &[])];
        assert_eq!(answers(&walks(&[("pytest", "1")]), dir.path()).len(), 1, "it was there once");
        assert!(answers(&walks(&[("pytest", "4")]), dir.path()).is_empty());
    }

    #[test]
    fn git_knows_better_than_the_crowd() {
        let dir = repo(&["gate.ts", "start.ts"]);
        let look = || walk("a", vec![miss(Kind::Path, "auth.ts", None, &["start.ts"])]);
        let found = lines(&[look(), look()], dir.path(), &HashSet::new(), &BTreeMap::from([("auth.ts".to_owned(), "gate.ts".to_owned())]));
        assert_eq!((found[0].landing.as_deref(), found[0].moved, found[0].by_crowd), (Some("gate.ts"), true, false));
    }
}
