//! Finds what a name stands for, and by which paths code can use it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use syn::{Attribute, Item};

use super::tree::{At, Entry, Gate, Node, Seen, World};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Module(At),
    /// A module, and the place of the entry in it.
    Entry(At, usize),
    Variant(At, usize, String),
    /// In the standard library, or in a crate that cannot be read here.
    Outside(String),
}

/// What a name leads to, with all that lies on the way.
#[derive(Clone)]
pub struct Reach {
    pub target: Target,
    /// What has to be on, and in which crate.
    pub gates: Vec<(usize, Gate)>,
    pub hidden: bool,
    /// The attributes of the last `use`, which may have the documentation.
    pub attrs: Option<Rc<Vec<Attribute>>>,
}

type Names = BTreeMap<String, Vec<Reach>>;
/// The places of the entries and the uses with a name.
type Index = HashMap<String, (Vec<usize>, Vec<usize>)>;

/// What was worked out before.
#[derive(Default)]
pub struct Known {
    public: RefCell<HashMap<At, Rc<Names>>>,
    index: RefCell<HashMap<At, Rc<Index>>>,
    found: RefCell<HashMap<(At, String, Seen), Vec<Reach>>>,
    globs: RefCell<HashMap<At, Globs>>,
}

/// What a module takes everything from, and who sees that. It is none while
/// that is being worked out.
type Globs = Option<Rc<Vec<(Seen, Reach)>>>;

/// A path that code can use, and what it leads to.
pub struct Route {
    pub path: Vec<String>,
    pub reach: Reach,
}

/// The uses that are being followed right now, so that two which lead to each
/// other come to an end.
type Busy = Vec<(At, usize)>;

/// Types, values and macros may share a name.
const TYPE: u8 = 1;
const VALUE: u8 = 2;
const MACRO: u8 = 4;

fn sorts(entry: &Entry) -> u8 {
    match &entry.node {
        Node::Module(_) => TYPE,
        Node::Derive(..) | Node::Attribute(_) | Node::Call(_) => MACRO,
        Node::Raw(_) => TYPE | VALUE,
        Node::Foreign(item) => if matches!(**item, syn::ForeignItem::Type(_)) { TYPE } else { VALUE },
        Node::Item(item) => match &**item {
            Item::Const(_) | Item::Fn(_) | Item::Static(_) => VALUE,
            Item::Macro(_) => MACRO,
            Item::Struct(item) if !matches!(item.fields, syn::Fields::Named(_)) => TYPE | VALUE,
            _ => TYPE,
        },
    }
}

impl World {
    /// The entry behind a target, which lives as long as `then` runs.
    pub fn entry<T>(&self, at: At, place: usize, then: impl FnOnce(&Entry) -> T) -> T {
        then(&self.get(at.0).modules[at.1].entries[place])
    }

    fn sorts(&self, target: &Target) -> u8 {
        match target {
            Target::Module(_) => TYPE,
            Target::Entry(at, place) => self.entry(*at, *place, sorts),
            Target::Variant(..) => TYPE | VALUE,
            Target::Outside(_) => TYPE | VALUE | MACRO,
        }
    }

    /// Whether all of it is on in this project, as far as that is known.
    pub fn open_to(&self, gates: &[(usize, Gate)]) -> Option<bool> {
        let mut all = Some(true);
        for (at, gate) in gates {
            match self.opens(*at, gate) {
                Some(true) => {}
                Some(false) => return Some(false),
                None => all = None,
            }
        }
        all
    }

    /// Of what is written once for each case, leaves the one that counts here.
    fn settle(&self, mut found: Vec<Reach>) -> Vec<Reach> {
        let mut seen = HashSet::new();
        found.retain(|reach| seen.insert(reach.target.clone()));
        if found.len() < 2 {
            return found;
        }
        // What has to be on, then what may be, then what is off.
        let state: Vec<(u8, u8)> = found
            .iter()
            .map(|reach| {
                let open = match self.open_to(&reach.gates) {
                    Some(true) => 3,
                    None if reach.gates.iter().all(|(at, gate)| self.likely(&self.package(*at), gate)) => 2,
                    None => 1,
                    Some(false) => 0,
                };
                (self.sorts(&reach.target), open)
            })
            .collect();
        let better = |at: usize| state.iter().any(|(sorts, open)| sorts & state[at].0 != 0 && *open > state[at].1);
        let mut at = 0..found.len();
        found.retain(|_| at.next().is_some_and(|at| !better(at)));
        found
    }

    fn index(&self, at: At) -> Rc<Index> {
        if let Some(known) = self.names.index.borrow().get(&at) {
            return known.clone();
        }
        let krate = self.get(at.0);
        let mut out = Index::new();
        krate.modules[at.1].entries.iter().enumerate().for_each(|(place, entry)| out.entry(entry.name.clone()).or_default().0.push(place));
        krate.modules[at.1].uses.iter().enumerate().filter_map(|(place, one)| Some((place, one.name.clone()?))).for_each(|(place, name)| out.entry(name).or_default().1.push(place));
        let out = Rc::new(out);
        self.names.index.borrow_mut().insert(at, out.clone());
        out
    }

    fn reach(&self, at: At, place: usize) -> Reach {
        let krate = self.get(at.0);
        let entry = &krate.modules[at.1].entries[place];
        let target = if let Node::Module(inner) = entry.node { Target::Module((at.0, inner)) } else { Target::Entry(at, place) };
        Reach { target, gates: entry.gates.iter().map(|cfg| (at.0, cfg.clone())).collect(), hidden: entry.hidden, attrs: None }
    }

    /// What a `use` brings in.
    fn used(&self, at: At, place: usize, busy: &mut Busy) -> Vec<Reach> {
        let krate = self.get(at.0);
        let one = &krate.modules[at.1].uses[place];
        if busy.contains(&(at, place)) || busy.len() > 64 {
            return Vec::new();
        }
        busy.push((at, place));
        // A public `use` of a name that is also a private module means the other.
        let mut found = self.follow(at, &one.path, one.outside, one.seen, busy);
        if found.is_empty() {
            found = self.follow(at, &one.path, one.outside, Seen::Here, busy);
        }
        busy.pop();
        for reach in &mut found {
            one.gates.iter().map(|cfg| (at.0, cfg.clone())).for_each(|gate| if !reach.gates.contains(&gate) { reach.gates.push(gate) });
            reach.hidden |= one.hidden;
            reach.attrs = Some(one.attrs.clone());
        }
        found
    }

    /// What a module takes everything from, what works here first.
    pub(super) fn globs(&self, at: At) -> Rc<Vec<(Seen, Reach)>> {
        if let Some(known) = self.names.globs.borrow().get(&at) {
            return known.clone().unwrap_or_default();
        }
        self.names.globs.borrow_mut().insert(at, None);
        let krate = self.get(at.0);
        // What only the code of another system takes in is not worth reading: on
        // a Mac that would be all of `winapi`.
        let foreign = |gate: &Gate| {
            let mut features = Vec::new();
            gate.features(&mut features);
            features.is_empty() && self.opens(at.0, gate) == Some(false)
        };
        let uses = krate.modules[at.1].uses.iter().enumerate().filter(|(_, one)| one.name.is_none() && (one.seen == Seen::All || !one.gates.iter().any(foreign)));
        let mut out: Vec<(Seen, Reach)> = uses.flat_map(|(place, one)| self.used(at, place, &mut Vec::new()).into_iter().map(|reach| (one.seen, reach))).collect();
        out.sort_by_key(|(_, reach)| self.open_to(&reach.gates) == Some(false));
        let out = Rc::new(out);
        self.names.globs.borrow_mut().insert(at, Some(out.clone()));
        out
    }

    /// The crates that a crate hands on whole, and that are not here.
    pub fn lost(&self, krate: usize) -> BTreeSet<String> {
        let package = self.package(krate);
        let all = (0..self.get(krate).modules.len()).flat_map(|at| self.globs((krate, at)).iter().filter_map(|(seen, reach)| if let (Seen::All, Target::Outside(path)) = (seen, &reach.target) { path.split("::").next().map(str::to_owned) } else { None }).collect::<Vec<_>>());
        all.filter(|name| package.asks(name)).collect()
    }

    /// What a name means in a module, for those who see at least this much.
    pub fn lookup(&self, at: At, name: &str, least: Seen, busy: &mut Busy) -> Vec<Reach> {
        let key = (at, name.to_owned(), least);
        if let Some(known) = self.names.found.borrow().get(&key) {
            return known.clone();
        }
        let out = self.search(at, name, least, busy, &mut HashSet::new());
        // In the middle of a circle, some of it may still be missing.
        if busy.is_empty() {
            self.names.found.borrow_mut().insert(key, out.clone());
        }
        out
    }

    /// Many ways may lead through one module, and one of them is enough.
    fn search(&self, at: At, name: &str, least: Seen, busy: &mut Busy, seen: &mut HashSet<(At, Seen)>) -> Vec<Reach> {
        if !seen.insert((at, least)) {
            return Vec::new();
        }
        let krate = self.get(at.0);
        let module = &krate.modules[at.1];
        let mut out: Vec<Reach> = Vec::new();
        if let Some((entries, uses)) = self.index(at).get(name) {
            out.extend(entries.iter().filter(|place| module.entries[**place].seen >= least).map(|place| self.reach(at, *place)));
            uses.iter().filter(|place| module.uses[**place].seen >= least).for_each(|place| out.extend(self.used(at, *place, busy)));
        }
        let taken = out.iter().fold(0, |all, reach| all | self.sorts(&reach.target));
        for (_, from) in self.globs(at).iter().filter(|(open, _)| *open >= least) {
            let found = match &from.target {
                // The modules inside another one see what it keeps to itself.
                Target::Module(inner) => self.search(*inner, name, self.sees(at, *inner).max(if least == Seen::All { Seen::All } else { Seen::Here }), busy, seen),
                other => self.variant(other, name),
            };
            out.extend(found.into_iter().filter(|reach| self.sorts(&reach.target) & !taken != 0).map(|reach| through(from, reach)));
        }
        self.settle(out)
    }

    /// How open something in a module has to be for code in another one.
    fn sees(&self, at: At, other: At) -> Seen {
        if at.0 != other.0 {
            return Seen::All;
        }
        let krate = self.get(at.0);
        let around = std::iter::successors(Some(at.1), |module| krate.modules[*module].up).any(|module| module == other.1);
        if around { Seen::Here } else { Seen::Inside }
    }

    pub(super) fn variant(&self, target: &Target, name: &str) -> Vec<Reach> {
        let Target::Entry(at, place) = target else { return Vec::new() };
        let has = self.entry(*at, *place, |entry| matches!(&entry.node, Node::Item(item) if matches!(&**item, Item::Enum(item) if item.variants.iter().any(|variant| variant.ident == name))));
        if has { vec![Reach { target: Target::Variant(*at, *place, name.to_owned()), gates: Vec::new(), hidden: false, attrs: None }] } else { Vec::new() }
    }

    /// Follows a path as it is written in a module, to what is at least so open.
    pub fn follow(&self, at: At, path: &[String], outside: bool, least: Seen, busy: &mut Busy) -> Vec<Reach> {
        let plain = |target: Target| Reach { target, gates: Vec::new(), hidden: false, attrs: None };
        let krate = self.get(at.0);
        let Some(first) = path.first() else { return Vec::new() };
        let mut rest = &path[1..];
        let mut now = match first.as_str() {
            _ if outside => Vec::new(),
            "crate" => vec![plain(Target::Module((at.0, 0)))],
            "self" => vec![plain(Target::Module(at))],
            "super" => {
                let mut up = krate.modules[at.1].up.unwrap_or(0);
                while let Some(("super", more)) = rest.split_first().map(|(next, more)| (next.as_str(), more)) {
                    up = krate.modules[up].up.unwrap_or(0);
                    rest = more;
                }
                vec![plain(Target::Module((at.0, up)))]
            }
            name => {
                let found = self.lookup(at, name, if rest.is_empty() { least } else { Seen::Here }, busy);
                // Before 2018, a path in a `use` began at the root.
                let old = found.is_empty() && at.1 != 0 && krate.package.manifest["package"]["edition"].as_str().is_none_or(|edition| edition == "2015");
                if old { self.lookup((at.0, 0), name, Seen::Here, busy) } else { found }
            }
        };
        let own = matches!(first.as_str(), "crate" | "self" | "super");
        if !own {
            // A function may be called like the crate it comes from.
            now.retain(|reach| rest.is_empty() || matches!(reach.target, Target::Module(_) | Target::Outside(_)) || self.sorts(&reach.target) & TYPE != 0);
        }
        if now.is_empty() && !own {
            if rest.is_empty() && least > Seen::Here && !outside && !self.lookup(at, first, Seen::Here, busy).is_empty() {
                return Vec::new();
            }
            let std = matches!(first.as_str(), "std" | "core" | "alloc");
            now = vec![plain(match self.outside(at.0, first).filter(|_| !std) {
                Some(other) => Target::Module((other, 0)),
                None => Target::Outside(first.clone()),
            })];
        }
        for (place, part) in rest.iter().enumerate() {
            let least = if place + 1 == rest.len() { least } else { Seen::Here };
            let mut next = Vec::new();
            for from in now {
                let found = match &from.target {
                    Target::Module(inner) => self.lookup(*inner, part, self.sees(at, *inner).max(least), busy),
                    Target::Outside(path) => vec![plain(Target::Outside(format!("{path}::{part}")))],
                    other => self.variant(other, part),
                };
                next.extend(found.into_iter().map(|reach| through(&from, reach)));
            }
            now = next;
        }
        self.settle(now)
    }

    /// Every name that code outside can use of a module.
    pub fn public(&self, at: At) -> Rc<Names> {
        self.open_names(at, &mut Vec::new())
    }

    fn open_names(&self, at: At, busy: &mut Vec<At>) -> Rc<Names> {
        if let Some(known) = self.names.public.borrow().get(&at) {
            return known.clone();
        }
        if busy.contains(&at) {
            return Rc::default();
        }
        busy.push(at);
        let krate = self.get(at.0);
        let module = &krate.modules[at.1];
        let mut out = Names::new();
        module.entries.iter().enumerate().filter(|(_, entry)| entry.seen == Seen::All).for_each(|(place, entry)| out.entry(entry.name.clone()).or_default().push(self.reach(at, place)));
        for (place, one) in module.uses.iter().enumerate().filter(|(_, one)| one.seen == Seen::All) {
            if let Some(name) = one.name.as_ref().filter(|name| *name != "_") {
                out.entry(name.clone()).or_default().extend(self.used(at, place, &mut Vec::new()));
            }
        }
        let taken: HashMap<String, u8> = out.iter().map(|(name, found)| (name.clone(), found.iter().fold(0, |all, reach| all | self.sorts(&reach.target)))).collect();
        {
            for (_, from) in self.globs(at).iter().filter(|(open, _)| *open == Seen::All) {
                let inner = match &from.target {
                    Target::Module(inner) => self.open_names(*inner, busy),
                    Target::Entry(at, place) => {
                        let names: Vec<String> = self.entry(*at, *place, |entry| match &entry.node {
                            Node::Item(item) => if let Item::Enum(item) = &**item { item.variants.iter().map(|variant| variant.ident.to_string()).collect() } else { Vec::new() },
                            _ => Vec::new(),
                        });
                        Rc::new(names.into_iter().map(|name| (name.clone(), self.variant(&from.target, &name))).collect())
                    }
                    _ => continue,
                };
                for (name, found) in inner.iter() {
                    let free = |reach: &&Reach| self.sorts(&reach.target) & !taken.get(name).copied().unwrap_or(0) != 0;
                    let found: Vec<Reach> = found.iter().filter(free).map(|reach| through(from, reach.clone())).collect();
                    if !found.is_empty() {
                        out.entry(name.clone()).or_default().extend(found);
                    }
                }
            }
        }
        busy.pop();
        let out: Names = out.into_iter().map(|(name, found)| (name, self.settle(found))).filter(|(_, found)| !found.is_empty()).collect();
        let out = Rc::new(out);
        // Seen from inside a circle, some names may still be missing.
        if busy.is_empty() {
            self.names.public.borrow_mut().insert(at, out.clone());
        }
        out
    }

    /// The paths into a crate, the shortest first. With `deep`, also through
    /// what is hidden and into the crates that it hands on whole.
    pub fn routes(&self, root: usize, called: &str, deep: bool) -> Vec<Route> {
        let mut out: Vec<Route> = Vec::new();
        let mut seen: HashSet<At> = HashSet::from([(root, 0)]);
        let first = Reach { target: Target::Module((root, 0)), gates: Vec::new(), hidden: false, attrs: None };
        let mut open: VecDeque<(Vec<String>, At, Reach)> = VecDeque::from([(vec![called.to_owned()], (root, 0), first)]);
        while let Some((path, at, from)) = open.pop_front() {
            // What a prelude has is there under a better name, too.
            let names = self.public(at);
            let mut names: Vec<(&String, &Vec<Reach>)> = names.iter().collect();
            names.sort_by_key(|(name, _)| *name == "prelude");
            for (name, found) in names {
                for reach in found {
                    let path = [path.clone(), vec![name.clone()]].concat();
                    let reach = through(&from, reach.clone());
                    if let Target::Module(inner) = reach.target
                        && (deep || !reach.hidden && (inner.0 == at.0 || inner.1 != 0))
                        && path.len() < 9
                        && seen.insert(inner)
                    {
                        open.push_back((path.clone(), inner, reach.clone()));
                    }
                    out.push(Route { path, reach });
                }
            }
        }
        out
    }
}

/// One step after another.
fn through(from: &Reach, mut to: Reach) -> Reach {
    from.gates.iter().for_each(|gate| if !to.gates.contains(gate) { to.gates.push(gate.clone()) });
    to.hidden |= from.hidden;
    to
}
