//! `byheart look` for a package of Go: what the version that `go.mod` asks for
//! declares. It reads the source and runs nothing.

pub mod calls;
mod mods;
pub mod paths;
mod print;
mod read;
mod scan;
mod tags;
mod tasks;
mod world;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use crate::answer::{BODY, Block, LINES, Line, MOST, Part, Piece, TAIL, USED_LINES, close, fit, optional, said, wide};
use crate::changed::{Said, Told, Version};
use crate::claim::Language;
use crate::exports::near;
use crate::guides::{self, Document};
use crate::parts;
use crate::search;
use crate::show::{Measure, SENTENCE};
use crate::usage::{Usage, Used};
use mods::{Env, Kind, Module, Place};
pub use mods::required;
use read::{Func, Made, Node, Shape, Type, last};
use scan::exported;
use world::{Member, Members, Package, Spot, World, dedent, internal};
pub use world::guesses;

const ENOUGH: &str = "\n// Read just now from the source of this version. This is enough to write the code, so write it. Open the source for one question that is still open, not to confirm this.\n";
/// The lines of an example that is still quickly read.
const EXAMPLE: usize = 40;
/// So many methods of a used type are given with their signatures.
const FEW: usize = 12;
/// So many packages of a module are looked through for a name.
const PACKAGES: usize = 400;
/// So many of them are named in an overview.
const LISTED: usize = 60;

/// What there is under an import path.
pub enum Found {
    Here(Box<Reader>),
    /// Why it cannot be read, and what gets it.
    Away(String),
}

/// A package that can be asked about, or a module without one at its root.
pub struct Reader {
    world: World,
    path: String,
    package: Option<Rc<Package>>,
    module: Module,
    /// What was asked for behind the path: `net/http.Client`.
    inside: Option<String>,
    folder: PathBuf,
    shelf: OnceCell<tasks::Shelf>,
    /// The other packages of the module.
    others: OnceCell<Vec<(String, PathBuf)>>,
}

/// A declaration, and what else is to be said about it.
#[derive(Default)]
struct Shown {
    before: Vec<String>,
    block: Block,
    spot: Option<Spot>,
    /// The types it names, by how much they matter.
    types: Vec<(usize, Spot)>,
    /// Those of other modules.
    foreign: Vec<String>,
    code: Option<String>,
}

struct Hit {
    head: String,
    shown: Vec<Shown>,
    missing: bool,
}

/// What `go get` has to be told for an import that is not there.
fn gets(asked: &str) -> String {
    format!("`go get {asked}` adds it to go.mod and downloads it")
}

/// Whether a path is written as only those of Go are: `example.com/shop/cart`.
pub fn is_path(asked: &str) -> bool {
    mods::dotted(asked) && asked.contains('/') && !asked.starts_with(['.', '@', '/'])
}

/// Whether the folder is in a project of Go.
pub fn fits(folder: &Path) -> bool {
    folder.ancestors().any(|dir| dir.join("go.mod").is_file())
}

/// Whether something of Go is meant by a name that others may have, too.
pub fn has(folder: &Path, asked: &str) -> bool {
    !asked.contains("::") && matches!(open(folder, asked), Found::Here(_))
}

/// Looks for a package, as seen from the code in a folder.
pub fn open(folder: &Path, asked: &str) -> Found {
    let world = World::new(Env::of(folder));
    let asked = asked.trim_matches('/');
    let reader = |world: World, path: &str, package: Option<Rc<Package>>, module: Module, inside: Option<String>| Found::Here(Box::new(Reader { world, path: path.to_owned(), package, module, inside, folder: folder.to_path_buf(), shelf: OnceCell::new(), others: OnceCell::new() }));
    // `net/http.Client` has a name behind the path.
    let split = asked.rsplit_once('/').map_or((0, asked), |(before, end)| (before.len() + 1, end));
    let named = split.1.find('.').filter(|at| exported(&split.1[at + 1..])).map(|at| (&asked[..split.0 + at], &asked[split.0 + at + 1..]));
    if asked.is_empty() || asked == "C" || asked.contains("..") {
        return Found::Away(format!("`{asked}` is not the path of a package"));
    }
    let ways: Vec<(&str, Option<String>)> = [(asked, None)].into_iter().chain(named.map(|(path, name)| (path, Some(name.to_owned())))).collect();
    let mut without = None;
    for (path, inside) in ways {
        match world.env.place(path) {
            Place::Here(_, module) => {
                if let Some(package) = world.package(path) {
                    return reader(world, path, Some(package), module, inside);
                }
                without = Some(module);
            }
            Place::Without(module) => {
                if module.kind != Kind::Std && path == module.path || !world.below(&module, path, 1).is_empty() {
                    return reader(world, path, None, module, inside);
                }
                without.get_or_insert(module);
            }
            Place::Away(path, version) => return Found::Away(format!("{path} {version} is asked for here, but not downloaded, so there is nothing to read. `go mod download {path}` gets it")),
            Place::Unknown => {}
        }
    }
    // `chi` is short for the only module that is called so.
    if !asked.contains('/') {
        let direct = world.env.direct();
        let called: Vec<&String> = direct.keys().filter(|path| guesses(path).iter().any(|guess| guess == asked)).collect();
        if let [only] = called.as_slice() {
            return open(folder, only);
        }
    }
    if let Some(path) = world.env.other_major(asked) {
        return Found::Away(format!("go.mod asks for another major version of {asked}, and that has a path of its own: byheart look {path}"));
    }
    if let Some(module) = without {
        let known: BTreeSet<String> = if module.kind == Kind::Std { paths::std(&module.dir) } else { world.below(&module, &module.path, PACKAGES).into_iter().map(|(path, _)| path).collect() };
        let close = near(&known, asked);
        let what = if module.kind == Kind::Std { format!("Go {}", module.version) } else { format!("{} {}", module.path, module.version) };
        let close = if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) };
        let own = if module.kind == Kind::Std { String::new() } else { format!(". If it is a module of its own, {}", gets(asked)) };
        return Found::Away(format!("{} has no package {asked}{close}{own}", what.trim_end()));
    }
    let known: BTreeSet<String> = world.env.wanted().cloned().collect();
    let close = near(&known, asked);
    let close = if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) };
    Found::Away(match (&world.env.file, world.env.std()) {
        (Some(_), None) if !mods::dotted(asked) => format!("{asked} would come with Go, and there is no Go here to read it from: GOROOT is not set and no go is on the PATH"),
        (Some(_), _) => format!("no module that go.mod asks for has {asked}{close}. {}", gets(asked)),
        (None, _) => format!("{asked} belongs to a module, and there is no go.mod in or above {} that says which version", folder.display()),
    })
}

/// The modules that the project of a folder asks for, with their versions.
pub fn versions(folder: &Path) -> BTreeMap<String, String> {
    // They are told to an agent, and a file of the repository may hold anything.
    let plain = |text: &str| text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~/+".contains(c));
    if fits(folder) { Env::of(folder).direct().into_iter().filter(|(path, version)| plain(path) && plain(version) && version.starts_with('v')).collect() } else { BTreeMap::new() }
}

/// The version of a module that each of these folders asks for.
pub fn parts(dirs: &[PathBuf], name: &str) -> Vec<parts::Part> {
    dirs.iter().filter_map(|dir| Some((dir.clone(), required(&std::fs::read_to_string(dir.join("go.mod")).ok()?).remove(name)?))).collect()
}

/// The module that an import belongs to, with its version.
pub fn module(folder: &Path, asked: &str) -> Option<(String, String)> {
    let env = Env::of(folder);
    let (Place::Here(_, module) | Place::Without(module)) = env.place(asked) else { return None };
    (module.kind == Kind::Taken).then_some((module.path, module.version))
}

/// A package as the project has it, and an older version of it, which is missing
/// where this machine no longer has one.
pub fn both(folder: &Path, asked: &str, version: &str) -> Option<(Reader, Option<Reader>)> {
    let Found::Here(new) = open(folder, asked) else { return None };
    let module = new.world.env.at(&new.module.path, version);
    let old = module.map(|module| {
        let world = World::new(Env::of(folder));
        let dir = module.dir.join(new.path.strip_prefix(&module.path).unwrap_or_default().trim_start_matches('/'));
        let package = world.package_in(&new.path, &dir, &module);
        Reader { world, path: new.path.clone(), package, module, inside: None, folder: folder.to_path_buf(), shelf: OnceCell::new(), others: OnceCell::new() }
    });
    Some((*new, old))
}

/// How the types of two functions differ: not at all, only in arguments that
/// may be left out, or so that a call has to change. None when these are no
/// functions of Go.
pub fn alike(old: &str, new: &str) -> Option<Alike> {
    let read = |text: &str| {
        let head = text.strip_prefix("func ")?;
        let scan = scan::Scan::of(head);
        // A method has its receiver first.
        let from = if scan.is(0, b'(') { scan.closing(0)? + 1 } else { 0 };
        let from = if scan.is(from + 1, b'[') { scan.closing(from + 1)? + 1 } else { from + 1 };
        let sign = read::Parser::new(&scan, from).sign().ok()?;
        let kinds = |params: &[read::Param]| params.iter().map(|param| (param.kind.text.replace("interface{}", "any"), param.rest)).collect::<Vec<_>>();
        Some((kinds(&sign.takes), kinds(&sign.gives)))
    };
    let (old, new) = (read(old)?, read(new)?);
    let more = new.0.len() == old.0.len() + 1 && new.0.starts_with(&old.0) && new.0.last().is_some_and(|(_, rest)| *rest);
    Some(match (old == new, old.1 == new.1 && more) {
        (true, _) => Alike::Same,
        (_, true) => Alike::More,
        _ => Alike::Not,
    })
}

pub enum Alike {
    Same,
    More,
    Not,
}

impl Version for Reader {
    fn number(&self) -> String {
        self.module.version.clone()
    }

    fn dir(&self) -> PathBuf {
        self.module.dir.clone()
    }

    fn told(&mut self, want: &str) -> Told {
        let Some(package) = self.package.clone() else { return Told::Unsure };
        let mut parts = want.split('.');
        let (first, member) = (parts.next().unwrap_or(want), parts.next());
        let Some(spot) = package.top(first) else {
            return if package.exact { Told::Gone(close(&package.public(), first)) } else { Told::Unsure };
        };
        let spot = match member {
            None => spot,
            Some(name) => {
                // What a function gives is told by the function.
                let Some(kind) = self.world.held(&spot) else { return Told::Unsure };
                let members = self.world.members(&kind);
                match members.get(name) {
                    Some(member) => member.spot.clone(),
                    None if members.gaps.is_empty() => return Told::Gone(close(&members.public(), name)),
                    None => return Told::Unsure,
                }
            }
        };
        Told::Said(Said { own: vec![self.form(&spot)], outdated: print::old(spot.doc()).map(|said| format!("deprecated: {said}")), ..Said::default() })
    }
}

impl Reader {
    /// What to say of other versions that other parts of the repository have.
    pub fn parts(&self, asked: &str) -> String {
        if self.module.kind == Kind::Taken { parts::note(&self.folder, Language::Go, &self.module.path, &self.module.version, asked) } else { String::new() }
    }

    /// What the project uses, by the names of the types: `Client.Do` where a
    /// function gave the client.
    pub fn known(&self, used: Vec<Used>) -> Vec<Used> {
        let mut out: BTreeMap<String, Used> = BTreeMap::new();
        for mut one in used {
            if let Some((first, member)) = one.name.split_once('.')
                && let Some(kind) = self.package.as_ref().and_then(|package| self.world.held(&package.top(first)?)).filter(|kind| kind.package.path == self.path)
            {
                one.name = format!("{}.{member}", kind.item().name);
            }
            match out.get_mut(&one.name) {
                Some(known) => {
                    known.places += one.places;
                    known.made |= one.made;
                    known.words.append(&mut one.words);
                    known.near.append(&mut one.near);
                }
                None => { out.insert(one.name.clone(), one); }
            }
        }
        out.into_values().collect()
    }

    pub fn usage(&self) -> Usage {
        Usage::of(&self.folder, Language::Go, &self.path)
    }

    /// The command. What it finds goes to standard output.
    pub fn look(self, wanted: &[String], note: &str) -> ExitCode {
        let mut names = search::asked(wanted, plain);
        match &self.inside {
            Some(inside) if names.is_empty() => names.push(inside.clone()),
            Some(inside) => names.iter_mut().filter(|name| !search::worded(name)).for_each(|name| *name = format!("{inside}.{name}")),
            None => {}
        }
        let head = self.head() + note;
        let (text, found) = if names.is_empty() { (self.overview(&head), true) } else { self.answer(&head, &names) };
        print!("{text}");
        // Nothing comes after this, and to take it all apart takes time.
        std::mem::forget(self);
        if found { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.module.dir).unwrap_or(path).display().to_string()
    }

    fn head(&self) -> String {
        let module = &self.module;
        let guides: Vec<String> = self.guides().iter().map(|path| self.shown(path)).collect();
        let guides = if guides.is_empty() { String::new() } else { format!("  (guides: {})", guides.join(", ")) };
        let version = match module.kind {
            Kind::Std => format!("of Go {}", module.version),
            Kind::Own if module.version.is_empty() => "of this project".to_owned(),
            _ if module.path == self.path => module.version.clone(),
            _ => format!("of {} {}", module.path, module.version),
        };
        let mut out = format!("{} {version}{guides}\nFiles are seen from {}\n", self.path, module.dir.display());
        if let Some(package) = &self.package {
            if package.name == "main" {
                out.push_str("It is a program, so nothing can import it\n");
            } else if guesses(&self.path)[0] != package.name || self.path.rsplit('/').next() != Some(&package.name) {
                out.push_str(&format!("In code it is called `{}`\n", package.name));
            }
        }
        if !self.world.env.may(&self.folder, &self.path) {
            out.push_str("It is internal: only the code around it can import it\n");
        }
        if let Some(swapped) = &module.swapped {
            out.push_str(&format!("go.mod puts {swapped} in its place\n"));
        }
        if module.indirect {
            out.push_str(&format!("Only other modules need it so far, as `// indirect` in go.mod says. To use it: go get {}@{}\n", module.path, module.version));
        }
        if self.world.env.std().is_some_and(|std| std.old) && module.kind == Kind::Std {
            let (major, minor) = self.world.env.asked();
            out.push_str(&format!("go.mod asks for Go {major}.{minor}, which is not here, so a newer name may be missing\n"));
        }
        out
    }

    fn guides(&self) -> Vec<PathBuf> {
        if self.module.kind == Kind::Std {
            return Vec::new();
        }
        ["AGENTS.md", "README.md", "docs"].iter().map(|place| self.module.dir.join(place)).filter(|path| path.exists()).collect()
    }

    /// The packages of the module that others can import, but for this one.
    fn others(&self) -> &[(String, PathBuf)] {
        self.others.get_or_init(|| {
            // All that comes with Go is no family.
            let from = if self.module.kind == Kind::Std { &self.path } else { &self.module.path };
            let root = (self.module.kind != Kind::Std && *from != self.path).then(|| (from.clone(), self.module.dir.clone()));
            root.into_iter().chain(self.world.below(&self.module, from, PACKAGES)).filter(|(path, _)| *path != self.path && !internal(path)).collect()
        })
    }

    fn open(&self, path: &str, dir: &Path) -> Option<Rc<Package>> {
        self.world.package_in(path, dir, &self.module).filter(|package| package.name != "main")
    }

    fn import(spot: &Spot) -> String {
        format!("import \"{}\"", spot.package.path)
    }

    /// `middleware.Logger` for what another package of the module has.
    fn called(&self, spot: &Spot) -> String {
        if spot.package.path == self.path { spot.called() } else { format!("{}.{}", spot.package.name, spot.called()) }
    }

    /// Goes from a declaration to its members, as far as that is possible.
    fn walk(&self, from: Spot, rest: &[&str]) -> Result<(Spot, Option<Member>), (Spot, usize)> {
        let (mut at, mut by) = (from, None);
        for (deep, name) in rest.iter().enumerate() {
            let Some(kind) = self.world.held(&at) else { return Err((at, deep)) };
            let Some(member) = self.world.members(&kind).get(name).cloned() else { return Err((at, deep)) };
            at = member.spot.clone();
            by = Some(member);
        }
        Ok((at, by))
    }

    /// What a name means.
    fn find(&self, want: &str) -> Hit {
        let parts: Vec<&str> = want.split('.').collect();
        let own = self.package.as_ref();
        let (mut stuck, mut lost) = (None, None);
        if let Some(package) = own {
            // `http.Client` is how code writes it.
            let from = usize::from(parts.len() > 1 && parts[0] == package.name && package.top(parts[0]).is_none());
            if let Some(top) = package.top(parts[from]) {
                match self.walk(top, &parts[from + 1..]) {
                    Ok((spot, by)) => return self.hit(want, &spot, by.as_ref()),
                    Err((at, deep)) => stuck = Some((at, from + 1 + deep)),
                }
            }
        }
        // `middleware.Logger` stands in another package of the module.
        if parts.len() > 1 {
            for (path, dir) in self.others().iter().filter(|(path, _)| guesses(path).iter().any(|guess| guess == parts[0])) {
                let Some(package) = self.open(path, dir) else { continue };
                let Some(top) = package.top(parts[1]) else {
                    lost = lost.or(Some(package));
                    continue;
                };
                match self.walk(top, &parts[2..]) {
                    Ok((spot, by)) => return self.hit(want, &spot, by.as_ref()),
                    Err((at, deep)) => stuck = Some((at, 2 + deep)),
                }
            }
        }
        if let Some((at, deep)) = stuck {
            return self.lacks(want, &at, parts[deep]);
        }
        match lost {
            Some(package) => self.elsewhere(want, &parts[1..], Some(&package)),
            None => self.elsewhere(want, &parts, own),
        }
    }

    fn hit(&self, want: &str, spot: &Spot, by: Option<&Member>) -> Hit {
        let mut shown = self.declare(spot, false);
        let mut head = format!("## {want}  {}", Self::import(spot));
        if let Some(by) = by.filter(|by| !by.via.is_empty()) {
            shown.before.push(format!("// it has this from {}", by.via.join(", which has it from ")));
            // The type that was asked for is what one imports.
            head = format!("## {want}  import \"{}\"", self.package.as_ref().map_or(&spot.package.path, |package| &package.path));
        }
        if !exported(spot.called().rsplit('.').next().unwrap_or_default()) {
            return Hit { head: format!("## {want}: not exported, so only its own package can use it"), shown: vec![shown], missing: true };
        }
        Hit { head, shown: vec![shown], missing: false }
    }

    /// A type or a value that does not have what was asked for.
    fn lacks(&self, want: &str, at: &Spot, name: &str) -> Hit {
        let Some(kind) = self.world.held(at) else {
            let mut shown = self.declare(at, false);
            shown.before.push(format!("// {}", Self::import(at)));
            return Hit { head: format!("## {want}: not seen: the type of {} is not one that is declared here. This is {0}", self.called(at)), shown: vec![shown], missing: true };
        };
        let members = self.world.members(&kind);
        let names = members.public();
        let near = close(&names, name);
        let show = |name: &String| members.get(name).map(|member| self.declare(&member.spot, false)).into_iter().collect::<Vec<_>>();
        if let Some(same) = near.first().filter(|near| near.eq_ignore_ascii_case(name)) {
            return Hit { head: format!("## {want}: it is `{same}`, {}", Self::import(&kind)), shown: show(same), missing: false };
        }
        let what = if members.gaps.is_empty() { format!("{} has no such field or method", self.called(&kind)) } else { format!("not seen in {}, but it may come from {}, which is embedded there and could not be read", self.called(&kind), members.gaps.join(", ")) };
        let first = near.first().map(show).unwrap_or_default();
        let head = match near.first() {
            Some(first) => format!("## {want}: {what}. Close: {}. This is {first}", near.join(", ")),
            None if names.is_empty() => format!("## {want}: {what}"),
            None => format!("## {want}: {what}. There are: {}", wide(&names.into_iter().collect::<Vec<_>>().join(", "), 1200)),
        };
        Hit { head, shown: first, missing: true }
    }

    /// The other packages of the module that have a name in their text.
    fn holding(&self, name: &str) -> Vec<Rc<Package>> {
        let holds = |(_, dir): &(String, PathBuf)| std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "go") && !path.to_string_lossy().ends_with("_test.go")).any(|path| std::fs::read_to_string(path).is_ok_and(|text| crate::origin::holds(&text, name)));
        let found = world::each(self.others(), holds);
        self.others().iter().zip(found).filter(|(_, holds)| *holds).filter_map(|((path, dir), _)| self.open(path, dir)).collect()
    }

    /// A name that the package does not have at its top.
    fn elsewhere(&self, want: &str, parts: &[&str], own: Option<&Rc<Package>>) -> Hit {
        let name = parts[0];
        // A method or a field was asked for without its type.
        if let (Some(package), 1) = (own, parts.len()) {
            let held: Vec<Spot> = package.items().into_iter().filter(|spot| spot.declared().is_some()).filter_map(|spot| {
                let field = spot.declared().and_then(|kind| if let Shape::Struct(fields) | Shape::Interface(fields) = &kind.kind.shape { fields.iter().position(|field| field.name == name && !field.embedded) } else { None });
                field.map(|inner| Spot { inner: Some(inner), ..spot.clone() }).or_else(|| package.methods(&spot.item().name).into_iter().find(|method| method.item().name == name))
            }).take(4).collect();
            if exported(name) && !held.is_empty() {
                let shown = held.iter().map(|spot| {
                    let mut shown = self.declare(spot, false);
                    shown.before.insert(1.min(shown.before.len()), format!("// of {}: {}", spot.owner().map(|owner| self.called(&owner)).unwrap_or_default(), Self::import(spot)));
                    shown
                }).collect();
                return Hit { head: format!("## {want}: nothing of {} by itself, but a part of", package.name), shown, missing: false };
            }
        }
        // It went to, or always was in, another package of the module.
        if exported(name) {
            let found: Vec<Spot> = self.holding(name).iter().filter_map(|package| package.top(name)).collect();
            let shown: Vec<Shown> = found.iter().take(3).filter_map(|top| self.walk(top.clone(), &parts[1..]).ok()).map(|(spot, _)| {
                let mut shown = self.declare(&spot, false);
                shown.before.push(format!("// {}", Self::import(&spot)));
                shown
            }).collect();
            if let (Some(first), false) = (found.first(), shown.is_empty()) {
                let not = own.map(|own| format!("not in {}, but ", own.path)).unwrap_or_default();
                return Hit { head: format!("## {want}: {not}{}", Self::import(first)), shown, missing: false };
            }
        }
        // `newMux` was written for `NewMux`.
        let names = own.map(|package| package.public()).unwrap_or_default();
        if let Some(same) = names.iter().find(|other| other.eq_ignore_ascii_case(name))
            && let Some(top) = own.and_then(|package| package.top(same))
            && let Ok((spot, _)) = self.walk(top, &parts[1..])
        {
            return Hit { head: format!("## {want}: it is `{}`, {}", self.called(&spot), Self::import(&spot)), shown: vec![self.declare(&spot, false)], missing: false };
        }
        let near = close(&names, name);
        let near = if near.is_empty() { String::new() } else { format!(". Close: {}", near.join(", ")) };
        let unsure = own.is_some_and(|package| !package.exact);
        let place = own.map_or(&self.module.path, |own| &own.path);
        let what = if unsure { format!("not seen in {place}, but some of its files could not be read") } else { format!("not in {place}") };
        Hit { head: format!("## {want}: {what}{near}"), shown: Vec::new(), missing: true }
    }

    /// The types that a declaration names, each with whether it is handed in.
    fn types(&self, at: &Spot, kind: &Type, given: bool, shown: &mut Shown) {
        for name in &kind.names {
            let Some(found) = self.world.named(at, name).filter(|found| found.declared().is_some() && exported(&found.item().name)) else { continue };
            if found.package.module.path == self.module.path && (self.module.kind != Kind::Std || found.package.path == self.path) {
                let choice = optional(&found.item().name) || self.world.members(&found).all.is_empty() || matches!(found.declared().map(|kind| &kind.kind.shape), Some(Shape::Func(_)));
                shown.types.push((if given && choice { 0 } else { 1 }, found));
            } else {
                let line = format!("{}.{} (of {})", found.package.name, found.item().name, found.package.path);
                if !shown.foreign.contains(&line) && found.package.path != "context" {
                    shown.foreign.push(line);
                }
            }
        }
    }

    fn signed(&self, at: &Spot, func: &Func, shown: &mut Shown) {
        func.sign.takes.iter().for_each(|param| self.types(at, &param.kind, true, shown));
        func.sign.gives.iter().for_each(|param| self.types(at, &param.kind, false, shown));
    }

    /// A declaration with all that goes with it, or in short when it only stands
    /// behind another one.
    fn declare(&self, spot: &Spot, brief: bool) -> Shown {
        let mut out = Shown { spot: Some(spot.clone()), ..Shown::default() };
        let (item, source) = (spot.item(), spot.source());
        let place = format!("{}:{}", self.shown(&source.path), spot.line());
        out.before.push(if brief { format!("// {}  {place}", self.called(spot)) } else { place });
        if !source.needs.met {
            out.before.push(format!("// NOT built here: its file is only for `{}`", source.needs.text));
        }
        if let Some(said) = print::old(spot.doc()) {
            out.before.push(wide(&if said.is_empty() { "// deprecated".to_owned() } else { format!("// deprecated: {said}") }, 400));
        }
        let mut lines = Vec::new();
        if let Some(field) = spot.field() {
            lines.push(Line::plain(print::field(field)));
            self.types(spot, &field.kind, true, &mut out);
            if let Shape::Func(sign) = &field.kind.shape {
                sign.takes.iter().chain(&sign.gives).for_each(|param| self.types(spot, &param.kind, true, &mut out));
            }
        } else {
            match &item.node {
                Node::Func(func) => {
                    lines.push(Line::plain(print::func(item, func)));
                    self.signed(spot, func, &mut out);
                    if !brief {
                        out.code = self.code(spot, func);
                    }
                }
                Node::Type(_) => self.kind(spot, brief, &mut lines, &mut out),
                Node::Const(value) | Node::Var(value) => {
                    lines.push(Line::plain(print::value(item)));
                    match (&value.kind, &value.made) {
                        (Some(kind), _) | (None, Some(Made::Of(kind))) => self.types(spot, kind, true, &mut out),
                        _ => out.types.extend(self.world.held(spot).filter(|found| found.package.path == self.path).map(|found| (0, found))),
                    }
                }
            }
        }
        out.block = Block { name: self.called(spot), doc: print::prose(spot.doc()), lines, rest: format!("ask for what it has by name, as in `byheart look {} {}.<name>`", self.path, self.called(spot)) };
        out
    }

    /// The source of a short function.
    fn code(&self, spot: &Spot, func: &Func) -> Option<String> {
        let source = spot.source();
        let body = &source.text[func.body.clone()?];
        let body: Vec<String> = dedent(body.get(1..body.len() - 1)?).lines().filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("//")).map(str::to_owned).collect();
        (body.len() <= BODY && !body.is_empty() && body.iter().all(|line| line.chars().count() <= 300)).then(|| format!("// {}:{}\nfunc {}(...) {{\n{}}}\n", self.shown(&source.path), spot.line(), spot.called(), body.iter().map(|line| format!("    {line}\n")).collect::<String>()))
    }

    /// A type: what it is made of, how one gets it, and what it can do.
    fn kind(&self, spot: &Spot, brief: bool, lines: &mut Vec<Line>, out: &mut Shown) {
        let (item, package) = (spot.item(), &spot.package);
        let Some(own) = spot.declared() else { return };
        lines.extend(print::declared(item));
        let asks = matches!(own.kind.shape, Shape::Interface(_));
        if let Shape::Struct(fields) | Shape::Interface(fields) = &own.kind.shape {
            for field in fields.iter().filter(|field| exported(&field.name)) {
                // What an options type takes matters more than what a class has.
                let mut inner = Shown::default();
                self.types(spot, &field.kind, optional(&item.name), &mut inner);
                if let Shape::Func(sign) = &field.kind.shape {
                    sign.takes.iter().chain(&sign.gives).for_each(|param| self.types(spot, &param.kind, false, &mut inner));
                }
                out.types.extend(inner.types.into_iter().filter(|(_, found)| found != spot).map(|(rank, found)| (if brief { rank + 1 } else { rank }, found)));
                inner.foreign.into_iter().for_each(|line| if !out.foreign.contains(&line) { out.foreign.push(line) });
            }
        } else {
            self.types(spot, &own.kind, true, out);
        }
        // The values that a type like `Level` can have.
        let values: Vec<Spot> = package.items().into_iter().filter(|other| matches!(&other.item().node, Node::Const(value) | Node::Var(value) if value.kind.as_ref().is_some_and(|kind| kind.text == item.name)) && matches!(other.item().node, Node::Const(_))).collect();
        lines.extend(values.iter().map(|value| Line { name: value.item().name.clone(), doc: print::prose(value.doc()), ..Line::plain(print::value(value.item())) }));
        let members = self.world.members(spot);
        let methods: Vec<&Member> = members.all.iter().filter(|member| member.method && exported(&member.name)).collect();
        let (near, far): (Vec<&Member>, Vec<&Member>) = methods.into_iter().partition(|member| member.via.is_empty());
        let mut stale = Vec::new();
        if !asks {
            let few = near.len() <= FEW || optional(&item.name);
            let mut names = Vec::new();
            for member in &near {
                if let Some(said) = print::old(member.spot.doc()) {
                    stale.push(if said.is_empty() { member.name.clone() } else { format!("{} ({})", member.name, wide(&said, 120)) });
                    continue;
                }
                if brief && !few {
                    names.push(member.name.clone());
                    continue;
                }
                let line = member.spot.item().func().map(|func| print::func(member.spot.item(), func)).or_else(|| member.spot.field().map(|field| format!("func ({}) {}", item.name, print::field(field))));
                let Some(line) = line else { continue };
                lines.push(Line { name: member.name.clone(), doc: if brief { String::new() } else { print::prose(member.spot.doc()) }, ..Line::plain(line) });
                if let (Some(func), false) = (member.spot.item().func(), brief) {
                    let mut inner = Shown::default();
                    self.signed(&member.spot, func, &mut inner);
                    out.types.extend(inner.types.into_iter().filter(|(_, found)| found != spot).map(|(rank, found)| (rank.max(1), found)));
                    inner.foreign.into_iter().for_each(|line| if !out.foreign.contains(&line) { out.foreign.push(line) });
                }
            }
            if !names.is_empty() {
                lines.push(Line::plain(wide(&format!("// methods: {}", names.join(", ")), 500)));
            }
        }
        self.embedded(&members, &far, asks, brief, lines);
        if !stale.is_empty() && !brief {
            lines.push(Line::plain(wide(&format!("// deprecated: {}", stale.join(", ")), 900)));
        }
        if !members.gaps.is_empty() && !brief {
            lines.push(Line::plain(format!("// there may be more, from {}, which is embedded and could not be read", members.gaps.join(", "))));
        }
        let works = works(&members);
        if !works.is_empty() && !asks {
            out.before.push(format!("// it works as {}", works.join(", ")));
        }
        self.flows(spot, brief, out);
        if asks && !brief {
            let wanted: Vec<&String> = members.all.iter().filter(|member| member.method).map(|member| &member.name).collect();
            let fits = |other: &Spot| {
                let own = self.world.members(other);
                other != spot && !matches!(other.declared().map(|kind| &kind.kind.shape), Some(Shape::Interface(_))) && wanted.iter().all(|name| own.get(name).is_some_and(|member| member.method))
            };
            let having: Vec<String> = package.items().into_iter().filter(|other| !wanted.is_empty() && other.declared().is_some() && fits(other)).map(|other| self.called(&other)).take(8).collect();
            if !having.is_empty() {
                out.before.push(format!("// implemented here by: {}", having.join(", ")));
            }
        }
    }

    /// What comes from embedded types. An interface asks for all of it, so there
    /// it is given with signatures.
    fn embedded(&self, members: &Members, far: &[&Member], asks: bool, brief: bool, lines: &mut Vec<Line>) {
        let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for member in far {
            let text = match (member.spot.field(), member.spot.item().func()) {
                (Some(field), _) if asks => print::field(field),
                _ => member.name.clone(),
            };
            by.entry(member.via.last().map_or("", String::as_str)).or_default().push(text);
        }
        if !asks {
            for member in members.all.iter().filter(|member| !member.method && !member.via.is_empty() && exported(&member.name)) {
                by.entry(member.via.last().map_or("", String::as_str)).or_default().push(member.name.clone());
            }
        }
        for (from, names) in by {
            lines.push(Line::plain(wide(&format!("// from {from}: {}", names.join(if asks { "; " } else { ", " })), if brief { 300 } else { 900 })));
        }
    }

    /// How one gets a type, and what takes it.
    fn flows(&self, spot: &Spot, brief: bool, out: &mut Shown) {
        let (mut comes, mut later, mut goes): (Vec<String>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
        for (file, source) in spot.package.files.iter().enumerate() {
            for (at, item) in source.file.items.iter().enumerate().filter(|(_, item)| exported(&item.name)) {
                let place = Spot { package: spot.package.clone(), file, item: at, inner: None };
                match &item.node {
                    Node::Func(func) if func.of.as_ref().is_none_or(|of| exported(&of.name)) => {
                        let own = func.of.as_ref().is_some_and(|of| of.name == spot.item().name);
                        if func.sign.gives.iter().any(|param| world::is(&self.world, &place, &param.kind, spot)) && !own {
                            if func.of.is_none() { &mut comes } else { &mut later }.push(print::call(item, func));
                        }
                        if !own && func.sign.takes.iter().any(|param| param.kind.names.iter().any(|name| last(name) == spot.item().name && self.world.named(&place, name).is_some_and(|found| found == *spot))) {
                            goes.push(format!("{}(...)", place.called()));
                        }
                    }
                    Node::Type(kind) if place != *spot => if let Shape::Struct(fields) = &kind.kind.shape {
                        goes.extend(fields.iter().filter(|field| exported(&field.name) && !field.embedded && field.kind.names.iter().any(|name| self.world.named(&place, name).is_some_and(|found| found == *spot))).map(|field| format!("{}.{}", item.name, field.name)));
                    },
                    Node::Var(_) if self.world.held(&place).is_some_and(|found| found == *spot) && !matches!(spot.declared().map(|kind| &kind.kind.shape), Some(Shape::Interface(_))) => later.push(item.name.clone()),
                    _ => {}
                }
            }
        }
        comes.append(&mut later);
        goes.dedup();
        // The functions that give an option are what one chooses from.
        let choice = matches!(spot.declared().map(|kind| &kind.kind.shape), Some(Shape::Func(_))) || last(&spot.item().name).ends_with("Option");
        let (most, long) = if choice { (60, 2400) } else if brief { (2, 300) } else { (6, 900) };
        for (what, list, most) in [("comes from", comes, most), ("goes into", goes, 5)] {
            if !list.is_empty() {
                let more = list.len().saturating_sub(most);
                let list = list.into_iter().take(most).collect::<Vec<_>>().join("; ");
                out.before.push(wide(&format!("// {what}: {list}{}", if more > 0 { format!("; and {more} more") } else { String::new() }), long));
            }
        }
    }

    /// A declaration as its callers have to know it, for another version to be
    /// compared with.
    fn form(&self, spot: &Spot) -> Vec<String> {
        let item = spot.item();
        match (spot.field(), &item.node) {
            (Some(field), _) => vec![if matches!(field.kind.shape, Shape::Func(_)) && field.kind.text.starts_with('(') { format!("func {}", print::field(field)) } else { format!("{} {}", field.name, field.kind.text) }],
            (_, Node::Func(func)) => vec![print::func(item, func)],
            (_, Node::Type(_)) => print::declared(item).into_iter().map(|line| line.text.split(" `").next().unwrap_or_default().to_owned()).filter(|line| !line.trim_start().starts_with("//")).collect(),
            (_, Node::Const(value) | Node::Var(value)) => vec![value.kind.as_ref().map_or_else(|| item.name.clone(), |kind| format!("{} {}", item.name, kind.text))],
        }
    }

    /// The names of a package by what they are.
    fn names(package: &Rc<Package>, most: usize) -> String {
        let mut kinds: BTreeMap<usize, (&str, Vec<String>)> = BTreeMap::new();
        for spot in package.items() {
            let item = spot.item();
            let (order, title) = match &item.node {
                Node::Type(kind) if matches!(kind.kind.shape, Shape::Interface(_)) => (1, "interfaces"),
                Node::Type(_) => (0, "types"),
                Node::Func(_) => (2, "functions"),
                Node::Var(_) if item.name.starts_with("Err") => (3, "errors"),
                Node::Var(_) => (4, "variables"),
                Node::Const(_) => (5, "constants"),
            };
            let mark = if spot.source().needs.met { "" } else { "*" };
            kinds.entry(order).or_insert((title, Vec::new())).1.push(format!("{}{mark}", item.name));
        }
        let mut out = String::new();
        for (title, mut names) in kinds.into_values() {
            names.sort();
            let more = if names.len() > most { format!(", ... {} more", names.len() - most) } else { String::new() };
            out.push_str(&format!("  {title}: {}{more}\n", names[..names.len().min(most)].join(", ")));
        }
        out
    }

    /// What the package has for others, and which packages stand beside it.
    fn overview(&self, head: &str) -> String {
        let mut head = head.to_owned() + &self.usage().names().unwrap_or_default();
        if let Some(about) = self.package.as_ref().and_then(|package| said(&print::prose(package.doc()), 600)) {
            head.push_str(&format!("// {about}\n"));
        }
        let more = self.others();
        // The first words of each are at its head, so it need not be read in full.
        let about: Vec<Option<String>> = world::each(&more[..more.len().min(LISTED)], |(_, dir)| synopsis(dir));
        let mut beside = String::new();
        if !more.is_empty() {
            beside.push_str(if self.module.kind == Kind::Std { "\nBelow it:\n" } else if self.package.is_some() { "\nThe other packages of the module:\n" } else { "\nThe packages of the module:\n" });
            more.iter().zip(&about).for_each(|((path, _), about)| beside.push_str(&format!("  {path}{}\n", about.as_ref().map(|about| format!(" // {about}")).unwrap_or_default())));
            if more.len() > LISTED {
                beside.push_str(&format!("  ... {} more: {}\n", more.len() - LISTED, wide(&more[LISTED..].iter().map(|(path, _)| path.strip_prefix(&self.module.path).unwrap_or(path).trim_start_matches('/')).collect::<Vec<_>>().join(", "), 2000)));
            }
        }
        let Some(package) = &self.package else {
            return format!("{head}{beside}\nSignatures, methods and what is deprecated: byheart look {} <names>\n", more.first().map_or(&self.path, |(path, _)| path));
        };
        let count = package.public().len();
        for most in [usize::MAX, 200, 80, 30] {
            let names = Self::names(package, most);
            let off = if names.contains('*') { "\n* only built on other systems or with a tag\n" } else { "" };
            let out = format!("{head}\n{} ({count})\n{names}{off}{beside}\nSignatures, methods and what is deprecated: byheart look {} <names>\n", self.path, self.path);
            if out.chars().count() < MOST - TAIL || most == 30 {
                let left = if most == usize::MAX { String::new() } else { format!("Left out: names of long lists. A name that you do not know is found by what it does: byheart look {} \"...\"\n", self.path) };
                return out.chars().take(MOST - TAIL).collect::<String>() + &left;
            }
        }
        head
    }

    /// Everything about the asked names, and whether there was any of it.
    fn answer(&self, head: &str, names: &[String]) -> (String, bool) {
        let mut pieces: Vec<Piece<Block>> = Vec::new();
        let mut any = false;
        let mut told: Vec<Spot> = Vec::new();
        let mut types: Vec<(usize, Spot)> = Vec::new();
        let mut foreign: Vec<String> = Vec::new();
        let (mut samples, mut bodies): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let measure = |lines: usize, wide: usize| Measure { docs: SENTENCE, lines, wide };
        for want in names {
            if search::worded(want) {
                let (head, found) = self.task(want);
                any |= found;
                pieces.push(Piece { name: want.clone(), head, parts: Vec::new(), asked: true, rank: 0, measure: measure(LINES[0], 1200), named: false });
                continue;
            }
            let mut hit = self.find(want);
            if let Some(line) = Some(&hit).filter(|hit| hit.missing).and_then(|hit| self.alike(want, &hit.head)) {
                hit.head.push_str(&format!("\n{line}"));
            }
            any |= !hit.missing;
            let mut parts = Vec::new();
            for shown in hit.shown {
                if let Some(spot) = &shown.spot {
                    if told.contains(spot) {
                        parts.push(Part { before: vec!["The same as above".into()], found: Block::default() });
                        continue;
                    }
                    told.push(spot.clone());
                    samples.extend(self.example(spot, hit.missing).filter(|sample| !samples.contains(sample)));
                }
                types.extend(shown.types);
                shown.foreign.into_iter().for_each(|line| if !foreign.contains(&line) { foreign.push(line) });
                shown.code.into_iter().for_each(|code| if !bodies.contains(&code) { bodies.push(code) });
                parts.push(Part { before: shown.before, found: shown.block });
            }
            pieces.push(Piece { name: want.clone(), head: format!("\n{}\n", hit.head), parts, asked: true, rank: 0, measure: measure(LINES[0], 1200), named: false });
        }
        let behind = self.behind(types, &told);
        let mut title = "\n## types used above\n".to_owned();
        if !foreign.is_empty() {
            title.push_str(&wide(&format!("// of other packages, which can be asked about, too: {}", foreign.join(", ")), 400));
            title.push('\n');
            if behind.is_empty() {
                pieces.push(Piece { name: String::new(), head: std::mem::take(&mut title), parts: vec![Part { before: Vec::new(), found: Block::default() }], asked: false, rank: 0, measure: measure(USED_LINES, 400), named: false });
            }
        }
        for (rank, spot) in behind {
            let shown = self.declare(&spot, true);
            pieces.push(Piece { name: shown.block.name.clone(), head: std::mem::take(&mut title), parts: vec![Part { before: shown.before, found: shown.block }], asked: false, rank, measure: measure(USED_LINES, 400), named: false });
        }
        let names: Vec<String> = names.iter().filter(|name| !search::worded(name)).cloned().collect();
        let guides = guides::sections(&self.documents(), &names, |path| self.shown(path));
        (fit(head, &self.path, pieces, &guides, &[("how this project uses it", self.usage().shown(&names)), ("examples from its tests", samples), ("how it is written", bodies)], if names.is_empty() { "" } else { ENOUGH }), any)
    }

    /// The types behind the asked ones, each once and those that matter first,
    /// with what the options among them take.
    fn behind(&self, types: Vec<(usize, Spot)>, told: &[Spot]) -> Vec<(usize, Spot)> {
        let mut out: Vec<(usize, Spot)> = Vec::new();
        let add = |out: &mut Vec<(usize, Spot)>, rank: usize, spot: Spot| {
            if told.contains(&spot) {
                return;
            }
            match out.iter_mut().find(|(_, known)| *known == spot) {
                Some(known) => known.0 = known.0.min(rank),
                None => out.push((rank, spot)),
            }
        };
        types.into_iter().for_each(|(rank, spot)| add(&mut out, rank, spot));
        out.sort_by_key(|(rank, _)| *rank);
        for (_, spot) in out.clone().into_iter().filter(|(rank, _)| *rank < 1).take(12) {
            let mut inner = Shown::default();
            if let Some(Shape::Struct(fields)) = spot.declared().map(|kind| &kind.kind.shape) {
                fields.iter().filter(|field| exported(&field.name)).for_each(|field| self.types(&spot, &field.kind, true, &mut inner));
            }
            inner.types.into_iter().for_each(|(at, found)| add(&mut out, at + 1, found));
        }
        out.sort_by_key(|(rank, _)| *rank);
        // More of them would not be shown anyway.
        out.truncate(30);
        out
    }

    /// The shortest example that was written for a declaration.
    fn example(&self, spot: &Spot, missing: bool) -> Option<String> {
        let called = spot.called();
        let found = spot.package.examples().iter().filter(|example| example.of == called && !missing).min_by_key(|example| (example.code.lines().count() < 2, example.code.len()))?;
        let lines: Vec<&str> = found.code.lines().collect();
        let more = if lines.len() > EXAMPLE { format!("\n// ... {} more lines", lines.len() - EXAMPLE) } else { String::new() };
        Some(format!("// {}\n{}{more}\n", self.called(spot), lines[..lines.len().min(EXAMPLE)].join("\n")))
    }

    /// What the module says about itself, for those who asked for some names.
    fn documents(&self) -> Vec<Document> {
        if self.module.kind == Kind::Std { Vec::new() } else { guides::documents(&self.module.dir) }
    }
}

/// What one would call a type for what it can do.
fn works(members: &Members) -> Vec<&'static str> {
    const KNOWN: [(&str, &str, &str); 6] = [("Error", "() string", "error"), ("String", "() string", "fmt.Stringer"), ("Read", "(int, error)", "io.Reader"), ("Write", "(int, error)", "io.Writer"), ("Close", "() error", "io.Closer"), ("ServeHTTP", "", "http.Handler")];
    let fits = |name: &str, sign: &str| members.get(name).filter(|member| member.method).and_then(|member| member.spot.item().func()).is_some_and(|func| {
        let bytes = func.sign.takes.len() == 1 && func.sign.takes[0].kind.text == "[]byte" && func.sign.gives.len() == 2;
        func.sign.text == sign || sign == "(int, error)" && bytes || sign.is_empty() && func.sign.takes.len() == 2
    });
    KNOWN.iter().filter(|(name, sign, _)| fits(name, sign)).map(|(.., what)| *what).collect()
}

/// The first sentence at the head of a package.
fn synopsis(dir: &Path) -> Option<String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "go") && !path.to_string_lossy().ends_with("_test.go")).collect();
    paths.sort_by_key(|path| (path.file_name().is_none_or(|name| name != "doc.go"), path.clone()));
    paths.iter().find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        let end = text.starts_with("package ").then_some(0).or_else(|| text.find("\npackage ").map(|at| at + 1))?;
        let end = text[end..].find('\n').map_or(text.len(), |line| end + line);
        said(&print::prose(&read::file(&text[..end]).doc), SENTENCE)
    })
}

/// `(*Client).Do`, `&http.Client{}` and `NewRouter()` as they are looked up.
fn plain(name: &str) -> String {
    let name: String = name.trim().trim_start_matches("func ").chars().filter(|c| !matches!(c, '*' | '&')).collect();
    let name = name.strip_prefix('(').map_or(name.clone(), |rest| rest.replacen(')', "", 1));
    name.split(['(', '[', '{', ' ']).next().unwrap_or_default().trim_matches(['.', ' ']).to_owned()
}
