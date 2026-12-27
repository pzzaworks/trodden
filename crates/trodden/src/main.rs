//! trodden: the paths coding agents wear into a codebase.

mod closed;
mod git;
mod map;
mod miss;
mod moves;
mod names;
mod order;
mod pave;
mod repo;
mod script;
mod signs;
mod slip;
mod stop;
mod survey;
mod trail;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use agent_sessions::hook::project as project_of;
use anyhow::Context;
use clap::{Parser, Subcommand};

use repo::Repo;
use survey::{Line, Survey};

#[derive(Parser)]
#[command(version, about = "Gives every coding agent session what earlier ones found out, and a map of the files your project really needs")]
struct Cli {
    /// Look at this repository instead of the one the current folder belongs to.
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the guesses agents keep making, the most walked first.
    Survey {
        /// Leave out guesses fewer sessions made.
        #[arg(long, default_value_t = 2)]
        min: usize,
        /// Show at most this many.
        #[arg(long, default_value_t = 20)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
    /// Print signposts for the worn lines, or write them into a file.
    Pave {
        #[arg(long, default_value_t = 2)]
        min: usize,
        /// Add or refresh the block in this file (for example AGENTS.md).
        #[arg(long)]
        write: Option<PathBuf>,
    },
    /// Fail when a signpost in this file no longer holds.
    Check { file: PathBuf },
    /// Set trodden up for the agents on this machine, through their own hooks.
    Init {
        /// Only these agents, for example `claude,codex`.
        #[arg(long = "agent", value_delimiter = ',')]
        agents: Vec<String>,
        /// Take it out again.
        #[arg(long)]
        remove: bool,
    },
    /// Show what earlier sessions here did and found out, the newest first.
    Trail {
        /// Only what holds all of these words.
        words: Vec<String>,
        /// Show at most this many.
        #[arg(long, default_value_t = 5)]
        top: usize,
    },
    /// Show the files that sessions needed most, with the names in them.
    Map,
    /// A hook that tells an agent where things are: as it starts, and after a wrong guess.
    Nudge {
        #[arg(long)]
        agent: String,
        /// Tell what earlier sessions did instead. An agent cuts one long note, but reads two.
        #[arg(long)]
        trail: bool,
    },
    /// Survey this project for the sessions that wait to hear of it.
    #[command(hide = true)]
    Learn,
    /// Record a hook payload from stdin, for agents without a readable log.
    Hook {
        #[arg(long)]
        agent: String,
    },
}

fn main() -> anyhow::Result<ExitCode> {
    agent_sessions::allow_closed_pipe();
    let cli = Cli::parse();
    if let Command::Hook { agent } = &cli.command {
        let mut payload = String::new();
        std::io::stdin().read_to_string(&mut payload)?;
        agent_sessions::hook::capture(agent, &payload, &agent_sessions::hook::root())?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Init { agents, remove } = &cli.command {
        agent_sessions::setup::init("trodden", agents, *remove, signs::wishes)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Nudge { agent, trail } = &cli.command {
        let mut payload = String::new();
        std::io::stdin().read_to_string(&mut payload)?;
        // The agent's work goes on whatever happens here.
        match signs::nudge(agent, &payload, *trail) {
            Ok(Some(answer)) => println!("{answer}"),
            Ok(None) => {}
            Err(error) => eprintln!("trodden: {error:#}"),
        }
        return Ok(ExitCode::SUCCESS);
    }
    let repo = project(cli.repo.as_deref(), &cli.command)?;
    let places = |file: &Path| if cli.repo.is_some() { vec![repo.clone()] } else { places(file, &repo) };
    match cli.command {
        Command::Survey { min, top, json } => {
            let mut survey = survey::survey(&Repo::open(&repo));
            let all = survey.lines.len();
            survey.lines.retain(|line| line.sessions >= min);
            let rarer = all - survey.lines.len();
            if json {
                println!("{}", serde_json::to_string_pretty(&survey)?);
            } else {
                print(&survey, top, min, rarer);
                print_shell(&survey);
            }
        }
        Command::Pave { min, write } => {
            let survey = survey::survey(&Repo::open(&repo));
            let worn: Vec<&Line> = survey.lines.iter().filter(|line| line.sessions >= min && line.landing.is_some()).collect();
            if worn.is_empty() {
                eprintln!("No guess with a known landing was made by {min} or more sessions.");
                // Without new signs the old ones stay, except those that no longer hold.
                if let Some(file) = write {
                    let gone = pave::prune(&file, &places(&file))?;
                    if gone > 0 {
                        eprintln!("{gone} stale signpost{} taken out of {}", if gone == 1 { "" } else { "s" }, file.display());
                    }
                }
                return Ok(ExitCode::SUCCESS);
            }
            let block = pave::signposts(&worn);
            match write {
                Some(file) => {
                    pave::write(&file, &block)?;
                    eprintln!("{} signpost{} in {}", worn.len(), if worn.len() == 1 { "" } else { "s" }, file.display());
                    if project(None, &Command::Check { file: file.clone() })? != repo {
                        eprintln!("To check them later: trodden --repo {} check {}", typed(&repo), typed(&file));
                    }
                }
                None => print!("{block}"),
            }
        }
        Command::Check { file } => return check(&file, &places(&file)),
        Command::Trail { words, top } => {
            let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
            let trail = trail::Trail::read(&Repo::open(&repo));
            let turns = trail.turns("");
            let holds = |turn: &&&trail::Turn| {
                let text = format!("{}\n{}\n{}\n{}\n{}", trail::moment(turn), turn.asked, turn.then, turn.said, turn.changed.iter().map(String::as_str).collect::<Vec<_>>().join("\n")).to_lowercase();
                words.iter().all(|word| text.contains(word))
            };
            let found: Vec<String> = turns.iter().filter(holds).take(top).map(|turn| trail.whole(turn, usize::MAX)).collect();
            if found.is_empty() {
                eprintln!("No session in {} {}", repo.display(), if words.is_empty() { "ended with an answer.".to_owned() } else { format!("speaks of {}.", words.join(" ")) });
            } else {
                println!("{}", found.join("\n\n"));
            }
        }
        Command::Learn => signs::learn(&Repo::open(&repo))?,
        Command::Map => {
            let repo = Repo::open(&repo);
            match map::draw(&repo, &trail::Trail::read(&repo), trail::ROOM) {
                Some(map) => println!("{map}"),
                None => eprintln!("Sessions have opened too few files here to draw a map."),
            }
        }
        Command::Hook { .. } | Command::Init { .. } | Command::Nudge { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

/// The project a command is about: the one named, or else the one the current
/// folder belongs to. A file inside a repository of its own speaks for that.
fn project(named: Option<&Path>, command: &Command) -> anyhow::Result<PathBuf> {
    if let Some(repo) = named {
        return repo.canonicalize().with_context(|| format!("{} is not a folder", repo.display()));
    }
    let here = project_of(Path::new("."));
    let other = match command {
        Command::Check { file } => holder(file),
        // Signs may also go to a file elsewhere, such as the agent's own.
        Command::Pave { write: Some(file), .. } => holder(file).filter(|project| project.starts_with(&here)),
        _ => None,
    };
    Ok(other.unwrap_or(here))
}

/// The folder a file lies in.
fn folder(file: &Path) -> &Path {
    // `NOTES.md` has the empty path as its folder.
    file.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The repository a file lies in.
fn holder(file: &Path) -> Option<PathBuf> {
    Some(project_of(folder(file))).filter(|project| project.join(".git").exists())
}

/// Where the signs of a file may hold: in `repo`, or in the repository the file
/// lies in. Without a `.git` nothing says where a project begins, so it may be
/// any folder above the file.
fn places(file: &Path, repo: &Path) -> Vec<PathBuf> {
    let mut out = vec![repo.to_path_buf()];
    match holder(file) {
        Some(holder) => out.push(holder),
        None if !repo.join(".git").exists() => out.extend(folder(file).canonicalize().iter().flat_map(|folder| folder.ancestors()).map(Path::to_path_buf)),
        None => {}
    }
    out
}

/// A path as someone would type it.
fn typed(path: &Path) -> String {
    let path = path.to_string_lossy();
    let plain = path.chars().all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'));
    if plain { path.into_owned() } else { format!("'{}'", path.replace('\'', r"'\''")) }
}

fn check(file: &Path, places: &[PathBuf]) -> anyhow::Result<ExitCode> {
    let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let stale = pave::stale(&text, places);
    for problem in &stale {
        println!("{problem}");
    }
    Ok(if stale.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// What no sign can mend: the commands the settings refuse, and those the shell
/// stops until its owner changes one line.
fn print_shell(survey: &Survey) {
    if !survey.closed.is_empty() {
        let names: Vec<String> = survey.closed.iter().map(|closed| format!("`{}` ({} conversations)", closed.command, closed.conversations)).collect();
        println!("\nRefused by a rule in the agent's settings, each time with the whole line: {}.", names.join(", "));
    }
    if let Some(stopped) = &survey.stopped {
        println!(
            "\nzsh stopped {} commands in {} conversations because a pattern matched no file. `setopt nonomatch` in ~/.zshrc ends this. Your own terminal then also passes such a pattern on as plain text, as bash does.",
            stopped.commands, stopped.conversations
        );
    }
}

fn print(survey: &Survey, top: usize, min: usize, rarer: usize) {
    let agents: Vec<String> = survey.agents.iter().map(|(agent, count)| format!("{agent} {count}")).collect();
    println!("{} session{} ({})", survey.sessions, if survey.sessions == 1 { "" } else { "s" }, if agents.is_empty() { "none".into() } else { agents.join(", ") });
    if survey.unreadable > 0 {
        println!("{} transcripts could not be read", survey.unreadable);
    }
    if survey.lines.is_empty() {
        // Nothing to see below the limit either is no reason to try it.
        let hint = match rarer {
            0 => String::new(),
            1 => format!(" --min 1 shows the one that fewer than {min} made."),
            _ => format!(" --min 1 shows the {rarer} that fewer than {min} made."),
        };
        println!("No guess was made by {min} or more sessions.{hint}");
        if !survey.moves.is_empty() {
            let count = survey.moves.len();
            println!("Git knows the new place of {count} moved path{}. After `trodden init`, an agent that asks for an old one is told.", if count == 1 { "" } else { "s" });
        }
        return;
    }
    println!();
    for line in survey.lines.iter().take(top) {
        let ghost = if line.ghost { "  (existed once)" } else { "" };
        println!("{:>3}x  {}{ghost}", line.sessions, line.wanted);
        if !line.also.is_empty() {
            println!("      also {}", line.also.iter().take(4).cloned().collect::<Vec<_>>().join("  "));
        }
        let how = if line.moved { " (moved, says git)" } else if line.by_crowd { " (by crowd)" } else { "" };
        let landing = line.landing.as_deref().unwrap_or("no landing they share");
        println!("      -> {landing}{how}  {} calls, ~{} tokens read", line.calls, line.bytes / 4);
    }
    let rest = survey.lines.len().saturating_sub(top);
    if rest > 0 {
        println!("\n{rest} more; use --top");
    }
}
