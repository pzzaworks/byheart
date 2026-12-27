//! Follows names through the installed modules, as an import would, and says
//! where something may be that cannot be seen without running the code.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use ignore::WalkBuilder;
use regex::Regex;

use super::builtins;
use super::read::{self, Class, Def, Getter, Item, Module, Node};
use super::site::{Env, compiled};
use crate::origin::holds;

/// More bases than this are no class that anyone wrote.
const DEEP: usize = 24;

/// A module by its dotted name, with its stub and its code.
pub struct Unit {
    pub name: String,
    /// The stub first, when there is one.
    pub sides: Vec<Module>,
    /// The folders that its modules are in.
    pub dirs: Vec<PathBuf>,
    pub compiled: Option<PathBuf>,
    /// It comes with Python.
    pub native: bool,
}

/// A place as a name: the module, its side and the way in it.
type Key = (String, usize, Vec<usize>);

/// Something that is declared: the item of a file, or one inside of a class.
#[derive(Clone)]
pub struct Spot {
    pub unit: Rc<Unit>,
    pub side: usize,
    pub path: Vec<usize>,
}

impl PartialEq for Spot {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

/// What a name leads to.
#[derive(Clone, PartialEq)]
pub enum Target {
    Item(Spot),
    Module(String),
    /// It is declared where nothing can be read.
    Outside(String),
}

#[derive(Clone)]
pub struct Reach {
    pub target: Target,
    /// Only a type checker can import it.
    pub typing: bool,
    pub off: Option<String>,
}

/// A class with all that it is built on.
#[derive(Default)]
pub struct Line {
    /// It comes first itself, then its bases in the order Python asks them.
    pub owners: Vec<Spot>,
    /// Those that are a part of Python: `dict`.
    pub builtins: Vec<String>,
    /// `Protocol`, `TypedDict` and the like, which bring no members.
    pub marks: Vec<String>,
    pub gaps: Vec<String>,
}

/// A file of a package, for a search through all of them.
pub struct Source {
    pub unit: String,
    pub path: PathBuf,
    pub text: String,
}

pub struct World {
    pub env: Env,
    units: RefCell<HashMap<String, Option<Rc<Unit>>>>,
    lines: RefCell<HashMap<Key, Rc<Line>>>,
    /// The classes whose bases are being looked up.
    busy: RefCell<HashSet<Key>>,
    /// The values whose types are being looked up.
    held: RefCell<HashSet<Key>>,
    sources: OnceCell<Vec<Source>>,
    /// What `sources` goes through.
    tops: Vec<String>,
}

impl Spot {
    fn key(&self) -> Key {
        (self.unit.name.clone(), self.side, self.path.clone())
    }

    pub fn module(&self) -> &Module {
        &self.unit.sides[self.side]
    }

    pub fn item(&self) -> &Item {
        let mut item = &self.module().scope.items[self.path[0]];
        for at in &self.path[1..] {
            let Node::Class(class) = &item.node else { break };
            item = class.scope.items.get(*at).unwrap_or_else(|| &class.sets[at - class.scope.items.len()]);
        }
        item
    }

    pub fn class(&self) -> Option<&Class> {
        if let Node::Class(class) = &self.item().node { Some(class) } else { None }
    }

    pub fn defs(&self) -> &[Def] {
        if let Node::Function(defs) = &self.item().node { defs } else { &[] }
    }

    /// Its own members of this name.
    pub fn inner(&self, name: &str) -> Vec<Self> {
        let Some(class) = self.class() else { return Vec::new() };
        let at = |found: &Item| class.scope.items.iter().chain(&class.sets).position(|item| std::ptr::eq(item, found));
        let set = class.sets.iter().find(|item| item.name == name);
        class.scope.named(name).into_iter().chain(set).filter_map(at).map(|at| Self { path: [self.path.as_slice(), &[at]].concat(), ..self.clone() }).collect()
    }

    /// `Client.Inner`, as it is called in its own file.
    pub fn called(&self) -> String {
        (1..=self.path.len()).map(|end| Self { path: self.path[..end].to_vec(), ..self.clone() }.item().name.clone()).collect::<Vec<_>>().join(".")
    }

    pub fn owner(&self) -> Option<Self> {
        (self.path.len() > 1).then(|| Self { path: self.path[..self.path.len() - 1].to_vec(), ..self.clone() })
    }
}

impl Unit {
    /// Its code, when that can be read.
    pub fn code(&self) -> Option<&Module> {
        self.sides.iter().find(|side| !side.stub)
    }
}

/// Whether a path has a part that is not meant for others.
pub fn hidden(path: &str) -> bool {
    path.split('.').any(|part| part.starts_with('_') && !part.starts_with("__"))
}

/// The module that `from ..x import y` names.
pub fn absolute(unit: &Unit, module: &str) -> String {
    let dots = module.len() - module.trim_start_matches('.').len();
    if dots == 0 {
        return module.to_owned();
    }
    let package = unit.sides.first().is_none_or(|side| side.package);
    let mut parts: Vec<&str> = unit.name.split('.').collect();
    parts.truncate(parts.len().saturating_sub(dots - usize::from(package)));
    parts.extend(module[dots..].split('.').filter(|part| !part.is_empty()));
    parts.join(".")
}

impl World {
    pub fn new(env: Env, tops: Vec<String>) -> Self {
        Self { env, units: RefCell::default(), lines: RefCell::default(), busy: RefCell::default(), held: RefCell::default(), sources: OnceCell::new(), tops }
    }

    /// A module, read when it is asked for.
    pub fn unit(&self, name: &str) -> Option<Rc<Unit>> {
        if let Some(known) = self.units.borrow().get(name) {
            return known.clone();
        }
        let found = self.load(name).map(Rc::new);
        self.units.borrow_mut().insert(name.to_owned(), found.clone());
        found
    }

    /// Those that were read so far.
    pub fn read(&self) -> Vec<Rc<Unit>> {
        let mut out: Vec<Rc<Unit>> = self.units.borrow().values().flatten().cloned().collect();
        out.sort_by(|a, b| (a.name.len(), &a.name).cmp(&(b.name.len(), &b.name)));
        out
    }

    fn load(&self, name: &str) -> Option<Unit> {
        // Python has this one under a name that no file has.
        if name == "collections.abc" {
            return self.load("_collections_abc");
        }
        let bases: Vec<PathBuf> = match name.rsplit_once('.') {
            Some((above, last)) if !last.is_empty() => self.unit(above)?.dirs.iter().map(|dir| dir.join(last)).collect(),
            _ => self.env.paths.iter().map(|dir| dir.join(format!("{name}-stubs"))).chain(self.env.places(name)).collect(),
        };
        let file = |end: &str| bases.iter().find_map(|base| [base.join(format!("__init__.{end}")), base.with_file_name(format!("{}.{end}", base.file_name()?.to_str()?))].into_iter().find(|path| path.is_file()));
        let (stub, code) = (file("pyi"), file("py"));
        let shared = if code.is_none() { bases.iter().find_map(|base| compiled(&base.join("__init__")).or_else(|| compiled(base))) } else { None };
        let folder = |file: &PathBuf| file.file_stem().filter(|stem| *stem == "__init__").and(file.parent()).map(Path::to_path_buf);
        let mut dirs: Vec<PathBuf> = [&stub, &code].into_iter().flatten().filter_map(folder).collect();
        if stub.is_none() && code.is_none() || dirs.is_empty() && shared.is_none() && code.is_none() {
            // Without an `__init__` all folders of this name are one package.
            dirs.extend(bases.iter().filter(|base| base.is_dir()).cloned());
        }
        dirs.dedup();
        if stub.is_none() && code.is_none() && shared.is_none() && dirs.is_empty() {
            return None;
        }
        let native = self.env.library.as_ref().is_some_and(|library| [&code, &stub].into_iter().flatten().next().or(dirs.first()).is_some_and(|path| path.starts_with(library) && !path.components().any(|part| part.as_os_str() == "site-packages")));
        let sides = [stub, code].into_iter().flatten().filter_map(|file| read::read(&file, self.env.version)).collect();
        Some(Unit { name: name.to_owned(), sides, dirs, compiled: shared, native })
    }

    /// What code gets by `from unit import name`.
    pub fn reach(&self, unit: &str, name: &str) -> Option<Reach> {
        self.reach_from(unit, name, &mut HashSet::new())
    }

    fn reach_from(&self, unit: &str, name: &str, seen: &mut HashSet<(String, String)>) -> Option<Reach> {
        if !seen.insert((unit.to_owned(), name.to_owned())) {
            return None;
        }
        let unit = self.unit(unit)?;
        let mut away: Option<Reach> = None;
        for (side, module) in unit.sides.iter().enumerate() {
            for item in module.scope.named(name) {
                let at = module.scope.items.iter().position(|other| std::ptr::eq(other, item)).unwrap_or_default();
                let own = Reach { target: Target::Item(Spot { unit: unit.clone(), side, path: vec![at] }), typing: item.typing, off: item.off.clone() };
                let found = match &item.node {
                    Node::Import { module, name } => {
                        let module = absolute(&unit, module);
                        let found = match name {
                            None => self.unit(&module).map(|_| Reach { target: Target::Module(module.clone()), typing: false, off: None }),
                            // `from . import a` gives a module when there is no name `a`.
                            Some(name) => self.reach_from(&module, name, seen).or_else(|| {
                                let below = format!("{module}.{name}");
                                self.unit(&below).map(|_| Reach { target: Target::Module(below), typing: false, off: None })
                            }),
                        };
                        found.or_else(|| Some(Reach { target: Target::Outside(name.as_ref().map_or_else(|| module.clone(), |name| format!("{module}.{name}"))), typing: false, off: None }))
                    }
                    Node::Alias(path) => self.walk(&unit.name, path, seen).filter(|reach| !matches!(reach.target, Target::Outside(_))).or(Some(own.clone())),
                    _ => Some(own.clone()),
                };
                let Some(mut found) = found else { continue };
                found.typing |= own.typing;
                found.off = found.off.or(own.off);
                match found.target {
                    Target::Outside(_) => away = away.or(Some(found)),
                    _ => {
                        found.typing = (found.typing || module.stub) && !self.runs(&unit, name);
                        return Some(found);
                    }
                }
            }
        }
        for module in &unit.sides {
            for item in module.scope.items.iter().filter(|item| item.name == "*") {
                let Node::Import { module: from, .. } = &item.node else { continue };
                let from = absolute(&unit, from);
                let listed = self.listed(&from);
                let open = match &listed {
                    Some((names, open)) => names.contains(name) || *open,
                    None => !name.starts_with('_'),
                };
                if open && let Some(mut found) = self.reach_from(&from, name, seen) {
                    found.typing = (found.typing || item.typing) && !self.runs(&unit, name);
                    return Some(found);
                }
            }
        }
        let below = format!("{}.{name}", unit.name);
        if !name.is_empty() && !unit.dirs.is_empty() && self.unit(&below).is_some() {
            return Some(Reach { target: Target::Module(below), typing: false, off: None });
        }
        self.lazy(&unit, name, seen).or(away)
    }

    /// What a table of a lazy module says about a name.
    fn lazy(&self, unit: &Rc<Unit>, name: &str, seen: &mut HashSet<(String, String)>) -> Option<Reach> {
        for module in unit.sides.iter().filter(|side| side.getter.is_some()) {
            for (key, values) in &module.tables {
                let places: Vec<&str> = if key == name { values.iter().map(String::as_str).collect() } else if values.iter().any(|value| value == name) { vec![key] } else { continue };
                // `("package", ".module", "Name")`, `".module:Name"`, `"module"`
                let parts: Vec<&str> = places.iter().flat_map(|place| place.split(':')).filter(|part| !part.is_empty()).collect();
                let called = parts.iter().copied().filter(|part| !part.contains('.') && *part != unit.name).chain([name]);
                for called in called.collect::<Vec<_>>() {
                    for place in &parts {
                        let near = if place.starts_with('.') { absolute(unit, place) } else { format!("{}.{place}", unit.name) };
                        for from in [near, (*place).to_owned()] {
                            // `a.b.Name` as one path
                            let whole = from.rsplit_once('.').filter(|(_, last)| *last == called).map(|(module, _)| module.to_owned());
                            for from in whole.into_iter().chain([from]) {
                                if from != unit.name && !from.is_empty() && self.unit(&from).is_some()
                                    && let Some(found) = self.reach_from(&from, called, seen)
                                {
                                    return Some(Reach { typing: false, ..found });
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Whether a name is there when the code runs, and not only in a stub or
    /// for a type checker. Where that cannot be told, it is.
    fn runs(&self, unit: &Unit, name: &str) -> bool {
        let Some(code) = unit.code() else { return true };
        let plain = |item: &&Item| !item.typing && item.off.is_none();
        let quoted = || code.text.contains(&format!("\"{name}\"")) || code.text.contains(&format!("'{name}'"));
        let made = match &code.getter {
            None => false,
            Some(Getter::Closed) => quoted(),
            Some(_) => true,
        };
        made || !code.scope.gaps.is_empty() || !code.broken.is_empty()
            || code.scope.items.iter().filter(plain).any(|item| item.name == name || item.name == "*")
            || code.all.as_ref().is_some_and(|all| all.open || all.names.iter().any(|known| known == name))
            || !unit.dirs.is_empty() && self.unit(&format!("{}.{name}", unit.name)).is_some()
    }

    /// Follows `a.b.c` as the code of a module would.
    pub fn follow(&self, unit: &str, path: &str) -> Option<Reach> {
        self.walk(unit, path, &mut HashSet::new())
    }

    fn walk(&self, unit: &str, path: &str, seen: &mut HashSet<(String, String)>) -> Option<Reach> {
        let mut parts = path.split('.');
        let mut found = self.reach_from(unit, parts.next()?, seen)?;
        for part in parts {
            found = self.step(&found, part)?;
        }
        Some(found)
    }

    /// The attribute of something.
    pub fn step(&self, from: &Reach, name: &str) -> Option<Reach> {
        match &from.target {
            Target::Module(module) => self.reach(module, name),
            Target::Outside(path) => Some(Reach { target: Target::Outside(format!("{path}.{name}")), ..from.clone() }),
            Target::Item(spot) => {
                let class = self.held(spot)?;
                self.member(&class, name).map(|spot| Reach { target: Target::Item(spot), ..from.clone() })
            }
        }
    }

    /// The class whose members something has: its own, or that of a value.
    pub fn held(&self, spot: &Spot) -> Option<Spot> {
        // `x = x.y` leads back to itself.
        if !self.held.borrow_mut().insert(spot.key()) {
            return None;
        }
        let found = self.held_from(spot, 0);
        self.held.borrow_mut().remove(&spot.key());
        found
    }

    fn held_from(&self, spot: &Spot, depth: usize) -> Option<Spot> {
        if depth > 6 {
            return None;
        }
        let of = |path: &str| self.named(spot, path).filter(|found| found != spot);
        match &spot.item().node {
            Node::Class(_) => Some(spot.clone()),
            Node::Value(value) => {
                if value.fields.is_empty()
                    && let Some(kind) = &value.kind
                {
                    // `X | None` has what X has.
                    if let Some(found) = kind.names.iter().filter(|name| !matches!(name.as_str(), "None" | "Optional" | "ClassVar" | "Final" | "typing.Optional")).find_map(|name| of(name)) {
                        return self.held_from(&found, depth + 1);
                    }
                }
                let made = of(value.call.as_ref()?)?;
                if made.class().is_some() {
                    return Some(made);
                }
                self.given(&made, depth)
            }
            Node::Function(defs) if defs[0].role == read::Role::Property => self.given(spot, depth),
            Node::Alias(path) => self.held_from(&of(path)?, depth + 1),
            _ => None,
        }
    }

    /// The class of what a function gives.
    fn given(&self, spot: &Spot, depth: usize) -> Option<Spot> {
        let returns = spot.defs().first()?.returns.as_ref()?;
        if returns.names.iter().any(|name| name == "Self" || name.ends_with(".Self")) {
            return spot.owner();
        }
        let found = returns.names.iter().filter_map(|name| self.named(spot, name)).find(|found| !found.unit.native && found != spot)?;
        self.held_from(&found, depth + 1)
    }

    /// What a name means where something is declared.
    pub fn named(&self, at: &Spot, path: &str) -> Option<Spot> {
        let (first, rest) = path.split_once('.').map_or((path, None), |(first, rest)| (first, Some(rest)));
        // A name of the class around it comes before one of the file.
        let inner = at.owner().or_else(|| at.class().map(|_| at.clone())).and_then(|class| class.inner(first).into_iter().find(|spot| spot.class().is_some()));
        let found = match (inner, rest) {
            (Some(spot), None) => return Some(spot),
            (Some(spot), Some(rest)) => rest.split('.').try_fold(Reach { target: Target::Item(spot), typing: false, off: None }, |found, part| self.step(&found, part)),
            _ => self.follow(&at.unit.name, path),
        };
        match found?.target {
            Target::Item(spot) => Some(spot),
            _ => None,
        }
    }

    /// The same thing in the stub and in the code.
    pub fn twin(&self, spot: &Spot) -> Option<Spot> {
        let side = 1 - spot.side.min(1);
        let module = spot.unit.sides.get(side)?;
        let mut path: Vec<usize> = Vec::new();
        for end in 1..=spot.path.len() {
            let name = &Spot { path: spot.path[..end].to_vec(), ..spot.clone() }.item().name.clone();
            let next = if path.is_empty() {
                let found = module.scope.named(name).into_iter().find(|item| !matches!(item.node, Node::Import { .. }));
                match found {
                    Some(item) => module.scope.items.iter().position(|other| std::ptr::eq(other, item))?,
                    // The code of a stub may be declared in another file.
                    None => return self.elsewhere(spot, module, side),
                }
            } else {
                *Spot { path: path.clone(), side, unit: spot.unit.clone() }.inner(name).first()?.path.last()?
            };
            path.push(next);
        }
        Some(Spot { unit: spot.unit.clone(), side, path })
    }

    /// Where the code of a name is, whatever the stubs on the way say.
    fn coded(&self, unit: &str, name: &str, depth: usize) -> Option<Spot> {
        let unit = self.unit(unit).filter(|_| depth < 8)?;
        let side = unit.sides.iter().position(|side| !side.stub)?;
        let module = &unit.sides[side];
        let item = *module.scope.named(name).first()?;
        match &item.node {
            Node::Import { module, name: Some(name) } => self.coded(&absolute(&unit, module), name, depth + 1),
            Node::Import { .. } => None,
            _ => Some(Spot { side, path: vec![module.scope.items.iter().position(|other| std::ptr::eq(other, item))?], unit: unit.clone() }),
        }
    }

    /// Follows the imports of one side only.
    fn elsewhere(&self, spot: &Spot, module: &Module, side: usize) -> Option<Spot> {
        let first = Spot { path: spot.path[..1].to_vec(), ..spot.clone() };
        let name = &first.item().name;
        let mut at = module.scope.named(name).into_iter().find_map(|item| match &item.node {
            Node::Import { module, name: Some(name) } if item.name != "*" && side == 1 => self.coded(&absolute(&spot.unit, module), name, 0),
            Node::Import { module, name: Some(name) } if item.name != "*" => self.reach(&absolute(&spot.unit, module), name).and_then(|reach| if let Target::Item(found) = reach.target { Some(found) } else { None }),
            _ => None,
        })?;
        // A stub of its own leads back to the code beside it.
        if at.module().stub != (side == 0) {
            at = Spot { side: at.unit.sides.iter().position(|other| other.stub == (side == 0))?, ..at.clone() };
            at.path = vec![at.module().scope.items.iter().position(|item| item.name == *name)?];
        }
        for end in 2..=spot.path.len() {
            let name = Spot { path: spot.path[..end].to_vec(), ..spot.clone() }.item().name.clone();
            at = at.inner(&name).into_iter().next()?;
        }
        Some(at)
    }

    /// A class and its bases, in the order that Python asks them.
    pub fn line(&self, class: &Spot) -> Rc<Line> {
        self.line_from(class, 0)
    }

    fn line_from(&self, class: &Spot, depth: usize) -> Rc<Line> {
        if let Some(known) = self.lines.borrow().get(&class.key()) {
            return known.clone();
        }
        // What was not followed to its end is not known, and says so.
        if depth >= DEEP || !self.busy.borrow_mut().insert(class.key()) {
            let gaps = vec![format!("the bases of `{}` (not all read)", class.item().name)];
            return Rc::new(Line { owners: vec![class.clone()], gaps, ..Line::default() });
        }
        let mut out = Line::default();
        let mut lists: Vec<Vec<Spot>> = Vec::new();
        let mut direct: Vec<Spot> = Vec::new();
        if let Some(own) = class.class() {
            for base in &own.bases {
                let Some(name) = &base.name else {
                    out.gaps.push(format!("its base is what `{}` gives", base.text));
                    continue;
                };
                let last = name.rsplit('.').next().unwrap_or(name);
                if matches!(last, "Generic" | "Protocol" | "TypedDict" | "NamedTuple" | "object") {
                    out.marks.push(last.to_owned());
                    continue;
                }
                let found = self.based(class, name);
                match found {
                    Some(spot) if spot.class().is_some() && spot != *class => {
                        let line = self.line_from(&spot, depth + 1);
                        out.builtins.extend(line.builtins.iter().cloned());
                        out.marks.extend(line.marks.iter().cloned());
                        out.gaps.extend(line.gaps.iter().cloned());
                        lists.push(line.owners.clone());
                        direct.push(spot);
                    }
                    // `namedtuple("Base", "x y")` has its fields.
                    Some(spot) if matches!(&spot.item().node, Node::Value(value) if !value.fields.is_empty()) => {
                        out.marks.push("NamedTuple".into());
                        direct.push(spot.clone());
                        lists.push(vec![spot]);
                    }
                    _ if builtins::has(last) && self.native(class, name) => out.builtins.push(last.to_owned()),
                    _ if last == "Any" => out.gaps.push("its base is `Any`".into()),
                    Some(_) => out.gaps.push(format!("its base `{name}` is made while the code runs")),
                    None => {
                        let from = match self.follow(&class.unit.name, name).map(|reach| reach.target) {
                            Some(Target::Outside(path)) => path,
                            _ => name.clone(),
                        };
                        let first = from.split('.').next().unwrap_or(&from);
                        let why = if self.unit(first).is_some_and(|unit| !unit.native) || self.env.has(first) { "cannot be read" } else if builtins::has(last) || first.starts_with('_') { "a part of Python" } else { "not installed" };
                        out.gaps.push(format!("its base `{from}` ({why})"));
                    }
                }
            }
        }
        lists.push(direct);
        out.owners.push(class.clone());
        // Each base after all that is built on it.
        while lists.iter().any(|list| !list.is_empty()) {
            let free = |spot: &Spot| !lists.iter().any(|list| list.iter().skip(1).any(|other| other == spot));
            let next = lists.iter().filter_map(|list| list.first()).find(|spot| free(spot)).or_else(|| lists.iter().find_map(|list| list.first())).cloned();
            let Some(next) = next else { break };
            lists.iter_mut().for_each(|list| list.retain(|spot| *spot != next));
            out.owners.push(next);
        }
        for list in [&mut out.builtins, &mut out.marks, &mut out.gaps] {
            let mut seen = HashSet::new();
            list.retain(|word| seen.insert(word.clone()));
        }
        let out = Rc::new(out);
        self.busy.borrow_mut().remove(&class.key());
        self.lines.borrow_mut().insert(class.key(), out.clone());
        out
    }

    /// Whether a name is that of Python itself, and no other of this file.
    fn native(&self, at: &Spot, name: &str) -> bool {
        name.starts_with("builtins.") || name.starts_with("_io.") || !name.contains('.') && self.reach(&at.unit.name, name).is_none()
    }

    fn based(&self, class: &Spot, name: &str) -> Option<Spot> {
        let mut spot = self.named(class, name)?;
        // `_Base = Mapping[str, int]`
        for _ in 0..4 {
            let Node::Value(value) = &spot.item().node else { break };
            if !value.fields.is_empty() {
                break;
            }
            let text = value.text.clone().unwrap_or_default();
            let bare = text.split('[').next().unwrap_or_default();
            if bare.is_empty() || !bare.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                break;
            }
            match self.named(&spot, bare).filter(|next| *next != spot) {
                Some(next) => spot = next,
                None => break,
            }
        }
        Some(spot)
    }

    /// What a class has under a name, from the first of its line that has it.
    pub fn member(&self, class: &Spot, name: &str) -> Option<Spot> {
        self.members(class, name).into_iter().next()
    }

    pub fn members(&self, class: &Spot, name: &str) -> Vec<Spot> {
        let line = self.line(class);
        let from = |owners: &[Spot]| owners.iter().map(|owner| {
            let mut found = owner.inner(name);
            if found.is_empty() {
                found = self.field(owner, name).into_iter().collect();
            }
            found
        }).find(|found| !found.is_empty()).unwrap_or_default();
        let mut out = from(&line.owners);
        if out.is_empty() {
            // The stub may leave out what the code has.
            let twins: Vec<Spot> = line.owners.iter().filter_map(|owner| self.twin(owner)).collect();
            out = from(&twins);
        }
        if out.is_empty() {
            // `if new: class A: ... else: class A: ...`: either may be the one.
            let others: Vec<Spot> = line.owners.iter().flat_map(|owner| self.others(owner)).flat_map(|other| self.line(&other).owners.clone()).collect();
            out = from(&others);
        }
        if out.is_empty()
            && let Some(meta) = self.meta(class)

        {
            out = from(&self.line(&meta).owners.iter().filter(|owner| !owner.unit.native).cloned().collect::<Vec<_>>());
        }
        out.into_iter().map(|spot| match &spot.item().node {
            // `read = _read` in a class
            Node::Alias(path) => spot.owner().and_then(|owner| {
                let (first, rest) = path.split_once('.').map_or((path.as_str(), None), |(first, rest)| (first, Some(rest)));
                let own = if rest.is_none() && first != name { self.member(&owner, first) } else { None };
                own.or_else(|| self.named(&owner, path))
            }).filter(|found| *found != spot && !matches!(&found.item().node, Node::Value(_))).unwrap_or(spot),
            _ => spot,
        }).collect()
    }

    /// The value itself, for a field that a call made: `namedtuple("A", "x")`.
    /// The classes of a name in all branches of a module.
    pub fn branches(&self, module: &str, name: &str) -> Vec<Spot> {
        let Some(unit) = self.unit(module) else { return Vec::new() };
        let mut out = Vec::new();
        for (side, module) in unit.sides.iter().enumerate() {
            out.extend(module.scope.items.iter().enumerate().filter(|(_, item)| item.name == name && matches!(item.node, Node::Class(_))).map(|(at, _)| Spot { unit: unit.clone(), side, path: vec![at] }));
        }
        out
    }

    /// The same class as it is in the other branches of a condition.
    pub fn others(&self, class: &Spot) -> Vec<Spot> {
        if class.path.len() != 1 || class.unit.native {
            return Vec::new();
        }
        let name = &class.item().name;
        class.module().scope.items.iter().enumerate().filter(|(at, item)| item.name == *name && *at != class.path[0] && matches!(item.node, Node::Class(_))).map(|(at, _)| Spot { path: vec![at], ..class.clone() }).collect()
    }

    fn field(&self, owner: &Spot, name: &str) -> Option<Spot> {
        match &owner.item().node {
            Node::Value(value) if value.fields.iter().any(|field| field.name == name) => Some(owner.clone()),
            _ => None,
        }
    }

    /// The class of a class.
    pub fn meta(&self, class: &Spot) -> Option<Spot> {
        self.line(class).owners.iter().find_map(|owner| {
            let (_, name) = owner.class()?.keywords.iter().find(|(key, _)| key == "metaclass")?;
            self.named(owner, name).filter(|spot| spot.class().is_some())
        })
    }

    /// The names in `__all__` of a module, and whether there may be more.
    pub fn listed(&self, unit: &str) -> Option<(BTreeSet<String>, bool)> {
        self.listed_from(unit, 0)
    }

    fn listed_from(&self, unit: &str, depth: usize) -> Option<(BTreeSet<String>, bool)> {
        let unit = self.unit(unit).filter(|_| depth < 8)?;
        // What runs has the last word.
        let all = unit.code().and_then(|code| code.all.as_ref()).or_else(|| unit.sides.iter().find_map(|side| side.all.as_ref()))?;
        let mut names: BTreeSet<String> = all.names.iter().cloned().collect();
        let mut open = all.open;
        for path in &all.of {
            let module = match self.follow(&unit.name, path).map(|reach| reach.target) {
                Some(Target::Module(module)) => Some(module),
                // `from . import a` and `import pkg.a` both make it known.
                _ => self.unit(path).map(|unit| unit.name.clone()),
            };
            match module.and_then(|module| self.listed_from(&module, depth + 1)) {
                Some((more, also)) => {
                    names.extend(more);
                    open |= also;
                }
                None => open = true,
            }
        }
        Some((names, open))
    }

    /// The names that a module has for others.
    pub fn public(&self, unit: &str) -> BTreeSet<String> {
        self.public_from(unit, &mut HashSet::new())
    }

    fn public_from(&self, unit: &str, seen: &mut HashSet<String>) -> BTreeSet<String> {
        if !seen.insert(unit.to_owned()) {
            return BTreeSet::new();
        }
        if let Some((names, false)) = self.listed(unit) {
            return names;
        }
        let mut out = self.listed(unit).map(|(names, _)| names).unwrap_or_default();
        let Some(unit) = self.unit(unit) else { return out };
        for module in &unit.sides {
            for item in module.scope.items.iter().filter(|item| !item.name.starts_with('_') && !item.typing) {
                match &item.node {
                    Node::Import { module: from, name } => {
                        let from = absolute(&unit, from);
                        if item.name == "*" {
                            if from != unit.name && self.unit(&from).is_some_and(|from| !from.native) {
                                out.extend(self.public_from(&from, seen).into_iter().filter(|name| !name.starts_with('_')));
                            }
                            continue;
                        }
                        // A package hands on what is its own; other modules only use it.
                        let top = |path: &str| path.split('.').next().map(str::to_owned);
                        let own = top(&from) == top(&unit.name) || self.tops.iter().any(|own| from == *own || from.starts_with(&format!("{own}.")));
                        if name.as_ref().is_some_and(|name| *name == item.name && (own && module.package || module.stub && own)) {
                            out.insert(item.name.clone());
                        }
                    }
                    Node::Value(value) if value.call.as_ref().is_some_and(|call| call.ends_with("TypeVar") || call.ends_with("ParamSpec") || call.ends_with("getLogger")) => {}
                    Node::Value(value) if value.text.is_none() && value.kind.is_none() => {}
                    _ => {
                        out.insert(item.name.clone());
                    }
                }
            }
        }
        out
    }

    /// The modules right below this one.
    pub fn below(&self, unit: &Unit) -> Vec<String> {
        let mut out: BTreeSet<String> = BTreeSet::new();
        for entry in unit.dirs.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().filter_map(Result::ok) {
            let (path, file) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            let name = file.split('.').next().unwrap_or_default().to_owned();
            let code = file.ends_with(".py") || file.ends_with(".pyi") || file.ends_with(".so") || file.ends_with(".pyd") || path.is_dir() && !file.contains('.');
            if code && !name.starts_with("__") && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') && (!path.is_dir() || modules(&path)) {
                out.insert(name);
            }
        }
        out.into_iter().map(|name| format!("{}.{name}", unit.name)).collect()
    }

    /// All files of the package with their text.
    pub fn sources(&self) -> &[Source] {
        self.sources.get_or_init(|| {
            let mut out: Vec<Source> = Vec::new();
            let mut seen: HashSet<PathBuf> = HashSet::new();
            for top in &self.tops {
                let Some(unit) = self.unit(top) else { continue };
                let mut add = |path: PathBuf, name: String| if seen.insert(path.clone()) && let Ok(text) = crate::fence::bytes(&path) {
                    out.push(Source { unit: name, path, text: String::from_utf8_lossy(&text).into_owned() });
                };
                unit.sides.iter().for_each(|side| add(side.file.clone(), top.clone()));
                for dir in &unit.dirs {
                    let walk = WalkBuilder::new(dir).standard_filters(false).filter_entry(|entry| entry.file_name() != "__pycache__" && entry.file_name() != "node_modules").build();
                    let mut files: Vec<PathBuf> = walk.filter_map(Result::ok).map(|entry| entry.into_path()).filter(|path| path.extension().is_some_and(|end| end == "py" || end == "pyi")).collect();
                    files.sort();
                    for path in files {
                        let Ok(inside) = path.strip_prefix(dir) else { continue };
                        let mut parts: Vec<String> = inside.with_extension("").components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
                        if parts.last().is_some_and(|last| last == "__init__") {
                            parts.pop();
                        }
                        let name = std::iter::once(top.clone()).chain(parts).collect::<Vec<_>>().join(".");
                        add(path, name);
                    }
                }
            }
            out
        })
    }

    /// The compiled files of the package that have this word in them.
    pub fn compiled_with(&self, word: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for unit in self.tops.iter().filter_map(|top| self.unit(top)) {
            let walks = unit.dirs.iter().flat_map(|dir| WalkBuilder::new(dir).standard_filters(false).build().filter_map(Result::ok).map(|entry| entry.into_path()).collect::<Vec<_>>());
            out.extend(walks.chain(unit.compiled.clone()).filter(|path| path.extension().is_some_and(|end| end == "so" || end == "pyd") && spelled(path, word)));
        }
        out.sort();
        out.dedup();
        out
    }

    /// What may give a module a name that was not seen in it.
    pub fn gaps(&self, unit: &str, name: &str) -> Vec<String> {
        self.gaps_from(unit, name, &mut HashSet::new())
    }

    fn gaps_from(&self, unit: &str, name: &str, seen: &mut HashSet<String>) -> Vec<String> {
        let Some(unit) = self.unit(unit).filter(|unit| seen.insert(unit.name.clone())) else { return Vec::new() };
        let mut out: Vec<String> = Vec::new();
        let called = &unit.name;
        for module in &unit.sides {
            out.extend(module.broken.first().map(|line| format!("line {line} of `{called}` (cannot be parsed)")));
            out.extend(module.scope.gaps.iter().map(|gap| format!("{gap} of `{called}`")));
            let open = match &module.getter {
                Some(Getter::Open) => true,
                Some(Getter::Made(by)) => !matches!(self.follow(called, by).map(|reach| reach.target), Some(Target::Item(spot)) if !matches!(read::made(spot.module().source(spot.item().line, spot.item().end)), Getter::Open)),
                Some(Getter::Closed) => module.text.contains(&format!("\"{name}\"")) || module.text.contains(&format!("'{name}'")),
                None => false,
            };
            if open
 {
                out.push(format!("the `__getattr__` of `{called}`"));
            }
            for item in module.scope.items.iter().filter(|item| item.name == "*") {
                let Node::Import { module: from, .. } = &item.node else { continue };
                let from = absolute(&unit, from);
                match self.unit(&from) {
                    Some(_) => out.extend(self.gaps_from(&from, name, seen)),
                    None => out.push(format!("`{from}` (`{called}` hands on all of it, and it cannot be read)")),
                }
            }
        }
        if let Some(path) = &unit.compiled
            && spelled(path, name)
        {
            out.push(format!("the compiled module `{called}`"));
        }
        if self.bare(&unit) {
            out.push(format!("`{}` itself (not installed)", called.split('.').next().unwrap_or(called)));
        }
        let mut known = HashSet::new();
        out.retain(|gap| known.insert(gap.clone()));
        out
    }

    /// Whether there are only stubs of it, and nothing that they describe.
    pub fn bare(&self, unit: &Unit) -> bool {
        let first = unit.name.split('.').next().unwrap_or(&unit.name);
        unit.sides.iter().all(|side| side.stub) && !unit.sides.is_empty() && unit.compiled.is_none() && self.env.has_stubs(first) && !self.env.has(first)
    }

    /// What may give a class a member that was not seen in it.
    pub fn class_gaps(&self, class: &Spot, name: &str) -> Vec<String> {
        let line = self.line(class);
        let mut out: Vec<String> = Vec::new();
        for owner in &line.owners {
            let called = &owner.item().name;
            // The modules of Python are read, but their tricks are known.
            if owner.unit.native {
                continue;
            }
            for spot in std::iter::once(owner.clone()).chain(self.twin(owner)) {
                let (module, Some(own)) = (spot.module(), spot.class()) else { continue };
                out.extend(own.scope.gaps.iter().map(|gap| gap.strip_prefix("its ").map_or_else(|| format!("{gap} of `{called}`"), |own| format!("the {own} of `{called}`"))));
                let item = spot.item();
                out.extend(module.broken.iter().find(|line| (item.line..=item.end + 1).contains(line)).map(|line| format!("line {line} in `{called}` (cannot be parsed)")));
                out.extend(module.added.iter().filter(|(owner, _)| owner == called || owner.is_empty()).map(|(_, why)| format!("{why} of `{}`", spot.unit.name)));
                out.extend(own.marks.iter().filter(|mark| self.adds(&spot, mark)).map(|mark| format!("the decorator `{}` of `{called}`", mark.split('(').next().unwrap_or(mark))));
                out.extend(own.bases.iter().filter(|base| base.text.starts_with('*')).map(|base| format!("the bases `{}`", base.text)));
            }
            if let Some(path) = &owner.unit.compiled
                && spelled(path, name)
            {
                out.push(format!("the compiled `{}`", owner.unit.name));
            }
            if self.bare(&owner.unit) {
                out.push(format!("`{}` itself (not installed)", owner.unit.name.split('.').next().unwrap_or_default()));
            }
        }
        if let Some(meta) = self.meta(class).filter(|meta| !meta.unit.native) {
            let text = meta.module().source(meta.item().line, meta.item().end);
            if ["setattr(", "__getattr__", "__dict__", "type(", "] = ", ".update("].iter().any(|word| text.contains(word)) {
                out.push(format!("the metaclass `{}`", meta.item().name));
            }
        }
        out.extend(line.gaps.iter().cloned());
        if !line.builtins.is_empty() && builtins::newer(self.env.version) {
            out.push("a newer Python than is known here".into());
        }
        let mut known = HashSet::new();
        out.retain(|gap| known.insert(gap.clone()));
        out
    }

    /// Whether the decorator of a class may give it more members.
    fn adds(&self, spot: &Spot, mark: &str) -> bool {
        static ADDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsetattr\(|\b(?:cls|klass|class_|c|_cls)\.[a-z]\w*\s*=[^=]|__dict__|\btype\([^)]*,").expect("a valid pattern"));
        const KNOWN: [&str; 14] = ["dataclass", "define", "frozen", "mutable", "s", "attrs", "attributes", "final", "runtime_checkable", "total_ordering", "unique", "verify", "type_check_only", "dataclass_transform"];
        let name = mark.trim_start_matches('@').split('(').next().unwrap_or_default();
        if KNOWN.contains(&name.rsplit('.').next().unwrap_or(name)) {
            return false;
        }
        match self.named(spot, name) {
            Some(found) if found.class().is_some() || !found.defs().is_empty() => ADDS.is_match(found.module().source(found.item().line, found.item().end)),
            _ => true,
        }
    }
}

/// Whether a folder has any module in it.
fn modules(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).any(|entry| entry.path().extension().is_some_and(|end| ["py", "pyi", "so", "pyd"].iter().any(|known| end == *known)) || entry.path().is_dir() && modules(&entry.path()))
}

/// Whether a compiled file has a name in it. All that it hands out does.
fn spelled(path: &Path, name: &str) -> bool {
    let Ok(bytes) = crate::fence::bytes(path) else { return true };
    regex::bytes::Regex::new(&format!(r"(?-u:{})", regex::escape(name))).is_ok_and(|word| word.is_match(&bytes))
}

/// Whether a text has a name in it as a word of its own.
pub fn mentions(text: &str, name: &str) -> bool {
    text.contains(name) && holds(text, name)
}
