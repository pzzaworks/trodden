<p align="center">
  <a href="https://trodden.pzza.works"><img src="https://trodden.pzza.works/banner.webp" alt="Trodden - paths wear where agents walk" width="100%" /></a>
</p>

<h3 align="center">Pave the paths your coding agents already walk.</h3>

<p align="center">
  <a href="https://crates.io/crates/trodden"><img src="https://img.shields.io/crates/v/trodden.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/trodden"><img src="https://img.shields.io/crates/d/trodden.svg" alt="Crates.io downloads" /></a>
  <a href="https://trodden.pzza.works"><img src="https://img.shields.io/badge/site-trodden.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://trodden.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Trodden is a Rust command line tool that reads the transcripts of your coding agents, finds the files they expect in your codebase and never find, and writes signs to the real ones. It works with the logs of Claude Code, Codex, OpenCode and 14 more agents.

```text
$ trodden survey
16 sessions (claude 8, opencode 8)

  4x  src/lib/email.js
      also **/*email*  **/email.js
      -> server/post/courier.mjs (by crowd)  13 calls, ~490 tokens read
  4x  src/middleware/auth.js
      also **/*auth*  **/middleware/auth.js
      -> server/gate/gatekeeper.mjs (by crowd)  9 calls, ~581 tokens read
```

Real output, shortened, from the [shop experiment](#results). Four sessions looked for `src/lib/email.js`. Nothing in the name `courier.mjs` says email, but it is the file those sessions ended up opening and the others did not.

## Contents

- [Why Trodden](#why-trodden)
- [Features](#features)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Commands](#commands)
- [Supported agents](#supported-agents)
- [How it works](#how-it-works)
- [Results](#results)
- [When to use it](#when-to-use-it)
- [Documentation](#documentation)
- [Development](#development)
- [Community and contributing](#community-and-contributing)
- [License](#license)

## Why Trodden

A coding agent arrives with a guess: authentication will be in `src/middleware/auth.js`. Yours is not. The read fails, the agent searches, and what it learned ends with the session. The next one makes the same guess.

The failed calls are still in the transcripts. Trodden collects them and writes down where they should have led, in a block your agent reads before it guesses.

## Features

- **Finds the misses.** Reads of files that do not exist and searches that return nothing.
- **Learns wrong commands.** `npm start` fails because there is no such script, `npm run serve` works: when two sessions made the same correction, it becomes a sign. A test that fails because of the code teaches nothing.
- **Groups them.** `src/services/payment.js`, `**/payment*` and `**/*payment*` are three ways of asking for one thing.
- **Watches where sessions went next.** A sign points to the file that sessions with this guess opened and other sessions did not, so it works when the names have nothing in common.
- **Speaks up at the right moment.** After `trodden init`, agents get the signs as they start, and the way to the right file or command after a wrong guess.
- **Knows moved files from the first day.** Git remembers renames, so an agent that asks for an old path hears the new one before any session got lost there.
- **Knows renamed functions too.** A search for `getUser` that finds nothing is answered with the name it has today, or with the commit that took it out.
- **Checks its own signs.** Every sign says how many sessions stand behind it. `trodden check` fails when its file or script is gone, and `trodden pave --write` takes it out.
- **Stays local.** One binary, no account, no server, no telemetry.

## Installation

With Node.js 20 or newer, on macOS or Linux:

```bash
npm install -g @pzzaworks/trodden
```

With Homebrew:

```bash
brew install pzzaworks/tap/trodden
```

Or with Rust 1.90 or newer:

```bash
cargo install trodden
```

To try it once, `npx @pzzaworks/trodden survey` is enough.

The crate is on [crates.io](https://crates.io/crates/trodden).

## Quick start

Set it up once for the agents on your machine:

```bash
trodden init                      # or: trodden init --agent claude,codex
```

Or keep the signs in a file yourself, in a repository your agents have worked in:

```bash
trodden survey                    # the guesses agents keep making
trodden pave                      # print the signs
trodden pave --write NOTES.md     # write them into a file your agent loads
```

The signs are a few lines of Markdown, here from three sessions in a copy of the [shop](https://github.com/pzzaworks/trodden/tree/main/experiments/shop):

```markdown
<!-- trodden:start -->
## Where things are

- `server/gate/gatekeeper.mjs` (not `src/middleware/auth.js`; 2 sessions)
- Run `npm run serve` (not `npm start`; 2 sessions)
<!-- trodden:end -->
```

Running it again replaces only what is between the two markers. When there is nothing to write, the signs in the file stay, except those that no longer hold. Read the block before you commit it: if everybody settled for the wrong file, the sign will send others there.

## Commands

| Command | What it does |
| --- | --- |
| `trodden survey` | Lists the wrong guesses and commands, the most walked first. `--min 3` leaves out guesses fewer sessions made, `--top 10` shows at most ten, `--json` prints JSON |
| `trodden pave` | Prints the signs. `--write <file>` adds or refreshes them in a file |
| `trodden check <file>` | Exits with 1 and names the signs that no longer hold, for example in CI |
| `trodden init` | Adds the hooks to the agents on this machine. `--agent claude,codex` picks some, `--remove` takes them out again |
| `trodden nudge --agent <name>` | The hook that answers as a session starts and after a wrong guess or command |
| `trodden hook --agent <name>` | Records a tool call, for agents without a readable log |

`--repo <path>` looks at another repository than the current folder.

### Set up your agents

`trodden init` finds Claude Code, Codex, OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot, and adds its hooks to their own settings. Your other hooks stay as they are, and running it again changes nothing.

- **As a session starts**, the agent gets the signs that at least two earlier sessions agree on. They refresh themselves once a day, and nothing is written into your repository.
- **After a wrong guess**, it reads where git saw the file go, what a function is called today, where earlier sessions ended up, or which files here carry the same name. After a wrong command, it reads what worked:

  ```text
  - `src/lib/mailer.mjs` moved to `server/post/courier.mjs`.
  - `getUser` is called `fetchUser` today, in `src/user.ts`.
  - For `src/middleware/auth.js`, earlier sessions ended up in `server/gate/gatekeeper.mjs`.
  - `npm start` does not work here; earlier sessions ran `npm run serve` instead.
  ```

Codex asks you to trust new hooks: open `/hooks` there once. Restart OpenCode after `init`. Droid and CodeBuddy run no hook after a failed call, so there you get the signs at the start.

## Supported agents

| How | Agents |
| --- | --- |
| Reads their logs | Claude Code, Codex, OpenCode, Kilo, Gemini, Qwen, Pi, Kimi, Goose, Crush, Grok, CodeBuddy, Droid, ForgeCode, Cline, Aider, Letta |
| Records through a hook | Cursor, Copilot, Vibe, Junie, Antigravity, Amp, Kiro, Devin, Warp, Auggie, Qoder, Rovo Dev |

Tested end to end with all seventeen log readers, and with the hooks of Copilot, Vibe and Junie.

For an agent without a readable log, have it run `trodden hook --agent <name>` after each prompt and each tool call. The payload arrives on standard input and is kept on your machine, readable only by you. Set `AGENT_SESSIONS_DIR` to keep the recordings somewhere else. The [guide](https://trodden.pzza.works/guide) has the settings for each agent.

## How it works

1. **Read the transcripts.** Every session of a supported agent that worked in this repository or in another worktree of it that is still there. A conversation and its subagents count as one session.
2. **Find the misses.** A read of a path that is not there, a search that matched nothing, a command that could not work here.
3. **Group them.** `src/lib/Auth.ts`, `**/auth*` and `auth` are one question: where is auth? A name that every folder has, such as `README.md` or `package.json`, is asked about per folder. In a folder of several repositories, each has its own answers.
4. **Find the landing.** The file git says it moved to, the file that answers by name, or else the one most of these sessions opened and few of the others did. A file everybody opens is a crossroads, not an answer.
5. **Put up the signs.** `trodden pave` prints them, or keeps them up to date in a file you choose.

### Commands

A command counts as wrong only when the output says so: no such script or target, command not found, no such flag, or another package manager than the project wants. It gets a sign when all of this is true:

- At least two sessions went on to the same other command, it does the same work, and most sessions that found an answer agree on it. This holds for `--min 1` too.
- That other command worked. Behind a pipe or a `;`, where the exit code is hidden, its output must show no trouble.
- The wrong command did not run in any session after it had failed.
- The other command dares no more than the wrong one. `npm run db` never leads to `npm run db:reset`, and no sign teaches a flag such as `--force` or `--no-verify`.

A sign holds only the name of a command: the tool, the script, the package or folder, and for a wrong flag the name of that flag. Variables, values and all other arguments are left out, and a name that looks like a key or an address gets no sign.

### Moved files

Trodden compares the last 3000 commits, for at most 3 seconds, and follows each rename to a path that exists today. A folder counts as moved when at least two files left it and all of them went to the same place. Moves are told at the moment an agent asks for the old path. They become a sign only when sessions got lost there:

```text
$ trodden survey
0 sessions (none)
No guess was made by 2 or more sessions.
Git knows the new place of 1 moved path. After `trodden init`, an agent that asks for an old one is told.
```

### Renamed functions

When a search for a name that only code would have, such as `getUser` or `max_tries`, finds nothing, Trodden looks for the commit that took it out. If one other word stands in its place there and is still in the code, that is the new name. If not, the agent hears which commit removed it, and stops looking. The lookup ends after 2 seconds, and it stays silent when the name is elsewhere in the project or was never there.

### Signs that expire

`trodden check` looks for the file, or for the script in `package.json`, the Makefile, the justfile or the Taskfile, and also reports a guess that is right by now:

```text
$ trodden check NOTES.md
server/gate/gatekeeper.mjs is gone
npm run serve is gone
```

`survey`, `pave` and the hooks leave such signs out by themselves. For commands that no file in the repository defines, such as `uv run pytest`, `check` has nothing to compare and does not report them.

## Results

A small shop with unusual file names, four questions, two agents (Claude Code with Haiku and OpenCode with GLM 5.3 Flash), each question asked twice before and twice after the signs:

| | Calls before | Calls after | Answered before | Answered after |
| --- | --- | --- | --- | --- |
| Three questions with a sign | 53 | 43 | 9 of 12 | 12 of 12 |
| The question without a sign | 18 | 14 | 1 of 4 | 2 of 4 |

This is 32 sessions on a toy repository, with stale paths put in the questions on purpose, and part of the drop in calls is chance. In well-kept projects with ordinary names we saw far fewer misses. Full write-up: [Desire lines in code](https://trodden.pzza.works/research/desire-lines).

With the hooks of `trodden init`, Claude Code with Haiku answered the same four questions in 48 more sessions, half of them without hooks:

| | Calls without | Calls with | Seconds without | Seconds with |
| --- | --- | --- | --- | --- |
| Questions that got a sign | 77 | 33 | 8.3 | 4.5 |
| Questions that got none | 25 | 26 | 4.8 | 4.5 |

The answers were equally right on both sides: the signs save the walk. Full write-up: [Talking signs](https://trodden.pzza.works/research/talking-signs).

In three real projects (Ky, Hono and Keyv), we asked the same agent about five files that had moved, three times without hooks and three times with them. The signs came from the renames in git:

| | Calls without | Calls with | Answered without | Answered with |
| --- | --- | --- | --- | --- |
| Four files that got a sign | 42 | 24 | 11 of 12 | 12 of 12 |
| One file that got none | 23 | 18 | 3 of 3 | 3 of 3 |

The last file was rewritten as it moved, so Trodden stayed silent, and the difference in that row is chance. Full write-up: [Files that moved](https://trodden.pzza.works/research/files-that-moved).

## When to use it

Use Trodden when several agents or people work in one repository, when its layout or names are your own, or after a large move, when agents still remember the old layout.

It has little to do when your files are where everyone expects them: in well-kept projects with ordinary names we saw far fewer misses. On the first day it only knows the files git has seen move; the rest comes after some sessions.

## Documentation

- [Guide](https://trodden.pzza.works/guide): every command, and the settings for each agent
- [Desire lines in code](https://trodden.pzza.works/research/desire-lines), [Talking signs](https://trodden.pzza.works/research/talking-signs) and [Files that moved](https://trodden.pzza.works/research/files-that-moved): the experiments behind the results

## Development

```bash
git clone https://github.com/pzzaworks/trodden.git
cd trodden

cargo build
cargo test
cargo clippy --all-targets
```

The shop and its questions are in [`experiments/shop`](https://github.com/pzzaworks/trodden/tree/main/experiments/shop).

## Community and contributing

Report bugs and ideas in [GitHub Issues](https://github.com/pzzaworks/trodden/issues). Report security vulnerabilities privately through [GitHub's vulnerability reporting](https://github.com/pzzaworks/trodden/security/advisories/new), never in public issues.

Pull requests are welcome. Read the [contributing guide](https://github.com/pzzaworks/.github/blob/main/CONTRIBUTING.md) first, and run `cargo test` and `cargo clippy --all-targets` before you open one.

## License

[MIT](LICENSE) © Berke (pzzaworks)
