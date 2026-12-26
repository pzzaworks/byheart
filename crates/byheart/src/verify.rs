//! Checks what was written by heart against what is installed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use serde::Serialize;

use crate::claim::{Class, Language, claims, language, package};
use crate::exports::{Entry, entry, exporters, for_one_runtime, near, names};
use crate::origin::{Traced, declared, holds};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", content = "detail", rename_all = "lowercase")]
pub enum Verdict {
    /// Found in the installed code, at this place.
    Holds(String),
    /// Looked where it must be, and it is not there.
    Missing(String),
    /// Nothing on this machine can tell.
    Open,
}

// Enough for the largest type packages, small enough to stay instant.
const MAX_FILES: usize = 4000;

pub struct Installed {
    repo: PathBuf,
    crates: HashMap<String, String>,
    text: HashMap<PathBuf, Vec<String>>,
}

impl Installed {
    pub fn new(repo: &Path) -> Self {
        Self { repo: repo.to_path_buf(), crates: locked_crates(repo), text: HashMap::new() }
    }

    /// The verdict on one claim, seen from the file that makes it.
    pub fn check(&mut self, item: &Traced) -> Verdict {
        let claim = &item.claim;
        let Some(language) = language(&item.file) else { return Verdict::Open };
        match claim.class {
            Class::Package => match self.package(language, &claim.text, &item.file) {
                Some(Some(dir)) => Verdict::Holds(label(&dir)),
                Some(None) => Verdict::Missing("not installed".into()),
                None => Verdict::Open,
            },
            Class::Symbol => {
                let Some(of) = claim.of.as_deref() else { return Verdict::Open };
                let name = if language == Language::Script { package(of).unwrap_or(of) } else { of };
                let Some(Some(dir)) = self.package(language, name, &item.file) else { return Verdict::Open };
                if language != Language::Script {
                    return self.name_in(&claim.text, &[dir]);
                }
                match entry(&dir, of[name.len()..].trim_start_matches('/')) {
                    Entry::Closed => return Verdict::Missing(format!("{name} has no entry point {of}")),
                    Entry::Types(file) => {
                        if let Some(names) = names(&file) {
                            return if names.contains(&claim.text) { Verdict::Holds(of.to_owned()) } else { Verdict::Missing(format!("not exported by {of}")) };
                        }
                    }
                    Entry::Unknown => {}
                }
                // Without a list of exports, not finding the name proves nothing.
                match self.name_in(&claim.text, &[dir]) {
                    Verdict::Missing(_) => Verdict::Open,
                    verdict => verdict,
                }
            }
            Class::Method => {
                let Ok(code) = std::fs::read_to_string(self.repo.join(&item.file)) else { return Verdict::Open };
                let used = claims(&item.file, &code).into_iter().filter(|claim| claim.class == Class::Package);
                let dirs: Vec<PathBuf> = used.filter_map(|claim| self.package(language, &claim.text, &item.file)?).collect();
                // Absence proves little here: the value may come from anywhere.
                match self.name_in(&claim.text, &dirs) {
                    Verdict::Missing(_) => Verdict::Open,
                    verdict => verdict,
                }
            }
            Class::Version => self.version(item),
            Class::Url | Class::Model | Class::Flag => Verdict::Open,
        }
    }

    /// Whether a package that this file imports mentions the name.
    pub fn has(&mut self, name: &str, file: &str, code: &str) -> bool {
        let Some(language) = language(file) else { return false };
        let used = claims(file, code).into_iter().filter(|claim| claim.class == Class::Package);
        let dirs: Vec<PathBuf> = used.filter_map(|claim| self.package(language, &claim.text, file)?).collect();
        matches!(self.name_in(name, &dirs), Verdict::Holds(_))
    }

    /// Where a name that is not exported really is, or what it may be called.
    pub fn hint(&self, item: &Traced) -> Option<String> {
        let of = item.claim.of.as_deref().filter(|_| item.claim.class == Class::Symbol && language(&item.file) == Some(Language::Script))?;
        let name = package(of).unwrap_or(of);
        let dir = self.package(Language::Script, name, &item.file)??;
        let quoted = |list: Vec<String>| list.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ");
        let own = exporters(&dir, name, &item.claim.text);
        let everywhere = |paths: &[String]| paths.iter().filter(|path| !for_one_runtime(path)).cloned().collect::<Vec<_>>();
        let mut found = everywhere(&own);
        if found.is_empty() {
            // An adapter may have it: `hono` keeps some names in `@hono/node-server`.
            // The one that is installed is for the runtime this project uses.
            let kin = self.kin(name, &item.file).into_iter();
            let kin: Vec<String> = kin.filter_map(|other| Some((self.package(Language::Script, &other, &item.file)??, other))).flat_map(|(dir, other)| exporters(&dir, &other, &item.claim.text)).collect();
            found = [everywhere(&kin), own, kin].into_iter().find(|paths| !paths.is_empty()).unwrap_or_default();
            found.truncate(2);
        }
        if !found.is_empty() {
            return Some(format!("It is exported by {}", quoted(found)));
        }
        let Entry::Types(file) = entry(&dir, of[name.len()..].trim_start_matches('/')) else { return None };
        let close = near(&names(&file)?, &item.claim.text);
        (!close.is_empty()).then(|| format!("{of} has {}", quoted(close)))
    }

    /// The installed packages from the same family as `name`: `@hono/...` for `hono`.
    fn kin(&self, name: &str, file: &str) -> BTreeSet<String> {
        let family = name.trim_start_matches('@').split('/').next().unwrap_or_default();
        let scopes = self.repo.join(file).ancestors().skip(1).take_while(|dir| dir.starts_with(&self.repo)).map(|dir| dir.join(format!("node_modules/@{family}"))).collect::<Vec<_>>();
        let scoped = scopes.iter().filter_map(|scope| std::fs::read_dir(scope).ok()).flatten().filter_map(Result::ok).map(|entry| format!("@{family}/{}", entry.file_name().to_string_lossy()));
        scoped.chain([family.to_owned()]).filter(|other| other != name).collect()
    }

    /// `None` when this ecosystem cannot be checked here, `Some(None)` when the
    /// package is not installed.
    fn package(&self, language: Language, name: &str, file: &str) -> Option<Option<PathBuf>> {
        let folders = || self.repo.join(file).ancestors().skip(1).take_while(|dir| dir.starts_with(&self.repo)).map(Path::to_path_buf).collect::<Vec<_>>();
        match language {
            Language::Script => {
                let roots: Vec<PathBuf> = folders().into_iter().map(|dir| dir.join("node_modules")).filter(|dir| dir.is_dir()).collect();
                if roots.is_empty() {
                    return None;
                }
                Some(roots.iter().map(|root| root.join(name)).find(|dir| dir.is_dir()))
            }
            Language::Rust => {
                if self.crates.is_empty() {
                    return None;
                }
                let key = name.replace('_', "-");
                let Some((key, version)) = self.crates.get_key_value(&key).or_else(|| self.crates.get_key_value(name)) else { return Some(None) };
                registry(key, version).map(Some)
            }
            Language::Python => {
                let site = folders().into_iter().flat_map(|dir| [dir.join(".venv"), dir.join("venv")]).find_map(|dir| {
                    let versions = std::fs::read_dir(dir.join("lib")).ok()?;
                    versions.filter_map(Result::ok).map(|entry| entry.path().join("site-packages")).find(|path| path.is_dir())
                })?;
                Some([site.join(name), site.join(format!("{name}.py"))].into_iter().find(|path| path.exists()))
            }
            Language::Go | Language::Config => None,
        }
    }

    fn name_in(&mut self, name: &str, dirs: &[PathBuf]) -> Verdict {
        let mut looked = Vec::new();
        for dir in dirs {
            let texts = self.text.entry(dir.clone()).or_insert_with(|| sources(dir));
            if texts.is_empty() {
                continue;
            }
            if texts.iter().any(|text| holds(text, name)) {
                return Verdict::Holds(label(dir));
            }
            looked.push(label(dir));
        }
        if looked.is_empty() { Verdict::Open } else { Verdict::Missing(format!("not in {}", looked.join(", "))) }
    }

    fn version(&self, item: &Traced) -> Verdict {
        let Some(name) = item.claim.of.as_deref() else { return Verdict::Open };
        let wanted = item.claim.text.trim_start_matches(['^', '~', '=', '>', '<', 'v']);
        let found = if item.file.ends_with(".toml") {
            self.crates.get(name).cloned()
        } else if item.file.ends_with("package.json") {
            let manifest = self.repo.join(&item.file).with_file_name("node_modules").join(name).join("package.json");
            let text = std::fs::read_to_string(manifest).unwrap_or_default();
            serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|json| json["version"].as_str().map(str::to_owned))
        } else {
            None
        };
        // The resolver accepted it when the installed major is the written one.
        match found {
            Some(version) if version.split('.').next() == wanted.split('.').next() => Verdict::Holds(format!("{name} {version}")),
            Some(version) => Verdict::Missing(format!("{name} {version} is installed")),
            None => Verdict::Open,
        }
    }
}

fn label(dir: &Path) -> String {
    let text = dir.to_string_lossy();
    let short = ["node_modules/", "site-packages/"].iter().find_map(|mark| text.rsplit_once(mark)).map(|(_, name)| name.to_owned());
    short.unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// The declarations of a package: types where it ships them, code otherwise.
fn sources(dir: &Path) -> Vec<String> {
    let files = |extensions: &[&str]| -> Vec<String> {
        // pnpm links packages, so the folder itself may be a symlink.
        let root = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        WalkBuilder::new(root)
            .standard_filters(false)
            .build()
            .filter_map(Result::ok)
            .filter(|entry| extensions.iter().any(|end| entry.path().to_string_lossy().ends_with(end)))
            .take(MAX_FILES)
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .collect()
    };
    let typed = files(&[".d.ts", ".d.mts", ".d.cts", ".rs", ".py", ".pyi"]);
    if typed.is_empty() { files(&[".js", ".mjs", ".cjs"]) } else { typed }
}

fn locked_crates(repo: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(repo.join("Cargo.lock")).unwrap_or_default();
    let field = |block: &str, key: &str| block.lines().find_map(|line| line.strip_prefix(key)?.trim().strip_prefix("= ")).map(|value| value.trim_matches('"').to_owned());
    text.split("[[package]]").filter_map(|block| Some((field(block, "name")?, field(block, "version")?))).collect()
}

fn registry(name: &str, version: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cargo"), PathBuf::from);
    let indexes = std::fs::read_dir(home.join("registry/src")).ok()?;
    indexes.filter_map(Result::ok).map(|entry| entry.path().join(format!("{name}-{version}"))).find(|dir| dir.is_dir())
}

/// Every name the repository's own code declares.
pub fn declared_in(repo: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    // A new project may not ignore its packages yet, and those are not its own code.
    let packages = |name: &std::ffi::OsStr| ["node_modules", ".venv", "venv", "target"].iter().any(|dir| name == *dir);
    for entry in WalkBuilder::new(repo).filter_entry(move |entry| !packages(entry.file_name())).build().filter_map(Result::ok) {
        let path = entry.path().to_string_lossy().into_owned();
        if !entry.path().is_file() || matches!(language(&path), None | Some(Language::Config)) {
            continue;
        }
        if let Ok(code) = std::fs::read_to_string(entry.path()) {
            out.extend(declared(&code).map(str::to_owned));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claim::Claim;
    use crate::origin::Origin;

    fn item(class: Class, text: &str, of: Option<&str>, file: &str) -> Traced {
        Traced { claim: Claim { class, text: text.into(), of: of.map(Into::into) }, file: file.into(), origin: Origin::Heart, ran: false }
    }

    #[test]
    fn checks_packages_symbols_and_versions() {
        let repo = tempfile::tempdir().unwrap();
        let pkg = repo.path().join("node_modules/hono");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("index.d.ts"), "export declare class Hono {}").unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"version":"4.6.1"}"#).unwrap();
        let mut installed = Installed::new(repo.path());
        assert_eq!(installed.check(&item(Class::Package, "hono", None, "src/a.ts")), Verdict::Holds("hono".into()));
        assert_eq!(installed.check(&item(Class::Package, "honox", None, "src/a.ts")), Verdict::Missing("not installed".into()));
        assert_eq!(installed.check(&item(Class::Symbol, "Hono", Some("hono"), "src/a.ts")), Verdict::Holds("hono".into()));
        assert_eq!(installed.check(&item(Class::Symbol, "createHono", Some("hono"), "src/a.ts")), Verdict::Missing("not exported by hono".into()));
        assert_eq!(installed.check(&item(Class::Version, "^4.0.0", Some("hono"), "package.json")), Verdict::Holds("hono 4.6.1".into()));
        assert_eq!(installed.check(&item(Class::Version, "^3.0.0", Some("hono"), "package.json")), Verdict::Missing("hono 4.6.1 is installed".into()));
        assert_eq!(installed.check(&item(Class::Url, "https://a.dev/x", None, "src/a.ts")), Verdict::Open);
    }

    #[test]
    fn a_hint_names_the_adapter_that_is_installed() {
        let repo = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = repo.path().join("node_modules").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let types = "export declare function getConnInfo(): void;";
        write("hono/package.json", r#"{"exports":{"./bun":{"types":"./bun.d.ts"},"./conninfo":{"types":"./conninfo.d.ts"}}}"#);
        write("hono/bun.d.ts", types);
        write("hono/conninfo.d.ts", "export interface ConnInfo {}");
        let hint = || Installed::new(repo.path()).hint(&item(Class::Symbol, "getConnInfo", Some("hono/conninfo"), "server.ts")).unwrap();
        assert_eq!(hint(), "It is exported by `hono/bun`", "nothing else has it");
        write("@hono/node-server/package.json", r#"{"exports":{"./vercel":{"types":"./conninfo.d.ts"}}}"#);
        write("@hono/node-server/conninfo.d.ts", types);
        assert_eq!(hint(), "It is exported by `hono/bun`", "the adapter has it for one runtime too");
        write("@hono/node-server/package.json", r#"{"exports":{"./conninfo":{"types":"./conninfo.d.ts"}}}"#);
        assert_eq!(hint(), "It is exported by `@hono/node-server/conninfo`");
    }

    #[test]
    fn installed_code_is_never_the_projects_own() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("node_modules/hono")).unwrap();
        std::fs::write(repo.path().join("node_modules/hono/index.js"), "function serve() {}").unwrap();
        std::fs::write(repo.path().join("a.js"), "function mine() {}").unwrap();
        assert_eq!(declared_in(repo.path()), HashSet::from(["mine".to_owned()]), "without a .gitignore too");
    }

    #[test]
    fn nothing_installed_means_nothing_known() {
        let repo = tempfile::tempdir().unwrap();
        assert_eq!(Installed::new(repo.path()).check(&item(Class::Package, "hono", None, "a.ts")), Verdict::Open);
    }
}
