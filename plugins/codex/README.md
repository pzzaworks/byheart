# Byheart for Codex

Lets your agent look up the real API of the packages in your project, for the version that is installed, in one answer. After it writes code, Byheart checks the imports and calls against that same code on your disk. It reads npm packages, Rust crates, Python packages and Go packages. The [results](https://byheart.pzza.works/research) come from measured sessions.

## Install

The plugin runs the `byheart` program, so install that first. On macOS or Linux:

```bash
brew install pzzaworks/tap/byheart
```

or, with Node.js 20 or newer, `npm install -g byheart-cli`. With the program there, `byheart init` sets up every agent on your machine, and you need no plugin. To have it as a plugin instead:

```bash
codex plugin marketplace add pzzaworks/byheart
codex plugin add byheart@byheart
```

Run `/hooks` in Codex once and trust the hooks.

If you have already run `byheart init`, the plugin leaves the work to the hooks it made, so nothing runs twice.

## What it runs

- As a session or a subagent starts, `byheart nudge` tells it that `byheart look` answers questions about installed packages.
- After a tool call that wrote code, it names an import that is not there, and where the name really is.
- Before the agent stops, `byheart gate` checks once more. It sends the agent back once when something it wrote is not in the installed code, and never in a loop.
- The skill tells the agent how to use `byheart look`, `byheart changed` and `byheart check`.

## What it reads and keeps

It reads the packages on your disk, the project you work in, and the log of the session it checks. It keeps small notes about checked sessions in `~/.local/share/agent-sessions`, which you can delete at any time. The hooks use no network, and there is no telemetry. Only two commands go online, when they are asked for: `byheart look --fetch` downloads a package that you have not installed from npm, crates.io or PyPI, and `--links` opens the addresses that were written. Nothing in a package is run.

The source of the program is on [GitHub](https://github.com/pzzaworks/byheart). Questions and problems are welcome in its [issues](https://github.com/pzzaworks/byheart/issues).
