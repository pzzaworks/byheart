//! The parts of one repository. Each of them may have another version of a
//! package, and an answer about one of these is wrong for the others.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;
use serde_json::Value;

use crate::claim::Language;
use crate::{cargo, go, python};

/// So many folders down is a part looked for, and among so many folders.
const DEEP: usize = 4;
const FOLDERS: usize = 4_000;
/// So many other versions are named.
const NAMED: usize = 3;

/// A folder with a manifest that asks for the package, and the version there.
pub type Part = (PathBuf, String);

/// What makes a folder a part of its own.
fn is_manifest(name: &str, language: Language) -> bool {
    match language {
        Language::Script => name == "package.json",
        Language::Rust => name == "Cargo.toml",
        Language::Python => ["pyproject.toml", "setup.py", "setup.cfg", "Pipfile"].contains(&name) || name.starts_with("requirements") && name.ends_with(".txt"),
        Language::Go => name == "go.mod",
        Language::Config => false,
    }
}

/// The folder of the whole repository. Someone who keeps all of their home in
/// Git did not mean that.
fn root(folder: &Path) -> &Path {
    let home = std::env::var_os("HOME").map(PathBuf::from).and_then(|home| home.canonicalize().ok());
    folder.ancestors().find(|dir| dir.join(".git").exists()).filter(|dir| home.as_deref() != Some(*dir)).unwrap_or(folder)
}

/// The folders of a repository that have a manifest. What Git ignores is no part
/// of it, and what was installed is never walked.
fn folders(root: &Path, language: Language) -> Vec<PathBuf> {
    let installed = ["node_modules", "target", "venv", "site-packages", "vendor", "dist", "build"];
    let walk = WalkBuilder::new(root)
        .require_git(false)
        .max_depth(Some(DEEP + 1))
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            let name = entry.file_name().to_string_lossy();
            entry.depth() == 0 || if entry.file_type().is_some_and(|kind| kind.is_dir()) { !installed.contains(&&*name) } else { is_manifest(&name, language) }
        })
        .build();
    let mut out: Vec<PathBuf> = walk.take(FOLDERS).filter_map(Result::ok).filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file())).filter_map(|entry| entry.path().parent().map(Path::to_path_buf)).collect();
    out.dedup();
    out
}

/// The parts that ask for an npm package, each with the version that its code
/// gets: the nearest one on the way up.
fn scripts(root: &Path, dirs: &[PathBuf], name: &str) -> Vec<Part> {
    let json = |path: PathBuf| serde_json::from_str::<Value>(&std::fs::read_to_string(path).ok()?).ok();
    let asks = |dir: &Path| json(dir.join("package.json")).is_some_and(|own| ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"].iter().any(|table| own[*table].get(name).is_some()));
    let version = |dir: &Path| dir.ancestors().take_while(|dir| dir.starts_with(root)).find_map(|dir| Some(json(dir.join("node_modules").join(name).join("package.json"))?["version"].as_str()?.to_owned()));
    dirs.iter().filter(|dir| asks(dir)).filter_map(|dir| Some((dir.clone(), version(dir)?))).collect()
}

/// The way from one folder to another, as a command can take it.
fn way(from: &Path, to: &Path) -> String {
    let (from, to): (Vec<Component>, Vec<Component>) = (from.components().collect(), to.components().collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let way: PathBuf = from[same..].iter().map(|_| Component::ParentDir).chain(to[same..].iter().copied()).collect();
    let way = if way.as_os_str().is_empty() { ".".into() } else { way.display().to_string() };
    if way.chars().all(|c| c.is_alphanumeric() || "-_./@+".contains(c)) { way } else { format!("'{}'", way.replace('\'', r"'\''")) }
}

/// Says that another part of the repository has another version than the one that
/// was read, and how to see that. Nothing when all have the same.
pub fn note(folder: &Path, language: Language, name: &str, version: &str, asked: &str) -> String {
    let root = root(folder);
    let dirs = folders(root, language);
    if version.is_empty() || dirs.is_empty() {
        return String::new();
    }
    let parts = match language {
        Language::Script => scripts(root, &dirs, name),
        Language::Rust => cargo::parts(&dirs, name),
        Language::Python => python::parts(&dirs, name),
        Language::Go => go::parts(&dirs, name),
        Language::Config => Vec::new(),
    };
    told(root, folder, &parts, version, asked, &std::env::current_dir().and_then(|dir| dir.canonicalize()).unwrap_or_else(|_| folder.to_path_buf()))
}

fn told(root: &Path, folder: &Path, parts: &[Part], version: &str, asked: &str, here: &Path) -> String {
    let mut others: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    parts.iter().filter(|(_, other)| other != version).for_each(|(dir, other)| others.entry(other).or_default().push(dir));
    if others.is_empty() {
        return String::new();
    }
    let title = |dir: &Path| dir.strip_prefix(root).ok().filter(|dir| !dir.as_os_str().is_empty()).map_or_else(|| "the root".to_owned(), |dir| dir.display().to_string());
    let same = || parts.iter().filter(|(_, other)| other == version).map(|(dir, _)| dir);
    let ours = same().filter(|dir| folder.starts_with(dir)).max_by_key(|dir| dir.components().count()).or_else(|| same().next());
    let more = others.len().saturating_sub(NAMED);
    let list: Vec<String> = others
        .iter()
        .take(NAMED)
        .map(|(other, dirs)| {
            let (who, has) = if dirs.len() > 1 { (format!("{} and {} more", title(dirs[0]), dirs.len() - 1), "have") } else { (title(dirs[0]), "has") };
            format!("{who} {has} {other}: byheart look {asked} --repo {}", way(here, dirs[0]))
        })
        .collect();
    format!("Read {version}{}, but {}{}\n", ours.map(|dir| format!(" of {}", title(dir))).unwrap_or_default(), list.join("; "), if more > 0 { format!("; {more} more versions in other parts") } else { String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_leads_from_one_folder_to_another() {
        for (from, to, want) in [("/a/b", "/a/c", "../c"), ("/a", "/a/b/c", "b/c"), ("/a/b", "/a/b", "."), ("/a/b/c", "/a", "../.."), ("/a", "/a/two words", "'two words'"), ("/a", "/a/it's", r"'it'\''s'")] {
            assert_eq!(way(Path::new(from), Path::new(to)), want);
        }
    }

    #[test]
    fn other_versions_are_told_with_their_parts() {
        let parts: Vec<Part> = [("/r/apps/api", "4.9.1"), ("/r/apps/web", "5.2.0"), ("/r/jobs", "4.9.1"), ("/r", "3.0.0")].map(|(dir, version)| (dir.into(), version.to_owned())).to_vec();
        let told = |parts: &[Part], version: &str| told(Path::new("/r"), Path::new("/r/apps/web/src"), parts, version, "bullmq", Path::new("/r/apps/web"));
        assert_eq!(told(&parts, "5.2.0"), "Read 5.2.0 of apps/web, but the root has 3.0.0: byheart look bullmq --repo ../..; apps/api and 1 more have 4.9.1: byheart look bullmq --repo ../api\n");
        assert_eq!(told(&parts[1..2], "5.2.0"), "");
        assert_eq!(told(&parts[..1], "5.2.0"), "Read 5.2.0, but apps/api has 4.9.1: byheart look bullmq --repo ../api\n");
    }
}
