//! Finds what works and is out of date: names that the installed version of a
//! package has marked as deprecated. An agent remembers how a package was used
//! for years, and the compiler has nothing against it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::calls::{Group, run};

/// A use of something its package advises against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dated {
    pub file: String,
    pub line: usize,
    pub name: String,
    /// The package that says so.
    pub of: String,
    /// What it says to use instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The subagent that wrote it, where the main agent did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

#[derive(Deserialize)]
struct Hit {
    file: PathBuf,
    line: usize,
    name: String,
    from: String,
    note: String,
}

/// How a compiler answers more than its command says.
struct Library {
    version: String,
    /// The script that asks it, and the module that script loads.
    asks: Option<(&'static str, PathBuf)>,
}

/// The library beside a compiler: a module up to version 6, and from version 7
/// an interface to the program, under a name that has changed once.
fn library(tsc: &Path) -> Option<Library> {
    let real = tsc.canonicalize().ok()?;
    // npm links the command into the package, pnpm writes a script beside it.
    let places = [real.parent()?.parent()?.to_path_buf(), tsc.parent()?.parent()?.join("typescript")];
    places.into_iter().find_map(|dir| {
        let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).ok()?).ok()?;
        let version = manifest["version"].as_str().filter(|_| manifest["name"] == "typescript")?.to_owned();
        let interface = ["./sync", "./unstable/sync"].iter().find_map(|path| manifest["exports"][path].as_str());
        let modules = [Some((include_str!("dated.js"), dir.join("lib/typescript.js"))), interface.map(|path| (include_str!("dated7.js"), dir.join(path)))];
        Some(Library { version, asks: modules.into_iter().flatten().find(|(_, module)| module.is_file()) })
    })
}

/// The deprecated names in one group of files, checked as `project` says, or
/// why nobody can tell.
pub fn dated(repo: &Path, group: &Group, project: &Path) -> Result<Vec<Dated>, String> {
    let library = library(&group.tsc).ok_or("the library of TypeScript was not found")?;
    let version = library.version;
    let (script, module) = library.asks.ok_or_else(|| format!("TypeScript {version} has no interface for them that byheart knows"))?;
    let mut node = Command::new("node");
    node.args(["-e", script]).arg(module).arg(project).current_dir(&group.root);
    let (said, _) = run(node).map_err(|error| error.to_string())?;
    read(&said, repo).ok_or_else(|| format!("TypeScript {version} gave no answer"))
}

fn read(said: &str, repo: &Path) -> Option<Vec<Dated>> {
    let hits: Vec<Hit> = serde_json::from_str(said).ok()?;
    let mut out: Vec<Dated> = hits
        .into_iter()
        .filter_map(|hit| {
            let file = hit.file.canonicalize().ok()?.strip_prefix(repo).ok()?.to_string_lossy().into_owned();
            let of = package(&hit.from)?;
            // Browsers keep what they once had, and code often asks for it on purpose.
            (of != "typescript").then(|| Dated { file, line: hit.line, name: hit.name, of, note: note(&hit.note), subagent: None })
        })
        .collect();
    out.sort_by(|a, b| (&a.file, a.line, &a.name).cmp(&(&b.file, b.line, &b.name)));
    out.dedup_by(|a, b| (&a.file, a.line, &a.name) == (&b.file, b.line, &b.name));
    Some(out)
}

/// The package a declaration belongs to: `react` for a file of `@types/react`.
fn package(file: &str) -> Option<String> {
    let mut parts = file.rsplit_once("node_modules/")?.1.split('/');
    let first = parts.next()?;
    Some(match (first, parts.next()) {
        ("@types", Some(name)) => name.to_owned(),
        (scope, Some(name)) if scope.starts_with('@') => format!("{scope}/{name}"),
        _ => first.to_owned(),
    })
}

/// `{@link ChangeEvent}` in a doc comment.
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{@link\w*\s+([^\s|}]+)[^}]*\}").expect("a valid pattern"));

/// The first paragraph of a doc comment, on one line.
pub fn paragraph(text: &str) -> String {
    let text = LINK.replace_all(text.split("\n\n").next().unwrap_or_default(), "$1");
    text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The first paragraph of a package's advice, on one line.
pub fn note(text: &str) -> Option<String> {
    const MOST: usize = 160;
    let line = paragraph(text);
    let short = if line.chars().count() > MOST { line.chars().take(MOST).collect::<String>() + "..." } else { line };
    (!short.is_empty()).then_some(short)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_package_advises_against_counts() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().canonicalize().unwrap();
        std::fs::write(root.join("a.tsx"), "").unwrap();
        let hit = |name: &str, from: &str, note: &str| serde_json::json!({ "file": root.join("a.tsx"), "line": 2, "name": name, "from": from, "note": note });
        let said = serde_json::json!([
            hit("email", "/x/node_modules/.pnpm/zod@4.0.0/node_modules/zod/v4/schemas.d.ts", "Use `z.email()`\n\u{1b}instead.\n\nMore."),
            hit("FormEvent", "/x/node_modules/@types/react/index.d.ts", "See {@link ChangeEvent} or {@linkcode Other | the other}."),
            hit("FormEvent", "/x/node_modules/@types/react/index.d.ts", ""),
            hit("platform", "/x/node_modules/typescript/lib/lib.dom.d.ts", ""),
            hit("mine", "/x/src/old.ts", "")
        ]);
        let found: Vec<_> = read(&said.to_string(), &root).unwrap().into_iter().map(|item| (item.name, item.of, item.note)).collect();
        assert_eq!(found, [("FormEvent".into(), "react".into(), Some("See ChangeEvent or Other.".into())), ("email".into(), "zod".into(), Some("Use `z.email()` instead.".into()))]);
        assert!(read("", &root).is_none(), "no answer is not the answer that there are none");
        assert_eq!(package("/x/node_modules/@tanstack/query-core/a.d.ts").as_deref(), Some("@tanstack/query-core"));
    }
}
