//! What earlier sessions did and found out in a project, in the words they
//! ended with, and the files they went through on the way.

use std::collections::{BTreeMap, BTreeSet, HashSet};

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

#[cfg(test)]
mod tests {
    use super::*;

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
