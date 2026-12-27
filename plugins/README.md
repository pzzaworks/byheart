# Plugins

One folder for each agent that takes plugins:

| Folder | Agent | Install |
| --- | --- | --- |
| [`claude-code`](claude-code) | Claude Code | `claude plugin marketplace add pzzaworks/byheart`, then `claude plugin install byheart@byheart` |
| [`codex`](codex) | Codex | `codex plugin marketplace add pzzaworks/byheart`, then `codex plugin add byheart@byheart` |
| [`opencode`](opencode) | OpenCode | `opencode plugin add byheart-cli` |

**With Byheart from Homebrew, npm or Cargo you need none of them.** The program brings the same hooks and the same skill, and one command sets them up:

```bash
byheart init                      # every agent on this machine
byheart init --agent claude,codex # only these
```

That also covers Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot.
