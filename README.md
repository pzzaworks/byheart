<p align="center">
  <a href="https://byheart.pzza.works"><img src="https://byheart.pzza.works/banner.webp" alt="Byheart - 180 names Opus wrote, 88 looked up and 90 by heart" width="100%" /></a>
</p>

<h3 align="center">Your agent writes for the packages you have, not the ones it remembers.</h3>

<p align="center">
  <a href="https://crates.io/crates/byheart"><img src="https://img.shields.io/crates/v/byheart.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/byheart"><img src="https://img.shields.io/crates/d/byheart.svg" alt="Crates.io downloads" /></a>
  <a href="https://byheart.pzza.works"><img src="https://img.shields.io/badge/site-byheart.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://byheart.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.98%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.98 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Byheart is a Rust command line tool that gives a coding agent the real API of an installed npm package, Rust crate, Python package or Go module in one answer, and then checks what the agent wrote against it. It works with Claude Code, Codex, OpenCode and 14 more agents.

```text
$ byheart look bullmq Worker.close RateLimiterOptions
bullmq 6.9.0

## Worker.close  from 'bullmq'
node_modules/bullmq/dist/esm/classes/worker.d.ts:284  code: node_modules/bullmq/dist/esm/classes/worker.js:791
// Closes the worker and related redis connections. This method waits for current jobs to finalize before returning
close(force?: boolean): Promise<void>;

## RateLimiterOptions  from 'bullmq'
node_modules/bullmq/dist/esm/interfaces/rate-limiter-options.d.ts:1
// goes into: WorkerOptions.limiter, for new Worker(name, processor, args)
export interface RateLimiterOptions {
  max: number; // Max number of jobs to process in the time period specified in `duration`
  duration: number; // Time in milliseconds. During this time, a maximum of `max` jobs will be processed
}
```

Real output, shortened: the code of `close` follows. An agent asks for thirty names at once and gets the import path, the signature, every option with what it does, what is deprecated, the types behind them, short code and the guides that came with the package. All of it is from the version on your disk, so it works for your internal packages and for one released this morning. Rust crates and Python packages get the same answer: see [Rust crates](#rust-crates) and [Python packages](#python-packages).

What it wrote anyway from memory is checked:

```text
$ byheart audit
  36 claims: 10 read, 1 told, 25 by heart

  by heart, and wrong (1)
    symbol getConnInfo (hono/conninfo)  server.ts  not exported by hono/conninfo

  by heart, and right: 24
```

Real output, shortened. The name exists in Hono, but not at that import path, so the server did not start.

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

A coding agent knows public packages as they were when it was trained. It knows nothing of your internal ones, or of last week's release. So it digs: it lists `node_modules`, searches for a name, opens a declaration file, finds that it extends another one, opens that too. You pay for every step, and it starts again in the next session.

The answer is on your disk all along. Byheart reads the declarations as the compiler does and hands over all of it at once.

What makes it work:

- **It reads what is installed.** An internal package and this morning's release are as easy as a famous one.
- **One answer, not ten files.** The import, the call, every option with what it does, and where that option goes.
- **It fits.** An agent sees about 30,000 characters of a result. The answer stays below that, so nothing is read twice.
- **Any model gains.** It is plain text on the command line, and the check afterwards does not depend on what the model believes.

Then there is what the agent does not look up. It imports a function because it remembers it. Usually it is right. When it is not, it looks exactly the same in the diff.

The transcript knows the difference: it holds everything the agent read before it wrote. Byheart compares the two, so your review can start with the lines nobody looked up.

## Features

- **One answer for a package.** `byheart look <package> <names>` follows re-exports, inherited options and generics, and prints what the names need to be used. A wrong name gets the closest real ones.
- **Finds a name by what it does.** `byheart look bullmq "retry a job"` answers with the few declarations that fit these words best. See [Without the name](#without-the-name).
- **Reads Rust crates, too.** `byheart look <crate> <names>` gives the path for `use`, the methods, how a value is made, and the features a name needs. See [Rust crates](#rust-crates).
- **And Python packages.** `byheart look <package> <names>` gives the import line, the signature, inherited methods, and the extras a name needs. No Python is started. See [Python packages](#python-packages).
- **And Go.** `byheart look net/http Client.Do` gives the import line, the signature, fields, promoted methods and how to make a value, for every module in `go.mod` and for Go itself. No Go is started. See [Go packages](#go-packages).
- **Shows how your project uses it.** The answer has the calls that are already in your code, each with its place, so the next one looks like yours.
- **Tells what an upgrade changes.** `byheart changed <package>` compares the old and the new version for the names that your code uses, and an agent hears it right after it installed a new major version. See [After an upgrade](#after-an-upgrade).
- **Says where an option goes.** `RateLimiterOptions` alone does not tell you that it is the `limiter` of a worker. The answer does, down to the call that takes it.
- **Agents use it by themselves.** After `byheart init`, each session and subagent hears which versions are installed and how to ask.
- **Fits in one reading.** An agent is shown about 30,000 characters of a result. The answer stays below that and says what it left out. Options keep their explanations longest.
- **Knows which paths load.** An import path that needs a package you do not have is marked, with the name of what is missing.
- **Three origins.** Every package, imported name, method and version in the written code is *read* (it appeared in a file, a search result or command output), *told* (it was in your prompt or instructions) or *by heart*.
- **Checks the memory.** What was written by heart is looked up in the packages on disk, down to the exact import path. JavaScript and TypeScript imports are looked up even when the agent had read the name, because it may have read it in an error message.
- **Checks the calls.** Options and arguments are compared with the installed types by the project's own TypeScript, in plain JavaScript files too. In Python, a keyword argument that the called function, class or method does not take is told; in Rust, a function or method that a type of a crate does not have; in Go, a wrong number of arguments and an unknown field in `pkg.Type{...}`.
- **Knows what is out of date.** `z.string().email()` still works in Zod 4, and Zod itself says to use `z.email()`. When an agent writes such a thing from memory, it hears what the package says instead.
- **Shows what nobody ran.** Claims that cannot be confirmed are split by whether a test or a program ran after they were written, so you know where to look first. Methods that no installed package names are only counted: most of them belong to the language.
- **Blames line by line.** `byheart blame` shows a file with the origin of every claim beside its line.
- **Speaks up at the right moment.** After `byheart init`, an agent hears about a wrong import right after it writes it, with the path that does export the name. In Rust that goes for every path into a crate, such as `rand::thread_rng()`, and for a feature that is not on. In Python it goes for every `from package.module import name`, from Python's own modules too. In Go it goes for every `pkg.Name` and every import of a module that you have. A call that does not fit a Python package, a crate or a Go package is told in the same moment, with the closest real name.
- **Gates the agent.** As a stop hook, it sends the agent back once when something it remembered is not in the installed code, or is deprecated there.
- **Covers the whole job.** In Claude Code, what subagents wrote is checked too. Each one hears about its own mistakes before it ends, and what it had not read itself counts as by heart.
- **Opens links, if you ask.** With `--links`, web addresses written from memory are opened. You hear which ones lead nowhere, and what the others are titled.
- **Stays local.** One binary, no account, no server, no telemetry. Only `--links` and `look --fetch` use the network.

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

Or with Rust 1.98 or newer:

```bash
cargo install byheart
```

To try it once, run `npx byheart-cli look <package>` in a project that has the package installed.

The crate is on [crates.io](https://crates.io/crates/byheart).

## Quick start

Set it up once for the agents on your machine:

```bash
byheart init                      # or: byheart init --agent claude,codex
```

Ask for a package yourself, too:

```bash
byheart look zod                  # everything it exports, by import path
byheart look zod ZodError z.email # these names, with all that they need
byheart look bullmq "retry a job" # what does this, when you do not know its name
byheart look clap Parser Arg      # a Rust crate, in the version of Cargo.lock
byheart look httpx Client.get     # a Python package, from the environment of the project
byheart look net/http Client.Do   # a Go package, in the version of go.mod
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

## As a plugin

With Byheart from Homebrew, npm or Cargo you need no marketplace: `byheart init` gives every agent on your machine the hooks and the skill. A second Claude Code or Codex account in a folder of its own is set up with that folder named, as in `CLAUDE_CONFIG_DIR=~/.claude-work byheart init`. If you would rather have it as a plugin, [install](#installation) the program for Claude Code and Codex first, since the plugin runs it.

```bash
# Claude Code
claude plugin marketplace add pzzaworks/byheart
claude plugin install byheart@byheart

# Codex, then trust the hooks once under /hooks
codex plugin marketplace add pzzaworks/byheart
codex plugin add byheart@byheart

# OpenCode, which gets the program by itself
opencode plugin add byheart-cli
```

A plugin has the same hooks and the same skill as `init`. Where both are set up, only the hooks of `init` answer, so nothing is told twice. [`plugins`](plugins) has a folder for each agent.

## Commands

| Command | What it does |
| --- | --- |
| `byheart look <package> [names]` | Prints what the installed npm package declares for these names, or lists its exports. Members count too: `Queue.add`. An import path such as `msw/node` works as the package. A Rust crate works the same: `byheart look tokio Runtime::block_on`, or `tokio::sync` for a module. So does a Python package: `byheart look httpx AsyncClient.post`, or `rich.console` for a module, and a module of Python itself: `byheart look asyncio gather`. A Go package goes by its import path: `byheart look github.com/go-chi/chi/v5 Router.Route`. If two of them share a name, `npm:name`, `crate:name`, `py:name` or `go:name` picks one. Words in quotes find a name by what it does. `--fetch` reads a package that is not installed |
| `byheart changed <package>` | Compares the installed version with the one before, for the names that this project uses. `--from 1.4.0` names the older one. Exits with 1 when something changed, 2 when the two cannot be compared |
| `byheart audit` | Counts the claims of the newest conversation that made any, with its subagents, by origin, and lists what does not hold. `--session 3f2a` picks one, `--all` takes every session, `--json` prints JSON, `--markdown` a comment for a pull request, `--links` opens the addresses written by heart |
| `byheart blame <file>` | Shows a file with the origin of every claim beside its line |
| `byheart check` | Exits with 1 when an import or something written by heart is not in the installed code, or a call does not fit it. See [exit codes](#exit-codes) |
| `byheart init` | Adds the hooks and the skill to the agents on this machine. `--agent claude,codex` picks some, `--remove` takes them out again |
| `byheart nudge --agent <name>` | The hook that speaks as a session starts, after each edit and after an install |
| `byheart gate` | The same check as a stop hook, for an agent and its subagents |
| `byheart hook --agent <name>` | Records a tool call, for agents without a readable log |

`--repo <path>` looks at another repository than the current folder. `blame` then finds a relative path there too, also when the current folder has a file of the same name.

### Without the name

Say in quotes what it should do:

```console
$ byheart look bullmq "retry a job"
bullmq 5.10.0

## retry a job: what fits best, by names and doc comments
Queue.retryJobs  from 'bullmq'  node_modules/bullmq/dist/esm/classes/queue.d.ts:255
  retryJobs(opts?: { count?: number; state?: FinishedStatus; timestamp?: number; }): Promise<void>; // Retry all the failed or completed jobs
Job.retry  from 'bullmq'  node_modules/bullmq/dist/esm/classes/job.d.ts:385
  retry(state?: FinishedStatus): Promise<void>; // Attempts to retry the job
DefaultJobOptions.backoff  from 'bullmq'  node_modules/bullmq/dist/esm/interfaces/base-job-options.d.ts:29
  backoff?: number | BackoffOptions; // Backoff setting for automatic retries if the job fails
```

Real output, shortened. It compares your words with names, parameters, options and doc comments, knows common pairs such as retry and attempts, and gives at most six results, the best first. It works for npm packages, Rust crates, Python packages and Go packages. It compares words and does not understand them, so other words may find what the first ones did not.

### Several versions in one repository

When another part of the repository has another version of the package, the answer says which one it read and how to see the other:

```text
queue 5.2.0
Read 5.2.0 of apps/web, but apps/api has 4.9.1: byheart look queue --repo ../api
```

The parts are the folders with a manifest of their own, up to four folders below the root of the Git repository, without what `.gitignore` leaves out.

### Without installing

`byheart look <package>[@version] [names] --fetch` reads a package that the project does not have:

```console
$ byheart look npm:p-retry Options.retries --fetch
p-retry 9.0.0
NOT installed in this project: this is a copy from registry.npmjs.org, only to be read

## Options.retries  from 'p-retry'
node_modules/p-retry/index.d.ts:153
// The maximum amount of times to retry the operation. Must be a non-negative integer or `Infinity`; default: 10
readonly retries?: number | undefined;
```

Real output, shortened. The package comes from npm, crates.io or PyPI, and the first lines say that your project does not have it.

- Only the registry's own hosts are opened, with `curl` over `https`, and a redirect is not followed.
- The file has to match the checksum of the registry: sha512 for npm, sha256 for the others.
- An archive with a link in it, or with a path that leads out of its folder, is refused as a whole. So is one of more than 64 MB, or of more than 512 MB when it is unpacked.
- Nothing in the package is run. It is kept in Byheart's own folder in your cache (`~/Library/Caches/byheart` or `~/.cache/byheart`), which you can delete at any time. Your project is not touched.
- While a copy is read, only its own files are opened, whatever paths it names. For Python, the library of your Python counts too.
- The packages it depends on are not downloaded. When a name may come from one of them, the answer says so.

### Rust crates

```text
$ byheart look similar TextDiff::from_graphemes ChangeTag
similar 3.3.0  (features on: std, text; guides: similar-3.3.0/README.md)

## TextDiff::from_graphemes  use similar::TextDiff
similar-3.3.0/src/text/mod.rs:1112
// NOT USABLE YET: needs feature `unicode`, which is off here. Turn it on with: cargo add similar --features unicode
fn from_graphemes<Old, New, T>(old: Old, new: New) -> TextDiff<'old, 'new, T> where ...;

## ChangeTag  use similar::ChangeTag
similar-3.3.0/src/types.rs:148
// The tag of a change
pub enum ChangeTag {
  Equal, // The change indicates equality (not a change)
  Delete, // The change indicates deleted text
  Insert, // The change indicates inserted text
}

```

Real output, shortened. The answer is read from the source on your disk. Nothing is built, and nothing is fetched without `--fetch`.

- **The locked version.** `Cargo.lock` says which one, and the nearest `Cargo.toml` says which when several are locked. Crates from the registry, from Git, from a path and from the workspace are found, also under the name you gave them.
- **The path to import.** It follows `pub use` through modules and other crates, so `Parser` comes from `clap`, not from `clap_builder`.
- **Features.** If a name needs a feature, the answer says so, and whether your project turns it on. If not, it gives the `cargo add` line.
- **How to make one.** Constructors, builders, `Default`, the functions that return it, and the traits it has.

Functions that stand in the call of a macro are read, too. Build scripts and procedural macros are not run. If one of these may have written a name, the answer says which, and not that the name does not exist. The same goes for a method that comes with a trait of the standard library, such as `map` on an iterator. A crate that is locked but not downloaded cannot be read; `cargo fetch` gets it.

After an edit, the hook tells about `Type::name(...)` and `x.name(...)` when the type is one of a crate and has no such function or method. The type of `x` has to stand in the code, as in `let x: Type` or a parameter, or `x` comes from a function of the type that returns the type itself. Where a trait in scope, `Deref`, a macro or a build script may bring the name, nothing is said.

### Python packages

```text
$ byheart look httpx Client.build_request Limits http2
httpx 0.29.0  (guides: httpx-0.29.0.dist-info/METADATA)

## Client.build_request  from httpx import Client
httpx/_client.py:340
// it has this from BaseClient
// Build and return a request instance. The `params`, `headers` and `cookies` arguments are merged with any values set on the client. ...
def build_request(
  self,
  method: str,
  url: URL | str,
  *,
  content: RequestContent | None = None,
  ...
) -> Request

## Limits  from httpx import Limits
httpx/_config.py:159
// goes into: Client(limits=); AsyncClient(limits=)
// Configuration for limits to various client behaviors
class Limits:
  def __init__(
    self,
    *,
    max_connections: int | None = None, // The maximum number of concurrent connections that may be established
    max_keepalive_connections: int | None = None, // Allow the connection pool to maintain keep-alive connections below this point. Should be less than or equal to `max_connections`
    keepalive_expiry: float | None = 5.0, // Time limit on idle keep-alive connections in seconds
  ) -> None

## http2: an extra, off here, since h2 is not installed. Turn it on with: uv add "httpx[http2]"
```

Real output, shortened. The answer is read from the files of the environment. No Python and no package manager is started, and nothing is fetched without `--fetch`.

- **The installed version.** The environment is `.venv` or `venv` in the folder or above it, or the one that `VIRTUAL_ENV`, `CONDA_PREFIX` or `UV_PROJECT_ENVIRONMENT` names. Editable installs and packages that share a namespace are found.
- **Both names.** `beautifulsoup4` and `bs4` are the same package, and the answer says what to write in code.
- **The import line.** It follows `__init__.py`, `from .x import *`, `__all__` and tables of lazy imports, and gives the shortest public path.
- **Types.** Stubs go before the code, from the package itself or from one such as `pandas-stubs`. Docstrings come from the code where the stub has none.
- **Classes as they are.** Methods from base classes count, also from other packages. Dataclasses, attrs and pydantic models, enums and `TypedDict` are shown with their fields.
- **Extras.** If a name needs an extra that is not installed, the answer gives the line that adds it.
- **Python's own modules.** `asyncio`, `pathlib` and the others are read from the Python that the environment belongs to, or from the `python3` on your PATH where there is no environment. Modules that are compiled, such as `math`, have no source to read.

After an edit, the hook also compares the keyword arguments of calls with what is installed:

```text
These calls do not fit the installed packages:
- httpx.Client in app/main.py:3: it takes no argument `time_out`. Close: `timeout`
```

This covers functions, classes with their fields, and methods of a name that was assigned from such a class in the same scope. It speaks only where the called code is certain, and is quiet about `**kwargs`, decorators that may change a signature, and names that are assigned twice.

Python can make names while it runs, with `setattr`, `__getattr__`, a metaclass or a compiled module without stubs. If one of these may have made a name, the answer says which, and not that the name does not exist. A virtual environment that a tool keeps outside of the project is only found when it is active.

### Go packages

```text
$ byheart look github.com/jackc/pgx/v5 Conn.BeginTx TxOptions
github.com/jackc/pgx/v5 v5.14.1  (guides: README.md)
In code it is called `pgx`

## Conn.BeginTx  import "github.com/jackc/pgx/v5"
tx.go:127
// BeginTx starts a transaction with txOptions determining the transaction mode. ...
func (c *Conn) BeginTx(ctx context.Context, txOptions TxOptions) (Tx, error)

## TxOptions  import "github.com/jackc/pgx/v5"
tx.go:43
// goes into: Batch.BeginTx(...); Conn.BeginTx(...); BeginTxFunc(...)
// TxOptions are transaction modes within a transaction block
type TxOptions struct {
  IsoLevel TxIsoLevel
  AccessMode TxAccessMode
  DeferrableMode TxDeferrableMode
  BeginQuery string // BeginQuery is the SQL query that will be executed to begin the transaction. ...
  CommitQuery string // CommitQuery is the SQL query that will be executed to commit the transaction
}

## types used above
// TxIsoLevel  tx.go:14
// goes into: TxOptions.IsoLevel
type TxIsoLevel string
const Serializable TxIsoLevel = "serializable"
const RepeatableRead TxIsoLevel = "repeatable read"
...
```

Real output, shortened. The source is read from your disk. No Go is started and nothing is fetched. If a module is not downloaded yet, the answer names the command that gets it.

- **The version of `go.mod`.** The nearest `go.mod` counts, with `replace`, `vendor/` and `go.work`. The source comes from the module cache, wherever `GOMODCACHE` or `GOPATH` put it.
- **Go itself.** `byheart look net/http Client.Do` reads the standard library of the Go that `GOROOT`, your PATH or the usual places lead to, or of the newer one that `go.mod` made Go download.
- **What it is called.** The answer has the import line, and the name in code where it differs from the end of the path.
- **Types as they are.** Exported fields and methods, those of embedded types with where they come from, type parameters, constants, and the functions that return the type. For an interface it lists what a type needs, and which types of the package have it.
- **Other packages of the module.** `byheart look github.com/go-chi/chi/v5 Logger` finds the name in `chi/v5/middleware`. Without names, the answer lists the exports and the packages beside them.
- **Build tags.** Code that is only for another system or needs a tag is marked. `internal` packages are left out for everyone who cannot import them.
- **Examples.** The shortest `Example` function that the tests of the package have for a name comes along, up to 40 lines of it.

After an edit, the hook compares every import, every `pkg.Name`, the number of arguments of package functions, and the fields in `pkg.Type{...}` with these versions:

```text
These imports do not match the installed packages:
- package github.com/go-chi/chi in main.go: go.mod asks for another major version, which has a path of its own. Import `github.com/go-chi/chi/v5`
- symbol Logger (github.com/go-chi/chi/v5) in main.go: github.com/go-chi/chi/v5 v5.5.0 has no such name. It is in `github.com/go-chi/chi/v5/middleware`

These calls do not fit the installed packages:
- pgx.Connect in main.go:16: it takes 2 arguments, and 1 is given: func Connect(ctx context.Context, connString string) (*Conn, error)
- pgx.TxOptions in main.go:17: it has no field `Isolation`. It has `AccessMode`, `BeginQuery`, `CommitQuery`, `DeferrableMode`, `IsoLevel`
```

It speaks only where it is certain, and stays quiet about a name that a variable may have taken over, dot imports, cgo, modules that are not downloaded and the packages of the project itself. Methods of a value and the types of arguments are left to the Go compiler.

### After an upgrade

```text
$ byheart changed bullmq
bullmq 5.10.0 -> 6.9.0: what this changes for the names that this project uses, read from both versions

Gone:
- Queue.getRepeatableJobs, used in src/queue.ts:8
- Queue.removeRepeatableByKey, used in src/queue.ts:9. Close: remove

Changed in what they take and give, and named in this code:
- BaseJobOptions, behind FlowProducer, Job, Queue, Queue.add
  `repeat` is gone. It was: repeat?: RepeatOptions

Declared as before: FlowProducer, Job, Job.data, Queue.add, Worker.close, Worker.on
```

Real output, shortened. A changelog lists everything that changed; this lists what your code will feel, with the place. Lines of the changelog that name something you use come last.

The version before comes from the lock file in your Git history, or from `--from`. Both versions are read from your disk: the older one from `node_modules/.pnpm`, from the caches of npm, Yarn and Bun, from `~/.cargo`, from the module cache of Go, or for a Python package from the caches of uv and pip and from another environment of the project. If it is no longer there, the answer says so, and names a command that gets it without touching your project where there is one. Only declarations are compared. What a function does can change without them.

An agent with the hooks of `byheart init` gets the same comparison after a command that moved a package to a new major version, once per session, and only when it matters to the code.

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

`byheart init` finds Claude Code, Codex, OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot, and adds its hooks to their own settings. It also adds a skill that tells them when to ask. Your other hooks stay as they are, and running it again changes nothing.

From then on, a session in a project with npm packages, a `Cargo.toml`, a `go.mod` or installed Python packages starts with their versions and with how to use `byheart look`. If you ran `init` with an earlier version, run it again.

An agent that imports a name from the wrong path reads this right after the edit:

```text
These imports do not match the installed packages:
- symbol getConnInfo (hono/conninfo) in server.ts: not exported by hono/conninfo. It is exported by `@hono/node-server/conninfo`
```

The way out is looked up in the same package and its installed family, here `@hono`. For a Rust crate, the paths are followed as the compiler would:

```text
- symbol Alphanumeric (rand::distributions) in src/main.rs: rand 0.10.5 has no `rand::distributions`. It is at `rand::distr::Alphanumeric`
- symbol thread_rng (rand) in src/main.rs: rand 0.10.5 has no `rand::thread_rng`. Its changelog says: Rename fn `rand::thread_rng()` to `rand::rng()` and remove from the prelude ([#1506])
```

Byheart stays silent about everything it cannot decide. In Claude Code and Codex it also checks once more before the agent stops, and sends it back once, never in a loop.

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
5. **Check the calls.** `tsc` from the project, or from your path, reads the files the agent wrote. Only errors about installed packages, on lines the agent wrote, are reported. It also has the last word on imported names: one it does not find is wrong, and one it accepts is right, provided it has read types for that import. Nothing is built and nothing in the project changes. Python and Rust files are read by Byheart itself, which reports a call only where it is certain what is called.
6. **Ask what is out of date.** The same TypeScript knows which names their package has marked as deprecated. Those the agent wrote from memory are listed with the package's own advice. They work, so `check` does not fail on them, and what the project itself already uses is left out. When calls or deprecated names cannot be checked, the audit says so in one line, with the reason. TypeScript does not read `.vue`, `.svelte` and `.astro` files, so there only the imports are checked.

## Results

Ten small jobs with a package that no model has seen: a public one, renamed throughout its code, types and files, so that it is as new to the model as an internal library of yours. Opus did each job three times, the others once. Every program ran against a real Redis:

| | Without | With |
| --- | --- | --- |
| Steps, Opus 5.6 | 10.7 | 4.0 |
| Steps, Qwen4 Max | 18.4 | 4.8 |
| Steps, DeepSeek V4.1 Flash | 24.2 | 19.2 |
| Programs that work, Opus 5.6 | 30 of 30 | 30 of 30 |
| Programs that work, Qwen4 Max | 10 of 10 | 10 of 10 |
| Programs that work, DeepSeek V4.1 Flash | 10 of 10 | 10 of 10 |

With Opus, a job took 27 seconds instead of 50 and cost $0.29 instead of $0.67.

A larger job with the same package, a mailer with everything in it, went to Claude Code with Opus 5.6. Six sessions without Byheart and six with the hooks of `byheart init`:

| | Without | With |
| --- | --- | --- |
| Tool calls | 14.5 | 8.0 |
| Seconds | 89 | 60 |
| Cost | $0.94 | $0.58 |

Every program compiled, and each one did its job against a real Redis: retries, a parent that waits for its children, a daily schedule and a clean shutdown. So the difference is what it takes to get there. Without Byheart, the agent searches `node_modules` and opens one declaration file after another.

With packages it knows, it saves a step or two: over six larger jobs with BullMQ, the AI SDK, Effect, Inngest, Vitest with MSW and the OpenAI SDK, 24 sessions without Byheart took 10.3 calls and 103 seconds on average, and 12 with it 9.0 calls and 91 seconds, at about the same cost. Full write-up: [Cold reading](https://byheart.pzza.works/research/cold-reading).

Rust crates, ten jobs with Opus 5.6 where the program had to compile and give the right answer. All ten were right both ways, in 4.2 steps instead of 6.6, 51 seconds instead of 81, and for $0.35 instead of $0.45.

Python packages, five jobs with loro, biscuit-python, whenever, cyclopts and rocksdict, five times each on both sides with Opus 5.6. All 50 programs were right. With Byheart a job took 4.7 steps instead of 7.1, 52 seconds instead of 69, and $0.34 instead of $0.45. Python was started 7.0 times instead of 12.4.

Go modules, five jobs with otter, failsafe-go, huma, biscuit-go and bubbletea 2, three times each on both sides with Opus 5.6. With Byheart all 15 programs were right, without it 14. A job took 99 seconds instead of 202, 12.5 steps instead of 19.7, and $0.56 instead of $0.74.

The audit was measured on its own. In 16 sessions of another job, Opus 5.6 wrote 597 names, 316 of them by heart. Byheart confirmed 315 in the installed packages, left one open and raised no false alarm. Full write-up: [Off book](https://byheart.pzza.works/research/off-book).

## When to use it

Use Byheart when an agent writes against internal packages or libraries that change quickly, when you review code you did not watch being written, or as a gate that stops an agent from finishing on an import that does not exist.

`look` reads npm packages with type declarations, the source of Rust crates and Go modules, and the stubs or the source of Python packages. For an npm package without types it reads the parameters, their defaults and the JSDoc comments from the code, and says so. Where an export cannot be followed with certainty, it says where the name stands. `byheart changed` compares npm packages, Rust crates, Python packages and Go modules. Run both where the packages are installed. Calls are checked in JavaScript and TypeScript with `tsc` 5 or newer, in Python, Rust and Go by Byheart itself, and deprecated names with `node` and TypeScript 5, 6 or 7, tried with 5.8 to 7.1. A name that holds exists in the installed version. A name from a package without type declarations is reported as not confirmed, never as wrong.

## Documentation

- [Guide](https://byheart.pzza.works/guide): every command, and the settings for each agent
- [Cold reading](https://byheart.pzza.works/research/cold-reading), [Off book](https://byheart.pzza.works/research/off-book) and [Understudies](https://byheart.pzza.works/research/understudies): the experiments behind the results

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
