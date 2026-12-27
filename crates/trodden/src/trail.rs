//! What earlier sessions did and found out in a project, in the words they
//! ended with, and the files they went through on the way.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use agent_sessions::seek::{EMPTY, heard, length, plain, stems, weight};
use agent_sessions::words::{cut, hide, line, typed, visible};
use agent_sessions::{EventKind, Session, pages};
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::choice;
use crate::commits::{self, Commit, Standing};
use crate::errand::{is_chore, is_english, is_place};
use crate::forget::Forgotten;
use crate::git;
use crate::miss::{changed, folders, opened};
use crate::repo::Repo;

/// Agents cut a longer note from a hook.
pub const ROOM: usize = 9_300;
/// The newest answer is the one the user most likely comes back to.
const NEWEST: usize = 4_500;
const OLDER: usize = 1_300;
/// What answers may fill. The rest lists what else there is.
const ANSWERS: usize = 7_600;
/// So many short talks may fit in there. They are written side by side, some at a time, until it is full.
const FULL: usize = 24;
const ABREAST: usize = 6;
/// What may be added to one request, for one or two answers from long ago.
const ASIDE: usize = 6_000;
/// Two texts that share less than about two rare words are not about the same thing.
const RELATED: f64 = 8.0;
/// What half as much of something still counts for: a line beside a better one, a talk in the project the request names.
const HALF: f64 = 0.5;
/// Unless the user says that there was a talk: then the closest one is meant.
const REFERRED: f64 = 2.5;
/// In a long past one rare word is worth that much alone. So a text also has to share
/// two words with a request, and this much of all that the request is about.
const COVERED: f64 = 0.25;
/// Who points back means one of the talks, so this much will do.
const NAMED_BACK: f64 = 0.1;
/// Nothing tells in another language whether somebody points back or wants an errand done.
/// There one word that no other talk holds will do, and what is not surely about it is only named.
const LIKELY: f64 = 3.4;
const LIKELY_COVERED: f64 = 0.15;
const SURE: f64 = 7.0;
/// In a young project every word is rare. It is weighed as if there had been this many requests.
const YOUNG: usize = 30;
/// How people point back at a talk. The words say that there was one, not what it was about.
const BACK: &[&str] = &["discu", "agree", "talke", "propo", "sugge", "plann", "settl", "decid", "worke", "earli", "previ", "befor", "yeste", "said", "menti"];
/// How a user asks for the rest of something that was cut off.
const REST: &[&str] = &["conti", "finis", "stopp", "resum", "unfin", "rest", "remai", "left"];
/// And in words that are each too short to say it.
const GO_ON: &[[&str; 3]] = &[["go", "on", "with"], ["carry", "on", "with"], ["get", "on", "with"]];
/// How people ask how far something is.
const STATUS: &[&str] = &["statu", "lates", "recen"];
/// And where. Two words are enough then: "where were we?"
const WHERE: &[&str] = &["where"];
/// What else keeps a talk going and says nothing about its subject.
const SMALL: &[&str] = &[
    "last", "today", "progr", "sure", "good", "great", "nice", "fine", "right", "exact", "perfe", "super", "thank", "hey", "hello", "keep", "going", "ahead", "try", "long", "take", "ready", "soon", "wait", "still", "leave", "off", "doing", "everyt",
];
/// Words that a user puts into so large a part of all messages are a habit.
const HABIT: f64 = 0.2;
/// Words of a request that stand in one line of an answer say this much more than the same words all over it.
const TOGETHER: f64 = 0.6;
/// Single lines of other talks are told by the words they share with a request.
const LINE: f64 = 4.5;
/// A plan is longer than the answer to a question.
const PLAN: usize = 600;
/// So many talks are only named, with the line that fits best, and so many when none is surely about it.
const NAMED: usize = 5;
const MAYBE: usize = 3;
const GIST: usize = 300;
/// So many decisions, and so many things that were given up, are told with one talk.
const NOTES: usize = 2;
/// An answer below this says "Done." and no more.
const TELLING: usize = 80;
/// A request below this goes on with the one before it: "no, make it 50".
const GOES_ON: usize = 30;
/// So does one below this that has fewer words of its own than `OWN`.
const SHORT: usize = 100;
const OWN: usize = 3;
/// Of work that was cut off, so many of the last things the agent said it was doing.
const STEPS: usize = 6;
/// So many answers to a request are looked for, and so many talks told with what came after them.
const SEEDS: usize = 3;
const TOLD: usize = 4;
const TURNS: usize = 7;
/// Two turns that share this much of what is special in them are about the same thing.
const ALIKE: f64 = 0.16;
/// What a file that only the two of them changed adds to that, and one of three turns a third of it.
const FILE: f64 = 0.8;
/// Of the files an answer names, so many are told to have changed since.
const MOVED_ON: usize = 5;
/// A talk belongs to a repository that took this much of its work.
const PART: f64 = 0.2;
/// What was last said about something this many days before the latest is no longer how it stands.
const WEEK: usize = 7;
/// A request belongs to the one whose talks hold this much of its words.
const MOSTLY: f64 = 0.6;

/// A request with fewer words than this that name a thing is an errand: "fix the typo in the README".
const SUBJECT: usize = 2;
/// And the one thing it names has to be this much of what a talk was asked about.
const MAINLY: f64 = 0.3;

/// One request and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub at: String,
    /// The request that the work was about.
    pub asked: String,
    /// The last word of the user on it, when that was short and still says something.
    pub then: String,
    pub said: String,
    pub changed: BTreeSet<String>,
    /// Where the work stood when the session ended before it was done. Empty for all other turns.
    pub left: String,
    /// The repositories inside a folder of projects that it had to do with, and in how many calls.
    pub places: BTreeMap<String, usize>,
    /// When the user asked.
    pub since: String,
    pub opened: BTreeSet<String>,
    pub commits: Vec<Commit>,
    /// What was chosen in it, and what was tried and given up, each in one sentence.
    pub decided: Vec<String>,
    pub dropped: Vec<String>,
}

/// A request while its session is read.
struct Open {
    turn: Turn,
    /// What the agent has said since it last did something.
    words: String,
    /// What it said before it waited for the user, or for a program to finish.
    answers: Vec<String>,
    /// What it said before it went on working.
    steps: Vec<String>,
    /// What is not done on the agent's own list.
    list: Vec<String>,
    /// Sentences between its steps that say what it tried and gave up.
    tried: Vec<String>,
    busy: bool,
}

impl Open {
    fn new(at: String, asked: String, then: String, own: &str, answers: bool) -> Self {
        let turn = Turn { since: at.clone(), at, asked, then, decided: choice::ordered(own, answers), ..Turn::default() };
        Self { turn, words: String::new(), answers: Vec::new(), steps: Vec::new(), list: Vec::new(), tried: Vec::new(), busy: true }
    }

    fn says(&mut self, text: &str) {
        if !self.words.is_empty() {
            self.words.push_str("\n\n");
        }
        self.words.push_str(text);
        self.busy = false;
    }

    fn waits(&mut self) {
        let words = std::mem::take(&mut self.words);
        if !words.trim().is_empty() {
            self.answers.push(words);
        }
    }

    fn works(&mut self, input: &Value) {
        let words = std::mem::take(&mut self.words);
        self.marks(&words);
        self.tried.extend(choice::dropped(&words));
        self.steps.extend(words.lines().find(|line| !line.trim().is_empty()).map(str::to_owned));
        self.busy = true;
        // `TodoWrite` and `todowrite` keep "todos", `update_plan` a "plan".
        if let Some(list) = input["todos"].as_array().or_else(|| input["plan"].as_array()) {
            let open = list.iter().filter(|item| !matches!(item["status"].as_str(), Some("completed" | "cancelled")));
            self.list = open.filter_map(|item| item["content"].as_str().or_else(|| item["step"].as_str())).map(str::to_owned).collect();
        }
    }

    /// Keeps what the agent marked in its words as decided or given up.
    fn marks(&mut self, words: &str) {
        let [decided, dropped] = choice::marked(words);
        self.turn.decided.extend(decided);
        self.turn.dropped.extend(dropped);
    }

    /// The turn as it is kept. `last` is the one its session ended with.
    fn close(mut self, last: bool) -> Turn {
        self.waits();
        let ordered = self.turn.decided.len();
        let answers = std::mem::take(&mut self.answers);
        answers.iter().for_each(|text| self.marks(text));
        // An agent that marks what was settled has said it all. Only without a mark its sentences are looked at.
        if self.turn.decided.len() == ordered {
            self.turn.decided.extend(answers.iter().flat_map(|text| choice::chosen(text)));
        }
        if self.turn.dropped.is_empty() {
            let tried = std::mem::take(&mut self.tried);
            self.turn.dropped = tried.into_iter().chain(answers.iter().flat_map(|text| choice::dropped(text))).collect();
        }
        if last && self.busy && !(self.steps.is_empty() && self.turn.changed.is_empty()) {
            let from = self.steps.len().saturating_sub(STEPS);
            let list = |items: &[String]| items.iter().map(|item| format!("\n- {}", cut(&hide(&line(item)), 220))).collect::<String>();
            self.turn.left = format!("The session ended before this was done. Its last steps:{}", list(&self.steps[from..]));
            if !self.list.is_empty() {
                self.turn.left.push_str(&format!("\nStill open on its list:{}", list(&self.list[..self.list.len().min(8)])));
            }
        }
        self.turn.said = cut(&hide(visible(&ending(&answers)).trim()), NEWEST);
        self.turn
    }
}

/// What a turn is remembered by. When something in the background finishes
/// after the answer, the agent adds a sentence about that, and the answer is
/// the longer text before it.
fn ending(answers: &[String]) -> String {
    let Some(last) = answers.last() else { return String::new() };
    let size = |text: &String| text.chars().count();
    match answers.iter().max_by_key(|text| size(text)) {
        Some(main) if size(main) > 2 * size(last) => format!("{}\n\nBefore that it had answered:\n{}", last.trim(), main.trim()),
        _ => last.clone(),
    }
}

/// What one conversation left behind.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Walked {
    id: String,
    turns: Vec<Turn>,
    /// In how many of the other turns, which ended without an answer, a file was opened, and in how many it was changed.
    visits: BTreeMap<String, (usize, usize)>,
}

/// Which repository inside a folder of projects a place belongs to. A session names the same few again and again.
struct Owners<'a> {
    repo: &'a Repo,
    known: BTreeMap<PathBuf, String>,
}

impl Owners<'_> {
    fn of(&mut self, place: &Path) -> Option<String> {
        let repo = self.repo;
        let owner = self.known.entry(place.to_path_buf()).or_insert_with(|| repo.owner(&place.to_string_lossy()));
        (!owner.is_empty()).then(|| owner.clone())
    }

    /// The repositories one call had to do with, by its files, the folder it ran in and those its commands went to.
    fn call<'f>(&mut self, files: impl Iterator<Item = &'f String>, (own, others): (Option<PathBuf>, Vec<PathBuf>)) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = files.filter_map(|file| self.of(Path::new(file).parent()?)).collect();
        out.extend(others.iter().filter_map(|place| self.of(place)));
        if out.is_empty() {
            out.extend(own.and_then(|place| self.of(&place)));
        }
        out
    }
}

/// Everything known about the way through one project.
pub struct Trail {
    root: PathBuf,
    walked: Vec<Walked>,
    /// What agents are not to hear of.
    pub forgotten: Vec<Turn>,
}

/// The words of a text that say what it is about.
pub fn telling(text: &str) -> BTreeSet<String> {
    let mut out = stems(text);
    out.retain(|word| ![EMPTY, BACK, REST, STATUS, WHERE, SMALL].iter().any(|list| list.contains(&word.as_str())));
    out
}

/// What a user says in message after message, whatever it is about.
fn habits(session: &Session) -> BTreeSet<String> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let messages: Vec<_> = session.events.iter().filter_map(|event| if let EventKind::User(text) = &event.kind { Some(telling(&typed(text))) } else { None }).collect();
    for word in messages.iter().flatten() {
        *count.entry(word.clone()).or_default() += 1;
    }
    let most = messages.len().max(YOUNG) as f64 * HABIT;
    count.into_iter().filter(|(_, count)| *count as f64 > most).map(|(word, _)| word).collect()
}

fn walked(session: &Session, repo: &Repo) -> Walked {
    let habits = habits(session);
    let mut owners = Owners { repo, known: BTreeMap::new() };
    let mut out = Walked { id: session.id.clone(), ..Walked::default() };
    let inside = session.cwd.as_deref().is_some_and(|cwd| repo.relative(cwd).is_some());
    let mut open: Option<Open> = None;
    // What the last request that stands for itself was about.
    let mut head = String::new();
    let mut places = BTreeMap::new();
    let mut close = |open: Option<Open>, last: bool| {
        let Some(mut turn) = open.map(|open| open.close(last)) else { return };
        // An answer without any work is about what was worked on before it.
        if turn.places.is_empty() {
            turn.places.clone_from(&places);
        } else {
            places.clone_from(&turn.places);
        }
        // A session above the project may have been about another one.
        let ours = inside || !turn.opened.is_empty() || !turn.changed.is_empty();
        if ours && (length(&turn.said) >= TELLING || choice::marked(&turn.said).iter().any(|marks| !marks.is_empty()) || !turn.left.is_empty()) {
            out.turns.push(turn);
            return;
        }
        for file in turn.files() {
            let visits = out.visits.entry(file.to_owned()).or_default();
            visits.0 += 1;
            visits.1 += usize::from(turn.changed.contains(file));
        }
    };
    // The longest session decides how long the first start in a project takes, so its calls are looked at side by side.
    let mut calls: Vec<_> = session.events.par_iter().enumerate().map(|(at, event)| matches!(event.kind, EventKind::Call { .. }).then(|| (opened(session, at, repo), changed(session, at, repo), folders(session, at, repo), commits::made(session, at, repo)))).collect();
    for (at, event) in session.events.iter().enumerate() {
        match &event.kind {
            EventKind::User(text) => {
                close(open.take(), false);
                let whole = typed(text);
                let own = cut(&hide(&line(&whole)), 400);
                let words = telling(&own).difference(&habits).count();
                let size = length(&own);
                let goes_on = !head.is_empty() && (size < GOES_ON || size < SHORT && words < OWN);
                let then = if goes_on && (words > 0 || own.contains(|c: char| c.is_ascii_digit())) { own.clone() } else { String::new() };
                let answers = !head.is_empty();
                if !goes_on {
                    head = own;
                }
                let asked = if head.is_empty() { "(only pasted text)".to_owned() } else { head.clone() };
                open = Some(Open::new(event.at.clone().unwrap_or_default(), asked, then, &whole, answers));
            }
            EventKind::Agent(text) => {
                if let Some(open) = &mut open {
                    open.says(text);
                    open.turn.at = event.at.clone().unwrap_or_else(|| std::mem::take(&mut open.turn.at));
                }
            }
            EventKind::Notice(_) => open.iter_mut().for_each(Open::waits),
            EventKind::Call { input, .. } => {
                if let (Some(open), Some((seen, changed, folders, commits))) = (&mut open, calls[at].take()) {
                    open.works(input);
                    for owner in owners.call(seen.iter().chain(&changed), folders) {
                        *open.turn.places.entry(owner).or_default() += 1;
                    }
                    open.turn.opened.extend(seen);
                    open.turn.commits.extend(commits);
                    open.turn.changed.extend(changed);
                }
            }
            _ => {}
        }
    }
    close(open, true);
    out
}

impl Turn {
    /// The files it had to do with.
    pub fn files(&self) -> BTreeSet<&str> {
        self.opened.iter().chain(&self.changed).map(String::as_str).collect()
    }

    /// Whether all of these words stand in it, its day and time among them.
    pub fn holds(&self, words: &[String]) -> bool {
        let text = format!("{}\n{}\n{}\n{}\n{}", moment(self), self.asked, self.then, self.said, self.changed.iter().map(String::as_str).collect::<Vec<_>>().join("\n")).to_lowercase();
        words.iter().all(|word| text.contains(&word.to_lowercase()))
    }
}

impl Trail {
    pub fn read(repo: &Repo) -> Self {
        // The store is named after the main checkout, so that worktrees share it.
        let mut roots = repo.checkouts().to_vec();
        roots.sort_by_key(|root| (!root.join(".git").is_dir(), root.clone()));
        let mut walked = pages::read("trodden-trail", &roots, |session| walked(session, repo));
        let list = Forgotten::read();
        let forgotten = walked.iter_mut().flat_map(|walked: &mut Walked| walked.turns.extract_if(.., |turn| list.holds(turn))).collect();
        Self { root: repo.to_path_buf(), walked, forgotten }
    }

    /// Every turn that agents may hear of, also those that a resumed session holds twice.
    pub fn all(&self) -> impl Iterator<Item = &Turn> {
        self.walked.iter().flat_map(|walked| &walked.turns)
    }

    /// The files an answer names that were changed after it was given.
    fn moved_on(&self, turn: &Turn) -> Vec<String> {
        static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w@./-]+\.\w{1,6}\b").expect("a valid pattern"));
        let named = NAMED.find_iter(&turn.said).map(|found| found.as_str().trim_start_matches("./"));
        // An answer often gives only the name of a file that it changed.
        let own = |name: &str| turn.changed.iter().find(|path| path.rsplit('/').next() == Some(name)).cloned();
        let named: BTreeSet<String> = named.filter_map(|name| own(name).or_else(|| (!name.starts_with(['/', '.']) && self.root.join(name).is_file()).then(|| name.to_owned()))).collect();
        if named.is_empty() || turn.at.is_empty() {
            return Vec::new();
        }
        let later: BTreeSet<&String> = self.all().filter(|other| other.at > turn.at).flat_map(|other| &other.changed).collect();
        let since = format!("--since={}", turn.at);
        let args: Vec<&str> = ["log", &since, "--format=", "--name-only", "--no-renames", "--"].into_iter().chain(named.iter().map(String::as_str)).collect();
        let log = git::output(&self.root, &args, Instant::now() + Duration::from_millis(300)).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        named
            .iter()
            .filter(|path| {
                let commits = log.lines().filter(|line| line == path).count();
                // The first of them may only keep what this very turn did.
                later.contains(path) || commits > usize::from(turn.changed.contains(*path))
            })
            .cloned()
            .collect()
    }

    /// What git still has of the commits these turns made.
    pub fn standing(&self, turns: &[&Turn]) -> Standing {
        Standing::of(&self.root, turns.iter().map(|turn| turn.commits.as_slice()))
    }

    /// Whether somebody went on with what a session left undone.
    fn went_on(&self, turn: &Turn) -> bool {
        self.all().any(|other| other.at > turn.at && other.changed.iter().any(|path| turn.changed.contains(path)))
    }

    /// One turn in full, as far as `most` allows.
    pub fn whole(&self, turn: &Turn, most: usize, standing: &Standing) -> String {
        heading(turn) + &self.told(turn, standing, "", |text| cut(text, most))
    }

    /// What stands below the heading of one turn, with these notes and its answer as short as `fit` makes it.
    fn told(&self, turn: &Turn, standing: &Standing, notes: &str, fit: impl Fn(&str) -> String) -> String {
        let mut out = String::new();
        if !turn.then.is_empty() {
            out.push_str(&format!("\nThen: {}", turn.then));
        }
        if !turn.changed.is_empty() {
            out.push_str(&format!("\nChanged: {}", turn.changed.iter().take(12).map(String::as_str).collect::<Vec<_>>().join(", ")));
        }
        if let Some(line) = standing.line(&turn.commits) {
            out.push_str(&format!("\nCommitted: {line}"));
        }
        out.push_str(notes);
        if !turn.said.is_empty() {
            out.push_str(&format!("\nEnded with: {}", fit(&turn.said)));
        }
        if !turn.left.is_empty() {
            let after = if self.went_on(turn) { " A later session changed some of the same files, so look what is left." } else { "" };
            out.push_str(&format!("\nNot finished: {}{after}", turn.left));
        }
        let mut moved = self.moved_on(turn);
        if !moved.is_empty() {
            let more = moved.len().saturating_sub(MOVED_ON);
            moved.truncate(MOVED_ON);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            out.push_str(&format!("\nChanged again since then: {}{more}. Look there before you rely on what this says about it.", moved.join(", ")));
        }
        out
    }

    /// The turns, newest first, each once: a resumed session begins with a copy.
    pub fn turns(&self, without: &str) -> Vec<&Turn> {
        let mut out: Vec<&Turn> = self.walked.iter().filter(|walked| walked.id != without).flat_map(|walked| &walked.turns).collect();
        out.sort_by(|a, b| b.at.cmp(&a.at));
        let mut known = HashSet::new();
        out.retain(|turn| known.insert((&turn.asked, &turn.said)));
        out
    }

    /// The turns that have the most to do with these words, best first.
    pub fn closest(&self, words: &str) -> Vec<&Turn> {
        let turns = self.turns("");
        let (shelf, words) = (Shelf::new(&turns, true), stems(words));
        let mut found: Vec<(f64, &Turn)> = turns.iter().enumerate().map(|(at, turn)| (words.iter().map(|word| shelf.worth(word) * shelf.words[at].share(word)).sum(), *turn)).filter(|(worth, _)| *worth > 0.0).collect();
        // The sort keeps the newest first among equals.
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let least = found.first().map_or(0.0, |best| best.0) * HALF;
        found.into_iter().take_while(|(worth, _)| *worth >= least).map(|(_, turn)| turn).collect()
    }

    /// How often each file was needed. Changing one says more than opening it.
    pub fn worn(&self) -> BTreeMap<&str, usize> {
        let mut out: BTreeMap<&str, usize> = BTreeMap::new();
        for (file, (opened, changed)) in self.walked.iter().flat_map(|walked| &walked.visits) {
            *out.entry(file).or_default() += opened + 2 * changed;
        }
        for turn in self.all() {
            for file in turn.files() {
                *out.entry(file).or_default() += 1 + 2 * usize::from(turn.changed.contains(file));
            }
        }
        out
    }
}

/// When a turn ended, to the second, so that it names one.
pub fn moment(turn: &Turn) -> String {
    turn.at.get(..19).unwrap_or(&turn.at).replace('T', " ")
}

fn heading(turn: &Turn) -> String {
    format!("## {}\nAsked: {}", turn.at.get(..16).unwrap_or(&turn.at).replace('T', " "), turn.asked)
}

fn short(turn: &Turn) -> String {
    let changed: Vec<&str> = turn.changed.iter().take(3).map(String::as_str).collect();
    let changed = if changed.is_empty() { String::new() } else { format!(" ({})", changed.join(", ")) };
    let left = if turn.left.is_empty() { "" } else { ", not finished" };
    format!("- {}: {}{changed}{left}", turn.at.get(..10).unwrap_or_default(), cut(&turn.asked, 110))
}

/// What an agent is told as its session starts. `own` is that session, when it goes on.
pub fn tell(trail: &Trail, own: &str) -> Option<String> {
    const HEAD: &str = "What earlier sessions in this project did and found out, newest first, in the words they ended with. The user may refer to it without saying so. Build on it instead of searching for the same thing again, and do not try again what it says did not work. Open a place it names when you need its code; lines may have moved since.";
    let turns = trail.turns(own);
    let mut left = ROOM - HEAD.chars().count() - choice::ASK.len() - 2;
    let mut out = vec![HEAD.to_owned()];
    let first: Vec<(&Turn, usize)> = turns.iter().take(FULL).enumerate().map(|(at, turn)| (*turn, if at == 0 { NEWEST } else { OLDER })).collect();
    let standing = trail.standing(&turns[..first.len()]);
    let texts = first.chunks(ABREAST).flat_map(|some| some.par_iter().map(|(turn, most)| trail.whole(turn, *most, &standing)).collect::<Vec<_>>());
    let mut rest = turns.iter();
    for text in texts {
        let size = text.chars().count() + 2;
        if size + (ROOM - ANSWERS) > left {
            break;
        }
        left -= size;
        out.push(text);
        rest.next();
    }
    let mut older = vec!["Before that (`trodden trail <words>` prints what they found):".to_owned()];
    left = left.saturating_sub(older[0].len() + 2);
    // Work that took many messages is one line, and its last answer says how it ended.
    let mut listed = HashSet::new();
    for turn in rest.filter(|turn| listed.insert(&turn.asked)) {
        let text = short(turn);
        let size = text.chars().count() + 1;
        if size > left {
            break;
        }
        left -= size;
        older.push(text);
    }
    if older.len() > 1 {
        out.push(older.join("\n"));
    }
    (out.len() > 1).then(|| out.join("\n\n"))
}

/// A long answer that changed no file: something was worked out and may still have to be done.
fn is_plan(turn: &Turn) -> bool {
    turn.changed.is_empty() && length(&turn.said) > PLAN
}

/// The words of one turn, to find it by and to find others by it.
struct Words {
    asked: BTreeSet<String>,
    changed: BTreeSet<String>,
    /// How many lines of the answer speak of a thing shows whether it is about it.
    said: BTreeMap<String, f64>,
}

impl Words {
    fn of(turn: &Turn) -> Self {
        let mut said: BTreeMap<String, f64> = BTreeMap::new();
        for word in turn.said.lines().chain(turn.left.lines()).chain(turn.changed.iter().map(String::as_str)).flat_map(stems) {
            *said.entry(word).or_default() += 1.0;
        }
        let mut asked = stems(&turn.asked);
        asked.extend(stems(&turn.then));
        Self { asked, changed: turn.changed.clone(), said }
    }

    fn holds(&self, word: &String) -> bool {
        self.asked.contains(word) || self.said.contains_key(word)
    }

    /// The question says best what a talk was about; an answer touches on many things.
    fn share(&self, word: &String) -> f64 {
        f64::from(u8::from(self.asked.contains(word))) + self.said.get(word).map_or(0.0, |lines| lines / (lines + 1.5))
    }
}

/// Everything that was talked about, by its words.
struct Shelf {
    words: Vec<Words>,
    /// What a word says about a text that holds it: more, the fewer do.
    worth: BTreeMap<String, f64>,
    /// How many turns changed each file.
    touched: BTreeMap<String, usize>,
}

impl Shelf {
    /// `english` says in which language they are looked through.
    fn new(turns: &[&Turn], english: bool) -> Self {
        let words: Vec<Words> = turns.iter().map(|turn| Words::of(turn)).collect();
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for words in &words {
            for word in words.asked.iter().chain(words.said.keys().filter(|word| !words.asked.contains(*word))) {
                *count.entry(word.clone()).or_default() += 1;
            }
        }
        // What stands in every sentence of a language is rare among talks in another one.
        let all = if english { turns.len() } else { turns.iter().filter(|turn| !is_english(&turn.asked)).count() }.max(YOUNG) as f64;
        // A word of many talks says less than a rare one, but it still tells two of them apart.
        let worth = count.into_iter().filter(|(word, _)| !EMPTY.contains(&word.as_str())).map(|(word, count)| (weight(&word) * (all / count as f64).ln().max(0.0), word)).map(|(worth, word)| (word, worth)).collect();
        let mut touched: BTreeMap<String, usize> = BTreeMap::new();
        for file in turns.iter().flat_map(|turn| &turn.changed) {
            *touched.entry(file.clone()).or_default() += 1;
        }
        Self { words, worth, touched }
    }

    fn worth(&self, word: &String) -> f64 {
        self.worth.get(word).copied().unwrap_or(0.0)
    }

    /// How much two turns are about the same thing, from 0 to 1.
    fn alike(&self, one: usize, other: usize) -> f64 {
        let weight = |at: usize, word: &String| self.worth(word) * self.words[at].share(word);
        let own = |at: usize| {
            let words = &self.words[at];
            words.asked.iter().chain(words.said.keys().filter(|word| !words.asked.contains(*word)))
        };
        let size = |at: usize| own(at).map(|word| weight(at, word).powi(2)).sum::<f64>().sqrt();
        let both = own(one).filter(|word| self.words[other].holds(word)).map(|word| weight(one, word) * weight(other, word)).sum::<f64>();
        let words = both / (size(one) * size(other)).max(1e-9);
        // Who changes the same file, and one that few others touch, works on the same thing.
        let shared = self.words[one].changed.intersection(&self.words[other].changed).map(|file| 1.0 / self.touched.get(file).map_or(1.0, |count| *count as f64));
        words + shared.fold(0.0, f64::max) * FILE
    }
}

/// What a request has to do with earlier turns.
#[derive(Default)]
struct Found<'a> {
    /// The turns about it, the oldest first, so that the last word on it comes last.
    near: Vec<&'a Turn>,
    /// Others that are about it, best first.
    more: Vec<&'a Turn>,
    /// When the user points back at a talk: the plans it may have been, best first.
    plans: Vec<&'a Turn>,
    /// The words by which a long answer is cut down to what matters here.
    words: BTreeMap<String, f64>,
}

/// The words of a text as they are written, in small letters without marks.
fn spoken(text: &str) -> Vec<String> {
    let small = |word: &str| word.chars().flat_map(char::to_lowercase).filter_map(plain).collect::<String>();
    text.split(|sign: char| !sign.is_alphanumeric()).filter(|word| !word.is_empty()).map(small).collect()
}

/// The repositories that a text names, by their own folder or by one around them, and the words that do it.
pub fn named<'a>(text: &str, owners: &BTreeSet<&'a str>) -> (BTreeSet<&'a str>, BTreeSet<String>) {
    // A longer name may end as its language wants it. A short one has to stand alone.
    let is = |word: &String, name: &str| word == name || name.chars().count() > 4 && word.starts_with(name);
    let said = spoken(text);
    let (mut found, mut words) = (BTreeSet::new(), BTreeSet::new());
    let mut at = 0;
    while at < said.len() {
        // How much of the text a folder's name takes up here, in signs and in words: `shop-web` two, and written as one word one.
        let fits = |folder: &str| {
            let name = spoken(folder);
            let (last, first) = name.split_last()?;
            let apart = said[at..].len() >= name.len() && said[at..].iter().zip(first).all(|(word, name)| word == name) && is(&said[at + first.len()], last);
            let whole = name.concat();
            if apart { Some((whole.len(), name.len())) } else { is(&said[at], &whole).then_some((whole.len(), 1)) }
        };
        let here: Vec<((usize, usize), &str)> = owners.iter().filter_map(|owner| Some((owner.split('/').filter_map(fits).max()?, *owner))).collect();
        let most = here.iter().map(|(size, _)| *size).max().unwrap_or_default();
        found.extend(here.into_iter().filter(|(size, _)| *size == most).map(|(_, owner)| owner));
        words.extend(said[at..at + most.1].iter().flat_map(|word| stems(word)));
        at += most.1.max(1);
    }
    (found, words)
}

/// How much of a turn's work was in this repository.
fn part(turn: &Turn, owner: &str) -> f64 {
    turn.places.get(owner).map_or(0.0, |calls| *calls as f64 / turn.places.values().sum::<usize>() as f64)
}

/// The repository whose talks hold most of these words, when the words tell.
fn home<'a>(shelf: &Shelf, turns: &[&Turn], owners: &BTreeSet<&'a str>, words: &BTreeMap<String, f64>) -> Option<&'a str> {
    let placed: Vec<usize> = (0..turns.len()).filter(|at| !turns[*at].places.is_empty()).collect();
    let share = |of: &[usize], owner: &str| of.iter().map(|at| part(turns[*at], owner)).sum::<f64>() / of.len().max(1) as f64;
    let holders: Vec<(f64, Vec<usize>)> = words.iter().map(|(word, worth)| (*worth, placed.iter().copied().filter(|at| shelf.words[*at].holds(word)).collect())).collect();
    let whole: f64 = holders.iter().map(|(worth, _)| worth).sum();
    let score = |owner: &str| holders.iter().map(|(worth, of)| worth * share(of, owner)).sum::<f64>() / whole.max(1e-9);
    let (best, owner) = owners.iter().map(|owner| (score(owner), *owner)).max_by(|a, b| a.0.total_cmp(&b.0))?;
    // One that takes most of all work anyway holds most of every word.
    (best >= MOSTLY && best > 1.5 * share(&placed, owner)).then_some(owner)
}

/// The answers of earlier sessions that are about what the user asks now, and
/// what was said about the same thing after them.
fn about<'a>(turns: &[&'a Turn], asked: &str) -> Found<'a> {
    let request = stems(asked);
    let any = |list: &[&str]| request.iter().any(|word| list.contains(&word.as_str()));
    let goes_on = || spoken(asked).windows(3).any(|said| GO_ON.iter().any(|words| said == words));
    let (referred, rest, status) = (any(BACK), any(REST) || goes_on(), any(STATUS));
    let asks_where = any(WHERE) && (referred || rest || status || any(&["were", "leave"]));
    let asks = status || asks_where;
    // "OK, go on" is about whatever came before it.
    if request.len() < 3 && !asks_where {
        return Found::default();
    }
    let owners: BTreeSet<&str> = turns.iter().flat_map(|turn| turn.places.keys()).map(String::as_str).collect();
    let (mut mine, names) = named(asked, &owners);
    if telling(asked).is_subset(&names) && (referred || rest || asks) {
        return latest(turns, &mine);
    }
    let english = is_english(asked);
    let shelf = Shelf::new(turns, english);
    let least = if referred || rest { REFERRED } else if english { RELATED } else { LIKELY };
    // Who speaks of no talk and hardly names a thing wants a small errand done.
    let (places, things): (Vec<String>, Vec<String>) = telling(asked).into_iter().filter(|word| !names.contains(word) && !is_chore(word)).partition(|word| is_place(word));
    // In another language nothing tells what is a thing, but one that no talk ever held is none of theirs.
    let named_things = if english { things.len() >= SUBJECT } else { things.iter().any(|word| shelf.worth(word) > 0.0) };
    let errand = !(referred || rest || asks || named_things) && (names.is_empty() || places.len() < SUBJECT);
    let empty = |word: &String| names.contains(word) || BACK.contains(&word.as_str()) || errand && is_chore(word);
    let mut words: BTreeMap<String, f64> = request.into_iter().filter(|word| !empty(word)).map(|word| (shelf.worth(&word), word)).filter(|(worth, _)| *worth > 0.0).map(|(worth, word)| (word, worth)).collect();
    if mine.is_empty() && owners.len() > 1 {
        mine.extend(home(&shelf, turns, &owners, &words));
    }
    // A talk is about a project when it worked there, and to some degree when it speaks of it.
    let name: f64 = names.iter().map(|word| shelf.worth(word)).sum();
    let worked = |at: usize| mine.iter().any(|owner| part(turns[at], owner) >= PART);
    let speaks = |at: usize| if names.iter().all(|word| shelf.words[at].holds(word)) { names.iter().map(|word| shelf.worth(word) * shelf.words[at].share(word).min(1.0)).sum() } else { 0.0 };
    let bonus: Vec<f64> = (0..turns.len()).map(|at| if worked(at) { name } else { speaks(at) }).collect();
    let whole: f64 = words.values().sum();
    // Every talk may touch on a page or a button. One that was asked about it is about it.
    let counts = |at: usize, word: &String| !(errand && (is_place(word) || words.len() == 1)) || shelf.words[at].asked.contains(word);
    // An errand with one word to go by belongs only to a talk that was about little else.
    let whole_of = |at: usize| shelf.words[at].asked.iter().filter(|word| !is_chore(word)).map(|word| shelf.worth(word)).sum::<f64>();
    let single = errand && words.len() == 1;
    let about_it = |at: usize| !single || whole >= whole_of(at) * MAINLY;
    // Who points back means one of the talks, so one word of it may do.
    let enough = |hit: &[f64]| (referred || rest || single || !english || hit.len() > 1) && hit.iter().sum::<f64>() >= whole * if referred || rest { NAMED_BACK } else if english { COVERED } else { LIKELY_COVERED };
    let line_of = |at: usize| {
        let fits = |text: &str| {
            let held = stems(text);
            let hit: Vec<f64> = held.iter().filter(|word| counts(at, word)).filter_map(|word| words.get(word)).copied().collect();
            let named = if !names.is_empty() && names.is_subset(&held) { name } else { 0.0 };
            enough(&hit).then(|| (hit.iter().sum::<f64>() + named, named > 0.0)).filter(|(value, _)| *value > 0.0)
        };
        turns[at].said.lines().filter_map(fits).max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let best: Vec<(f64, bool)> = (0..turns.len()).map(|at| line_of(at).unwrap_or_default()).collect();
    // One line with the project and the subject in it is about both, wherever the work was.
    let near_to: Vec<usize> = (0..turns.len()).map(|at| if worked(at) || best[at].1 || !names.is_empty() && names.is_subset(&shelf.words[at].asked) { 2 } else { usize::from(bonus[at] > 0.0) }).collect();
    let value = |at: usize| best[at].0 * TOGETHER + words.iter().filter(|(word, _)| counts(at, word)).map(|(word, worth)| worth * shelf.words[at].share(word)).sum::<f64>() + bonus[at];
    let likely = |turn: &Turn| match turn.left.is_empty() {
        // Work that was cut off is what somebody means who wants the rest of it.
        false if (rest || !english) && !asks => 3.0,
        true if !(referred && is_plan(turn)) => 1.0,
        _ => 1.4,
    };
    let held = |at: usize| words.iter().filter(|(word, _)| shelf.words[at].holds(word) && counts(at, word)).map(|(_, worth)| *worth).collect::<Vec<_>>();
    let mut found: Vec<(f64, usize)> = (0..turns.len()).filter(|at| about_it(*at) && enough(&held(*at))).map(|at| (value(at) * likely(turns[at]), at)).collect();
    // Talks about other projects count only when this one has none, and who names it says where to look, so less will do there.
    let there = if names.is_empty() { least } else { least * HALF };
    let closest = found.iter().filter(|(value, at)| *value >= if near_to[*at] == 2 { there } else { least }).map(|(_, at)| near_to[*at]).max().unwrap_or(0);
    let least = if closest == 2 { there } else { least };
    let ours = |at: &usize| near_to[*at] >= closest;
    found.retain(|(_, at)| ours(at));
    // The sort keeps the newest first among equals.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let least = least.max(found.first().map_or(0.0, |best| best.0) * 0.6);
    let plans = found.iter().map(|(_, at)| turns[*at]).filter(|turn| referred && is_plan(turn)).collect();
    let good = found.iter().take_while(|(value, _)| *value >= least).count();
    if asks {
        // Of all that is about it, the latest says how far it is. `turns` begins with the newest.
        found[..good].sort_by_key(|(_, at)| *at);
    }
    let last = found.first().map_or(0, |(_, at)| day(turns[*at]));
    let current = |at: &usize| !asks || day(turns[*at]) + WEEK >= last;
    let sure = if english || referred || rest { least } else { least.max(SURE) };
    let near: Vec<usize> = found[..good].iter().filter(|(value, at)| *value >= sure && current(at)).take(SEEDS).map(|(_, at)| *at).collect();
    // A decision is often changed in other words than it was made in, but the two are about the same.
    let mut later: Vec<(f64, usize)> = Vec::new();
    // A line that fits very well stands for its turn here.
    for seed in near.iter().copied().chain(found.iter().filter(|(value, at)| *value >= sure * HALF && !near.contains(at) && current(at)).take(SEEDS - near.len()).map(|(_, at)| *at)) {
        let after = (0..turns.len()).filter(|at| !errand && (english || !near.is_empty()) && turns[*at].at > turns[seed].at && !near.contains(at) && ours(at));
        later.extend(after.map(|at| (shelf.alike(seed, at), at)).filter(|(alike, _)| *alike >= ALIKE));
    }
    later.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut known: BTreeSet<usize> = near.iter().copied().collect();
    let group = near.iter().copied().chain(later.iter().map(|(_, at)| *at).filter(|at| known.insert(*at))).take(TURNS);
    // Requests that went on with one another are one talk.
    let mut talks: BTreeSet<&str> = BTreeSet::new();
    let (mut near, more): (Vec<usize>, Vec<usize>) = group.partition(|at| {
        let asked = turns[*at].asked.as_str();
        talks.contains(asked) || talks.len() < TOLD && talks.insert(asked)
    });
    near.sort_by(|a, b| turns[*a].at.cmp(&turns[*b].at));
    // A line rarely names what its whole answer is about.
    let around = |at: usize| words.iter().filter(|(word, _)| shelf.words[at].asked.contains(*word)).map(|(_, worth)| worth * 0.5).sum::<f64>();
    let mut lines: Vec<(f64, usize)> = (0..turns.len()).filter(|at| !errand && !near.contains(at) && ours(at)).filter(|at| best[*at].0 > 0.0).map(|at| (best[at].0 + around(at), at)).filter(|(value, _)| *value >= LINE).collect();
    lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Beside one that fits well, one that fits half as well is only noise.
    let weak = lines.first().map_or(0.0, |best| best.0) * HALF;
    lines.retain(|(value, _)| *value >= weak);
    let others = more.into_iter().chain(found[..good].iter().chain(&lines).map(|(_, at)| *at));
    let mut known: BTreeSet<usize> = near.iter().copied().collect();
    let more = others.filter(|at| known.insert(*at)).map(|at| turns[at]).collect();
    // What the found questions ask about is what matters in their answers.
    for word in near.iter().flat_map(|at| &shelf.words[*at].asked) {
        let worth = shelf.worth(word) * 0.5;
        words.entry(word.clone()).and_modify(|own| *own = own.max(worth)).or_insert(worth);
    }
    Found { near: near.into_iter().map(|at| turns[at]).collect(), more, plans, words }
}

/// The day of a turn as a number. Months count as equally long, which is close enough to tell weeks apart.
fn day(turn: &Turn) -> usize {
    turn.at.get(..10).unwrap_or_default().split('-').zip([372, 31, 1]).filter_map(|(part, days)| Some(part.parse::<usize>().ok()? * days)).sum()
}

/// The last pieces of work, for a request that names none.
fn latest<'a>(turns: &[&'a Turn], mine: &BTreeSet<&str>) -> Found<'a> {
    let mut known = HashSet::new();
    let ours = |turn: &&&Turn| mine.is_empty() || mine.iter().any(|owner| part(turn, owner) >= PART);
    let mut works = turns.iter().filter(ours).filter(|turn| known.insert(&turn.asked)).copied();
    let mut near: Vec<&Turn> = works.by_ref().take(SEEDS).collect();
    near.reverse();
    Found { near, more: works.take(NAMED).collect(), ..Found::default() }
}

/// A long answer without the parts that have the least to do with these words.
fn excerpt(text: &str, words: &BTreeMap<String, f64>, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let lines: Vec<&str> = text.lines().collect();
    let worth = |line: &str| stems(line).iter().filter_map(|word| words.get(word)).sum::<f64>();
    let mut order: Vec<(f64, usize)> = lines.iter().enumerate().filter(|(_, line)| !line.trim().is_empty()).map(|(at, line)| (worth(line) + if at == 0 { 2.0 } else { 0.0 }, at)).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut kept = BTreeSet::new();
    let mut left = most;
    for (_, at) in order {
        let size = lines[at].chars().count() + 5;
        if size <= left {
            left -= size;
            kept.insert(at);
        }
    }
    if kept.is_empty() {
        return cut(text, most);
    }
    let mut out = String::new();
    let mut next = 0;
    for at in kept {
        if lines[next..at].iter().any(|line| !line.trim().is_empty()) {
            out.push_str("[…]\n");
        }
        out.push_str(lines[at]);
        out.push('\n');
        next = at + 1;
    }
    if next < lines.len() {
        out.push_str("[…]");
    }
    out.trim_end().to_owned()
}

/// The lines of an answer that have the most to do with these words, as one, and only what this session has not heard.
fn gist(text: &str, words: &BTreeMap<String, f64>, log: &str) -> String {
    let worth = |line: &str| stems(line).iter().filter_map(|word| words.get(word)).sum::<f64>();
    let lines = text.lines().map(str::trim).filter(|line| line.chars().count() > 20 && !heard(log, &line.chars().take(120).collect::<String>()));
    let mut lines: Vec<(f64, &str)> = lines.map(|line| (worth(line), line)).filter(|(worth, _)| *worth > 0.0).collect();
    lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = String::new();
    for (_, line) in lines {
        if out.is_empty() {
            out = cut(line, GIST);
        } else if out.chars().count() + line.chars().count() + 5 <= GIST {
            out.push_str(&format!(" […] {line}"));
        }
    }
    out
}

/// How much the talks about a request needed each file. One that opened many says little about each.
fn needed<'a>(turns: &[&'a Turn]) -> BTreeMap<&'a str, f64> {
    let mut out: BTreeMap<&str, f64> = BTreeMap::new();
    for turn in turns {
        let files = turn.files();
        let part = 1.0 / (files.len() as f64).sqrt();
        for file in files {
            *out.entry(file).or_default() += part * if turn.changed.contains(file) { 1.0 } else { HALF };
        }
    }
    out
}

/// The sentences that a turn is told with: what it tried and gave up, and what
/// it decided about the request, unless that stands in the rest of it.
fn notes(turn: &Turn, words: &BTreeMap<String, f64>, said: &str, replaced: &BTreeSet<&str>) -> String {
    let told = line(&format!("{} {} {said}", turn.asked, turn.then).replace("**", "").replace("__", ""));
    let about = |text: &&String| {
        let hit: Vec<f64> = stems(text).iter().filter_map(|word| words.get(word)).copied().collect();
        hit.len() > 1 && hit.iter().sum::<f64>() >= LINE && !told.contains(text.as_str()) && !replaced.contains(text.as_str())
    };
    let row = |name: &str, texts: Vec<&String>| if texts.is_empty() { String::new() } else { format!("\n{name}: {}", texts.iter().map(|text| cut(text, GIST)).collect::<Vec<_>>().join(" / ")) };
    row("Decided", turn.decided.iter().filter(about).take(NOTES).collect()) + &row("Tried and dropped", turn.dropped.iter().take(NOTES).collect())
}

/// What goes with a request.
#[derive(Default)]
pub struct Recalled<'a> {
    /// How earlier talks about it ended.
    pub text: Option<String>,
    /// How much they needed each file. Empty when none is surely about it.
    pub needed: BTreeMap<&'a str, f64>,
}

/// What to do when a request says nothing to us: the agent knows what it means,
/// and how the code and the earlier talks would say it. It is told once.
pub fn hint(trail: &Trail, own: &str, asked: &str, log: &str) -> Option<String> {
    const HINT: &str = "If this goes on with earlier work or needs a file you cannot name, ask once with the same thing in the words of the code or of the earlier talks: `trodden trail <words>` finds talks, `trodden map <words>` files. Otherwise just go ahead.";
    let asked = line(&typed(asked));
    let things = telling(&asked).iter().filter(|word| !is_chore(word) && !is_place(word)).count();
    // What the session has heard already needs no search.
    let more = || trail.turns(own).iter().any(|turn| !begun(turn, log));
    (things > SUBJECT && !heard(log, HINT) && more()).then(|| HINT.to_owned())
}

/// Whether a session has heard how a turn ended, whole or cut. The start of an answer shows it.
fn begun(turn: &Turn, log: &str) -> bool {
    heard(log, &(if turn.said.is_empty() { &turn.left } else { &turn.said }).chars().take(120).collect::<String>())
}

/// What goes with a request. `log` holds what this session has already heard, and `own` is its name.
pub fn recall<'a>(trail: &'a Trail, own: &str, asked: &str, log: &str) -> Recalled<'a> {
    const HEAD: &str = "Earlier sessions in this project were about what the user asks now. This is how they ended, word for word, the oldest first. The user may refer to it without saying so. Build on it instead of finding it out again. Where two of them differ, the later one holds; lines may have moved since.";
    const MORE: &str = "Shorter, what else was said about it. A day and time prints the whole answer, as in";
    const LIKE: &str = "Earlier talks that may be about this. When one is, print its whole answer with its day and time, as in";
    const PLANS: &str = "The user points back at a talk, perhaps in other words than were used then. These also ended in a plan and changed no file. If one of them is meant, print it with its day and time, as in";
    let turns = trail.turns(own);
    let asked = line(&typed(asked));
    let found = about(&turns, &asked);
    let begun = |turn: &Turn| begun(turn, log);
    let told = |turn: &Turn| turn.asked == asked || turn.then == asked || begun(turn) && (turn.said.chars().count() <= OLDER || heard(log, &turn.said));
    let needed = needed(&found.near);
    let (more, most) = if found.near.is_empty() { (LIKE, MAYBE) } else { (MORE, NAMED) };
    let near: Vec<&Turn> = found.near.into_iter().filter(|turn| !told(turn)).collect();
    let mut parts: Vec<(&Turn, String)> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut left = ASIDE - HEAD.chars().count();
    let standing = trail.standing(&near);
    let decided = if near.iter().all(|turn| turn.decided.is_empty()) { Vec::new() } else { choice::list(&turns, |turn| &turn.decided) };
    let replaced: BTreeSet<&str> = decided.iter().filter(|decision| decision.replaced.is_some()).map(|decision| decision.text).collect();
    // The newest is what holds, so it is cut last.
    for (at, turn) in near.iter().rev().enumerate() {
        let room = (left / (near.len() - at)).max(500);
        // What may be told beside the answer takes its room from it.
        let beside = notes(turn, &found.words, "", &replaced).chars().count();
        let said = excerpt(&turn.said, &found.words, room.saturating_sub(beside).max(GIST));
        let text = trail.told(turn, &standing, &notes(turn, &found.words, &said, &replaced), |_| said.clone());
        let size = heading(turn).chars().count() + text.chars().count() + 2;
        if size > left {
            break;
        }
        left -= size;
        known.insert(turn.at.clone());
        parts.push((turn, text));
    }
    let mut out = Vec::new();
    if !parts.is_empty() {
        out.push(HEAD.to_owned());
    }
    let mut before = "";
    for (turn, text) in parts.into_iter().rev() {
        // Requests that went on with one another are one talk under one heading.
        let head = if turn.asked == before { format!("Later in this talk, {}", moment(turn)) } else { heading(turn) };
        out.push(head + &text);
        before = &turn.asked;
    }
    let mut list = |head: &str, turns: Vec<&Turn>, most: usize| {
        // What was told in part may still have a line that was not.
        let rows = turns.into_iter().filter(|turn| !told(turn)).map(|turn| (turn, gist(&turn.said, &found.words, log))).filter(|(turn, gist)| !(gist.is_empty() && begun(turn)) && known.insert(turn.at.clone()));
        let rows: Vec<(&Turn, String)> = rows.take(most).collect();
        if let Some((first, _)) = rows.first() {
            let row = |(turn, gist): &(&Turn, String)| format!("- {}: {}{}{gist}", moment(turn), cut(&turn.asked, 110), if gist.is_empty() { "" } else { " => " });
            out.push(format!("{head} `trodden trail {}`:\n{}", moment(first), rows.iter().map(row).collect::<Vec<_>>().join("\n")));
        }
        rows.len()
    };
    // What did not fit comes first.
    let named = list(more, near.iter().rev().copied().chain(found.more).collect(), most);
    list(PLANS, found.plans, NAMED - named);
    Recalled { text: (!out.is_empty()).then(|| out.join("\n\n")), needed }
}

#[cfg(test)]
mod tests {
    use agent_sessions::Event;
    use serde_json::json;

    use super::*;

    fn recall(trail: &Trail, own: &str, asked: &str, log: &str) -> Option<String> {
        super::recall(trail, own, asked, log).text
    }

    #[test]
    fn a_request_brings_back_the_talk_about_it() {
        let mut turns: Vec<Turn> = (1..=28).flat_map(|day| (0..5).map(move |n| turn(day, &format!("Change the colour of box {day}{n} on the page"), &format!("The box {day}{n} on the page has its colour now. {}", "It was in the list. ".repeat(8))))).collect();
        turns.push(turn(1, "Why does the coupon export time out?", "The export reads every coupon alone in `export.rs`. A batch of 200 solves it, I have not changed it yet."));
        let trail = trail(turns);
        let asked = "OK, do the coupon export the way we discussed";
        assert!(!tell(&trail, "").unwrap().contains("batch of 200"), "the start has no room for it");
        let said = recall(&trail, "", asked, "").unwrap();
        assert!(said.contains("Asked: Why does the coupon export time out?") && said.contains("batch of 200") && !said.contains("the colour of box"), "{said}");
        assert_eq!(recall(&trail, "", asked, &serde_json::json!({ "text": said }).to_string()), None, "it has heard that");
        assert_eq!(recall(&trail, "a", asked, ""), None, "a session knows what it did itself");
        assert_eq!(recall(&trail, "", "Change the page", ""), None);
    }

    #[test]
    fn a_small_errand_brings_nothing() {
        let talks = [("Write a README for the ticket shop", "The README tells how to sell a ticket."), ("The banner hides the menu on phones", "The banner is smaller now, and the README has a new picture."), ("Tickets are sold twice", "A lock keeps a seat. I fixed a typo in the README too."), ("Update the prices of the season tickets", "They are updated in the list and on the page.")];
        let trail = trail(talks.iter().enumerate().map(|(n, (asked, said))| turn(n + 1, asked, &format!("{said} {}", "It has a test and the page shows it. ".repeat(5)))).collect());
        for asked in ["Fix the typo in the README", "Update the page", "Zorpa mi velunta README", "漢字 README"] {
            assert_eq!(recall(&trail, "", asked, ""), None, "{asked}");
        }
        let said = recall(&trail, "", "The banner hides the menu again", "").unwrap();
        assert!(said.contains("Asked: The banner hides") && !said.contains("season tickets"), "{said}");
    }

    #[test]
    fn a_talk_tells_what_it_decided_and_gave_up() {
        let mut talk = turn(3, "How do we store the invoices of a tenant?", &format!("{} The table has an index.", "It is written down in the notes. ".repeat(12)));
        talk.decided = vec!["We store the invoices of a tenant in Postgres, because two workers write at once.".into(), "The menu stays on the left, because thumbs reach it.".into()];
        talk.dropped = vec!["I tried a file per tenant, but it broke with two workers.".into()];
        let later = Turn { decided: vec!["We store the invoices of a tenant in SQLite instead of Postgres.".into()], ..turn(9, "Move the poster", "It hangs on the other wall. It hangs there well, and people see it from the street.") };
        let asked = "The invoices of a tenant are stored twice";
        let among = |more: Vec<Turn>| trail((11..=18).map(|day| turn(day, &format!("Paint box{day} on the wall"), &"It has two layers of paint now. ".repeat(6))).chain(more).collect());
        let said = recall(&among(vec![talk.clone()]), "", asked, "").unwrap();
        assert!(said.contains("\nDecided: We store the invoices of a tenant in Postgres, because two workers write at once.\nTried and dropped: I tried a file per tenant, but it broke with two workers.\n") && !said.contains("thumbs"), "{said}");
        let said = recall(&among(vec![talk.clone(), later]), "", asked, "").unwrap();
        assert!(!said.contains("in Postgres"), "a later talk decided it anew: {said}");
        talk.said = format!("{} {}", talk.decided[0], talk.said);
        let said = recall(&among(vec![talk]), "", asked, "").unwrap();
        assert_eq!(said.matches("because two workers").count(), 1, "it stands in the answer: {said}");
    }

    fn plan(day: usize, asked: &str, about: &str) -> Turn {
        Turn { changed: BTreeSet::new(), said: format!("{about}\n{}", "It goes into a file of its own, with a test beside it.\n".repeat(14)), ..turn(day, asked, "") }
    }

    #[test]
    fn a_word_of_many_talks_still_tells_them_apart() {
        let things = ["gift cards", "coupons", "refunds", "points", "receipts", "invoices", "returns", "holds"];
        let trail = trail(things.iter().enumerate().map(|(n, thing)| plan(n + 1, &format!("How would you do {thing}?"), &format!("The {thing} are stored per order. A gift card counts as money, so an order with a gift card is paid in full."))).collect());
        let said = recall(&trail, "", "Build the gift cards now, the way we discussed.", "").unwrap();
        assert!(said.starts_with("Earlier sessions") && said.find("How would you do gift cards?").unwrap() < said.find("How would you do coupons?").unwrap_or(usize::MAX), "{said}");
    }

    #[test]
    fn a_talk_in_other_words_is_named() {
        let talks = vec![plan(3, "People want to choose when the parcel comes.", "Three windows a day."), turn(4, "Rename the mug", &"The mug has its new name now. ".repeat(30))];
        let trail = trail(talks);
        let said = recall(&trail, "", "OK, build the delivery slots that we talked about.", "").unwrap();
        assert!(said.contains("`trodden trail 2026-12-03 10:00:00`") && said.contains("- 2026-12-03 10:00:00: People want to choose") && !said.contains("Rename the mug"), "{said}");
        assert_eq!(recall(&trail, "", "OK, build the delivery slots for the van.", ""), None, "nobody spoke of a talk");
    }

    /// Reads a talk as an agent's log tells it: `>` the user, `!` a program, `*` a change to a file, else the agent.
    fn read(talk: &[&str]) -> Vec<Turn> {
        let event = |(at, line): (usize, &&str)| {
            let kind = match line.split_at(1) {
                (">", text) => EventKind::User(text.into()),
                ("!", text) => EventKind::Notice(text.into()),
                ("*", file) => EventKind::Call { id: at.to_string(), name: "Edit".into(), input: json!({ "file_path": format!("/repo/{file}"), "old_string": "a", "new_string": "b" }) },
                _ => EventKind::Agent((*line).into()),
            };
            Event { cwd: None, at: Some(format!("2026-12-01T10:{at:02}:00Z")), kind }
        };
        let session = Session { agent: "claude".into(), id: "s".into(), cwd: Some("/repo".into()), sidechain: false, conversation: None, events: talk.iter().enumerate().map(event).collect() };
        walked(&session, &Repo::open(Path::new("/repo"))).turns
    }

    #[test]
    fn a_word_about_something_that_finished_later_does_not_replace_the_answer() {
        let answer = "The price is kept in cents, because the bank sends cents. A refund is booked as a second payment, never as a change of the first one.";
        let turns = read(&[">How do we store the price?", "I look at the table first.", "*src/pay.rs", answer, "!The tests finished.", "The tests are green."]);
        assert_eq!(turns[0].said, format!("The tests are green.\n\nBefore that it had answered:\n{answer}"));
        let turns = read(&[">How do we store the price?", answer, "!The tests finished.", &format!("They failed. {answer}")]);
        assert!(turns[0].said.starts_with("They failed.") && !turns[0].said.contains("Before that"), "the later answer says it all");
    }

    #[test]
    fn work_that_was_cut_off_says_where_it_stood() {
        let turns = read(&[">Move all nine mails to the new frame", "I start with the login mail.", "*src/mail/login.rs", "Five of nine are done.", "*src/mail/refund.rs", "!You have hit your limit"]);
        assert_eq!(turns[0].left, "The session ended before this was done. Its last steps:\n- I start with the login mail.\n- Five of nine are done.");
        let trail = trail(turns);
        let said = recall(&trail, "", "the mails were not finished, do the rest", "{}").unwrap();
        assert!(said.contains("Not finished: The session ended") && said.contains("- Five of nine are done."), "{said}");
        let done = read(&[">Move all nine mails to the new frame", "I start.", "*src/mail/login.rs", &"All nine are moved. ".repeat(6)]);
        assert_eq!(done[0].left, "");
    }

    #[test]
    fn a_short_answer_of_the_user_goes_on_with_the_request_before_it() {
        let turns = read(&[">How long should we hold a reserved seat?", &"Fifteen minutes would do. ".repeat(5), ">no, make it 20", &"A seat is held for 20 minutes now. ".repeat(4)]);
        assert_eq!((turns[1].asked.as_str(), turns[1].then.as_str()), ("How long should we hold a reserved seat?", "no, make it 20"));
    }

    #[test]
    fn a_talk_is_headed_by_what_it_was_about() {
        let done = |what: &str| format!("{what} {}", "It has a test, and the page shows it. ".repeat(4));
        let turns = read(&[">Show the opening hours on the front page, and mark the day it is today", "*src/hours.rs", &done("The hours are there."), ">ok super", &done("Good."), ">when will it all be ready, it has been hours", &done("In ten minutes."), ">thanks, keep going, take as long as you need", &done("Soon."), ">Now let people order a table for a birthday", &done("They can.")]);
        let heads: Vec<(&str, &str)> = turns.iter().map(|turn| (turn.asked.as_str(), turn.then.as_str())).collect();
        let hours = "Show the opening hours on the front page, and mark the day it is today";
        assert_eq!(heads[..2], [(hours, ""), (hours, "")], "what says nothing is left out");
        assert!(heads[2..4].iter().all(|(asked, _)| *asked == hours) && heads[4].0.starts_with("Now let people"), "{heads:?}");
        let said = recall(&trail(turns), "", "The opening hours on the front page are wrong on holidays", "").unwrap();
        assert!(said.matches("Asked: Show the opening hours").count() == 1 && said.contains("\n\nLater in this talk, 2026-12-01 10:04:00\n"), "one talk has one heading: {said}");
    }

    #[test]
    fn where_we_were_is_the_latest_work() {
        let mut turns: Vec<Turn> = (1..=20).map(|day| turn(day, &format!("Where do we show box{day}, and did we leave room for it?"), &format!("Box{day} is on the left. {}", "We left room where we could. ".repeat(6)))).collect();
        turns.push(Turn { left: "The session ended before this was done. Its last steps:\n- Four of nine mails are moved.".into(), changed: BTreeSet::from(["src/mail.rs".into()]), ..turn(27, "Move the mails to the new frame", "") });
        turns.push(turn(28, "Print the menu as a poster", &"The poster has two columns. ".repeat(5)));
        let trail = trail(turns);
        for asked in ["where did we leave off?", "where were we?", "what is the latest status?"] {
            let said = recall(&trail, "", asked, "").unwrap_or_else(|| panic!("nothing for {asked}"));
            assert!(said.find("Four of nine").unwrap() < said.find("two columns").unwrap() && said.matches("\n## ").count() == SEEDS && !said.contains("box12,"), "{asked}: {said}");
        }
        assert_eq!(recall(&trail, "", "ok, go on", ""), None, "that is about this session");
    }

    #[test]
    fn how_far_something_is_says_its_latest_talk() {
        let mut turns: Vec<Turn> = (1..=24).map(|day| turn(day, &format!("Rename box {day} on the page"), &format!("Box {day} has its new name. {}", "It was easy. ".repeat(8)))).collect();
        turns.push(turn(2, "How would you do the parking map for visitors?", &"The parking map for visitors is a picture with numbers. ".repeat(4)));
        turns.push(turn(26, "Draw the parking map", &"The parking map shows 40 of 60 places now. ".repeat(4)));
        let said = recall(&trail(turns), "", "what is the status of the parking map, where did we stop?", "").unwrap();
        assert!(said.contains("40 of 60") && !said.contains("## 2026-12-02") && said.contains("- 2026-12-02 10:00:00: How would you do the parking map") && !said.contains("Rename box"), "{said}");
    }

    #[test]
    fn a_few_talks_are_told_and_a_few_more_named() {
        let what = |day: usize| if day.is_multiple_of(2) { "coupon export" } else { "front page" };
        let turns = (1..=28).map(|day| turn(day, &format!("Change the {}, part{day}", what(day)), &format!("Part{day} of the {} writes its own file. {}", what(day), "It is fast. ".repeat(10)))).collect();
        let said = recall(&trail(turns), "", "Do what we said about the coupon export for each shop", "").unwrap();
        assert_eq!((said.matches("\n## ").count(), said.matches("\n- 2026").count()), (TOLD, NAMED), "{said}");
        assert!(said.contains("prints the whole answer, as in `trodden trail 2026-12-"), "{said}");
    }

    /// A folder with several projects, and what was done in each.
    fn projects() -> Vec<Turn> {
        let work = |day: usize, places: &[(&str, usize)], asked: &str, said: &str| Turn { places: places.iter().map(|(place, calls)| ((*place).to_owned(), *calls)).collect(), changed: BTreeSet::new(), ..turn(day, asked, &format!("{said} {}", "It is tested. ".repeat(6))) };
        let mut turns = vec![
            work(3, &[("lumen/lumen-web", 9)], "Make the banner on the front page smaller", "The banner is 300 pixels high now."),
            work(9, &[("harbor", 7), ("lumen/lumen-web", 1)], "Make the banner on the front page smaller there too", "The banner is 200 pixels high now, and the front page loads faster."),
            work(11, &[("lumen/lumen-web", 5)], "The price list opens an hour late", "The price list opens in time now. The flag of Harbor on its page is blue."),
            work(12, &[("harbor", 5)], "The tide table is an hour off", "The tide table knows summer time now."),
        ];
        turns.extend((13..=28).map(|day| work(day, &[(["lumen/lumen", "harbor", "api"][day % 3], 4)], &format!("Rename box{day}"), "It has a new name.")));
        turns
    }

    #[test]
    fn a_request_that_names_a_project_gets_its_talks() {
        let trail = trail(projects());
        let ask = |asked: &str| recall(&trail, "", asked, "").unwrap_or_default();
        let said = ask("The banner on the front page of lumen-web is too small now");
        assert!(said.contains("300 pixels") && !said.contains("200 pixels"), "{said}");
        let said = ask("harbor'zo front page banner'mi velunta drizo");
        assert!(said.contains("200 pixels") && !said.contains("300 pixels"), "{said}");
        let said = ask("The front page of Harbor needs the banner that has 300 pixels");
        assert!(said.contains("200 pixels"), "{said}");
        let said = ask("where did we leave off with lumen?");
        assert!(said.contains("Rename box27") && !said.contains("Rename box28"), "{said}");
        let said = ask("Is there a tide table in lumen, one that knows summer time?");
        assert!(said.contains("summer time now"), "nothing better matches: {said}");
    }

    #[test]
    fn a_line_about_a_project_counts_wherever_the_work_was() {
        let mut turns = projects();
        turns.push(Turn { places: BTreeMap::from([("harbor".to_owned(), 5)]), ..turn(12, "Put the flag on the page", &"The flag is on the page, at the top of it. ".repeat(3)) });
        let said = recall(&trail(turns), "", "Which colour did the flag of Harbor get on the page?", "").unwrap();
        assert!(said.contains("Put the flag") && said.contains("is blue"), "{said}");
    }

    #[test]
    fn a_request_belongs_to_the_project_whose_talks_hold_its_words() {
        let mut turns = projects();
        for (day, place, asked, said) in [(10, "lumen/lumen", "The opening table is an hour off", "The opening table is an hour off in summer because of the server. "), (12, "harbor", "Print the tide table", "The tide table has a line for each hour of a summer day. ")] {
            turns.push(Turn { places: BTreeMap::from([(place.to_owned(), 5)]), ..turn(day, asked, &said.repeat(3)) });
        }
        let said = recall(&trail(turns), "", "The tide table is an hour off again since summer time began", "").unwrap();
        assert!(said.contains("The tide table knows") && !said.contains("opening table"), "{said}");
    }

    #[test]
    fn a_name_is_found_as_it_is_written() {
        let owners = BTreeSet::from(["lumen/lumen", "lumen/lumen-web", "harbor", "api"]);
        let found = |text: &str| named(text, &owners).0.into_iter().collect::<Vec<_>>();
        assert_eq!(found("Lumen's banner"), ["lumen/lumen", "lumen/lumen-web"], "both lie in a folder of that name");
        assert_eq!((found("lumen web'zorpa velunta"), found("lumenweb is slow")), (vec!["lumen/lumen-web"], vec!["lumen/lumen-web"]));
        assert_eq!((found("harborzo mi velunta"), found("the apiary")), (vec!["harbor"], vec![]));
    }

    #[test]
    fn a_talk_belongs_to_the_repositories_it_touched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for file in ["harbor/.git/HEAD", "harbor/src/a.rs", "lumen/web/.git/HEAD", "lumen/web/b.ts", "notes.md"] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), "x").unwrap();
        }
        let event = |kind: EventKind| Event { cwd: None, at: Some("2026-12-01T10:00:00Z".into()), kind };
        let user = |text: &str| event(EventKind::User(text.into()));
        let done = || event(EventKind::Agent("It is done, and the tests are green again after the change that was made. All of it is written down.".into()));
        let call = |name: &str, input: Value| event(EventKind::Call { id: "c".into(), name: name.into(), input });
        let run = |command: &str| call("Bash", json!({ "command": command }));
        let events = vec![
            user("Look at the file in the harbor and mend it"), call("Read", json!({ "file_path": root.join("harbor/src/a.rs") })), run("git -C lumen/web log -3"), run("cd harbor && cargo test"), done(),
            user("And what does that mean for the people who use it?"), done(),
            user("Now the notes in the folder above, please"), call("Read", json!({ "file_path": root.join("notes.md") })), run("cd lumen/web && npm test"), done(),
        ];
        let session = Session { agent: "claude".into(), id: "s".into(), cwd: Some(root.clone()), sidechain: false, conversation: None, events };
        let turns = walked(&session, &Repo::open(&root)).turns;
        let places = |at: usize| turns[at].places.iter().map(|(place, calls)| (place.as_str(), *calls)).collect::<Vec<_>>();
        assert_eq!(places(0), [("harbor", 2), ("lumen/web", 1)]);
        assert_eq!((places(1), places(2)), (places(0), vec![("lumen/web", 1)]), "an answer without work goes on with what was before it");
    }

    #[test]
    fn what_was_decided_last_comes_last() {
        let mut turns: Vec<Turn> = (5..=28).map(|day| Turn { changed: BTreeSet::from([format!("src/page{day}.rs")]), ..turn(day, &format!("Rename box {day}"), &format!("Box {day} has its new name. {}", "It was easy. ".repeat(8))) }).collect();
        turns.push(turn(1, "How long is a seat held during the checkout?", "A seat is held for 15 minutes in the checkout, then it is free for the next customer again."));
        turns.push(turn(3, "People drop out while they pay", "`HOLD_MINUTES = 20` for everybody. 149 of the 162 who dropped out would have made it."));
        turns.extend((6..=9).map(|day| Turn { changed: BTreeSet::new(), ..turn(day, "Is it live?", &"It is live since this morning. ".repeat(4)) }));
        let said = recall(&trail(turns), "", "The kiosk needs a checkout too, hold the seat there like in the shop", "{}").unwrap();
        let at = |text: &str| said.find(text).unwrap_or_else(|| panic!("{text} is missing in {said}"));
        assert!(at("15 minutes") < at("HOLD_MINUTES = 20") && said.contains("the later one holds"), "both changed `src/a.rs`: {said}");
    }

    #[test]
    fn one_rare_word_in_a_long_past_is_not_enough() {
        let mut turns: Vec<Turn> = (0..200).map(|day| turn(day % 28 + 1, &format!("Change part{day} of the area{day}"), &format!("Changed part{day}, and the area{day} is done."))).collect();
        turns.push(turn(3, "Can the staff list be exported as a spreadsheet?", "Yes, the export writes one row for each person."));
        let turns: Vec<&Turn> = turns.iter().collect();
        assert!(about(&turns, "What does the parser module export from its main file?").near.is_empty());
        assert_eq!(about(&turns, "Add the phone number to the staff export").near.len(), 1);
    }

    #[test]
    fn a_single_line_is_told_without_the_rest_of_its_answer() {
        let mut turns: Vec<Turn> = (2..=28).map(|day| turn(day, &format!("Rename box {day}"), &format!("Box {day} has its new name. {}", "It was easy. ".repeat(8)))).collect();
        turns.push(turn(1, "Log people in with a code", &format!("{}\nThe session lives in a cookie `shop_sid` for 30 days.\n{}", "The code has six digits. ".repeat(20), "Five wrong codes lock it. ".repeat(20))));
        let said = recall(&trail(turns), "", "The privacy page needs a list of our cookies, and what a session is", "{}").unwrap();
        assert!(said.contains(": Log people in with a code => The session lives in a cookie `shop_sid` for 30 days.") && !said.contains("Five wrong codes"), "{said}");
    }

    #[test]
    fn a_long_answer_is_cut_down_to_what_was_asked() {
        let text = format!("Two things were decided.\n{}\nA voucher is valid for 3 years.\n{}", "The page is blue.\n".repeat(30), "The page is wide.\n".repeat(30));
        let short = excerpt(&text, &BTreeMap::from([("=disco".into(), 2.0), ("vouch".into(), 3.0)]), 120);
        assert!(short.starts_with("Two things were decided.\n") && short.contains("[…]\nA voucher is valid for 3 years.") && short.chars().count() <= 130, "{short}");
    }

    fn turn(day: usize, asked: &str, said: &str) -> Turn {
        Turn { at: format!("2026-12-{day:02}T10:00:00Z"), asked: asked.into(), then: String::new(), said: said.into(), changed: BTreeSet::from(["src/a.rs".to_owned()]), ..Turn::default() }
    }

    fn trail(turns: Vec<Turn>) -> Trail {
        Trail { root: PathBuf::new(), forgotten: Vec::new(), walked: vec![Walked { id: "a".into(), turns, visits: BTreeMap::from([("src/a.rs".into(), (3, 1)), ("src/b.rs".into(), (4, 0))]) }] }
    }

    #[test]
    fn the_newest_is_told_in_full_and_the_old_by_name() {
        let long = "It is the cache in `src/a.rs`. ".repeat(100);
        let trail = trail((1..=28).map(|day| turn(day, &format!("Request {day}"), &format!("{day} {long}"))).collect());
        let said = tell(&trail, "").unwrap();
        assert!(said.chars().count() <= ROOM, "{}", said.chars().count());
        assert!(said.contains("## 2026-12-28 10:00\nAsked: Request 28\nChanged: src/a.rs\nEnded with: 28 It is"));
        assert!(said.find("Request 28").unwrap() < said.find("Request 27").unwrap());
        assert!(said.contains("- 2026-12-20: Request 20 (src/a.rs)"), "{said}");
        assert!(tell(&trail, "a").is_none(), "a session knows what it did itself");
    }

    #[test]
    fn a_copy_of_a_turn_is_told_once() {
        assert_eq!(trail(vec![turn(1, "x", "y"), turn(1, "x", "y"), turn(2, "z", "y")]).turns("").len(), 2);
    }

    #[test]
    fn a_change_counts_more_than_a_look() {
        assert_eq!(trail(Vec::new()).worn(), BTreeMap::from([("src/a.rs", 5), ("src/b.rs", 4)]));
    }
}
