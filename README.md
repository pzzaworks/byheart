<p align="center">
  <img src="assets/byheart.svg" alt="byheart" width="80" />
</p>

<h1 align="center">byheart</h1>

<p align="center">
  <strong>Know which code your agent looked up and which it remembered.</strong>
</p>

<p align="center">
  byheart tells code an agent looked up from code it wrote from memory, and checks the memory against the packages you have installed.
</p>

<p align="center">
  <a href="https://byheart.pzza.works"><img src="https://img.shields.io/badge/site-byheart.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://byheart.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Coding agents import a function because they remember it. The diff does not say which names were looked up and which were recalled. The transcript does: it holds everything the agent read before it wrote, so byheart compares the two.

## Features

- **Three origins.** Every package, imported name, method and version in the written code is *read* (it appeared in a file, a search result or command output), *told* (it was in your prompt or instructions) or *by heart*.
- **Checks the memory.** What was written by heart is looked up in the packages on disk, down to the exact import path.
- **Blames line by line.** `byheart blame` shows a file with the origin of every claim beside its line.
- **Gates the agent.** As a stop hook, it sends the agent back once when something it remembered is not in the installed code.
- **Stays local.** One binary, no account, no server, no telemetry.

## Installation

From a checkout of this repository, with Rust 1.90 or newer:

```bash
cargo install --path crates/byheart
```

## Usage

```bash
byheart audit                     # the newest session
byheart audit --session 3f2a
byheart audit --all --json

byheart blame server.ts           # the origin of every claim, beside its line
byheart check                     # exit 1 when something written by heart does not hold
```

Run it where the packages are installed, or there is nothing to check against. A name from a package without type declarations is reported as not confirmed, never as wrong.

In Claude Code, add `byheart gate` as a command for the `Stop` event in your hook settings. It answers only when something written from memory is missing from the installed code, and never loops.

## Supported agents

| How | Agents |
| --- | --- |
| Reads their logs | Claude Code, Codex, OpenCode, Kilo, Gemini, Qwen, Pi, Kimi, Goose, Crush, Grok, CodeBuddy, Droid, ForgeCode, Aider, Letta |
| Records through a hook | Cursor, Copilot, Cline, Vibe, Junie, Antigravity, Amp, Kiro, Devin, Warp, Auggie, Qoder, Rovo Dev |

Tried on live sessions of Claude Code and OpenCode. The other fourteen readers, and the hooks of Copilot, Cline, Vibe and Junie, were checked by running each agent against a scripted model. The rest of the hooks have not been run yet.

For an agent without a readable log, have it run `byheart hook --agent <name>` after each tool call. The payload arrives on standard input and is kept on your machine, readable only by you. Set `AGENT_SESSIONS_DIR` to keep the recordings somewhere else. The [guide](https://byheart.pzza.works/guide) has the settings for each agent.

## Results

Claude Code with Haiku and OpenCode with GLM 5.3 Flash each wrote the same small order service three times, with Hono, zod, Drizzle and Stripe installed in current versions:

| Claims | Read | Told | By heart | Wrong |
| --- | --- | --- | --- | --- |
| 195 | 60 | 6 | 129 | 3 |

The three wrong ones were all a real name imported from the wrong path, and two of the six servers did not start because of it. With releases from years ago, six more runs read 129 of 190 claims and got nothing wrong from memory.

That is twelve runs of one task with two small models. Holding means the name exists, not that it does what the agent believes, and a method is only ever *found* or *not decided*. Full write-up: [Off book](https://byheart.pzza.works/research/off-book).

## Development

```bash
cargo build
cargo test
cargo clippy --all-targets
```

The task is in [`experiments/intake`](experiments/intake).

## License

[MIT](LICENSE)
