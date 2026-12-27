<p align="center">
  <a href="https://trodden.pzza.works"><img src="https://trodden.pzza.works/banner.webp" alt="Trodden - paths wear where agents walk" width="100%" /></a>
</p>

<h3 align="center">Every session starts where the last one stopped.</h3>

<p align="center">
  <a href="https://crates.io/crates/trodden"><img src="https://img.shields.io/crates/v/trodden.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/trodden"><img src="https://img.shields.io/crates/d/trodden.svg" alt="Crates.io downloads" /></a>
  <a href="https://trodden.pzza.works"><img src="https://img.shields.io/badge/site-trodden.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://trodden.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Trodden is a Rust command line tool that reads the transcripts of your coding agents and gives each new session what the earlier ones found out: what was asked, how it ended, and a map of the files that this project really needs. It works with the logs of Claude Code, Codex, OpenCode and 14 more agents.

```text
$ trodden map
Map of this project, the files that earlier sessions needed most first. [...]
README.md (328, 20k)
crates/trodden/src/main.rs (259, 10k) trodden: the paths coding agents wear into a codebase.
  Cli:29 Command:38 main:81 project:155 folder:170 [...]
crates/trodden/src/survey.rs (663, 34k) Adds up misses across sessions into the lines agents keep walking.
  Line:23 Survey:49 Stopped:65 Closed:74 count:79 [...]
```

Real output, shortened, from the [follow-up experiment](#results). Every new session and subagent gets this before it opens a file, together with the last answers. Then "OK, make it five, as discussed" is a request it can carry out.

It also learns where agents get lost:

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

Every session begins with nothing. It lists the folders, searches for a word, opens six files to find the one that matters, and works out what yesterday's session had already worked out. Then it ends, and all of it is gone.

It is not gone from your disk. The transcripts say which files each request needed and what the agent told you in the end. Trodden gives that to the next session as it starts.

What makes it work:

- **Word for word.** A summary drops the number you need. The last answers arrive as they were given.
- **It comes back when you do.** When you return to something, the answer to it comes along with your request, even after hundreds of others.
- **Any model gains.** A strong one saves the steps of searching old logs. A smaller one can do work that it would otherwise have to ask you about.
- **Nothing to keep up.** No notes, no model, no account. The map is drawn from the code of today.

The logs also show the wrong turns. A coding agent arrives with a guess: authentication will be in `src/middleware/auth.js`. Yours is not. The read fails, the agent searches, and what it learned ends with the session. The next one makes the same guess.

The failed calls are still in the transcripts. Trodden collects them and writes down where they should have led, in a block your agent reads before it guesses.

## Features

- **Hands over the last answers.** A new session reads what earlier ones were asked, what they changed and what they told you, newest first. What does not fit is found with `trodden trail <words>`.
- **Keeps the real answer.** "Done, it is live" at the end of a request does not replace the page it had answered before. Both are kept.
- **Names the commit.** Work that was committed says so, with the hash, the day and the subject of the commit, as long as git still has it.
- **Says where work broke off.** When a session was stopped or ran into a limit, the next one hears what was done, what was still open and the last thing the agent said.
- **Marks what has moved on.** When files that an answer speaks of were changed after it, the answer says so and names them.
- **The later decision holds.** Answers on one subject arrive together, in the order they were given.
- **Lists the decisions.** Your agent ends a reply that settled something with a line such as `Decided: prices are kept in cents, the bank sends cents`. `trodden decisions` lists these lines and marks what a later decision replaced. What was tried and given up is listed with `--dropped`, and goes along with the talk it is from.
- **Finds the talk you mean.** "The search we talked about" is enough. The session gets the answer from back then together with your request: up to four talks in full, and up to five more in a line each.
- **Keeps quiet about errands.** "Fix the typo in the README" brings no old talks along.
- **Works in the language you speak.** Your agent reads every language, so it does that part: it marks decisions in your words, and when a request in one language is about code or talks in another, it hears how to ask Trodden for them. Trodden itself compares words in any script, also in those that put no spaces between them.
- **Knows where you left off.** "Where were we?" brings the latest work. With a subject in it, it brings the latest on that subject.
- **Tells your projects apart.** In a folder of several repositories, a request about one of them gets the talks of that one first.
- **Draws a map.** The files that sessions needed most, what each is for, and the line of every name in it. It is drawn anew from the code at each start, so the lines are right. A request about refunds also gets the few files about refunds that stand further down on it.
- **Gives it to subagents too.** They start without any context, and spend more of their steps on looking around than anyone.
- **Says how long a file is.** An agent that prints too much at once is shown almost none of it and reads everything again. With the sizes on the map it reads what it can see.
- **Finds the misses.** Reads of files that do not exist and searches that return nothing.
- **Learns wrong commands.** `npm start` fails because there is no such script, `npm run serve` works: when two sessions made the same correction, it becomes a sign. A test that fails because of the code teaches nothing.
- **Groups them.** `src/services/payment.js`, `**/payment*` and `**/*payment*` are three ways of asking for one thing.
- **Watches where sessions went next.** A sign points to the file that the answers named, or that sessions with this guess opened and others did not, so it works when the names have nothing in common. When two files are equally likely, there is no sign.
- **Speaks up at the right moment.** After `trodden init`, agents get the signs as they start, and the way to the right file or command after a wrong guess.
- **Knows moved files from the first day.** Git remembers renames, so an agent that asks for an old path hears the new one before any session got lost there.
- **Knows renamed functions too.** A search for `getUser` that finds nothing is answered with the name it has today, or with the commit that took it out.
- **Tells silence from an empty result.** zsh does not start a search with an unquoted pattern that matches no file. Where that happened before, agents hear as they start how to write it, and otherwise right after it happened.
- **Checks its own signs.** Every sign says how many sessions stand behind it. `trodden check` fails when its file or script is gone, and `trodden pave --write` takes it out.
- **Stays local.** One binary, no account, no server, no telemetry.

## Installation

With Node.js 20 or newer, on macOS or Linux:

```bash
npm install -g trodden
```

With Homebrew:

```bash
brew install pzzaworks/tap/trodden
```

Homebrew may ask once whether to trust this formula, since it comes from us and not from Homebrew itself.

Or with Rust 1.90 or newer:

```bash
cargo install trodden
```

To try it once, run `npx trodden trail` in a project your agents have worked in. It shows what they found out there.

The crate is on [crates.io](https://crates.io/crates/trodden).

## Quick start

Set it up once for the agents on your machine:

```bash
trodden init                      # or: trodden init --agent claude,codex
```

Or keep the signs in a file yourself, in a repository your agents have worked in:

```bash
trodden trail                     # what earlier sessions found out
trodden decisions                 # what was decided in them
trodden map                       # the files they needed most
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

## As a plugin

With Trodden from Homebrew, npm or Cargo you need no marketplace: `trodden init` gives every agent on your machine the hooks and the skill. A second Claude Code or Codex account in a folder of its own is set up with that folder named, as in `CLAUDE_CONFIG_DIR=~/.claude-work trodden init`. If you would rather have it as a plugin, [install](#installation) the program for Claude Code and Codex first, since the plugin runs it.

```bash
# Claude Code
claude plugin marketplace add pzzaworks/trodden
claude plugin install trodden@trodden

# Codex, then trust the hooks once under /hooks
codex plugin marketplace add pzzaworks/trodden
codex plugin add trodden@trodden

# OpenCode, which gets the program by itself
opencode plugin add trodden
```

A plugin has the same hooks and the same skill as `init`. Where both are set up, only the hooks of `init` answer, so nothing is told twice. [`plugins`](plugins) has a folder for each agent.

## Commands

| Command | What it does |
| --- | --- |
| `trodden trail [words]` | Prints what earlier sessions were asked and how they ended, or only those that hold these words. When none holds all of them, it prints the closest. A day and time finds one of them: `trodden trail 2026-12-03 10:00:00`. `--top 5` shows at most five. With `--forget`, agents hear no more of the talks that hold these words, and `--restore` brings them back |
| `trodden decisions [words]` | Lists what was decided, newest last, each with its time and request. `--dropped` lists what was tried and given up, `--top 10` shows the newest ten, `--json` prints JSON |
| `trodden map [words]` | Prints the map that agents get as they start, or up to six files on it that fit these words best |
| `trodden survey` | Lists the wrong guesses and commands, the most walked first. `--min 3` leaves out guesses fewer sessions made, `--top 10` shows at most ten, `--json` prints JSON |
| `trodden pave` | Prints the signs. `--write <file>` adds or refreshes them in a file |
| `trodden check <file>` | Exits with 1 and names the signs that no longer hold, for example in CI |
| `trodden init` | Adds the hooks and the skill to the agents on this machine. `--agent claude,codex` picks some, `--remove` takes them out again |
| `trodden nudge --agent <name>` | The hook that answers as a session starts and after a wrong guess or command |
| `trodden hook --agent <name>` | Records a tool call, for agents without a readable log |

`survey` and `pave` look at the project the current folder belongs to: the nearest folder above it with a `.git`, or else the folder itself. So a subfolder is as good as the root, and a folder that holds several repositories is looked at as a whole. `check` compares a file with the project the file lies in, and so does `pave --write` for a file in a repository inside the current folder. `--repo <path>` looks at exactly that folder instead. A file is always named from where you stand.

You can also write the signs of a project into a file that lies in another one, such as the notes of your agent. `check` would then look in the wrong place, so `pave` prints the command that checks them:

```text
1 signpost in ../notes/NOTES.md
To check them later: trodden --repo /Users/dev/shop check ../notes/NOTES.md
```

Without a `.git`, nothing says where a project begins. There a sign counts as gone only when it holds neither in the current folder nor in any folder above the file.

### Set up your agents

`trodden init` finds Claude Code, Codex, OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot, and adds its hooks to their own settings. It also adds a skill that tells them when to ask. Your other hooks stay as they are, and running it again changes nothing.

- **As a session starts**, the agent gets the last answers and the map, and is asked to mark what you decide together. It gets the request for these marks only where Trodden can read its log. A session that goes on is not told its own words, unless its context was summarized. In Claude Code, its subagents get the map too.
- **It also gets the signs** that at least two earlier sessions agree on. They refresh themselves once a day, and nothing is written into your repository. Where there are many logs to read, the first session gets them with its first request, so that it can start sooner. In Claude Code, its subagents get up to five of them.
- **It also hears which commands are refused**, in Claude Code, when your settings have a rule for that. See [Refused commands](#refused-commands).
- **After a wrong guess**, it reads where git saw the file go, what a function is called today, where earlier sessions ended up, or which files here carry the same name. After a wrong command, it reads what worked:

  ```text
  - `src/lib/mailer.mjs` moved to `server/post/courier.mjs`.
  - `getUser` is called `fetchUser` today, in `src/user.ts`.
  - For `src/middleware/auth.js`, earlier sessions ended up in `server/gate/gatekeeper.mjs`.
  - `npm start` does not work here; earlier sessions ran `npm run serve` instead.
  ```

- **After a command that zsh stopped**, it reads once in a session that this command did not run. See [Stopped commands](#stopped-commands).

If you ran `init` with an earlier version, run it again: the last answers and the map for subagents each have a hook of their own.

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

### The trail and the map

A request and what the agent said at its end are one entry. When it had given an answer more than twice as long before that, the entry holds both. An answer of a few words, such as "Done.", is left out, and so is what looks like a password or a key. An entry is headed by the request the work was about, and a short "OK" after it does not take its place. The newest answer is given almost whole, the ones before it shortened, and the rest by their request. When a prompt shares its less common words with an older entry, that answer is added to the prompt, with the ones on the same subject, oldest first. The best four talks are given in full. Up to five others get one line with their time, their request and what they say about it, and `trodden trail` prints the whole answer for that time. Two answers are on the same subject when they share rare words or changed the same files. Words are compared by their beginning and without accents. Chinese, Japanese, Korean, Thai, Arabic and Hebrew are compared by short pieces of a word, since there a word has no space around it or carries small ones with it. Words that stand in most talks count little, which takes care of the small words of every language.

An English request that names hardly anything besides common tasks and things, such as "update the README", is an errand. It only gets a talk that was asked about just that.

For a request in another language, an answer comes along when it is surely about the same thing, and up to three that may be are named in a line each. When Trodden finds nothing that surely fits, the agent reads once in a session how to ask with the words of the code or of the earlier talks:

```bash
trodden trail refund deadline     # the talks
trodden map refund cancel         # the files
```

Commits are read from the `git commit` calls in a log, or from a commit tool, and looked up in your repository. One that was amended or rebased is found by its subject and date. One that is gone is left out.

Decisions, and what was given up, are the lines that begin with `Decided:` or `Dropped:`. The agent is asked for them as a session starts, and writes what follows in your language. In 70 sessions of Claude Code with Opus 5.6, in five languages and three scripts, all 45 that settled something ended with one such line, and none of the 25 that settled nothing. In talks without these marks, such as those from before you set Trodden up, English sentences that say so are taken, such as "we go with cents instead of euros, because the bank sends cents". There Trodden would rather miss one than show a sentence that settles nothing.

`trodden trail --forget salary` takes every talk with that word out of the answers, the decisions and the map, and prints which ones. It writes down only when they began, or the request where a log has no times, in `trodden-forgotten.json` beside its other files, which only you can read. The logs of your agents stay as they are, and `trodden trail --restore salary` takes it back. Signs hold only paths and commands, and stay.

In a folder of several repositories, an entry belongs to those it worked in: where it read and changed files, and where its commands went with `cd` and `git -C`. A request belongs to the repository it names, or to the one whose talks hold its words. Talks about the others come only when that one has nothing that fits.

For the map, every file counts by the number of requests that opened it, and more when they changed it. What git ignores and what a tool made is not on it. Names are read from the code as it is now, in Rust, TypeScript, JavaScript, Python, Go, Java, Kotlin, Swift, Ruby, PHP, C#, Scala, Dart and Elixir; files in other languages are listed without them. The first request with a subject gets up to six files from further down the map: those whose path, names or first comment hold its words, or that talks about the same thing needed. In a folder of several projects, a request that names one of them gets files of that one.

Both read each log once and then only what is new, so after the first start in a project the next ones wait a few milliseconds. Nothing leaves your machine except to the agent you start.

### Commands

A command counts as wrong only when the output says so: no such script or target, command not found, no such flag, or another package manager than the project wants. It gets a sign when all of this is true:

- At least two sessions went on to the same other command, it does the same work, and most sessions that found an answer agree on it. This holds for `--min 1` too.
- That other command worked. Behind a pipe or a `;`, where the exit code is hidden, its output must show no trouble.
- The wrong command did not run in any session after it had failed.
- The other command dares no more than the wrong one. `npm run db` never leads to `npm run db:reset`, and no sign teaches a flag such as `--force`, `--no-verify` or `--in-place`.
- For a wrong flag of one letter, both commands were about the same file: `cat -A notes.txt` fails on macOS, `cat -vet notes.txt` works. A letter does not say what it does, so a sign teaches one only for well-known tools, such as `cat`, `grep`, `ls` or `git log`, and only when it changes no more than what is read or shown. `-f` is never taught, alone or among other letters.

When several commands on a line have the flag that is called unknown, and the message does not say which one it means, none of them counts as wrong.

A command says nothing when what was to start it is missing: after `command not found: timeout`, nobody knows whether `timeout 60 npm start` would have worked.

A sign holds only the name of a command: the tool, the script, the package or folder, and for a wrong flag the name of that flag. Variables, values and all other arguments are left out, and a name that looks like a key or an address gets no sign. A file whose name has a line break or a backtick in it is never named, because such a name could pass for instructions.

### Moved files

Trodden compares the last 3000 commits, for at most 3 seconds, and follows each rename to a path that exists today. A folder counts as moved when at least two files left it and all of them went to the same place. Moves are told at the moment an agent asks for the old path. In a folder of several repositories, the one that owns the path is asked, and the answer names the path as seen from that folder. Moves become a sign only when sessions got lost there:

```text
$ trodden survey
0 sessions (none)
No guess was made by 2 or more sessions.
Git knows the new place of 1 moved path. After `trodden init`, an agent that asks for an old one is told.
```

### Renamed functions

When a search for a name that only code would have, such as `getUser` or `max_tries`, finds nothing, Trodden looks for the commit that took it out. If one other word stands in its place there and is still in the code, that is the new name. It has to be new in that commit, or have most of its words in common with the old one: otherwise the line was rewritten, and nothing was renamed. If there is none, the agent hears which commit removed it, and stops looking. The lookup ends after 2 seconds, and it stays silent when the name is elsewhere in the project or was never there.

In a folder of several repositories, this works for a search that looked in only one of them, and the answer is about that one: `getUser` is no longer in `web`, but it may be in `api` now.

### Stopped commands

zsh does not start a command when a pattern on it matches no file, and mostly goes on with the rest of the line. `grep -rn run --include=*.ts . ; ls` then looks like a search that found nothing. The agent reads:

```text
- zsh stopped `grep` at `--include=*.ts`, which matches no file. Nothing of this command ran, so its silence is not an empty result. Quote the pattern: `--include='*.ts'`.
```

For the pattern of a path, such as `docs/*.toml`, the advice to quote it is left out. When zsh stopped `echo`, `cd`, `for` or another command of its own, it gives up the rest of the line too, and the answer adds that what follows may not have run either. In a loop, only some runs may be missing:

```text
- zsh stopped `ls` at `$d/*.ts` each time this matched no file. Those runs of the loop never started, so its silence is not an empty result. What other runs printed still holds.
```

A pattern in quotes, in a comment or in the text of a heredoc was never zsh's to stop, so a command that only prints such a line gets no answer.

Trodden explains a stopped command once in a session, and once to each subagent. It looks into the log of the session to know whether it has, and stays silent when it finds none.

When this happened to an agent in two or more conversations of a project, its next ones, and their subagents in Claude Code, read as they start how to avoid it:

```text
Commands here run in zsh, which has stopped agents before you: when a pattern matches no file, the command never starts, and its silence looks like an empty result. Quote a pattern that is meant for the program, as in `--include='*.ts'`. When the files themselves may be missing, begin with `setopt nonomatch;`.
```

`trodden survey` then also ends with the one setting that ends it, unless your `~/.zshrc` has it already. Trodden never changes that file:

```text
zsh stopped 11 commands in 2 conversations because a pattern matched no file. `setopt nonomatch` in ~/.zshrc ends this. Your own terminal then also passes such a pattern on as plain text, as bash does.
```

With `--json` the counts and the agents are in `stopped`, which is `null` when there is nothing to say.

### Refused commands

A rule such as `Bash(pkill *)` in `permissions.deny` of Claude Code refuses the whole line the command stands on. When that happened in two or more conversations of a project, the next one reads as it starts:

```text
- `pkill` is refused here, and everything else on the same line is lost with it. Leave it out.
```

This also works for a rule about what only starts a command, such as `Bash(sudo *)`. Trodden names no other way to do it: the rule is your word. It reads your own settings and those of the project at every start, so the line goes when the rule goes, and it names at most three commands. `trodden survey` lists them all, in `closed` with `--json`.

### Signs that expire

`trodden check` looks for the file, or for the script in `package.json`, the Makefile, the justfile or the Taskfile, and also reports a guess that is right by now:

```text
$ trodden check NOTES.md
server/gate/gatekeeper.mjs is gone
npm run serve is gone
```

`survey`, `pave` and the hooks leave such signs out by themselves. For commands that no file in the repository defines, such as `uv run pytest`, `check` has nothing to compare and does not report them.

## Results

Twenty planning talks about a small shop, each with a plan at the end and no code. Fifty sessions later somebody comes back to each: "OK, let us have the product search that we talked about." We ran what the new sessions wrote and checked four settled details for every talk. Qwen and DeepSeek did ten of the talks:

| | Without | With |
| --- | --- | --- |
| Details kept, Opus 5.6 | 192 of 200 | 200 of 200 |
| Details kept, Qwen4 Max | 10 of 40 | 39 of 40 |
| Details kept, DeepSeek V4.1 Flash | 32 of 40 | 40 of 40 |
| Steps, Opus 5.6 | 6.4 | 3.5 |
| Steps, Qwen4 Max | 23.3 | 12.9 |
| Steps, DeepSeek V4.1 Flash | 25.0 | 15.8 |

It gets along with Claude Code's own memory: where that had saved the plan, Opus kept 40 of 40 details with and without Trodden. Finding the right talk was also measured alone: with 30, 100 or 300 other requests on the disk, it came along with the new request in 9,932 of 10,080 cases. In eight other languages, seven of them not written in Latin letters, and with 40, 120 or 250 talks on the disk, it did in 1,504 of 1,728. Full write-up: [As discussed](https://trodden.pzza.works/research/as-discussed).

In eight of the talks, one number changed in a later session. Asked for the feature "as discussed", Opus 5.6 used the new number like this, with the memory of Claude Code off and on:

| | Without | With |
| --- | --- | --- |
| New number, memory off | 6 of 16 | 16 of 16 |
| New number, memory on | 5 of 8 | 8 of 8 |

Six requests in two real Rust projects, to Claude Code with Opus 5.6: four that go on with what an earlier session had looked into, such as "OK, make it five, as discussed", and two that say everything anew. Each ran twice without Trodden and twice with it, in a fresh copy with the log of that earlier session:

| | Without | With |
| --- | --- | --- |
| Tool calls for a request | 8.92 | 5.42 |
| Seconds | 47 | 45 |
| Cost | $0.54 | $0.46 |
| Follow-ups it could not carry out | 3 of 8 | 0 of 8 |

Without the earlier answer, it had to say that it does not know what should become five.

The signs were measured on their own. A small shop with unusual file names, and four questions that ask for files where other projects have them. Claude Code with Opus 5.6 answered each four times without Trodden and four times with its hooks:

| | Without | With |
| --- | --- | --- |
| Tool calls, 16 sessions | 36 | 20 |
| Seconds for a session | 7.7 | 5.7 |
| Right answers | 16 of 16 | 16 of 16 |

The signs save the search that every new session starts with. In Vite, a famous project that the model knows by heart, 32 calls became 28. Full write-up: [Talking signs](https://trodden.pzza.works/research/talking-signs).

On a Mac, the shell itself loses commands: zsh does not start one whose pattern matches no file. Opus 5.6 wrote the same small order service eight times without Trodden and eight times with its hooks:

| | Without | With |
| --- | --- | --- |
| Sessions that lost a command | 8 of 8 | 0 of 8 |
| Commands that never ran | 15 | 0 |

For about the same time and money, no search ends in a silence that reads like an answer. Full write-up: [Silent searches](https://trodden.pzza.works/research/silent-searches).

Four questions in Ky, Hono and Keyv named a file by its old path. Over 12 sessions on each side, 29 calls became 23. The new name of a function the same model finds by itself, by trying similar ones: 28 calls without Trodden and 27 with it.

## When to use it

Use Trodden in a project you return to with an agent again and again: when you plan in one session and build in another, when you switch between agents, or when subagents do part of the work. It also helps where the layout or the names are your own, and after a large move, when agents still look in the old place.

It lives from earlier sessions, so it knows more with each one. In a new project it begins with the files that git has seen move. It does the most when the answer you need was given in an earlier session and stands in nobody's notes.

## Documentation

- [Guide](https://trodden.pzza.works/guide): every command, and the settings for each agent
- [As discussed](https://trodden.pzza.works/research/as-discussed), [Talking signs](https://trodden.pzza.works/research/talking-signs) and [Silent searches](https://trodden.pzza.works/research/silent-searches): the experiments behind the results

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
