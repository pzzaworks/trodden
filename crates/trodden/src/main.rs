//! trodden: the paths coding agents wear into a codebase.

mod git;
mod miss;
mod moves;
mod names;
mod order;
mod pave;
mod repo;
mod signs;
mod slip;
mod survey;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context;
use clap::{Parser, Subcommand};

use repo::Repo;
use survey::{Line, Survey};

#[derive(Parser)]
#[command(version, about = "Finds where coding agents look for things in your codebase, and where those things really are")]
struct Cli {
    /// The repository to look at.
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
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
    /// A hook that tells an agent where things are: as it starts, and after a wrong guess.
    Nudge {
        #[arg(long)]
        agent: String,
    },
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
    if let Command::Nudge { agent } = &cli.command {
        let mut payload = String::new();
        std::io::stdin().read_to_string(&mut payload)?;
        // The agent's work goes on whatever happens here.
        match signs::nudge(agent, &payload) {
            Ok(Some(answer)) => println!("{answer}"),
            Ok(None) => {}
            Err(error) => eprintln!("trodden: {error:#}"),
        }
        return Ok(ExitCode::SUCCESS);
    }
    let repo = cli.repo.canonicalize().with_context(|| format!("{} is not a folder", cli.repo.display()))?;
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
            }
        }
        Command::Pave { min, write } => {
            let survey = survey::survey(&Repo::open(&repo));
            let worn: Vec<&Line> = survey.lines.iter().filter(|line| line.sessions >= min && line.landing.is_some()).collect();
            if worn.is_empty() {
                eprintln!("No guess with a known landing was made by {min} or more sessions.");
                // Without new signs the old ones stay, except those that no longer hold.
                if let Some(file) = write {
                    let gone = pave::prune(&file, &repo)?;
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
                }
                None => print!("{block}"),
            }
        }
        Command::Check { file } => return check(&file, &repo),
        Command::Hook { .. } | Command::Init { .. } | Command::Nudge { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

fn check(file: &Path, repo: &Path) -> anyhow::Result<ExitCode> {
    let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let stale = pave::stale(&text, repo);
    for problem in &stale {
        println!("{problem}");
    }
    Ok(if stale.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn print(survey: &Survey, top: usize, min: usize, rarer: usize) {
    let agents: Vec<String> = survey.agents.iter().map(|(agent, count)| format!("{agent} {count}")).collect();
    println!("{} sessions ({})", survey.sessions, if agents.is_empty() { "none".into() } else { agents.join(", ") });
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
