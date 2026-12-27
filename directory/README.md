# Byheart

Lets your agent look up the real API of the packages in your project, for the version that is installed, in one answer. After it writes code, Byheart checks the imports and calls against that same code on your disk. It reads npm packages, Rust crates, Python packages and Go packages. The [results](https://byheart.pzza.works/research) come from measured sessions.

## Install

The plugin runs the `byheart` program, so install that first. On macOS or Linux:

```bash
brew install pzzaworks/tap/byheart
```

or, with Node.js 20 or newer, `npm install -g byheart-cli`. Then turn the plugin on.

## What it runs

- As a session or a subagent starts, `byheart nudge` tells it that `byheart look` answers questions about installed packages.
- After a tool call that wrote code, it names an import that is not there, and where the name really is.
- The skill tells the agent how to use `byheart look` and `byheart changed`.

## What it reads and keeps

It reads the packages on your disk and the files of the project you work in. The plugin does not read your conversations or the logs of your sessions. The hooks use no network, and there is no telemetry. Only `byheart look --fetch` goes online, when it is asked for: it downloads a package that you have not installed from npm, crates.io or PyPI. Nothing in a package is run.

## Try it

- "Add a retry with a delay to this queue, with the options our version has."
- "Which fields does the config of this crate take?"
- "What changes for us when we upgrade this package?"

The source of the program is on [GitHub](https://github.com/pzzaworks/byheart). Questions and problems are welcome in its [issues](https://github.com/pzzaworks/byheart/issues).
