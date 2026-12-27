# Trodden for Codex

Gives every session what earlier ones found out in the same project: what was asked, changed and decided, and a map of the files that the work really needed. It reads the session logs that your agents already keep on your machine. The [results](https://trodden.pzza.works/research) come from measured sessions.

## Install

The plugin runs the `trodden` program, so install that first. On macOS or Linux:

```bash
brew install pzzaworks/tap/trodden
```

or, with Node.js 20 or newer, `npm install -g trodden`. With the program there, `trodden init` sets up every agent on your machine, and you need no plugin. To have it as a plugin instead:

```bash
codex plugin marketplace add pzzaworks/trodden
codex plugin add trodden@trodden
```

Run `/hooks` in Codex once and trust the hooks.

If you have already run `trodden init`, the plugin leaves the work to the hooks it made, so nothing runs twice.

## What it runs

- As a session or a subagent starts, `trodden nudge` tells it what earlier sessions found out, and shows the map.
- With your request, it adds the earlier talks and files that fit it, or stays silent.
- After a tool call that looked for a file in the wrong place, it names the right one.
- The skill tells the agent how to look something up with `trodden trail`, `trodden map` and `trodden decisions`.

## What it reads and keeps

It reads the logs of your coding agents and the project you work in. It keeps an index of them in `~/.local/share/agent-sessions`, which you can delete at any time. The program uses no network and has no telemetry. What it tells goes to the agent you started, and so to the model that agent uses.

The source of the program is on [GitHub](https://github.com/pzzaworks/trodden). Questions and problems are welcome in its [issues](https://github.com/pzzaworks/trodden/issues).
