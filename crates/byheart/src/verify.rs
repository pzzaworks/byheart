//! Checks what was written by heart against what is installed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ignore::{WalkBuilder, WalkState};
use semver::{Version, VersionReq};
use serde::Serialize;

use crate::claim::{Class, Language, claims, language, package};
use crate::exports::{Entry, entries, entry, exporters, for_one_runtime, near, names};
use crate::origin::{Traced, declared, holds};
use crate::own::above;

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
    /// The locked versions of every crate, the newest last.
    crates: HashMap<String, Vec<String>>,
    text: HashMap<PathBuf, Vec<String>>,
    listed: HashMap<PathBuf, Option<BTreeSet<String>>>,
}

impl Installed {
    pub fn new(repo: &Path) -> Self {
        Self { repo: repo.to_path_buf(), crates: locked_crates(repo), text: HashMap::new(), listed: HashMap::new() }
    }

    /// The verdict on one claim, seen from the file that makes it.
    pub fn check(&mut self, item: &Traced) -> Verdict {
        let claim = &item.claim;
        let Some(language) = language(&item.file) else { return Verdict::Open };
        match claim.class {
            Class::Package => match self.dirs(language, &claim.text, &item.file).first() {
                Some(dir) => Verdict::Holds(label(dir)),
                None if self.package(language, &claim.text, &item.file).is_some() => Verdict::Missing("not installed".into()),
                None => Verdict::Open,
            },
            Class::Entry => {
                let name = claim.of.as_deref().unwrap_or_default();
                let sub = claim.text[name.len()..].trim_start_matches('/');
                let entries: Vec<Entry> = self.dirs(language, name, &item.file).iter().map(|dir| entry(dir, sub)).collect();
                if entries.iter().any(|entry| matches!(entry, Entry::Types(_) | Entry::Plain)) {
                    Verdict::Holds(claim.text.clone())
                } else if entries.first() == Some(&Entry::Closed) {
                    Verdict::Missing(format!("{name} has no entry point {}", claim.text))
                } else {
                    Verdict::Open
                }
            }
            Class::Symbol => {
                let Some(of) = claim.of.as_deref() else { return Verdict::Open };
                let name = if language == Language::Script { package(of).unwrap_or(of) } else { of };
                let dirs = self.dirs(language, name, &item.file);
                if language != Language::Script {
                    return match self.name_in(&claim.text, &dirs) {
                        // A module has the name of its file, and compiled code shows none.
                        Verdict::Missing(_) if language == Language::Python && dirs.iter().any(|dir| hidden(dir, &claim.text)) => Verdict::Open,
                        verdict => verdict,
                    };
                }
                for (at, dir) in dirs.iter().enumerate() {
                    match entry(dir, of[name.len()..].trim_start_matches('/')) {
                        Entry::Closed if at == 0 => return Verdict::Missing(format!("{name} has no entry point {of}")),
                        Entry::Types(file) => {
                            if let Some(names) = self.listed.entry(file).or_insert_with_key(|file| names(file)) {
                                return if names.contains(&claim.text) { Verdict::Holds(of.to_owned()) } else { Verdict::Missing(format!("not exported by {of}")) };
                            }
                        }
                        Entry::Closed | Entry::Plain | Entry::Unknown => {}
                    }
                }
                // Without a list of exports, not finding the name proves nothing.
                match self.name_in(&claim.text, &dirs) {
                    Verdict::Missing(_) => Verdict::Open,
                    verdict => verdict,
                }
            }
            Class::Method => {
                let Ok(code) = std::fs::read_to_string(self.repo.join(&item.file)) else { return Verdict::Open };
                let used = claims(&item.file, &code).into_iter().filter(|claim| claim.class == Class::Package);
                let dirs: Vec<PathBuf> = used.flat_map(|claim| self.dirs(language, &claim.text, &item.file)).collect();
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
        let dirs: Vec<PathBuf> = used.flat_map(|claim| self.dirs(language, &claim.text, file)).collect();
        matches!(self.name_in(name, &dirs), Verdict::Holds(_))
    }

    /// Where a name that is not exported really is, or what it may be called.
    pub fn hint(&self, item: &Traced) -> Option<String> {
        let of = item.claim.of.as_deref().filter(|_| matches!(item.claim.class, Class::Symbol | Class::Entry) && language(&item.file) == Some(Language::Script))?;
        let name = package(of).unwrap_or(of);
        let dir = self.package(Language::Script, name, &item.file)??;
        let quoted = |list: Vec<String>| list.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ");
        if item.claim.class == Class::Entry {
            let close = near(&entries(&dir, name), &item.claim.text);
            return (!close.is_empty()).then(|| format!("{name} has {}", quoted(close)));
        }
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
        let scopes = above(&self.repo, file).map(|dir| dir.join(format!("node_modules/@{family}")));
        let scoped = scopes.filter_map(|scope| std::fs::read_dir(scope).ok()).flatten().filter_map(Result::ok).map(|entry| format!("@{family}/{}", entry.file_name().to_string_lossy()));
        scoped.chain([family.to_owned()]).filter(|other| other != name).collect()
    }

    /// `None` when this ecosystem cannot be checked here, `Some(None)` when the
    /// package is not installed.
    fn package(&self, language: Language, name: &str, file: &str) -> Option<Option<PathBuf>> {
        match language {
            Language::Script => {
                let roots: Vec<PathBuf> = above(&self.repo, file).map(|dir| dir.join("node_modules")).filter(|dir| dir.is_dir()).collect();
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
                let Some((key, versions)) = self.crates.get_key_value(&key).or_else(|| self.crates.get_key_value(name)) else { return Some(None) };
                versions.iter().rev().find_map(|version| registry(key, version)).map(Some)
            }
            Language::Python => {
                let site = above(&self.repo, file).flat_map(|dir| [dir.join(".venv"), dir.join("venv")]).find_map(|dir| {
                    let versions = std::fs::read_dir(dir.join("lib")).ok()?;
                    versions.filter_map(Result::ok).map(|entry| entry.path().join("site-packages")).find(|path| path.is_dir())
                })?;
                module(&site, name)
            }
            Language::Go | Language::Config => None,
        }
    }

    /// Where a package keeps its names: its own folder, and the one that
    /// declares its types, such as `@types/react` for `react`.
    fn dirs(&self, language: Language, name: &str, file: &str) -> Vec<PathBuf> {
        let typed = (language == Language::Script).then(|| format!("@types/{}", name.trim_start_matches('@').replace('/', "__")));
        [Some(name.to_owned()), typed].into_iter().flatten().filter_map(|name| self.package(language, &name, file)?).collect()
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
        let npm = item.file.ends_with("package.json");
        let found = if npm {
            let manifest = self.package(Language::Script, name, &item.file).flatten().map(|dir| dir.join("package.json"));
            let text = manifest.and_then(|manifest| std::fs::read_to_string(manifest).ok()).unwrap_or_default();
            serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|json| json["version"].as_str().map(str::to_owned)).into_iter().collect()
        } else if item.file.ends_with(".toml") {
            self.crates.get(name).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        let fits: Vec<Option<bool>> = found.iter().map(|version| fits(&item.claim.text, version, npm)).collect();
        match (fits.iter().position(|fits| *fits == Some(true)), found.last()) {
            (Some(at), _) => Verdict::Holds(format!("{name} {}", found[at])),
            (None, Some(version)) if fits.iter().all(Option::is_some) => Verdict::Missing(format!("{name} {version} is installed")),
            _ => Verdict::Open,
        }
    }
}

/// Whether a version lies in a range, or `None` for one that says something
/// else, such as `latest` or `workspace:*`.
fn fits(range: &str, version: &str, npm: bool) -> Option<bool> {
    let version = Version::parse(version).ok()?;
    let mut any = false;
    for part in range.split("||") {
        let part = part.split_once(" - ").map_or_else(|| part.to_owned(), |(from, to)| format!(">={} <={}", from.trim(), to.trim()));
        let mut bounds: Vec<String> = Vec::new();
        for word in part.split([' ', ',']).filter(|word| !word.is_empty()) {
            // `>= 18` is one bound.
            match bounds.last_mut().filter(|last| last.ends_with(['<', '>', '=', '^', '~'])) {
                Some(last) => last.push_str(word),
                // npm reads `1.2` as any 1.2, Cargo as `^1.2`.
                None if npm && word.starts_with(|c: char| c.is_ascii_digit()) => bounds.push(format!("={}", word.trim_end_matches(".x").trim_end_matches(".*"))),
                None => bounds.push(word.to_owned()),
            }
        }
        any |= VersionReq::parse(&bounds.join(", ")).ok()?.matches(&version);
    }
    Some(any)
}

/// A Python module among the installed ones: a folder, a file, a compiled
/// library, or a project that is linked from its own folder.
fn module(site: &Path, name: &str) -> Option<Option<PathBuf>> {
    let entries: Vec<PathBuf> = std::fs::read_dir(site).ok()?.filter_map(Result::ok).map(|entry| entry.path()).collect();
    let named = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let compiled = |path: &&PathBuf| named(path).starts_with(&format!("{name}.")) && path.extension().is_some_and(|end| end == "so" || end == "pyd");
    let inside = |dir: &Path| [dir.join(name), dir.join(format!("{name}.py")), dir.join(format!("{name}.pyi"))].into_iter().find(|path| path.exists());
    let linked = || {
        let links = entries.iter().filter(|path| path.extension().is_some_and(|end| end == "pth")).filter_map(|path| std::fs::read_to_string(path).ok());
        links.flat_map(|text| text.lines().map(PathBuf::from).collect::<Vec<_>>()).filter(|dir| dir.is_absolute()).find_map(|dir| inside(&dir))
    };
    let found = inside(site).or_else(|| entries.iter().find(compiled).cloned()).or_else(linked);
    // An editable install may load its modules through code of its own.
    let hooked = |path: &PathBuf| named(path).starts_with("__editable__") && std::fs::read_to_string(path).is_ok_and(|text| holds(&text, name));
    if found.is_none() && entries.iter().any(hooked) { None } else { Some(found) }
}

/// Whether a Python package may have a name that its text does not show.
fn hidden(dir: &Path, name: &str) -> bool {
    WalkBuilder::new(dir).standard_filters(false).build().filter_map(Result::ok).any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|end| end == "so" || end == "pyd") || path.file_stem().is_some_and(|stem| stem == name)
    })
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
            // What a package depends on is not its own.
            .filter_entry(|entry| entry.depth() == 0 || entry.file_name() != "node_modules")
            .build()
            .filter_map(Result::ok)
            .filter(|entry| extensions.iter().any(|end| entry.path().to_string_lossy().ends_with(end)))
            .take(MAX_FILES)
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .collect()
    };
    let typed = files(&[".d.ts", ".d.mts", ".d.cts", ".rs", ".py", ".pyi"]);
    if typed.is_empty() { files(&[".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx", ".mts"]) } else { typed }
}

fn locked_crates(repo: &Path) -> HashMap<String, Vec<String>> {
    let text = std::fs::read_to_string(repo.join("Cargo.lock")).unwrap_or_default();
    let field = |block: &str, key: &str| block.lines().find_map(|line| line.strip_prefix(key)?.trim().strip_prefix("= ")).map(|value| value.trim_matches('"').to_owned());
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (name, version) in text.split("[[package]]").filter_map(|block| Some((field(block, "name")?, field(block, "version")?))) {
        out.entry(name).or_default().push(version);
    }
    out
}

fn registry(name: &str, version: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cargo"), PathBuf::from);
    let indexes = std::fs::read_dir(home.join("registry/src")).ok()?;
    indexes.filter_map(Result::ok).map(|entry| entry.path().join(format!("{name}-{version}"))).find(|dir| dir.is_dir())
}

/// Every name the repository's own code declares.
pub fn declared_in(repo: &Path) -> HashSet<String> {
    // A new project may not ignore its packages yet, and those are not its own code.
    let packages = |name: &std::ffi::OsStr| ["node_modules", ".venv", "venv", "target"].iter().any(|dir| name == *dir);
    let (send, receive) = std::sync::mpsc::channel::<HashSet<String>>();
    WalkBuilder::new(repo).filter_entry(move |entry| !packages(entry.file_name())).build_parallel().run(|| {
        let send = send.clone();
        Box::new(move |entry| {
            let code = entry.ok().filter(|entry| !matches!(language(&entry.path().to_string_lossy()), None | Some(Language::Config)) && entry.path().is_file());
            if let Some(code) = code.and_then(|entry| std::fs::read_to_string(entry.path()).ok()) {
                // The receiver outlives the walk.
                send.send(declared(&code).map(str::to_owned).collect()).expect("someone listens");
            }
            WalkState::Continue
        })
    });
    drop(send);
    receive.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claim::Claim;
    use crate::origin::Origin;

    fn item(class: Class, text: &str, of: Option<&str>, file: &str) -> Traced {
        Traced { claim: Claim { class, text: text.into(), of: of.map(Into::into) }, file: file.into(), also: Vec::new(), origin: Origin::Heart, ran: false }
    }

    #[test]
    fn a_path_inside_a_package_is_checked_too() {
        let repo = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = repo.path().join("node_modules").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("hono/package.json", r#"{"exports":{".":{"types":"./index.d.ts"},"./cors":"./cors.js","./body-limit":"./limit.js"}}"#);
        write("hono/index.d.ts", "export declare class Hono {}");
        write("hono/cors.js", "");
        write("hono/limit.js", "");
        write("@types/aws-lambda/index.d.ts", "export interface Handler {}");
        let mut installed = Installed::new(repo.path());
        let limit = item(Class::Entry, "hono/limit", Some("hono"), "a.ts");
        assert_eq!(installed.check(&limit), Verdict::Missing("hono has no entry point hono/limit".into()));
        assert_eq!(installed.check(&item(Class::Entry, "hono/cors", Some("hono"), "a.ts")), Verdict::Holds("hono/cors".into()));
        assert_eq!(installed.check(&item(Class::Package, "aws-lambda", None, "a.ts")), Verdict::Holds("@types/aws-lambda".into()));
        assert_eq!(installed.check(&item(Class::Symbol, "Handler", Some("aws-lambda"), "a.ts")), Verdict::Holds("aws-lambda".into()));
        assert_eq!(installed.check(&item(Class::Symbol, "Handles", Some("aws-lambda"), "a.ts")), Verdict::Missing("not exported by aws-lambda".into()));
        assert_eq!(installed.hint(&item(Class::Entry, "hono/bodylimit", Some("hono"), "a.ts")).unwrap(), "hono has `hono/body-limit`");
    }

    #[test]
    fn python_packages_come_in_many_shapes() {
        let repo = tempfile::tempdir().unwrap();
        let site = repo.path().join(".venv/lib/python3.13/site-packages");
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(site.join("rich/__init__.py"), "def print(): ...");
        write(site.join("rich/box.py"), "");
        write(site.join("ujson.cpython-313-darwin.so"), "");
        write(site.join("linked.pth"), &format!("{}\n", repo.path().join("elsewhere").display()));
        write(repo.path().join("elsewhere/near/__init__.py"), "");
        write(site.join("__editable___far_finder.py"), "MAPPING = {'far': '/x/far'}");
        let mut installed = Installed::new(repo.path());
        let mut package = |name: &str| installed.check(&item(Class::Package, name, None, "a.py"));
        assert!(["rich", "ujson", "near"].into_iter().all(|name| matches!(package(name), Verdict::Holds(_))));
        assert_eq!([package("far"), package("pydantik")], [Verdict::Open, Verdict::Missing("not installed".into())]);
        let mut symbol = |name: &str| installed.check(&item(Class::Symbol, name, Some("rich"), "a.py"));
        assert_eq!([symbol("box"), symbol("boxes")], [Verdict::Open, Verdict::Missing("not in rich".into())]);
    }

    #[test]
    fn versions_fit_a_range_or_do_not() {
        for (range, version, npm, wanted) in [
            ("^0.30.0", "0.44.2", true, Some(false)),
            ("^4.10.0", "4.2.0", true, Some(false)),
            ("^4.1", "4.2.0", true, Some(true)),
            (">=18", "19.1.0", true, Some(true)),
            (">= 18 <19", "19.1.0", true, Some(false)),
            ("^3.0.0 || ^4.0.0", "4.0.0", true, Some(true)),
            ("1.2.0 - 2", "2.4.0", true, Some(true)),
            ("4.x", "4.9.1", true, Some(true)),
            ("4.1.0", "4.2.0", true, Some(false)),
            ("4.1.0", "4.2.0", false, Some(true)),
            ("1", "1.0.230", false, Some(true)),
            ("latest", "4.2.0", true, None),
            ("workspace:*", "4.2.0", true, None),
        ] {
            assert_eq!(fits(range, version, npm), wanted, "{range} {version}");
        }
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
    fn types_may_live_in_a_package_of_their_own() {
        let repo = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = repo.path().join("node_modules").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("react/index.js", "exports.useState = () => {};");
        write("@types/react/index.d.ts", "export = React;\ndeclare namespace React { interface FormEvent {} }\n");
        write("@acme/ui/index.js", "exports.Box = 1;");
        write("@types/acme__ui/index.d.ts", "export interface BoxProps {}\n");
        let mut installed = Installed::new(repo.path());
        let mut check = |name: &str, of: &str| installed.check(&item(Class::Symbol, name, Some(of), "a.ts"));
        assert!(matches!(check("useState", "react"), Verdict::Holds(_)));
        assert!(matches!(check("FormEvent", "react"), Verdict::Holds(_)));
        assert!(matches!(check("BoxProps", "@acme/ui"), Verdict::Holds(_)));
        assert_eq!(check("Nothing", "react"), Verdict::Open);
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
