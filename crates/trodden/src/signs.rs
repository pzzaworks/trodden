//! Tells an agent where things are, as its session starts and the moment it
//! guesses wrong, from what earlier sessions found.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use agent_sessions::setup::{Host, Moment, host_of};
use agent_sessions::{hook, reply::reply};
use anyhow::Context;
use ignore::WalkBuilder;
use serde_json::{Value, json};

use crate::miss::{Kind, everywhere, missed, searched, stem};
use crate::names::{Fate, fates};
use crate::order::{stands, works_again};
use crate::pave::{self, Sign};
use crate::repo::Repo;
use crate::slip::slipped;
use crate::survey::{Survey, subject, survey};

/// Reading every session takes a second or two, so a survey is kept this long.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// A young project has no signs yet, but may have some after the next session.
const EMPTY: Duration = Duration::from_secs(10 * 60);
/// More signs than this at the start of a session cost more than they save.
const MOST: usize = 12;

/// What to run in an agent, and when.
pub fn wishes(host: &Host) -> Vec<(Moment, String)> {
    let run = format!("nudge --agent {}", host.id);
    let mut out: Vec<(Moment, String)> = [Moment::Start, Moment::After, Moment::Failed].map(|moment| (moment, run.clone())).into();
    if host.recorded {
        out.push((Moment::Prompt, format!("hook --agent {}", host.id)));
    }
    out
}

/// Answers one hook event, or stays silent.
pub fn nudge(agent: &str, payload: &str) -> anyhow::Result<Option<String>> {
    if host_of(agent).is_some_and(|host| host.recorded) {
        hook::capture(agent, payload, &hook::root())?;
    }
    let payload: Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let event = payload["hook_event_name"].as_str().unwrap_or_default().to_lowercase();
    // Copilot does not name its events; only a start comes without a tool.
    let start = event == "sessionstart" || (event.is_empty() && payload.get("toolName").is_none());
    let text = if start {
        let folder = payload["cwd"].as_str().or_else(|| payload["workspace_roots"][0].as_str()).unwrap_or(".");
        at_start(&Repo::open(&hook::project(Path::new(folder))))?
    } else {
        after(agent, &payload)?
    };
    Ok(text.map(|text| reply(agent, &payload, &text)))
}

fn at_start(repo: &Repo) -> anyhow::Result<Option<String>> {
    let mut start = recall(repo, |known| !known.start.is_empty())?.start;
    start.retain(|sign| sign.holds(repo));
    Ok((!start.is_empty()).then(|| format!("Agents before you guessed these places wrong in this project. Where things are:\n{}", pave::list(&start).trim_end())))
}

fn after(agent: &str, payload: &Value) -> anyhow::Result<Option<String>> {
    let Some(session) = hook::moment(agent, payload) else { return Ok(None) };
    let Some(cwd) = session.cwd.clone() else { return Ok(None) };
    let repo = Repo::open(&hook::project(&cwd));
    let mut misses = missed(&session, 0, &repo);
    misses.retain(|(kind, wanted)| *kind != Kind::Path || !repo.join(wanted).exists());
    let slips = slipped(&session, 0, &repo);
    if misses.is_empty() && slips.is_empty() {
        return Ok(None);
    }
    let known = recall(&repo, |known| !known.signs.is_empty())?;
    let mut lines = Vec::new();
    let place = searched(&session, 0, &repo);
    for wanted in slips.iter().take(4) {
        let landing = known.signs.get(&key(&repo, Kind::Command, wanted));
        if let Some(landing) = landing.filter(|landing| stands(landing, &repo) && !works_again(wanted, Some(landing), &repo)) {
            lines.push(format!("- `{wanted}` does not work here; earlier sessions ran `{landing}` instead."));
        }
    }
    for (kind, wanted) in misses.iter().take(4) {
        // Where git saw this very path go is surer than where sessions went.
        let moved = known.moves.get(wanted).filter(|today| *kind == Kind::Path && repo.join(today).exists());
        if let Some(today) = moved {
            lines.push(format!("- `{wanted}` moved to `{today}`."));
            continue;
        }
        // And what git saw become of a name.
        if let Some(place) = place.as_deref().filter(|_| *kind == Kind::Search) {
            let fates = fates(place, wanted);
            if !fates.is_empty() {
                let within = place.strip_prefix(&*repo).unwrap_or(Path::new(""));
                lines.extend(fates.iter().map(|fate| match fate {
                    Fate::Renamed { old, now, file } => format!("- `{old}` is called `{now}` today, in `{}`.", within.join(file).display()),
                    Fate::Removed { old, commit, day } => format!("- `{old}` is no longer in the code; commit `{commit}` took it out on {day}."),
                }));
                continue;
            }
        }
        let landing = known.signs.get(&key(&repo, *kind, wanted)).filter(|landing| repo.join(landing).exists());
        match (kind, landing) {
            (_, Some(landing)) => lines.push(format!("- For `{wanted}`, earlier sessions ended up in `{landing}`.")),
            (Kind::Path, None) => {
                let same = namesakes(&repo, wanted);
                if !same.is_empty() {
                    lines.push(format!("- `{wanted}` is not there; this project has {}.", same.iter().map(|path| format!("`{path}`")).collect::<Vec<_>>().join(", ")));
                }
            }
            _ => {}
        }
    }
    Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

/// Files with the wanted name in another place or with another ending. More
/// than three of them would be a list to search, not an answer.
fn namesakes(repo: &Repo, wanted: &str) -> Vec<String> {
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let asked = name(Path::new(wanted));
    let own = stem(&asked);
    if own.is_empty() || asked.starts_with('.') || everywhere(&asked) {
        return Vec::new();
    }
    let owner = repo.owner(wanted);
    let files = WalkBuilder::new(repo.join(&owner)).build().filter_map(Result::ok).filter(|entry| entry.path().is_file() && stem(&name(entry.path())) == own);
    let names = files.filter_map(|entry| Some(entry.path().strip_prefix(&**repo).ok()?.to_string_lossy().into_owned()));
    let mut found: Vec<String> = names.filter(|path| owner.is_empty() || repo.owner(path) == owner).take(4).collect();
    found.sort();
    if found.len() > 3 { Vec::new() } else { found }
}

fn key(repo: &Repo, kind: Kind, wanted: &str) -> String {
    let (command, owner, words) = subject(repo, kind, wanted);
    let place = if owner.is_empty() { owner } else { format!("{owner}: ") };
    format!("{place}{}{words}", if command { "$ " } else { "" })
}

fn store(repo: &Path) -> PathBuf {
    let name: String = repo.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    // The end of a long path tells projects apart, the start does not.
    let from = name.len().saturating_sub(180);
    hook::root().join("trodden-signs").join(format!("{}.json", &name[from..]))
}

/// What is kept between two surveys.
struct Known {
    signs: BTreeMap<String, String>,
    /// Old paths and where git saw them go.
    moves: BTreeMap<String, String>,
    /// The signs an agent reads as its session starts.
    start: Vec<Sign>,
}

fn keep(repo: &Repo, survey: &Survey) -> anyhow::Result<Known> {
    let mut signs = BTreeMap::new();
    for line in &survey.lines {
        let Some(landing) = &line.landing else { continue };
        for wanted in std::iter::once(&line.wanted).chain(&line.also) {
            signs.entry(key(repo, line.kind, wanted)).or_insert_with(|| landing.clone());
        }
    }
    let start: Vec<Sign> = survey.lines.iter().filter(|line| line.sessions >= 2).filter_map(Sign::of).take(MOST).collect();
    let file = store(repo);
    std::fs::create_dir_all(file.parent().context("the store has no folder")?)?;
    let draft = file.with_extension(std::process::id().to_string());
    std::fs::write(&draft, json!({ "repo": **repo, "signs": signs, "moves": survey.moves, "start": start }).to_string())?;
    std::fs::rename(&draft, &file)?;
    Ok(Known { signs, moves: survey.moves.clone(), start })
}

/// What the last survey found, or a new one when it is old. One without the
/// answers asked for is old after minutes, because the next session may bring them.
fn recall(repo: &Repo, answers: impl Fn(&Known) -> bool) -> anyhow::Result<Known> {
    let file = store(repo);
    let age = std::fs::metadata(&file).and_then(|about| about.modified()).map(|at| SystemTime::now().duration_since(at).unwrap_or_default());
    if let Ok(age) = age && age < FRESH {
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(&file)?).unwrap_or_default();
        // Two long paths may share an ending, so the store names its project.
        let map = |name: &str| -> Option<BTreeMap<String, String>> { serde_json::from_value(kept[name].clone()).ok() };
        let start = serde_json::from_value(kept["start"].clone()).ok();
        if kept["repo"] == json!(**repo) && let (Some(signs), Some(moves), Some(start)) = (map("signs"), map("moves"), start) {
            let known = Known { signs, moves, start };
            if age < EMPTY || answers(&known) {
                return Ok(known);
            }
        }
    }
    keep(repo, &survey(repo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namesakes_are_few_and_telling() {
        let repo = tempfile::tempdir().unwrap();
        for file in ["server/cart.mjs", "web/index.html", "a/log.ts", "b/log.ts", "c/log.ts", "d/log.ts"] {
            let file = repo.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        let namesakes = |wanted: &str| namesakes(&Repo::open(repo.path()), wanted);
        assert_eq!(namesakes("src/components/Cart.jsx"), ["server/cart.mjs"]);
        assert!(namesakes("src/index.html").is_empty(), "every project has an index");
        assert!(namesakes("src/log.ts").is_empty(), "four places are no answer");
        std::fs::create_dir_all(repo.path().join("other/.git")).unwrap();
        assert!(namesakes("other/src/cart.ts").is_empty(), "another repository in the same folder");
    }
}
