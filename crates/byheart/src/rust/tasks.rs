//! What a crate declares, as it is searched by what it does.

use std::collections::{HashMap, HashSet};

use syn::{Attribute, FnArg, ImplItem, Item, Pat, Signature, TraitItem, Visibility};

use super::facts::Place;
use super::names::Target;
use super::print::docs;
use super::tree::{Node, hidden};
use super::{Reader, unwritten};
use crate::answer::said;
use crate::search::{self, Entry, Told};
use crate::show::SENTENCE;

/// The characters of a declaration that are given on its line.
const WIDE: usize = 260;

/// How to get to a declaration again.
enum Known {
    /// Something that a route leads to.
    Route(usize),
    Member(Place, String),
}

/// Everything that code can name in a crate.
#[derive(Default)]
pub struct Shelf {
    entries: Vec<Entry>,
    known: Vec<Known>,
}

impl Shelf {
    fn add(&mut self, name: String, takes: Vec<String>, doc: String, attrs: &[Attribute], known: Known) {
        self.entries.push(Entry { name, takes, doc: unfenced(&doc), aside: attrs.iter().any(|attr| attr.path().is_ident("deprecated")) });
        self.known.push(known);
    }
}

impl Reader {
    fn shelf(&self) -> &Shelf {
        self.shelf.get_or_init(|| {
            let mut out = Shelf::default();
            let mut names: HashMap<Place, String> = HashMap::new();
            let mut ways: Vec<usize> = self.ways.values().copied().collect();
            ways.sort_unstable();
            for at in ways {
                let route = &self.routes[at];
                let name = unwritten(&route.path[1.min(route.path.len() - 1)..]);
                match &route.reach.target {
                    Target::Module(module) if route.path.len() > 1 => {
                        let krate = self.world.get(module.0);
                        let attrs = &krate.modules[module.1].attrs;
                        out.add(name, Vec::new(), docs(&self.world, &krate.package, attrs), attrs, Known::Route(at));
                    }
                    Target::Entry(module, place) => {
                        self.declares((*module, *place), &name, at, &mut out);
                        names.insert((*module, *place), name);
                    }
                    _ => {}
                }
            }
            self.methods(&names, &mut out);
            out
        })
    }

    /// Something that has a path, with the parts that stand in it.
    fn declares(&self, of: Place, name: &str, at: usize, out: &mut Shelf) {
        let krate = self.world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let read = |attrs: &[Attribute]| docs(&self.world, &krate.package, attrs);
        let given = if let Node::Item(item) = &entry.node && let Item::Fn(item) = &**item { takes(&item.sig) } else { Vec::new() };
        out.add(name.to_owned(), given, read(entry.attrs()), entry.attrs(), Known::Route(at));
        let mut part = |inner: String, takes: Vec<String>, attrs: &[Attribute]| {
            if !hidden(&self.world, &krate.package, attrs) {
                out.add(format!("{name}::{inner}"), takes, read(attrs), attrs, Known::Member(of, inner));
            }
        };
        let Node::Item(item) = &entry.node else { return };
        match &**item {
            Item::Struct(item) => item.fields.iter().filter(|field| public(&field.vis)).for_each(|field| if let Some(ident) = &field.ident { part(ident.to_string(), Vec::new(), &field.attrs) }),
            Item::Enum(item) => item.variants.iter().for_each(|one| part(one.ident.to_string(), one.fields.iter().filter_map(|field| field.ident.as_ref()).map(ToString::to_string).collect(), &one.attrs)),
            Item::Trait(item) => item.items.iter().for_each(|one| if let TraitItem::Fn(one) = one { part(one.sig.ident.to_string(), takes(&one.sig), &one.attrs) }),
            _ => {}
        }
    }

    /// The methods of all types. Asking each type for its own would take long in
    /// a large crate, so every block is asked for its type.
    fn methods(&self, names: &HashMap<Place, String>, out: &mut Shelf) {
        let mut krates: Vec<usize> = names.keys().map(|place| place.0.0).collect();
        krates.sort_unstable();
        krates.dedup();
        let mut seen: HashSet<(Place, String)> = HashSet::new();
        for at in krates {
            let krate = self.world.get(at);
            for block in krate.impls.iter().filter(|block| block.item.trait_.is_none()) {
                let Some(of) = self.world.types_in((at, block.module), &block.item.self_ty).into_iter().next() else { continue };
                let Some(owner) = names.get(&of) else { continue };
                for part in &block.item.items {
                    let (ident, given, attrs) = match part {
                        ImplItem::Fn(part) if public(&part.vis) => (part.sig.ident.to_string(), takes(&part.sig), &part.attrs),
                        ImplItem::Const(part) if public(&part.vis) => (part.ident.to_string(), Vec::new(), &part.attrs),
                        _ => continue,
                    };
                    if !hidden(&self.world, &krate.package, attrs) && seen.insert((of, ident.clone())) {
                        out.add(format!("{owner}::{ident}"), given, docs(&self.world, &krate.package, attrs), attrs, Known::Member(of, ident));
                    }
                }
            }
        }
    }

    /// Whether an entry is behind the module that was asked for.
    fn within(&self, name: &str) -> bool {
        self.inside.is_empty() || name.starts_with(&format!("{}::", unwritten(&self.inside)))
    }

    /// What does what these words say, and whether anything does.
    pub fn task(&self, asked: &str) -> (String, bool) {
        let shelf = self.shelf();
        let fits = search::best(&shelf.entries, asked, |at| Some(shelf.entries[at].name.clone()).filter(|name| self.within(name)));
        let told: Vec<Told> = fits.into_iter().map(|fit| {
            let (from, mut shown) = match &shelf.known[fit.at] {
                Known::Route(at) => (unwritten(&self.routes[*at].path), self.show(&self.routes[*at])),
                Known::Member(of, name) => (self.path_of(*of), self.members_from(*of, name, true, 3).into_iter().next().unwrap_or_default()),
            };
            let place = if shown.before.is_empty() { String::new() } else { shown.before.remove(0) };
            let notes = shown.before.into_iter().filter(|line| ["// needs", "// NOT", "// only", "// deprecated", "// in the trait"].iter().any(|start| line.starts_with(start))).collect();
            let line = shown.block.lines.first().map(|line| line.text.trim().trim_end_matches([',', '{', ' ']).to_owned()).unwrap_or_default();
            let line = if matches!(&shelf.known[fit.at], Known::Route(at) if matches!(self.routes[*at].reach.target, Target::Module(_))) { format!("mod {}", from.rsplit("::").next().unwrap_or(&from)) } else { line };
            Told { from: format!("use {from}"), place, line: search::cut(&line, WIDE), doc: said(&shown.block.doc, SENTENCE), notes, name: fit.name, also: fit.also }
        }).collect();
        (search::told(asked, &told, &self.world.choice.package.name), !told.is_empty())
    }

    /// A line that names what does what a missing name says.
    pub fn alike(&self, asked: &str, said: &str) -> Option<String> {
        let shelf = self.shelf();
        search::hint(&shelf.entries, asked, |at| Some(shelf.entries[at].name.clone()).filter(|name| self.within(name) && !said.contains(name.as_str())))
    }
}

fn public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

/// The names of the arguments.
fn takes(sig: &Signature) -> Vec<String> {
    sig.inputs.iter().filter_map(|input| if let FnArg::Typed(input) = input && let Pat::Ident(name) = &*input.pat { Some(name.ident.to_string()) } else { None }).collect()
}

/// A doc comment without its code and its links.
fn unfenced(doc: &str) -> String {
    let mut skips = false;
    let lines = doc.lines().filter(|line| {
        let fence = line.trim_start().starts_with("```");
        skips ^= fence;
        !skips && !fence && !line.starts_with('#') && !(line.starts_with('[') && line.contains("]: "))
    });
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
}
