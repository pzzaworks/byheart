//! What an import can name besides an installed package: the project itself,
//! under a name that its configuration gives it.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::claim::{Language, package};
use crate::comments::blank;
use crate::go::paths as go;

static TRAILING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",(\s*[}\]])").expect("a valid pattern"));

/// The folders above a file, up to the repository. A session may have begun in
/// one part of a workspace, whose packages and lock file lie at the root.
pub fn above(repo: &Path, file: &str) -> impl Iterator<Item = PathBuf> + use<> {
    let root = repo.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(repo);
    let file = repo.join(file);
    file.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).map(Path::to_path_buf).collect::<Vec<_>>().into_iter()
}

/// Whether `name` leads to the project's own code, seen from `file`.
pub fn owns(repo: &Path, language: Language, name: &str, file: &str) -> bool {
    match language {
        // What is installed under this name is what an import finds.
        Language::Script => {
            let package = package(name).unwrap_or(name);
            !above(repo, file).any(|dir| dir.join("node_modules").join(package).is_dir()) && above(repo, file).any(|dir| script(&dir, name))
        }
        Language::Python => above(repo, file).flat_map(|dir| [dir.join("src"), dir]).any(|dir| {
            let here = dir.join(name.split('.').next().unwrap_or(name));
            // A folder of data that is called like a package is none.
            let mut inside = std::fs::read_dir(&here).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path());
            here.with_extension("py").is_file() || inside.any(|path| path.extension().is_some_and(|end| end == "py") || path.join("__init__.py").is_file())
        }),
        Language::Rust => {
            let name = name.split("::").next().unwrap_or(name);
            // A test module names the file beside it without its `mod`.
            let module = |dir: PathBuf| dir.join(name).with_extension("rs").is_file() || dir.join(name).join("mod.rs").is_file();
            above(repo, file).any(|dir| module(dir.join("src")) || std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|manifest| crate_of(&manifest, name)) || module(dir))
        }
        Language::Go => go::owns(&repo.join(file), name),
        Language::Config => false,
    }
}

/// Whether a manifest is this crate's own, or takes it from a folder.
fn crate_of(manifest: &str, name: &str) -> bool {
    let same = |other: &str| other.trim().trim_matches('"').replace('-', "_") == name.replace('-', "_");
    manifest.lines().filter_map(|line| line.split_once('=')).any(|(key, value)| (key.trim() == "name" && same(value)) || (same(key) && value.contains("path")))
}

fn script(dir: &Path, name: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.filter_map(Result::ok).map(|entry| entry.path()).any(|path| {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        match &*file {
            "package.json" => json(&path).is_some_and(|manifest| manifest["name"] == name),
            _ if file.ends_with(".json") && (file.starts_with("tsconfig") || file.starts_with("jsconfig")) => aliased(&path, name, 0),
            // A bundler has names of its own: `alias: { '@ui': './src/ui' }`.
            _ if file.contains(".config.") || file.starts_with(".babelrc") => std::fs::read_to_string(&path).is_ok_and(|text| names(&text, name)),
            _ => false,
        }
    })
}

/// Whether a configuration has an alias for this name, as `'@ui': './src/ui'` is
/// one for `@ui` and `@ui/Card`. A mere mention, such as an import, is none.
fn names(text: &str, name: &str) -> bool {
    let has = |pattern: String| Regex::new(&pattern).is_ok_and(|pattern| pattern.is_match(text));
    let alias = |name: &str| has(format!(r#"["']\^?{0}(?:/\*?)?\$?["']\s*:|\bfind:\s*["'/]\^?{0}\b"#, regex::escape(name)));
    // Any option may be a bare key; an alias leads to a path.
    let bare = || text.contains("alias") && has(format!(r#"\b{}\s*:\s*(?:["']|path\b|resolve\b|fileURLToPath\b|new URL\b)"#, regex::escape(name)));
    alias(name) || name.split_once('/').is_some_and(|(scope, _)| alias(scope)) || bare()
}

/// JSON as TypeScript reads it, with comments and trailing commas.
fn json(path: &Path) -> Option<Value> {
    let text = blank(&std::fs::read_to_string(path).ok()?, Language::Script);
    serde_json::from_str(&TRAILING.replace_all(&text, "$1")).ok()
}

/// Whether `paths` or `baseUrl` of a tsconfig lead from this name to a file.
fn aliased(config: &Path, name: &str, depth: usize) -> bool {
    let (Some(own), Some(dir)) = (json(config), config.parent()) else { return false };
    let options = &own["compilerOptions"];
    let base = options["baseUrl"].as_str().map(|base| dir.join(base));
    if base.as_ref().is_some_and(|base| exists(&base.join(name))) {
        return true;
    }
    let base = base.unwrap_or_else(|| dir.to_path_buf());
    let matches = |(key, targets): (&String, &Value)| match key.split_once('*') {
        None => key == name || key.starts_with(&format!("{name}/")),
        // A pattern for everything says only where to look.
        Some(("", _)) => targets.as_array().into_iter().flatten().filter_map(Value::as_str).any(|target| exists(&base.join(target.replace('*', name)))),
        Some((before, _)) => format!("{name}/").starts_with(before) || before.starts_with(&format!("{name}/")) || name.starts_with(before),
    };
    if options["paths"].as_object().is_some_and(|paths| paths.iter().any(matches)) {
        return true;
    }
    let bases = match &own["extends"] {
        Value::String(one) => vec![one.as_str()],
        Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    bases.into_iter().filter(|base| depth < 5 && base.starts_with('.')).any(|base| {
        let path = dir.join(base);
        aliased(&if path.is_file() { path } else { PathBuf::from(format!("{}.json", path.display())) }, name, depth + 1)
    })
}

fn exists(path: &Path) -> bool {
    const ENDINGS: [&str; 10] = ["ts", "tsx", "d.ts", "mts", "js", "jsx", "mjs", "json", "vue", "svelte"];
    path.is_dir() || path.is_file() || ENDINGS.iter().any(|end| PathBuf::from(format!("{}.{end}", path.display())).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_name_is_the_projects_own() {
        let repo = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = repo.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("package.json", r#"{ "name": "shop" }"#);
        write("base.json", r#"{ "compilerOptions": { "paths": { "@far/*": ["./far/*"], "*": ["./types/*"] } } }"#);
        write("web/tsconfig.json", "{\n  // Ours\n  \"extends\": \"../base\",\n  \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"@components/*\": [\"src/components/*\"], \"@lib\": [\"src/lib/index.ts\"], }, },\n}");
        write("web/node_modules/@far/away/index.js", "");
        write("web/vite.config.ts", "import { x } from 'left-pad';\nimport '@kit/x/y';\nexport default { resolve: { alias: { '@ui': './src/ui', assets: './a' } } }");
        write("web/src/a.ts", "");
        write("types/legacy.d.ts", "");
        let owns = |name: &str| owns(repo.path(), Language::Script, name, "web/src/a.ts");
        for name in ["shop", "@components/Button", "@lib", "@ui/Card", "@ui", "assets", "src", "@far/here"] {
            assert!(owns(name), "{name}");
        }
        for name in ["left-pad", "@kit/x", "@components-kit/x", "alia", "@library/x", "@far/away"] {
            assert!(!owns(name), "{name}");
        }
    }

    #[test]
    fn python_folders_and_rust_paths_are_the_projects_own() {
        let repo = tempfile::tempdir().unwrap();
        for file in ["app/main.py", "src/core/db/__init__.py", "redis/redis.conf"] {
            let file = repo.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        std::fs::write(repo.path().join("settings.py"), "").unwrap();
        std::fs::write(repo.path().join("Cargo.toml"), "[package]\nname = \"my-tool\"\n[dependencies]\nagent-log = { package = \"x-agent-log\", path = \"../log\" }\nserde = \"1\"\n").unwrap();
        let python = |name: &str| owns(repo.path(), Language::Python, name, "app/main.py");
        assert!(python("app") && python("core") && python("settings") && !python("fastapi") && !python("redis"));
        std::fs::write(repo.path().join("src/claim.rs"), "").unwrap();
        let rust = |name: &str| owns(repo.path(), Language::Rust, name, "src/main.rs");
        assert!(rust("claim") && rust("my_tool") && rust("agent_log") && !rust("serde"));
    }
}
