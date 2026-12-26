<p align="center">
  <a href="https://byheart.pzza.works"><img src="https://byheart.pzza.works/banner.webp" alt="Byheart - 195 names agents wrote, 60 looked up and 129 by heart" width="100%" /></a>
</p>

<h3 align="center">Know which code your agent looked up and which it remembered.</h3>

<p align="center">
  <a href="https://crates.io/crates/byheart"><img src="https://img.shields.io/crates/v/byheart.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/byheart"><img src="https://img.shields.io/crates/d/byheart.svg" alt="Crates.io downloads" /></a>
  <a href="https://byheart.pzza.works"><img src="https://img.shields.io/badge/site-byheart.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://byheart.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Byheart is a Rust command line tool that tells code an agent looked up from code it wrote from memory, and checks the memory against the packages you have installed. It works with the logs of Claude Code, Codex, OpenCode and 14 more agents.

```text
$ byheart audit
  36 claims: 10 read, 1 told, 25 by heart

  by heart, and wrong (1)
    symbol getConnInfo (hono/conninfo)  server.ts  not exported by hono/conninfo

  by heart, and right: 24
```

Real output, shortened, from the [order service experiment](#results). The name exists in Hono, but not at that import path, so the server did not start.

It also catches the call that runs and does the wrong thing:

```text
  called in a way the installed package does not take (2)
    CORSOptions  server.mjs:7  Object literal may only specify known properties, but 'origins' does not exist in type 'CORSOptions'. Did you mean to write 'origin'?
    object  server.mjs:8  Expected 0-2 arguments, but got 4
```

Real output, shortened, from a file written to be wrong. Hono takes `origins` without a word and then allows every site.

## Contents

- [Why Byheart](#why-byheart)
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

## Why Byheart

Coding agents import a function because they remember it. Usually it is right. When it is not, it looks exactly the same in the diff.

The transcript knows the difference: it holds everything the agent read before it wrote. Byheart compares the two, so your review can start with the lines nobody looked up.

## Features

- **Three origins.** Every package, imported name, method and version in the written code is *read* (it appeared in a file, a search result or command output), *told* (it was in your prompt or instructions) or *by heart*.
- **Checks the memory.** What was written by heart is looked up in the packages on disk, down to the exact import path. JavaScript and TypeScript imports are looked up even when the agent had read the name, because it may have read it in an error message.
- **Checks the calls.** Options and arguments are compared with the installed types by the project's own TypeScript, in plain JavaScript files too.
- **Knows what is out of date.** `z.string().email()` still works in Zod 4, and Zod itself says to use `z.email()`. When an agent writes such a thing from memory, it hears what the package says instead.
- **Shows what nobody ran.** Claims that cannot be confirmed are split by whether a test or a program ran after they were written, so you know where to look first. Methods that no installed package names are only counted: most of them belong to the language.
- **Blames line by line.** `byheart blame` shows a file with the origin of every claim beside its line.
- **Speaks up at the right moment.** After `byheart init`, an agent hears about a wrong import right after it writes it, with the path that does export the name.
- **Gates the agent.** As a stop hook, it sends the agent back once when something it remembered is not in the installed code, or is deprecated there.
- **Covers the whole job.** In Claude Code, what subagents wrote is checked too. Each one hears about its own mistakes before it ends, and what it had not read itself counts as by heart.
- **Opens links, if you ask.** With `--links`, web addresses written from memory are opened. You hear which ones lead nowhere, and what the others are titled.
- **Stays local.** One binary, no account, no server, no telemetry. Only `--links` uses the network.

## Installation

With Node.js 20 or newer, on macOS or Linux:

```bash
npm install -g byheart-cli
```

With Homebrew:

```bash
brew install pzzaworks/tap/byheart
```

Homebrew may ask once whether to trust this formula, since it comes from us and not from Homebrew itself.

Or with Rust 1.90 or newer:

```bash
cargo install byheart
```

To try it once, `npx byheart-cli init` is enough.

The crate is on [crates.io](https://crates.io/crates/byheart).

## Quick start

Set it up once for the agents on your machine:

```bash
byheart init                      # or: byheart init --agent claude,codex
```

Or look back, in the project your agent just worked in:

```bash
byheart audit                     # the newest conversation, subagents included
byheart audit --links             # open the addresses written from memory, too
byheart blame server.ts           # the origin of every claim, beside its line
byheart check                     # exit 1 when an import or a memory does not hold, 2 when it could not look
```

`blame` puts the origin next to the code:

```text
told                           | import { Hono, type Context, type Next } from "hono";
heart, not exported by hono/co | import { getConnInfo } from "hono/conninfo";
heart, in hono/http-exception  | import { HTTPException } from "hono/http-exception";
```

## Commands

| Command | What it does |
| --- | --- |
| `byheart audit` | Counts the claims of the newest conversation that made any, with its subagents, by origin, and lists what does not hold. `--session 3f2a` picks one, `--all` takes every session, `--json` prints JSON, `--markdown` a comment for a pull request, `--links` opens the addresses written by heart |
| `byheart blame <file>` | Shows a file with the origin of every claim beside its line |
| `byheart check` | Exits with 1 when an import or something written by heart is not in the installed code, or a call does not fit it. See [exit codes](#exit-codes) |
| `byheart init` | Adds the hooks to the agents on this machine. `--agent claude,codex` picks some, `--remove` takes them out again |
| `byheart nudge --agent <name>` | The hook that answers after each edit |
| `byheart gate` | The same check as a stop hook, for an agent and its subagents |
| `byheart hook --agent <name>` | Records a tool call, for agents without a readable log |

`--repo <path>` looks at another repository than the current folder. `blame` then finds a relative path there too, also when the current folder has a file of the same name.

### Exit codes

`byheart check` tells a finding from a check that did not happen:

| Code | Meaning |
| --- | --- |
| 0 | Nothing wrong was found, or the code names no package and no import |
| 1 | Something does not hold, one line for each on standard output |
| 2 | Nothing was checked, or the check failed. Standard error says which: no session wrote code here, none has the id you gave, the packages are not installed, or what went wrong |

When imports could be checked and calls could not, standard error says that too, with the reason, and the code stays 0 or 1:

```text
calls were not checked: TypeScript stopped at server.ts:4: Variable declaration expected
```

### Links

An agent also writes web addresses from memory. `byheart audit --links` opens them:

```text
  by heart, and wrong (1)
    url https://github.com/LouisBarranqueiro/react-popper-tooltip  src/sources.ts  answers 404: gone, or private

  by heart, and opens: is it the page you mean? (2)
    https://arxiv.org/abs/1907.05620  [1907.05620] iFixR: Bug Report driven Program Repair
    https://github.com/lukeed/polka  GitHub - lukeed/polka: A micro web server so fast, it'll make you dance! :dancers: · GitHu...
```

The title is there because an address can open and still be of something else, as with one wrong digit in the number of a paper. `byheart check --links` fails on addresses that lead nowhere.

- It opens an address with `curl`, and only one that is still in your code. The hooks never do.
- It leaves out addresses with a `?`, a port, a password or something like a key in them, webhooks, APIs, and everything that leads into your own network, also by way of a redirect.
- It leaves out the starts of longer addresses, such as `"https://example.org/users/" + id` or a `BASE_URL`.
- A site that wants a login or turns robots away says nothing, so its address stays "not confirmed". So does a repository of the account this project is pushed to, which may be private.
- When no address answers at all, `check` ends with 2: it could not look.

### In a pull request

Show reviewers which lines nobody looked up:

```bash
byheart audit --markdown | gh pr comment --body-file -
```

With [Unsaid](https://github.com/pzzaworks/unsaid), the comment also lists what the agent decided without being asked:

```bash
{ unsaid review --markdown; byheart audit --markdown; } | gh pr comment --body-file -
```

### Set up your agents

`byheart init` finds Claude Code, Codex, OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot, and adds its hooks to their own settings. Your other hooks stay as they are, and running it again changes nothing.

From then on, an agent that imports a name from the wrong path reads this right after the edit:

```text
These imports do not match the installed packages:
- symbol getConnInfo (hono/conninfo) in server.ts: not exported by hono/conninfo. It is exported by `@hono/node-server/conninfo`
```

The way out is looked up in the same package and its installed family, here `@hono`. Byheart stays silent about everything it cannot decide. In Claude Code and Codex it also checks once more before the agent stops, and sends it back once, never in a loop.

In Claude Code a subagent is checked when it ends, so the one who made a mistake corrects it. The main agent hears only about what is still wrong in the files when it stops. Run `byheart init` again if you set Byheart up before it could do this.

Codex asks you to trust new hooks: open `/hooks` there once. Restart OpenCode after `init`.

## Supported agents

| How | Agents |
| --- | --- |
| Reads their logs | Claude Code, Codex, OpenCode, Kilo, Gemini, Qwen, Pi, Kimi, Goose, Crush, Grok, CodeBuddy, Droid, ForgeCode, Cline, Aider, Letta |
| Records through a hook | Cursor, Copilot, Vibe, Junie, Antigravity, Amp, Kiro, Devin, Warp, Auggie, Qoder, Rovo Dev |

Tested end to end with all seventeen log readers, and with the hooks of Copilot, Vibe and Junie.

For an agent without a readable log, have it run `byheart hook --agent <name>` after each prompt and each tool call. The payload arrives on standard input and is kept on your machine, readable only by you. Set `AGENT_SESSIONS_DIR` to keep the recordings somewhere else. The [guide](https://byheart.pzza.works/guide) has the settings for each agent.

## How it works

1. **Read the session.** Files, search results, command output, your messages and the instruction files, in the order the agent saw them.
2. **Collect the claims.** Every package, imported name, method and version in the code the agent wrote. An import that is only a sample inside a string is not one. The same goes for the text between tags in JSX, Vue, Svelte and Astro. When a shell command such as `sed -i` or a small script edits a file, an import line counts only when it stands word for word in both the command and the file, and when it surely was not there before: the agent had just seen that part of the file without it, or the command always puts it at the top. Otherwise it may be yours, and Byheart says nothing.
3. **Find the origin.** A claim is *read* or *told* only when it was there before the code was written. Otherwise it is *by heart*.
4. **Check the memory.** What was written by heart is looked up in the packages on disk, down to the exact import path, in every file it was written to. In a workspace, packages and lock files are found up to the root of the Git repository, wherever the session began. A version holds when the installed one fits its range. Aliases from `tsconfig.json` or a bundler, and the project's own packages, are not claims.
5. **Check the calls.** `tsc` from the project, or from your path, reads the files the agent wrote. Only errors about installed packages, on lines the agent wrote, are reported. It also has the last word on imported names: one it does not find is wrong, and one it accepts is right, provided it has read types for that import. Nothing is built and nothing in the project changes.
6. **Ask what is out of date.** The same TypeScript knows which names their package has marked as deprecated. Those the agent wrote from memory are listed with the package's own advice. They work, so `check` does not fail on them, and what the project itself already uses is left out. When calls or deprecated names cannot be checked, the audit says so in one line, with the reason. TypeScript does not read `.vue`, `.svelte` and `.astro` files, so there only the imports are checked.

## Results

Claude Code with Haiku and OpenCode with GLM 5.3 Flash each wrote the same small order service three times, with Hono, zod, Drizzle and Stripe installed in current versions:

| Claims | Read | Told | By heart | Wrong |
| --- | --- | --- | --- | --- |
| 195 | 60 | 6 | 129 | 3 |

The three wrong ones were all a real name imported from the wrong path, and two of the six servers did not start because of it. With releases from years ago, six more runs read 129 of 190 claims and got nothing wrong from memory.

That is twelve runs of one task with two small models. Holding means the name exists, not that it does what the agent believes, and in these runs a method was only *found* or *not decided*. Full write-up: [Off book](https://byheart.pzza.works/research/off-book).

With the hooks of `byheart init`, Claude Code with Haiku wrote the service again. Without hooks, 3 of 8 servers did not start because of a wrong import. With them, all 9 got past their imports. The hint spoke up in two of the nine, and the agent fixed both. That is a small sample, but it is the mistake the hint is made for. Full write-up: [A whisper after the edit](https://byheart.pzza.works/research/a-whisper).

In 30 short sessions, each about one package in a TypeScript project, the agent looked at the installed packages first and got no package name wrong. The hooks ran in 15 of them and said nothing, so expect no difference on work like that. Full write-up: [Quiet mistakes](https://byheart.pzza.works/research/quiet-mistakes).

Bigger models need it less. With the order service again, eight sessions each, 3 of 8 servers from Haiku 5.5 failed on that same import, and none from Sonnet 5.6 or Opus 5.6. In eight more sessions with Opus the hooks said nothing. Of 704 names written by heart in all 32 sessions, the audit found the three wrong ones and raised no false alarm. Full write-up: [Checking the script](https://byheart.pzza.works/research/checking-the-script).

## When to use it

Use Byheart when an agent writes against libraries that change quickly, when you review code you did not watch being written, or as a gate that stops an agent from finishing on an import that does not exist.

Run it where the packages are installed, or there is nothing to check against. Calls are checked in JavaScript and TypeScript, where `tsc` 5 or newer is installed. Deprecated names need `node` and TypeScript 5, 6 or 7, tried with 5.8 to 7.1. Holding means the name exists, not that it does what the agent believes. A name from a package without type declarations is reported as not confirmed, never as wrong.

## Documentation

- [Guide](https://byheart.pzza.works/guide): every command, and the settings for each agent
- [Off book](https://byheart.pzza.works/research/off-book), [A whisper after the edit](https://byheart.pzza.works/research/a-whisper), [Quiet mistakes](https://byheart.pzza.works/research/quiet-mistakes) and [Checking the script](https://byheart.pzza.works/research/checking-the-script): the experiments behind the results

## Development

```bash
git clone https://github.com/pzzaworks/byheart.git
cd byheart

cargo build
cargo test
cargo clippy --all-targets
```

The task is in [`experiments/intake`](https://github.com/pzzaworks/byheart/tree/main/experiments/intake).

## Community and contributing

Report bugs and ideas in [GitHub Issues](https://github.com/pzzaworks/byheart/issues). Report security vulnerabilities privately through [GitHub's vulnerability reporting](https://github.com/pzzaworks/byheart/security/advisories/new), never in public issues.

Pull requests are welcome. Read the [contributing guide](https://github.com/pzzaworks/.github/blob/main/CONTRIBUTING.md) first, and run `cargo test` and `cargo clippy --all-targets` before you open one.

## License

[MIT](LICENSE) © Berke (pzzaworks)
