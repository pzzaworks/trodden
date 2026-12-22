<p align="center">
  <img src="assets/trodden.svg" alt="trodden" width="80" />
</p>

<h1 align="center">trodden</h1>

<p align="center">
  <strong>Pave the paths your coding agents already walk.</strong>
</p>

<p align="center">
  trodden reads coding agents' transcripts, finds the files they expect in your codebase, and puts up signs to the real ones.
</p>

<p align="center">
  <a href="https://trodden.pzza.works"><img src="https://img.shields.io/badge/site-trodden.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://trodden.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

A coding agent arrives with a guess: authentication will be in `src/middleware/auth.js`. Yours is not. The read fails, the agent searches, and what it learned ends with the session. The failed calls are still in the transcript, so trodden collects them and writes down where they should have led.

## Features

- **Finds the misses.** Reads of files that do not exist, searches that return nothing, and scripts or make targets that are not defined.
- **Groups them.** `src/services/payment.js`, `**/payment*` and `**/*payment*` are three ways of asking for one thing.
- **Watches where sessions went next.** A sign points to the file that sessions with this guess opened and other sessions did not, so it works when the names have nothing in common.
- **Checks its own signs.** `trodden check` fails when a sign points to something that has moved.
- **Stays local.** One binary, no account, no server, no telemetry.

## Installation

From a checkout of this repository, with Rust 1.90 or newer:

```bash
cargo install --path crates/trodden
```

## Usage

```bash
trodden survey                    # the guesses agents keep making, most walked first
trodden survey --min 3 --top 10
trodden survey --json

trodden pave                      # print the signposts
trodden pave --write NOTES.md     # write them into a file your agent loads

trodden check NOTES.md            # exit 1 when a sign no longer holds
```

With `--write`, the block goes between two markers, and running it again replaces only that part. Read the block before you commit it: if everybody settled for the wrong file, the sign will send others there.

## Supported agents

| How | Agents |
| --- | --- |
| Reads their logs | Claude Code, Codex, OpenCode, Kilo, Gemini, Qwen, Pi, Kimi, Goose, Crush, Grok, CodeBuddy, Droid, ForgeCode, Aider, Letta |
| Records through a hook | Cursor, Copilot, Cline, Vibe, Junie, Antigravity, Amp, Kiro, Devin, Warp, Auggie, Qoder, Rovo Dev |

Tried on live sessions of Claude Code and OpenCode. The other fourteen readers, and the hooks of Copilot, Cline, Vibe and Junie, were checked by running each agent against a scripted model. The rest of the hooks have not been run yet. Junie does not call its hook when a tool fails, so its reads of missing files go unseen.

For an agent without a readable log, have it run `trodden hook --agent <name>` after each tool call. The payload arrives on standard input and is kept on your machine, readable only by you. Set `AGENT_SESSIONS_DIR` to keep the recordings somewhere else. The [guide](https://trodden.pzza.works/guide) has the settings for each agent.

## Results

A small shop with unusual file names, four questions, two agents (Claude Code with Haiku and OpenCode with GLM 5.3 Flash), each question asked twice before and twice after the signs:

| | Calls before | Calls after | Answered before | Answered after |
| --- | --- | --- | --- | --- |
| Three questions with a sign | 53 | 43 | 9 of 12 | 12 of 12 |
| The question without a sign | 18 | 14 | 1 of 4 | 2 of 4 |

This is 32 sessions on a toy repository, with stale paths put in the questions on purpose, and part of the drop in calls is chance. In well-kept projects with ordinary names we saw far fewer misses. Full write-up: [Desire lines in code](https://trodden.pzza.works/research/desire-lines).

## Development

```bash
cargo build
cargo test
cargo clippy --all-targets
```

The shop and its questions are in [`experiments/shop`](experiments/shop).

## License

[MIT](LICENSE)
