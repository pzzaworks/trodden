# Plugins

One folder for each agent that takes plugins:

| Folder | Agent | Install |
| --- | --- | --- |
| [`claude-code`](claude-code) | Claude Code | `claude plugin marketplace add pzzaworks/trodden`, then `claude plugin install trodden@trodden` |
| [`codex`](codex) | Codex | `codex plugin marketplace add pzzaworks/trodden`, then `codex plugin add trodden@trodden` |
| [`opencode`](opencode) | OpenCode | `opencode plugin add trodden` |

**With Trodden from Homebrew, npm or Cargo you need none of them.** The program brings the same hooks and the same skill, and one command sets them up:

```bash
trodden init                      # every agent on this machine
trodden init --agent claude,codex # only these
```

That also covers Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot.
