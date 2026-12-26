//! `byheart look`: what an installed package declares under some names, in one
//! answer, so that nobody has to search through its files.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::bail;
use ignore::WalkBuilder;
use serde_json::Value;

use crate::claim::package;
use crate::declare::{Code, Kind, Sort};
use crate::exports::{Entry, entry, for_one_runtime, left_out, manifest, near, plain, target};
use crate::guides::{self, Passage};
use crate::library::{Found, Library, Role, Space, declares, distinct};
use crate::origin::holds;
use crate::own::above;
use crate::show::{Measure, SENTENCE, WHOLE as WORDS, about, beside, body, defines, lines};

/// Agents put longer output in a file, and reading that costs them a step.
const MOST: usize = 27_000;
/// Left free for the line that says what is missing.
const TAIL: usize = 900;
/// Some agents go on to read the source of a package from top to bottom to be sure.
const ENOUGH: &str = "\n// Read from the installed package just now; the .d.ts files say no more about these names. This is enough to write the code, so write it. Open the source for one question that is still open, not to confirm this.\n";
/// What the types behind the asked names get, by how much they matter. The
/// rest of them are only named.
const USED: [usize; 4] = [12_000, 4_000, 4_000, 0];
/// A short answer gives every type behind it until it is this long.
const EASY: usize = 11_000;
const USED_LINES: usize = 60;
/// A declaration of so many characters may come with its whole comments.
const SHORT: usize = 3_000;
/// These comments may take so much from the types behind the asked names.
const WORDY: usize = 5_000;
/// What is longer and no list of options gives up its comments for them.
const LONG: usize = 700;
/// What the code of the asked names and the guides may add, as far as the
/// declarations leave room.
const MORE: usize = 11_000;
/// Lines of code that are given for one name.
const BODY: usize = 45;
/// From so many names on, the folder of their files is told only once.
const MANY: usize = 8;
/// A namespace is shown whole when it is no longer than this, and when the
/// answer has the room.
const WHOLE: usize = 7_000;
const ROOM: usize = 16_000;
/// Lines of one asked declaration, at first and when that is too much.
const LINES: [usize; 8] = [400, 110, 60, 40, 25, 15, 8, 3];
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
}

/// One asked name, or one type that goes with them.
struct Piece {
    name: String,
    head: String,
    parts: Vec<Part>,
    asked: bool,
    /// How much a type behind the names matters, from 0 on.
    rank: usize,
    measure: Measure,
    /// Too much for this answer: only its name is told.
    named: bool,
}

struct Part {
    /// Lines that stand before the declaration.
    before: Vec<String>,
    found: Found,
}

impl Piece {
    fn text(&self) -> String {
        let mut out = self.head.clone();
        let mut said = None;
        for part in &self.parts {
            part.before.iter().for_each(|line| out.push_str(&format!("{line}\n")));
            // Overloads mostly repeat what the first one says.
            let about = about(&part.found, self.measure.docs);
            if about != said && about.as_deref() != part.found.item().map(|item| item.name.as_str()) {
                about.iter().for_each(|about| out.push_str(&format!("// {about}\n")));
                said = about;
            }
            lines(&part.found, self.measure, said.as_deref()).iter().for_each(|line| out.push_str(&format!("{line}\n")));
        }
        out
    }

    fn long(&self) -> usize {
        self.parts.iter().map(|part| lines(&part.found, Measure { lines: usize::MAX, ..self.measure }, None).len()).max().unwrap_or_default()
    }
}

/// The folders whose `node_modules` code in this folder can use, nearest
/// first. Someone who stands inside a package asks for the project around it.
fn homes(folder: &Path) -> Vec<PathBuf> {
    let outside = folder.ancestors().filter(|dir| dir.file_name().is_some_and(|name| name == "node_modules")).last().and_then(Path::parent).unwrap_or(folder);
    let mut out: Vec<PathBuf> = outside.ancestors().filter(|dir| dir.join("node_modules").is_dir()).map(Path::to_path_buf).collect();
    // At the root of a workspace, a package may be installed in one part of it.
    let hidden = |name: &std::ffi::OsStr| name == "node_modules" || name.to_string_lossy().starts_with('.');
    let parts = WalkBuilder::new(outside).standard_filters(false).max_depth(Some(3)).filter_entry(move |entry| entry.depth() == 0 || !hidden(entry.file_name())).build();
    out.extend(parts.filter_map(Result::ok).map(|entry| entry.into_path()).filter(|dir| dir != outside && dir.join("node_modules").is_dir()));
    out
}

/// Whether the project of this folder has packages to look at.
pub fn has_packages(folder: &Path) -> bool {
    let lists = |dir: &Path| ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"].iter().any(|key| manifest(dir)[key].as_object().is_some_and(|map| !map.is_empty()));
    let dirs: Vec<PathBuf> = above(folder, "package.json").collect();
    dirs.iter().any(|dir| lists(dir)) && dirs.iter().any(|dir| dir.join("node_modules").is_dir())
}

/// The command. What it finds goes to standard output.
pub fn look(folder: &Path, path: &str, wanted: &[String]) -> anyhow::Result<ExitCode> {
    let path = path.trim_end_matches('/');
    let Some(name) = package(path).filter(|name| plain(name) && !name.contains("..")) else { bail!("`{path}` is not the name of an installed package") };
    let homes = homes(folder);
    let Some(top) = homes.iter().find(|home| home.join("node_modules").join(name).is_dir()) else { bail!("{name} is not installed in {}", folder.display()) };
    let mut installed = Installed::open(top, name, path)?;
    let mut head = installed.head();
    if top != folder {
        head.push_str(&format!("Paths are seen from {}\n", top.display()));
    }
    // A path nobody can import may still end in a name that is exported.
    let sub = path[name.len()..].trim_start_matches('/');
    let mut names: Vec<String> = Vec::new();
    wanted.iter().flat_map(|name| name.split(',')).filter(|name| !name.is_empty()).for_each(|name| if !names.iter().any(|known| known == name) { names.push(name.to_owned()) });
    if installed.paths.first().is_none_or(|(first, _)| first != path) && !installed.paths.is_empty() {
        let known: BTreeSet<String> = installed.paths.iter().map(|(path, _)| path.clone()).collect();
        let last = sub.rsplit('/').next().filter(|last| !last.is_empty());
        if last.is_some() {
            let close = near(&known, path);
            head.push_str(&format!("`{path}` is not an import path of {name}{}\n", if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) }));
        }
        if let Some(last) = last.filter(|last| names.is_empty() && installed.paths.iter().any(|(_, spaces)| spaces.iter().any(|space| space.scope().exports.iter().any(|link| link.name == *last)))) {
            names.push(last.to_owned());
        }
    }
    if installed.paths.is_empty() && installed.files().is_empty() {
        return Ok(installed.untyped(&head, sub, &names));
    }
    if names.is_empty() {
        print!("{}", installed.overview(&head, path));
        return Ok(ExitCode::SUCCESS);
    }
    let (text, found) = installed.answer(&head, path, &names);
    print!("{text}");
    Ok(if found { ExitCode::SUCCESS } else { ExitCode::FAILURE })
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
        let mut installed = Self { library: Library::default(), top: top.to_path_buf(), name: name.to_owned(), types: dir.clone(), dir, manifest: own, paths: Vec::new(), all: None, scripts: BTreeMap::new() };
        installed.read_paths(path);
        let typed = top.join("node_modules/@types").join(name.trim_start_matches('@').replace('/', "__"));
        if installed.paths.is_empty() && typed.is_dir() {
            installed.types = typed;
            installed.read_paths(path);
        }
        Ok(installed)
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
        format!("{} {}{}\n", self.name, version(&self.manifest), if about.is_empty() { String::new() } else { format!("  ({})", about.join("; ")) })
    }

    /// Says that there are no types, and where the code begins.
    fn untyped(&mut self, head: &str, sub: &str, names: &[String]) -> ExitCode {
        let name = self.name.clone();
        println!("{head}{name} ships no types, and @types/{} is not installed.", name.trim_start_matches('@').replace('/', "__"));
        let Some(script) = self.script(sub) else {
            println!("Its code was not found either.");
            return ExitCode::FAILURE;
        };
        println!("Its code begins in {}", self.shown(&script));
        let mut missed = names.len();
        for want in names {
            let (owner, last) = want.rsplit_once('.').map_or((None, want.as_str()), |(owner, last)| (owner.rsplit('.').next(), last));
            if let Some((path, line)) = self.defined(std::slice::from_ref(&script), owner, last) {
                println!("## {want}  code: {}:{line}", self.shown(&path));
                missed -= 1;
            } else {
                println!("## {want}: no line there defines it");
            }
        }
        if names.is_empty() || missed < names.len() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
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
            self.all = Some(files.into_iter().filter_map(|path| Some((path.clone(), std::fs::read_to_string(path).ok()?))).collect());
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

    fn find(&mut self, want: &str) -> Hit {
        let parts: Vec<&str> = want.split('.').collect();
        let (head, rest) = (parts[0], &parts[1..]);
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
        let head = if held.is_empty() { format!("## {want}: not exported by {}{close}", self.name) } else { format!("## {want}: no export{close}. A member of") };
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
            let mut next = Self { library: Library::default(), top: self.top.clone(), name: other.clone(), types: dir.clone(), manifest: manifest(&dir), dir, paths: Vec::new(), all: None, scripts: BTreeMap::new() };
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
            let code = self.scripts.entry(path.clone()).or_insert_with(|| std::fs::read_to_string(path).unwrap_or_default());
            let line = Some(&*code).filter(|code| code.contains(name)).and_then(|code| defines(code, owner, name))?;
            Some((path.clone(), line))
        })
    }

    /// Everything about the asked names, and whether there was any of it.
    fn answer(&mut self, head: &str, path: &str, names: &[String]) -> (String, bool) {
        let (mut pieces, mut asked, mut any): (Vec<Piece>, Vec<Found>, bool) = (Vec::new(), Vec::new(), false);
        // The namespaces among them, by the piece that names what they hold.
        let mut spaces: Vec<(usize, Space)> = Vec::new();
        for want in names {
            let hit = self.find(want);
            any |= !hit.missing;
            let mut head = format!("\n{}\n", hit.head);
            let mut parts: Vec<Part> = Vec::new();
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
                let same = |part: &&mut Part| part.found.space().file.path == found.space().file.path && !hit.by;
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
        let guides = guides::sections(&self.dir, names, |path| self.shown(path));
        let named = asked.iter().take(pieces.iter().filter(|piece| piece.asked).map(|piece| piece.parts.len()).sum()).cloned().collect::<Vec<_>>();
        let mut bodies: Vec<String> = Vec::new();
        named.iter().filter_map(|found| self.body(found)).for_each(|body| if !bodies.contains(&body) { bodies.push(body) });
        (fit(head, path, pieces, &guides, &bodies), any)
    }

    /// Shows what a small namespace holds instead of its names alone.
    fn unfold(&mut self, pieces: &mut [Piece], spaces: &[(usize, Space)]) -> Vec<Found> {
        let mut out = Vec::new();
        for (at, space) in spaces {
            let names = self.library.names(space);
            if names.len() > 60 {
                continue;
            }
            let found: Vec<Found> = names.into_iter().filter(|(name, _)| name != "default").flat_map(|(name, _)| self.library.exported(space, &name)).filter(|found| space_of(found).is_none()).collect();
            let parts: Vec<Part> = distinct(found).into_iter().map(|found| Part { before: Vec::new(), found }).collect();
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

/// Whether a type is named like the options of something.
fn optional(name: &str) -> bool {
    ["Options", "Option", "Opts", "Params", "Config", "Configuration", "Settings", "Init", "Props", "Args", "Input"].iter().any(|end| name.ends_with(end))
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

/// Names like this one, or with this one in them.
fn close(names: &BTreeSet<String>, wanted: &str) -> Vec<String> {
    let low = wanted.to_lowercase();
    let mut out: Vec<String> = names.iter().filter(|name| name.to_lowercase() == low && plain(name)).cloned().collect();
    near(names, wanted).into_iter().for_each(|name| if !out.contains(&name) { out.push(name) });
    let mut holding: Vec<&String> = names.iter().filter(|name| plain(name) && low.len() > 2 && (name.to_lowercase().contains(&low) || (name.len() > 3 && low.contains(&name.to_lowercase())))).collect();
    holding.sort_by_key(|name| name.len().abs_diff(wanted.len()));
    holding.into_iter().for_each(|name| if !out.contains(name) { out.push(name.clone()) });
    out.truncate(8);
    out
}

/// The folder that all the files of the asked names are in, with its `/`.
fn shared(pieces: &[Piece]) -> Option<String> {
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

/// Lets short declarations say all that their comments do, options before the
/// rest and the shortest first, in so many more characters.
fn enrich(pieces: &mut [Piece], texts: &mut [String], sizes: &mut [usize], most: usize) {
    let mut order: Vec<usize> = (0..pieces.len()).filter(|at| sizes[*at] <= SHORT && pieces[*at].measure.docs == SENTENCE).collect();
    order.sort_by_key(|at| (!optional(&pieces[*at].name), sizes[*at]));
    let mut spent = 0;
    for at in order {
        pieces[at].measure.docs = WORDS;
        let text = pieces[at].text();
        let more = text.chars().count().saturating_sub(sizes[at]);
        if spent + more > most {
            pieces[at].measure.docs = SENTENCE;
            continue;
        }
        spent += more;
        sizes[at] += more;
        texts[at] = text;
    }
}

/// Puts the pieces together in as many characters as an agent is shown at
/// once. What has to go goes in this order: the doc comments of long classes,
/// the types behind the asked names, the ends of long declarations. An asked name always stays.
fn fit(head: &str, path: &str, mut pieces: Vec<Piece>, passages: &[Passage], bodies: &[String]) -> String {
    let size = |text: &str| text.chars().count();
    let guides = &if passages.is_empty() { String::new() } else { format!("\n## in its guides\n{}\n", passages.iter().map(|passage| passage.head.as_str()).collect::<Vec<_>>().join("\n")) };
    let mut texts: Vec<String> = pieces.iter().map(Piece::text).collect();
    // Types that are only named cost their names.
    let mut sizes: Vec<usize> = texts.iter().map(|text| size(text)).collect();
    let room = MOST - TAIL - size(head) - size(guides);
    let used = pieces.iter().position(|piece| !piece.asked).unwrap_or(pieces.len());
    let mut mute = false;
    // A long class says little of each method; a few options say what matters.
    let mut order: Vec<usize> = (0..used).collect();
    order.sort_by_key(|at| (optional(&pieces[*at].name), std::cmp::Reverse(sizes[*at])));
    for at in order {
        let all: usize = sizes[..used].iter().sum();
        let yields = !optional(&pieces[at].name) && sizes[at] > LONG;
        if all + if yields { WORDY } else { 0 } <= room {
            continue;
        }
        pieces[at].measure.docs = 0;
        mute = true;
        texts[at] = pieces[at].text();
        sizes[at] = size(&texts[at]);
    }
    let free = room.saturating_sub(sizes[..used].iter().sum());
    enrich(&mut pieces[..used], &mut texts, &mut sizes, free.min(WORDY));
    let mut spent = [0; USED.len()];
    let asked: usize = pieces.iter().zip(&sizes).filter(|(piece, _)| piece.asked).map(|(_, size)| size).sum();
    for (at, piece) in pieces.iter_mut().enumerate().filter(|(_, piece)| !piece.asked) {
        // Where the first ones were enough to read, the last ones stay away.
        let all: usize = spent.iter().sum();
        let before = if piece.rank >= 2 { all } else { spent[piece.rank] };
        let fits = before + sizes[at] <= USED[piece.rank] || asked + all + sizes[at] <= EASY;
        if (before > 0 || piece.rank == 3) && !fits {
            piece.named = true;
            texts[at] = String::new();
            sizes[at] = 0;
        }
        spent[piece.rank] += sizes[at];
    }
    let mut total: usize = sizes.iter().sum();
    // From the last type to the first: first what is said of it, then all of it.
    for bare in [false, true] {
        for at in (used..pieces.len()).rev() {
            if total <= room {
                break;
            }
            if pieces[at].named {
                continue;
            }
            pieces[at].measure.docs = 0;
            pieces[at].named = bare;
            mute |= !bare;
            texts[at] = if bare { String::new() } else { pieces[at].text() };
            total = total - sizes[at] + size(&texts[at]);
            sizes[at] = size(&texts[at]);
        }
    }
    // What is longer than the first measure is cut from the start.
    let mut cut: BTreeSet<usize> = (0..used).filter(|at| pieces[*at].long() > pieces[*at].measure.lines + 1).collect();
    for step in LINES.iter().skip(1) {
        let mut order: Vec<usize> = (0..used).collect();
        order.sort_by_key(|at| std::cmp::Reverse(sizes[*at]));
        for at in order {
            if total <= room {
                break;
            }
            if pieces[at].long() > *step + 1 {
                pieces[at].measure.lines = *step;
                pieces[at].measure.wide = if *step < 40 { 300 } else { 600 };
                texts[at] = pieces[at].text();
                total = total - sizes[at] + size(&texts[at]);
                sizes[at] = size(&texts[at]);
                cut.insert(at);
            }
        }
    }
    // With room to spare, more of them do.
    enrich(&mut pieces[..used], &mut texts, &mut sizes, room.saturating_sub(total));
    let mut out = head.to_owned();
    let mut over: Vec<&str> = Vec::new();
    for (at, text) in texts.iter().enumerate().take(used) {
        let used = size(&out) + size(guides);
        if used + size(text) <= MOST - TAIL {
            out.push_str(text);
        } else {
            over.push(&pieces[at].name);
        }
    }
    texts[used..].iter().filter(|text| !text.is_empty()).for_each(|text| out.push_str(text));
    // The first few say where to go on; a long list would only be noise.
    let names = |list: &[&str]| -> String {
        let (mut out, mut length): (Vec<&str>, usize) = (Vec::new(), 0);
        for name in list {
            length += name.len() + 2;
            if length > 160 {
                break;
            }
            out.push(*name);
        }
        let more = list.len() - out.len();
        out.join(" ") + &if more > 0 { format!(" (and {more} more)") } else { String::new() }
    };
    let mut rest: Vec<&str> = Vec::new();
    let mut behind: Vec<&Piece> = pieces.iter().filter(|piece| piece.named && piece.rank < 3).collect();
    behind.sort_by_key(|piece| !(piece.rank == 0 || optional(&piece.name)));
    behind.iter().map(|piece| piece.name.as_str()).for_each(|name| if !rest.contains(&name) { rest.push(name) });
    let mut left: Vec<String> = Vec::new();
    if !over.is_empty() {
        left.push(format!("the names that did not fit: byheart look {path} {}", names(&over)));
    }
    if !cut.is_empty() {
        let long: Vec<&str> = cut.iter().map(|at| pieces[*at].name.as_str()).collect();
        let only = &pieces[*cut.first().expect("not empty")];
        // Asked for alone, it would be cut again.
        match only.parts.iter().max_by_key(|part| part.found.tokens().len()).filter(|_| used == 1) {
            Some(Part { found, .. }) => {
                let (file, tokens) = (&found.space().file, found.tokens());
                let (from, to) = (file.code.line(tokens.start) + only.measure.lines, file.code.line(tokens.end.saturating_sub(1)));
                left.push(format!("the end of {}: sed -n '{from},{to}p' '{}'", only.name, file.path.display()));
            }
            None => left.push(format!("the ends of long declarations: byheart look {path} {}", names(&long[..1]))),
        }
    }
    if !rest.is_empty() {
        left.push(format!("more types: byheart look {path} {}", names(&rest)));
    }
    if mute {
        left.push("some doc comments".into());
    }
    // What the declarations left free goes to how it works: the code first, but
    // no more than half of it, then the guides.
    let mut spare = (MOST - TAIL).saturating_sub(size(&out) + size(guides)).min(MORE);
    let half = spare / 2;
    let mut code = String::new();
    for body in bodies {
        if size(&code) + size(body) <= half {
            code.push_str(body);
        }
    }
    if !code.is_empty() {
        spare = spare.saturating_sub(size(&code) + 20);
        out.push_str(&format!("\n## how it is written\n{code}"));
    }
    if !passages.is_empty() {
        out.push_str("\n## in its guides\n");
        for passage in passages {
            out.push_str(&format!("{}\n", passage.head));
            let long = size(&passage.text) + 2;
            if !passage.text.is_empty() && long <= spare {
                spare -= long;
                out.push_str(&format!("{}\n\n", passage.text));
            }
        }
    }
    if !left.is_empty() {
        out.push_str(&format!("\n// Left out: {}\n", left.join("; ")));
    }
    out.push_str(ENOUGH);
    out
}

/// The packages that the project of this folder asks for, as they are installed.
fn versions(folder: &Path) -> String {
    const NAMED: usize = 40;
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
    let more = out.len().saturating_sub(NAMED);
    let named: Vec<String> = out.into_iter().take(NAMED).map(|(name, version)| format!("{name} {version}")).collect();
    if named.is_empty() { String::new() } else { format!("Installed here: {}{}. Answer and write for these versions; what you remember may be of another one.\n", named.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }) }
}

/// What an agent hears as its session starts, in a project with packages.
pub fn announcement(folder: &Path) -> Option<String> {
    if !has_packages(folder) {
        return None;
    }
    // An agent can only run what its shell finds.
    let known = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| dir.join("byheart").is_file());
    let program = if known { "byheart".to_owned() } else { std::env::current_exe().ok()?.display().to_string() };
    Some(format!(
        "{}Before you use an installed npm package, run `{program} look <package> <names>`. It prints what the installed version declares for all of them at once: import path, signature, every option with what it does, what is deprecated, where it is declared, how it is written when that is short, and what the guides of the package say about it.\n\
         Ask for everything you need in one call, members and types too: `{program} look bullmq Worker Queue.add JobsOptions`. Without names it lists the exports.\n\
         Give it a call of its own, and another package another call at the same time. One answer fills nearly all that you are shown of a result, so with a second command on the same line you would have to read it from a file.\n\
         It takes the place of searching node_modules and reading .d.ts files.",
        versions(folder)
    ))
}
