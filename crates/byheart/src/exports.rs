//! What a JavaScript package really exports from the path code imports it by.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static LIST: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s+(?:type\s+)?\{([^}]*)\}"));
static DECLARED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"export\s+(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?:function\*?|class|const|let|var|enum|interface|type|namespace)\s+([A-Za-z_$][\w$]*)")
});
static STAR_AS: LazyLock<Regex> = LazyLock::new(|| regex(r"export\s+\*\s+as\s+([A-Za-z_$][\w$]*)"));
static STAR: LazyLock<Regex> = LazyLock::new(|| regex(r#"export\s+(?:type\s+)?\*\s+from\s*["']([^"']+)["']"#));
// CommonJS declarations and ambient modules do not list their names plainly.
static OPAQUE: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?m)^\s*(?:export\s*=|declare\s+module\s+["'])"#));

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    /// The type declarations behind the import path.
    Types(PathBuf),
    /// The package lists its entry points, and this is not one of them.
    Closed,
    Unknown,
}

fn declaration(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    if [".d.ts", ".d.mts", ".d.cts"].iter().any(|end| text.ends_with(end)) {
        return path.is_file().then(|| path.to_path_buf());
    }
    let swaps = [(".mjs", ".d.mts"), (".cjs", ".d.cts"), (".js", ".d.ts")];
    let swapped = swaps.iter().find_map(|(from, to)| Some(format!("{}{to}", text.strip_suffix(from)?)));
    [swapped, Some(format!("{text}.d.ts")), Some(format!("{text}/index.d.ts"))].into_iter().flatten().map(PathBuf::from).find(|file| file.is_file())
}

/// The file a conditional export leads to, types first.
fn target(value: &Value) -> Option<&str> {
    match value {
        Value::String(path) => Some(path),
        Value::Object(map) => ["types", "import", "node", "default", "require"].iter().find_map(|key| target(map.get(*key)?)),
        Value::Array(list) => list.iter().find_map(target),
        _ => None,
    }
}

/// Resolves `hono/conninfo` as package folder `hono` and subpath `conninfo`.
pub fn entry(dir: &Path, subpath: &str) -> Entry {
    let manifest = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or_default();
    let file = |path: &str| declaration(&dir.join(path.trim_start_matches("./"))).map_or(Entry::Unknown, Entry::Types);
    let exports = &manifest["exports"];
    if let Some(map) = exports.as_object().filter(|map| map.keys().any(|key| key.starts_with('.'))) {
        let key = if subpath.is_empty() { ".".to_owned() } else { format!("./{subpath}") };
        if let Some(value) = map.get(&key) {
            return target(value).map_or(Entry::Unknown, file);
        }
        for (pattern, value) in map {
            let Some((before, after)) = pattern.split_once('*') else { continue };
            if let Some(middle) = key.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)) {
                return target(value).map_or(Entry::Unknown, |path| file(&path.replace('*', middle)));
            }
        }
        return Entry::Closed;
    }
    if !subpath.is_empty() {
        return file(subpath);
    }
    let main = target(exports).or_else(|| manifest["types"].as_str()).or_else(|| manifest["typings"].as_str());
    file(main.unwrap_or("index.d.ts"))
}

/// The names a declaration file exports, or `None` when some cannot be told.
pub fn names(file: &Path) -> Option<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut seen = HashSet::new();
    let mut queue = vec![file.to_path_buf()];
    while let Some(file) = queue.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let code = std::fs::read_to_string(&file).ok()?;
        if OPAQUE.is_match(&code) {
            return None;
        }
        for list in LIST.captures_iter(&code) {
            for item in list[1].split(',') {
                let name = item.split_whitespace().next_back().unwrap_or_default();
                if !name.is_empty() {
                    out.insert(name.to_owned());
                }
            }
        }
        out.extend(DECLARED.captures_iter(&code).chain(STAR_AS.captures_iter(&code)).map(|hit| hit[1].to_owned()));
        for hit in STAR.captures_iter(&code) {
            if !hit[1].starts_with('.') {
                return None;
            }
            queue.push(declaration(&file.parent()?.join(&hit[1]))?);
        }
    }
    Some(out)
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
    let manifest = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or_default();
    let mut paths: Vec<&str> = manifest["exports"].as_object().into_iter().flat_map(|map| map.keys()).filter_map(|key| key.strip_prefix('.')).filter(|key| !key.contains('*')).collect();
    // The shortest path is the one a person would write.
    paths.sort_by_key(|path| (for_one_runtime(path), path.len(), *path));
    let exports = |path: &&str| matches!(entry(dir, path.trim_start_matches('/')), Entry::Types(file) if names(&file).is_some_and(|names| names.contains(wanted)));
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
    let mut found: Vec<(f64, &String)> = names.iter().map(|name| (score(name), name)).filter(|(score, _)| *score >= 0.6).collect();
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
            Entry::Types(file) => names(&file).unwrap().into_iter().collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(of(""), ["C", "b", "deep", "getConnInfo"]);
        assert_eq!(of("conninfo"), ["GetConnInfo"]);
        assert_eq!(of("x/one"), ["One"]);
        assert_eq!(entry(dir.path(), "limiter"), Entry::Closed);
        assert_eq!(exporters(dir.path(), "hono", "GetConnInfo"), ["hono/conninfo"]);
        assert!(exporters(dir.path(), "hono", "rateLimiter").is_empty());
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
        let dir = package(&[("index.d.ts", "declare const x: 1;\nexport = x;"), ("star.d.ts", "export * from 'other';")]);
        assert_eq!(names(&dir.path().join("index.d.ts")), None);
        assert_eq!(names(&dir.path().join("star.d.ts")), None);
        assert_eq!(entry(dir.path(), ""), Entry::Types(dir.path().join("index.d.ts")));
    }
}
