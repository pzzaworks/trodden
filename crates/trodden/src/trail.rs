//! What earlier sessions did and found out in a project, in the words they
//! ended with, and the files they went through on the way.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use agent_sessions::seek::{heard, stems};
use agent_sessions::words::{cut, hide, line, typed, visible};
use agent_sessions::{EventKind, Session, pages};
use serde::{Deserialize, Serialize};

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
const ASIDE: usize = 5_000;
/// Two texts that share less than about two rare words are not about the same thing.
const RELATED: f64 = 4.0;
/// Unless the user says that there was a talk: then the closest one is meant.
const REFERRED: f64 = 2.5;
/// In a young project every word is rare. It is weighed as if there had been this many requests.
const YOUNG: usize = 30;
/// How people point back at a talk. The words say that there was one, not what it was about.
const BACK: &[&str] = &[
    "discus", "agreed", "talked", "propos", "sugges", "planne", "settle", "decide", "worked", "earlie", "previo", "before", "yester", "said", "mentio",
    "konuşt", "konust", "anlaşt", "anlast", "dediği", "dedigi", "söyled", "soyled", "planla", "önceki", "onceki", "bespro", "verein", "geplan", "acorda", "hablam", "discut", "conven",
];
/// What stands around it in such a sentence, and in every other one.
const EMPTY: &[&str] = &["the", "and", "let", "now", "way", "for", "that", "this", "with", "our", "you", "your", "how", "out", "are", "was", "who", "please", "build", "add", "make", "write", "time", "thing", "like", "want", "need", "can", "could", "have", "has", "not", "but", "all", "one", "from", "into", "when", "what", "which", "will", "would", "should", "about", "against"];
/// A plan is longer than the answer to a question.
const PLAN: usize = 600;
const PLANS_TOLD: usize = 20;
/// An answer below this says "Done." and no more.
const TELLING: usize = 80;

/// One request and how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub at: String,
    pub asked: String,
    pub said: String,
    pub changed: BTreeSet<String>,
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
    walked: Vec<Walked>,
}

fn walked(session: &Session, repo: &Repo) -> Walked {
    let mut out = Walked { id: session.id.clone(), ..Walked::default() };
    let inside = session.cwd.as_deref().is_some_and(|cwd| repo.relative(cwd).is_some());
    let mut turn: Option<Turn> = None;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut close = |turn: Option<Turn>, seen: &mut BTreeSet<String>| {
        let Some(mut turn) = turn else { return };
        for file in seen.iter().chain(&turn.changed).collect::<BTreeSet<_>>() {
            let visits = out.visits.entry(file.clone()).or_default();
            visits.0 += 1;
            visits.1 += usize::from(turn.changed.contains(file));
        }
        // A session above the project may have been about another one.
        let ours = inside || !seen.is_empty() || !turn.changed.is_empty();
        seen.clear();
        turn.said = cut(&hide(visible(&turn.said).trim()), NEWEST);
        if ours && turn.said.chars().count() >= TELLING {
            out.turns.push(turn);
        }
    };
    for (at, event) in session.events.iter().enumerate() {
        match &event.kind {
            EventKind::User(text) => {
                close(turn.take(), &mut seen);
                turn = Some(Turn { at: event.at.clone().unwrap_or_default(), asked: cut(&hide(&line(&typed(text))), 400), said: String::new(), changed: BTreeSet::new() });
            }
            EventKind::Agent(text) => {
                if let Some(turn) = &mut turn {
                    turn.said.clone_from(text);
                    turn.at = event.at.clone().unwrap_or_else(|| std::mem::take(&mut turn.at));
                }
            }
            EventKind::Call { .. } => {
                if let Some(turn) = &mut turn {
                    seen.extend(opened(session, at, repo));
                    turn.changed.extend(changed(session, at, repo));
                }
            }
            _ => {}
        }
    }
    close(turn, &mut seen);
    out
}

impl Trail {
    pub fn read(repo: &Repo) -> Self {
        // The store is named after the main checkout, so that worktrees share it.
        let mut roots = repo.checkouts().to_vec();
        roots.sort_by_key(|root| (!root.join(".git").is_dir(), root.clone()));
        Self { walked: pages::read("trodden-trail", &roots, |session| walked(session, repo)) }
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

/// One turn in full, as far as `most` allows.
pub fn whole(turn: &Turn, most: usize) -> String {
    let changed: Vec<&str> = turn.changed.iter().take(12).map(String::as_str).collect();
    let changed = if changed.is_empty() { String::new() } else { format!("\nChanged: {}", changed.join(", ")) };
    format!("## {}\nAsked: {}{changed}\nEnded with: {}", turn.at.get(..16).unwrap_or(&turn.at).replace('T', " "), turn.asked, cut(&turn.said, most))
}

fn short(turn: &Turn) -> String {
    let changed: Vec<&str> = turn.changed.iter().take(3).map(String::as_str).collect();
    let changed = if changed.is_empty() { String::new() } else { format!(" ({})", changed.join(", ")) };
    format!("- {}: {}{changed}", turn.at.get(..10).unwrap_or_default(), cut(&turn.asked, 110))
}

/// What an agent is told as its session starts. `own` is that session, when it goes on.
pub fn tell(trail: &Trail, own: &str) -> Option<String> {
    const HEAD: &str = "What earlier sessions in this project did and found out, newest first, in the words they ended with. The user may refer to it without saying so. Build on it instead of searching for the same thing again, and do not try again what it says did not work. Open a place it names when you need its code; lines may have moved since.";
    let turns = trail.turns(own);
    let mut left = ROOM - HEAD.chars().count();
    let mut out = vec![HEAD.to_owned()];
    let mut rest = turns.iter();
    for (at, turn) in rest.clone().enumerate() {
        let text = whole(turn, if at == 0 { NEWEST } else { OLDER });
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

/// The answers of earlier sessions that are about what the user asks now, best
/// first. When the user points back at a talk, also the plans it may have been.
fn about<'a>(turns: &[&'a Turn], asked: &str) -> (Vec<&'a Turn>, Vec<&'a Turn>) {
    // In an answer the number of lines that speak of a thing shows whether it is about it.
    let lines = |turn: &Turn| {
        let mut out: BTreeMap<String, f64> = BTreeMap::new();
        for word in turn.said.lines().chain(turn.changed.iter().map(String::as_str)).flat_map(stems) {
            *out.entry(word).or_default() += 1.0;
        }
        out
    };
    let words: Vec<(BTreeSet<String>, BTreeMap<String, f64>)> = turns.iter().map(|turn| (stems(&turn.asked), lines(turn))).collect();
    let mut request = stems(asked);
    // "OK, go on" is about whatever came before it.
    if request.len() < 3 {
        return (Vec::new(), Vec::new());
    }
    let all = request.len();
    request.retain(|word| !BACK.contains(&word.as_str()));
    let referred = request.len() < all;
    let least = if referred { REFERRED } else { RELATED };
    request.retain(|word| !EMPTY.contains(&word.as_str()));
    // A word of many talks says less than a rare one, but it still tells two of them apart.
    let weight = |word: String| {
        let count = words.iter().filter(|(asked, said)| asked.contains(&word) || said.contains_key(&word)).count();
        (count > 0).then(|| ((turns.len().max(YOUNG) as f64 / count as f64).ln(), word))
    };
    let request: Vec<(f64, String)> = request.into_iter().filter_map(weight).collect();
    // The question says best what a talk was about; an answer touches on many things.
    let share = |(asked, said): &(BTreeSet<String>, BTreeMap<String, f64>), word: &String| f64::from(u8::from(asked.contains(word))) + said.get(word).map_or(0.0, |lines| lines / (lines + 1.5));
    let value = |words: &(BTreeSet<String>, BTreeMap<String, f64>)| request.iter().map(|(value, word)| value * share(words, word)).sum::<f64>();
    let likely = |turn: &Turn| if referred && is_plan(turn) { 1.4 } else { 1.0 };
    let mut found: Vec<(f64, &Turn)> = words.iter().map(value).zip(turns.iter().copied()).map(|(value, turn)| (value * likely(turn), turn)).collect();
    // The sort keeps the newest first among equals.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let least = least.max(found.first().map_or(0.0, |best| best.0) * 0.6);
    let near = found.partition_point(|(value, _)| *value >= least);
    let plans = found.iter().filter(|(_, turn)| referred && is_plan(turn)).map(|(_, turn)| *turn).collect();
    (found[..near].iter().map(|(_, turn)| *turn).collect(), plans)
}

/// What goes with a request: how earlier talks about it ended. `log` holds what
/// this session has already heard, and `own` is its name.
pub fn recall(trail: &Trail, own: &str, asked: &str, log: &str) -> Option<String> {
    const HEAD: &str = "Earlier sessions in this project were about what the user asks now. This is how they ended, word for word. The user may refer to it without saying so. Build on it instead of finding it out again; lines may have moved since.";
    const PLANS: &str = "The user points back at a talk, perhaps in other words than were used then. These also ended in a plan and changed no file. If one of them is meant, print it with its day and time, as in";
    let turns = trail.turns(own);
    let asked = line(&typed(asked));
    let (near, plans) = about(&turns, &asked);
    let mut left = ASIDE - HEAD.chars().count();
    let mut out = vec![HEAD.to_owned()];
    let mut told = BTreeSet::new();
    for turn in near.into_iter().take(3) {
        // The start of an answer shows whether it was told, whole or cut.
        let start: String = turn.said.chars().take(120).collect();
        let text = whole(turn, if out.len() == 1 { NEWEST - 500 } else { OLDER });
        let size = text.chars().count() + 2;
        if turn.asked != asked && size <= left && !heard(log, &start) {
            left -= size;
            out.push(text);
            told.insert(&turn.at);
        }
    }
    if out.len() == 1 {
        out.clear();
    }
    let plans: Vec<&Turn> = plans.into_iter().filter(|turn| turn.asked != asked && !told.contains(&turn.at) && !heard(log, &turn.said.chars().take(120).collect::<String>())).take(PLANS_TOLD).collect();
    if let Some(first) = plans.first() {
        let list = plans.iter().map(|turn| format!("- {}: {}", moment(turn), cut(&turn.asked, 110))).collect::<Vec<_>>().join("\n");
        out.push(format!("{PLANS} `trodden trail {}`:\n{list}", moment(first)));
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

#[cfg(test)]
mod tests {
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

    fn turn(day: usize, asked: &str, said: &str) -> Turn {
        Turn { at: format!("2026-12-{day:02}T10:00:00Z"), asked: asked.into(), said: said.into(), changed: BTreeSet::from(["src/a.rs".to_owned()]) }
    }

    fn trail(turns: Vec<Turn>) -> Trail {
        Trail { walked: vec![Walked { id: "a".into(), turns, visits: BTreeMap::from([("src/a.rs".into(), (3, 1)), ("src/b.rs".into(), (4, 0))]) }] }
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
