//! What a package of Go declares, as it is searched by what it does.

use super::print;
use super::read::{Node, Shape, Sign};
use super::scan::exported;
use super::world::{Package, Spot};
use super::{Reader, internal};
use crate::answer::{Block, said};
use crate::search::{self, Entry, Told};
use crate::show::SENTENCE;

/// The characters of a declaration that are given on its line.
const WIDE: usize = 260;
/// So many packages of a module are searched.
const PACKAGES: usize = 120;

/// Everything that is declared for others in a package and those below it.
#[derive(Default)]
pub struct Shelf {
    entries: Vec<Entry>,
    spots: Vec<Spot>,
}

impl Shelf {
    fn add(&mut self, spot: Spot, name: String) {
        let doc = spot.doc();
        let aside = print::old(doc).is_some() || !spot.source().needs.met;
        self.entries.push(Entry { name, takes: takes(&spot), doc: print::prose(doc), aside });
        self.spots.push(spot);
    }

    fn package(&mut self, package: &std::rc::Rc<Package>) {
        for spot in package.items() {
            let item = spot.item();
            self.add(spot.clone(), format!("{}.{}", package.name, item.name));
            if let Some(Shape::Struct(fields) | Shape::Interface(fields)) = spot.declared().map(|kind| &kind.kind.shape) {
                for (inner, field) in fields.iter().enumerate().filter(|(_, field)| !field.embedded && exported(&field.name)) {
                    self.add(Spot { inner: Some(inner), ..spot.clone() }, format!("{}.{}", item.name, field.name));
                }
            }
            if spot.declared().is_some() {
                package.methods(&item.name).into_iter().filter(|method| exported(&method.item().name)).for_each(|method| {
                    let name = method.called();
                    self.add(method, name);
                });
            }
        }
    }
}

impl Reader {
    fn shelf(&self) -> &Shelf {
        self.shelf.get_or_init(|| {
            let mut out = Shelf::default();
            if let Some(package) = &self.package {
                out.package(package);
            }
            // What was asked for is a part of the module, and what lies below it
            // belongs to it. The module itself stands for all of its packages.
            let below = format!("{}/", self.path);
            for (path, dir) in self.others().iter().filter(|(path, _)| path.starts_with(&below) && !internal(path)).take(PACKAGES) {
                if let Some(package) = self.open(path, dir) {
                    out.package(&package);
                }
            }
            out
        })
    }

    /// What does what these words say, and whether anything does.
    pub fn task(&self, asked: &str) -> (String, bool) {
        let shelf = self.shelf();
        let fits = search::best(&shelf.entries, asked, |at| Some(self.called(&shelf.spots[at])));
        let told: Vec<Told> = fits.into_iter().map(|fit| {
            let spot = &shelf.spots[fit.at];
            let mut shown = self.declare(spot, false);
            let place = shown.before.remove(0);
            let notes = shown.before.into_iter().filter(|line| ["// NOT", "// deprecated"].iter().any(|start| line.starts_with(start))).collect();
            Told { from: Self::import(spot), place, line: search::cut(&line(&shown.block), WIDE), doc: said(&shown.block.doc, SENTENCE), notes, name: fit.name, also: fit.also }
        }).collect();
        (search::told(asked, &told, &self.path), !told.is_empty())
    }

    /// A line that names what does what a missing name says.
    pub fn alike(&self, asked: &str, said: &str) -> Option<String> {
        let shelf = self.shelf();
        search::hint(&shelf.entries, asked, |at| Some(self.called(&shelf.spots[at])).filter(|name| !said.contains(name.as_str())))
    }
}

/// The names of what a function takes.
fn takes(spot: &Spot) -> Vec<String> {
    let of = |sign: &Sign| sign.takes.iter().map(|param| param.name.clone()).filter(|name| !name.is_empty()).collect();
    match (spot.field().map(|field| &field.kind.shape), &spot.item().node) {
        (Some(Shape::Func(sign)), _) => of(sign),
        (None, Node::Func(func)) => of(&func.sign),
        _ => Vec::new(),
    }
}

/// How something is written, on one line.
fn line(block: &Block) -> String {
    let first = block.lines.first().map(|line| line.text.trim().to_owned()).unwrap_or_default();
    let Some(head) = first.strip_suffix(" {") else { return first };
    let fields: Vec<&str> = block.lines[1..].iter().map(|line| line.text.trim()).take_while(|line| *line != "}").filter(|line| !line.starts_with("//")).collect();
    format!("{head} {{ {} }}", fields.join("; "))
}
