//! Tells an agent where things are, as its session starts and the moment it
//! guesses wrong, from what earlier sessions found.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use agent_sessions::setup::{Host, Moment, host_of};
use agent_sessions::{Session, hook, pages, reply::reply};
use anyhow::Context;
use ignore::WalkBuilder;
use serde_json::{Value, json};

use crate::choice;
use crate::closed;
use crate::errand::is_english;
use crate::map;
use crate::miss::{Kind, everywhere, is_tellable, missed, searched, stem};
use crate::moves::moved;
use crate::names::{Fate, fates};
use crate::order::{stands, works_again};
use crate::pave::{self, Sign};
use crate::repo::Repo;
use crate::slip::slipped;
use crate::stop::{self, note};
use crate::trail::{self, Trail};
use crate::survey::{Closed, Stopped, Survey, subject, survey};

/// Reading every session takes a second or two, so a survey is kept this long.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// A young project has no signs yet, but may have some after the next session.
const EMPTY: Duration = Duration::from_secs(10 * 60);
/// More signs than this at the start of a session cost more than they save.
const MOST: usize = 12;
/// Every subagent pays for its lines, and a session may start hundreds.
const MOST_FOR_HELPER: usize = 5;
/// Refused commands to name before the signs.
const MOST_CLOSED: usize = 3;

/// Runs one hook for each moment, and takes a note of any length.
const WHOLE: &str = "opencode";
/// A subagent has one errand, and gets the middle of the map.
const ROOM_FOR_HELPER: usize = 6_000;
/// Logs of more than this take a while to survey, so a session starts without waiting for it.
const MUCH: u64 = 64_000_000;
/// By then a survey beside the session is done, or was stopped.
const PATIENCE: Duration = Duration::from_secs(10);

/// What to run in an agent, and when.
pub fn wishes(host: &Host) -> Vec<(Moment, String)> {
    let run = format!("nudge --agent {}", host.id);
    let mut out: Vec<(Moment, String)> = [Moment::Start, Moment::Helper, Moment::After, Moment::Failed].map(|moment| (moment, run.clone())).into();
    if host.id != WHOLE {
        out.push((Moment::Start, format!("{run} --trail")));
    }
    if host.recorded {
        out.push((Moment::Prompt, format!("hook --agent {}", host.id)));
    } else {
        out.push((Moment::Prompt, run));
    }
    out
}

/// Answers one hook event, or stays silent.
pub fn nudge(agent: &str, payload: &str, trail: bool) -> anyhow::Result<Option<String>> {
    let recorded = !trail && host_of(agent).is_some_and(|host| host.recorded);
    let kept = if recorded { hook::capture(agent, payload, &hook::root())? } else { None };
    let payload: Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let event = payload["hook_event_name"].as_str().unwrap_or_default().to_lowercase();
    // Copilot does not name its events; only a start comes without a tool.
    let start = event == "sessionstart" || (event.is_empty() && payload.get("toolName").is_none());
    let helper = event == "subagentstart";
    let text = if let Some(asked) = payload["prompt"].as_str().filter(|_| !start && !helper) {
        let repo = Repo::open(&hook::project(Path::new(payload["cwd"].as_str().unwrap_or("."))));
        let own = payload["session_id"].as_str().unwrap_or_default();
        let signs = if owed(&repo, own) { at_start(agent, &repo, false)? } else { None };
        let (walked, log) = (Trail::read(&repo), agent_sessions::seek::log(&payload));
        let recalled = trail::recall(&walked, own, asked, &log);
        let files = map::fitting(&repo, &walked, asked, &recalled.needed, &log);
        let lost = recalled.needed.is_empty() && files.is_none() && (recalled.text.is_none() || !is_english(asked));
        let hint = if lost { trail::hint(&walked, own, asked, &log) } else { None };
        let parts: Vec<String> = [signs, files, recalled.text, hint].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    } else if start || helper {
        let folder = payload["cwd"].as_str().or_else(|| payload["workspace_roots"][0].as_str()).unwrap_or(".");
        let repo = Repo::open(&hook::project(Path::new(folder)));
        let walked = Trail::read(&repo);
        // After a summary a session has lost its own way too.
        let own = if payload["source"] == "compact" { "" } else { payload["session_id"].as_str().unwrap_or_default() };
        // Who only records through us has no log in which we could read what was marked, and a session that goes on was asked before.
        let asks = payload["source"] != "resume" && host_of(agent).is_some_and(|host| !host.recorded);
        let told = || {
            let parts: Vec<String> = trail::tell(&walked, own).into_iter().chain(asks.then(|| choice::ASK.to_owned())).collect();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        };
        if trail {
            told()
        } else {
            // An agent that asks us about each request hears of the signs with its first one, when they take a while.
            let asks = !helper && host_of(agent).is_some_and(|host| !host.recorded);
            let later = asks && !own.is_empty() && survey_later(&repo, own)?;
            let first = if later { None } else { at_start(agent, &repo, helper)? };
            let room = (if helper { ROOM_FOR_HELPER } else { trail::ROOM }).saturating_sub(first.as_ref().map_or(0, |text| text.chars().count() + 2));
            let last = if agent == WHOLE && !helper { told() } else { None };
            let parts: Vec<String> = [first, map::draw(&repo, &walked, room), last].into_iter().flatten().collect();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }
    } else {
        after(agent, &payload, kept.as_deref())?
    };
    Ok(text.map(|text| reply(agent, &payload, &text)))
}

fn at_start(agent: &str, repo: &Repo, helper: bool) -> anyhow::Result<Option<String>> {
    // The conversation has just looked for new signs; its subagents need not.
    let known = recall(repo, |known| helper || !known.start.is_empty())?;
    let mut parts = Vec::new();
    let mut start = known.start;
    start.retain(|sign| sign.holds(repo));
    // A rule that is gone today refuses nothing.
    let rules: Vec<String> = if agent == closed::AGENT { closed::rules(repo).iter().map(closed::Rule::name).collect() } else { Vec::new() };
    let closed: Vec<String> = known.closed.iter().filter(|closed| rules.contains(&closed.command)).take(MOST_CLOSED).map(|closed| closed::tell(&closed.command)).collect();
    if helper {
        start.truncate(MOST_FOR_HELPER - closed.len());
    }
    if !start.is_empty() {
        parts.push(format!("Agents before you guessed these places wrong in this project. Where things are:\n{}", pave::list(&start).trim_end()));
    }
    if !closed.is_empty() {
        parts.push(closed.join("\n"));
    }
    // The owner may have changed the setting since the survey.
    if known.stopped.is_some_and(|stopped| stopped.agents.contains(agent)) && !stop::settled() {
        parts.push(stop::AHEAD.to_owned());
    }
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

fn after(agent: &str, payload: &Value, kept: Option<&Path>) -> anyhow::Result<Option<String>> {
    let Some(session) = hook::moment(agent, payload) else { return Ok(None) };
    let mut lines = note(agent, payload, &session, kept)?;
    lines.extend(answers(&session)?);
    Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

/// What is known about the wrong guesses and commands of one call.
fn answers(session: &Session) -> anyhow::Result<Vec<String>> {
    let mut lines = Vec::new();
    let Some(cwd) = &session.cwd else { return Ok(lines) };
    let repo = Repo::open(&hook::project(cwd));
    let mut misses = missed(session, 0, &repo);
    misses.retain(|(kind, wanted)| *kind != Kind::Path || !repo.join(wanted).exists());
    let slips = slipped(session, 0, &repo);
    if misses.is_empty() && slips.is_empty() {
        return Ok(lines);
    }
    let known = recall(&repo, |known| !known.signs.is_empty())?;
    let place = searched(session, 0, &repo);
    for wanted in slips.iter().take(4) {
        let landing = known.signs.get(&key(&repo, Kind::Command, wanted));
        if let Some(landing) = landing.filter(|landing| stands(landing, &repo) && !works_again(wanted, Some(landing), &repo)) {
            lines.push(format!("- `{wanted}` does not work here; earlier sessions ran `{landing}` instead."));
        }
    }
    for (kind, wanted) in misses.iter().take(4) {
        // Where git saw this very path go is surer than where sessions went.
        let moved = || known.moves.get(wanted).cloned().or_else(|| moved_inside(&repo, wanted)).filter(|today| repo.join(today).exists());
        if let Some(today) = (*kind == Kind::Path).then(moved).flatten() {
            lines.push(format!("- `{wanted}` moved to `{today}`."));
            continue;
        }
        // And what git saw become of a name.
        if let Some(place) = place.as_deref().filter(|_| *kind == Kind::Search) {
            let fates = fates(place, wanted);
            if !fates.is_empty() {
                let within = place.strip_prefix(&*repo).unwrap_or(Path::new(""));
                // Another repository in this folder may have it.
                let code = if within.as_os_str().is_empty() { "the code".to_owned() } else { format!("`{}`", within.display()) };
                lines.extend(fates.iter().map(|fate| match fate {
                    Fate::Renamed { old, now, file } => format!("- `{old}` is called `{now}` today, in `{}`.", within.join(file).display()),
                    Fate::Removed { old, commit, day } => format!("- `{old}` is no longer in {code}; commit `{commit}` took it out on {day}."),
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
    Ok(lines)
}

/// Where a path went that belongs to a repository inside this folder, as seen
/// from the folder. A survey knows only the moves sessions had to do with.
fn moved_inside(repo: &Repo, wanted: &str) -> Option<String> {
    let owner = Some(repo.owner(wanted)).filter(|owner| !owner.is_empty())?;
    let own = Path::new(wanted).strip_prefix(&owner).ok()?.to_str()?;
    moved(&repo.join(&owner), own).map(|today| format!("{owner}/{today}"))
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
    if found.len() > 3 || !found.iter().all(|path| is_tellable(path)) { Vec::new() } else { found }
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
    /// The commands that a rule refused by then.
    closed: Vec<Closed>,
    /// The commands that zsh never started by then.
    stopped: Option<Stopped>,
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
    std::fs::write(&draft, json!({ "repo": **repo, "signs": signs, "moves": survey.moves, "start": start, "closed": survey.closed, "stopped": survey.stopped }).to_string())?;
    std::fs::rename(&draft, &file)?;
    Ok(Known { signs, moves: survey.moves.clone(), start, closed: survey.closed.clone(), stopped: survey.stopped.clone() })
}

/// Surveys a project and keeps what it finds for the sessions there.
pub fn learn(repo: &Repo) -> anyhow::Result<()> {
    keep(repo, &survey(repo)).map(|_| ())
}

/// The sessions that wait for a survey, one on each line.
fn waiting(repo: &Repo) -> PathBuf {
    store(repo).with_extension("waiting")
}

/// Has a program of its own survey the project when that takes long, and notes that this session still has to hear of it.
fn survey_later(repo: &Repo, own: &str) -> anyhow::Result<bool> {
    if kept(repo, |known| !known.start.is_empty())?.is_some() {
        return Ok(false);
    }
    let size: u64 = agent_sessions::discover(repo.checkouts()).iter().filter(|source| source.id.is_none()).filter_map(|source| source.file.metadata().ok()).map(|about| about.len()).sum();
    if size < MUCH {
        return Ok(false);
    }
    let list = waiting(repo);
    let running = age(&list).is_some_and(|age| age < PATIENCE);
    let others = std::fs::read_to_string(&list).ok().filter(|_| running).unwrap_or_default();
    if !running {
        let mut child = Command::new(std::env::current_exe()?);
        child.arg("--repo").arg(&**repo).arg("learn").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // It outlives the hook, also where an agent stops all that its hook has started.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut child, 0);
        if child.spawn().is_err() {
            return Ok(false);
        }
    }
    pages::write(&list, &format!("{others}{own}\n"))?;
    Ok(true)
}

/// Whether this session began before its survey was done. It is told once.
fn owed(repo: &Repo, own: &str) -> bool {
    let list = waiting(repo);
    let Ok(text) = std::fs::read_to_string(&list) else { return false };
    if own.is_empty() || !text.lines().any(|line| line == own) {
        return false;
    }
    wait(repo);
    let others: String = text.lines().filter(|line| *line != own).map(|line| format!("{line}\n")).collect();
    // A note that cannot be taken out would be read again with every request.
    if others.is_empty() { std::fs::remove_file(&list).is_ok() } else { pages::write(&list, &others).is_ok() }
}

/// Waits for a survey that runs beside this session.
fn wait(repo: &Repo) {
    while age(&waiting(repo)).is_some_and(|age| age < PATIENCE) && age(&store(repo)).is_none_or(|age| age > EMPTY) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn age(file: &Path) -> Option<Duration> {
    let at = std::fs::metadata(file).and_then(|about| about.modified()).ok()?;
    Some(SystemTime::now().duration_since(at).unwrap_or_default())
}

/// What the last survey found, or a new one when it is old.
fn recall(repo: &Repo, answers: impl Fn(&Known) -> bool) -> anyhow::Result<Known> {
    match kept(repo, answers)? {
        Some(known) => Ok(known),
        None => keep(repo, &survey(repo)),
    }
}

/// What the last survey found, unless it is old. One without the answers asked
/// for is old after minutes, because the next session may bring them.
fn kept(repo: &Repo, answers: impl Fn(&Known) -> bool) -> anyhow::Result<Option<Known>> {
    let file = store(repo);
    if let Some(age) = age(&file).filter(|age| *age < FRESH) {
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(&file)?).unwrap_or_default();
        // Two long paths may share an ending, so the store names its project.
        let map = |name: &str| -> Option<BTreeMap<String, String>> { serde_json::from_value(kept[name].clone()).ok() };
        let start = serde_json::from_value(kept["start"].clone()).ok();
        let closed = serde_json::from_value(kept["closed"].clone()).ok();
        let stopped = kept.get("stopped").and_then(|stopped| serde_json::from_value(stopped.clone()).ok());
        if kept["repo"] == json!(**repo) && let (Some(signs), Some(moves), Some(start), Some(closed), Some(stopped)) = (map("signs"), map("moves"), start, closed, stopped) {
            let known = Known { signs, moves, start, closed, stopped };
            if age < EMPTY || answers(&known) {
                return Ok(Some(known));
            }
        }
    }
    Ok(None)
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
