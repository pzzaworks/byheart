//! Finds what works and is out of date: names that the installed version of a
//! package has marked as deprecated. An agent remembers how a package was used
//! for years, and the compiler has nothing against it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;

use serde::{Deserialize, Serialize};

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
}

#[derive(Deserialize)]
struct Hit {
    file: PathBuf,
    line: usize,
    name: String,
    from: String,
    note: String,
}

/// The library beside a compiler, which answers more than its command does.
fn library(tsc: &Path) -> Option<PathBuf> {
    let real = tsc.canonicalize().ok()?;
    // npm links the command into the package, pnpm writes a script beside it.
    let places = [real.parent()?.parent()?.join("lib/typescript.js"), tsc.parent()?.parent()?.join("typescript/lib/typescript.js")];
    places.into_iter().find(|place| place.is_file())
}

/// The deprecated names in one group of files, checked as `project` says.
pub fn dated(repo: &Path, group: &Group, project: &Path) -> Vec<Dated> {
    let Some(library) = library(&group.tsc) else { return Vec::new() };
    let mut node = Command::new("node");
    node.args(["-e", include_str!("dated.js")]).arg(library).arg(project).current_dir(&group.root);
    // Without node, or with a compiler that has no such library, nothing is known.
    run(node).map(|said| read(&said, repo)).unwrap_or_default()
}

fn read(said: &str, repo: &Path) -> Vec<Dated> {
    let hits: Vec<Hit> = serde_json::from_str(said).unwrap_or_default();
    let mut out: Vec<Dated> = hits
        .into_iter()
        .filter_map(|hit| {
            let file = hit.file.canonicalize().ok()?.strip_prefix(repo).ok()?.to_string_lossy().into_owned();
            let of = package(&hit.from)?;
            // Browsers keep what they once had, and code often asks for it on purpose.
            (of != "typescript").then(|| Dated { file, line: hit.line, name: hit.name, of, note: note(&hit.note) })
        })
        .collect();
    out.sort_by(|a, b| (&a.file, a.line, &a.name).cmp(&(&b.file, b.line, &b.name)));
    out.dedup_by(|a, b| (&a.file, a.line, &a.name) == (&b.file, b.line, &b.name));
    out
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

/// The first paragraph of a package's advice, on one line.
fn note(text: &str) -> Option<String> {
    const MOST: usize = 160;
    let text = LINK.replace_all(text.split("\n\n").next().unwrap_or_default(), "$1");
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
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
            hit("email", "/x/node_modules/.pnpm/zod@4.0.0/node_modules/zod/v4/schemas.d.ts", "Use `z.email()`\ninstead.\n\nMore."),
            hit("FormEvent", "/x/node_modules/@types/react/index.d.ts", "See {@link ChangeEvent} or {@linkcode Other | the other}."),
            hit("FormEvent", "/x/node_modules/@types/react/index.d.ts", ""),
            hit("platform", "/x/node_modules/typescript/lib/lib.dom.d.ts", ""),
            hit("mine", "/x/src/old.ts", "")
        ]);
        let found: Vec<_> = read(&said.to_string(), &root).into_iter().map(|item| (item.name, item.of, item.note)).collect();
        assert_eq!(found, [("FormEvent".into(), "react".into(), Some("See ChangeEvent or Other.".into())), ("email".into(), "zod".into(), Some("Use `z.email()` instead.".into()))]);
        assert!(read("", &root).is_empty());
        assert_eq!(package("/x/node_modules/@tanstack/query-core/a.d.ts").as_deref(), Some("@tanstack/query-core"));
    }
}
