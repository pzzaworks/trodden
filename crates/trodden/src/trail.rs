//! What earlier sessions did and found out in a project, in the words they
//! ended with, and the files they went through on the way.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use agent_sessions::seek::{EMPTY, heard, stems};
use agent_sessions::words::{cut, hide, line, typed, visible};
use agent_sessions::{EventKind, Session, pages};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git;
use crate::miss::{changed, opened};
use crate::repo::Repo;

/// Agents cut a longer note from a hook.
pub const ROOM: usize = 9_300;
/// The newest answer is the one the user most likely comes back to.
const NEWEST: usize = 4_500;
const OLDER: usize = 1_300;
/// What answers may fill. The rest lists what else there is.
const ANSWERS: usize = 7_600;
/// What may be added to one request, for one or two answers from long ago.
const ASIDE: usize = 6_000;
/// Two texts that share less than about two rare words are not about the same thing.
const RELATED: f64 = 7.0;
/// Unless the user says that there was a talk: then the closest one is meant.
const REFERRED: f64 = 2.5;
/// In a long past one rare word is worth that much alone. So a text also has to share
/// two words with a request, and this much of all that the request is about.
const COVERED: f64 = 0.25;
/// In a young project every word is rare. It is weighed as if there had been this many requests.
const YOUNG: usize = 30;
/// How people point back at a talk. The words say that there was one, not what it was about.
const BACK: &[&str] = &[
    "discu", "agree", "talke", "propo", "sugge", "plann", "settl", "decid", "worke", "earli", "previ", "befor", "yeste", "said", "menti",
    "konus", "anlas", "dedig", "soyle", "planl", "oncek", "bespr", "verei", "gepla", "acord", "habla", "conve",
];
/// How a user asks for the rest of something that was cut off.
const REST: &[&str] = &["conti", "finis", "stopp", "resum", "unfin", "rest", "remai", "left", "devam", "yarim", "kaldi", "kalmi", "bitir", "kalan", "tamam", "weite", "ferti", "segui", "sigue", "reste", "repre", "fini"];
/// Single lines of other talks are told by the words they share with a request.
const LINE: f64 = 4.5;
const LINES: usize = 8;
/// A plan is longer than the answer to a question.
const PLAN: usize = 600;
const PLANS_TOLD: usize = 20;
/// An answer below this says "Done." and no more.
const TELLING: usize = 80;
/// A request below this goes on with the one before it: "no, make it 50".
const GOES_ON: usize = 30;
/// Of work that was cut off, so many of the last things the agent said it was doing.
const STEPS: usize = 6;
/// So many answers to a request are looked for, and so many told with what came after them.
const SEEDS: usize = 3;
const TOLD: usize = 7;
/// Two turns that share this much of what is special in them are about the same thing.
const ALIKE: f64 = 0.16;
/// What a file that only the two of them changed adds to that, and one of three turns a third of it.
const FILE: f64 = 0.8;
/// Of the files an answer names, so many are told to have changed since.
const MOVED_ON: usize = 5;

/// One request and how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub at: String,
    pub asked: String,
    pub said: String,
    pub changed: BTreeSet<String>,
    /// Where the work stood when the session ended before it was done. Empty for all other turns.
    pub left: String,
}

/// A request while its session is read.
struct Open {
    turn: Turn,
    seen: BTreeSet<String>,
    /// What the agent has said since it last did something.
    words: String,
    /// What it said before it waited for the user, or for a program to finish.
    answers: Vec<String>,
    /// What it said before it went on working.
    steps: Vec<String>,
    /// What is not done on the agent's own list.
    list: Vec<String>,
    busy: bool,
}

impl Open {
    fn new(at: String, asked: String) -> Self {
        let turn = Turn { at, asked, said: String::new(), changed: BTreeSet::new(), left: String::new() };
        Self { turn, seen: BTreeSet::new(), words: String::new(), answers: Vec::new(), steps: Vec::new(), list: Vec::new(), busy: true }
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
        self.steps.extend(words.lines().find(|line| !line.trim().is_empty()).map(str::to_owned));
        self.busy = true;
        // `TodoWrite` and `todowrite` keep "todos", `update_plan` a "plan".
        if let Some(list) = input["todos"].as_array().or_else(|| input["plan"].as_array()) {
            let open = list.iter().filter(|item| !matches!(item["status"].as_str(), Some("completed" | "cancelled")));
            self.list = open.filter_map(|item| item["content"].as_str().or_else(|| item["step"].as_str())).map(str::to_owned).collect();
        }
    }

    /// The turn as it is kept. `last` is the one its session ended with.
    fn close(mut self, last: bool) -> (Turn, BTreeSet<String>) {
        self.waits();
        if last && self.busy && !(self.steps.is_empty() && self.turn.changed.is_empty()) {
            let from = self.steps.len().saturating_sub(STEPS);
            let list = |items: &[String]| items.iter().map(|item| format!("\n- {}", cut(&hide(&line(item)), 220))).collect::<String>();
            self.turn.left = format!("The session ended before this was done. Its last steps:{}", list(&self.steps[from..]));
            if !self.list.is_empty() {
                self.turn.left.push_str(&format!("\nStill open on its list:{}", list(&self.list[..self.list.len().min(8)])));
            }
        }
        self.turn.said = cut(&hide(visible(&ending(&self.answers)).trim()), NEWEST);
        (self.turn, self.seen)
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
    /// In how many turns a file was opened, and in how many it was changed.
    visits: BTreeMap<String, (usize, usize)>,
}

/// Everything known about the way through one project.
pub struct Trail {
    root: PathBuf,
    walked: Vec<Walked>,
}

fn walked(session: &Session, repo: &Repo) -> Walked {
    let mut out = Walked { id: session.id.clone(), ..Walked::default() };
    let inside = session.cwd.as_deref().is_some_and(|cwd| repo.relative(cwd).is_some());
    let mut open: Option<Open> = None;
    // What the last request that stands for itself was about.
    let mut head = String::new();
    let mut close = |open: Option<Open>, last: bool| {
        let Some((turn, seen)) = open.map(|open| open.close(last)) else { return };
        for file in seen.iter().chain(&turn.changed).collect::<BTreeSet<_>>() {
            let visits = out.visits.entry(file.clone()).or_default();
            visits.0 += 1;
            visits.1 += usize::from(turn.changed.contains(file));
        }
        // A session above the project may have been about another one.
        let ours = inside || !seen.is_empty() || !turn.changed.is_empty();
        if ours && (turn.said.chars().count() >= TELLING || !turn.left.is_empty()) {
            out.turns.push(turn);
        }
    };
    for (at, event) in session.events.iter().enumerate() {
        match &event.kind {
            EventKind::User(text) => {
                close(open.take(), false);
                let own = cut(&hide(&line(&typed(text))), 400);
                let asked = if own.chars().count() < GOES_ON && !head.is_empty() { format!("{}, then: {own}", cut(&head, 300)) } else { own.clone() };
                if own.chars().count() >= GOES_ON || head.is_empty() {
                    head = own;
                }
                open = Some(Open::new(event.at.clone().unwrap_or_default(), asked));
            }
            EventKind::Agent(text) => {
                if let Some(open) = &mut open {
                    open.says(text);
                    open.turn.at = event.at.clone().unwrap_or_else(|| std::mem::take(&mut open.turn.at));
                }
            }
            EventKind::Notice(_) => open.iter_mut().for_each(Open::waits),
            EventKind::Call { input, .. } => {
                if let Some(open) = &mut open {
                    open.works(input);
                    open.seen.extend(opened(session, at, repo));
                    open.turn.changed.extend(changed(session, at, repo));
                }
            }
            _ => {}
        }
    }
    close(open, true);
    out
}

impl Trail {
    pub fn read(repo: &Repo) -> Self {
        // The store is named after the main checkout, so that worktrees share it.
        let mut roots = repo.checkouts().to_vec();
        roots.sort_by_key(|root| (!root.join(".git").is_dir(), root.clone()));
        Self { root: repo.to_path_buf(), walked: pages::read("trodden-trail", &roots, |session| walked(session, repo)) }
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
        let later: BTreeSet<&String> = self.walked.iter().flat_map(|walked| &walked.turns).filter(|other| other.at > turn.at).flat_map(|other| &other.changed).collect();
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

    /// Whether somebody went on with what a session left undone.
    fn went_on(&self, turn: &Turn) -> bool {
        self.walked.iter().flat_map(|walked| &walked.turns).any(|other| other.at > turn.at && other.changed.iter().any(|path| turn.changed.contains(path)))
    }

    /// One turn in full, as far as `most` allows.
    pub fn whole(&self, turn: &Turn, most: usize) -> String {
        self.told(turn, |text| cut(text, most))
    }

    /// One turn, with its answer as short as `fit` makes it.
    fn told(&self, turn: &Turn, fit: impl Fn(&str) -> String) -> String {
        let mut out = format!("## {}\nAsked: {}", turn.at.get(..16).unwrap_or(&turn.at).replace('T', " "), turn.asked);
        if !turn.changed.is_empty() {
            out.push_str(&format!("\nChanged: {}", turn.changed.iter().take(12).map(String::as_str).collect::<Vec<_>>().join(", ")));
        }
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

    /// How often each file was needed. Changing one says more than opening it.
    pub fn worn(&self) -> BTreeMap<&str, usize> {
        let mut out: BTreeMap<&str, usize> = BTreeMap::new();
        for (file, (opened, changed)) in self.walked.iter().flat_map(|walked| &walked.visits) {
            *out.entry(file).or_default() += opened + 2 * changed;
        }
        out
    }
}

/// When a turn ended, to the second, so that it names one.
pub fn moment(turn: &Turn) -> String {
    turn.at.get(..19).unwrap_or(&turn.at).replace('T', " ")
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
    let mut left = ROOM - HEAD.chars().count();
    let mut out = vec![HEAD.to_owned()];
    let mut rest = turns.iter();
    for (at, turn) in rest.clone().enumerate() {
        let text = trail.whole(turn, if at == 0 { NEWEST } else { OLDER });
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
    for turn in rest {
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
    turn.changed.is_empty() && turn.said.chars().count() > PLAN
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
        Self { asked: stems(&turn.asked), changed: turn.changed.clone(), said }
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
    fn new(turns: &[&Turn]) -> Self {
        let words: Vec<Words> = turns.iter().map(|turn| Words::of(turn)).collect();
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for words in &words {
            for word in words.asked.iter().chain(words.said.keys().filter(|word| !words.asked.contains(*word))) {
                *count.entry(word.clone()).or_default() += 1;
            }
        }
        let all = turns.len().max(YOUNG) as f64;
        // A word of many talks says less than a rare one, but it still tells two of them apart.
        let worth = count.into_iter().filter(|(word, _)| !EMPTY.contains(&word.as_str())).map(|(word, count)| (word, (all / count as f64).ln())).collect();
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
    /// When the user points back at a talk: the plans it may have been, best first.
    plans: Vec<&'a Turn>,
    /// The words by which a long answer is cut down to what matters here.
    words: BTreeMap<String, f64>,
    /// Single lines of all other turns that speak of it, best first.
    lines: Vec<(&'a Turn, &'a str)>,
}

/// The answers of earlier sessions that are about what the user asks now, and
/// what was said about the same thing after them.
fn about<'a>(turns: &'a [&'a Turn], asked: &str) -> Found<'a> {
    let mut request = stems(asked);
    // "OK, go on" is about whatever came before it.
    if request.len() < 3 {
        return Found::default();
    }
    let shelf = Shelf::new(turns);
    let all = request.len();
    request.retain(|word| !BACK.contains(&word.as_str()));
    let referred = request.len() < all;
    let rest = request.iter().any(|word| REST.contains(&word.as_str()));
    let least = if referred || rest { REFERRED } else { RELATED };
    let mut words: BTreeMap<String, f64> = request.into_iter().map(|word| (shelf.worth(&word), word)).filter(|(worth, _)| *worth > 0.0).map(|(worth, word)| (word, worth)).collect();
    let value = |at: usize| words.iter().map(|(word, worth)| worth * shelf.words[at].share(word)).sum::<f64>();
    let likely = |turn: &Turn| match turn.left.is_empty() {
        false if rest => 3.0,
        true if !(referred && is_plan(turn)) => 1.0,
        _ => 1.4,
    };
    let whole: f64 = words.values().sum();
    // Who points back means one of the talks, however little the words tell.
    let enough = |hit: &[f64]| referred || rest || hit.len() > 1 && hit.iter().sum::<f64>() >= whole * COVERED;
    let held = |at: usize| words.iter().filter(|(word, _)| shelf.words[at].holds(word)).map(|(_, worth)| *worth).collect::<Vec<_>>();
    let mut found: Vec<(f64, usize)> = (0..turns.len()).filter(|at| enough(&held(*at))).map(|at| (value(at) * likely(turns[at]), at)).collect();
    // The sort keeps the newest first among equals.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let least = least.max(found.first().map_or(0.0, |best| best.0) * 0.6);
    let plans = found.iter().map(|(_, at)| turns[*at]).filter(|turn| referred && is_plan(turn)).collect();
    let mut near: Vec<usize> = found.iter().take_while(|(value, _)| *value >= least).take(SEEDS).map(|(_, at)| *at).collect();
    // A decision is often changed in other words than it was made in, but the two are about the same.
    let mut later: Vec<(f64, usize)> = Vec::new();
    // A line that fits very well stands for its turn here.
    for seed in near.iter().copied().chain(found.iter().filter(|(value, at)| *value >= least * 0.5 && !near.contains(at)).take(SEEDS - near.len()).map(|(_, at)| *at)) {
        let after = (0..turns.len()).filter(|at| turns[*at].at > turns[seed].at && !near.contains(at));
        later.extend(after.map(|at| (shelf.alike(seed, at), at)).filter(|(alike, _)| *alike >= ALIKE));
    }
    later.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, at) in later {
        if near.len() < TOLD && !near.contains(&at) {
            near.push(at);
        }
    }
    near.sort_by(|a, b| turns[*a].at.cmp(&turns[*b].at));
    let mut lines: Vec<(f64, &Turn, &str)> = Vec::new();
    for (at, turn) in turns.iter().enumerate().filter(|(at, _)| !near.contains(at)) {
        // A line rarely names what its whole answer is about.
        let around: f64 = words.iter().filter(|(word, _)| shelf.words[at].asked.contains(*word)).map(|(_, worth)| worth * 0.5).sum();
        for text in turn.said.lines().map(str::trim).filter(|text| text.chars().count() > 20) {
            let hit: Vec<f64> = stems(text).iter().filter_map(|word| words.get(word)).copied().collect();
            let own: f64 = hit.iter().sum();
            if own > 0.0 && own + around >= LINE && enough(&hit) {
                lines.push((own + around, turn, text));
            }
        }
    }
    lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    let lines = lines.into_iter().take(LINES).map(|(_, turn, text)| (turn, text)).collect();
    // What the found questions ask about is what matters in their answers.
    for word in near.iter().flat_map(|at| &shelf.words[*at].asked) {
        let worth = shelf.worth(word) * 0.5;
        words.entry(word.clone()).and_modify(|own| *own = own.max(worth)).or_insert(worth);
    }
    Found { near: near.into_iter().map(|at| turns[at]).collect(), plans, words, lines }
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

/// What goes with a request: how earlier talks about it ended. `log` holds what
/// this session has already heard, and `own` is its name.
pub fn recall(trail: &Trail, own: &str, asked: &str, log: &str) -> Option<String> {
    const HEAD: &str = "Earlier sessions in this project were about what the user asks now. This is how they ended, word for word, the oldest first. The user may refer to it without saying so. Build on it instead of finding it out again. Where two of them differ, the later one holds; lines may have moved since.";
    const PLANS: &str = "The user points back at a talk, perhaps in other words than were used then. These also ended in a plan and changed no file. If one of them is meant, print it with its day and time, as in";
    let turns = trail.turns(own);
    let asked = line(&typed(asked));
    let found = about(&turns, &asked);
    // The start of an answer shows whether it was told, whole or cut.
    let begun = |turn: &Turn| heard(log, &(if turn.said.is_empty() { &turn.left } else { &turn.said }).chars().take(120).collect::<String>());
    let told = |turn: &Turn| turn.asked == asked || begun(turn) && turn.said.chars().count() <= OLDER;
    let near: Vec<&Turn> = found.near.into_iter().filter(|turn| !told(turn)).collect();
    let mut lines: BTreeMap<&str, (&Turn, Vec<&str>)> = BTreeMap::new();
    for (turn, text) in found.lines {
        if !told(turn) && !heard(log, &text.chars().take(120).collect::<String>()) {
            lines.entry(&turn.at).or_insert((turn, Vec::new())).1.push(text);
        }
    }
    let mut parts: Vec<(&str, String)> = lines.into_iter().map(|(at, (turn, texts))| (at, format!("## {}\nAsked: {}\nFrom the answer: {}", moment(turn), cut(&turn.asked, 100), texts.iter().map(|text| cut(text, 300)).collect::<Vec<_>>().join("\n")))).collect();
    let mut left = ASIDE - HEAD.chars().count();
    // The newest is what holds, so it is cut last.
    for (at, turn) in near.iter().rev().enumerate() {
        let text = trail.told(turn, |said| excerpt(said, &found.words, (left / (near.len() - at)).max(500)));
        let size = text.chars().count() + 2;
        if size > left {
            break;
        }
        left -= size;
        parts.push((&turn.at, text));
    }
    parts.sort_by_key(|(at, _)| *at);
    let mut out = Vec::new();
    if !parts.is_empty() {
        out.push(HEAD.to_owned());
        out.extend(parts.into_iter().map(|(_, text)| text));
    }
    let plans: Vec<&Turn> = found.plans.into_iter().filter(|turn| !near.iter().any(|other| other.at == turn.at) && !told(turn) && !begun(turn)).take(PLANS_TOLD).collect();
    if let Some(first) = plans.first() {
        let list = plans.iter().map(|turn| format!("- {}: {}", moment(turn), cut(&turn.asked, 110))).collect::<Vec<_>>().join("\n");
        out.push(format!("{PLANS} `trodden trail {}`:\n{list}", moment(first)));
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use agent_sessions::Event;
    use serde_json::json;

    use super::*;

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
        assert_eq!(turns[1].asked, "How long should we hold a reserved seat?, then: no, make it 20");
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
        let said = recall(&trail(turns), "", "The privacy page needs a list of our cookies, and how long a session lives", "{}").unwrap();
        assert!(said.contains("From the answer: The session lives in a cookie `shop_sid` for 30 days.") && !said.contains("Five wrong codes"), "{said}");
    }

    #[test]
    fn a_long_answer_is_cut_down_to_what_was_asked() {
        let text = format!("Two things were decided.\n{}\nA voucher is valid for 3 years.\n{}", "The page is blue.\n".repeat(30), "The page is wide.\n".repeat(30));
        let short = excerpt(&text, &BTreeMap::from([("=disco".into(), 2.0), ("vouch".into(), 3.0)]), 120);
        assert!(short.starts_with("Two things were decided.\n") && short.contains("[…]\nA voucher is valid for 3 years.") && short.chars().count() <= 130, "{short}");
    }

    fn turn(day: usize, asked: &str, said: &str) -> Turn {
        Turn { at: format!("2026-12-{day:02}T10:00:00Z"), asked: asked.into(), said: said.into(), changed: BTreeSet::from(["src/a.rs".to_owned()]), left: String::new() }
    }

    fn trail(turns: Vec<Turn>) -> Trail {
        Trail { root: PathBuf::new(), walked: vec![Walked { id: "a".into(), turns, visits: BTreeMap::from([("src/a.rs".into(), (3, 1)), ("src/b.rs".into(), (4, 0))]) }] }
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
