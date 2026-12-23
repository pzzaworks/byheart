//! The parts of written code that make a claim about the outside world: a
//! package exists, it exports a name, a URL answers, a version was released.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Package,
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
    /// The import path of a symbol, or the package of a version.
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
    if name.contains("lock") {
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
static SCRIPT_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?s)\bimport\s+(?:type\s+)?([\w*$\s{},]*?)\s*from\s*["']([^"']+)["']|\bimport\s*\(?\s*["']([^"']+)["']|\brequire\(\s*["']([^"']+)["']"#)
});
static RUST_USE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+(?:::)?([a-z_]\w*)((?:::[^;]*)?);"));
static PYTHON_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)^\s*(?:from\s+([A-Za-z_]\w*)[\w.]*\s+import\s+\(?([\w\s,*]+)|import\s+([A-Za-z_]\w*))")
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
    "assert", "buffer", "child_process", "crypto", "events", "fs", "http", "https", "module", "net", "os", "path", "process", "readline", "stream",
    "timers", "tls", "tty", "url", "util", "v8", "vm", "worker_threads", "zlib",
];
const RUST_OWN: &[&str] = &["std", "core", "alloc", "crate", "self", "super"];
const PYTHON_OWN: &[&str] = &[
    "abc", "argparse", "ast", "asyncio", "base64", "collections", "contextlib", "copy", "csv", "dataclasses", "datetime", "decimal", "enum",
    "functools", "glob", "hashlib", "hmac", "html", "http", "importlib", "inspect", "io", "itertools", "json", "logging", "math", "operator", "os",
    "pathlib", "pickle", "platform", "queue", "random", "re", "secrets", "shlex", "shutil", "signal", "socket", "sqlite3", "ssl", "statistics",
    "string", "struct", "subprocess", "sys", "tempfile", "textwrap", "threading", "time", "tomllib", "traceback", "types", "typing", "unittest",
    "urllib", "uuid", "warnings", "weakref", "xml", "zipfile", "zoneinfo", "__future__",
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
    let mut out = BTreeSet::new();
    let Some(language) = language(path) else { return out };
    for hit in URL.find_iter(code) {
        let url = hit.as_str().trim_end_matches(['.', '/', ':']);
        let host = url.split('/').nth(2).unwrap_or_default();
        let made_up = ["localhost", "127.0.0.1", "0.0.0.0", "example.", "www.w3.org", "schema.org"].iter().any(|name| host.contains(name));
        if !made_up && host.contains('.') {
            out.insert(Claim::new(Class::Url, url));
        }
    }
    out.extend(MODEL.captures_iter(code).map(|hit| Claim::new(Class::Model, &hit[1])));
    match language {
        Language::Script => script(code, &mut out),
        Language::Rust => rust(code, &mut out),
        Language::Python => python(code, &mut out),
        Language::Go => out.extend(GO_IMPORT.captures_iter(code).map(|hit| Claim::new(Class::Package, &hit[1]))),
        Language::Config => config(path, code, &mut out),
    }
    if language != Language::Config {
        let methods = METHOD.captures_iter(code).map(|hit| hit.get(1).expect("the method").as_str());
        out.extend(methods.filter(|name| !COMMON.contains(name)).map(|name| Claim::new(Class::Method, name)));
    }
    out
}

fn script(code: &str, out: &mut BTreeSet<Claim>) {
    for hit in SCRIPT_IMPORT.captures_iter(code) {
        let Some(specifier) = (2..=4).find_map(|at| hit.get(at)).map(|found| found.as_str()) else { continue };
        let Some(name) = package(specifier) else { continue };
        out.insert(Claim::new(Class::Package, name));
        let Some((_, names)) = hit.get(1).and_then(|names| names.as_str().split_once('{')) else { continue };
        for item in names.trim_end().trim_end_matches('}').split(',') {
            let item = item.trim().trim_start_matches("type ");
            if let Some(symbol) = WORD.find(item) {
                out.insert(Claim::of(Class::Symbol, symbol.as_str(), specifier));
            }
        }
    }
}

fn rust(code: &str, out: &mut BTreeSet<Claim>) {
    // `mod x;` makes `use x::...` the project's own.
    let own: Vec<&str> = code.lines().filter_map(|line| line.trim().trim_start_matches("pub ").strip_prefix("mod ")).map(|name| name.trim_end_matches([';', '{', ' '])).collect();
    for hit in RUST_USE.captures_iter(code) {
        let name = hit.get(1).expect("the crate").as_str();
        if RUST_OWN.contains(&name) || own.contains(&name) {
            continue;
        }
        out.insert(Claim::new(Class::Package, name));
        let path = hit.get(2).map_or("", |path| path.as_str());
        let mut skip = false;
        for word in WORD.find_iter(path) {
            // `x as y`: y is the project's own word.
            if word.as_str() == "as" || skip {
                skip = word.as_str() == "as";
                continue;
            }
            if word.as_str() != "self" {
                out.insert(Claim::of(Class::Symbol, word.as_str(), name));
            }
        }
    }
}

fn python(code: &str, out: &mut BTreeSet<Claim>) {
    for hit in PYTHON_IMPORT.captures_iter(code) {
        let Some(name) = hit.get(1).or_else(|| hit.get(3)).map(|name| name.as_str()).filter(|name| !PYTHON_OWN.contains(name)) else { continue };
        out.insert(Claim::new(Class::Package, name));
        for item in hit.get(2).map_or("", |names| names.as_str()).split(',') {
            if let Some(symbol) = WORD.find(item) {
                out.insert(Claim::of(Class::Symbol, symbol.as_str(), name));
            }
        }
    }
}

fn config(path: &str, code: &str, out: &mut BTreeSet<Claim>) {
    const NOT_PACKAGES: &[&str] = &["version", "edition", "rust-version", "resolver", "node", "npm", "pnpm", "target", "lib", "python", "lockfileVersion", "opt-level"];
    if path.ends_with("package.json") || path.ends_with(".toml") {
        for hit in MANIFEST.captures_iter(code) {
            if !NOT_PACKAGES.contains(&&hit[1]) {
                out.insert(Claim::of(Class::Version, &hit[2], &hit[1]));
            }
        }
    }
    for hit in PINNED.captures_iter(code) {
        let groups: Vec<&str> = hit.iter().skip(1).flatten().map(|group| group.as_str()).collect();
        if let [name, version] = groups[..] {
            out.insert(Claim::of(Class::Version, version, name));
        }
    }
    if path.ends_with(".json") || path.ends_with(".toml") {
        return;
    }
    let commands: String = code.lines().filter(|line| !line.trim_start().starts_with('#')).flat_map(|line| [line, "\n"]).collect();
    for hit in FLAG.captures_iter(&commands) {
        out.insert(Claim::of(Class::Flag, &hit[2], &hit[1]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, code: &str) -> Vec<String> {
        let show = |claim: &Claim| format!("{:?} {}{}", claim.class, claim.of.as_ref().map(|of| format!("{of}:")).unwrap_or_default(), claim.text);
        claims(path, code).iter().map(show).collect()
    }

    #[test]
    fn script_imports_name_packages_and_symbols() {
        let code = "import React, {\n  useState,\n  type FC as F,\n} from 'react';\nimport { x } from './own';\nimport fs from 'node:fs';\nconst z = await import('@scope/pkg/deep');\n";
        assert_eq!(found("a.tsx", code), ["Package @scope/pkg", "Package react", "Symbol react:FC", "Symbol react:useState"]);
    }

    #[test]
    fn rust_paths_and_own_modules() {
        let code = "mod shell;\nuse shell::parse;\nuse std::io::Read;\nuse tokio::{fs, sync::Mutex as Lock};\n";
        assert_eq!(found("a.rs", code), ["Package tokio", "Symbol tokio:Mutex", "Symbol tokio:fs", "Symbol tokio:sync"]);
    }

    #[test]
    fn only_uncommon_methods_urls_and_models() {
        let code = "items.map(x => x).toSpliced(1);\nfetch('https://api.stripe.com/v1/charges');\nconst u = 'http://localhost:3000';\nconst m = 'gpt-4o';\nprocess.env.OWN_NAME";
        assert_eq!(found("a.ts", code), ["Method toSpliced", "Url https://api.stripe.com/v1/charges", "Model gpt-4o"]);
    }

    #[test]
    fn versions_from_manifests_and_workflows() {
        assert_eq!(found("package.json", "{\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"next\": \"^15.0.0\"\n  }\n}"), ["Version next:^15.0.0"]);
        assert_eq!(found("Cargo.toml", "edition = \"2024\"\nserde = { version = \"1.0\", features = [] }\n"), ["Version serde:1.0"]);
        assert_eq!(found(".github/ci.yml", "      - uses: actions/checkout@v4\n"), ["Version actions/checkout:v4"]);
    }

    #[test]
    fn prose_makes_no_claims() {
        assert!(found("README.md", "see https://a.dev and import { x } from 'y'").is_empty());
    }
}
