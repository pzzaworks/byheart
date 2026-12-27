//! Checks what was written by heart against what is installed.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ignore::{WalkBuilder, WalkState};
use regex::Regex;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::changed::mention;
use crate::calls::Misfit;
use crate::cargo::{Dep, Lock, deps, manifest, plainly, registry};
use crate::claim::{Class, Language, claims, comes_with_python, inline, language, package};
use crate::exports::{Entry, entries, entry, exporters, for_one_runtime, left_out, names, near, plain};
use crate::go::{calls as go_calls, paths as go};
use crate::origin::{Origin, Traced, declared, holds};
use crate::own::{above, owns};
use crate::python::{calls, paths as python};
use crate::rust::members::{self, Around};
use crate::rust::paths::{End, Paths, paths};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// A crate that was looked for, if it can be read.
type Known = Option<Rc<Paths>>;
/// The same for a Python package.
type Module = Option<Rc<python::Paths>>;
/// What code of Go in a folder can import, if it is in a module.
type Imports = Option<Rc<go::Paths>>;

pub struct Installed {
    repo: PathBuf,
    /// What each Cargo.lock names, by the folder it stands in.
    locks: RefCell<HashMap<PathBuf, Rc<Lock>>>,
    text: HashMap<PathBuf, Vec<String>>,
    listed: HashMap<(PathBuf, String), Option<BTreeSet<String>>>,
    /// The crates that code in a folder names.
    crates: RefCell<HashMap<(PathBuf, String), Known>>,
    /// The Python packages that code in a folder imports.
    modules: RefCell<HashMap<(PathBuf, String), Module>>,
    /// What the Go files of a folder take from others.
    imports: RefCell<HashMap<PathBuf, Imports>>,
}

impl Installed {
    pub fn new(repo: &Path) -> Self {
        Self { repo: repo.to_path_buf(), locks: RefCell::default(), text: HashMap::new(), listed: HashMap::new(), crates: RefCell::default(), modules: RefCell::default(), imports: RefCell::default() }
    }

    /// The verdict on one claim, seen from the file that makes it.
    pub fn check(&mut self, item: &Traced) -> Verdict {
        let verdict = self.find(item);
        let path = match item.claim.class {
            Class::Symbol => item.claim.of.as_deref(),
            Class::Entry => Some(item.claim.text.as_str()),
            _ => None,
        };
        // A path that exists fails all the same when it needs what is not here.
        let Some(path) = path.filter(|_| matches!(verdict, Verdict::Holds(_)) && language(&item.file) == Some(Language::Script)) else { return verdict };
        match self.absent(path, &item.file).first().filter(|_| self.runs(path, &item.file)) {
            Some(other) => Verdict::Missing(format!("needs {other}, which is not installed")),
            None => verdict,
        }
    }

    fn find(&mut self, item: &Traced) -> Verdict {
        let claim = &item.claim;
        let Some(language) = language(&item.file) else { return Verdict::Open };
        if language == Language::Go {
            return self.import(item);
        }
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
                if language == Language::Rust {
                    return self.path(item, of);
                }
                if language == Language::Python && let Some(modules) = self.modules(&item.file, of) {
                    return match modules.end(of, &claim.text) {
                        python::End::Open => Verdict::Holds(of.to_owned()),
                        // Who writes it below `try` or `if` knows that it may not be there.
                        python::End::Closed(why) if !std::fs::read_to_string(self.repo.join(&item.file)).is_ok_and(|code| guarded(&code, of)) => Verdict::Missing(why),
                        _ => Verdict::Open,
                    };
                }
                if language == Language::Python && comes_with_python(of.split('.').next().unwrap_or(of)) {
                    return Verdict::Open;
                }
                let name = match language {
                    Language::Script => package(of).unwrap_or(of),
                    Language::Python => of.split('.').next().unwrap_or(of),
                    _ => of,
                };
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
                            if let Some(names) = self.listed.entry((file, of.to_owned())).or_insert_with_key(|(file, of)| names(file, of)) {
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

    /// Whether what Go code takes from a package is there.
    fn import(&self, item: &Traced) -> Verdict {
        let (Some(paths), file) = (self.imports(&item.file), self.repo.join(&item.file)) else { return Verdict::Open };
        let end = match (item.claim.class, item.claim.of.as_deref()) {
            (Class::Package, _) => paths.import(&file, &item.claim.text),
            (Class::Symbol, Some(of)) => paths.name(&file, of, &item.claim.text),
            _ => go::End::Unsure,
        };
        match end {
            go::End::Open(module) => Verdict::Holds(module),
            go::End::Closed(why) => Verdict::Missing(why),
            go::End::Unsure => Verdict::Open,
        }
    }

    fn imports(&self, file: &str) -> Imports {
        let folder = self.repo.join(file).parent()?.to_path_buf();
        self.imports.borrow_mut().entry(folder).or_insert_with_key(|folder| crate::go::fits(folder).then(|| Rc::new(go::paths(folder)))).clone()
    }

    /// Follows a Rust path through its crate, as the compiler would.
    fn path(&self, item: &Traced, of: &str) -> Verdict {
        let Some((krate, path)) = self.route(item, of) else { return Verdict::Open };
        match krate.end(&path) {
            End::Open(features) if features.is_empty() => Verdict::Holds(label(&krate.dir())),
            // Such code may only be there while the feature is on.
            End::Open(_) if std::fs::read_to_string(self.repo.join(&item.file)).is_ok_and(|code| code.contains("feature =")) => Verdict::Open,
            End::Open(features) => {
                let list = features.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
                Verdict::Missing(format!("needs the feature {list} of {}, which is not on in Cargo.toml", krate.name()))
            }
            End::Closed { at, private } => {
                let path = [&[of.split("::").next().unwrap_or(of).to_owned()], &path[..=at]].concat().join("::");
                Verdict::Missing(if private { format!("`{path}` is private in {}", krate.name()) } else { format!("{} has no `{path}`", krate.name()) })
            }
            End::Unsure => Verdict::Open,
        }
    }

    /// The crate that a Rust name leads into, and the way inside.
    fn route(&self, item: &Traced, of: &str) -> Option<(Rc<Paths>, Vec<String>)> {
        let mut parts = of.split("::");
        let name = parts.next()?;
        Some((self.krate(&item.file, name)?, parts.map(str::to_owned).chain([item.claim.text.clone()]).collect()))
    }

    /// The crate that code in a file finds under a name.
    fn krate(&self, file: &str, name: &str) -> Option<Rc<Paths>> {
        let folder = self.repo.join(file).parent()?.to_path_buf();
        self.crates.borrow_mut().entry((folder, name.to_owned())).or_insert_with_key(|(folder, name)| paths(folder, name).map(Rc::new)).clone()
    }

    /// The calls in a file that do not fit what is installed, on the lines that
    /// are `wanted`. Those of JavaScript are left to its compiler.
    pub fn misfits(&self, file: &str, wanted: &dyn Fn(usize) -> bool) -> Vec<Misfit> {
        let Ok(code) = std::fs::read_to_string(self.repo.join(file)) else { return Vec::new() };
        let found = match language(file) {
            Some(Language::Python) => calls::unfit(&code, &|module| self.modules(file, module).filter(|_| !owns(&self.repo, Language::Python, module, file)), wanted),
            Some(Language::Rust) => {
                let texts = std::cell::OnceCell::new();
                let around = Around {
                    open: &|name| if owns(&self.repo, Language::Rust, name, file) { None } else { self.krate(file, name) },
                    has: &|pattern| {
                        let pattern = Regex::new(pattern).expect("a valid pattern");
                        texts.get_or_init(|| self.sources(file)).iter().any(|text: &String| pattern.is_match(text))
                    },
                };
                members::unfit(&code, &around, wanted)
            }
            Some(Language::Go) => self.imports(file).map(|paths| go_calls::unfit(&self.repo.join(file), &code, &paths, wanted)).unwrap_or_default(),
            _ => Vec::new(),
        };
        found.into_iter().map(|one| Misfit { file: file.to_owned(), line: one.line, name: one.name, why: one.why, subagent: None }).collect()
    }

    /// What a file of Go names that its packages do not have. The names stand all
    /// over the code, so they are told like calls, with their lines.
    pub fn strangers(&mut self, file: &str) -> Vec<Misfit> {
        let Some(code) = (language(file) == Some(Language::Go)).then(|| std::fs::read_to_string(self.repo.join(file)).ok()).flatten() else { return Vec::new() };
        let mut out = Vec::new();
        for (claim, line) in inline(file, &code) {
            let item = Traced { claim, file: file.to_owned(), also: Vec::new(), origin: Origin::Heart, ran: false };
            if let Verdict::Missing(why) = self.check(&item) {
                let hint = self.hint(&item).map(|hint| format!(". {hint}")).unwrap_or_default();
                let name = item.claim.of.map_or(item.claim.text.clone(), |of| format!("{} ({of})", item.claim.text));
                out.push(Misfit { file: file.to_owned(), line, name, why: why + &hint, subagent: None });
            }
        }
        out
    }

    /// The Rust code of the project around a file.
    fn sources(&self, file: &str) -> Vec<String> {
        let top = above(&self.repo, file).filter(|dir| dir.join("Cargo.toml").is_file()).last().unwrap_or_else(|| self.repo.clone());
        WalkBuilder::new(top).filter_entry(|entry| entry.file_name() != "target").build().filter_map(Result::ok).map(|entry| entry.into_path()).filter(|path| path.extension().is_some_and(|end| end == "rs")).filter_map(|path| std::fs::read_to_string(path).ok()).collect()
    }

    /// The installed package that a Python path starts in.
    fn modules(&self, file: &str, of: &str) -> Option<Rc<python::Paths>> {
        let folder = self.repo.join(file).parent()?.to_path_buf();
        let first = of.split('.').next()?.to_owned();
        self.modules.borrow_mut().entry((folder, first)).or_insert_with_key(|(folder, first)| python::paths(folder, first).map(Rc::new)).clone()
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
        if let (Class::Symbol, Some(of), Some(Language::Rust)) = (item.claim.class, item.claim.of.as_deref(), language(&item.file)) {
            let (krate, path) = self.route(item, of)?;
            let End::Closed { at, .. } = krate.end(&path) else { return None };
            return krate.hint(of.split("::").next()?, &path, at).or_else(|| mention(&krate.dir(), &path[at]).map(|line| format!("Its changelog says: {line}")));
        }
        if let (Class::Symbol, Some(of), Some(Language::Python)) = (item.claim.class, item.claim.of.as_deref(), language(&item.file)) {
            return self.modules(&item.file, of)?.hint(of, &item.claim.text);
        }
        if language(&item.file) == Some(Language::Go) {
            let paths = self.imports(&item.file)?;
            return match item.claim.of.as_deref() {
                Some(of) => paths.other_name(of, &item.claim.text),
                None => paths.other_path(&item.claim.text),
            };
        }
        let of = item.claim.of.as_deref().filter(|_| matches!(item.claim.class, Class::Symbol | Class::Entry) && language(&item.file) == Some(Language::Script))?;
        let name = package(of).unwrap_or(of);
        let dir = self.package(Language::Script, name, &item.file)??;
        let quoted = |list: Vec<String>| list.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ");
        if item.claim.class == Class::Entry {
            let close = near(&entries(&dir, name), &item.claim.text);
            return (!close.is_empty()).then(|| format!("{name} has {}", quoted(close)));
        }
        let own = exporters(&dir, name, &item.claim.text);
        // The path is right, so there is no other one to name.
        if own.iter().any(|path| path == of) {
            return None;
        }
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
            let needs = quoted(self.absent(&found[0], &item.file));
            let needs = if needs.is_empty() { needs } else { format!(", which needs {needs}, and that is not installed") };
            return Some(format!("It is exported by {}{needs}", quoted(found)));
        }
        let Entry::Types(file) = entry(&dir, of[name.len()..].trim_start_matches('/')) else { return None };
        let close = near(&names(&file, of)?, &item.claim.text);
        if close.is_empty() { mention(&dir, &item.claim.text).map(|line| format!("Its changelog says: {line}")) } else { Some(format!("{of} has {}", quoted(close))) }
    }

    /// Whether the file loads this path when it runs, not only its types.
    fn runs(&self, path: &str, file: &str) -> bool {
        let code = std::fs::read_to_string(self.repo.join(file)).unwrap_or_default();
        let imports = Regex::new(&format!(r#"(?m)^\s*(import|export)\b([^;"']*)["']{}["']"#, regex::escape(path))).expect("a valid pattern");
        let typed = |names: &str| names.starts_with("type ") || names.strip_prefix('{').is_some_and(|names| names.split(['}', ',']).map(str::trim).filter(|name| !name.is_empty() && *name != "from").all(|name| name.starts_with("type ")));
        imports.captures_iter(&code).any(|hit| !typed(hit[2].trim_start()))
    }

    /// What an import path needs besides its own package and does not find here.
    fn absent(&self, path: &str, file: &str) -> Vec<String> {
        let name = package(path).unwrap_or(path);
        let Some(Some(dir)) = self.package(Language::Script, name, file) else { return Vec::new() };
        // The package looks for it from its own folder, which pnpm keeps elsewhere.
        let home = dir.canonicalize().unwrap_or_default();
        let beside = |other: &str| home.ancestors().any(|above| above.join("node_modules").join(other).is_dir());
        left_out(&dir, path[name.len()..].trim_start_matches('/')).into_iter().filter(|other| !beside(other) && matches!(self.package(Language::Script, other, file), Some(None))).collect()
    }

    /// The installed packages from the same family as `name`: `@hono/...` for `hono`.
    fn kin(&self, name: &str, file: &str) -> BTreeSet<String> {
        let family = name.trim_start_matches('@').split('/').next().unwrap_or_default();
        let scopes = above(&self.repo, file).map(|dir| dir.join(format!("node_modules/@{family}")));
        let scoped = scopes.filter_map(|scope| std::fs::read_dir(scope).ok()).flatten().filter_map(Result::ok).map(|entry| format!("@{family}/{}", entry.file_name().to_string_lossy()));
        scoped.chain([family.to_owned()]).filter(|other| other != name && plain(other)).collect()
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
                let lock = self.lock(file)?;
                let manifests: Vec<(PathBuf, Option<serde_json::Value>)> = above(&self.repo, file).filter(|dir| dir.join("Cargo.toml").is_file()).map(|dir| (dir.clone(), manifest(&dir))).collect();
                let asked: Vec<Dep> = manifests.iter().filter_map(|(dir, own)| Some(deps(own.as_ref()?, dir, None))).flatten().collect();
                let renamed = asked.iter().filter(|item| plainly(&item.name) == name).find_map(|item| lock.find(&item.of));
                match renamed.or_else(|| lock.find(name)) {
                    Some((name, versions)) => versions.iter().rev().find_map(|version| registry(name, version)).map(Some),
                    // A manifest that is being written may give it this name.
                    None if manifests.iter().any(|(_, own)| own.is_none()) => None,
                    // A library whose name cannot be read here may be this one.
                    None if asked.iter().any(|item| lock.libraries().absent.contains(&item.of)) => None,
                    None => Some(None),
                }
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

    /// The nearest lock file above a file. A Tauri app keeps its own below the
    /// root, and a session may have begun above several projects.
    fn lock(&self, file: &str) -> Option<Rc<Lock>> {
        let dir = above(&self.repo, file).find(|dir| dir.join("Cargo.lock").is_file())?;
        let mut locks = self.locks.borrow_mut();
        Some(locks.entry(dir).or_insert_with_key(|dir| Rc::new(Lock::read(dir))).clone())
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
            self.lock(&item.file).and_then(|lock| lock.versions.get(name).cloned()).unwrap_or_default()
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

/// Whether an import from this module stands in a block that may not run.
fn guarded(code: &str, module: &str) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let lines: Vec<&str> = code.lines().collect();
    let starts = format!("from {module} ");
    lines.iter().enumerate().filter(|(_, line)| line.trim_start().starts_with(&starts)).any(|(at, line)| {
        let mut depth = indent(line);
        lines[..at].iter().rev().filter(|line| !line.trim().is_empty()).any(|line| {
            let outer = indent(line) < depth;
            depth = depth.min(indent(line));
            outer && ["try", "except", "if ", "elif ", "else", "with "].iter().any(|word| line.trim_start().starts_with(word))
        })
    })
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
        assert_eq!([symbol("box"), symbol("boxes")], [Verdict::Holds("rich".into()), Verdict::Missing("rich has no `boxes`".into())]);
    }

    #[test]
    fn a_manifest_may_call_a_crate_as_it_likes() {
        let manifest = "[package]\nname = 'app'\npackage = 'no'\n\n[dependencies]\nplain = \"1\"\n# gone = { package = \"x\" }\none = { version = '1', package = 'first' } # why\ntwo.version = \"1\"\ntwo.package = \"second\"\nthree = { features = [\n  \"a\",\n], package = \"third\" }\n\"four\" = { workspace = true }\n\n[target.'cfg(unix)'.dev-dependencies.five]\nversion = \"1\"\npackage = \"fifth\"\n\n[features]\nsix = []\n\n[[bin]]\nname = \"seven\"\n\n[workspace.dependencies]\neight-a = { package=\"eighth\" }\n";
        let found: BTreeSet<(String, String)> = deps(&toml::from_str(manifest).unwrap(), Path::new(""), None).into_iter().map(|item| (item.name, item.of)).collect();
        let wanted = [("plain", "plain"), ("one", "first"), ("two", "second"), ("three", "third"), ("four", "four"), ("five", "fifth"), ("eight-a", "eighth")];
        assert_eq!(found, wanted.map(|(name, of)| (name.to_owned(), of.to_owned())).into());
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
    fn a_hint_says_what_else_the_path_needs() {
        let repo = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = repo.path().join("node_modules").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("mock/package.json", r#"{"exports":{".":{"types":"./index.d.ts","default":"./index.js"},"./graph":{"types":"./graph.d.ts","default":"./graph.js"}},"peerDependencies":{"graphs":">=1","tools":">=1"},"peerDependenciesMeta":{"graphs":{"optional":true},"tools":{"optional":true}}}"#);
        write("mock/index.d.ts", "export declare const http: string;");
        write("mock/index.js", "/**\n * import { a } from \"tools\";\n */\nexport const http = '';");
        write("mock/graph.d.ts", "import { Node } from \"graphs\";\nimport { Tool } from \"tools\";\nexport declare const graph: Node;");
        write("mock/graph.js", "import { parse } from \"graphs\";\nexport const graph = parse();");
        let hint = || Installed::new(repo.path()).hint(&item(Class::Symbol, "graph", Some("mock"), "a.ts")).unwrap();
        assert_eq!(hint(), "It is exported by `mock/graph`, which needs `graphs`, and that is not installed", "only the types ask for the tools");
        let check = |code: &str| {
            std::fs::write(repo.path().join("a.ts"), code).unwrap();
            Installed::new(repo.path()).check(&item(Class::Symbol, "graph", Some("mock/graph"), "a.ts"))
        };
        assert_eq!(check("import { type graph } from 'mock/graph';\n"), Verdict::Holds("mock/graph".into()));
        assert_eq!(Installed::new(repo.path()).hint(&item(Class::Symbol, "graph", Some("mock/graph"), "a.ts")), None, "the path is right");
        assert_eq!(check("import { graph } from 'mock/graph';\n"), Verdict::Missing("needs graphs, which is not installed".into()));
        assert_eq!(check("import type { graph } from 'mock/graph';\n"), Verdict::Holds("mock/graph".into()), "types load nothing");
        write("graphs/package.json", "{}");
        assert_eq!(hint(), "It is exported by `mock/graph`");
        assert_eq!(check("import { graph } from 'mock/graph';\n"), Verdict::Holds("mock/graph".into()));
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
        write("@types/react/index.d.ts", "export = React;\ndeclare namespace React { function useState(): void; interface FormEvent {} }\n");
        write("@acme/ui/index.js", "exports.Box = 1;");
        write("@types/acme__ui/index.d.ts", "export interface BoxProps {}\n");
        let mut installed = Installed::new(repo.path());
        let mut check = |name: &str, of: &str| installed.check(&item(Class::Symbol, name, Some(of), "a.ts"));
        assert!(matches!(check("useState", "react"), Verdict::Holds(_)));
        assert!(matches!(check("FormEvent", "react"), Verdict::Holds(_)));
        assert!(matches!(check("BoxProps", "@acme/ui"), Verdict::Holds(_)));
        assert_eq!(check("Nothing", "react"), Verdict::Missing("not exported by react".into()));
        assert_eq!(check("useState", "react"), Verdict::Holds("react".into()));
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
