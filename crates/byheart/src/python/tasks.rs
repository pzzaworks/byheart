//! What a Python package declares, as it is searched by what it does.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use super::docs;
use super::read::{Def, Item, Node};
use super::world::Spot;
use super::{Reader, last, special, tests};
use crate::answer::{Block, said};
use crate::search::{self, Entry, Told};
use crate::show::SENTENCE;

/// The characters of a declaration that are given on its line.
const WIDE: usize = 260;
/// So many steps lead from a private class to one that builds on it.
const STEPS: usize = 4;

/// The way that code reaches a declaration, or none when there is no public one.
type Way = Option<(String, Spot)>;

/// Everything that is declared in a package.
#[derive(Default)]
pub struct Shelf {
    entries: Vec<Entry>,
    spots: Vec<Spot>,
    /// The classes that are built on one of this name.
    built: HashMap<String, Vec<Spot>>,
    /// What a class is imported by, once that was asked.
    paths: RefCell<HashMap<(String, String), Way>>,
}

impl Shelf {
    fn add(&mut self, spot: Spot, name: String) {
        let item = spot.item();
        let old = match &item.node {
            Node::Function(defs) => defs.iter().any(|def| def.old.is_some()),
            Node::Class(class) => class.old.is_some(),
            _ => false,
        };
        let doc = docs::read(&item.doc);
        let given = doc.params.iter().map(|(name, _, words)| format!("{name}: {words}")).collect::<Vec<_>>().join("\n");
        self.entries.push(Entry { name, takes: takes(item), doc: format!("{}\n\n{given}", doc.about), aside: old || doc.old.is_some() });
        self.spots.push(spot);
    }
}

impl Reader {
    fn shelf(&self) -> &Shelf {
        self.shelf.get_or_init(|| {
            let mut out = Shelf::default();
            let mut seen: HashSet<&str> = HashSet::new();
            for source in self.world.sources().iter().filter(|source| !tests(&source.unit)) {
                if !seen.insert(&source.unit) {
                    continue;
                }
                let Some(unit) = self.world.unit(&source.unit) else { continue };
                // What the stub has stands for the code beside it.
                let mut known: HashSet<String> = HashSet::new();
                for (side, module) in unit.sides.iter().enumerate() {
                    for (at, item) in module.scope.items.iter().enumerate().filter(|(_, item)| told(item) && known.insert(item.name.clone())) {
                        let spot = Spot { unit: unit.clone(), side, path: vec![at] };
                        out.add(spot.clone(), format!("{}.{}", last(&unit.name).trim_start_matches('_'), item.name));
                        let Node::Class(class) = &item.node else { continue };
                        for base in class.bases.iter().filter_map(|base| base.name.as_deref()) {
                            out.built.entry(last(base).to_owned()).or_default().push(spot.clone());
                        }
                        let mut held: HashSet<&str> = HashSet::new();
                        for (inner, member) in class.scope.items.iter().chain(&class.sets).enumerate().filter(|(_, member)| told(member) && held.insert(&member.name)) {
                            out.add(Spot { path: vec![at, inner], ..spot.clone() }, format!("{}.{}", item.name, member.name));
                        }
                    }
                }
            }
            out
        })
    }

    /// The path that code reaches a class or a function by. A private class is
    /// reached by one that is built on it.
    fn reached(&self, shelf: &Shelf, top: &Spot) -> Option<(String, Spot)> {
        let key = (top.unit.name.clone(), top.called());
        if let Some(known) = shelf.paths.borrow().get(&key) {
            return known.clone();
        }
        let mut next = vec![top.clone()];
        let mut found = None;
        for _ in 0..STEPS {
            found = next.iter().filter_map(|spot| Some((self.path(spot)?, spot.clone()))).min_by_key(|(path, _)| (path.matches('.').count(), path.len()));
            if found.is_some() || top.class().is_none() {
                break;
            }
            next = next.iter().filter_map(|spot| shelf.built.get(&spot.item().name)).flatten().filter(|class| self.world.line(class).owners.contains(top)).cloned().collect();
        }
        shelf.paths.borrow_mut().insert(key, found.clone());
        found
    }

    /// What an entry is asked for by, when code can use it.
    fn called(&self, shelf: &Shelf, at: usize) -> Option<String> {
        let spot = &shelf.spots[at];
        let top = Spot { path: spot.path[..1].to_vec(), ..spot.clone() };
        let (path, _) = self.reached(shelf, &top)?;
        let inner = if spot.path.len() > 1 { format!(".{}", spot.item().name) } else { String::new() };
        let begins = |top: &String| path.strip_prefix(&format!("{top}.")).map(str::to_owned);
        let name = format!("{}{inner}", self.tops.iter().find_map(begins).unwrap_or(path));
        (self.inside.is_empty() || name.starts_with(&format!("{}.", self.inside.join(".")))).then_some(name)
    }

    /// What does what these words say, and whether anything does.
    pub fn task(&self, asked: &str) -> (String, bool) {
        let shelf = self.shelf();
        let fits = search::best(&shelf.entries, asked, |at| self.called(shelf, at));
        let told: Vec<Told> = fits.into_iter().map(|fit| {
            let spot = &shelf.spots[fit.at];
            let top = Spot { path: spot.path[..1].to_vec(), ..spot.clone() };
            let from = self.reached(shelf, &top).map_or_else(String::new, |(_, by)| self.import(&by));
            let mut shown = self.declare(spot, false);
            let place = shown.before.remove(0);
            let notes = shown.before.into_iter().filter(|line| ["// NOT", "// deprecated", "// used as"].iter().any(|start| line.starts_with(start))).collect();
            let doc = said(&self.doc(spot).about, SENTENCE).or_else(|| shown.block.lines.first().and_then(|line| said(&line.doc, SENTENCE)));
            Told { from, place, line: search::cut(&line(&shown.block), WIDE), doc, notes, name: fit.name, also: fit.also }
        }).collect();
        (search::told(asked, &told, &self.tops[0]), !told.is_empty())
    }

    /// A line that names what does what a missing name says.
    pub fn alike(&self, asked: &str, said: &str) -> Option<String> {
        let shelf = self.shelf();
        search::hint(&shelf.entries, asked, |at| self.called(shelf, at).filter(|name| !said.contains(name.as_str())))
    }
}

/// Whether something is there for others.
fn told(item: &Item) -> bool {
    !item.name.starts_with('_') && !item.typing && item.name != "*" && !special(&item.name) && !matches!(item.node, Node::Import { .. })
}

/// The names of what a function takes, and of what a class is made with.
fn takes(item: &Item) -> Vec<String> {
    let of = |defs: &[Def]| defs.iter().flat_map(|def| &def.params).map(|param| param.name.clone()).filter(|name| name != "self" && name != "cls").collect();
    match &item.node {
        Node::Function(defs) => of(defs),
        Node::Class(class) => class.scope.items.iter().find(|item| item.name == "__init__").map(|item| if let Node::Function(defs) = &item.node { of(defs) } else { Vec::new() }).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// How something is called, on one line.
fn line(block: &Block) -> String {
    let mut out = String::new();
    for line in block.lines.iter().map(|line| line.text.trim()).filter(|line| !line.starts_with("//")) {
        let joins = out.is_empty() || out.ends_with('(') || line.starts_with(')');
        out.push_str(if joins { "" } else { " " });
        out.push_str(line);
        // Each overload stands for itself, and so does what a class has.
        if out.matches('(').count() == out.matches(')').count() {
            break;
        }
    }
    out.replace(",)", ")")
}
