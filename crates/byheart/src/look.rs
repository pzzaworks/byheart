//! `byheart look`: what an installed package declares under some names, in one
//! answer, so that nobody has to search through its files.

mod source;
mod tasks;
mod untyped;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, anyhow, bail};
use ignore::WalkBuilder;
use serde_json::Value;

use crate::answer::{BODY, Declared, LINES, MOST, Part, Piece, TAIL, USED_LINES, close, fit, optional};
use crate::changed::{self, Said, Told, Version};
use crate::claim::{Language, package};
use crate::declare::{Code, Kind, Sort};
use crate::exports::{Entry, entry, for_one_runtime, left_out, manifest, near, plain, target};
use crate::fetch::{self, Fetched, retold};
use crate::guides;
use crate::library::{Found, Library, Role, Space, declares, distinct};
use crate::older;
use crate::origin::holds;
use crate::own::above;
use crate::parts;
use crate::go;
use crate::python;
use crate::rust;
use crate::search;
use crate::show::{Measure, SENTENCE, about, beside, body, defines, lines};
use crate::usage::Usage;

/// Some agents go on to read the source of a package from top to bottom to be sure.
const ENOUGH: &str = "\n// Read from the installed package just now; the .d.ts files say no more about these names. This is enough to write the code, so write it. Open the source for one question that is still open, not to confirm this.\n";
/// From so many names on, the folder of their files is told only once.
const MANY: usize = 8;
/// A namespace is shown whole when it is no longer than this, and when the
/// answer has the room.
const WHOLE: usize = 7_000;
const ROOM: usize = 16_000;
/// More files than this that hold a name are not told apart by reading them.
const FILES: usize = 40;

/// A package as it is installed.
struct Installed {
    library: Library,
    /// The folder whose `node_modules` has it, and that folder as asked for.
    top: PathBuf,
    name: String,
    dir: PathBuf,
    manifest: Value,
    /// The folder with its types: its own, or one of `@types`.
    types: PathBuf,
    /// Its import paths that have types, with the asked one first.
    paths: Vec<(String, Vec<Space>)>,
    /// Every declaration file, with its text. Read when a name is not exported.
    all: Option<Vec<(PathBuf, String)>>,
    /// The code beside the declarations, as far as it was read.
    scripts: BTreeMap<PathBuf, String>,
    /// What it declares, for a search by what that does.
    shelf: Option<tasks::Shelf>,
    /// It is not installed, and this is only a copy to be read.
    copy: Option<Fetched>,
}

/// The folders whose `node_modules` code in this folder can use, nearest
/// first. Someone who stands inside a package asks for the project around it.
fn homes(folder: &Path) -> Vec<PathBuf> {
    let outside = folder.ancestors().filter(|dir| dir.file_name().is_some_and(|name| name == "node_modules")).last().and_then(Path::parent).unwrap_or(folder);
    let mut out: Vec<PathBuf> = outside.ancestors().filter(|dir| dir.join("node_modules").is_dir()).map(Path::to_path_buf).collect();
    // At the root of a workspace, a package may be installed in one part of it.
    let hidden = |name: &std::ffi::OsStr| name == "node_modules" || name.to_string_lossy().starts_with('.');
    let parts = WalkBuilder::new(outside).standard_filters(false).max_depth(Some(3)).sort_by_file_name(|a, b| a.cmp(b)).filter_entry(move |entry| entry.depth() == 0 || !hidden(entry.file_name())).build();
    out.extend(parts.filter_map(Result::ok).map(|entry| entry.into_path()).filter(|dir| dir != outside && dir.join("node_modules").is_dir()));
    out
}

/// Whether the project of this folder has packages to look at.
pub fn has_packages(folder: &Path) -> bool {
    let dirs: Vec<PathBuf> = above(folder, "package.json").collect();
    dirs.iter().any(|dir| lists(dir, None)) && dirs.iter().any(|dir| dir.join("node_modules").is_dir())
}

/// The command. It looks for an npm package, a crate, a Python package and a Go
/// package of this name.
pub fn look(folder: &Path, asked: &str, wanted: &[String]) -> anyhow::Result<ExitCode> {
    if let Some(path) = asked.strip_prefix("go:") {
        return look_go(folder, path, asked, wanted, "");
    }
    let (npm, crates, py) = (asked.strip_prefix("npm:"), asked.strip_prefix("crate:"), asked.strip_prefix("py:"));
    let path = npm.or(crates).or(py).unwrap_or(asked).trim_end_matches('/');
    let name = package(path).filter(|name| plain(name) && !name.contains(".."));
    let top = name.filter(|_| crates.is_none() && py.is_none()).and_then(|name| homes(folder).into_iter().find(|home| home.join("node_modules").join(name).is_dir()));
    let mut note = String::new();
    let marked = npm.or(crates).or(py).is_some();
    if !marked && top.is_none() && go::is_path(path) {
        return look_go(folder, path, asked, wanted, "");
    }
    if npm.is_none() && crates.is_none() {
        let ours = name.zip(top.as_ref()).map(|(name, top)| [top.clone()].into_iter().chain(above(folder, "package.json")).any(|dir| lists(&dir, Some(name))));
        match python::choose(folder, path, ours, || if py.is_none() { rust::asks(folder, path) } else { None })? {
            python::Turn::Ours(reader, note) => {
                let note = note + &reader.parts(folder, asked);
                return Ok(reader.look(wanted, &note));
            }
            python::Turn::Theirs(also) => note = also,
        }
    }
    if let (Some(name), Some(top)) = (name, &top) {
        // Of two with this name, the one that the project asks for itself is
        // meant. The other may only have come along.
        let ours = [top.clone()].into_iter().chain(above(folder, "package.json")).any(|dir| lists(&dir, Some(name)));
        match (ours, if npm.is_none() { rust::asks(folder, path) } else { None }) {
            (_, None) => return look_at(folder, top, name, asked, wanted, &note),
            (true, Some(false)) => return look_at(folder, top, name, asked, wanted, &(note + &format!("There is a crate of this name here, too: byheart look crate:{path}\n"))),
            (false, Some(true)) => note.push_str(&format!("There is an npm package of this name here, too: byheart look npm:{path}\n")),
            _ => bail!("{path} is an npm package and a crate here. Ask for one of them: byheart look npm:{path}, or byheart look crate:{path}"),
        }
    }
    match if npm.is_some() || py.is_some() { rust::Found::No(BTreeSet::new()) } else { rust::open(folder, path)? } {
        rust::Found::Here(reader) => {
            note.push_str(&reader.parts(folder, asked));
            Ok(reader.look(wanted, &note))
        }
        rust::Found::Away(which) => bail!("{which} is locked but not downloaded, so there is nothing to read. `cargo fetch` gets it{}", fetch::hint(folder, &format!("crate:{path}"))),
        rust::Found::No(mut known) => {
            // What comes with Go is asked for in a project of Go before what comes
            // with Python.
            if !marked && go::fits(folder) {
                if go::has(folder, path) {
                    let also = if python::fits(folder) && matches!(python::itself(folder, path), Ok(Some(_))) { format!("Python has a module of this name, too: byheart look py:{path}\n") } else { String::new() };
                    return look_go(folder, path, asked, wanted, &also);
                }
                // Only the path of a Go package begins like this, or there is
                // nothing else that could be meant.
                let ways = path.contains('/') && !path.starts_with('@') && !path.contains("::");
                if ways || known.is_empty() && !has_packages(folder) && python::versions(folder).is_empty() {
                    return look_go(folder, path, asked, wanted, "");
                }
            }
            if npm.is_none() && crates.is_none() {
                if (py.is_some() || python::fits(folder))
                    && let Some(reader) = python::itself(folder, path)?
                {
                    return Ok(reader.look(wanted, &note));
                }
                known.extend(python::names(folder, path).map_err(|why| anyhow!("{why}{}", fetch::hint(folder, &format!("py:{path}"))))?);
            }
            let Some(name) = name else { bail!("`{path}` is not the name of an installed package{}", fetch::hint(folder, asked)) };
            let close = near(&known, name);
            bail!("{name} is not installed in {}{}{}", folder.display(), if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) }, fetch::hint(folder, asked.trim_end_matches('/')))
        }
    }
}

fn look_go(folder: &Path, path: &str, asked: &str, wanted: &[String], note: &str) -> anyhow::Result<ExitCode> {
    match go::open(folder, path) {
        go::Found::Here(reader) => {
            let note = note.to_owned() + &reader.parts(asked);
            Ok(reader.look(wanted, &note))
        }
        go::Found::Away(why) => bail!(why),
    }
}

/// Whether a manifest asks for this package, or for any.
fn lists(dir: &Path, name: Option<&str>) -> bool {
    let own = manifest(dir);
    ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"].iter().filter_map(|key| own[key].as_object()).any(|map| name.map_or(!map.is_empty(), |name| map.contains_key(name)))
}

/// What came of an upgrade, as text, and whether something changed.
pub fn upgrade(folder: &Path, asked: &str, from: Option<&str>, most: usize) -> anyhow::Result<(String, bool)> {
    if let Some(path) = asked.strip_prefix("go:").or_else(|| Some(asked).filter(|path| go::is_path(path) && !homes(folder).iter().any(|home| home.join("node_modules").join(path).is_dir()))) {
        return upgrade_go(folder, path, asked, from, most);
    }
    let name = ["npm:", "crate:", "py:"].iter().find_map(|mark| asked.strip_prefix(mark)).unwrap_or(asked);
    let earlier = |now: &str, language: Language| match from {
        Some(from) => Ok(from.to_owned()),
        None => older::before(folder, name, now, language).with_context(|| format!("the lock file in Git has no other version of {name} than {now}. Name one: byheart changed {asked} --from <version>")),
    };
    let top = if asked.starts_with("crate:") || asked.starts_with("py:") || package(name) != Some(name) { None } else { homes(folder).into_iter().find(|home| home.join("node_modules").join(name).is_dir()) };
    if let Some(top) = top {
        let mut new = Installed::open(&top, name, name)?;
        let from = earlier(&new.number(), Language::Script)?;
        let kept = older::kept(&top, name, &from).with_context(|| format!("{name} {from} is no longer on this machine. `npm cache add {name}@{from}` gets it without changing the project"))?;
        let mut old = Installed::open(&kept.top, name, name)?;
        let used = new.usage().used(Language::Script);
        let shown = |path: &Path| path.strip_prefix(&top).unwrap_or(path).display().to_string();
        return Ok(changed::report(name, &mut old, &mut new, &used, shown, most));
    }
    let crates = if asked.starts_with("py:") { BTreeMap::new() } else { rust::versions(folder) };
    let Some(now) = crates.get(name) else {
        let now = if asked.starts_with("npm:") || asked.starts_with("crate:") { None } else { python::version(folder, name) };
        let Some(now) = now else { bail!("{name} is not a package that this project asks for") };
        return upgrade_python(folder, name, &earlier(&now, Language::Python)?, most);
    };
    let from = earlier(now, Language::Rust)?;
    let Some((mut new, old)) = rust::both(folder, name, &from)? else { bail!("{name} is not installed here") };
    let mut old = old.with_context(|| format!("{name} {from} was not downloaded, or is no longer on this machine"))?;
    let used = new.usage().used(Language::Rust);
    Ok(changed::report(name, &mut old, &mut new, &used, |path| path.display().to_string(), most))
}

fn upgrade_python(folder: &Path, name: &str, from: &str, most: usize) -> anyhow::Result<(String, bool)> {
    let Some((mut new, old)) = python::both(folder, name, from) else { bail!("{name} is not installed in the environment of this folder") };
    // Until the end, since an older version may be unpacked for this.
    let (mut old, _kept) = old.with_context(|| format!("{name} {from} is no longer on this machine: no other environment of this project has it, and neither has the cache of uv or pip. `pip download --no-deps -d /tmp {name}=={from}` or `uv run --isolated --no-project --with {name}=={from} true` gets it without changing the project"))?;
    let used = new.usage().used(Language::Python);
    Ok(changed::report(name, &mut old, &mut new, &used, |path| path.display().to_string(), most))
}

fn upgrade_go(folder: &Path, path: &str, asked: &str, from: Option<&str>, most: usize) -> anyhow::Result<(String, bool)> {
    let Some((module, now)) = go::module(folder, path) else { bail!("{path} belongs to no module that go.mod asks for and that is on this machine") };
    let from = match from {
        Some(from) => from.to_owned(),
        None => older::before(folder, &module, &now, Language::Go).with_context(|| format!("go.mod in Git has no other version of {module} than {now}. Name one: byheart changed {asked} --from <version>"))?,
    };
    let Some((mut new, old)) = go::both(folder, path, &from) else { bail!("{path} cannot be read here") };
    let mut old = old.with_context(|| format!("{module} {from} is not on this machine. `go mod download {module}@{from}` gets it without changing the project"))?;
    let used = new.known(new.usage().used(Language::Go));
    Ok(changed::report(path, &mut old, &mut new, &used, |path| path.display().to_string(), most))
}

/// The command for it.
pub fn changed(folder: &Path, asked: &str, from: Option<&str>) -> anyhow::Result<ExitCode> {
    let (text, any) = upgrade(folder, asked, from, changed::MOST)?;
    print!("{text}");
    Ok(if any { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

/// The version of an npm package that code in this folder gets.
pub fn version(folder: &Path, name: &str) -> Option<String> {
    let top = homes(folder).into_iter().map(|home| home.join("node_modules").join(name)).find(|dir| dir.is_dir())?;
    manifest(&top)["version"].as_str().map(str::to_owned)
}

/// What a copy of an npm package has that is not installed.
pub fn fetched(top: &Path, name: &str, path: &str, wanted: &[String], copy: Fetched) -> anyhow::Result<ExitCode> {
    let mut installed = Installed::open(top, name, path)?;
    installed.copy = Some(copy);
    Ok(installed.look(path, wanted, &format!("Paths are seen from {}\n", top.display())))
}

/// What an npm package has. It goes to standard output.
fn look_at(folder: &Path, top: &Path, name: &str, asked: &str, wanted: &[String], note: &str) -> anyhow::Result<ExitCode> {
    let path = asked.trim_start_matches("npm:").trim_end_matches('/');
    let installed = Installed::open(top, name, path)?;
    let mut note = note.to_owned() + &parts::note(folder, Language::Script, name, installed.manifest["version"].as_str().unwrap_or_default(), asked);
    if top != folder {
        note.push_str(&format!("Paths are seen from {}\n", top.display()));
    }
    Ok(installed.look(path, wanted, &note))
}

impl Declared for Found {
    fn name(&self) -> Option<&str> {
        self.item().map(|item| item.name.as_str())
    }

    fn about(&self, docs: usize) -> Option<String> {
        about(self, docs)
    }

    fn lines(&self, measure: Measure, told: Option<&str>) -> Vec<String> {
        lines(self, measure, told)
    }

    fn size(&self) -> usize {
        self.tokens().len()
    }

    fn rest(&self, shown: usize) -> String {
        let (file, tokens) = (&self.space().file, self.tokens());
        format!("sed -n '{},{}p' '{}'", file.code.line(tokens.start) + shown, file.code.line(tokens.end.saturating_sub(1)), file.path.display())
    }
}

/// An asked name, with what was found and how to call that.
struct Hit {
    head: String,
    found: Vec<Found>,
    /// What to say before each of them.
    by: bool,
    missing: bool,
}

impl Installed {
    fn open(top: &Path, name: &str, path: &str) -> anyhow::Result<Self> {
        let dir = top.join("node_modules").join(name);
        let own = manifest(&dir);
        if !own.is_object() {
            bail!("node_modules/{name}/package.json cannot be read");
        }
        let mut installed = Self { library: Library::default(), top: top.to_path_buf(), name: name.to_owned(), types: dir.clone(), dir, manifest: own, paths: Vec::new(), all: None, scripts: BTreeMap::new(), shelf: None, copy: None };
        installed.read_paths(path);
        let typed = top.join("node_modules/@types").join(name.trim_start_matches('@').replace('/', "__"));
        if installed.paths.is_empty() && typed.is_dir() {
            installed.types = typed;
            installed.read_paths(path);
        }
        Ok(installed)
    }

    /// The command. What it finds goes to standard output.
    fn look(mut self, path: &str, wanted: &[String], note: &str) -> ExitCode {
        let mut head = self.head() + note;
        // A path nobody can import may still end in a name that is exported.
        let sub = path[self.name.len()..].trim_start_matches('/');
        let mut names = search::asked(wanted, str::to_owned);
        if self.paths.first().is_none_or(|(first, _)| first != path) && !self.paths.is_empty() {
            let known: BTreeSet<String> = self.paths.iter().map(|(path, _)| path.clone()).collect();
            let last = sub.rsplit('/').next().filter(|last| !last.is_empty());
            if last.is_some() {
                let close = near(&known, path);
                head.push_str(&format!("`{path}` is not an import path of {}{}\n", self.name, if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) }));
            }
            if let Some(last) = last.filter(|last| names.is_empty() && self.paths.iter().any(|(_, spaces)| spaces.iter().any(|space| space.scope().exports.iter().any(|link| link.name == *last)))) {
                names.push(last.to_owned());
            }
        }
        if self.paths.is_empty() && self.files().is_empty() {
            return self.untyped(&head, sub, &names);
        }
        if names.is_empty() {
            head.push_str(&self.usage().names().unwrap_or_default());
            print!("{}", retold(self.overview(&head, path), self.copy.as_ref(), &self.name));
            return ExitCode::SUCCESS;
        }
        let (text, found) = self.answer(&head, path, &names);
        print!("{}", retold(text, self.copy.as_ref(), &self.name));
        if found { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    /// Reads the declarations behind every import path the package lists.
    fn read_paths(&mut self, asked: &str) {
        let own = manifest(&self.types);
        let mut keys: Vec<String> = match own["exports"].as_object().filter(|map| map.keys().any(|key| key.starts_with('.'))) {
            Some(map) => map.keys().filter_map(|key| key.strip_prefix('.')).filter(|key| (key.is_empty() || plain(key)) && !key.ends_with(".json")).map(str::to_owned).collect(),
            None => vec![String::new()],
        };
        // `./error.js` says nothing that `./error` does not.
        let known: HashSet<String> = keys.iter().cloned().collect();
        keys.retain(|key| [".js", ".mjs", ".cjs"].iter().all(|end| key.strip_suffix(end).is_none_or(|key| !known.contains(key))));
        keys.sort_by_key(|key| (for_one_runtime(key), key.len(), key.clone()));
        let asked = asked[self.name.len()..].to_owned();
        keys.retain(|key| *key != asked);
        keys.insert(0, asked);
        for key in keys {
            let path = format!("{}{key}", self.name);
            let Entry::Types(file) = entry(&self.types, key.trim_start_matches('/')) else { continue };
            let spaces = self.library.module(&file, &path);
            // `x/index` is `x` once more.
            let again = path.strip_suffix("/index").is_some_and(|short| self.paths.iter().any(|(path, _)| path == short));
            if !spaces.is_empty() && !again {
                self.paths.push((path, spaces));
            }
        }
    }

    /// A file as seen from the folder that has the packages.
    fn shown(&self, path: &Path) -> String {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let own = |dir: &Path| real(path).strip_prefix(real(dir)).ok().and_then(|rest| Some(dir.strip_prefix(&self.top).ok()?.join(rest)));
        // pnpm keeps the package elsewhere, but its link is shorter.
        let shown = own(&self.dir).or_else(|| own(&self.types)).or_else(|| real(path).strip_prefix(real(&self.top)).ok().map(Path::to_path_buf));
        shown.unwrap_or_else(|| path.to_path_buf()).display().to_string()
    }

    fn head(&self) -> String {
        let version = |manifest: &Value| manifest["version"].as_str().unwrap_or("without a version").to_owned();
        let mut about: Vec<String> = Vec::new();
        if self.types != self.dir {
            about.push(format!("types: {} {}", self.types.strip_prefix(self.top.join("node_modules")).unwrap_or(&self.types).display(), version(&manifest(&self.types))));
        }
        let guides: Vec<String> = guides::PLACES.iter().map(|place| self.dir.join(place)).filter(|path| path.exists()).map(|path| self.shown(&path)).collect();
        if !guides.is_empty() {
            about.push(format!("guides: {}", guides.join(", ")));
        }
        format!("{} {}{}\n{}", self.name, version(&self.manifest), if about.is_empty() { String::new() } else { format!("  ({})", about.join("; ")) }, self.copy.as_ref().map_or("", |copy| &copy.note))
    }

    /// Whether everything that a class or an interface is made from was found.
    fn based(&mut self, found: &Found) -> bool {
        let space = found.space().clone();
        let bases: Vec<_> = Library::mentions(found).into_iter().filter(|mention| mention.role == Role::Part && found.item().is_some_and(|item| mention.at < item.body.start)).collect();
        bases.iter().all(|base| !self.library.resolve(&space, &base.path).is_empty())
    }

    /// Where the project uses this package.
    fn usage(&self) -> Usage {
        Usage::of(self.copy.as_ref().map_or(&self.top, |copy| &copy.folder), Language::Script, &self.name)
    }

    /// The file that is run for an import path.
    fn script(&self, sub: &str) -> Option<PathBuf> {
        let exports = &self.manifest["exports"];
        let key = if sub.is_empty() { ".".to_owned() } else { format!("./{sub}") };
        fn code(value: &Value) -> Option<&str> {
            match value {
                Value::String(path) => Some(path),
                Value::Object(map) => ["node", "import", "module", "default", "require"].iter().find_map(|key| code(map.get(*key)?)),
                Value::Array(list) => list.iter().find_map(code),
                _ => None,
            }
        }
        let listed = code(&exports[&key]).or_else(|| if sub.is_empty() { code(exports).or_else(|| self.manifest["main"].as_str()) } else { None });
        let file = self.dir.join(listed.unwrap_or(if sub.is_empty() { "index.js" } else { sub }).trim_start_matches("./"));
        let text = file.to_string_lossy().into_owned();
        ["", ".js", ".mjs", ".cjs", "/index.js"].iter().map(|end| PathBuf::from(format!("{text}{end}"))).find(|file| file.is_file())
    }

    /// Every declaration file of the package with its text, those of the way
    /// an `import` takes before the same for a `require`.
    fn files(&mut self) -> &[(PathBuf, String)] {
        if self.all.is_none() {
            let walk = WalkBuilder::new(&self.types).standard_filters(false).filter_entry(|entry| entry.depth() == 0 || entry.file_name() != "node_modules").build();
            let mut files: Vec<PathBuf> = walk.filter_map(Result::ok).map(|entry| entry.into_path()).filter(|path| declares(path)).collect();
            let near = self.paths.first().map(|(_, spaces)| spaces[0].file.path.clone()).unwrap_or_default();
            let ending = |path: &Path| [".d.mts", ".d.cts"].into_iter().find(|end| path.to_string_lossy().ends_with(end)).unwrap_or(".d.ts");
            let stem = |path: &Path| path.to_string_lossy().rsplit_once(".d.").map(|(stem, _)| stem.to_owned()).unwrap_or_default();
            let wanted = ending(&near);
            let shared = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).components().zip(near.components()).take_while(|(a, b)| a == b).count();
            files.sort_by_cached_key(|path| (ending(path) != wanted, std::cmp::Reverse(shared(path)), path.components().count(), path.clone()));
            let mut seen = HashSet::new();
            files.retain(|path| seen.insert(stem(path)));
            self.all = Some(files.into_iter().filter_map(|path| Some((path.clone(), crate::fence::text(path).ok()?))).collect());
        }
        self.all.as_deref().unwrap_or_default()
    }

    /// The files of the package that have this word in them.
    fn with(&mut self, word: &str) -> Vec<Space> {
        let paths: Vec<PathBuf> = self.files().iter().filter(|(_, text)| text.contains(word) && holds(text, word)).map(|(path, _)| path.clone()).take(FILES).collect();
        paths.iter().filter_map(|path| Some(Space { file: self.library.load(path)?, path: Vec::new() })).collect()
    }

    /// The shortest path that code can import this file by.
    fn importable(&self, file: &Path) -> Option<String> {
        let inside = file.strip_prefix(self.types.canonicalize().ok()?).ok()?.to_string_lossy().into_owned();
        let own = manifest(&self.types);
        let (stem, end) = [(".d.ts", ".js"), (".d.mts", ".mjs"), (".d.cts", ".cjs")].into_iter().find_map(|(from, to)| Some((inside.strip_suffix(from)?, to)))?;
        let Some(map) = own["exports"].as_object() else {
            beside(file)?;
            return Some(format!("{}/{}", self.name, stem.trim_end_matches("/index")));
        };
        let real = |path: &Path| path.canonicalize().is_ok_and(|path| path == file);
        let mut found: Vec<String> = map.iter().filter_map(|(key, value)| {
            let ((before, after), to) = (key.split_once('*')?, target(value)?);
            let (from, till) = to.trim_start_matches("./").split_once('*')?;
            let middle = [inside.clone(), format!("{stem}{end}"), format!("{stem}.js")].iter().find_map(|name| Some(name.strip_prefix(from)?.strip_suffix(till)?.to_owned()))?;
            let sub = format!("{}{middle}{after}", before.trim_start_matches("./"));
            matches!(entry(&self.types, &sub), Entry::Types(file) if real(&file)).then(|| format!("{}/{sub}", self.name))
        }).filter(|path| plain(path)).collect();
        found.sort_by_key(|path| (path.len(), path.clone()));
        found.into_iter().next()
    }

    /// Follows `add` from `Queue`. Returns how far that went.
    fn walk(&mut self, from: Vec<Found>, rest: &[&str]) -> (Vec<Found>, usize) {
        let mut at = from;
        for (depth, part) in rest.iter().enumerate() {
            let next = distinct(at.iter().flat_map(|found| self.library.member(found, part)).collect());
            if next.is_empty() {
                return (at, depth);
            }
            at = next;
        }
        (at, rest.len())
    }

    /// Optional packages that an import path cannot do without and that are not here.
    fn absent(&self, path: &str) -> Vec<String> {
        let near = |name: &String| self.dir.canonicalize().unwrap_or_else(|_| self.dir.clone()).ancestors().chain(self.top.ancestors()).any(|dir| dir.join("node_modules").join(name).is_dir());
        left_out(&self.dir, path[self.name.len()..].trim_start_matches('/')).into_iter().filter(|name| !near(name)).collect()
    }

    /// What an exported name leads to, how much of the rest was followed, and
    /// the paths that export it.
    fn leads(&mut self, head: &str, rest: &[&str]) -> Option<(Vec<Found>, usize, Vec<String>)> {
        let mut from: Vec<String> = Vec::new();
        let mut best: Option<(Vec<Found>, usize)> = None;
        for at in 0..self.paths.len() {
            let (path, spaces) = self.paths[at].clone();
            let found = distinct(spaces.iter().flat_map(|space| self.library.exported(space, head)).collect());
            if found.is_empty() {
                continue;
            }
            let (found, depth) = self.walk(found, rest);
            // The same name may be another thing at another path.
            if best.as_ref().is_none_or(|(_, before)| depth > *before) {
                (best, from) = (Some((found, depth)), vec![path]);
            } else if best.as_ref().is_some_and(|(known, before)| *before == depth && known.iter().map(Found::place).eq(found.iter().map(Found::place))) {
                from.push(path);
            }
        }
        if best.is_none() {
            // Paths with a `*` are not listed, so the files tell them.
            let mut hits: Vec<(String, Vec<Found>)> = Vec::new();
            for space in self.with(head) {
                let found = self.library.exported(&space, head);
                if let Some(path) = self.importable(&space.file.path).filter(|_| !found.is_empty()) {
                    hits.push((path, found));
                }
            }
            hits.sort_by_key(|(path, _)| (path.len(), path.clone()));
            if let Some((_, found)) = hits.first().cloned() {
                let place: Vec<_> = found.iter().map(Found::place).collect();
                from = hits.into_iter().filter(|(_, found)| found.iter().map(Found::place).eq(place.iter().cloned())).map(|(path, _)| path).collect();
                best = Some(self.walk(found, rest));
            }
        }
        best.map(|(found, depth)| (found, depth, from))
    }

    fn find(&mut self, want: &str) -> Hit {
        let parts: Vec<&str> = want.split('.').collect();
        let (head, rest) = (parts[0], &parts[1..]);
        let (best, mut from) = self.leads(head, rest).map_or((None, Vec::new()), |(found, depth, from)| (Some((found, depth)), from));
        // A path that would not load is no help while another one does.
        from.sort_by_key(|path| !self.absent(path).is_empty());
        let absent = from.first().map(|path| self.absent(path)).unwrap_or_default();
        from.truncate(if absent.is_empty() { from.iter().take_while(|path| self.absent(path).is_empty()).count().min(2) } else { 1 });
        let mut from = from.iter().map(|path| format!("'{path}'")).collect::<Vec<_>>().join(" or ");
        if !absent.is_empty() {
            from.push_str(&format!(" (fails to load here: it needs {}, which is not installed)", absent.join(" and ")));
        }
        match best {
            Some((found, depth)) if depth == rest.len() => Hit { head: format!("## {want}  from {from}"), found, by: false, missing: false },
            Some((found, depth)) => self.part(want, &from, &found, &rest[depth..]),
            None => self.hidden(want, &parts),
        }
    }

    /// `streamText.onError`: no member of the function, but an option of it.
    fn part(&mut self, want: &str, from: &str, holder: &[Found], rest: &[&str]) -> Hit {
        let last = rest[rest.len() - 1];
        let mut taken: Vec<Found> = Vec::new();
        for found in holder {
            for (role, next) in self.related(found) {
                if role <= Role::Given {
                    taken.push(next);
                }
            }
            // What stands in the braces of the parameters themselves.
            taken.push(found.clone());
        }
        let mut options: Vec<Found> = Vec::new();
        // Options may be made of other options, so what those are made of counts
        // too, the nearest first.
        for _ in 0..3 {
            for found in &taken {
                options.extend(self.library.member(found, last));
                options.extend(self.inline(found, last));
            }
            if !options.is_empty() {
                break;
            }
            taken = taken.iter().flat_map(|found| self.related(found)).filter(|(role, _)| *role == Role::Part).map(|(_, found)| found).collect();
            taken = distinct(taken);
        }
        options = distinct(options);
        options.truncate(3);
        if !options.is_empty() {
            return Hit { head: format!("## {want}  from {from}: an option or a part of what it takes and gives"), found: options, by: true, missing: false };
        }
        let names: BTreeSet<String> = holder.iter().flat_map(|found| self.names_in(found)).collect();
        // How often something is retried is often decided in private.
        let owners: Vec<&str> = holder.iter().filter_map(|found| found.item()).map(|item| item.name.as_str()).collect();
        let private: Vec<Found> = if rest.len() == 1 { self.holders(last, true).into_iter().filter(|found| matches!(found, Found::Member(_, owner, member) if member.hidden && owners.contains(&owner.as_str()))).collect() } else { Vec::new() };
        if !private.is_empty() {
            return Hit { head: format!("## {want}  from {from}: private, so only to read"), found: private, by: false, missing: false };
        }
        let close = close(&names, last);
        // Without a name like it, those that are there say more.
        let all = || {
            let all: Vec<&str> = names.iter().filter(|name| plain(name)).map(String::as_str).take(120).collect();
            if all.is_empty() { String::new() } else { format!(". There are: {}", all.join(", ")) }
        };
        let nested: Vec<Found> = if rest.len() == 1 { self.declared(last) } else { Vec::new() };
        let spaces = holder.iter().any(|found| matches!(found, Found::Space(_)) || found.item().is_some_and(|item| item.sort == Sort::Namespace));
        // A namespace has all its names in one place, so one that is not there
        // is better answered by those that are.
        if !nested.is_empty() && (!spaces || close.is_empty()) {
            return Hit { head: format!("## {want}: not a member, but declared in {}", self.name), found: nested, by: false, missing: false };
        }
        if let Some(first) = close.first() {
            // Only the case is wrong, or this is most likely what was meant.
            let same = first.to_lowercase() == last.to_lowercase();
            let like = same || near(&names, last).first() == Some(first);
            let found: Vec<Found> = if like { distinct(holder.iter().flat_map(|found| self.library.member(found, first)).collect()) } else { Vec::new() };
            let head = if same { format!("## {want}: it is `{first}`, from {from}") } else { format!("## {want}: no such member. Close: {}{}", close.join(", "), if found.is_empty() { all() } else { format!(". This is {first}") }) };
            return Hit { head, found, by: false, missing: !same };
        }
        let held = self.holders(last, false);
        if !held.is_empty() {
            return Hit { head: format!("## {want}: not a member of that, but of"), found: held, by: true, missing: false };
        }
        Hit { head: format!("## {want}: no such member{}", all()), found: Vec::new(), by: false, missing: true }
    }

    /// Members in the braces that a function takes, without a type of their own.
    fn inline(&mut self, found: &Found, name: &str) -> Vec<Found> {
        let code = &found.space().file.code;
        let range = found.tokens();
        let owner = found.item().map_or_else(String::new, |item| item.name.clone());
        let Some(from) = range.clone().find(|at| code.is(*at, b'(')) else { return Vec::new() };
        let mut out = Vec::new();
        for at in from..range.end {
            // `{ a, b }: Options` only gives them names of its own.
            let end = code.next(at);
            let names = code.is(at, b'{') && (code.is(at - 1, b'(') || code.is(at - 1, b',')) && (code.is(end, b':') || code.is(end, b'?') && code.is(end + 1, b':'));
            if code.is(at, b'{') && !names {
                out.extend(code.members(at + 1..code.next(at).saturating_sub(1).max(at + 1)).into_iter().filter(|member| member.name == name && !member.hidden).map(|member| Found::Member(found.space().clone(), owner.clone(), member)));
            }
        }
        out
    }

    /// The names one can write behind a dot.
    fn names_in(&mut self, found: &Found) -> Vec<String> {
        match (found, found.item()) {
            (Found::Space(space), _) => self.library.names(space).into_iter().map(|(name, _)| name).collect(),
            (Found::Item(space, at), Some(item)) if item.inner.is_some() => {
                let inner = Space { file: space.file.clone(), path: space.path.iter().copied().chain([*at]).collect() };
                self.library.names(&inner).into_iter().map(|(name, _)| name).collect()
            }
            (_, Some(item)) if matches!(item.sort, Sort::Class | Sort::Interface | Sort::Enum) => found.space().file.code.members(item.body.clone()).into_iter().filter(|member| !member.hidden).map(|member| member.name).collect(),
            _ => Vec::new(),
        }
    }

    /// Something that no import path exports under this name.
    fn hidden(&mut self, want: &str, parts: &[&str]) -> Hit {
        let (head, rest) = (parts[0], &parts[1..]);
        // `exponential` of `Schedule`.
        let mut nested: Vec<(String, Vec<Found>)> = Vec::new();
        for (path, spaces) in self.paths.clone() {
            for space in &spaces {
                for (name, inner) in self.namespaces(space, head) {
                    let found = self.library.exported(&inner, head);
                    if !found.is_empty() && !nested.iter().any(|(_, known)| known.iter().map(Found::place).eq(found.iter().map(Found::place))) {
                        nested.push((format!("{name}.{head} from '{path}'"), found));
                    }
                }
            }
        }
        if let [(name, found)] = nested.as_slice() {
            let (found, depth) = self.walk(found.clone(), rest);
            let head = format!("## {want}: exported as {name}");
            return if depth == rest.len() { Hit { head, found, by: false, missing: false } } else { self.part(want, name, &found, &rest[depth..]) };
        }
        let mut found = self.declared(head);
        let mut place = self.name.clone();
        let mut held = if found.is_empty() && rest.is_empty() { self.holders(head, false) } else { Vec::new() };
        if found.is_empty()
            && held.is_empty()
            && let Some((other, hits)) = self.elsewhere(head)
        {
            (found, place) = (hits, other);
        }
        if !found.is_empty() {
            let (found, depth) = self.walk(found, rest);
            let head = format!("## {want}: declared in {place}, but not exported by {}", self.name);
            return if depth == rest.len() { Hit { head, found, by: false, missing: false } } else { self.part(want, &format!("{place}, not exported"), &found, &rest[depth..]) };
        }
        let mut names: BTreeSet<String> = BTreeSet::new();
        for (_, spaces) in self.paths.clone() {
            names.extend(spaces.iter().flat_map(|space| self.library.names(space)).map(|(name, _)| name));
        }
        let mut close: Vec<String> = nested.into_iter().map(|(name, _)| name).take(6).chain(close(&names, head)).collect();
        if held.is_empty() && rest.is_empty() {
            held = self.holders(head, true);
        }
        if held.is_empty() && rest.is_empty() {
            let written = self.written(head);
            if !written.is_empty() {
                return Hit { head: format!("## {want}: no export, but a value in"), found: written, by: false, missing: false };
            }
            close.extend(self.library.members_like(head));
        }
        let close = if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) };
        let lost = self.copy.as_ref().and_then(|_| fetch::elsewhere(&self.library.lost(), "npm")).filter(|_| held.is_empty());
        let head = if let Some(lost) = lost { format!("## {want}: not seen in {}{close}{lost}", self.name) } else if held.is_empty() { format!("## {want}: not exported by {}{close}", self.name) } else { format!("## {want}: no export{close}. A member of") };
        Hit { head, missing: held.is_empty(), found: held, by: true }
    }

    /// The namespaces a space exports whose text has this word in it.
    fn namespaces(&mut self, space: &Space, word: &str) -> Vec<(String, Space)> {
        let scope = space.scope();
        let links: Vec<String> = scope.exports.iter().filter(|link| link.name != "default").map(|link| link.name.clone()).collect();
        let mut out: Vec<(String, Space)> = scope.items.iter().enumerate().filter(|(_, item)| item.sort == Sort::Namespace && item.exported).map(|(at, item)| (item.name.clone(), Space { file: space.file.clone(), path: space.path.iter().copied().chain([at]).collect() })).collect();
        for name in links {
            for found in self.library.exported(space, &name) {
                match &found {
                    Found::Space(inner) if inner.file.path != space.file.path => out.push((name.clone(), inner.clone())),
                    Found::Item(space, at) if found.item().is_some_and(|item| item.sort == Sort::Namespace) => out.push((name.clone(), Space { file: space.file.clone(), path: space.path.iter().copied().chain([*at]).collect() })),
                    _ => {}
                }
            }
        }
        out.retain(|(_, space)| space.file.code.text.contains(word));
        out
    }

    /// Declarations of this name anywhere in the package.
    fn declared(&mut self, name: &str) -> Vec<Found> {
        let spaces = self.with(name);
        pick(&spaces, name)
    }

    /// Declarations of this name in the packages that this one builds on.
    fn elsewhere(&mut self, name: &str) -> Option<(String, Vec<Found>)> {
        let named: BTreeSet<String> = self.library.named().iter().filter_map(|name| package(name)).filter(|name| *name != self.name && plain(name)).map(str::to_owned).collect();
        named.into_iter().find_map(|other| {
            let dir = [self.dir.join("node_modules"), self.dir.canonicalize().ok()?.ancestors().find(|dir| dir.ends_with("node_modules"))?.to_path_buf(), self.top.join("node_modules")].into_iter().map(|dir| dir.join(&other)).find(|dir| dir.is_dir())?;
            let mut next = Self { library: Library::default(), top: self.top.clone(), name: other.clone(), types: dir.clone(), manifest: manifest(&dir), dir, paths: Vec::new(), all: None, scripts: BTreeMap::new(), shelf: None, copy: None };
            let found = next.declared(name);
            (!found.is_empty()).then_some((other, found))
        })
    }

    /// The types that have this text as a value, like `type: "text-delta"`.
    fn written(&mut self, text: &str) -> Vec<Found> {
        let mut out = Vec::new();
        for space in self.with(text) {
            let code = &space.file.code;
            for (at, item) in space.scope().items.iter().enumerate() {
                if matches!(item.sort, Sort::Interface | Sort::Type | Sort::Enum) && item.body.clone().any(|at| code.quoted(at) == Some(text)) {
                    out.push(Found::Item(space.clone(), at));
                }
            }
        }
        out.sort_by_key(|found| found.tokens().len());
        out.truncate(2);
        out
    }

    /// The types that have a member of this name. The private ones too when there
    /// is nothing else, for where their code is.
    fn holders(&mut self, name: &str, private: bool) -> Vec<Found> {
        let mut out = Vec::new();
        for space in self.with(name) {
            for (at, item) in space.scope().items.iter().enumerate() {
                if matches!(item.sort, Sort::Class | Sort::Interface | Sort::Type | Sort::Function | Sort::Variable) {
                    let holder = Found::Item(space.clone(), at);
                    let code = &space.file.code;
                    let mut held: Vec<Found> = match item.sort {
                        Sort::Class | Sort::Interface => code.members(item.body.clone()).into_iter().filter(|member| member.name == name && member.hidden == private).map(|member| Found::Member(space.clone(), item.name.clone(), member)).collect(),
                        Sort::Type if code.is(item.body.start, b'{') => code.members(item.body.start + 1..item.body.end.saturating_sub(1)).into_iter().filter(|member| member.name == name).map(|member| Found::Member(space.clone(), item.name.clone(), member)).collect(),
                        _ => Vec::new(),
                    };
                    if held.is_empty() && matches!(item.sort, Sort::Function | Sort::Variable) {
                        held = self.inline(&holder, name);
                    }
                    out.extend(held.into_iter().take(1));
                }
            }
            if out.len() >= 4 {
                break;
            }
        }
        out.truncate(4);
        out
    }

    /// Where a value of an asked type is handed over, the shortest way first:
    /// `RateLimiterOptions` alone does not say that it is the `limiter` of a worker.
    fn goes(&mut self, found: &Found, steps: usize) -> Vec<(usize, String)> {
        let Some(name) = found.item().filter(|item| matches!(item.sort, Sort::Interface | Sort::Type)).map(|item| item.name.clone()) else { return Vec::new() };
        let mut out: Vec<(usize, String)> = Vec::new();
        for space in self.with(&name) {
            let code = &space.file.code;
            for (at, item) in space.scope().items.iter().enumerate() {
                let holder = Found::Item(space.clone(), at);
                if holder.place() == found.place() || !self.usable(&holder) {
                    continue;
                }
                let members = match item.sort {
                    Sort::Class | Sort::Interface => code.members(item.body.clone()),
                    Sort::Type if code.is(item.body.start, b'{') => code.members(item.body.start + 1..item.body.end.saturating_sub(1)),
                    _ => Vec::new(),
                };
                let mut on = item.sort == Sort::Interface && self.names(&holder, found, Role::Part);
                // `<TOOLS extends ToolSet>(options: { tools: TOOLS })` takes one too.
                let open = item.body.start;
                let bound = code.is(open, b'<') && (open..code.next(open)).any(|at| code.word(at) == name);
                if item.sort == Sort::Function && (bound || self.names(&holder, found, Role::Taken)) {
                    out.push((1, format!("{}({})", item.name, takes(code, item.body.start))));
                }
                for member in members.into_iter().filter(|member| !member.hidden && !member.name.is_empty()) {
                    let (own, called) = (member.name.clone(), matches!(code.kind(member.rest.start), Some(Kind::Mark(b'('))));
                    let given = takes(code, member.rest.start);
                    let part = Found::Member(space.clone(), item.name.clone(), member);
                    match item.sort {
                        Sort::Class if self.names(&part, found, Role::Taken) => out.push(if own == "constructor" { (0, format!("new {}({given})", item.name)) } else { (2, format!("{}.{own}({given})", item.name)) }),
                        Sort::Class => {}
                        _ if called && self.names(&part, found, Role::Taken) => out.push((2, format!("{}.{own}({given})", item.name))),
                        _ if !called && self.names(&part, found, Role::Part) => {
                            on = false;
                            let then = if steps > 0 { self.goes(&holder, steps - 1).into_iter().next() } else { None };
                            out.push(then.map_or((3, format!("{}.{own}", item.name)), |(rank, way)| (rank.max(1), format!("{}.{own}, for {way}", item.name))));
                        }
                        _ => {}
                    }
                }
                // What one interface takes over from another goes where that one goes.
                if on && steps > 0 {
                    out.extend(self.goes(&holder, steps - 1).into_iter().take(1).map(|(rank, way)| (rank.max(1), way)));
                }
            }
        }
        out.sort_by_key(|(rank, way)| (*rank, way.len()));
        let mut seen = HashSet::new();
        out.retain(|(_, way)| seen.insert(way.clone()));
        out.truncate(3);
        out
    }

    /// Whether code that uses the package can name this.
    fn usable(&mut self, holder: &Found) -> bool {
        let Some(name) = holder.item().map(|item| item.name.clone()) else { return false };
        let spaces: Vec<Space> = self.paths.iter().flat_map(|(_, spaces)| spaces.clone()).collect();
        spaces.iter().any(|space| self.library.exported(space, &name).iter().any(|hit| hit.place() == holder.place()))
    }

    /// Whether `holder` mentions this very type, for this or for a closer use.
    fn names(&mut self, holder: &Found, found: &Found, role: Role) -> bool {
        let word = found.item().map(|item| item.name.clone());
        let space = holder.space().clone();
        Library::mentions(holder).into_iter().filter(|mention| mention.role == role && mention.path.last() == word.as_ref()).any(|mention| self.library.resolve(&space, &mention.path).iter().any(|hit| hit.place() == found.place()))
    }

    /// The types that something mentions, with what each is for.
    fn related(&mut self, found: &Found) -> Vec<(Role, Found)> {
        let space = found.space().clone();
        let mut out: Vec<(Role, Found)> = Vec::new();
        for mention in Library::mentions(found) {
            // `Parameters<typeof run>[0]`: what `run` takes is the type.
            let value = mention.at > 0 && space.file.code.word(mention.at - 1) == "typeof";
            for hit in self.library.resolve(&space, &mention.path) {
                let sort = hit.item().map(|item| item.sort);
                let base = mention.role == Role::Part && matches!(sort, Some(Sort::Class)) && found.item().is_some_and(|item| item.sort != Sort::Type);
                let counts = base || matches!(sort, Some(Sort::Interface | Sort::Type | Sort::Enum)) || (value && matches!(sort, Some(Sort::Function)));
                let builtin = hit.space().file.path.to_string_lossy().replace('\\', "/");
                let foreign = ["/node_modules/typescript/", "/node_modules/@types/node/"].iter().any(|part| builtin.contains(part));
                if counts && !foreign && hit.place() != found.place() {
                    match out.iter_mut().find(|(_, known)| known.place() == hit.place()) {
                        Some(known) => known.0 = known.0.min(mention.role),
                        None => out.push((mention.role, hit)),
                    }
                }
            }
        }
        out
    }

    /// The types behind the asked names, one level down. A type that is only
    /// made of others is told by those. Each comes with its rank: first options
    /// and the parts of an asked type, then what else goes in or comes out, then
    /// the options that those take, and what else is in them if there is room.
    fn used(&mut self, asked: &[Found]) -> Vec<(usize, Found)> {
        let mut shown: HashSet<_> = asked.iter().map(Found::place).collect();
        let options = |found: &Found| found.item().is_some_and(|item| optional(&item.name));
        let mut first: Vec<(usize, Role, Found)> = Vec::new();
        // `create: CreateFunction` says nothing yet: what that type takes counts
        // as if it stood there.
        let mut asked = asked.to_vec();
        for at in 0..asked.len() {
            if asked[at].item().is_none_or(|item| item.sort == Sort::Variable) {
                let calls = self.related(&asked[at]).into_iter().filter(|(role, hit)| *role != Role::Taken && calls(hit)).map(|(_, hit)| hit);
                asked.extend(calls.collect::<Vec<_>>());
            }
        }
        for found in &asked {
            let made = found.item().is_some_and(|item| matches!(item.sort, Sort::Type | Sort::Interface));
            for (role, hit) in self.related(found) {
                let rank = usize::from(!(options(&hit) && role < Role::Given || made && role == Role::Part));
                match first.iter_mut().find(|(_, _, known)| known.place() == hit.place()) {
                    Some(known) => (known.0, known.1) = (known.0.min(rank), known.1.min(role)),
                    None => first.push((rank, role, hit)),
                }
            }
        }
        first.sort_by_key(|(rank, role, _)| (*rank, *role));
        let mut out = Vec::new();
        for (rank, _, found) in first {
            self.add(found, 0, &mut shown, &mut |found| out.push((rank, found)));
        }
        for (_, found) in out.clone() {
            for (_, hit) in self.related(&found) {
                if options(&hit) {
                    self.add(hit, 0, &mut shown, &mut |found| out.push((2, found)));
                }
            }
        }
        for (_, found) in out.clone().into_iter().filter(|(_, found)| options(found)) {
            for (_, hit) in self.related(&found).into_iter().filter(|(role, _)| *role != Role::Part) {
                self.add(hit, 0, &mut shown, &mut |found| out.push((3, found)));
            }
        }
        out
    }

    fn add(&mut self, found: Found, depth: usize, shown: &mut HashSet<crate::library::Place>, out: &mut dyn FnMut(Found)) {
        if helper(&found) || !shown.insert(found.place()) {
            return;
        }
        out(found.clone());
        if depth < 3 {
            for (_, part) in self.related(&found).into_iter().filter(|(role, _)| *role == Role::Part) {
                self.add(part, depth + 1, shown, out);
            }
        }
    }

    /// The code of a function or a method, when it is short.
    fn body(&mut self, found: &Found) -> Option<String> {
        let runs = match (found, found.item()) {
            // The types of a private one say nothing of what it takes.
            (Found::Member(space, _, member), _) => member.hidden || member.all.clone().any(|at| space.file.code.is(at, b'(')),
            (_, Some(item)) => matches!(item.sort, Sort::Function | Sort::Variable),
            _ => false,
        };
        let (path, line) = self.code(found).filter(|_| runs)?;
        let text = body(self.scripts.get(&path)?, line?, BODY)?;
        // `export { x }` and the like say nothing.
        (text.lines().count() > 1 || text.contains("=>")).then(|| format!("// {}:{}\n{text}\n", self.shown(&path), line.unwrap_or_default()))
    }

    /// Where something is declared, and where its code is.
    fn place(&mut self, found: &Found) -> String {
        let file = found.space().file.clone();
        let mut out = self.shown(&file.path);
        if !matches!(found, Found::Space(_)) {
            out.push_str(&format!(":{}", file.code.line(found.tokens().start)));
        }
        if let Some((path, line)) = self.code(found) {
            out.push_str(&format!("  code: {}{}", self.shown(&path), line.map(|line| format!(":{line}")).unwrap_or_default()));
        }
        out
    }

    /// The file and the line that something is written in.
    fn code(&mut self, found: &Found) -> Option<(PathBuf, Option<usize>)> {
        // `tool$1` is what a bundler made of `tool`.
        fn plainly(name: &str) -> &str {
            name.rsplit_once('$').filter(|(name, count)| !name.is_empty() && !count.is_empty() && count.chars().all(|c| c.is_ascii_digit())).map_or(name, |(name, _)| name)
        }
        let file = found.space().file.clone();
        let (owner, name) = match (found, found.item()) {
            (Found::Member(_, owner, member), _) => (Some(owner.clone()), member.name.clone()),
            (_, Some(item)) if matches!(item.sort, Sort::Function | Sort::Class | Sort::Variable | Sort::Enum) => (None, item.name.clone()),
            (Found::Space(_), _) => return beside(&file.path).map(|path| (path, None)),
            _ => return None,
        };
        let own = beside(&file.path);
        let mut place = own.as_ref().and_then(|own| self.defined(std::slice::from_ref(own), owner.as_deref(), plainly(&name)));
        if place.is_none() {
            // A bundle has its code in parts with other names.
            let entries: Vec<PathBuf> = self.paths.first().map(|(path, _)| path[self.name.len()..].trim_start_matches('/').to_owned()).and_then(|sub| self.script(&sub)).into_iter().collect();
            let dirs: Vec<PathBuf> = entries.iter().filter(|_| own.is_none()).chain([&file.path]).filter_map(|path| path.parent()).flat_map(|dir| [dir.to_path_buf(), dir.join("chunks"), dir.join("_chunks")]).collect();
            let mut near = entries;
            for dir in dirs {
                let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| ["js", "mjs", "cjs"].iter().any(|known| end == *known))).collect();
                files.sort();
                files.retain(|path| !near.contains(path));
                near.extend(files);
            }
            near.truncate(FILES * 2);
            // In a folder with a file for each part of the source, the next file
            // may have another thing of this name.
            if own.is_none() || near.len() < FILES {
                place = self.defined(&near, owner.as_deref(), plainly(&name));
            }
        }
        // For a type there is nothing to see in the code.
        place.map(|(path, line)| (path, Some(line))).or_else(|| own.filter(|_| owner.is_none()).map(|path| (path, None)))
    }

    fn defined(&mut self, files: &[PathBuf], owner: Option<&str>, name: &str) -> Option<(PathBuf, usize)> {
        files.iter().find_map(|path| {
            let code = self.scripts.entry(path.clone()).or_insert_with(|| crate::fence::text(path).unwrap_or_default());
            let line = Some(&*code).filter(|code| code.contains(name)).and_then(|code| defines(code, owner, name))?;
            Some((path.clone(), line))
        })
    }

    /// Everything about the asked names, and whether there was any of it.
    fn answer(&mut self, head: &str, path: &str, names: &[String]) -> (String, bool) {
        let (mut pieces, mut asked, mut any): (Vec<Piece<Found>>, Vec<Found>, bool) = (Vec::new(), Vec::new(), false);
        // The namespaces among them, by the piece that names what they hold.
        let mut spaces: Vec<(usize, Space)> = Vec::new();
        for want in names {
            let hit = self.find(want);
            if hit.missing && search::worded(want) {
                let (head, found) = self.task(want, path);
                any |= found;
                pieces.push(Piece { name: want.clone(), head, parts: Vec::new(), asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
                continue;
            }
            any |= !hit.missing;
            let mut head = format!("\n{}\n", hit.head);
            if let Some(line) = Some(&hit).filter(|hit| hit.missing).and_then(|hit| self.alike(want, &hit.head)) {
                head.push_str(&format!("{line}\n"));
            }
            let mut parts: Vec<Part<Found>> = Vec::new();
            // Two names may stand for one thing.
            if let Some(first) = hit.found.first()
                && let Some(known) = pieces.iter().find(|piece| piece.parts.len() == hit.found.len() && piece.parts.iter().zip(&hit.found).all(|(part, found)| part.found.place() == found.place()))
                && !matches!(first, Found::Space(_))
            {
                let head = format!("{head}The same as `{}` above.\n", known.name);
                pieces.push(Piece { name: want.clone(), head, parts, asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
                continue;
            }
            for found in hit.found {
                if let Some(inner) = space_of(&found) {
                    spaces.push((pieces.len(), inner));
                }
                if let Found::Space(space) = &found {
                    head.push_str(&format!("{}\n", self.place(&found)));
                    head.push_str(&self.listed(space, usize::MAX));
                    continue;
                }
                let mut before = Vec::new();
                let same = |part: &&mut Part<Found>| part.found.space().file.path == found.space().file.path && !hit.by;
                let place = self.place(&found);
                match parts.iter_mut().find(same).and_then(|part| part.before.first_mut()) {
                    // An interface comes with its value, which has the code.
                    Some(known) if !known.contains("  code: ") => known.extend(place.split_once("  code: ").map(|(_, code)| format!("  code: {code}"))),
                    Some(_) => {}
                    None => before.push(place),
                }
                if let Found::Member(_, owner, _) = &found
                    && hit.by
                {
                    before.push(format!("in {owner}:"));
                }
                let ways: Vec<String> = self.goes(&found, 2).into_iter().map(|(_, way)| way).collect();
                if !ways.is_empty() {
                    before.push(format!("// goes into: {}", ways.join("; ")));
                }
                asked.push(found.clone());
                parts.push(Part { before, found });
            }
            pieces.push(Piece { name: want.clone(), head, parts, asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
        }
        asked.extend(self.unfold(&mut pieces, &spaces));
        let used: Vec<(usize, Found)> = self.used(&asked).into_iter().filter(|(_, found)| !empty(found)).collect();
        for (at, (rank, found)) in used.into_iter().enumerate() {
            let head = if at == 0 { "\n## types used above\n".to_owned() } else { String::new() };
            let name = found.full();
            // `Options` alone could be anyone's.
            let before = if name.contains('.') { vec![format!("// {name}:")] } else { Vec::new() };
            pieces.push(Piece { name, head, parts: vec![Part { before, found }], asked: false, rank, measure: Measure { docs: SENTENCE, lines: USED_LINES, wide: 400 }, named: false });
        }
        let folder = if names.len() < MANY { None } else { shared(&pieces) };
        let head = &if let Some(folder) = &folder {
            pieces.iter_mut().flat_map(|piece| &mut piece.parts).flat_map(|part| &mut part.before).for_each(|line| *line = line.replace(folder.as_str(), ""));
            format!("{}\nThe files named below are in {folder}\n", head.trim_end_matches('\n'))
        } else {
            head.to_owned()
        };
        let names: Vec<String> = names.iter().filter(|name| !search::worded(name)).cloned().collect();
        let guides = guides::sections(&guides::documents(&self.dir), &names, |path| self.shown(path));
        let named = asked.iter().take(pieces.iter().filter(|piece| piece.asked).map(|piece| piece.parts.len()).sum()).cloned().collect::<Vec<_>>();
        let mut bodies: Vec<String> = Vec::new();
        named.iter().filter_map(|found| self.body(found)).for_each(|body| if !bodies.contains(&body) { bodies.push(body) });
        (fit(head, path, pieces, &guides, &[("how this project uses it", self.usage().shown(&names)), ("how it is written", bodies)], match &self.copy { _ if names.is_empty() => "", Some(_) => fetch::ENOUGH, None => ENOUGH }), any)
    }

    /// Shows what a small namespace holds instead of its names alone.
    fn unfold(&mut self, pieces: &mut [Piece<Found>], spaces: &[(usize, Space)]) -> Vec<Found> {
        let mut out = Vec::new();
        for (at, space) in spaces {
            let names = self.library.names(space);
            if names.len() > 60 {
                continue;
            }
            let found: Vec<Found> = names.into_iter().filter(|(name, _)| name != "default").flat_map(|(name, _)| self.library.exported(space, &name)).filter(|found| space_of(found).is_none()).collect();
            let parts: Vec<Part<Found>> = distinct(found).into_iter().map(|found| Part { before: Vec::new(), found }).collect();
            let whole = Piece { name: String::new(), head: String::new(), parts, asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: 40, wide: 600 }, named: false };
            let size = whole.text().chars().count();
            if size <= WHOLE && size + pieces.iter().map(|piece| piece.text().chars().count()).sum::<usize>() <= ROOM {
                out.extend(whole.parts.iter().map(|part| part.found.clone()));
                pieces[*at].parts.extend(whole.parts);
            }
        }
        out
    }

    /// The names of a space, values before types.
    fn listed(&mut self, space: &Space, most: usize) -> String {
        let (values, types): (Vec<_>, Vec<_>) = self.library.names(space).into_iter().partition(|(_, value)| *value);
        let line = |title: &str, names: Vec<(String, bool)>| match names.len() {
            0 => String::new(),
            count if count > most => format!("  {title}: {}, ... {} more\n", names[..most].iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", "), count - most),
            _ => format!("  {title}: {}\n", names.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")),
        };
        line("values", values) + &line("types", types)
    }

    /// What the package exports, by import path.
    fn overview(&mut self, head: &str, asked: &str) -> String {
        let paths: Vec<(String, Vec<Space>)> = self.paths.clone().into_iter().filter(|(path, _)| asked == self.name || path == asked || self.paths[0].0 != asked).collect();
        let patterns: Vec<String> = self.manifest["exports"].as_object().into_iter().flat_map(|map| map.keys()).filter(|key| key.contains('*') && plain(&key.replace('*', "x")) && ![".js", ".mjs", ".cjs", ".json"].iter().any(|end| key.ends_with(end))).map(|key| format!("{}{}", self.name, &key[1..])).collect();
        let mut end = format!("\nSignatures, options and what is deprecated: byheart look {asked} <names>\n");
        if asked == self.name && !patterns.is_empty() {
            end = format!("\nAlso: {}\n{end}", patterns.join(", "));
        }
        let whole = |most: (usize, usize), this: &mut Self| {
            let mut out = head.to_owned();
            for (at, (path, spaces)) in paths.iter().enumerate() {
                let most = if at == 0 { most.0 } else { most.1 };
                let count = spaces.iter().map(|space| this.library.names(space).len()).sum::<usize>();
                let absent = this.absent(path);
                let fails = if absent.is_empty() { String::new() } else { format!("  fails to load here: it needs {}, which is not installed", absent.join(" and ")) };
                out.push_str(&format!("\n{path} ({count}){fails}\n"));
                if most > 0 {
                    spaces.iter().for_each(|space| out.push_str(&this.listed(space, most)));
                }
            }
            out
        };
        for most in [(usize::MAX, usize::MAX), (usize::MAX, 60), (usize::MAX, 25), (usize::MAX, 10), (usize::MAX, 0), (300, 0), (100, 0)] {
            let out = whole(most, self);
            if out.chars().count() + end.chars().count() < MOST - TAIL {
                let left = if most.1 == usize::MAX { String::new() } else { format!("Left out: the rest of the names of some paths. All of them: byheart look {}\n", paths.get(1).map_or(asked, |(path, _)| path)) };
                return out + &end + &left;
            }
        }
        let short: String = whole((40, 0), self).chars().take(MOST - TAIL).collect();
        format!("{short}\n// Left out: the rest of the paths. One of them: byheart look {asked}\n")
    }
}

/// All of a declaration, without what its comments say.
const FULL: Measure = Measure { docs: SENTENCE, lines: usize::MAX, wide: 100_000 };

impl Version for Installed {
    fn number(&self) -> String {
        self.manifest["version"].as_str().unwrap_or_default().to_owned()
    }

    fn dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn told(&mut self, want: &str) -> Told {
        let parts: Vec<&str> = want.split('.').collect();
        let (head, rest) = (parts[0], &parts[1..]);
        let Some((found, depth, _)) = self.leads(head, rest) else {
            // A module that is one value has no name for it, and names may
            // come from a package that is not here.
            let sure = head != "default" && !self.paths.is_empty() && self.elsewhere(head).is_none();
            let mut names: BTreeSet<String> = BTreeSet::new();
            for (_, spaces) in self.paths.clone() {
                names.extend(spaces.iter().flat_map(|space| self.library.names(space)).map(|(name, _)| name));
            }
            return if sure { Told::Gone(close(&names, head)) } else { Told::Unsure };
        };
        if depth < rest.len() {
            // It may come with a base that nobody can follow here.
            let whole = found.iter().all(|found| found.item().is_some_and(|item| matches!(item.sort, Sort::Class | Sort::Interface | Sort::Enum))) && found.iter().all(|found| self.based(found));
            let names: BTreeSet<String> = found.iter().flat_map(|found| self.names_in(found)).collect();
            return if whole { Told::Gone(close(&names, rest[depth])) } else { Told::Unsure };
        }
        let behind = self.used(&found).into_iter().map(|(_, found)| (found.full(), lines(&found, FULL, None))).collect();
        let outdated = found.iter().filter_map(|found| about(found, SENTENCE)).find_map(|note| note.find("deprecated").map(|at| note[at..].to_owned()));
        // A namespace is only the way to its names.
        Told::Said(Said { own: found.iter().filter(|found| !matches!(found, Found::Space(_))).map(|found| lines(found, FULL, None)).collect(), behind, outdated })
    }
}

/// The declarations of `name` in some files, one for each that says the same.
fn pick(spaces: &[Space], name: &str) -> Vec<Found> {
    fn into(space: &Space, name: &str, out: &mut Vec<Found>) {
        for (at, item) in space.scope().items.iter().enumerate() {
            if item.name == name && item.sort != Sort::Module {
                out.push(Found::Item(space.clone(), at));
            } else if item.inner.is_some() {
                into(&Space { file: space.file.clone(), path: space.path.iter().copied().chain([at]).collect() }, name, out);
            }
        }
    }
    let mut out = Vec::new();
    spaces.iter().for_each(|space| into(space, name, &mut out));
    // A package that is built twice has everything twice.
    let mut seen = HashSet::new();
    out.retain(|found| {
        let (code, range) = (&found.space().file.code, found.tokens());
        seen.insert(range.map(|at| code.word(at)).collect::<Vec<_>>().join(" "))
    });
    out.truncate(3);
    out
}

/// What is inside something, when it is a namespace.
fn space_of(found: &Found) -> Option<Space> {
    match found {
        Found::Space(space) => Some(space.clone()),
        Found::Item(space, at) if found.item().is_some_and(|item| item.sort == Sort::Namespace) => Some(Space { file: space.file.clone(), path: space.path.iter().copied().chain([*at]).collect() }),
        _ => None,
    }
}

/// Whether a type is that of a function.
fn calls(found: &Found) -> bool {
    let Some(item) = found.item().filter(|item| matches!(item.sort, Sort::Type | Sort::Interface)) else { return false };
    let code = &found.space().file.code;
    let start = item.body.start;
    let open = |at: usize| code.is(at, b'(') || code.is(at, b'<');
    match item.sort {
        Sort::Type => open(start) || code.word(start) == "typeof",
        _ => code.members(item.body.clone()).first().is_some_and(|member| open(member.all.start)),
    }
}

/// The names of what is taken in the brackets that open here.
fn takes(code: &Code, open: usize) -> String {
    let open = if code.is(open, b'<') { code.next(open) } else { open };
    if !code.is(open, b'(') {
        return String::new();
    }
    let names = code.parts(open + 1..code.next(open).saturating_sub(1), b',').into_iter().filter(|part| !part.is_empty());
    names.map(|part| part.into_iter().find(|at| code.kind(*at) == Some(Kind::Word) || code.is(*at, b'{')).map_or("...", |at| if code.is(at, b'{') { "{...}" } else { code.word(at) })).collect::<Vec<_>>().join(", ")
}

/// An interface with nothing in it, which only sets types apart.
fn empty(found: &Found) -> bool {
    found.item().is_some_and(|item| item.sort == Sort::Interface && !found.space().file.code.members(item.body.clone()).iter().any(|member| !member.hidden && !member.name.is_empty() && !member.name.starts_with('[')))
}

/// A type that works out another one, which nobody writes or reads values of.
fn helper(found: &Found) -> bool {
    let Some(item) = found.item().filter(|item| item.sort == Sort::Type) else { return false };
    let code = &found.space().file.code;
    let mut at = item.body.start;
    while at < item.body.end {
        if code.word(at) == "extends" || code.word(at) == "infer" {
            return true;
        }
        at = code.next(at);
    }
    // `{ [K in keyof T]: T[K] }`
    code.is(item.body.start, b'{') && code.is(item.body.start + 1, b'[') && code.word(item.body.start + 3) == "in"
}

/// The folder that all the files of the asked names are in, with its `/`.
fn shared(pieces: &[Piece<Found>]) -> Option<String> {
    let lines = pieces.iter().filter(|piece| piece.asked).flat_map(|piece| &piece.parts).filter_map(|part| part.before.first());
    let mut files = lines.flat_map(|line| line.split("  code: ")).filter(|file| file.contains('/'));
    let first = files.next()?;
    let mut folder = &first[..=first.rfind('/')?];
    for file in files {
        while !file.starts_with(folder) {
            folder = &folder[..=folder.trim_end_matches('/').rfind('/')?];
        }
    }
    folder.contains("node_modules/").then(|| folder.to_owned())
}

/// The packages that the project of this folder asks for, as they are installed.
fn versions(folder: &Path) -> String {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for dir in above(folder, "package.json") {
        let own = manifest(&dir);
        for name in ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"].iter().filter_map(|key| own[key].as_object()).flat_map(|map| map.keys()) {
            if !name.starts_with("@types/") && plain(name) && !out.contains_key(name) {
                let found = dir.ancestors().map(|dir| dir.join("node_modules").join(name)).find(|dir| dir.is_dir());
                if let Some(version) = found.and_then(|dir| manifest(&dir)["version"].as_str().filter(|version| plain(version)).map(str::to_owned)) {
                    out.insert(name.clone(), version);
                }
            }
        }
    }
    named("Installed here", out)
}

/// Packages with their versions, on one line.
fn named(title: &str, all: BTreeMap<String, String>) -> String {
    const NAMED: usize = 40;
    let more = all.len().saturating_sub(NAMED);
    let named: Vec<String> = all.into_iter().take(NAMED).map(|(name, version)| format!("{name} {version}")).collect();
    if named.is_empty() { String::new() } else { format!("{title}: {}{}. Answer and write for these versions; what you remember may be of another one.\n", named.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }) }
}

/// What reading an answer saves.
fn instead(npm: bool, crates: bool, python: bool, go: bool) -> String {
    let joined = |list: &[&str]| list.split_last().map_or_else(String::new, |(last, before)| if before.is_empty() { (*last).to_owned() } else { format!("{} and {last}", before.join(", ")) });
    let chosen = |all: [(bool, &'static str); 4]| all.into_iter().filter(|(is, _)| *is).map(|(_, what)| what).collect::<Vec<_>>();
    let places = chosen([(npm, "node_modules"), (crates, "~/.cargo"), (python, "site-packages"), (go, "the module cache")]);
    let sources = chosen([(crates, "crates"), (python, if go { "Python packages" } else { "packages" }), (go, "modules"), (false, "")]);
    let types = if npm { ".d.ts files" } else { "" };
    let sources = if sources.is_empty() { String::new() } else { format!("the source of {}", joined(&sources)) };
    let read = joined(&[types, &sources].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>());
    if places.len() == 1 { format!("It takes the place of searching {} and reading {read}.", places[0]) } else { format!("It takes the place of searching {}, and of reading {read}.", joined(&places)) }
}

/// What an agent hears as its session starts, in a project with packages.
pub fn announcement(folder: &Path) -> Option<String> {
    let (packages, crates, python, modules) = (has_packages(folder), rust::versions(folder), python::versions(folder), go::versions(folder));
    let (crates_too, python_too, go_too) = (!crates.is_empty(), !python.is_empty(), go::fits(folder));
    if !packages && !crates_too && !python_too && !go_too {
        return None;
    }
    // An agent can only run what its shell finds.
    let known = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| dir.join("byheart").is_file());
    let program = if known { "byheart".to_owned() } else { std::env::current_exe().ok()?.display().to_string() };
    let mut out = versions(folder);
    if packages {
        out.push_str(&format!(
            "Before you use an installed npm package, run `{program} look <package> <names>`. It prints what the installed version declares for all of them at once: import path, signature, every option with what it does, what is deprecated, where it is declared, how it is written when that is short, and what the guides of the package say about it.\n\
             Ask for everything you need in one call, members and types too: `{program} look bullmq Worker Queue.add JobsOptions`. A name you do not know is found by what it does, in quotes: `{program} look bullmq \"retry a job\"`. Without names it lists the exports.\n"
        ));
    }
    if crates_too {
        out.push_str(&named("Crates here", crates));
        out.push_str(&format!(
            "Before you use a crate, run `{program} look <crate> <names>`{}. It prints what the locked version declares for all of them at once: the path to `use`, signature, fields and methods, how to make one, the feature it needs and whether that is on here, what is deprecated, and an example from its docs.\n\
             Ask for everything you need in one call, methods and modules too: `{program} look tokio spawn mpsc::channel Runtime::block_on`. A name you do not know is found by what it does, in quotes: `{program} look tokio \"run blocking code\"`. Without names it lists what is public.\n",
            if packages { ", too" } else { "" }
        ));
    }
    if python_too {
        out.push_str(&named("Python packages here", python));
        out.push_str(&format!(
            "Before you use an installed Python package, run `{program} look <package> <names>`{}. It prints what the installed version declares for all of them at once: the path to import, signature, what each parameter does, fields and methods, how to make one, what is deprecated, and an example from its docs.\n\
             Ask for everything you need in one call, methods and modules too: `{program} look httpx AsyncClient.post Timeout`. A name you do not know is found by what it does, in quotes: `{program} look httpx \"set a timeout\"`. Without names it lists what is public.\n",
            if packages || crates_too { ", too" } else { "" }
        ));
    }
    if go_too {
        out.push_str(&named("Go modules here", modules));
        out.push_str(&format!(
            "Before you use a Go package, of a module or of Go itself, run `{program} look <import path> <names>`{}. It prints what the version in go.mod declares for all of them at once: import line, signature, fields and methods, promoted ones too, how to make one, what is deprecated, and an example from its tests.\n\
             Ask for everything you need in one call, methods too: `{program} look net/http Client.Do NewRequestWithContext`. A name you do not know is found by what it does, in quotes: `{program} look net/http \"limit the size of a request body\"`. Without names it lists what is exported.\n",
            if packages || crates_too || python_too { ", too" } else { "" }
        ));
    }
    out.push_str("Give it a call of its own, and another package another call at the same time. One answer fills nearly all that you are shown of a result, so with a second command on the same line you would have to read it from a file.\n");
    out.push_str(&instead(packages, crates_too, python_too, go_too));
    Some(out)
}
