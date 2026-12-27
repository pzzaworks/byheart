---
name: byheart
description: Use before writing code against an npm package, Rust crate, Python package or Go package whose exact names, options or signatures in the installed version you have not seen in this session, and when an import or a call turns out not to exist. Shows the real declarations from the disk in one answer.
---

# Byheart

`byheart` reads the packages that this project has installed, so its answer fits their version. One call is faster than opening the files in `node_modules`, `~/.cargo`, `site-packages` or the module cache.

- `byheart look <package> [names]` shows what the package declares: exports, members such as `Queue.add`, options and types. Name several at once. Without names, it lists the exports.
- `byheart look <package> "retry a job"` finds the names that fit what you want to do.
- An import path works too, such as `msw/node`, `tokio::sync`, `rich.console` or `net/http`. Where a name is in several worlds, write `npm:`, `crate:`, `py:` or `go:` before it.
- `byheart changed <package>` shows what an upgrade changes for the names this project uses.
- `byheart check` holds what sessions here wrote to the installed code.

For a package that is not installed, `byheart look --fetch <package>` downloads it into its own cache. This uses the network, so do it only when the user wants to know about such a package.

If the command is not found, tell the user that the plugin needs the program, and point to https://byheart.pzza.works/guide.
