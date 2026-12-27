//! The parts of written code that make a claim about the outside world: a
//! package exists, it exports a name, a URL answers, a version was released.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use agent_sessions::shell;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::comments::{Plain, Tags, read};
use crate::go::paths as go;
use crate::paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
/// `xmlns="`, `xmlns:soap="` or `xmlns: '`: a name that only looks like an address.
static NAMESPACE: LazyLock<Regex> = LazyLock::new(|| regex(r#"xmlns(?::[\w-]+)?["']?\]?\s*[=:]\s*\\?["'`]$"#));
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
static PYTHON_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)^[ \t]*(?:from[ \t]+([A-Za-z_][\w.]*)[ \t]+import[ \t]+(?:\(([^)]*)\)|((?:[^\n(;\\]|\\\r?\n)+))|import[ \t]+([^\n;]+))")
});
static GO_IMPORT: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?m)^\s*(?:import\s+)?(?:[\w.]+\s+)?"([\w-]+\.[\w.-]+/[\w./~-]+)"\s*;?\s*$"#));
static MANIFEST: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?m)^\s*"?(@?[\w./-]+)"?\s*(?::|=)\s*(?:\{[^}\n]*version\s*=\s*)?"([\^~>=<]{0,2}\d+(?:\.\d+){0,2}[\w.+-]*)""#)
});
static PINNED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)(?:uses:\s*([\w.-]+/[\w./-]+)@(v?[\w.]+)|^FROM\s+([\w./-]+):([\w.-]+)|^([\w.-]+)==([\w.]+)\s*$|^\s*([\w.-]+\.[\w./-]+)\s+(v\d[\w.+-]*))")
});
static FLAG: LazyLock<Regex> = LazyLock::new(|| regex(r"^--[a-z][a-z0-9-]{2,}"));
static TOOL: LazyLock<Regex> = LazyLock::new(|| regex(r"^[a-z][\w.+-]*$"));
// `- run: pnpm install` in a workflow, and `RUN pnpm install` in an image.
static KEY: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\s*(?:-\s+)*["']?([\w.-]+)["']?:(?:\s+(?:[|>][+-]?\s*$)?|$)"#));
static INSTRUCTION: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:HEALTHCHECK\s.*)?\b([A-Z]+)\s+"));
static ITEM: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:-\s+)?"));
/// A command inside another one, the innermost first.
static INNER: LazyLock<Regex> = LazyLock::new(|| regex(r"\$\(([^()]+)\)"));
static RECIPE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\t[@+-]*"));
static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[A-Za-z_$][\w$]*"));

const NODE: &[&str] = &[
    "assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram", "diagnostics_channel", "dns", "domain",
    "events", "fs", "http", "http2", "https", "inspector", "module", "net", "os", "path", "perf_hooks", "process", "punycode", "querystring",
    "readline", "repl", "stream", "string_decoder", "sys", "timers", "tls", "trace_events", "tty", "url", "util", "v8", "vm", "wasi",
    "worker_threads", "zlib",
];
// What comes with the compiler, and the words for the crate itself.
const RUST_OWN: &[&str] = &["std", "core", "alloc", "proc_macro", "test", "crate", "self", "super"];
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

/// The names that only what is installed can say something about, with their
/// lines: the paths into crates that Rust code writes without a `use`, whose
/// first word may also be something that this file cannot show, what Python code
/// takes from Python itself, and what Go code writes behind the name of a
/// package, which its imports tell elsewhere in the file.
pub fn inline(path: &str, code: &str) -> Vec<(Claim, usize)> {
    let line = |at: usize| code[..at].matches('\n').count() + 1;
    match language(path) {
        Some(Language::Rust) => {}
        // What is taken from Python itself.
        Some(Language::Python) => {
            let mut out = Vec::new();
            taken(&read(code, Language::Python, Tags::of(path)), &comes_with_python, &mut out);
            return out.into_iter().filter(|(claim, _)| claim.class == Class::Symbol).map(|(claim, at)| (claim, line(at))).collect();
        }
        Some(Language::Go) => {
            let own = go::library(code).into_iter().map(|(import, line)| (Claim::new(Class::Package, &import), line));
            return own.chain(go::names(path, code).into_iter().map(|(name, import, line)| (Claim::of(Class::Symbol, &name, &import), line))).collect();
        }
        _ => return Vec::new(),
    }
    let paths = paths::inline(&read(code, Language::Rust, Tags::of(path))).into_iter();
    paths.filter(|one| !RUST_OWN.contains(&one.path[0].as_str())).filter_map(|one| one.path.split_last().map(|(last, before)| (Claim::of(Class::Symbol, last, &before.join("::")), line(one.at)))).collect()
}

/// Claims, each with the place it stands at.
pub type Found = Vec<(Claim, usize)>;

pub fn found(path: &str, code: &str) -> Found {
    let mut out = Vec::new();
    let Some(language) = language(path) else { return out };
    // What a test works on is not there to be opened.
    let test = path.split(['/', '.', '_', '-']).any(|part| matches!(part, "test" | "tests" | "spec" | "specs" | "fixtures"));
    for hit in URL.find_iter(code) {
        let url = hit.as_str().trim_end_matches(['.', '/', ':']);
        let host = url.split('/').nth(2).unwrap_or_default();
        let made_up = ["localhost", "127.0.0.1", "0.0.0.0", "example.", "schema.org"].iter().any(|name| host.contains(name)) || (host == "www.w3.org" && !url.contains("/TR/") && !url.contains("/WAI/"));
        if !made_up && host.contains('.') && !test && !NAMESPACE.is_match(crate::links::before(code, hit.start())) {
            out.push((Claim::new(Class::Url, url), hit.start()));
        }
    }
    out.extend(MODEL.captures_iter(code).filter_map(|hit| hit.get(1)).map(|model| (Claim::new(Class::Model, model.as_str()), model.start())));
    if language == Language::Config {
        config(path, code, &mut out);
        return out;
    }
    // An import in a comment or in a text loads nothing.
    let plain = read(code, language, Tags::of(path));
    match language {
        Language::Script => script(&plain, &mut out),
        Language::Rust => rust(&plain, &mut out),
        Language::Python => python(&plain, &mut out),
        Language::Go => out.extend(imports(&GO_IMPORT, &plain).filter_map(|hit| hit.get(1)).map(|name| (Claim::new(Class::Package, name.as_str()), name.start()))),
        Language::Config => {}
    }
    let methods = METHOD.captures_iter(&plain.code).filter_map(|hit| hit.get(1));
    out.extend(methods.filter(|name| !COMMON.contains(&name.as_str())).map(|name| (Claim::new(Class::Method, name.as_str()), name.start())));
    out
}

/// The imports a pattern finds. The path of one is a text too, so what counts
/// is where it begins.
fn imports<'a>(pattern: &'static Regex, plain: &'a Plain) -> impl Iterator<Item = regex::Captures<'a>> {
    pattern.captures_iter(&plain.code).filter(|hit| hit.get(0).is_some_and(|all| !plain.quotes(all.end() - all.as_str().trim_start().len())))
}

fn script(plain: &Plain, out: &mut Found) {
    for hit in imports(&FROM, plain).chain(imports(&LOADED, plain)) {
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

fn rust(plain: &Plain, out: &mut Found) {
    // `mod x;` makes `use x::...` the project's own, and so does `use std::fs;`
    // for `use fs::File;`.
    let own = paths::own(plain);
    for one in paths::used(plain) {
        let Some((last, before)) = one.path.split_last() else { continue };
        let name = &one.path[0];
        if RUST_OWN.contains(&name.as_str()) || !name.starts_with(|char: char| char.is_ascii_lowercase() || char == '_') || own.contains(name) {
            continue;
        }
        if !out.iter().any(|(claim, at)| claim.class == Class::Package && *at == one.from) {
            out.push((Claim::new(Class::Package, name), one.from));
        }
        if !before.is_empty() {
            out.push((Claim::of(Class::Symbol, last, &before.join("::")), one.at));
        }
    }
}

/// Whether a module is a part of Python.
pub fn comes_with_python(name: &str) -> bool {
    PYTHON_OWN.contains(&name)
}

fn python(plain: &Plain, out: &mut Found) {
    taken(plain, &|name| !comes_with_python(name), out);
}

/// What Python code imports, from the modules that count.
fn taken(plain: &Plain, counts: &dyn Fn(&str) -> bool, out: &mut Found) {
    for hit in imports(&PYTHON_IMPORT, plain) {
        // `import a.b, c as d` names two packages.
        for (item, at) in hit.get(4).iter().flat_map(|list| items(list.as_str(), list.start())) {
            if let Some(name) = WORD.find(item).filter(|name| counts(name.as_str())) {
                out.push((Claim::new(Class::Package, name.as_str()), at + name.start()));
            }
        }
        let Some(name) = hit.get(1) else { continue };
        let Some(first) = name.as_str().split('.').next().filter(|first| counts(first)) else { continue };
        out.push((Claim::new(Class::Package, first), name.start()));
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
    scripts(path, code).iter().for_each(|(start, script)| flags(script, *start, out));
}

/// The parts of a file that a shell runs, each with its place. Within a part,
/// what is no command is blank.
fn scripts(path: &str, code: &str) -> Vec<(usize, String)> {
    const COMMANDS: [&str; 10] = ["run", "script", "before_script", "after_script", "command", "commands", "cmd", "RUN", "CMD", "ENTRYPOINT"];
    let name = path.rsplit('/').next().unwrap_or(path);
    let workflow = name.ends_with(".yml") || name.ends_with(".yaml");
    let opens = if workflow { Some(&*KEY) } else if name.starts_with("Dockerfile") { Some(&*INSTRUCTION) } else { None };
    let mut runs = name.ends_with(".sh");
    let mut out = vec![(0, String::new())];
    let mut at = 0;
    for line in code.split_inclusive('\n') {
        let mut from = 0;
        if let Some(hit) = opens.and_then(|opens| opens.captures(line)) {
            runs = COMMANDS.contains(&&hit[1]);
            from = hit[0].len();
            // A quote in the text before must not reach into a command.
            out.push((at, String::new()));
        } else if workflow {
            from = ITEM.find(line).map_or(0, |item| item.end());
        } else if name == "Makefile" {
            from = RECIPE.find(line).map_or(0, |start| start.end());
            runs = from > 0;
        }
        let from = if runs && !line.trim_start().starts_with('#') { from } else { line.trim_end_matches('\n').len() };
        if let Some((_, script)) = out.last_mut() {
            script.push_str(&" ".repeat(from.min(line.len())));
            script.push_str(&line[from..]);
        }
        at += line.len();
    }
    out.retain(|(_, script)| !script.trim().is_empty());
    out
}

/// The flags in a script, each with the command that takes it. What a script
/// prints or writes to a file is text.
fn flags(script: &str, start: usize, out: &mut Found) {
    let mut left = script.to_owned();
    while let Some(hit) = INNER.captures(&left) {
        let (all, inner) = (hit.get_match().range(), hit[1].to_owned());
        left.replace_range(all.start + 1..all.end, &"_".repeat(all.len() - 1));
        flags(&inner, start + all.start + 2, out);
    }
    let (commands, files) = shell::parse(&left);
    for text in files.iter().map(|file| file.body.as_str()).filter(|text| text.contains("--")) {
        left = left.replacen(text, &" ".repeat(text.len()), 1);
    }
    let mut from = 0;
    for command in commands {
        let tool = tool(&command.words).filter(|(_, name)| !matches!(*name, "echo" | "printf"));
        // What follows a bare `--` is for another program.
        let end = command.words.iter().position(|word| word == "--").unwrap_or(command.words.len());
        for (place, word) in command.words.iter().enumerate().filter(|(_, word)| word.contains("--")) {
            let flag = FLAG.find(word).map(|flag| flag.as_str());
            let needle = flag.unwrap_or(word);
            let Some(at) = left[from..].find(needle).map(|at| from + at) else { continue };
            from = at + needle.len();
            if let (Some((_, name)), Some(flag)) = (tool.filter(|(own, _)| (*own..end).contains(&place)), flag) {
                out.push((Claim::of(Class::Flag, flag, name), start + at));
            }
        }
    }
}

/// The program that a command runs and its place, behind the ones that only
/// start it. `None` for a script of the project and for what only the shell can tell.
fn tool(words: &[String]) -> Option<(usize, &str)> {
    const STARTERS: [&str; 9] = ["elif", "until", "exec", "env", "nohup", "xargs", "command", "sudo", "as_root"];
    let mut words = words.iter().map(String::as_str).enumerate();
    let (place, program) = loop {
        match words.next()? {
            // `sudo -u name` takes a word of its own.
            (_, "-u" | "-g") => drop(words.next()),
            (_, "timeout") => drop(words.find(|(_, word)| !word.starts_with('-'))),
            // `apk) apk add` in a `case` begins with its label.
            (_, word) if word.starts_with('-') || word.ends_with(')') || word.contains('=') || STARTERS.contains(&word) => {}
            found => break found,
        }
    };
    let name = if program.starts_with('/') { program.rsplit('/').next()? } else { program };
    TOOL.is_match(name).then_some((place, name))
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
    fn a_sample_in_a_text_imports_nothing() {
        let code = "import { Real } from 'real';\nconst a = `import { x } from \"sample\";`;\nconst b = 'import \"sample/one\"';\nconst c = \"const { y } = require('sample')\";\nconst d = /import z from \"sample\"/;\nconst e = () => /require('sample')/;\nfunction f() { return /import \"sample\"/; }\n";
        assert_eq!(read("guide.tsx", code), ["Package real", "Symbol real:Real"]);
        let code = "const page = `\n<script>\nimport { x } from \"sample\";\n${[1].map(() => `${await import(\"inner\")} import \"sample\"`)}\n${{ a: { b: require('deep') } }.a}\nimport 'sample';\n</script>`;\nexport { last } from 'last';\n";
        assert_eq!(read("page.mjs", code), ["Package deep", "Package inner", "Package last", "Symbol last:last"], "a placeholder holds real code");
        assert_eq!(read("a.rs", "use real::A;\nconst T: &str = r#\"\nuse sample::B;\n\"#;\n"), ["Package real", "Symbol real:A"]);
        assert_eq!(read("a.go", "import (\n\t\"github.com/a/real\"\n)\nvar s = `\nimport \"github.com/a/sample\"\n`\n"), ["Package github.com/a/real"]);
    }

    #[test]
    fn python_imports_end_with_their_line() {
        let code = "from fastapi import FastAPI\nfrom pydantic import BaseModel, Field  # why\nfrom rich.table import Table\nimport heapq, httpx as h, yaml\nfrom rich import (\n    box,\n    print as p,\n)\nfrom a import b, \\\n    c\n\"\"\"\nimport nothing\n\"\"\"\nfrom . import own\n";
        assert_eq!(
            read("a.py", code),
            ["Package a", "Package fastapi", "Package httpx", "Package pydantic", "Package rich", "Package yaml", "Symbol pydantic:BaseModel", "Symbol fastapi:FastAPI", "Symbol pydantic:Field", "Symbol rich.table:Table", "Symbol a:b", "Symbol rich:box", "Symbol a:c", "Symbol rich:print"]
        );
    }

    #[test]
    fn rust_paths_and_own_modules() {
        let code = "mod shell;\nuse shell::parse;\nuse std::{io::Read, fs};\nuse fs::File;\nuse proc_macro::TokenStream;\nuse tokio::{fs, sync::Mutex as Lock};\n";
        assert_eq!(read("a.rs", code), ["Package tokio", "Symbol tokio::sync:Mutex", "Symbol tokio:fs"]);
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
    fn a_flag_belongs_to_its_command() {
        let script = "#!/bin/sh\n# run brew --cask\nif systemctl --quiet is-active db; then sudo -u me apt --yes install x; fi\necho \"the installer offers brew --formula\nand --later\" --plain\ncat <<'EOF' > note.txt\nuse --locked here\nEOF\nDIR=$(brew --prefix) cargo build \\\n  --release --locked -- --nocapture\n./own.sh --mine; /usr/bin/git log --oneline=1 \"--stat\"\n";
        assert_eq!(read("up.sh", script), ["Flag cargo:--locked", "Flag git:--oneline", "Flag brew:--prefix", "Flag systemctl:--quiet", "Flag cargo:--release", "Flag git:--stat", "Flag apt:--yes"]);
        let mut lines: Vec<(String, usize)> = placed("up.sh", script).into_iter().map(|(claim, line)| (claim.text, line)).collect();
        lines.sort_by_key(|(_, line)| *line);
        assert_eq!(lines, [("--quiet", 3), ("--yes", 3), ("--prefix", 9), ("--release", 10), ("--locked", 10), ("--oneline", 11), ("--stat", 11)].map(|(flag, line)| (flag.to_owned(), line)));
        assert_eq!(read("up.sh", "case \"$tool\" in\n  apk) as_root apk add --no-cache \"$@\" ;;\nesac\n"), ["Flag apk:--no-cache"]);
        assert_eq!(read("up.sh", "timeout --foreground \"$T\" busctl call --user\ntimeout 5s own --dest x\nif s=$(timeout 6 sudo -n grd --system); then :; fi\n"), ["Flag own:--dest", "Flag grd:--system", "Flag busctl:--user"]);
        let flow = "name: Use the --force, it's fine\njobs:\n  a:\n    steps:\n      - run: pnpm install --frozen-lockfile\n      - name: don't --skip\n        run: |\n          cd web\n          tool make --fast\n    script:\n      - helm lint --strict\n    note: |\n      call it with --more\n";
        assert_eq!(read(".github/ci.yml", flow), ["Flag tool:--fast", "Flag pnpm:--frozen-lockfile", "Flag helm:--strict"]);
        let image = "FROM --platform=linux/arm64 node:22\nRUN --mount=type=cache npm ci --omit=dev && \\\n  tool --clean\nCOPY --from=build /a /a\nHEALTHCHECK --interval=5s CMD curl --fail localhost\n";
        assert_eq!(read("Dockerfile", image), ["Flag tool:--clean", "Flag curl:--fail", "Flag npm:--omit"]);
        assert_eq!(read("Makefile", "FLAGS = tool --all\nbuild: x\n\t@cargo build --release\n"), ["Flag cargo:--release"]);
        assert!(read("requirements.txt", "foo --hash=sha256:1\n").is_empty());
    }

    #[test]
    fn prose_makes_no_claims() {
        assert!(read("README.md", "see https://a.dev and import { x } from 'y'").is_empty());
    }
}
