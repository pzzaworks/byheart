//! Crates as Cargo sees them: which ones a manifest asks for, which versions
//! the lock file chose, where their code is, and which features are on.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ignore::WalkBuilder;
use semver::{Version, VersionReq};
use serde_json::Value;

use crate::parts::Part;
use crate::rust::gates::Cfg;

/// The crates of a Cargo.lock.
#[derive(Default)]
pub struct Lock {
    /// The locked versions of every crate, the newest last.
    pub versions: HashMap<String, Vec<String>>,
    crates: Vec<Locked>,
    libraries: OnceCell<Libraries>,
}

struct Locked {
    name: String,
    version: String,
    /// Where it comes from. A crate of the workspace has none.
    source: Option<String>,
    /// `name`, or `name version` when there are several.
    needs: Vec<String>,
}

/// What code calls each locked crate, where it says so itself.
#[derive(Default)]
pub struct Libraries {
    /// The crate behind each library name.
    crates: HashMap<String, String>,
    /// The crates that are not on this machine.
    pub absent: HashSet<String>,
}

impl Lock {
    pub fn read(dir: &Path) -> Self {
        Self::parse(&crate::fence::text(dir.join("Cargo.lock")).unwrap_or_default())
    }

    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        for block in text.split("[[package]]") {
            let (Some(name), Some(version)) = (field(block, "name"), field(block, "version")) else { continue };
            out.versions.entry(name.clone()).or_default().push(version.clone());
            let needs = block.split_once("dependencies = [").and_then(|(_, rest)| rest.split_once(']')).map(|(list, _)| list.split(',').map(|need| unquoted(need).to_owned()).filter(|need| !need.is_empty()).collect());
            out.crates.push(Locked { name, version, source: field(block, "source"), needs: needs.unwrap_or_default() });
        }
        out
    }

    /// A crate by the name that code or a manifest gives it.
    pub fn find(&self, name: &str) -> Option<(&String, &Vec<String>)> {
        let by = |name: &str| self.versions.get_key_value(name);
        by(&name.replace('_', "-")).or_else(|| by(name)).or_else(|| by(self.libraries().crates.get(name)?))
    }

    /// Reading a manifest for every crate waits until a name is not a crate's.
    pub fn libraries(&self) -> &Libraries {
        self.libraries.get_or_init(|| {
            let mut out = Libraries::default();
            for (name, versions) in &self.versions {
                let Some(dir) = versions.iter().rev().find_map(|version| registry(name, version)) else {
                    out.absent.insert(name.clone());
                    continue;
                };
                let manifest = crate::fence::text(dir.join("Cargo.toml")).unwrap_or_default();
                let library = manifest.split("\n[").find_map(|table| field(table.strip_prefix("lib]")?, "name"));
                out.crates.extend(library.map(|library| (library, name.clone())));
            }
            out
        })
    }

    fn of(&self, name: &str, version: &str) -> Option<&Locked> {
        self.crates.iter().find(|locked| locked.name == name && locked.version == version)
    }
}

/// The value of `key = "value"` in one table of a manifest or a lock file.
fn field(table: &str, key: &str) -> Option<String> {
    table.lines().find_map(|line| line.strip_prefix(key)?.trim().strip_prefix('=')).map(|value| unquoted(value).to_owned())
}

fn unquoted(text: &str) -> &str {
    text.trim().trim_matches(['"', '\''])
}

fn home() -> PathBuf {
    std::env::var_os("CARGO_HOME").map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cargo"), PathBuf::from)
}

/// Where the downloaded crates are, one folder for each registry.
fn indexes() -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(home().join("registry/src")).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path())
}

pub fn registry(name: &str, version: &str) -> Option<PathBuf> {
    indexes().map(|index| index.join(format!("{name}-{version}"))).find(|dir| dir.is_dir())
}

/// The versions of a crate that were downloaded, the newest first.
fn downloaded(name: &str) -> Vec<Version> {
    let entries = indexes().filter_map(|index| std::fs::read_dir(index).ok()).flatten().filter_map(Result::ok);
    let mut out: Vec<Version> = entries.filter_map(|entry| Version::parse(entry.file_name().to_str()?.strip_prefix(name)?.strip_prefix('-')?).ok()).collect();
    out.sort_by(|a, b| b.cmp(a));
    out
}

/// The folder of a crate that comes from a Git repository.
fn checkout(name: &str, source: &str) -> Option<PathBuf> {
    let (url, commit) = source.strip_prefix("git+")?.split_once('#')?;
    let url = url.split('?').next()?.trim_end_matches('/');
    let repository = url.rsplit('/').next()?.trim_end_matches(".git");
    let clones = std::fs::read_dir(home().join("git/checkouts")).ok()?.filter_map(Result::ok);
    let ours = clones.filter(|entry| entry.file_name().to_str().and_then(|dir| dir.rsplit_once('-')).is_some_and(|(before, _)| before == repository));
    let commits = ours.filter_map(|entry| std::fs::read_dir(entry.path()).ok()).flatten().filter_map(Result::ok);
    commits.filter(|entry| entry.file_name().to_str().is_some_and(|short| !short.is_empty() && commit.starts_with(short))).find_map(|entry| within(&entry.path(), 5).find(|dir| manifest(dir).is_some_and(|own| own["package"]["name"] == name)))
}

/// The folders with a manifest in and below this one.
fn within(dir: &Path, depth: usize) -> impl Iterator<Item = PathBuf> + use<> {
    let foreign = |name: &std::ffi::OsStr| name == "node_modules" || name == "target" || name.to_string_lossy().starts_with('.');
    let walk = WalkBuilder::new(dir).standard_filters(false).max_depth(Some(depth)).sort_by_file_name(|a, b| a.cmp(b)).filter_entry(move |entry| entry.depth() == 0 || !foreign(entry.file_name())).build();
    walk.filter_map(Result::ok).filter(|entry| entry.file_name() == "Cargo.toml").filter_map(|entry| Some(entry.path().parent()?.to_path_buf()))
}

pub fn manifest(dir: &Path) -> Option<Value> {
    toml::from_str(&crate::fence::text(dir.join("Cargo.toml")).ok()?).ok()
}

/// `-` and `_` are the same in the name of a crate.
pub fn plainly(name: &str) -> String {
    name.replace('-', "_")
}

/// A crate that a manifest asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dep {
    /// What code calls it.
    pub name: String,
    /// What it is called where it comes from.
    pub of: String,
    range: Option<String>,
    features: Vec<String>,
    default: bool,
    optional: bool,
    path: Option<PathBuf>,
    /// The table it stands in: `dependencies`, or for tests or a build script.
    table: String,
    target: Option<String>,
}

/// Whether a `[target.'...']` is surely for another system.
fn foreign(target: &str) -> bool {
    Cfg::of_target(target).is_some_and(|cfg| cfg.holds(&|_| false) == Some(false))
}

const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

fn texts(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// The dependencies in a manifest. `root` is that of its workspace, which has
/// what stands behind `workspace = true`.
pub fn deps(manifest: &Value, dir: &Path, root: Option<(&Value, &Path)>) -> Vec<Dep> {
    let one = |name: &str, value: &Value, table: &str, target: Option<&str>| {
        let shared = root.filter(|_| value["workspace"] == true).map(|(root, dir)| (&root["workspace"]["dependencies"][name], dir));
        let (from, dir) = shared.unwrap_or((value, dir));
        let mut features = texts(&from["features"]);
        if shared.is_some() {
            features.extend(texts(&value["features"]));
        }
        let default = |value: &Value| value["default-features"].as_bool().or(value["default_features"].as_bool());
        Dep {
            name: name.to_owned(),
            of: from["package"].as_str().unwrap_or(name).to_owned(),
            range: from.as_str().or(from["version"].as_str()).map(str::to_owned),
            features,
            default: default(from).unwrap_or(true) || shared.is_some() && default(value) == Some(true),
            optional: value["optional"] == true,
            path: from["path"].as_str().map(|path| dir.join(path)),
            table: table.to_owned(),
            target: target.map(str::to_owned),
        }
    };
    let list = |tables: &Value, target: Option<&str>| -> Vec<Dep> { TABLES.iter().filter_map(|table| Some((table, tables[*table].as_object()?))).flat_map(|(table, map)| map.iter().map(|(name, value)| one(name, value, table, target))).collect() };
    let mut out = list(manifest, None);
    manifest["target"].as_object().into_iter().flatten().for_each(|(target, tables)| out.extend(list(tables, Some(target))));
    out.extend(manifest["workspace"]["dependencies"].as_object().into_iter().flatten().map(|(name, value)| one(name, value, "workspace", None)));
    out
}

type Id = (String, String);

pub struct Package {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub manifest: Value,
    deps: Vec<Dep>,
}

impl Package {
    /// Whether it depends on a crate that its code calls so.
    pub fn asks(&self, name: &str) -> bool {
        self.deps.iter().any(|dep| plainly(&dep.name) == plainly(name))
    }

    pub fn id(&self) -> Id {
        (self.name.clone(), self.version.clone())
    }

    /// What code calls it when nobody renames it.
    pub fn library(&self) -> String {
        plainly(self.manifest["lib"]["name"].as_str().unwrap_or(&self.name))
    }

    /// Whether its build script may write something with this name. One that
    /// reads nothing and has no help writes only what stands in it.
    pub fn may_write(&self, name: &str) -> bool {
        const READS: [&str; 7] = ["read_to_string", "read_dir", "fs::read", "File::open", "OpenOptions", "include_str", "include_bytes"];
        let script = self.dir.join(self.manifest["package"]["build"].as_str().unwrap_or("build.rs"));
        self.deps.iter().any(|dep| dep.table == "build-dependencies") || crate::fence::text(script).map_or(true, |text| text.contains(name) || READS.iter().any(|word| text.contains(word)))
    }

    /// The file that its library begins with.
    pub fn begins(&self) -> Option<PathBuf> {
        Some(self.dir.join(self.manifest["lib"]["path"].as_str().unwrap_or("src/lib.rs"))).filter(|path| path.is_file())
    }

    /// Whether it makes derives, attributes and macros that run code.
    pub fn makes_macros(&self) -> bool {
        self.manifest["lib"]["proc-macro"] == true || self.manifest["lib"]["proc_macro"] == true
    }

    /// The features one can turn on, with those that an optional crate gives.
    pub fn features(&self) -> BTreeSet<String> {
        let own = self.manifest["features"].as_object();
        let named: HashSet<String> = own.into_iter().flat_map(|map| map.values()).flat_map(texts).filter_map(|value| value.strip_prefix("dep:").map(str::to_owned)).collect();
        let optional = self.deps.iter().filter(|dep| dep.optional && !named.contains(&dep.name)).map(|dep| dep.name.clone());
        own.into_iter().flat_map(|map| map.keys().cloned()).chain(optional).filter(|name| name != "default").collect()
    }
}

/// Where a crate was asked for, and what that leads to.
pub struct Choice {
    pub package: Rc<Package>,
    /// The name to write in code.
    pub called: String,
    /// The crate of this project that asks for it, or none when it only comes
    /// with another one.
    by: Option<Rc<Package>>,
    /// It is a crate of this very project.
    pub own: bool,
    /// The other versions that are locked.
    pub others: Vec<String>,
    /// No lock file says so; it is the newest that was downloaded and fits.
    pub guessed: bool,
}

pub enum Answer {
    Here(Choice),
    /// It is locked, but its code is not on this machine.
    Away(String),
    No,
}

/// What turns a feature on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// What the project's own Cargo.toml says about the asked crate.
    Asked,
    /// Only another crate that is built along with it.
    Elsewhere,
    Off,
}

type On = HashMap<Id, BTreeSet<String>>;

/// A project with a Cargo.toml, and everything it is built from.
pub struct Project {
    /// The folder of the nearest manifest.
    dir: PathBuf,
    /// The folder with the lock file.
    pub root: PathBuf,
    /// Its crates, the one that was asked from first.
    members: Vec<Rc<Package>>,
    lock: Option<Lock>,
    packages: RefCell<HashMap<Id, Option<Rc<Package>>>>,
    all: OnceCell<On>,
}

/// The projects that code in this folder can belong to, nearest first. A Tauri
/// app keeps its own below the root, at most so many folders down.
pub fn projects(folder: &Path, depth: usize) -> impl Iterator<Item = Project> + use<> {
    let above: Vec<PathBuf> = folder.ancestors().filter(|dir| dir.join("Cargo.toml").is_file()).map(Path::to_path_buf).take(1).collect();
    let known = above.clone();
    let folder = folder.to_path_buf();
    // Looking through the folders below waits until the nearest has no answer.
    let below = std::iter::once_with(move || {
        let mut roots: Vec<PathBuf> = Vec::new();
        within(&folder, depth).filter(|dir| !known.contains(dir)).filter(|dir| dir.join("Cargo.lock").is_file() || !dir.ancestors().skip(1).take_while(|dir| dir.starts_with(&folder)).any(|dir| dir.join("Cargo.toml").is_file())).for_each(|dir| roots.push(dir));
        roots
    });
    above.into_iter().chain(below.flatten()).filter_map(|dir| Project::open(&dir))
}

/// The version of a crate that each crate in these folders was locked to, where
/// it asks for it itself.
pub fn parts(dirs: &[PathBuf], name: &str) -> Vec<Part> {
    let name = plainly(name);
    let mut out: Vec<Part> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    // Most manifests do not even mention it, and need not be understood.
    for dir in dirs.iter().filter(|dir| crate::fence::text(dir.join("Cargo.toml")).is_ok_and(|text| plainly(&text).contains(&name))) {
        let Some(project) = (if dir.canonicalize().is_ok_and(|dir| seen.contains(&dir)) { None } else { Project::open(dir) }) else { continue };
        for member in project.members.iter().filter(|member| dirs.contains(&member.dir)) {
            if seen.insert(member.dir.clone())
                && let Some((version, true)) = member.deps.iter().find(|dep| plainly(&dep.of) == name && dep.path.is_none()).and_then(|dep| project.version(member, dep))
            {
                out.push((member.dir.clone(), version));
            }
        }
    }
    out
}

/// The folders that a member pattern such as `crates/*` stands for.
fn matching(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    for part in pattern.split('/').filter(|part| !part.is_empty() && *part != ".") {
        out = match part.split_once('*') {
            None => out.into_iter().map(|dir| dir.join(part)).collect(),
            Some((before, after)) => {
                let fits = |name: &str| name.len() >= before.len() + after.trim_start_matches('*').len() && name.starts_with(before) && name.ends_with(after.trim_start_matches('*'));
                let inside = out.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().filter_map(Result::ok).map(|entry| entry.path());
                let mut found: Vec<PathBuf> = inside.filter(|path| path.is_dir() && path.file_name().is_some_and(|name| fits(&name.to_string_lossy()))).collect();
                found.sort();
                found
            }
        };
    }
    out
}

/// The workspace a crate belongs to: its folder and its manifest.
fn workspace(dir: &Path) -> Option<(PathBuf, Value)> {
    dir.ancestors().filter(|above| above.join("Cargo.toml").is_file()).find_map(|above| Some((above.to_path_buf(), manifest(above).filter(|own| own["workspace"].is_object())?))).filter(|(root, own)| {
        let inside = dir.strip_prefix(root).unwrap_or(dir);
        !texts(&own["workspace"]["exclude"]).iter().any(|path| inside.starts_with(path.trim_start_matches("./")))
    })
}

impl Project {
    fn open(dir: &Path) -> Option<Self> {
        let own = manifest(dir)?;
        // One with a lock file of its own is no part of what lies above.
        let above = if dir.join("Cargo.lock").is_file() { Some((dir.to_path_buf(), own.clone())) } else { workspace(dir) };
        let (root, top) = above.unwrap_or_else(|| (dir.to_path_buf(), own.clone()));
        let lock = root.join("Cargo.lock").is_file().then(|| Lock::read(&root));
        let mut project = Self { dir: dir.canonicalize().ok()?, root: root.clone(), members: Vec::new(), lock, packages: RefCell::default(), all: OnceCell::new() };
        let listed = texts(&top["workspace"]["members"]).into_iter().flat_map(|pattern| matching(&root, &pattern));
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut open: Vec<PathBuf> = [dir.to_path_buf(), root.clone()].into_iter().chain(listed).rev().collect();
        // A crate in a folder that a member asks for is one too.
        while let Some(dir) = open.pop() {
            let Ok(dir) = dir.canonicalize() else { continue };
            if !seen.insert(dir.clone()) {
                continue;
            }
            let Some(package) = project.read(&dir, true) else {
                open.extend(deps(&manifest(&dir).unwrap_or_default(), &dir, None).into_iter().filter_map(|dep| dep.path));
                continue;
            };
            open.extend(package.deps.iter().filter_map(|dep| dep.path.clone()));
            let package = Rc::new(package);
            project.packages.borrow_mut().insert(package.id(), Some(package.clone()));
            project.members.push(package);
        }
        Some(project)
    }

    /// A crate that nothing around it asks for, as `cargo add` would bring it.
    pub fn alone(dir: &Path) -> Option<(Self, Choice)> {
        let project = Self::open(dir)?;
        let package = project.stands()?;
        let choice = Choice { called: package.library(), package, by: None, own: false, others: Vec::new(), guessed: false };
        Some((project, choice))
    }

    /// Reads the crate in a folder. What was published has no workspace left.
    fn read(&self, dir: &Path, local: bool) -> Option<Package> {
        let manifest = manifest(dir)?;
        let name = manifest["package"]["name"].as_str()?.to_owned();
        let root = if local { workspace(dir) } else { None };
        let version = manifest["package"]["version"].as_str().or_else(|| root.as_ref()?.1["workspace"]["package"]["version"].as_str()).unwrap_or("0.0.0").to_owned();
        let deps = deps(&manifest, dir, root.as_ref().map(|(dir, manifest)| (manifest, dir.as_path()))).into_iter().filter(|dep| dep.table != "workspace").collect();
        Some(Package { name, version, dir: dir.to_path_buf(), manifest, deps })
    }

    fn load(&self, name: &str, version: &str) -> Option<Rc<Package>> {
        let id = (name.to_owned(), version.to_owned());
        if let Some(known) = self.packages.borrow().get(&id) {
            return known.clone();
        }
        let source = self.lock.as_ref().and_then(|lock| lock.of(name, version)).and_then(|locked| locked.source.clone()).unwrap_or_default();
        let vendored = || [self.root.join("vendor").join(name), self.root.join("vendor").join(format!("{name}-{version}"))].into_iter().find(|dir| manifest(dir).is_some_and(|own| own["package"]["version"] == version));
        let dir = if source.starts_with("git+") { checkout(name, &source) } else { registry(name, version) }.or_else(vendored);
        let package = dir.and_then(|dir| self.read(&dir, source.starts_with("git+"))).map(Rc::new);
        self.packages.borrow_mut().insert(id, package.clone());
        package
    }

    /// The version that a dependency of `from` was locked to, and whether that
    /// is certain.
    fn version(&self, from: &Package, dep: &Dep) -> Option<(String, bool)> {
        let range = dep.range.as_deref().and_then(|range| VersionReq::parse(range).ok());
        let fits = |version: &str| range.as_ref().is_none_or(|range| Version::parse(version).is_ok_and(|version| range.matches(&version)));
        let Some(lock) = &self.lock else { return downloaded(&dep.of).into_iter().map(|version| version.to_string()).find(|version| fits(version)).map(|version| (version, false)) };
        let versions = lock.versions.get(&dep.of);
        if let Some(own) = lock.of(&from.name, &from.version) {
            let needs: Vec<&str> = own.needs.iter().filter_map(|need| { let mut parts = need.split(' '); (parts.next() == Some(&dep.of)).then(|| parts.next()).map(|version| version.or_else(|| versions?.last().map(String::as_str)))? }).collect();
            if let Some(version) = needs.iter().rev().find(|version| fits(version)).or(needs.last()) {
                return Some(((*version).to_owned(), true));
            }
        }
        // The manifest may have changed since the lock file was written.
        let locked = versions.into_iter().flatten().rev().find(|version| fits(version)).cloned();
        let member = self.members.iter().any(|member| member.name == from.name);
        locked.filter(|_| member).map(|version| (version, true)).or_else(|| if member { downloaded(&dep.of).into_iter().map(|version| version.to_string()).find(|version| fits(version)).map(|version| (version, false)) } else { None })
    }

    fn follow(&self, from: &Package, dep: &Dep) -> Option<Rc<Package>> {
        if let Some(dir) = dep.path.as_ref().and_then(|path| path.canonicalize().ok()) {
            return self.members.iter().find(|member| member.dir == dir).cloned().or_else(|| self.read(&dir, true).map(Rc::new));
        }
        // A crate of the workspace may stand in for one of a registry.
        self.version(from, dep).and_then(|(version, _)| self.load(&dep.of, &version))
    }

    /// What code in `from` finds under this name.
    pub fn named(&self, from: &Package, name: &str) -> Option<Rc<Package>> {
        let name = plainly(name);
        let real = |dep: &&Dep| plainly(&dep.name) == name;
        // A library may have another name than its crate.
        let called = || from.deps.iter().filter(|dep| dep.name == dep.of).find_map(|dep| self.follow(from, dep).filter(|package| package.library() == name));
        from.deps.iter().filter(real).filter(|dep| dep.table != "build-dependencies").find_map(|dep| self.follow(from, dep)).filter(|package| from.deps.iter().any(|dep| plainly(&dep.name) == name && dep.name != dep.of) || package.library() == name).or_else(called)
    }

    /// The crate behind a name, seen from the crate that was asked from.
    pub fn find(&self, asked: &str) -> Answer {
        let asked = plainly(asked);
        let mut away = None;
        type Same<'a> = &'a dyn Fn(&Package, &Dep) -> bool;
        let library = |member: &Package, dep: &Dep| self.follow(member, dep).is_some_and(|package| package.library() == asked);
        let ways: [Same; 3] = [&|_, dep| plainly(&dep.name) == asked, &|_, dep| plainly(&dep.of) == asked, &library];
        for (at, member) in self.members.iter().enumerate() {
            // The crate that one stands in comes before what it depends on.
            if at == 0 && plainly(&member.name) == asked {
                break;
            }
            for (way, same) in ways.into_iter().enumerate() {
                let Some(dep) = member.deps.iter().find(|dep| same(member, dep)) else { continue };
                if let Some(package) = self.follow(member, dep) {
                    let guessed = dep.path.is_none() && self.version(member, dep).is_some_and(|(_, sure)| !sure);
                    let called = if dep.name == dep.of { package.library() } else { plainly(&dep.name) };
                    return Answer::Here(Choice { others: self.others(&package), own: self.owns(&package), package, called, by: Some(member.clone()), guessed });
                }
                away = away.or_else(|| Some(self.version(member, dep).map_or_else(|| dep.of.clone(), |(version, _)| format!("{} {version}", dep.of))));
                // This is what the name means here, and no other version of it.
                if way == 0 {
                    break;
                }
            }
        }
        if let Some(member) = self.members.iter().find(|member| plainly(&member.name) == asked || member.library() == asked) {
            return Answer::Here(Choice { package: member.clone(), called: member.library(), by: None, own: true, others: Vec::new(), guessed: false });
        }
        // The same crate in another version would only mislead.
        if let Some(which) = away {
            return Answer::Away(which);
        }
        if let Some((name, versions)) = self.lock.as_ref().and_then(|lock| lock.find(&asked)) {
            match versions.iter().rev().find_map(|version| self.load(name, version)) {
                Some(package) => return Answer::Here(Choice { called: package.library(), others: self.others(&package), package, by: None, own: false, guessed: false }),
                None => return Answer::Away(format!("{name} {}", versions.last().map(String::as_str).unwrap_or_default())),
            }
        }
        Answer::No
    }

    /// Whether the project asks for this crate only on other systems than this
    /// one, so that code which names it is not compiled here.
    pub fn elsewhere(&self, choice: &Choice) -> bool {
        let Some(by) = &choice.by else { return false };
        let mut same = by.deps.iter().filter(|dep| dep.of == choice.package.name).peekable();
        same.peek().is_some() && same.all(|dep| dep.target.as_deref().is_some_and(foreign))
    }

    /// Whether a feature of the project itself turns this one on.
    pub fn may_turn_on(&self, choice: &Choice, feature: &str) -> bool {
        let Some(by) = &choice.by else { return false };
        let names = by.deps.iter().filter(|dep| dep.of == choice.package.name).map(|dep| dep.name.as_str());
        let ways: Vec<String> = names.flat_map(|name| [format!("{name}/{feature}"), format!("{name}?/{feature}")]).collect();
        by.manifest["features"].as_object().into_iter().flatten().any(|(_, list)| texts(list).iter().any(|own| ways.contains(own)))
    }

    /// Whether every locked crate that needs this one is here, so that it is known
    /// which features they turn on.
    pub fn whole(&self, choice: &Choice) -> bool {
        let Some(lock) = &self.lock else { return false };
        let (name, both) = (&choice.package.name, format!("{} {}", choice.package.name, choice.package.version));
        let needs = |one: &&Locked| one.needs.iter().any(|need| need == name || need.starts_with(&both));
        lock.crates.iter().filter(needs).all(|one| one.source.is_none() || self.load(&one.name, &one.version).is_some())
    }

    /// The same crate in another version, where that was downloaded.
    pub fn instead(&self, choice: Choice, version: &str) -> Option<Choice> {
        Some(Choice { package: self.load(&choice.package.name, version)?, ..choice })
    }

    fn owns(&self, package: &Package) -> bool {
        self.members.iter().any(|member| member.dir == package.dir)
    }

    fn others(&self, package: &Package) -> Vec<String> {
        self.lock.as_ref().and_then(|lock| lock.versions.get(&package.name)).into_iter().flatten().filter(|version| **version != package.version).cloned().collect()
    }

    /// The crates that this project asks for itself, with their versions.
    pub fn asked(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for member in &self.members {
            for dep in member.deps.iter().filter(|dep| dep.path.is_none()) {
                if !out.contains_key(&dep.name)
                    && let Some((version, _)) = self.version(member, dep)
                {
                    out.insert(dep.name.clone(), version);
                }
            }
        }
        // Its own crates are easily taken for something to search through.
        for member in self.members.iter().filter(|member| self.members.iter().any(|other| other.deps.iter().any(|dep| dep.of == member.name && dep.path.is_some()))) {
            out.entry(member.name.clone()).or_insert_with(|| format!("{} (here)", member.version));
        }
        out
    }

    /// The names of all crates that can be asked for.
    pub fn known(&self) -> BTreeSet<String> {
        let locked = self.lock.iter().flat_map(|lock| lock.versions.keys().cloned());
        locked.chain(self.members.iter().flat_map(|member| member.deps.iter().map(|dep| dep.name.clone()))).collect()
    }

    /// The features that are on because of what the project says about a crate.
    pub fn told(&self, choice: &Choice, more: Option<&str>) -> On {
        let mut flow = Flow { project: self, on: On::new(), live: HashSet::new(), open: HashSet::new(), weak: Vec::new() };
        match &choice.by {
            Some(member) => member.deps.iter().filter(|dep| dep.of == choice.package.name).filter(|dep| self.follow(member, dep).is_some_and(|package| package.id() == choice.package.id())).for_each(|dep| flow.bring(member, dep)),
            // With `cargo add`, this is what it would be.
            None => flow.turn(&choice.package, "default"),
        }
        more.into_iter().for_each(|feature| flow.turn(&choice.package, feature));
        flow.settle();
        flow.on
    }

    /// The features that are on when all of the project is built.
    fn all(&self) -> &On {
        self.all.get_or_init(|| {
            let mut flow = Flow { project: self, on: On::new(), live: HashSet::new(), open: HashSet::new(), weak: Vec::new() };
            self.members.iter().for_each(|member| flow.turn(member, "default"));
            flow.settle();
            flow.on
        })
    }

    pub fn switch(&self, told: &On, package: &Package, feature: &str) -> Switch {
        let on = |on: &On| on.get(&package.id()).is_some_and(|on| on.contains(feature));
        if on(told) {
            Switch::Asked
        } else if on(self.all()) {
            Switch::Elsewhere
        } else {
            Switch::Off
        }
    }

    /// The feature of the asked crate that turns on one of a crate behind it.
    pub fn cure(&self, choice: &Choice, package: &Package, feature: &str) -> Option<String> {
        if package.id() == choice.package.id() {
            return choice.package.features().contains(feature).then(|| feature.to_owned());
        }
        let mut names: Vec<String> = choice.package.features().into_iter().collect();
        names.sort_by_key(|name| name != feature);
        let on = |name: &String| self.told(choice, Some(name)).get(&package.id()).is_some_and(|on| on.contains(feature));
        // The one that turns on the least is the one that was meant.
        names.into_iter().filter(on).min_by_key(|name| (name != feature, self.told(choice, Some(name)).values().map(BTreeSet::len).sum::<usize>()))
    }

    /// The table that asks for a crate, the most common one first.
    pub fn table(&self, choice: &Choice) -> Option<&'static str> {
        let deps: Vec<&Dep> = choice.by.as_ref()?.deps.iter().filter(|dep| dep.of == choice.package.name).collect();
        TABLES.into_iter().find(|table| deps.iter().any(|dep| dep.table == *table))
    }

    /// The crate of the project that asks for it.
    pub fn asker(&self, choice: &Choice) -> Option<Rc<Package>> {
        choice.by.clone()
    }

    /// The crate whose folder one stands in. The root of a workspace has none.
    pub fn stands(&self) -> Option<Rc<Package>> {
        self.members.first().filter(|member| member.dir == self.dir).cloned()
    }
}

/// Follows features from crate to crate, as Cargo does.
struct Flow<'a> {
    project: &'a Project,
    on: On,
    live: HashSet<Id>,
    /// The dependencies that are used, by crate and name.
    open: HashSet<(Id, String)>,
    /// `x?/y`: a feature for a crate, in case something else brings that.
    weak: Vec<(Rc<Package>, String, String)>,
}

impl Flow<'_> {
    fn bring(&mut self, from: &Rc<Package>, dep: &Dep) {
        if dep.target.as_deref().is_some_and(foreign) {
            return;
        }
        let Some(package) = self.project.follow(from, dep) else { return };
        self.open.insert((from.id(), dep.name.clone()));
        self.live(&package);
        dep.features.iter().for_each(|feature| self.turn(&package, feature));
        if dep.default {
            self.turn(&package, "default");
        }
    }

    fn live(&mut self, package: &Rc<Package>) {
        if self.live.insert(package.id()) {
            let member = self.project.owns(package);
            package.deps.iter().filter(|dep| !dep.optional && (member || dep.table == "dependencies")).for_each(|dep| self.bring(package, dep));
        }
    }

    fn turn(&mut self, package: &Rc<Package>, feature: &str) {
        if !self.on.entry(package.id()).or_default().insert(feature.to_owned()) {
            return;
        }
        self.live(package);
        let Some(list) = package.manifest["features"][feature].as_array() else { return self.each(package, feature, None) };
        for value in list.iter().filter_map(Value::as_str) {
            if let Some(name) = value.strip_prefix("dep:") {
                self.each(package, name, None);
            } else if let Some((name, feature)) = value.split_once("?/") {
                self.weak.push((package.clone(), name.to_owned(), feature.to_owned()));
            } else if let Some((name, feature)) = value.split_once('/') {
                if package.deps.iter().any(|dep| dep.name == name && dep.optional) && package.features().contains(name) {
                    self.turn(package, name);
                }
                self.each(package, name, Some(feature));
            } else {
                self.turn(package, value);
            }
        }
    }

    /// Brings a dependency by its name, and turns a feature of it on.
    fn each(&mut self, package: &Rc<Package>, name: &str, feature: Option<&str>) {
        for dep in package.deps.iter().filter(|dep| dep.name == name) {
            self.bring(package, dep);
            if let (Some(feature), Some(other)) = (feature, self.project.follow(package, dep)) {
                self.turn(&other, feature);
            }
        }
    }

    fn settle(&mut self) {
        while let Some(at) = self.weak.iter().position(|(package, name, _)| self.open.contains(&(package.id(), name.clone()))) {
            let (package, name, feature) = self.weak.swap_remove(at);
            self.each(&package, &name, Some(&feature));
        }
    }
}
