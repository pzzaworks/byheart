//! The parts of written code that make a claim about the outside world: a
//! package exists, it exports a name, a URL answers, a version was released.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::comments::blank;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Package,
    /// A path inside a package, imported without naming anything from it.
    Entry,
    /// A name imported from a package.
    Symbol,
    /// A method called on a value.
    Method,
    Version,
    Url,
    Model,
    Flag,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Claim {
    pub class: Class,
    pub text: String,
    /// The import path of a symbol, or the package of a path or a version.
    pub of: Option<String>,
}

impl Claim {
    fn new(class: Class, text: &str) -> Self {
        Self { class, text: text.to_owned(), of: None }
    }

    pub fn of(class: Class, text: &str, of: &str) -> Self {
        Self { class, text: text.to_owned(), of: Some(of.to_owned()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Script,
    Rust,
    Python,
    Go,
    /// Manifests, workflows, shell: versions and flags, no imports.
    Config,
}

/// What a file is written in; prose and data make no claims.
pub fn language(path: &str) -> Option<Language> {
    let path = Path::new(path);
    let name = path.file_name()?.to_str()?;
    // What a package manager writes claims nothing.
    if ["-lock.json", "-lock.yaml", "-lock.yml", ".lock.json", "npm-shrinkwrap.json"].iter().any(|end| name.ends_with(end)) {
        return None;
    }
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "vue" | "svelte" | "astro") => Some(Language::Script),
        Some("rs") => Some(Language::Rust),
        Some("py") => Some(Language::Python),
        Some("go") => Some(Language::Go),
        Some("json" | "toml" | "yml" | "yaml" | "sh") => Some(Language::Config),
        _ if name.starts_with("Dockerfile") || matches!(name, "Makefile" | "go.mod" | "requirements.txt") => Some(Language::Config),
        _ => None,
    }
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static URL: LazyLock<Regex> = LazyLock::new(|| regex(r#"https?://[^\s"'`<>()\\{}$,;]+"#));
static MODEL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"["'`]((?:[\w.-]+/)?(?:gpt|claude|gemini|grok|llama|mistral|deepseek|qwen|kimi|glm|o\d)-?[\w.:-]*\d[\w.:-]*)["'`]"#)
});
static METHOD: LazyLock<Regex> = LazyLock::new(|| regex(r"[\w)\]?]\.([a-zA-Z_]\w{2,})(?:::<[^>]*>|<[\w\s,\[\]]*>)?\("));
// `import a, { b } from "x"` and `export * from "x"`.
static FROM: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"\b(?:import|export)\b\s*(?:type\s+)?(?:[\w$]+(?:\s*,\s*|\s+))?(?:\{([^{}]*)\}\s*|\*\s*(?:as\s+[\w$]+\s+)?)?from\s*["']([^"'\s]+)["']"#)
});
// `import "x"`, `import("x")`, `require("x")` and `const { a } = require("x")`.
static LOADED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?:\{([^{}]*)\}\s*=\s*(?:await\s+)?)?\b(?:import\s*\(?|require\s*\()\s*["']([^"'\s]+)["']"#)
});
static RUST_USE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+(?:::)?([a-z_]\w*)((?:::[^;]*)?);"));
static PYTHON_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)^[ \t]*(?:from[ \t]+([A-Za-z_]\w*)[\w.]*[ \t]+import[ \t]+(?:\(([^)]*)\)|((?:[^\n(;\\]|\\\r?\n)+))|import[ \t]+([^\n;]+))")
});
static GO_IMPORT: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?m)^\s*(?:import\s+)?(?:\w+\s+)?"([\w-]+\.[\w.-]+/[\w./-]+)"\s*$"#));
static MANIFEST: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?m)^\s*"?(@?[\w./-]+)"?\s*(?::|=)\s*(?:\{[^}\n]*version\s*=\s*)?"([\^~>=<]{0,2}\d+(?:\.\d+){0,2}[\w.+-]*)""#)
});
static PINNED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)(?:uses:\s*([\w.-]+/[\w./-]+)@(v?[\w.]+)|^FROM\s+([\w./-]+):([\w.-]+)|^([\w.-]+)==([\w.]+)\s*$|^\s*([\w.-]+\.[\w./-]+)\s+(v\d[\w.+-]*))")
});
static FLAG: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?:^|\s)([a-z][\w-]+)[^\n|;&"]*?\s(--[a-z][a-z0-9-]{2,})"#));
static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[A-Za-z_$][\w$]*"));

const NODE: &[&str] = &[
    "assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram", "diagnostics_channel", "dns", "domain",
    "events", "fs", "http", "http2", "https", "inspector", "module", "net", "os", "path", "perf_hooks", "process", "punycode", "querystring",
    "readline", "repl", "stream", "string_decoder", "sys", "timers", "tls", "trace_events", "tty", "url", "util", "v8", "vm", "wasi",
    "worker_threads", "zlib",
];
const RUST_OWN: &[&str] = &["std", "core", "alloc", "crate", "self", "super"];
const PYTHON_OWN: &[&str] = &[
    "__future__", "__main__", "_thread", "abc", "aifc", "annotationlib", "argparse", "array", "ast", "asynchat", "asyncio", "asyncore", "atexit",
    "audioop", "base64", "bdb", "binascii", "bisect", "builtins", "bz2", "cProfile", "calendar", "cgi", "cgitb", "chunk", "cmath", "cmd", "code",
    "codecs", "codeop", "collections", "colorsys", "compileall", "compression", "concurrent", "configparser", "contextlib", "contextvars", "copy",
    "copyreg", "crypt", "csv", "ctypes", "curses", "dataclasses", "datetime", "dbm", "decimal", "difflib", "dis", "distutils", "doctest", "email",
    "encodings", "ensurepip", "enum", "errno", "faulthandler", "fcntl", "filecmp", "fileinput", "fnmatch", "fractions", "ftplib", "functools",
    "gc", "genericpath", "getopt", "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq", "hmac", "html", "http", "idlelib",
    "imaplib", "imghdr", "imp", "importlib", "inspect", "io", "ipaddress", "itertools", "json", "keyword", "lib2to3", "linecache", "locale",
    "logging", "lzma", "mailbox", "mailcap", "marshal", "math", "mimetypes", "mmap", "modulefinder", "msilib", "msvcrt", "multiprocessing",
    "netrc", "nis", "nntplib", "nt", "ntpath", "nturl2path", "numbers", "opcode", "operator", "optparse", "os", "ossaudiodev", "pathlib", "pdb",
    "pickle", "pickletools", "pipes", "pkgutil", "platform", "plistlib", "poplib", "posix", "posixpath", "pprint", "profile", "pstats", "pty",
    "pwd", "py_compile", "pyclbr", "pydoc", "queue", "quopri", "random", "re", "readline", "reprlib", "resource", "rlcompleter", "runpy", "sched",
    "secrets", "select", "selectors", "shelve", "shlex", "shutil", "signal", "site", "smtpd", "smtplib", "sndhdr", "socket", "socketserver",
    "spwd", "sqlite3", "ssl", "stat", "statistics", "string", "stringprep", "struct", "subprocess", "sunau", "symtable", "sys", "sysconfig",
    "syslog", "tabnanny", "tarfile", "telnetlib", "tempfile", "termios", "test", "textwrap", "this", "threading", "time", "timeit", "tkinter",
    "token", "tokenize", "tomllib", "trace", "traceback", "tracemalloc", "tty", "turtle", "turtledemo", "types", "typing", "unicodedata",
    "unittest", "urllib", "uu", "uuid", "venv", "warnings", "wave", "weakref", "webbrowser", "winreg", "winsound", "wsgiref", "xdrlib", "xml",
    "xmlrpc", "zipapp", "zipfile", "zipimport", "zlib", "zoneinfo",
];
// Language and standard library methods every model knows by heart, rightly.
const COMMON: &[&str] = &[
    "abs", "add", "addEventListener", "all", "allSettled", "and_then", "any", "append", "appendChild", "apply", "arg", "args", "as_bytes", "as_deref",
    "as_mut", "as_ref", "as_str", "as_slice", "assign", "at", "bind", "blur", "bytes", "call", "catch", "ceil", "chain", "charAt", "charCodeAt",
    "chars", "clear", "click", "clone", "cloned", "close", "closest", "cmp", "codePointAt", "collect", "concat", "contains", "context", "copied",
    "copy", "count", "create", "createElement", "current_dir", "debug", "dedup", "default", "delete", "digest", "dirname", "disconnect", "display",
    "drain", "emit", "encode", "decode", "end", "ends_with", "endsWith", "endswith", "entries", "enumerate", "entry", "env", "eq", "err", "error",
    "every", "exec", "execute", "exists", "exit", "expect", "extend", "extension", "fetch", "file_name", "fill", "filter", "filter_map", "finally",
    "find", "findIndex", "findLast", "find_map", "finish", "first", "flat", "flatMap", "flat_map", "flatten", "floor", "flush", "focus", "fold",
    "forEach", "for_each", "format", "freeze", "from", "fromEntries", "get", "getAttribute", "getBoundingClientRect", "getContext", "getElementById",
    "getItem", "getTime", "get_mut", "get_or_insert_with", "group", "has", "hasOwn", "hash", "includes", "indexOf", "index", "info", "insert",
    "insert_str", "into", "into_iter", "is_empty", "is_err", "is_file", "is_dir", "is_none", "is_none_or", "is_ok", "is_some", "is_some_and",
    "isArray", "isFinite", "isInteger", "isNaN", "items", "iter", "iter_mut", "join", "json", "keys", "last", "lastIndexOf", "len", "lines",
    "localeCompare", "lock", "log", "log2", "lower", "lstrip", "map", "map_err", "map_or", "map_or_else", "match", "matchAll", "matches", "max",
    "max_by_key", "min", "min_by_key", "mkdir", "next", "next_back", "normalize", "now", "nth", "observe", "off", "ok", "ok_or", "ok_or_else",
    "once", "open", "or_default", "or_else", "or_insert", "or_insert_with", "output", "padEnd", "padStart", "parent", "parse", "parseInt",
    "parseFloat", "partition", "path", "peek", "peekable", "pop", "position", "pow", "preventDefault", "print", "push", "push_str", "querySelector",
    "querySelectorAll", "race", "random", "read", "readFile", "readFileSync", "read_line", "read_text", "read_to_string", "recv", "reduce", "reject",
    "remove", "removeEventListener", "removeItem", "render", "repeat", "replace", "replaceAll", "requestAnimationFrame", "resolve", "retain", "rev",
    "reverse", "round", "rstrip", "run", "save", "search", "send", "set", "setAttribute", "setItem", "setTimeout", "setdefault", "shift", "sin",
    "cos", "sqrt", "size", "skip", "slice", "some", "sort", "sort_by", "sort_by_key", "sort_unstable", "spawn", "splice", "split", "split_at",
    "split_first", "split_once", "split_whitespace", "splitlines", "starts_with", "startsWith", "startswith", "status", "stdin", "stdout", "stderr",
    "step_by", "stopPropagation", "stringify", "strip", "strip_prefix", "strip_suffix", "sub", "subarray", "substring", "sum", "swap", "take",
    "take_while", "test", "text", "then", "then_some", "title", "toFixed", "toISOString", "toLocaleString", "toLowerCase", "toString",
    "toUpperCase", "to_lowercase", "to_owned", "to_path_buf", "to_str", "to_string", "to_string_lossy", "to_uppercase", "to_vec", "toggle", "trim",
    "trimEnd", "trimStart", "trim_end", "trim_matches", "trim_start", "trunc", "try_into", "unshift", "unwrap", "unwrap_err", "unwrap_or",
    "unwrap_or_default", "unwrap_or_else", "update", "upper", "values", "values_mut", "wait", "warn", "windows", "with_context", "write",
    "writeFile", "writeFileSync", "write_all", "write_text", "zip", "unref", "scrollIntoView", "observe", "unobserve", "abort", "all_equal", "saturating_sub", "saturating_add", "checked_add", "checked_sub", "div_ceil", "extname", "basename", "tmpdir", "getPrototypeOf", "getOwnPropertyDescriptor", "defineProperty", "is_ascii_digit", "is_alphanumeric", "isSafeInteger", "is_match",
];

/// The package part of an import specifier; `None` for the project's own.
pub fn package(specifier: &str) -> Option<&str> {
    // A guide may show Go code in a string.
    let go = ["github.com/", "golang.org/", "gopkg.in/"].iter().any(|host| specifier.starts_with(host));
    let own = go || specifier.starts_with(['.', '/', '#', '~', '$']) || specifier.starts_with("@/") || specifier.contains(':');
    let end = if specifier.starts_with('@') {
        specifier.match_indices('/').nth(1).map(|(at, _)| at)
    } else {
        specifier.find('/')
    };
    let name = &specifier[..end.unwrap_or(specifier.len())];
    (!own && !name.is_empty() && !NODE.contains(&name)).then_some(name)
}

/// Every claim in a piece of code, once each.
pub fn claims(path: &str, code: &str) -> BTreeSet<Claim> {
    found(path, code).into_iter().map(|(claim, _)| claim).collect()
}

/// Every place where a piece of code makes a claim, with its line.
pub fn placed(path: &str, code: &str) -> Vec<(Claim, usize)> {
    let ends: Vec<usize> = code.match_indices('\n').map(|(at, _)| at).collect();
    found(path, code).into_iter().map(|(claim, at)| (claim, ends.partition_point(|end| *end < at) + 1)).collect()
}

/// Claims, each with the place it stands at.
type Found = Vec<(Claim, usize)>;

fn found(path: &str, code: &str) -> Found {
    let mut out = Vec::new();
    let Some(language) = language(path) else { return out };
    for hit in URL.find_iter(code) {
        let url = hit.as_str().trim_end_matches(['.', '/', ':']);
        let host = url.split('/').nth(2).unwrap_or_default();
        let made_up = ["localhost", "127.0.0.1", "0.0.0.0", "example.", "www.w3.org", "schema.org"].iter().any(|name| host.contains(name));
        if !made_up && host.contains('.') {
            out.push((Claim::new(Class::Url, url), hit.start()));
        }
    }
    out.extend(MODEL.captures_iter(code).filter_map(|hit| hit.get(1)).map(|model| (Claim::new(Class::Model, model.as_str()), model.start())));
    if language == Language::Config {
        config(path, code, &mut out);
        return out;
    }
    // An import in a comment loads nothing.
    let code = &*blank(code, language);
    match language {
        Language::Script => script(code, &mut out),
        Language::Rust => rust(code, &mut out),
        Language::Python => python(code, &mut out),
        Language::Go => out.extend(GO_IMPORT.captures_iter(code).filter_map(|hit| hit.get(1)).map(|name| (Claim::new(Class::Package, name.as_str()), name.start()))),
        Language::Config => {}
    }
    let methods = METHOD.captures_iter(code).filter_map(|hit| hit.get(1));
    out.extend(methods.filter(|name| !COMMON.contains(&name.as_str())).map(|name| (Claim::new(Class::Method, name.as_str()), name.start())));
    out
}

fn script(code: &str, out: &mut Found) {
    for hit in FROM.captures_iter(code).chain(LOADED.captures_iter(code)) {
        let Some(path) = hit.get(2) else { continue };
        let Some(name) = package(path.as_str()) else { continue };
        out.push((Claim::new(Class::Package, name), path.start()));
        let mut named = false;
        for (item, at) in hit.get(1).iter().flat_map(|names| items(names.as_str(), names.start())) {
            let mut words = WORD.find_iter(item);
            let first = words.next();
            // `type Plugin`, but not a name that is itself `type`.
            let symbol = if first.is_some_and(|word| word.as_str() == "type") { words.next().filter(|word| word.as_str() != "as").or(first) } else { first };
            if let Some(symbol) = symbol.filter(|_| !item.trim_start().starts_with(['"', '\'', '.'])) {
                out.push((Claim::of(Class::Symbol, symbol.as_str(), path.as_str()), at + symbol.start()));
                named = true;
            }
        }
        if !named && path.as_str() != name {
            out.push((Claim::of(Class::Entry, path.as_str(), name), path.start()));
        }
    }
}

/// The parts of a list between its commas, each with its place in the code.
fn items(list: &str, start: usize) -> impl Iterator<Item = (&str, usize)> {
    list.split(',').map(move |item| (item, start + item.as_ptr() as usize - list.as_ptr() as usize))
}

fn rust(code: &str, out: &mut Found) {
    // `mod x;` makes `use x::...` the project's own.
    let mut own: Vec<&str> = code.lines().filter_map(|line| line.trim().trim_start_matches("pub ").strip_prefix("mod ")).map(|name| name.trim_end_matches([';', '{', ' '])).collect();
    let uses: Vec<_> = RUST_USE.captures_iter(code).filter_map(|hit| Some((hit.get(1)?, hit.get(2)?))).collect();
    // So does `use std::fs;` for `use fs::File;`.
    own.extend(uses.iter().flat_map(|(_, path)| path.as_str().split([',', '{', '}'])).filter_map(|item| WORD.find_iter(item).last()).map(|word| word.as_str()));
    for (name, path) in uses {
        if RUST_OWN.contains(&name.as_str()) || own.contains(&name.as_str()) {
            continue;
        }
        out.push((Claim::new(Class::Package, name.as_str()), name.start()));
        let mut skip = false;
        for word in WORD.find_iter(path.as_str()) {
            // `x as y`: y is the project's own word.
            if word.as_str() == "as" || skip {
                skip = word.as_str() == "as";
                continue;
            }
            if word.as_str() != "self" {
                out.push((Claim::of(Class::Symbol, word.as_str(), name.as_str()), path.start() + word.start()));
            }
        }
    }
}

fn python(code: &str, out: &mut Found) {
    let foreign = |name: &str| !PYTHON_OWN.contains(&name);
    for hit in PYTHON_IMPORT.captures_iter(code) {
        // `import a.b, c as d` names two packages.
        for (item, at) in hit.get(4).iter().flat_map(|list| items(list.as_str(), list.start())) {
            if let Some(name) = WORD.find(item).filter(|name| foreign(name.as_str())) {
                out.push((Claim::new(Class::Package, name.as_str()), at + name.start()));
            }
        }
        let Some(name) = hit.get(1).filter(|name| foreign(name.as_str())) else { continue };
        out.push((Claim::new(Class::Package, name.as_str()), name.start()));
        for (item, at) in hit.get(2).or_else(|| hit.get(3)).iter().flat_map(|list| items(list.as_str(), list.start())) {
            if let Some(symbol) = WORD.find(item) {
                out.push((Claim::of(Class::Symbol, symbol.as_str(), name.as_str()), at + symbol.start()));
            }
        }
    }
}

fn config(path: &str, code: &str, out: &mut Found) {
    const NOT_PACKAGES: &[&str] = &["version", "edition", "rust-version", "resolver", "node", "npm", "pnpm", "target", "lib", "python", "lockfileVersion", "opt-level"];
    let place = |hit: &regex::Captures| hit.get(0).map_or(0, |all| all.start() + all.as_str().len() - all.as_str().trim_start().len());
    if path.ends_with("package.json") || path.ends_with(".toml") {
        for hit in MANIFEST.captures_iter(code) {
            if !NOT_PACKAGES.contains(&&hit[1]) {
                out.push((Claim::of(Class::Version, &hit[2], &hit[1]), place(&hit)));
            }
        }
    }
    for hit in PINNED.captures_iter(code) {
        let groups: Vec<&str> = hit.iter().skip(1).flatten().map(|group| group.as_str()).collect();
        if let [name, version] = groups[..] {
            out.push((Claim::of(Class::Version, version, name), place(&hit)));
        }
    }
    if path.ends_with(".json") || path.ends_with(".toml") {
        return;
    }
    // Lines that are comments become empty and keep their place.
    let commands: String = code.split_inclusive('\n').map(|line| if line.trim_start().starts_with('#') { line.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect() } else { line.to_owned() }).collect();
    for hit in FLAG.captures_iter(&commands) {
        out.push((Claim::of(Class::Flag, &hit[2], &hit[1]), place(&hit)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str, code: &str) -> Vec<String> {
        let show = |claim: &Claim| format!("{:?} {}{}", claim.class, claim.of.as_ref().map(|of| format!("{of}:")).unwrap_or_default(), claim.text);
        claims(path, code).iter().map(show).collect()
    }

    #[test]
    fn script_imports_name_packages_and_symbols() {
        let code = "import React, {\n  useState,\n  type FC as F,\n} from 'react';\nimport { x } from './own';\nimport fs from 'node:fs';\nconst z = await import('@scope/pkg/deep');\n";
        assert_eq!(read("a.tsx", code), ["Package @scope/pkg", "Package react", "Entry @scope/pkg:@scope/pkg/deep", "Symbol react:FC", "Symbol react:useState"]);
    }

    #[test]
    fn every_way_to_load_a_package_counts() {
        let code = "import limit from 'hono/limit';\nconst { getInfo, cookie: c = 1 } = require('hono/info');\nconst x = require('hono/x');\nexport { serve as run } from 'hono/serve';\nexport * from 'hono/all';\nimport 'hono/style.css';\nexport { own };\nimport { z } from 'zod';\n";
        assert_eq!(
            read("a.ts", code),
            ["Package hono", "Package zod", "Entry hono:hono/all", "Entry hono:hono/limit", "Entry hono:hono/style.css", "Entry hono:hono/x", "Symbol hono/info:cookie", "Symbol hono/info:getInfo", "Symbol hono/serve:serve", "Symbol zod:z"]
        );
    }

    #[test]
    fn a_comment_neither_hides_an_import_nor_makes_one() {
        let code = "import {\n  Hono, // the app\n  type Env,\n} from 'hono';\n// import { old } from 'gone';\n/* import x from 'y' */\n";
        assert_eq!(read("src/CodeBlock.tsx", code), ["Package hono", "Symbol hono:Env", "Symbol hono:Hono"]);
        let lines: Vec<(String, usize)> = placed("a.ts", code).into_iter().map(|(claim, line)| (claim.text, line)).collect();
        assert_eq!(lines, [("hono".into(), 4), ("Hono".into(), 2), ("Env".into(), 3)]);
        assert!(claims("package-lock.json", "{\n  \"version\": \"1.0.0\",\n  \"zod\": \"4.0.0\"\n}").is_empty());
    }

    #[test]
    fn python_imports_end_with_their_line() {
        let code = "from fastapi import FastAPI\nfrom pydantic import BaseModel, Field  # why\nimport heapq, httpx as h, yaml\nfrom rich import (\n    box,\n    print as p,\n)\nfrom a import b, \\\n    c\n\"\"\"\nimport nothing\n\"\"\"\nfrom . import own\n";
        assert_eq!(
            read("a.py", code),
            ["Package a", "Package fastapi", "Package httpx", "Package pydantic", "Package rich", "Package yaml", "Symbol pydantic:BaseModel", "Symbol fastapi:FastAPI", "Symbol pydantic:Field", "Symbol a:b", "Symbol rich:box", "Symbol a:c", "Symbol rich:print"]
        );
    }

    #[test]
    fn rust_paths_and_own_modules() {
        let code = "mod shell;\nuse shell::parse;\nuse std::{io::Read, fs};\nuse fs::File;\nuse tokio::{fs, sync::Mutex as Lock};\n";
        assert_eq!(read("a.rs", code), ["Package tokio", "Symbol tokio:Mutex", "Symbol tokio:fs", "Symbol tokio:sync"]);
    }

    #[test]
    fn only_uncommon_methods_urls_and_models() {
        let code = "items.map(x => x).toSpliced(1);\nfetch('https://api.stripe.com/v1/charges');\nconst u = 'http://localhost:3000';\nconst m = 'gpt-4o';\nprocess.env.OWN_NAME";
        assert_eq!(read("a.ts", code), ["Method toSpliced", "Url https://api.stripe.com/v1/charges", "Model gpt-4o"]);
    }

    #[test]
    fn versions_from_manifests_and_workflows() {
        assert_eq!(read("package.json", "{\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"next\": \"^15.0.0\"\n  }\n}"), ["Version next:^15.0.0"]);
        assert_eq!(read("Cargo.toml", "edition = \"2024\"\nserde = { version = \"1.0\", features = [] }\n"), ["Version serde:1.0"]);
        assert_eq!(read(".github/ci.yml", "      - uses: actions/checkout@v4\n"), ["Version actions/checkout:v4"]);
    }

    #[test]
    fn prose_makes_no_claims() {
        assert!(read("README.md", "see https://a.dev and import { x } from 'y'").is_empty());
    }
}
