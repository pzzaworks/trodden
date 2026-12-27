//! The talks that agents are not to hear of any more. The logs stay as they
//! are. Only when each of those talks began is written down.

use std::collections::BTreeSet;
use std::path::PathBuf;

use agent_sessions::{hook, pages};

use crate::trail::Turn;

/// One list for the whole machine: a talk held above several projects is read in each of them.
fn file() -> PathBuf {
    hook::root().join("trodden-forgotten.json")
}

/// What tells a talk from all others, however often its log is read again, and however long it gets.
fn name(turn: &Turn) -> &str {
    if turn.since.is_empty() { &turn.asked } else { &turn.since }
}

pub struct Forgotten(BTreeSet<String>);

impl Forgotten {
    pub fn read() -> Self {
        Self(std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    pub fn holds(&self, turn: &Turn) -> bool {
        self.0.contains(name(turn))
    }

    /// Takes these talks out of all that agents hear, or puts them back.
    pub fn change(&mut self, turns: &[&Turn], forget: bool) -> anyhow::Result<()> {
        for turn in turns {
            if forget {
                self.0.insert(name(turn).to_owned());
            } else {
                self.0.remove(name(turn));
            }
        }
        pages::write(&file(), &serde_json::to_string(&self.0)?)
    }
}
