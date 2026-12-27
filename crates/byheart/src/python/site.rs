//! Where the Python packages of a project are, which ones there are, and what
//! code calls them. It reads files only: no Python and no installer is started.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use ignore::WalkBuilder;
use regex::Regex;
use serde_json::Value;

use super::marker;

/// What a compiled module ends in.
const COMPILED: [&str; 2] = ["so", "pyd"];

/// An environment that packages are installed in.
pub struct Env {
    /// Its `site-packages`, one or a few.
    pub sites: Vec<PathBuf>,
    /// All folders that an import looks into.
    pub paths: Vec<PathBuf>,
    /// Packages whose folder has another name or place.
    linked: BTreeMap<String, PathBuf>,
    /// The modules that come with Python.
    pub library: Option<PathBuf>,
    pub version: (u32, u32),
    dists: OnceCell<Vec<Dist>>,
}

/// What was installed under one name.
pub struct Dist {
    pub name: String,
    pub version: String,
    /// Its `*.dist-info`.
    pub info: PathBuf,
    site: PathBuf,
    tops: OnceCell<Vec<String>>,
    facts: OnceCell<Facts>,
}

/// What the METADATA of a package says.
#[derive(Default)]
pub struct Facts {
    name: String,
    pub summary: String,
    pub extras: Vec<String>,
    /// `(name, condition)`
    pub needs: Vec<(String, String)>,
}

/// Something that a project asks for.
pub struct Asked {
    pub name: String,
    /// The group it is in, when it is not needed at run time.
    pub group: Option<String>,
}

/// `Foo.Bar_baz` and `foo-bar-baz` are one package.
pub fn plainly(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if matches!(c, '-' | '_' | '.') {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// The folders above this one, up to the repository.
fn above(folder: &Path) -> Vec<PathBuf> {
    let root = folder.ancestors().find(|dir| dir.join(".git").exists());
    folder.ancestors().take_while(|dir| root.is_none_or(|root| dir.starts_with(root))).map(Path::to_path_buf).collect()
}

/// The folders below that may be a project of their own.
fn below(folder: &Path) -> Vec<PathBuf> {
    let skipped = |name: &std::ffi::OsStr| ["node_modules", "target", "venv", "site-packages"].iter().any(|dir| name == *dir) || name.to_string_lossy().starts_with('.');
    let walk = WalkBuilder::new(folder).standard_filters(false).max_depth(Some(3)).filter_entry(move |entry| entry.depth() == 0 || !skipped(entry.file_name())).build();
    let mut out: Vec<PathBuf> = walk.filter_map(Result::ok).filter(|entry| entry.depth() > 0 && entry.file_type().is_some_and(|kind| kind.is_dir())).map(|entry| entry.into_path()).collect();
    out.sort_by_key(|dir| (dir.components().count(), dir.clone()));
    out
}

/// Where a project keeps its environment.
const INSIDE: [&str; 4] = [".venv", "venv", ".pixi/envs/default", "__pypackages__"];

/// The environments that a folder has itself.
pub fn within(dir: &Path) -> impl Iterator<Item = Env> + use<> {
    let dir = dir.to_path_buf();
    INSIDE.into_iter().filter_map(move |name| Env::open(&dir.join(name)))
}

/// The environments that code in this folder may run in, the likeliest first.
pub fn environments(folder: &Path) -> Vec<Env> {
    // Someone who stands inside an environment asks for that one.
    let around = folder.ancestors().filter(|dir| dir.join("pyvenv.cfg").is_file()).map(Path::to_path_buf);
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let (up, chosen) = (above(folder), named("UV_PROJECT_ENVIRONMENT"));
    let chosen = chosen.iter().flat_map(|dir| up.iter().map(move |up| up.join(dir)));
    let inside = |dir: &PathBuf| INSIDE.map(|name| dir.join(name));
    let active = ["VIRTUAL_ENV", "CONDA_PREFIX"].into_iter().filter_map(named);
    let mut out: Vec<Env> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut add = |dir: PathBuf| {
        if let Some(env) = Env::open(&dir).filter(|env| seen.insert(env.sites[0].canonicalize().unwrap_or_else(|_| env.sites[0].clone()))) {
            out.push(env);
        }
    };
    around.chain(chosen).chain(up.iter().flat_map(inside)).chain(active).for_each(&mut add);
    // At the root of a repository, each part of it may have its own.
    below(folder).iter().flat_map(inside).for_each(&mut add);
    out
}

/// The modules of Python itself, to be read like a package: those of the first
/// environment here, or without one those of the `python3` on the PATH.
pub fn itself(folder: &Path) -> Option<Env> {
    let envs = environments(folder);
    let known = envs.iter().find_map(|env| Some((env.library.clone()?, env.version)));
    let (library, version) = known.or_else(|| if envs.is_empty() { on_path(None) } else { None })?;
    Some(Env { sites: vec![library.clone()], paths: vec![library], linked: BTreeMap::new(), library: None, version, dists: OnceCell::new() })
}

/// `python3.14` in a `lib`, the newest first.
fn pythons(lib: &Path) -> Vec<((u32, u32), PathBuf)> {
    let mut out: Vec<((u32, u32), PathBuf)> = std::fs::read_dir(lib).into_iter().flatten().filter_map(Result::ok).filter_map(|entry| Some((version(entry.file_name().to_str()?.strip_prefix("python")?)?, entry.path()))).collect();
    out.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    out
}

/// `3.14.1` and `3.14t`
fn version(text: &str) -> Option<(u32, u32)> {
    let (major, rest) = text.trim().split_once('.')?;
    Some((major.parse().ok()?, rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()?))
}

impl Env {
    fn open(root: &Path) -> Option<Self> {
        let settings = crate::fence::text(root.join("pyvenv.cfg")).unwrap_or_default();
        let setting = |names: &[&str]| settings.lines().filter_map(|line| line.split_once('=')).find(|(key, _)| names.contains(&key.trim())).map(|(_, value)| value.trim().to_owned());
        let mut sites: Vec<PathBuf> = Vec::new();
        let mut found = None;
        for lib in ["lib", "lib64"] {
            for (version, dir) in pythons(&root.join(lib)) {
                let site = dir.join("site-packages");
                if site.is_dir() && found.is_none_or(|known| known == version) && !sites.iter().any(|known| known.canonicalize().ok() == site.canonicalize().ok()) {
                    found = Some(version);
                    sites.push(site);
                }
            }
        }
        // On Windows, and with PDM: `__pypackages__/3.14/lib`.
        sites.extend(Some(root.join("Lib/site-packages")).filter(|site| sites.is_empty() && site.is_dir()));
        if sites.is_empty() && root.ends_with("__pypackages__") {
            let mut dirs: Vec<((u32, u32), PathBuf)> = std::fs::read_dir(root).ok()?.filter_map(Result::ok).filter_map(|entry| Some((version(entry.file_name().to_str()?)?, entry.path().join("lib")))).filter(|(_, dir)| dir.is_dir()).collect();
            dirs.sort();
            let (version, dir) = dirs.pop()?;
            found = Some(version);
            sites.push(dir);
        }
        if sites.is_empty() {
            return None;
        }
        let version = found.or_else(|| version(&setting(&["version_info", "version"])?)).unwrap_or((3, 14));
        let library = library(root, setting(&["home"]).map(PathBuf::from), version);
        if setting(&["include-system-site-packages"]).is_some_and(|value| value == "true")
            && let Some(library) = &library
        {
            let dirs = [library.join("site-packages"), PathBuf::from("/usr/lib/python3/dist-packages")];
            sites.extend(dirs.into_iter().filter(|dir| dir.is_dir()));
        }
        let mut out = Self { paths: sites.clone(), sites, linked: BTreeMap::new(), library, version, dists: OnceCell::new() };
        out.links();
        Some(out)
    }

    /// A folder with one package that is not installed. No file in it can lead to
    /// another folder.
    pub fn alone(dir: &Path) -> Self {
        let site = [dir.join("src"), dir.to_path_buf()].into_iter().find(|dir| described(dir)).unwrap_or_else(|| dir.to_path_buf());
        let (library, version) = on_path(None).map_or((None, (3, 14)), |(library, version)| (Some(library), version));
        Self { paths: vec![site.clone()], sites: vec![site], linked: BTreeMap::new(), library, version, dists: OnceCell::new() }
    }

    /// Whether it is Python itself that is read here.
    pub fn is_python(&self) -> bool {
        self.library.is_none() && self.sites[0].join("os.py").is_file()
    }

    /// The same with another folder in front, in which one package is older.
    pub fn beside(&self, site: &Path) -> Self {
        let before = |list: &[PathBuf]| [&[site.to_path_buf()], list].concat();
        Self { sites: before(&self.sites), paths: before(&self.paths), linked: BTreeMap::new(), library: self.library.clone(), version: self.version, dists: OnceCell::new() }
    }

    /// What is installed from a folder: `.pth` files name that folder, or run a
    /// file that has a table with it.
    fn links(&mut self) {
        for site in self.sites.clone() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&site).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "pth")).collect();
            files.sort();
            for text in files.iter().filter_map(|path| crate::fence::text(path).ok()) {
                for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
                    if line.starts_with("import ") || line.starts_with("import\t") {
                        let name = line.trim_start_matches("import").trim().split([';', ' ', ',']).next().unwrap_or_default();
                        if name.contains("editable") {
                            self.linked.extend(mapping(&site.join(format!("{name}.py"))));
                        }
                        continue;
                    }
                    let dir = site.join(line);
                    if dir.is_dir() && !self.paths.contains(&dir) {
                        self.paths.push(dir);
                    }
                }
            }
            // Some leave only the place of the project behind.
            for source in std::fs::read_dir(&site).into_iter().flatten().filter_map(Result::ok).filter_map(|entry| editable(&entry.path())) {
                let dir = [source.join("src"), source].into_iter().find(|dir| dir.is_dir());
                self.paths.extend(dir.filter(|dir| !self.paths.contains(dir)));
            }
        }
    }

    pub fn dists(&self) -> &[Dist] {
        self.dists.get_or_init(|| {
            let mut out: Vec<Dist> = Vec::new();
            for site in &self.sites {
                let mut names: Vec<PathBuf> = std::fs::read_dir(site).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).collect();
                names.sort();
                for info in names {
                    let file = info.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let Some(stem) = file.strip_suffix(".dist-info").or(file.strip_suffix(".egg-info")) else { continue };
                    let (name, rest) = stem.split_once('-').unwrap_or((stem, ""));
                    // Eggs have the version of Python behind their own.
                    let version = rest.split("-py").next().unwrap_or(rest).to_owned();
                    if !out.iter().any(|known| plainly(&known.name) == plainly(name)) {
                        out.push(Dist { name: name.to_owned(), version, info, site: site.clone(), tops: OnceCell::new(), facts: OnceCell::new() });
                    }
                }
            }
            out
        })
    }

    pub fn dist(&self, name: &str) -> Option<&Dist> {
        let name = plainly(name);
        self.dists().iter().find(|dist| plainly(&dist.name) == name)
    }

    /// The packages that bring a module, the one that says so first.
    pub fn owners(&self, module: &str) -> Vec<&Dist> {
        let first = module.split('.').next().unwrap_or(module);
        let mut out: Vec<(usize, &Dist)> = Vec::new();
        for dist in self.dists() {
            let near = |top: &String| if top == module || module.strip_prefix(top.as_str()).is_some_and(|rest| rest.starts_with('.')) { Some(0) } else if top.split('.').next() == Some(first) { Some(1) } else { None };
            if let Some(near) = dist.tops(self).iter().filter_map(near).min() {
                out.push((near + 2 * usize::from(dist.stubs()), dist));
            }
        }
        out.sort_by_key(|(near, dist)| (*near, plainly(&dist.name) != plainly(first)));
        out.into_iter().map(|(_, dist)| dist).collect()
    }

    /// The places where a module can be: for `a.b`, what `a` has for a `b`.
    pub fn places(&self, first: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.paths.iter().map(|dir| dir.join(first)).collect();
        out.extend(self.linked.get(first).map(|dir| if dir.file_name().is_some_and(|name| name == "__init__.py") { dir.parent().unwrap_or(dir).to_path_buf() } else { dir.with_extension("") }));
        out.extend(self.library.iter().map(|dir| dir.join(first)));
        out
    }

    /// Whether a module of this name can be imported.
    pub fn has(&self, first: &str) -> bool {
        self.places(first).iter().any(|path| there(path))
    }

    pub fn has_stubs(&self, first: &str) -> bool {
        self.paths.iter().any(|dir| dir.join(format!("{first}-stubs")).is_dir())
    }
}

/// Whether a folder has what says which package is in it.
fn described(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).any(|entry| entry.file_name().to_string_lossy().ends_with(".dist-info"))
}

/// Writes down for a source package what an installed one has: its description,
/// and which modules are the package. The others in there build and test it.
pub fn settle(dir: &Path, name: &str, version: &str) -> anyhow::Result<()> {
    let base = Some(dir.join("src")).filter(|src| src.is_dir()).unwrap_or_else(|| dir.to_path_buf());
    let file = |top: &str| [format!("{top}/__init__.py"), format!("{top}/__init__.pyi"), format!("{top}.py")].into_iter().find(|file| base.join(file).is_file());
    let inside = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).collect::<Vec<_>>();
    let listed: Vec<String> = [&base, dir].into_iter().flat_map(inside).filter(|path| path.extension().is_some_and(|end| end == "egg-info")).filter_map(|path| crate::fence::text(path.join("top_level.txt")).ok()).flat_map(|text| text.lines().map(|line| line.trim().to_owned()).collect::<Vec<_>>()).filter(|top| !top.contains(['/', '\\', '.'])).collect();
    let mut tops: BTreeSet<String> = listed.iter().filter_map(|top| file(top)).collect();
    if tops.is_empty() {
        let own: Vec<String> = inside(&base).iter().filter_map(|path| path.file_stem()?.to_str().map(str::to_owned)).collect();
        let named = own.iter().filter(|top| plainly(top) == plainly(name)).filter_map(|top| file(top));
        tops = named.collect();
        // Nothing but the package stands in a folder that is only for that.
        if tops.is_empty() && base != dir {
            tops = own.iter().filter_map(|top| file(top)).collect();
        }
    }
    anyhow::ensure!(!tops.is_empty(), "there is only its source, which does not say plainly what its modules are");
    let info = base.join(format!("{}-{version}.dist-info", name.replace(['-', '.'], "_")));
    std::fs::create_dir_all(&info)?;
    let about = crate::fence::text(dir.join("PKG-INFO")).unwrap_or_else(|_| format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"));
    std::fs::write(info.join("METADATA"), about)?;
    std::fs::write(info.join("RECORD"), tops.iter().map(|file| format!("{file},,\n")).collect::<String>())?;
    Ok(())
}

/// The folder that a package was installed from, to change it there.
fn editable(info: &Path) -> Option<PathBuf> {
    let link: Value = serde_json::from_str(&crate::fence::text(info.join("direct_url.json")).ok()?).ok()?;
    link["dir_info"]["editable"].as_bool().filter(|editable| *editable)?;
    let path = link["url"].as_str()?.strip_prefix("file://")?.replace("%20", " ");
    // `/C:/project`
    Some(PathBuf::from(if path.get(2..3) == Some(":") { path[1..].to_owned() } else { path })).filter(|dir| dir.is_dir())
}

/// Whether there is a module at a path without its ending.
pub fn there(path: &Path) -> bool {
    path.is_dir() || path.with_extension("py").is_file() || path.with_extension("pyi").is_file() || compiled(path).is_some()
}

/// A module that was written in another language: `_rust.abi3.so`.
pub fn compiled(path: &Path) -> Option<PathBuf> {
    let name = format!("{}.", path.file_name()?.to_str()?);
    let mut found: Vec<PathBuf> = std::fs::read_dir(path.parent()?).ok()?.filter_map(Result::ok).filter(|entry| entry.file_name().to_str().is_some_and(|file| file.starts_with(&name))).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| COMPILED.iter().any(|known| end == *known))).collect();
    found.sort();
    found.into_iter().next()
}

/// The folder with the modules of Python itself.
fn library(root: &Path, home: Option<PathBuf>, version: (u32, u32)) -> Option<PathBuf> {
    let program = ["bin/python", "bin/python3", "Scripts/python.exe"].iter().filter_map(|path| root.join(path).canonicalize().ok()).find_map(|path| near(path.parent()?, version));
    program.or_else(|| near(&home?, version)).or_else(|| near(&root.join("bin"), version)).or_else(|| on_path(Some(version)).map(|(library, _)| library))
}

/// The modules that belong to the programs of a folder.
fn near(bin: &Path, (major, minor): (u32, u32)) -> Option<PathBuf> {
    [bin.parent()?.join(format!("lib/python{major}.{minor}")), bin.join("Lib"), bin.parent()?.join("Lib")].into_iter().find(|dir| dir.join("os.py").is_file())
}

/// The modules of a Python on the PATH, of one version if that matters. Where it
/// stands says enough, so it is never started.
fn on_path(wanted: Option<(u32, u32)>) -> Option<(PathBuf, (u32, u32))> {
    let names = wanted.map(|(major, minor)| format!("python{major}.{minor}")).into_iter().chain(["python3".to_owned(), "python".to_owned()]);
    let names: Vec<String> = names.collect();
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|dir| names.iter().map(move |name| dir.join(name)).collect::<Vec<_>>()).filter_map(|path| path.canonicalize().ok()).find_map(|path| {
        let bin = path.parent()?;
        // `python3` leads to `python3.14`.
        let said = path.file_name()?.to_str()?.strip_prefix("python").and_then(version);
        let version = wanted.or(said).or_else(|| pythons(&bin.parent()?.join("lib")).into_iter().find(|(_, dir)| dir.join("os.py").is_file()).map(|(version, _)| version))?;
        near(bin, version).map(|library| (library, version))
    })
}

/// `MAPPING = {'name': '/path/src/name'}` in the finder of an editable install.
fn mapping(file: &Path) -> Vec<(String, PathBuf)> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"['"]([\w.]+)['"]\s*:\s*['"]([^'"]+)['"]"#).expect("a valid pattern"));
    let text = crate::fence::text(file).unwrap_or_default();
    let Some((_, table)) = text.split_once("MAPPING") else { return Vec::new() };
    let table = table.split_once('{').and_then(|(_, rest)| rest.split_once('}')).map(|(table, _)| table).unwrap_or_default();
    PAIR.captures_iter(table).map(|hit| (hit[1].to_owned(), PathBuf::from(hit[2].replace("\\\\", "\\")))).collect()
}

impl Dist {
    fn text(&self, file: &str) -> Option<String> {
        crate::fence::text(self.info.join(file)).ok()
    }

    /// The file with what the package says about itself.
    pub fn about(&self) -> PathBuf {
        if self.info.is_file() { return self.info.clone() }
        ["METADATA", "PKG-INFO"].iter().map(|name| self.info.join(name)).find(|path| path.is_file()).unwrap_or_else(|| self.info.join("METADATA"))
    }

    /// The folder is called `foo_bar`, the package may be `Foo-Bar`.
    pub fn title(&self) -> String {
        let known = &self.facts().name;
        if known.is_empty() { self.name.clone() } else { known.clone() }
    }

    pub fn facts(&self) -> &Facts {
        self.facts.get_or_init(|| {
            let text = crate::fence::text(self.about()).unwrap_or_default();
            let mut out = Facts::default();
            for (key, value) in text.lines().take_while(|line| !line.is_empty()).filter_map(|line| line.split_once(": ")) {
                match key {
                    "Name" => value.trim().clone_into(&mut out.name),
                    "Summary" => value.trim().clone_into(&mut out.summary),
                    "Provides-Extra" => out.extras.push(value.trim().to_owned()),
                    "Requires-Dist" => {
                        let (what, when) = value.split_once(';').unwrap_or((value, ""));
                        let name: String = what.trim().chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
                        out.needs.push((name, when.trim().to_owned()));
                    }
                    _ => {}
                }
            }
            out
        })
    }

    /// Whether it only has the types of another package.
    pub fn stubs(&self) -> bool {
        let name = plainly(&self.name);
        name.starts_with("types-") || name.ends_with("-stubs")
    }

    /// What code can import of it: `yaml`, or `google.cloud.storage`. The one
    /// that is called like the package comes first, what is private last.
    pub fn tops(&self, env: &Env) -> &[String] {
        self.tops.get_or_init(|| {
            let record = self.text("RECORD").or_else(|| self.text("installed-files.txt")).unwrap_or_default();
            let files: Vec<&str> = record.lines().map(|line| line.strip_prefix('"').and_then(|line| line.split('"').next()).unwrap_or_else(|| line.split(',').next().unwrap_or_default())).collect();
            let mut out = roots(&files);
            // One that is installed from a folder has a list of nothing.
            if out.iter().all(|top| top.contains("editable")) {
                out.clear();
                out.extend(self.text("top_level.txt").unwrap_or_default().lines().map(|line| line.trim().replace('/', ".")).filter(|line| !line.is_empty()));
                let source = self.source();
                for dir in files.iter().filter(|file| file.ends_with(".pth")).filter_map(|file| crate::fence::text(self.site.join(file)).ok()).flat_map(|text| text.lines().map(PathBuf::from).collect::<Vec<_>>()).filter(|dir| dir.is_dir()) {
                    // The folder of a whole project also has its tests.
                    let named = |name: &str| plainly(name) == plainly(&self.name);
                    let all: Vec<String> = std::fs::read_dir(&dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.join("__init__.py").is_file()).filter_map(|path| Some(path.file_name()?.to_str()?.to_owned())).collect();
                    let own = all.iter().any(|name| named(name));
                    out.extend(all.into_iter().filter(|name| !own || named(name)));
                }
                out.extend(env.linked.iter().filter(|(_, path)| source.as_ref().is_some_and(|source| path.starts_with(source))).map(|(name, _)| name.clone()));
            }
            let bare = plainly(&self.name);
            let bare = bare.trim_start_matches("types-").trim_end_matches("-stubs");
            if out.is_empty() {
                out.push(bare.replace(['-', '.'], "_"));
            }
            let named = |top: &str| plainly(top) == plainly(bare) || top.rsplit('.').next().is_some_and(|last| plainly(last) == plainly(bare));
            let side = |top: &str| top.split('.').any(|part| part.starts_with('_')) || ["tests", "test", "docs", "examples"].contains(&top);
            out.sort_by_key(|top| (side(top), !named(top), top.len(), top.clone()));
            out.dedup();
            out
        })
    }

    /// The folder that an editable install points to.
    pub fn source(&self) -> Option<PathBuf> {
        editable(&self.info)
    }

    /// The extras that are off, with what they need and is not installed.
    pub fn off(&self, env: &Env) -> Vec<(String, Vec<String>)> {
        let facts = self.facts();
        let missing = |extra: &String| -> Vec<String> { facts.needs.iter().filter(|(_, when)| when.contains("extra") && marker::holds(when, env.version, extra) && !marker::holds(when, env.version, "")).filter(|(name, _)| env.dist(name).is_none() && plainly(name) != plainly(&self.name)).map(|(name, _)| name.clone()).collect() };
        facts.extras.iter().map(|extra| (extra.clone(), missing(extra))).filter(|(_, missing)| !missing.is_empty()).collect()
    }
}

/// The highest packages and modules in a list of files.
fn roots(files: &[&str]) -> Vec<String> {
    let mut packages: BTreeSet<&str> = BTreeSet::new();
    let mut modules: Vec<&str> = Vec::new();
    for file in files.iter().filter(|file| !file.starts_with("..") && !file.contains(".dist-info/") && !file.contains("__pycache__")) {
        let (dir, name) = file.rsplit_once('/').unwrap_or(("", file));
        if name == "__init__.py" || name == "__init__.pyi" {
            packages.insert(dir);
        } else if [".py", ".pyi"].iter().any(|end| name.ends_with(end)) || COMPILED.iter().any(|end| name.ends_with(&format!(".{end}"))) {
            modules.push(file);
        }
    }
    let dotted = |path: &str| {
        let (first, rest) = path.split_once('/').map_or((path, None), |(first, rest)| (first, Some(rest)));
        let first = first.strip_suffix("-stubs").unwrap_or(first);
        rest.map_or_else(|| first.to_owned(), |rest| format!("{first}.{}", rest.replace('/', ".")))
    };
    let above = |path: &str| path.match_indices('/').any(|(at, _)| packages.contains(&path[..at]));
    let mut out: Vec<String> = packages.iter().filter(|dir| !above(dir)).map(|dir| dotted(dir)).collect();
    // Files that are no module, such as scripts, have odd names.
    let plain = |name: &String| name.split('.').all(|part| part.chars().all(|c| c.is_alphanumeric() || c == '_') && !part.is_empty());
    out.extend(modules.iter().filter(|file| !above(file)).map(|file| {
        let (dir, name) = file.rsplit_once('/').map_or((None, *file), |(dir, name)| (Some(dir), name));
        let stem = name.split('.').next().unwrap_or(name);
        dotted(&dir.map_or_else(|| stem.to_owned(), |dir| format!("{dir}/{stem}")))
    }));
    out.retain(plain);
    out.sort();
    out.dedup();
    out
}

/// What the project of a folder asks for, the nearest file first.
pub fn asked(folder: &Path) -> Vec<Asked> {
    let mut out = Vec::new();
    above(folder).iter().for_each(|dir| manifests(dir, &mut out));
    if out.is_empty() {
        below(folder).iter().for_each(|dir| manifests(dir, &mut out));
    }
    out
}

fn manifests(dir: &Path, out: &mut Vec<Asked>) {
    if let Some(own) = crate::fence::text(dir.join("pyproject.toml")).ok().and_then(|text| toml::from_str::<Value>(&text).ok()) {
        let mut take = |value: &Value, group: Option<&str>| match value {
            Value::Array(list) => out.extend(list.iter().filter_map(Value::as_str).filter_map(|line| requirement(line, group))),
            // Poetry has a table.
            Value::Object(map) => out.extend(map.iter().filter(|(name, _)| *name != "python").map(|(name, _)| Asked { name: plainly(name), group: group.map(str::to_owned) })),
            _ => {}
        };
        take(&own["project"]["dependencies"], None);
        take(&own["tool"]["poetry"]["dependencies"], None);
        for (name, list) in own["project"]["optional-dependencies"].as_object().into_iter().flatten() {
            take(list, Some(&format!("extra {name}")));
        }
        for (name, list) in own["dependency-groups"].as_object().into_iter().flatten() {
            take(list, Some(&format!("group {name}")));
        }
        for (name, table) in own["tool"]["poetry"]["group"].as_object().into_iter().flatten() {
            take(&table["dependencies"], Some(&format!("group {name}")));
        }
        for list in [&own["tool"]["uv"]["dev-dependencies"], &own["tool"]["poetry"]["dev-dependencies"]] {
            take(list, Some("group dev"));
        }
    }
    let mut files: Vec<PathBuf> = [dir.to_path_buf(), dir.join("requirements")].iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.ends_with(".txt") && (name.starts_with("requirements") || path.parent().is_some_and(|dir| dir.ends_with("requirements")))
    }).collect();
    files.sort_by_key(|path| (path.components().count(), path.as_os_str().len(), path.clone()));
    for path in files {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // `requirements-dev.txt`, and `requirements/test.txt`
        let group = ["dev", "test", "lint", "doc"].iter().any(|word| name.contains(word)).then(|| format!("file {}", path.strip_prefix(dir).unwrap_or(&path).display()));
        let text = crate::fence::text(&path).unwrap_or_default();
        out.extend(text.lines().filter_map(|line| requirement(line, group.as_deref())));
    }
}

/// `httpx[http2]>=0.27; python_version > "3.8"`
fn requirement(line: &str, group: Option<&str>) -> Option<Asked> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9][\w.-]*)\s*(?:\[[^\]]*\])?\s*(?:$|[<>=!~;@#(, ])").expect("a valid pattern"));
    let hit = LINE.captures(line)?;
    Some(Asked { name: plainly(&hit[1]), group: group.map(str::to_owned) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_files_says_what_can_be_imported() {
        assert_eq!(roots(&["yaml/__init__.py", "yaml/nodes.py", "_yaml/__init__.py", "PyYAML-6.dist-info/METADATA"]), ["_yaml", "yaml"]);
        assert_eq!(roots(&["google/cloud/storage/__init__.py", "google/cloud/storage/blob.py", "google/cloud/_x.py"]), ["google.cloud._x", "google.cloud.storage"]);
        assert_eq!(roots(&["six.py", "../../bin/tool.py", "fast.cpython-314-darwin.so"]), ["fast", "six"]);
        assert_eq!(roots(&["pandas-stubs/__init__.pyi", "pandas-stubs/core/frame.pyi"]), ["pandas"]);
    }

    #[test]
    fn a_requirement_is_read_up_to_its_version() {
        let read = |line: &str| requirement(line, None).map(|asked| asked.name);
        assert_eq!(read("HTTPX[http2, socks]>=0.27 # why"), Some("httpx".into()));
        assert_eq!(read("Foo.Bar @ https://example.com/x.whl"), Some("foo-bar".into()));
        assert_eq!(read("tiny"), Some("tiny".into()));
        assert_eq!((read("-r other.txt"), read("# words"), read("./local")), (None, None, None));
    }
}
