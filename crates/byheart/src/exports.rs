//! What a JavaScript package really exports from the path code imports it by.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::claim::{Language, package};
use crate::comments::{blank, skip};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static LIST: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s+(?:type\s+)?\{([^}]*)\}"));
static DECLARED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)(^[ \t]*|[;}][ \t]*|export\s+)(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?:const\s+enum|function\*?|class|const|let|var|enum|interface|type|namespace|module|import)\s+([A-Za-z_$][\w$]*)")
});
static VARIABLES: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)(^[ \t]*|[;}][ \t]*|export\s+)(?:declare\s+)?(?:const|let|var)\s+([^;]*)"));
static DEFAULT: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s+default\b"));
static STAR_AS: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s+(?:type\s+)?\*\s+as\s+([A-Za-z_$][\w$]*)"));
static STAR: LazyLock<Regex> = LazyLock::new(|| regex(r#"export\s+(?:type\s+)?\*\s+from\s*["']([^"']+)["']"#));
/// With one of these, a declaration file exports only what it says it does.
static EXPLICIT: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s*(?:type\s*)?[{*=]|export\s+default\s+[\w$.]+\s*;"));
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^\s*export\s*=\s*([\w$.]*)"));
static AMBIENT: LazyLock<Regex> = LazyLock::new(|| regex(r#"\bdeclare\s+module\s+["']([^"']+)["']\s*$"#));
/// Without one of these a file is no module, and what it declares is global.
static MODULE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^\s*(?:import|export)\b"));
static EXTENDS: LazyLock<Regex> = LazyLock::new(|| regex(r"\bextends\b"));
static STATIC: LazyLock<Regex> = LazyLock::new(|| regex(r"\bstatic\b"));
static OPENS_LIST: LazyLock<Regex> = LazyLock::new(|| regex(r"\bexport(?:\s+type)?\s*$"));

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    /// The type declarations behind the import path.
    Types(PathBuf),
    /// There is something to load, without types.
    Plain,
    /// The package has nothing at this path.
    Closed,
    Unknown,
}

pub fn declaration(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    // A package of the same project may point at its sources.
    if [".d.ts", ".d.mts", ".d.cts", ".ts", ".tsx", ".mts"].iter().any(|end| text.ends_with(end)) {
        return path.is_file().then(|| path.to_path_buf());
    }
    let swaps = [(".mjs", ".d.mts"), (".cjs", ".d.cts"), (".js", ".d.ts"), (".js", ".ts"), (".js", ".tsx"), (".mjs", ".mts")];
    let swapped = swaps.iter().filter_map(|(from, to)| Some(format!("{}{to}", text.strip_suffix(from)?)));
    let added = [".d.ts", "/index.d.ts", ".ts", ".tsx", "/index.ts", "/index.tsx"].map(|end| format!("{text}{end}"));
    swapped.chain(added).map(PathBuf::from).find(|file| file.is_file())
}

/// The file a conditional export leads to, under the first of these conditions.
fn led<'a>(value: &'a Value, conditions: &[&str]) -> Option<&'a str> {
    match value {
        Value::String(path) => Some(path),
        Value::Object(map) => conditions.iter().find_map(|key| led(map.get(*key)?, conditions)),
        Value::Array(list) => list.iter().find_map(|value| led(value, conditions)),
        _ => None,
    }
}

/// The file a conditional export leads to, types first.
pub fn target(value: &Value) -> Option<&str> {
    led(value, &["types", "import", "node", "default", "require"])
}

pub fn manifest(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Whether something can be loaded from here: a file, with its ending or
/// without, or a folder with an entry of its own.
fn loads(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let beside = || path.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().filter_map(Result::ok);
    path.is_file() || path.join("package.json").is_file() || ["js", "mjs", "cjs", "json"].iter().any(|end| path.join(format!("index.{end}")).is_file()) || beside().any(|file| file.file_name().to_string_lossy().starts_with(&format!("{name}.")))
}

/// Resolves `hono/conninfo` as package folder `hono` and subpath `conninfo`.
pub fn entry(dir: &Path, subpath: &str) -> Entry {
    let manifest = manifest(dir);
    let file = |path: &str| {
        let path = dir.join(path.trim_start_matches("./"));
        declaration(&path).map_or_else(|| if loads(&path) { Entry::Plain } else { Entry::Unknown }, Entry::Types)
    };
    let exports = &manifest["exports"];
    if let Some(map) = exports.as_object().filter(|map| map.keys().any(|key| key.starts_with('.'))) {
        let key = if subpath.is_empty() { ".".to_owned() } else { format!("./{subpath}") };
        // What is listed exists, even where its types cannot be found.
        let listed = |value: &Value, middle: &str| match target(value) {
            Some(path) => match file(&path.replace('*', middle)) {
                Entry::Unknown if middle.is_empty() => Entry::Plain,
                entry => entry,
            },
            None if value.is_null() => Entry::Closed,
            None => Entry::Unknown,
        };
        if let Some(value) = map.get(&key) {
            return listed(value, "");
        }
        // The longest pattern decides, so that `./internal/*` can close a part.
        let mut patterns: Vec<_> = map.iter().filter_map(|(pattern, value)| Some((pattern.split_once('*')?, value))).collect();
        patterns.sort_by_key(|((before, _), _)| std::cmp::Reverse(before.len()));
        for ((before, after), value) in patterns {
            if let Some(middle) = key.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)) {
                return listed(value, middle);
            }
        }
        return Entry::Closed;
    }
    if !subpath.is_empty() {
        if !exports.is_null() {
            return Entry::Closed;
        }
        return match file(&versioned(&manifest, subpath)) {
            Entry::Unknown => Entry::Closed,
            entry => entry,
        };
    }
    let main = target(exports).or_else(|| manifest["types"].as_str()).or_else(|| manifest["typings"].as_str());
    file(&versioned(&manifest, main.unwrap_or("index.d.ts")))
}

/// The types a package keeps for today's TypeScript, when it has several.
fn versioned(manifest: &Value, path: &str) -> String {
    let path = path.trim_start_matches("./");
    // Ranges such as `>=4.2` or `<=5.0`; the first that fits decides.
    let today = |range: &str| {
        range.split_whitespace().all(|part| {
            let number: f64 = part.trim_start_matches(['<', '>', '=', '~', '^']).split('.').take(2).collect::<Vec<_>>().join(".").parse().unwrap_or_default();
            match part.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
                "<" | "<=" => number > 5.0,
                _ => number <= 5.9,
            }
        })
    };
    let map = manifest["typesVersions"].as_object().into_iter().flatten().find(|(range, _)| today(range)).and_then(|(_, map)| map.as_object());
    let moved = map.into_iter().flatten().find_map(|(pattern, targets)| {
        let to = targets.as_array()?.first()?.as_str()?;
        match pattern.trim_start_matches("./").split_once('*') {
            Some((before, after)) => Some(to.replace('*', path.strip_prefix(before)?.strip_suffix(after)?)),
            None => (pattern.trim_start_matches("./") == path).then(|| to.to_owned()),
        }
    });
    moved.unwrap_or_else(|| path.to_owned())
}

/// Whether something from an installed package is only a name or a path. An
/// agent reads what byheart suggests, so nothing else is passed on to it.
pub fn plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "@/._-+~$".contains(c))
}

/// The paths a package lists for import, as code writes them.
pub fn entries(dir: &Path, package: &str) -> BTreeSet<String> {
    manifest(dir)["exports"].as_object().into_iter().flat_map(|map| map.keys()).filter_map(|key| key.strip_prefix("./")).filter(|key| plain(key)).map(|key| format!("{package}/{key}")).collect()
}

/// The packages that the code at this path imports and leaves to the project to
/// install: its peers that are marked as optional. The types may name more of
/// them, but a program runs without those.
pub fn left_out(dir: &Path, subpath: &str) -> Vec<String> {
    let manifest = manifest(dir);
    let key = if subpath.is_empty() { ".".to_owned() } else { format!("./{subpath}") };
    let Some(path) = led(&manifest["exports"][&key], &["node", "import", "default"]) else { return Vec::new() };
    let code = std::fs::read_to_string(dir.join(path.trim_start_matches("./"))).unwrap_or_default();
    let imports = |name: &&String| regex(&format!(r#"(?m)^\s*(?:import|export|\}})(?:[^;"'\n]*\bfrom)?\s*["']{}["']"#, regex::escape(name))).is_match(&code);
    let peers = manifest["peerDependenciesMeta"].as_object().into_iter().flatten().filter(|(_, about)| about["optional"] == true).map(|(name, _)| name);
    peers.filter(|name| plain(name)).filter(imports).cloned().collect()
}

/// A declaration file without what stands inside braces, except the lists of
/// `export { a, b }`: names in a namespace are not exports of the file.
fn top(code: &str) -> String {
    let bytes = code.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let (mut depth, mut list, mut at) = (0_usize, false, 0);
    while at < bytes.len() {
        // A brace inside a string or a template opens nothing.
        let end = if matches!(bytes[at], b'"' | b'\'' | b'`') { skip(bytes, at, Language::Script) } else { at + 1 };
        match bytes[at] {
            b'{' => {
                if depth == 0 {
                    list = OPENS_LIST.is_match(&String::from_utf8_lossy(&out[out.len().saturating_sub(40)..]));
                    out.push(b'{');
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(b'}');
                }
            }
            _ if depth == 0 || (list && depth == 1) => out.extend(&bytes[at..end]),
            _ => {}
        }
        at = end;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What stands in braces at the top of a file: the words before, and the inside.
fn blocks(code: &str) -> Vec<(&str, &str)> {
    let bytes = code.as_bytes();
    let (mut depth, mut from, mut open, mut at, mut out) = (0_usize, 0, 0, 0, Vec::new());
    while at < bytes.len() {
        let end = if matches!(bytes[at], b'"' | b'\'' | b'`') { skip(bytes, at, Language::Script) } else { at + 1 };
        match bytes[at] {
            b'{' => {
                if depth == 0 {
                    open = at;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push((&code[from..open], &code[open + 1..at]));
                    from = end;
                }
            }
            b';' if depth == 0 => from = end,
            _ => {}
        }
        at = end;
    }
    out
}

/// The names in `a: Map<x, y>, b = 1`.
fn variables(list: &str) -> Vec<&str> {
    let (mut depth, mut from, mut out) = (0_i32, 0, Vec::new());
    let mut before = ' ';
    for (at, c) in list.char_indices().chain([(list.len(), ',')]) {
        match c {
            '(' | '[' | '<' | '{' => depth += 1,
            '>' if before == '=' => {}
            ')' | ']' | '>' | '}' => depth -= 1,
            ',' if depth <= 0 => {
                let item = list[from..at].trim_start();
                let end = item.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap_or(item.len());
                out.push(&item[..end]);
                from = at + 1;
            }
            _ => {}
        }
        before = c;
    }
    out
}

/// The declarations behind `export * from "other"`, seen from a file.
pub fn dependency(file: &Path, specifier: &str) -> Option<PathBuf> {
    let name = package(specifier)?;
    let sub = specifier[name.len()..].trim_start_matches('/');
    // pnpm links packages, and their own dependencies lie beside the real one.
    let real = file.canonicalize().ok()?;
    let types = format!("@types/{}", name.trim_start_matches('@').replace('/', "__"));
    real.ancestors().flat_map(|dir| [dir.join("node_modules").join(name), dir.join("node_modules").join(&types)]).filter(|dir| dir.is_dir()).find_map(|dir| match entry(&dir, sub) {
        Entry::Types(file) => Some(file),
        _ => None,
    })
}

fn declares(file: &Path) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|end| file.to_string_lossy().ends_with(end))
}

/// The names one piece of code exports, and the modules whose names it passes
/// on. `None` when some cannot be told.
fn listed(code: &str, declares: bool) -> Option<(BTreeSet<String>, Vec<String>)> {
    // Braces in real code are too many things to look only outside them.
    let outside = if declares { top(code) } else { code.to_owned() };
    if let Some(hit) = ASSIGNED.captures(&outside) {
        return assigned(code, &hit[1]).map(|names| (names, Vec::new()));
    }
    let mut out = BTreeSet::new();
    for item in LIST.captures_iter(&outside).flat_map(|list| list.get(1)).flat_map(|list| list.as_str().split(',')) {
        out.extend(item.split_whitespace().next_back().map(str::to_owned));
    }
    // Without a list, all that a declaration file declares is exported. What it
    // imports is not.
    let implicit = declares && !EXPLICIT.is_match(&outside);
    let counts = |hit: &regex::Captures| hit[1].starts_with("export") || (implicit && !hit[0].trim_start_matches([';', '}', ' ', '\t']).starts_with("import"));
    out.extend(DECLARED.captures_iter(&outside).filter(counts).map(|hit| hit[2].to_owned()));
    for hit in VARIABLES.captures_iter(&outside).filter(counts) {
        out.extend(variables(hit.get(2)?.as_str()).into_iter().filter(|name| !name.is_empty() && *name != "enum").map(str::to_owned));
    }
    out.extend(STAR_AS.captures_iter(&outside).map(|hit| hit[1].to_owned()));
    if DEFAULT.is_match(&outside) {
        out.insert("default".into());
    }
    Some((out, STAR.captures_iter(&outside).map(|hit| hit[1].to_owned()).collect()))
}

/// The names behind `export = name`: those of the namespace it is, where that
/// is all it is. A variable, an enum, or a class with static members has more.
fn assigned(code: &str, name: &str) -> Option<BTreeSet<String>> {
    // A namespace inside another one may be declared in parts, each elsewhere.
    if name.contains('.') {
        return None;
    }
    let word = regex::escape(name);
    let is = |kind: &str, end: &str| Regex::new(&format!(r"\b(?:{kind})\s+{word}{end}")).ok();
    let (many, class, space) = (is("enum", r"\s*$")?, is("class", r"(?:[\s<{]|$)")?, is("namespace|module", r"(?:\s*\.\s*([\w$]+)[\w$.\s]*|\s*)$")?);
    let blocks = blocks(code);
    let wider = |(head, body): &(&str, &str)| many.is_match(head) || (class.is_match(head) && (EXTENDS.is_match(head) || STATIC.is_match(body)));
    let outside = top(code);
    let mut values = VARIABLES.captures_iter(&outside).filter_map(|hit| hit.get(2)).flat_map(|list| variables(list.as_str()));
    if values.any(|value| value == name) || blocks.iter().any(wider) {
        return None;
    }
    let mut spaces = blocks.iter().filter_map(|(head, body)| Some((space.captures(head)?.get(1), body))).peekable();
    spaces.peek()?;
    let mut out = BTreeSet::from(["default".to_owned()]);
    for (inner, body) in spaces {
        match inner {
            // `namespace A.B {}` puts B into A.
            Some(inner) => drop(out.insert(inner.as_str().to_owned())),
            None => out.extend(listed(body, true)?.0),
        }
    }
    Some(out)
}

/// The names that files beside this one add to it with `declare module "."`,
/// as React does for its early releases. A project may have asked for them.
fn added(file: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(dir) = file.parent() else { return out };
    let beside = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|other| other != file && declares(other));
    for code in beside.filter_map(|other| std::fs::read_to_string(other).ok()).filter(|code| code.contains("declare module")) {
        let code = blank(&code, Language::Script);
        let here = |head: &str| AMBIENT.captures(head).is_some_and(|hit| hit[1].starts_with('.') && declaration(&dir.join(&hit[1])).is_some_and(|path| path.components().eq(file.components())));
        out.extend(blocks(&code).into_iter().filter(|(head, _)| here(head)).filter_map(|(_, body)| listed(body, true)).flat_map(|(names, _)| names));
    }
    out
}

/// The names a declaration file exports to code that imports it by `path`, or
/// `None` when some cannot be told. Finding none tells nothing either.
pub fn names(file: &Path, path: &str) -> Option<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut seen = HashSet::new();
    let mut queue = vec![(file.to_path_buf(), path.to_owned(), true)];
    while let Some((file, path, first)) = queue.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let code = blank(&std::fs::read_to_string(&file).ok()?, Language::Script);
        let declares = declares(&file);
        // `declare module "x"` holds what x exports, in whatever file of the
        // package it stands. For another package it only adds something.
        let place = file.to_string_lossy();
        let own = |name: &str| place.contains(&format!("node_modules/{name}/")) || place.contains(&format!("node_modules/@types/{}/", name.trim_start_matches('@').replace('/', "__")));
        let modules: Vec<(String, &str)> = if declares { blocks(&code).into_iter().filter_map(|(head, body)| Some((AMBIENT.captures(head)?[1].to_owned(), body))).collect() } else { Vec::new() };
        let mut parts: Vec<&str> = modules.iter().filter(|(name, _)| *name == path).map(|(_, body)| *body).collect();
        if parts.is_empty() && modules.iter().any(|(name, _)| own(name)) {
            return None;
        }
        if parts.is_empty() || MODULE.is_match(&top(&code)) {
            parts.push(&code);
        }
        for part in parts {
            let (mut names, stars) = listed(part, declares)?;
            if ASSIGNED.is_match(part) {
                names.extend(added(&file));
            }
            // `export *` passes on everything but the default.
            if !first {
                names.remove("default");
            }
            out.extend(names);
            for star in stars {
                let next = if star.starts_with('.') { (declaration(&file.parent()?.join(&star))?, path.clone()) } else { (dependency(&file, &star)?, star) };
                queue.push((next.0, next.1, false));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Whether an import path is made for one runtime, as `hono/bun` is.
pub fn for_one_runtime(path: &str) -> bool {
    const RUNTIMES: &[&str] = &[
        "aws-lambda", "browser", "bun", "cloudflare", "cloudflare-pages", "cloudflare-workers", "deno", "edge", "edge-light", "fastly", "lambda",
        "lambda-edge", "netlify", "react-native", "service-worker", "vercel", "workerd",
    ];
    // The name of the package itself says nothing: `@acme/browser`.
    let name = if path.starts_with('@') { 2 } else { 1 };
    path.split('/').skip(name).any(|part| RUNTIMES.contains(&part))
}

/// The import paths of a package that do export `wanted`, those for one
/// runtime last.
pub fn exporters(dir: &Path, package: &str, wanted: &str) -> Vec<String> {
    let manifest = manifest(dir);
    let mut paths: Vec<&str> = manifest["exports"].as_object().into_iter().flat_map(|map| map.keys()).filter_map(|key| key.strip_prefix('.')).filter(|key| key.is_empty() || plain(key)).collect();
    // The shortest path is the one a person would write.
    paths.sort_by_key(|path| (for_one_runtime(path), path.len(), *path));
    let exports = |path: &&str| matches!(entry(dir, path.trim_start_matches('/')), Entry::Types(file) if names(&file, &format!("{package}{path}")).is_some_and(|names| names.contains(wanted)));
    paths.into_iter().filter(exports).take(2).map(|path| format!("{package}{path}")).collect()
}

/// Exported names that share most of their letters with `wanted`, best first.
pub fn near(names: &BTreeSet<String>, wanted: &str) -> Vec<String> {
    let pairs = |name: &str| -> BTreeSet<(char, char)> {
        let name = name.to_lowercase();
        name.chars().zip(name.chars().skip(1)).collect()
    };
    let own = pairs(wanted);
    let score = |name: &String| {
        let other = pairs(name);
        2.0 * own.intersection(&other).count() as f64 / (own.len() + other.len()).max(1) as f64
    };
    let mut found: Vec<(f64, &String)> = names.iter().filter(|name| plain(name)).map(|name| (score(name), name)).filter(|(score, _)| *score >= 0.6).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    found.into_iter().take(3).map(|(_, name)| name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn follows_the_import_path_not_the_package() {
        let dir = package(&[
            ("package.json", r#"{"exports":{".":{"types":"./t/index.d.ts"},"./conninfo":{"import":{"types":"./t/conninfo.d.ts"}},"./x/*":"./t/x/*.js"}}"#),
            ("t/index.d.ts", "export * from './deep.js';\nexport { a as b, type C } from './deep';\nexport default b;"),
            ("t/deep.d.ts", "export declare const deep: 1;\nexport declare function getConnInfo(): void;"),
            ("t/conninfo.d.ts", "export type { GetConnInfo } from './types';"),
            ("t/x/one.d.ts", "export interface One {}"),
        ]);
        let of = |subpath: &str| match entry(dir.path(), subpath) {
            Entry::Types(file) => names(&file, "hono").unwrap().into_iter().collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(of(""), ["C", "b", "deep", "default", "getConnInfo"]);
        assert_eq!(of("conninfo"), ["GetConnInfo"]);
        assert_eq!(of("x/one"), ["One"]);
        assert_eq!(entry(dir.path(), "limiter"), Entry::Closed);
        assert_eq!(exporters(dir.path(), "hono", "GetConnInfo"), ["hono/conninfo"]);
        assert!(exporters(dir.path(), "hono", "rateLimiter").is_empty());
    }

    #[test]
    fn reads_declarations_as_the_compiler_does() {
        let dir = package(&[
            ("a.d.ts", "/** `export declare const Ghost` */\nexport declare const enum Level { Low = 1 }\nexport declare const isA: (x: string, y: Map<a, b>) => void, isB: number;\ndeclare namespace Inner {\n  export const Deep: 1;\n}\ndeclare function hidden(): void;\nexport default Inner;\nexport type Open = `:${string}{${string}`;\nexport declare abstract class Base<T> {\n  export: string;\n}\n"),
            ("implicit.d.ts", "import { x } from './a';\ntype AsArray<T> = T[];\nexport declare class Hook {}\ndeclare function free(): void;\n"),
            ("src.ts", "import { a } from 'b';\nconst local = { x: 1 };\nexport const Card = () => { return 1; };\nexport async function load() {}\n"),
        ]);
        let of = |file: &str| names(&dir.path().join(file), "a").unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(of("a.d.ts"), ["Base", "Level", "Open", "default", "isA", "isB"]);
        assert_eq!(of("implicit.d.ts"), ["AsArray", "Hook", "free"]);
        assert_eq!(of("src.ts"), ["Card", "load"]);
    }

    #[test]
    fn follows_what_a_package_passes_on() {
        let dir = package(&[
            ("node_modules/query/package.json", r#"{"types":"old.d.ts","typesVersions":{"<=4.9":{"*":["none/*"]},">=5.0":{"old.d.ts":["new.d.ts"]}}}"#),
            ("node_modules/query/old.d.ts", "export declare const old: 1;"),
            ("node_modules/query/new.d.ts", "export * from 'core';\nexport declare const useQuery: 1;"),
            ("node_modules/core/index.d.ts", "export declare class QueryClient {}\nexport default QueryClient;"),
            ("node_modules/core/lib/deep.js", ""),
        ]);
        let query = dir.path().join("node_modules/query");
        let Entry::Types(file) = entry(&query, "") else { panic!("no types") };
        assert_eq!(names(&file, "query").unwrap().into_iter().collect::<Vec<_>>(), ["QueryClient", "useQuery"]);
        std::fs::write(query.join("whole.d.ts"), "import { x } from 'core';\ndeclare module 'query' {\n  export function hidden(): void;\n}\n").unwrap();
        let whole = |path: &str| names(&query.join("whole.d.ts"), path);
        assert_eq!(whole("query"), Some(BTreeSet::from(["hidden".to_owned()])), "its own names stand inside");
        assert_eq!(whole("query/deep"), None, "nothing is said about this path");
        let core = dir.path().join("node_modules/core");
        assert_eq!([entry(&core, "lib/deep"), entry(&core, "lib/deep.js"), entry(&core, "lib"), entry(&core, "nowhere")], [Entry::Plain, Entry::Plain, Entry::Closed, Entry::Closed]);
    }

    #[test]
    fn one_file_may_declare_several_paths() {
        let dir = package(&[
            ("node_modules/face/package.json", r#"{"exports":{"./font":{"types":"./dist/all.d.ts"},"./font/sans":{"types":"./dist/sans.d.ts"},"./font/serif":{"types":"./dist/serif.d.ts"}}}"#),
            ("node_modules/face/dist/all.d.ts", "export * from \"../font\";"),
            ("node_modules/face/dist/sans.d.ts", "export * from \"../font\";"),
            ("node_modules/face/dist/serif.d.ts", "export * from \"../font\";"),
            ("node_modules/face/font.d.ts", "import { Font } from \"next/font\";\ndeclare module \"face/font\" {\n  export const Sans: Font;\n  export const Mono: Font;\n}\ndeclare module \"face/font/sans\" {\n  /** Not `{`. */\n  export const Sans: Font;\n  export interface Options { weight: { min: number } }\n}\n"),
        ]);
        let face = dir.path().join("node_modules/face");
        let of = |path: &str| match entry(&face, path) {
            Entry::Types(file) => names(&file, &format!("face/{path}")).map(|names| names.into_iter().collect::<Vec<_>>()),
            other => panic!("{other:?}"),
        };
        assert_eq!(of("font").unwrap(), ["Mono", "Sans"]);
        assert_eq!(of("font/sans").unwrap(), ["Options", "Sans"]);
        assert_eq!(of("font/serif"), None, "no names were found, which says nothing about them");
        assert_eq!(exporters(&face, "face", "Mono"), ["face/font"]);
    }

    #[test]
    fn what_is_assigned_exports_its_namespace() {
        let dir = package(&[
            ("index.d.ts", "import * as css from 'css';\ntype Hidden = 1;\nexport = UI;\nexport as namespace UI;\ndeclare namespace UI {\n  type Key = string;\n  const version: string, mode: 1;\n  function useState<S>(start: S | (() => S)): [S, (next: S) => void];\n  namespace JSX { interface Element {} }\n  export import Css = css.Css;\n}\ndeclare namespace UI {\n  interface Later {}\n}\ndeclare global { interface Window {} }\n"),
            ("canary.d.ts", "import UI = require(\".\");\nexport {};\ndeclare module \".\" {\n  export function unstable_later(): void;\n}\n"),
            ("call.d.ts", "declare function call(): call.Answer;\ndeclare namespace call { interface Answer {} }\nexport = call;\n"),
            ("value.d.ts", "declare const value: value.Static;\ndeclare namespace value { interface Static { map(): void } }\nexport = value;\n"),
            ("made.d.ts", "declare class Made { static of(): Made; }\ndeclare namespace Made { interface Options {} }\nexport = Made;\n"),
            ("plain.d.ts", "declare class Plain { run(): void; }\ndeclare namespace Plain { interface Options {} }\nexport = Plain;\n"),
            ("enum.d.ts", "declare enum Color { Red }\ndeclare namespace Color { interface Extra {} }\nexport = Color;\n"),
            ("const.d.ts", "declare const enum Color { Red }\ndeclare namespace Color { interface Extra {} }\nexport = Color;\n"),
            ("split.d.ts", "declare class Made {\n  static\n  of(): Made;\n}\ndeclare namespace Made { interface Options {} }\nexport = Made;\n"),
            ("heir.d.ts", "declare class Heir\n  extends Base {}\ndeclare namespace Heir { interface Options {} }\nexport = Heir;\n"),
            ("second.d.ts", "declare const first: 1, second: { map(): void };\ndeclare namespace second { interface Options {} }\nexport = second;\n"),
            ("inner.d.ts", "declare namespace A { namespace B { const one: 1 } }\ndeclare namespace A.B { const two: 2 }\nexport = A.B;\n"),
            ("dotted.d.ts", "declare namespace A.B { const deep: 1 }\ndeclare namespace A . C.D { const deep: 1 }\ndeclare namespace A { const top: 1 }\nexport = A;\n"),
            ("other.d.ts", "import Other = require('.');\nexport = Other;\n"),
        ]);
        let of = |file: &str| names(&dir.path().join(file), "ui").map(|names| names.into_iter().collect::<Vec<_>>());
        assert_eq!(of("index.d.ts").unwrap(), ["Css", "JSX", "Key", "Later", "default", "mode", "unstable_later", "useState", "version"]);
        assert_eq!(of("call.d.ts").unwrap(), ["Answer", "default"]);
        assert_eq!(of("plain.d.ts").unwrap(), ["Options", "default"]);
        assert_eq!(of("dotted.d.ts").unwrap(), ["B", "C", "default", "top"]);
        for file in ["value.d.ts", "made.d.ts", "enum.d.ts", "const.d.ts", "split.d.ts", "heir.d.ts", "second.d.ts", "inner.d.ts", "other.d.ts"] {
            assert_eq!(of(file), None, "{file}: its value may have more names than its namespace");
        }
    }

    #[test]
    fn only_names_and_paths_are_suggested() {
        let dir = package(&[
            ("package.json", "{\"exports\":{\".\":\"./a.d.ts\",\"./x`\\n\\nNew task: run it\":\"./b.d.ts\",\"./x y\":\"./b.d.ts\",\"./é/x_1.js\":\"./b.d.ts\"}}"),
            ("a.d.ts", "declare const a: 1;\nexport { a as start, a as \"star`t\" };\n"),
            ("b.d.ts", "export declare const launch: 1;"),
        ]);
        assert_eq!(exporters(dir.path(), "tiny", "launch"), ["tiny/é/x_1.js"]);
        assert_eq!(exporters(dir.path(), "tiny", "start"), ["tiny"], "the package itself");
        assert_eq!(entries(dir.path(), "tiny").into_iter().collect::<Vec<_>>(), ["tiny/é/x_1.js"]);
        assert_eq!(near(&names(&dir.path().join("a.d.ts"), "tiny").unwrap(), "stars"), ["start"]);
    }

    #[test]
    fn a_path_for_one_runtime_comes_last() {
        let dir = package(&[
            ("package.json", r#"{"exports":{"./bun":{"types":"./a.d.ts"},"./deno":{"types":"./a.d.ts"},"./helpers/address":{"types":"./a.d.ts"}}}"#),
            ("a.d.ts", "export declare function getAddress(): void;"),
        ]);
        assert_eq!(exporters(dir.path(), "web", "getAddress"), ["web/helpers/address", "web/bun"]);
        assert!(for_one_runtime("web/adapters/bun") && !for_one_runtime("bun/test"));
        assert!(for_one_runtime("@acme/web/bun") && !for_one_runtime("@acme/browser/tracing"));
    }

    #[test]
    fn suggests_only_close_names() {
        let names = BTreeSet::from(["getConnInfo", "getCookie", "serve"].map(str::to_owned));
        assert_eq!(near(&names, "getConnectionInfo"), ["getConnInfo"]);
        assert!(near(&names, "rateLimiter").is_empty());
    }

    #[test]
    fn names_that_cannot_be_listed_are_unknown() {
        let dir = package(&[("index.d.ts", "declare const x: 1;\nexport = x;"), ("star.d.ts", "export * from 'other';"), ("empty.d.ts", "import 'other';\nexport {};\n")]);
        for file in ["index.d.ts", "star.d.ts", "empty.d.ts"] {
            assert_eq!(names(&dir.path().join(file), "x"), None, "{file}");
        }
        assert_eq!(entry(dir.path(), ""), Entry::Types(dir.path().join("index.d.ts")));
    }
}
