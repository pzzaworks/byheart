//! `byheart look` for a Rust crate: what the locked version declares, by the
//! paths that code can use, and what it takes to use that in this project.

mod calls;
pub mod expand;
mod facts;
pub mod gates;
pub mod members;
mod names;
pub mod paths;
mod print;
mod tasks;
mod tree;

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;

use anyhow::Context;
use regex::Regex;
use syn::spanned::Spanned;
use syn::{ImplItem, Item, TraitItem, Visibility};

use crate::answer::{BODY, Block, Declared, LINES, Line, MOST, Part, Piece, TAIL, USED_LINES, close, fit, optional, said, wide};
use crate::cargo::{Answer, Choice, Project, Switch, plainly, projects};
use crate::changed::{Said, Told, Version};
use crate::claim::Language;
use crate::fetch::{self, Fetched, retold};
use crate::guides::{self, Document};
use crate::parts;
use crate::search;
use crate::show::{Measure, SENTENCE};
use crate::usage::Usage;
use facts::{Place, declared, named};
use gates::Cfg;
use names::{Route, Target};
use print::{docs, examples, fields, line, marked, tidy, variant};
use tree::{At, Entry, Gate, Node, Seen, World};

const ENOUGH: &str = "\n// Read just now from the source of the version that this project is locked to. This is enough to write the code, so write it. Open the source for one question that is still open, not to confirm this.\n";
/// The lines of an example that is still quickly read.
const EXAMPLE: usize = 40;
/// So many methods of a used type are given with their signatures.
const FEW: usize = 12;
/// A list of traits, or of what has one, in so many characters.
const LIST: usize = 700;

/// What there is under the name of a crate.
pub enum Found {
    Here(Box<Reader>),
    /// It is locked, but was not downloaded.
    Away(String),
    /// These are the names of the crates that are there.
    No(BTreeSet<String>),
}

/// A crate that can be asked about.
pub struct Reader {
    world: World,
    root: usize,
    called: String,
    /// What was asked for behind the name of the crate: `sync::Mutex`.
    inside: Vec<String>,
    routes: Vec<Route>,
    /// The shortest way to each thing.
    ways: HashMap<Target, usize>,
    /// The crates of macros whose words were said.
    worded: RefCell<HashSet<usize>>,
    /// The folder that its files are told from.
    base: PathBuf,
    /// What it declares, for a search by what that does.
    shelf: OnceCell<tasks::Shelf>,
    /// It is not installed, and this is only a copy to be read.
    copy: Option<Fetched>,
}

/// A declaration, and what else is to be said about it.
#[derive(Default)]
struct Shown {
    before: Vec<String>,
    block: Block,
    /// What it is, when that has a place.
    place: Option<Place>,
    /// The types it names, by how much they matter.
    types: Vec<(usize, Place)>,
    examples: Vec<String>,
    code: Option<String>,
    /// The attributes that a derive reads.
    reads: Vec<String>,
}

struct Hit {
    head: String,
    shown: Vec<Shown>,
    missing: bool,
}

/// Looks for a crate, as seen from a folder. A path such as `tokio::sync` has
/// the crate in front.
pub fn open(folder: &Path, asked: &str) -> anyhow::Result<Found> {
    let mut parts = asked.split("::").filter(|part| !part.is_empty()).map(str::to_owned);
    let name = parts.next().unwrap_or_default();
    let mut known = BTreeSet::new();
    let mut away = None;
    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        for project in projects(folder, 3) {
            match project.find(&name) {
                Answer::Here(choice) => return Reader::open(World::new(project, choice), parts.collect()).map(|reader| Found::Here(Box::new(reader))),
                Answer::Away(which) => away = away.or(Some(which)),
                Answer::No => known.extend(project.known()),
            }
        }
    }
    Ok(away.map_or(Found::No(known), Found::Away))
}

/// A crate as the project has it, and the same in an older version. The second
/// is missing where that was never downloaded.
pub fn both(folder: &Path, asked: &str, version: &str) -> anyhow::Result<Option<(Reader, Option<Reader>)>> {
    let open = |older: bool| -> anyhow::Result<Option<Reader>> {
        for project in projects(folder, 3) {
            let Answer::Here(choice) = project.find(asked) else { continue };
            let Some(choice) = (if older { project.instead(choice, version) } else { Some(choice) }) else { return Ok(None) };
            return Reader::open(World::new(project, choice), Vec::new()).map(Some);
        }
        Ok(None)
    };
    let Some(new) = open(false)? else { return Ok(None) };
    Ok(Some((new, open(true)?)))
}

/// The version of a crate that the project has, and whether its code is here.
pub fn version(folder: &Path, name: &str) -> Option<(String, bool)> {
    projects(folder, 3).find_map(|project| match project.find(name) {
        Answer::Here(choice) => Some((choice.package.version.clone(), true)),
        Answer::Away(which) => Some((which.split_once(' ')?.1.to_owned(), false)),
        Answer::No => None,
    })
}

/// A copy of a crate that is not installed.
pub fn fetched(dir: &Path, asked: &str, copy: Fetched) -> anyhow::Result<Reader> {
    let (project, choice) = Project::alone(dir).with_context(|| format!("{} has no Cargo.toml that can be read", dir.display()))?;
    let inside = asked.split("::").filter(|part| !part.is_empty()).skip(1).map(str::to_owned).collect();
    Ok(Reader { copy: Some(copy), ..Reader::open(World::new(project, choice), inside)? })
}

/// Whether a crate is here, and then whether the project asks for it itself.
pub fn asks(folder: &Path, asked: &str) -> Option<bool> {
    projects(folder, 2).find_map(|project| if let Answer::Here(choice) = project.find(asked.split("::").next().unwrap_or(asked)) { Some(choice.own || project.asker(&choice).is_some()) } else { None })
}

/// The crates that the project of a folder asks for, with their versions.
pub fn versions(folder: &Path) -> BTreeMap<String, String> {
    projects(folder, 2).next().map(|project| project.asked()).unwrap_or_default()
}

impl Version for Reader {
    fn number(&self) -> String {
        self.world.choice.package.version.clone()
    }

    fn dir(&self) -> PathBuf {
        self.world.choice.package.dir.clone()
    }

    fn told(&mut self, want: &str) -> Told {
        let parts: Vec<String> = want.split("::").map(str::to_owned).collect();
        let mut shown = self.item(want, &parts).map(|hit| hit.shown).unwrap_or_default();
        let mut holder = None;
        if shown.is_empty()
            && let Some((last, owner)) = parts.split_last()
        {
            for route in self.ending(owner) {
                let Target::Entry(at, place) = route.reach.target else { continue };
                holder = holder.or(Some((at, place)));
                shown = self.members((at, place), last, true);
                if !shown.is_empty() {
                    break;
                }
            }
        }
        if shown.is_empty() {
            let last = parts.last().map_or("", String::as_str);
            let krate = self.world.get(self.root);
            let whole = (krate.generated.is_empty() || !krate.package.may_write(last)) && krate.unread.is_empty();
            return match holder {
                Some(of) if whole && self.world.gaps(of, true).is_empty() && self.world.lent(of, last) == (None, Vec::new()) => Told::Gone(close(&self.member_names(of, 0), last)),
                None if whole && !krate.closed.iter().any(|call| facts::stands(&call.mac.tokens, last)) => {
                    let names: BTreeSet<String> = self.routes.iter().filter(|route| !route.reach.hidden).filter_map(|route| route.path.last().cloned()).collect();
                    // The way to it may lead through a crate that is not here.
                    if parts.len() > 1 { Told::Unsure } else { Told::Gone(close(&names, last)) }
                }
                _ => Told::Unsure,
            };
        }
        // It comes from a crate that is not here in the version it needs.
        if shown.iter().any(|one| one.block.lines.first().is_some_and(|line| line.text.starts_with("use ") || line.text.starts_with("pub use "))) {
            return Told::Unsure;
        }
        let outdated = shown.iter().flat_map(|one| one.before.iter().cloned().chain(one.block.lines.iter().take(1).filter_map(|line| line.note.clone()))).find_map(|line| line.trim_start_matches("// ").strip_prefix("deprecated").map(|rest| format!("deprecated{rest}")));
        let types: Vec<(usize, Place)> = shown.iter().flat_map(|one| one.types.clone()).collect();
        let told: HashSet<Place> = shown.iter().filter_map(|one| one.place).collect();
        let behind = self.behind(types, &told).into_iter().filter(|(rank, _)| *rank < 2).map(|(_, place)| self.declare(place, true).block).map(|block| (block.name.clone(), block.lines(FULL, None))).collect();
        Told::Said(Said { own: shown.iter().map(|one| one.block.lines(FULL, None)).collect(), behind, outdated })
    }
}

/// All of a declaration.
const FULL: Measure = Measure { docs: SENTENCE, lines: usize::MAX, wide: 100_000 };

fn unwritten(path: &[String]) -> String {
    path.join("::")
}

impl Reader {
    fn open(world: World, inside: Vec<String>) -> anyhow::Result<Self> {
        let package = world.choice.package.clone();
        let Some(root) = world.open(&package) else { anyhow::bail!("{} {} has no library to use, only programs: {}", package.name, package.version, package.dir.display()) };
        if package.begins().is_some_and(|file| world.get(root).unread.contains(&file)) {
            anyhow::bail!("{} {} begins with a file that cannot be parsed: {}", package.name, package.version, package.dir.display());
        }
        let called = world.choice.called.clone();
        let routes = world.routes(root, &called, false);
        let base = if package.dir.starts_with(&world.project.root) { world.project.root.clone() } else { package.dir.parent().unwrap_or(&package.dir).to_path_buf() };
        let mut out = Self { world, root, called, inside, routes: Vec::new(), ways: HashMap::new(), worded: RefCell::default(), base, shelf: OnceCell::new(), copy: None };
        out.take(routes);
        Ok(out)
    }

    fn take(&mut self, routes: Vec<Route>) {
        self.ways.clear();
        for (at, route) in routes.iter().enumerate().filter(|(_, route)| !route.reach.hidden) {
            let better = |known: usize| self.world.open_to(&routes[known].reach.gates) == Some(false) && self.world.open_to(&route.reach.gates) != Some(false);
            if self.ways.get(&route.reach.target).is_none_or(|known| better(*known)) {
                self.ways.insert(route.reach.target.clone(), at);
            }
        }
        self.routes = routes;
    }

    /// What to say of other versions that other parts of the repository have.
    pub fn parts(&self, folder: &Path, asked: &str) -> String {
        let choice = &self.world.choice;
        if choice.own { String::new() } else { parts::note(folder, Language::Rust, &choice.package.name, &choice.package.version, asked) }
    }

    /// The command. What it finds goes to standard output.
    pub fn look(mut self, wanted: &[String], note: &str) -> ExitCode {
        let mut names = search::asked(wanted, |name| self.plain(name));
        let asked = unwritten(&self.inside);
        let mut module = None;
        if !self.inside.is_empty() {
            let path = [&[self.called.clone()], self.inside.as_slice()].concat();
            module = self.routes.iter().find(|route| route.path == path).and_then(|route| if let Target::Module(at) = route.reach.target { Some((path, at)) } else { None });
            // `tokio::sync::Mutex` is a name, and before other names a place.
            if module.is_none() && names.is_empty() {
                names.push(asked.clone());
            } else if !names.is_empty() {
                names.iter_mut().filter(|name| !search::worded(name)).for_each(|name| *name = format!("{asked}::{name}"));
            }
        }
        let head = self.head() + note;
        let (text, found) = if names.is_empty() { (self.overview(&head, module), true) } else { self.answer(&head, &names) };
        print!("{}", retold(text, self.copy.as_ref(), &self.called));
        // Nothing comes after this, and to take a large tree apart takes time.
        std::mem::forget(self);
        if found { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    /// `Command.arg()`, `clap::Command::arg` and `json!` as they are looked up.
    fn plain(&self, name: &str) -> String {
        let name = name.trim().replace('.', "::");
        let name = name.trim_start_matches("#[").trim_start_matches("derive(").trim_end_matches([')', '(', ']', '!', ';']);
        let own = |first: &str| first == "crate" || plainly(first) == self.called || plainly(first) == plainly(&self.world.choice.package.name);
        let name = name.split_once("::").filter(|(first, _)| own(first)).map_or(name, |(_, rest)| rest);
        // What stands in `<...>` is no part of the name.
        name.split('<').next().unwrap_or(name).trim_matches(':').to_owned()
    }

    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.base).unwrap_or(path).display().to_string()
    }

    fn place(&self, span: proc_macro2::Span) -> String {
        self.world.place(span).map(|(file, line)| format!("{}:{line}", self.shown(&file))).unwrap_or_default()
    }

    fn head(&self) -> String {
        let (project, choice) = (&self.world.project, &self.world.choice);
        let package = &choice.package;
        let mut about: Vec<String> = Vec::new();
        if !package.features().is_empty() {
            let on = self.world.told();
            about.push(format!("features on: {}", if on.is_empty() { "none".into() } else { wide(&on.join(", "), 400) }));
        }
        let guides: Vec<String> = guides::PLACES.iter().chain(&["README.md"]).map(|place| package.dir.join(place)).filter(|path| path.exists()).map(|path| self.shown(&path)).collect();
        if !guides.is_empty() {
            about.push(format!("guides: {}", guides.join(", ")));
        }
        let mut out = format!("{} {}{}\n", package.name, package.version, if about.is_empty() { String::new() } else { format!("  ({})", about.join("; ")) });
        out.extend(self.copy.as_ref().map(|copy| copy.note.as_str()));
        out.push_str(&format!("Files are seen from {}\n", self.base.display()));
        if plainly(&package.name) != choice.called {
            out.push_str(&format!("In code it is called `{}`\n", choice.called));
        }
        match self.status(choice) {
            Some(text) => out.push_str(&format!("{text}\n")),
            None if project.table(choice) == Some("dev-dependencies") => out.push_str("It is one of the dev-dependencies, so only tests, examples and benches can use it\n"),
            None if project.table(choice) == Some("build-dependencies") => out.push_str("It is one of the build-dependencies, so only the build script can use it\n"),
            None => {}
        }
        if choice.guessed {
            out.push_str("No lock file has it yet: this is the newest downloaded version that Cargo.toml allows\n");
        }
        if !choice.others.is_empty() {
            out.push_str(&format!("Also locked, for other crates: {}\n", choice.others.join(", ")));
        }
        let krate = self.world.get(self.root);
        if !krate.generated.is_empty() {
            out.push_str("Its build script writes a part of it, which is not in here\n");
        }
        if !krate.unread.is_empty() {
            out.push_str(&format!("Could not be parsed: {}\n", krate.unread.iter().map(|path| self.shown(path)).collect::<Vec<_>>().join(", ")));
        }
        out
    }

    /// Where the project uses this crate.
    pub fn usage(&self) -> Usage {
        Usage::of(self.copy.as_ref().map_or(&self.world.project.root, |copy| &copy.folder), Language::Rust, &self.called)
    }

    /// Says so when the code that one stands in cannot use the crate yet.
    fn status(&self, choice: &Choice) -> Option<String> {
        let (project, package) = (&self.world.project, &choice.package);
        let add = if choice.own { format!("cargo add {} --path {}", package.name, package.dir.strip_prefix(&project.root).unwrap_or(&package.dir).display()) } else { format!("cargo add {}@{}", package.name, package.version) };
        if self.copy.is_some() {
            return Some(format!("To use it: {add}\nWhat is told below as on or off is so once that was done"));
        }
        let stands = project.stands();
        match (project.asker(choice), stands) {
            (Some(by), Some(here)) if by.id() != here.id() => Some(format!("Cargo.toml of {} does not ask for it, that of {} does. To use it here: {add}", here.name, by.name)),
            (Some(_), _) => None,
            (None, Some(here)) if here.id() == package.id() => Some("It is the crate you are in: from its own files the paths begin with `crate`".into()),
            (None, _) => Some(format!("No Cargo.toml here asks for it{}. To use it: {add}\nWhat is told below as on or off is so once that was done", if choice.own { "" } else { ", it only comes along with another crate" })),
        }
    }

    /// What has to be on for something, and whether it is.
    fn gate(&self, gates: &[(usize, Gate)]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (at, cfg) in gates {
            let package = self.world.package(*at).clone();
            let asked = package.id() == self.world.choice.package.id();
            let of = if asked { String::new() } else { format!(" of {}", package.name) };
            let mut features = Vec::new();
            cfg.features(&mut features);
            let state = self.world.holds(&package, cfg);
            // What a plain build has needs no word.
            if state.is_none() && self.world.likely(&package, cfg) {
                continue;
            }
            let said = cfg.said();
            let line = if features.is_empty() {
                match state {
                    Some(true) => format!("// only with {said}, which holds on this machine"),
                    Some(false) => format!("// NOT on this machine: only with {said}"),
                    None => format!("// only with {said}, which a build script or RUSTFLAGS sets"),
                }
            } else if state == Some(true) {
                let asked = features.iter().any(|name| self.world.switch(&package, name) == Switch::Asked);
                let how = if asked { "on here" } else { "on here only because another crate turns it on: name it in Cargo.toml to be safe" };
                format!("// needs {said}{of}: {how}")
            } else {
                let cures: Vec<String> = features.iter().filter(|name| self.world.switch(&package, name) == Switch::Off).filter_map(|name| self.world.project.cure(&self.world.choice, &package, name)).collect();
                // One of several is enough, unless they are all asked for.
                let few = if matches!(**cfg, Cfg::Any(_)) { &cures[..cures.len().min(1)] } else { &cures[..] };
                let how = if few.is_empty() { String::new() } else { format!(". Turn it on with: cargo add {} --features {}", self.world.choice.package.name, few.join(",")) };
                if state.is_none() { format!("// needs {said}{of}, which is not known here{how}") } else { format!("// NOT USABLE YET: needs {said}{of}, which is off here{how}") }
            };
            if !out.contains(&line) {
                out.push(line);
            }
        }
        // `net` and then `net` or `fs` say the same twice.
        out.truncate(4);
        out
    }

    fn usable(&self, place: Place) -> bool {
        self.ways.contains_key(&Target::Entry(place.0, place.1))
    }

    fn way(&self, place: Place) -> Option<&Route> {
        self.ways.get(&Target::Entry(place.0, place.1)).map(|at| &self.routes[*at])
    }

    /// The routes that end in these names, the ones that work here first.
    fn ending(&self, names: &[String]) -> Vec<&Route> {
        let mut out: Vec<(bool, usize, &Route)> = self.routes.iter().filter(|route| route.path.len() > names.len() && route.path.ends_with(names)).map(|route| (self.world.open_to(&route.reach.gates) == Some(false), route.path.len(), route)).collect();
        out.sort_by_key(|(off, length, _)| (*off, *length));
        out.into_iter().map(|(_, _, route)| route).collect()
    }

    fn find(&mut self, want: &str) -> Hit {
        let parts: Vec<String> = want.split("::").map(str::to_owned).collect();
        if let Some(hit) = self.item(want, &parts) {
            return hit;
        }
        if parts.len() > 1
            && let Some(hit) = self.member(want, &parts)
        {
            return hit;
        }
        // What is hidden, or in a crate that is handed on whole.
        let deep = self.world.routes(self.root, &self.called, true);
        let before = std::mem::take(&mut self.routes);
        self.take(deep);
        let hit = self.item(want, &parts).or_else(|| if parts.len() > 1 { self.member(want, &parts) } else { None });
        if hit.is_none() {
            self.take(before);
        }
        hit.unwrap_or_else(|| self.hidden(want, &parts))
    }

    /// Something that a path leads to.
    fn item(&self, want: &str, parts: &[String]) -> Option<Hit> {
        let found = self.ending(parts);
        let shown = |route: &&&Route| !route.reach.hidden;
        let first = found.iter().find(shown).or(found.first()).copied()?;
        // A trait and the macro that derives it share a path.
        let same: Vec<&Route> = found.iter().filter(|route| route.path == first.path).copied().collect();
        let targets: Vec<&Target> = same.iter().map(|route| &route.reach.target).collect();
        let mut also: Vec<&Route> = found.iter().filter(|route| route.path != first.path && !route.reach.hidden && targets.contains(&&route.reach.target)).copied().collect();
        also.sort_by_key(|route| (!route.path.iter().any(|part| part == "prelude"), route.path.len()));
        let macros = same.iter().all(|route| if let Target::Entry(at, place) = route.reach.target { self.world.entry(at, place, |entry| matches!(entry.node, Node::Derive(..) | Node::Attribute(_) | Node::Call(_)) || matches!(&entry.node, Node::Item(item) if matches!(**item, Item::Macro(_)))) } else { false });
        let mut head = format!("## {want}  use {}", unwritten(&first.path));
        if let Some(other) = also.first() {
            head.push_str(&format!("  (or {})", unwritten(&other.path)));
        }
        if first.reach.hidden {
            head.push_str(": hidden in its documentation, so not meant to be used");
        } else if macros && same.len() == 1 {
            head.push_str(&format!(", or write {}", self.written(first)));
        }
        let mut shown: Vec<Shown> = same.iter().map(|route| self.show(route)).collect();
        // The same name may be another thing at another path.
        let mut others: Vec<String> = Vec::new();
        for route in found.iter().filter(|route| !route.reach.hidden && !targets.contains(&&route.reach.target)) {
            let path = unwritten(&route.path);
            let main = self.ways.get(&route.reach.target).is_some_and(|at| std::ptr::eq(&self.routes[*at], *route));
            // A module that is declared once for each case has all of it twice.
            let twin = matches!(route.reach.target, Target::Entry(at, place) if same.iter().any(|known| matches!(known.reach.target, Target::Entry(to, other) if self.stands((to, other)) == self.stands((at, place)))));
            if main && !twin && !others.contains(&path) {
                others.push(path);
            }
        }
        if !others.is_empty()
            && let Some(first) = shown.first_mut()
        {
            first.before.insert(0, wide(&format!("// other things of this name: {}", others.join(", ")), 300));
        }
        Some(Hit { head, shown, missing: false })
    }

    /// How a macro is written where it is used.
    fn written(&self, route: &Route) -> String {
        let path = unwritten(&route.path);
        let Target::Entry(at, place) = route.reach.target else { return path };
        self.world.entry(at, place, |entry| match &entry.node {
            Node::Derive(..) => format!("#[derive({path})]"),
            Node::Attribute(_) => format!("#[{path}]"),
            _ => format!("{path}!(...)"),
        })
    }

    fn show(&self, route: &Route) -> Shown {
        let gates = self.gate(&route.reach.gates);
        let mut out = match &route.reach.target {
            Target::Entry(at, place) => self.declare((*at, *place), false),
            Target::Module(at) => self.module(*at, &route.path),
            Target::Variant(at, place, name) => self.variant((*at, *place), name),
            Target::Outside(path) => Shown { block: Block { name: route.path.last().cloned().unwrap_or_default(), lines: vec![Line::plain(format!("pub use {path};"))], ..Block::default() }, before: vec![if matches!(path.split("::").next(), Some("std" | "core" | "alloc")) { "// of the standard library" } else { "// handed on from another crate, which was not downloaded" }.into()], ..Shown::default() },
        };
        // The one who hands it on may have more to say about it.
        if let (true, Some(attrs)) = (out.block.doc.is_empty(), &route.reach.attrs) {
            out.block.doc = docs(&self.world, &self.world.get(self.root).package, attrs);
            out.examples = examples(&out.block.doc);
        }
        let at = out.before.len().min(1);
        out.before.splice(at..at, gates);
        out
    }

    /// Paths as code outside the crate has to write them.
    fn outer(&self, text: &str) -> String {
        static OWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[^\w$:])crate::").expect("a valid pattern"));
        static UP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[^\w:])(?:self::)?(?:super::)+").expect("a valid pattern"));
        UP.replace_all(&OWN.replace_all(text, format!("${{1}}{}::", self.called)), "${1}").into_owned()
    }

    fn block(&self, name: &str, doc: String, mut lines: Vec<Line>) -> Block {
        lines.iter_mut().for_each(|line| line.text = self.outer(&line.text));
        Block { name: name.to_owned(), doc, lines, rest: format!("ask for what it has by name, as in `byheart look {} {name}::...`", self.called) }
    }

    /// The file and the line of a declaration.
    fn stands(&self, of: Place) -> String {
        let krate = self.world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        self.place(match &entry.node {
        Node::Item(item) => match &**item {
            Item::Fn(item) => item.sig.ident.span(),
            Item::Struct(item) => item.ident.span(),
            Item::Enum(item) => item.ident.span(),
            Item::Trait(item) => item.ident.span(),
            Item::Type(item) => item.ident.span(),
            Item::Const(item) => item.ident.span(),
            Item::Static(item) => item.ident.span(),
            Item::Union(item) => item.ident.span(),
            Item::Macro(item) => item.ident.as_ref().map_or_else(|| item.span(), |name| name.span()),
            item => item.span(),
        },
        Node::Foreign(item) => item.span(),
        Node::Derive(item, _) | Node::Attribute(item) | Node::Call(item) => item.sig.ident.span(),
        Node::Raw(item) => item.mac.path.span(),
        Node::Module(_) => proc_macro2::Span::call_site(),
    })
    }

    /// A declaration with all that goes with it, or in short when it only
    /// stands behind another one.
    fn declare(&self, of: Place, brief: bool) -> Shown {
        let krate = self.world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let package = &krate.package;
        let doc = docs(&self.world, package, entry.attrs());
        let name = entry.name.as_str();
        let mut out = Shown { place: Some(of), examples: examples(&doc), ..Shown::default() };
        let place = self.stands(of);
        if brief {
            let path = self.way(of).map_or_else(|| format!("{name} (not public)"), |route| unwritten(&route.path));
            out.before.push(format!("// {path}  {place}"));
        } else {
            out.before.push(place);
        }
        if let Some(old) = print::deprecated(&self.world, package, entry.attrs()) {
            out.before.push(format!("// {old}"));
        }
        let mut lines: Vec<Line> = Vec::new();
        match &entry.node {
            Node::Item(item) => match &**item {
                Item::Fn(item) => {
                    lines.push(Line { name: name.to_owned(), ..Line::plain(format!("pub {}", declared(&item.sig))) });
                    out.types = self.world.mentioned(of.0, &item.sig).into_iter().map(|(given, place)| (self.rank(place, given), place)).collect();
                    out.code = self.code(&item.sig, &item.block);
                }
                Item::Const(item) => {
                    lines.push(Line::plain(format!("pub const {}: {} = {};", item.ident, tidy(&item.ty), wide(&tidy(&item.expr), 200))));
                    out.types = self.world.types_in(of.0, &item.ty).into_iter().map(|place| (1, place)).collect();
                }
                Item::Static(item) => {
                    lines.push(Line::plain(format!("pub static {}: {};", item.ident, tidy(&item.ty))));
                    out.types = self.world.types_in(of.0, &item.ty).into_iter().map(|place| (1, place)).collect();
                }
                Item::Type(item) => {
                    lines.push(Line::plain(format!("pub type {}{} = {};", item.ident, tidy(&item.generics), tidy(&item.ty))));
                    out.types = self.world.types_in(of.0, &item.ty).into_iter().map(|place| (0, place)).collect();
                }
                Item::Macro(item) => lines.extend(patterns(name, item.mac.tokens.clone())),
                Item::Trait(item) => self.trait_lines(of, item, brief, &mut lines, &mut out),
                Item::Struct(_) | Item::Enum(_) | Item::Union(_) => self.type_lines(of, item, brief, &mut lines, &mut out),
                item => lines.push(Line::plain(tidy(item))),
            },
            Node::Foreign(item) => match &**item {
                syn::ForeignItem::Fn(item) => lines.push(Line::plain(format!("pub unsafe extern {}", declared(&item.sig)))),
                item => lines.push(Line::plain(tidy(item))),
            },
            Node::Derive(_, reads) => {
                let attributes: Vec<String> = reads.iter().map(|name| format!("#[{name}(...)]")).collect();
                lines.push(Line::plain(format!("#[derive({name})]{}", if attributes.is_empty() { String::new() } else { format!(" // reads the attributes {}", attributes.join(", ")) })));
                out.reads.clone_from(reads);
                let words = self.words(of.0.0);
                if !words.is_empty() && !reads.is_empty() {
                    lines.push(Line::plain(wide(&format!("// words that its source looks for: {}", words.join(", ")), 900)));
                }
            }
            Node::Attribute(_) => {
                lines.push(Line::plain(format!("#[{name}]")));
                let words = self.words(of.0.0);
                if !words.is_empty() {
                    lines.push(Line::plain(wide(&format!("// words that the source of its crate looks for: {}", words.join(", ")), 600)));
                }
            }
            Node::Call(_) => lines.push(Line::plain(format!("{name}!(...)"))),
            Node::Raw(call) => {
                let first = tidy(&call.mac.path);
                out.before.push(format!("// declared inside the macro `{first}!`, which adds to it"));
                lines.extend(self.source(call.mac.span()).into_iter().map(Line::plain));
            }
            Node::Module(_) => {}
        }
        if !brief {
            let gaps = self.world.gaps(of, false);
            if !gaps.is_empty() && matches!(&entry.node, Node::Item(item) if matches!(&**item, Item::Struct(_) | Item::Enum(_) | Item::Union(_) | Item::Trait(_))) {
                lines.push(Line::plain(format!("// {} may write more of it, which is not read in full here", listing(&gaps))));
            }
        }
        out.block = self.block(name, doc, lines);
        out
    }

    /// Options, choices and errors say what one can do; the rest is only used.
    fn rank(&self, place: Place, given: bool) -> usize {
        let krate = self.world.get(place.0.0);
        let entry = &krate.modules[place.0.1].entries[place.1];
        let choice = matches!(&entry.node, Node::Item(item) if matches!(**item, Item::Enum(_)));
        let own = place.0.0 == self.root || self.usable(place);
        match (given, optional(&entry.name) || entry.name.ends_with("Builder") || choice) {
            _ if !own => 2,
            (true, true) => 0,
            _ => 1,
        }
    }

    /// The source of a short function, without its comments.
    fn code(&self, sig: &syn::Signature, block: &syn::Block) -> Option<String> {
        let (file, from) = self.world.place(sig.span())?;
        let to = block.span().end().line;
        let count = to.checked_sub(from)? + 1;
        // Of what a macro wrote, only the name stands in the call.
        let (own, line) = self.world.place(sig.ident.span())?;
        if own != file || !(from..=to).contains(&line) {
            return None;
        }
        if count > BODY || block.stmts.is_empty() {
            return None;
        }
        let text = self.world.text(&file)?;
        let lines: Vec<&str> = text.lines().skip(from - 1).take(count).filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("//")).collect();
        let deep = lines.first()?.len() - lines.first()?.trim_start().len();
        let lines: Vec<&str> = lines.iter().map(|line| line.get(deep..).unwrap_or(line.trim_start())).collect();
        // What only calls another function says nothing.
        lines.iter().all(|line| line.chars().count() <= 300).then(|| format!("// {}:{from}\n{}\n", self.shown(&file), lines.join("\n")))
    }

    /// The lines of a piece of source as they stand there.
    fn source(&self, span: proc_macro2::Span) -> Vec<String> {
        let Some((file, from)) = self.world.place(span) else { return Vec::new() };
        let text = self.world.text(&file).unwrap_or_default();
        let lines: Vec<&str> = text.lines().skip(from - 1).take((span.end().line + 1).saturating_sub(from)).collect();
        let deep = lines.iter().skip(1).filter(|line| !line.trim().is_empty()).map(|line| line.len() - line.trim_start().len()).min().unwrap_or(0);
        lines.iter().enumerate().map(|(at, line)| if at == 0 { line.trim().to_owned() } else { line.get(deep..).unwrap_or_default().to_owned() }).filter(|line| !line.trim().is_empty()).collect()
    }

    /// The struct, enum or union itself, and what it can do.
    fn type_lines(&self, of: Place, item: &Item, brief: bool, lines: &mut Vec<Line>, out: &mut Shown) {
        let world = &self.world;
        let krate = world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let name = entry.name.as_str();
        let traits = world.traits(of, &|place| self.usable(place));
        let made = world.made(of, &traits);
        let bound = |generics: &syn::Generics| generics.where_clause.as_ref().map(|clause| format!(" {}", tidy(clause).trim_end_matches(','))).unwrap_or_default();
        let open = marked(world, &krate.package, entry.attrs(), "non_exhaustive");
        let mut inner: Vec<Place> = Vec::new();
        match item {
            Item::Struct(item) => {
                let (public, private) = fields(world, of.0.0, &item.fields, "  ");
                item.fields.iter().filter(|field| matches!(field.vis, Visibility::Public(_))).for_each(|field| inner.extend(world.types_in(of.0, &field.ty)));
                let head = format!("pub struct {name}{}{}", tidy(&item.generics), bound(&item.generics));
                match &item.fields {
                    syn::Fields::Unit => lines.push(Line::plain(format!("{head};"))),
                    _ if public.is_empty() => lines.push(Line::plain(format!("{head} {{ /* private fields */ }}"))),
                    syn::Fields::Unnamed(list) if private == 0 => lines.push(Line::plain(format!("pub struct {name}{}({}){};", tidy(&item.generics), list.unnamed.iter().map(|field| format!("pub {}", tidy(&field.ty))).collect::<Vec<_>>().join(", "), bound(&item.generics)))),
                    _ => {
                        lines.push(Line::plain(format!("{head} {{")));
                        lines.extend(public);
                        if private > 0 {
                            lines.push(Line::plain("  // and private fields, so it cannot be written as a literal"));
                        }
                        lines.push(Line::plain("}"));
                    }
                }
                if open {
                    lines.push(Line::plain("// #[non_exhaustive]: it cannot be written as a literal"));
                }
            }
            Item::Enum(item) => {
                lines.push(Line::plain(format!("pub enum {name}{}{} {{", tidy(&item.generics), bound(&item.generics))));
                for one in item.variants.iter().filter(|one| !tree::hidden(world, &krate.package, &one.attrs)) {
                    let mut line = line(world, of.0.0, &one.attrs, &one.ident.to_string(), format!("  {},", variant(one)));
                    if one.attrs.iter().any(|attr| attr.path().is_ident("default")) {
                        line.note = Some(line.note.map_or_else(|| "the default".into(), |note| format!("the default; {note}")));
                    }
                    lines.push(line);
                    one.fields.iter().for_each(|field| inner.extend(world.types_in(of.0, &field.ty)));
                }
                lines.push(Line::plain("}"));
                if open {
                    lines.push(Line::plain("// #[non_exhaustive]: a match needs a `_` arm"));
                }
            }
            item => lines.push(Line::plain(tidy(item))),
        }
        inner.into_iter().filter(|place| *place != of).for_each(|place| out.types.push((self.rank(place, true), place)));

        let setters = optional(name) || name.ends_with("Builder");
        // A few methods are told with what they give, many only by name.
        let public = world.impls(of, |one| one.item.trait_.is_none().then(|| one.item.items.iter().filter(|part| matches!(part, ImplItem::Fn(part) if matches!(part.vis, Visibility::Public(_)) && named(&part.sig))).count())).into_iter().sum::<usize>();
        let few = public <= FEW;
        let mut names: Vec<String> = Vec::new();
        let mut old: Vec<Line> = Vec::new();
        let mut off: Vec<(String, Vec<String>)> = Vec::new();
        let mut blocks: Vec<(String, Vec<Line>)> = Vec::new();
        world.impls(of, |one| {
            if one.item.trait_.is_some() || tree::hidden(world, &krate.package, &one.item.attrs) {
                return None;
            }
            let head = format!("impl{} {}{} {{", tidy(&one.item.generics), tidy(&one.item.self_ty), bound(&one.item.generics));
            let whole: Vec<(usize, Gate)> = one.gates.iter().filter(|cfg| !entry.gates.contains(cfg)).map(|cfg| (of.0.0, cfg.clone())).collect();
            let mut own: Vec<Line> = Vec::new();
            for part in &one.item.items {
                let (attrs, vis, text, word) = match part {
                    ImplItem::Fn(part) => (&part.attrs, &part.vis, declared(&part.sig), part.sig.ident.to_string()),
                    ImplItem::Const(part) => (&part.attrs, &part.vis, format!("const {}: {} = {};", part.ident, tidy(&part.ty), wide(&tidy(&part.expr), 80)), part.ident.to_string()),
                    _ => continue,
                };
                if !matches!(vis, Visibility::Public(_)) || tree::conditions(attrs).is_none() || tree::hidden(world, &krate.package, attrs) {
                    continue;
                }
                // Those that are off here are told together.
                let gates: Vec<(usize, Gate)> = whole.iter().cloned().chain(tree::conditions(attrs).into_iter().flatten().map(|gate| (of.0.0, gate))).collect();
                if world.open_to(&gates) != Some(true) && !gates.iter().all(|(_, gate)| world.likely(&krate.package, gate)) {
                    let why = self.gate(&gates).iter().map(|why| why.trim_start_matches("// ")).collect::<Vec<_>>().join("; ");
                    match off.iter_mut().find(|(known, _)| *known == why) {
                        Some((_, names)) => names.push(word),
                        None => off.push((why, vec![word])),
                    }
                    continue;
                }
                let mut line = line(world, of.0.0, attrs, &word, format!("  {text}"));
                if line.note.as_ref().is_some_and(|note| note.contains("deprecated")) {
                    old.push(line);
                    continue;
                }
                let starts = matches!(part, ImplItem::Fn(part) if !named(&part.sig));
                if brief && !setters && !starts && few {
                    line.doc.clear();
                } else if brief && !setters && !starts {
                    names.push(word);
                    continue;
                }
                if let ImplItem::Fn(part) = part {
                    let types = world.mentioned((of.0.0, one.module), &part.sig).into_iter().filter(|(_, place)| *place != of);
                    // How it is made matters more than what it can do later.
                    out.types.extend(types.map(|(given, place)| if starts { (self.rank(place, given), place) } else { (self.rank(place, given).max(if given { 1 } else { 2 }), place) }));
                }
                own.push(line);
            }
            if !own.is_empty() {
                match blocks.iter_mut().find(|(known, _)| *known == head) {
                    Some((_, lines)) => lines.extend(own),
                    None => blocks.push((head, own)),
                }
            }
            None::<()>
        });
        // The way in comes first, whatever block it is in.
        blocks.sort_by_key(|(_, lines)| !lines.iter().any(|line| line.name == "new" || line.name == "builder"));
        for (head, own) in blocks {
            lines.push(Line::plain(head));
            lines.extend(own);
            lines.push(Line::plain("}"));
        }
        if !names.is_empty() {
            lines.push(Line::plain(wide(&format!("// methods: {}", names.join(", ")), 400)));
        }
        for (why, names) in off.iter().filter(|_| !brief) {
            lines.push(Line::plain(wide(&format!("// {}: {why}", names.join(", ")), 600)));
        }
        if !old.is_empty() && !brief {
            lines.push(Line::plain(wide(&format!("// deprecated: {}", old.iter().map(|line| line.note.as_deref().and_then(|note| note.split_once("deprecated: ")).map_or_else(|| line.name.clone(), |(_, note)| format!("{} ({note})", line.name))).collect::<Vec<_>>().join(", ")), 900)));
        }
        if !made.is_empty() {
            out.before.push(wide(&format!("// made with: {}", made.join("; ")), 400));
        }
        let usable = |place: Place| self.usable(place);
        // A choice is written as it is, and needs no one to give it.
        if !(brief && matches!(item, Item::Enum(_))) {
            let (mut comes, goes) = world.flows(of, &usable);
            comes.retain(|way| !matches!(item, Item::Enum(_)) && (made.is_empty() || way.contains("Builder::")));
            if !comes.is_empty() {
                out.before.push(self.outer(&format!("// comes from: {}", comes.join("; "))));
            }
            if !goes.is_empty() && (!brief || made.is_empty()) {
                out.before.push(self.outer(&format!("// goes into: {}", goes.join("; "))));
            }
        }
        // What one can do with a value that another function gave.
        const USED: &[&str] = &["Iterator", "IntoIterator", "Future", "Stream", "Sink", "Read", "Write", "BufRead", "Seek", "AsyncRead", "AsyncWrite", "Deref", "Error"];
        // How it is made was told already.
        let told = |said: &str| said.starts_with("From<") || said.starts_with("FromStr") || said == "Default";
        let traits: Vec<&str> = traits.iter().map(String::as_str).filter(|said| !brief || USED.contains(&said.split(['<', ' ']).next().unwrap_or(said))).filter(|said| made.is_empty() || !told(said)).collect();
        let (off, on): (Vec<&str>, Vec<&str>) = traits.into_iter().partition(|said| said.contains(" (only with "));
        if !on.is_empty() {
            out.before.push(wide(&format!("// has: {}", self.outer(&on.join(", "))), LIST));
        }
        // Those behind the same feature are told together.
        let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
        for (name, when) in off.iter().filter_map(|said| said.split_once(" (only with ")) {
            match groups.iter_mut().find(|(known, _)| *known == when) {
                Some((_, names)) => names.push(name),
                None => groups.push((when, vec![name])),
            }
        }
        for (when, names) in groups.iter().take(4) {
            out.before.push(wide(&format!("// off here, only with {}: {}", when.trim_end_matches(')'), names.join(", ")), LIST / 2));
        }
        if !brief
            && let Some(inner) = world.beneath(of)
        {
            let called = world.entry(inner.0, inner.1, |entry| entry.name.clone());
            out.before.push(format!("// with Deref, the methods of {called} work on it, too"));
            out.types.push((1, inner));
        }
    }

    /// A trait: what one has to write, then what comes with it.
    fn trait_lines(&self, of: Place, item: &syn::ItemTrait, brief: bool, lines: &mut Vec<Line>, out: &mut Shown) {
        let world = &self.world;
        let krate = world.get(of.0.0);
        let supers = if item.supertraits.is_empty() { String::new() } else { format!(": {}", tidy(&item.supertraits)) };
        let clause = item.generics.where_clause.as_ref().map(|clause| format!(" {}", tidy(clause).trim_end_matches(','))).unwrap_or_default();
        lines.push(Line::plain(format!("pub {}trait {}{}{supers}{clause} {{", if item.unsafety.is_some() { "unsafe " } else { "" }, item.ident, tidy(&item.generics))));
        let (mut needed, mut given): (Vec<Line>, Vec<Line>) = (Vec::new(), Vec::new());
        for part in &item.items {
            let (attrs, text, name, free) = match part {
                TraitItem::Type(part) => (&part.attrs, format!("  {}", tidy(strip(part.clone()))), part.ident.to_string(), part.default.is_some()),
                TraitItem::Const(part) => (&part.attrs, format!("  const {}: {}{};", part.ident, tidy(&part.ty), part.default.as_ref().map(|(_, value)| format!(" = {}", wide(&tidy(value), 80))).unwrap_or_default()), part.ident.to_string(), part.default.is_some()),
                TraitItem::Fn(part) => {
                    let rank = if part.default.is_none() { 1 } else { 2 };
                    out.types.extend(world.mentioned(of.0, &part.sig).into_iter().filter(|(_, place)| *place != of).map(|(given, place)| (self.rank(place, given).max(rank), place)));
                    (&part.attrs, format!("  {}", declared(&part.sig)), part.sig.ident.to_string(), part.default.is_some())
                }
                _ => continue,
            };
            if tree::conditions(attrs).is_none() || tree::hidden(world, &krate.package, attrs) {
                continue;
            }
            let line = line(world, of.0.0, attrs, &name, text);
            if free { given.push(line) } else { needed.push(line) }
        }
        // Of two that stand in for each other, the one that is there counts.
        let twin = |line: &Line, all: &[Line]| line.note.as_ref().is_some_and(|note| note.contains("OFF here")) && all.iter().filter(|other| other.name == line.name).count() > 1;
        for list in [&mut needed, &mut given] {
            let off: Vec<bool> = list.iter().map(|line| twin(line, list)).collect();
            let mut off = off.into_iter();
            list.retain(|_| !off.next().unwrap_or(false));
        }
        let count = needed.len();
        lines.append(&mut needed);
        if !given.is_empty() {
            if brief && !optional(&item.ident.to_string()) {
                lines.push(Line::plain(wide(&format!("  // comes with it: {}", given.iter().map(|line| line.name.as_str()).collect::<Vec<_>>().join(", ")), 400)));
            } else {
                lines.push(Line::plain(if count == 0 { "  // nothing has to be written, all of this comes with it:" } else { "  // comes with it:" }));
                lines.append(&mut given);
            }
        }
        lines.push(Line::plain("}"));
        if brief {
            return;
        }
        let havers = world.havers(of);
        if !havers.is_empty() {
            out.before.push(wide(&format!("// had by: {}", havers.join(", ")), LIST));
        }
        out.types.extend(world.own_traits(of).into_iter().map(|place| (1, place)));
    }

    /// The words that the source of a crate of macros compares attributes with.
    fn words(&self, at: usize) -> Vec<String> {
        // One answer says them once.
        if !self.worded.borrow_mut().insert(at) {
            return Vec::new();
        }
        static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:is_ident\(|Symbol\(|== |custom_keyword!\()"?([a-z][a-z0-9_]*)"?\)|== "([a-z][a-z0-9_]*)"|(?m:^)\s*(?:Some\()?"([a-z][a-z0-9_]*)"\)?(?: \| "[a-z0-9_]+")* =>"#).expect("a valid pattern"));
        let krate = self.world.get(at);
        let files: BTreeSet<&Path> = krate.modules.iter().map(|module| module.source.as_path()).collect();
        let mut out: BTreeSet<String> = BTreeSet::new();
        for text in files.into_iter().filter_map(|file| self.world.text(file)) {
            out.extend(WORDS.captures_iter(&text).filter_map(|hit| hit.get(1).or(hit.get(2)).or(hit.get(3))).map(|word| word.as_str().to_owned()));
        }
        // These belong to the language.
        const OWN: &[&str] = &["allow", "bool", "cfg", "cfg_attr", "crate", "derive", "deny", "doc", "f32", "f64", "forbid", "i128", "i16", "i32", "i64", "i8", "isize", "must_use", "self", "str", "test", "u128", "u16", "u32", "u64", "u8", "usize", "warn"];
        out.into_iter().filter(|word| !OWN.contains(&word.as_str())).collect()
    }

    fn variant(&self, of: Place, name: &str) -> Shown {
        let krate = self.world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let mut out = Shown::default();
        let Node::Item(item) = &entry.node else { return out };
        let Item::Enum(item) = &**item else { return out };
        let Some(one) = item.variants.iter().find(|one| one.ident == name) else { return out };
        out.before = vec![self.place(one.ident.span()), format!("// a case of the enum {}", entry.name)];
        out.types = one.fields.iter().flat_map(|field| self.world.types_in(of.0, &field.ty)).map(|place| (self.rank(place, true), place)).collect();
        let line = line(&self.world, of.0.0, &one.attrs, name, format!("{}::{}", entry.name, variant(one)));
        out.block = self.block(name, line.doc.clone(), vec![Line { doc: String::new(), ..line }]);
        out
    }

    /// What a module has, the functions with their signatures.
    fn module(&self, at: At, path: &[String]) -> Shown {
        let krate = self.world.get(at.0);
        let module = &krate.modules[at.1];
        let doc = docs(&self.world, &krate.package, &module.attrs);
        let mut lines = Vec::new();
        for (name, found) in self.world.public(at).iter() {
            for reach in found.iter().filter(|reach| !reach.hidden) {
                let Target::Entry(at, place) = reach.target else { continue };
                let krate = self.world.get(at.0);
                let entry = &krate.modules[at.1].entries[place];
                if let Node::Item(item) = &entry.node
                    && let Item::Fn(item) = &**item
                {
                    lines.push(line(&self.world, at.0, &item.attrs, name, format!("pub {}", declared(&item.sig))));
                }
            }
        }
        lines.extend(self.listed(at, usize::MAX).lines().filter(|line| !line.starts_with("  functions: ")).map(|line| Line::plain(line.trim_start())));
        let before = vec![format!("{}:{}", self.shown(&module.source), module.line), format!("// a module: ask for what it has with byheart look {} <names>", unwritten(path))];
        Shown { before, examples: examples(&doc), block: self.block(path.last().map(String::as_str).unwrap_or_default(), doc, lines), ..Shown::default() }
    }

    /// `Command::arg`, `AsyncReadExt::read`, `Config::limit`
    fn member(&self, want: &str, parts: &[String]) -> Option<Hit> {
        let (last, owner) = parts.split_last()?;
        let routes: Vec<&Route> = self.ending(owner).into_iter().filter(|route| matches!(route.reach.target, Target::Entry(..))).collect();
        let mut fallback = None;
        for route in &routes {
            let Target::Entry(at, place) = route.reach.target else { continue };
            let (from, gates) = (unwritten(&route.path), self.gate(&route.reach.gates));
            let mut shown = self.members((at, place), last, true);
            if !shown.is_empty() {
                shown.iter_mut().for_each(|one| { let at = one.before.len().min(1); one.before.splice(at..at, gates.clone()); });
                return Some(Hit { head: format!("## {want}  use {from}"), shown, missing: false });
            }
            fallback = fallback.or(Some((from, (at, place))));
        }
        let (from, of) = fallback?;
        let names = self.member_names(of, 0);
        let near = close(&names, last);
        let same = near.first().filter(|name| name.to_lowercase() == last.to_lowercase() || name.replace('_', "") == last.replace('_', "")).cloned();
        if let Some(name) = same {
            return Some(Hit { head: format!("## {want}: it is `{name}`, use {from}"), shown: self.members(of, &name, true), missing: false });
        }
        let private = self.members(of, last, false);
        if !private.is_empty() {
            return Some(Hit { head: format!("## {want}  use {from}: private, so only to read"), shown: private, missing: false });
        }
        let (gives, lent) = self.world.lent(of, last);
        if let Some(gives) = gives {
            return Some(Hit { head: format!("## {want}: it has this from the trait {gives}. The type: use {from}"), shown: Vec::new(), missing: false });
        }
        let all = if names.is_empty() { String::new() } else { format!(". There are: {}", names.iter().take(120).cloned().collect::<Vec<_>>().join(", ")) };
        // What was not read in full cannot be denied.
        let gaps = self.world.gaps(of, true);
        let owner = owner.join("::");
        let unseen = if gaps.is_empty() {
            format!("not declared here. {owner} also has what comes with {}, which is not listed", lent.iter().take(8).cloned().collect::<Vec<_>>().join(", "))
        } else {
            format!("not seen in {owner}, but it may be there: {} can write it, which is not read in full here. Search for it in the source before you decide", listing(&gaps))
        };
        let gapless = gaps.is_empty() && lent.is_empty();
        let held = self.holders(last);
        if !held.is_empty() && near.is_empty() {
            return Some(Hit { head: if gapless { format!("## {want}: not a member of that{all}. A member of") } else { format!("## {want}: {unseen}{all}. It is a member of") }, shown: held, missing: false });
        }
        let first = near.first().map(|name| self.members(of, name, true)).unwrap_or_default();
        let what = if gapless { "no such member" } else { &unseen };
        let head = if near.is_empty() { format!("## {want}: {what}{all}") } else { format!("## {want}: {what}. Close: {}. This is {}", near.join(", "), near[0]) };
        Some(Hit { head, shown: first, missing: true })
    }

    /// What a type or a trait has under a name.
    fn members(&self, of: Place, name: &str, public: bool) -> Vec<Shown> {
        self.members_from(of, name, public, 0)
    }

    fn members_from(&self, of: Place, name: &str, public: bool, depth: usize) -> Vec<Shown> {
        let world = &self.world;
        let krate = world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let owner = entry.name.as_str();
        let mut out: Vec<Shown> = Vec::new();
        let seen = |vis: &Visibility| matches!(vis, Visibility::Public(_)) == public;
        // One line, and what is needed to understand it.
        let one = |span: proc_macro2::Span, attrs: &[syn::Attribute], text: String, more: Vec<String>| {
            // What was asked for by name says on its own line what it needs.
            let own: Vec<(usize, Gate)> = tree::conditions(attrs).into_iter().flatten().map(|gate| (of.0.0, gate)).collect();
            let attrs: Vec<syn::Attribute> = attrs.iter().filter(|attr| !attr.path().is_ident("cfg")).cloned().collect();
            let line = line(world, of.0.0, &attrs, name, text);
            let doc = line.doc.clone();
            let before = [vec![self.place(span)], self.gate(&own), more].concat();
            Shown { before, examples: examples(&doc), block: self.block(&format!("{owner}::{name}"), doc, vec![Line { doc: String::new(), ..line }]), ..Shown::default() }
        };
        let method = |at: At, sig: &syn::Signature, attrs: &[syn::Attribute], body: Option<&syn::Block>, more: Vec<String>| {
            let mut shown = one(sig.ident.span(), attrs, declared(sig), more);
            shown.types = world.mentioned(at, sig).into_iter().filter(|(_, place)| *place != of).map(|(given, place)| (self.rank(place, given), place)).collect();
            shown.code = body.and_then(|body| self.code(sig, body));
            shown
        };
        if let Node::Item(item) = &entry.node {
            match &**item {
                Item::Struct(item) => for field in item.fields.iter().filter(|field| field.ident.as_ref().is_some_and(|ident| ident == name) && seen(&field.vis)) {
                    let mut shown = one(field.span(), &field.attrs, format!("{name}: {},", tidy(&field.ty)), vec![format!("// a field of {owner}")]);
                    shown.types = world.types_in(of.0, &field.ty).into_iter().map(|place| (self.rank(place, true), place)).collect();
                    out.push(shown);
                },
                Item::Enum(item) if public && item.variants.iter().any(|one| one.ident == name) => out.push(self.variant(of, name)),
                Item::Trait(item) if public => for part in &item.items {
                    match part {
                        TraitItem::Fn(part) if part.sig.ident == name => out.push(method(of.0, &part.sig, &part.attrs, part.default.as_ref(), vec![format!("// in the trait {owner}, which has to be in scope: use {}{}", self.path_of(of), if part.default.is_some() { "" } else { ". Who has the trait has to write it" })])),
                        TraitItem::Type(part) if part.ident == name => out.push(one(part.ident.span(), &part.attrs, tidy(strip(part.clone())), Vec::new())),
                        TraitItem::Const(part) if part.ident == name => out.push(one(part.ident.span(), &part.attrs, tidy(part), Vec::new())),
                        _ => {}
                    }
                },
                _ => {}
            }
        }
        let mut from_traits: Vec<Shown> = Vec::new();
        world.impls(of, |block| {
            let head = format!("impl{} {}{}", tidy(&block.item.generics), tidy(&block.item.self_ty), block.item.generics.where_clause.as_ref().map(|clause| format!(" {}", tidy(clause).trim_end_matches(','))).unwrap_or_default());
            let gates: Vec<(usize, Gate)> = block.gates.iter().filter(|cfg| !entry.gates.contains(cfg)).map(|cfg| (of.0.0, cfg.clone())).collect();
            let mut more = self.gate(&gates);
            if head.contains(':') || head.contains(" for ") {
                more.push(format!("// in {head}"));
            }
            for part in &block.item.items {
                match (part, &block.item.trait_) {
                    (ImplItem::Fn(part), None) if part.sig.ident == name && seen(&part.vis) => out.push(method((of.0.0, block.module), &part.sig, &part.attrs, Some(&part.block), more.clone())),
                    (ImplItem::Const(part), None) if part.ident == name && seen(&part.vis) => out.push(one(part.ident.span(), &part.attrs, format!("const {name}: {} = {};", tidy(&part.ty), wide(&tidy(&part.expr), 200)), more.clone())),
                    (ImplItem::Fn(part), Some((_, path, _))) if public && part.sig.ident == name => from_traits.push(method((of.0.0, block.module), &part.sig, &part.attrs, Some(&part.block), [more.clone(), vec![format!("// from the trait {}", tidy(path))]].concat())),
                    _ => {}
                }
            }
            None::<()>
        });
        if out.is_empty() {
            out = from_traits;
        }
        if out.is_empty() && public && depth < 3 {
            let above: Vec<Place> = world.own_traits(of).into_iter().chain(world.beneath(of)).filter(|place| *place != of).collect();
            out = above.into_iter().map(|place| self.members_from(place, name, true, depth + 1)).find(|found| !found.is_empty()).unwrap_or_default();
        }
        // A trait that every such type has brings methods, too.
        if out.is_empty() && public && depth == 0 {
            out = self.extensions(of, name);
        }
        out.truncate(4);
        out
    }

    fn path_of(&self, of: Place) -> String {
        self.way(of).map_or_else(|| self.world.entry(of.0, of.1, |entry| format!("{} (not public)", entry.name)), |route| unwritten(&route.path))
    }

    /// The method of a trait that is there for every type of a kind.
    fn extensions(&self, of: Place, name: &str) -> Vec<Shown> {
        let krate = self.world.get(self.root);
        let mut out = Vec::new();
        let is_trait = self.world.entry(of.0, of.1, |entry| matches!(&entry.node, Node::Item(item) if matches!(**item, Item::Trait(_))));
        for (at, module) in krate.modules.iter().enumerate().filter(|_| !is_trait) {
            for (place, entry) in module.entries.iter().enumerate() {
                let place = ((self.root, at), place);
                if matches!(&entry.node, Node::Item(item) if matches!(&**item, Item::Trait(item) if item.items.iter().any(|part| matches!(part, TraitItem::Fn(part) if part.sig.ident == name)))) && self.usable(place) {
                    let whom: Vec<String> = self.world.havers(place).into_iter().filter(|haver| haver.starts_with("every ")).collect();
                    if let Some(whom) = whom.first() {
                        let mut shown = self.members_from(place, name, true, 1);
                        shown.iter_mut().for_each(|one| one.before.push(format!("// not a method of the type itself, but there for {whom}")));
                        out.extend(shown);
                    }
                }
            }
        }
        out
    }

    /// The names one can write behind a type or a trait.
    fn member_names(&self, of: Place, depth: usize) -> BTreeSet<String> {
        let krate = self.world.get(of.0.0);
        let mut out = BTreeSet::new();
        if let Node::Item(item) = &krate.modules[of.0.1].entries[of.1].node {
            match &**item {
                Item::Struct(item) => out.extend(item.fields.iter().filter(|field| matches!(field.vis, Visibility::Public(_))).filter_map(|field| field.ident.as_ref()).map(ToString::to_string)),
                Item::Enum(item) => out.extend(item.variants.iter().map(|one| one.ident.to_string())),
                Item::Trait(item) => out.extend(item.items.iter().filter_map(|part| match part {
                    TraitItem::Fn(part) => Some(part.sig.ident.to_string()),
                    TraitItem::Type(part) => Some(part.ident.to_string()),
                    TraitItem::Const(part) => Some(part.ident.to_string()),
                    _ => None,
                })),
                _ => {}
            }
        }
        self.world.impls(of, |one| {
            out.extend(one.item.items.iter().filter(|_| one.item.trait_.is_none()).filter_map(|part| match part {
                ImplItem::Fn(part) if matches!(part.vis, Visibility::Public(_)) && !tree::hidden(&self.world, &krate.package, &part.attrs) => Some(part.sig.ident.to_string()),
                ImplItem::Const(part) if matches!(part.vis, Visibility::Public(_)) => Some(part.ident.to_string()),
                _ => None,
            }));
            None::<()>
        });
        if depth < 2 {
            self.world.own_traits(of).into_iter().chain(self.world.beneath(of)).filter(|place| *place != of).for_each(|place| out.extend(self.member_names(place, depth + 1)));
        }
        out
    }

    /// The public types and traits that have a member of this name.
    fn holders(&self, name: &str) -> Vec<Shown> {
        let mut out: Vec<Shown> = Vec::new();
        let mut seen: HashSet<Place> = HashSet::new();
        // Asking each type for all it has would take long in a large crate.
        let krates: BTreeSet<usize> = self.ways.keys().filter_map(|target| if let Target::Entry(at, _) = target { Some(at.0) } else { None }).collect();
        let mut places: Vec<Place> = Vec::new();
        for at in krates {
            let krate = self.world.get(at);
            for one in krate.impls.iter().filter(|one| one.item.trait_.is_none() && one.item.items.iter().any(|part| matches!(part, ImplItem::Fn(part) if part.sig.ident == name && matches!(part.vis, Visibility::Public(_))))) {
                places.extend(self.world.types_in((at, one.module), &one.item.self_ty).into_iter().take(1));
            }
            for (module, inside) in krate.modules.iter().enumerate() {
                for (place, entry) in inside.entries.iter().enumerate() {
                    let has = matches!(&entry.node, Node::Item(item) if match &**item {
                        Item::Struct(item) => item.fields.iter().any(|field| field.ident.as_ref().is_some_and(|ident| ident == name) && matches!(field.vis, Visibility::Public(_))),
                        Item::Enum(item) => item.variants.iter().any(|one| one.ident == name),
                        Item::Trait(item) => item.items.iter().any(|part| matches!(part, TraitItem::Fn(part) if part.sig.ident == name)),
                        _ => false,
                    });
                    if has {
                        places.push(((at, module), place));
                    }
                }
            }
        }
        places.retain(|place| self.usable(*place) && seen.insert(*place));
        places.sort_by_key(|place| self.way(*place).map_or(usize::MAX, |route| route.path.len()));
        for place in places.into_iter().take(4) {
            for mut shown in self.members_from(place, name, true, 3).into_iter().take(1) {
                let at = shown.before.len().min(1);
                shown.before.insert(at, format!("// of {}", self.path_of(place)));
                out.push(shown);
            }
        }
        out
    }

    /// Something that no path leads to under this name.
    fn hidden(&self, want: &str, parts: &[String]) -> Hit {
        let name = self.world.choice.package.name.clone();
        if let [one] = parts {
            let held = self.holders(one);
            if !held.is_empty() {
                return Hit { head: format!("## {want}: nothing of {name} by itself, but a member of"), shown: held, missing: false };
            }
            if self.world.choice.package.features().contains(one) {
                let on = self.world.switch(&self.world.choice.package, one) != Switch::Off;
                let list = self.world.choice.package.manifest["features"][one.as_str()].as_array().map(|list| list.iter().filter_map(|value| value.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                let how = if on { "on here".to_owned() } else { format!("off here. Turn it on with: cargo add {name} --features {one}") };
                return Hit { head: format!("## {want}: a feature, {how}{}", if list.is_empty() { String::new() } else { format!("\n// it turns on: {list}") }), shown: Vec::new(), missing: false };
            }
        }
        // It may be there, but only for the crate itself.
        let last = parts.last().cloned().unwrap_or_default();
        let mut own: Vec<Shown> = Vec::new();
        let krate = self.world.get(self.root);
        for (at, module) in krate.modules.iter().enumerate() {
            for (place, entry) in module.entries.iter().enumerate().filter(|(_, entry)| parts.len() == 1 && entry.name == last && !matches!(entry.node, Node::Module(_))) {
                let place = ((self.root, at), place);
                let mut shown = self.declare(place, false);
                shown.before.push(if entry.seen == Seen::All { "// `pub`, but in a module that is not".into() } else { "// not `pub`".to_owned() });
                own.push(shown);
            }
        }
        own.truncate(2);
        let names: BTreeSet<String> = self.routes.iter().filter(|route| !route.reach.hidden).filter_map(|route| route.path.last().cloned()).collect();
        let near = close(&names, &last);
        let near: Vec<String> = near.iter().filter_map(|name| self.routes.iter().filter(|route| !route.reach.hidden && route.path.last() == Some(name)).min_by_key(|route| route.path.len())).map(|route| unwritten(&route.path)).collect();
        let near = if near.is_empty() { String::new() } else { format!(". Close: {}", near.join(", ")) };
        if !own.is_empty() {
            return Hit { head: format!("## {want}: declared in {name}, but code outside cannot use it{near}"), shown: own, missing: false };
        }
        let made = if !krate.generated.is_empty() && krate.package.may_write(&last) { ". It may be in the part that its build script writes" } else { "" };
        let calls: BTreeSet<String> = krate.closed.iter().filter(|call| facts::stands(&call.mac.tokens, &last)).map(|call| format!("{}!", tidy(&call.mac.path))).collect();
        if !calls.is_empty() {
            let calls: Vec<String> = calls.into_iter().collect();
            return Hit { head: format!("## {want}: not seen in {name}, but it may be there: it stands in a call of {}, which is not read in full here. Search for it in the source before you decide{near}", listing(&calls)), shown: Vec::new(), missing: true };
        }
        let head = match self.copy.as_ref().and_then(|_| fetch::elsewhere(&self.world.lost(self.root), "crate")) {
            Some(lost) => format!("## {want}: not seen in {name}{near}{made}{lost}"),
            None => format!("## {want}: not in {name}{near}{made}"),
        };
        Hit { head, shown: Vec::new(), missing: true }
    }

    /// Everything about the asked names, and whether there was any of it.
    fn answer(&mut self, head: &str, names: &[String]) -> (String, bool) {
        let mut pieces: Vec<Piece<Block>> = Vec::new();
        let mut any = false;
        let mut told: HashSet<Place> = HashSet::new();
        let mut types: Vec<(usize, Place)> = Vec::new();
        let (mut samples, mut bodies): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut files: BTreeSet<PathBuf> = BTreeSet::new();
        // What a derive reads is explained under a title of its own.
        let mut titles: Vec<String> = Vec::new();
        for want in names {
            if search::worded(want) {
                let (head, found) = self.task(want);
                any |= found;
                pieces.push(Piece { name: want.clone(), head, parts: Vec::new(), asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
                continue;
            }
            let mut hit = self.find(want);
            if let Some(line) = Some(&hit).filter(|hit| hit.missing).and_then(|hit| self.alike(want, &hit.head)) {
                hit.head.push_str(&format!("\n{line}"));
            }
            any |= !hit.missing;
            let mut parts = Vec::new();
            for shown in hit.shown {
                if let Some(place) = shown.place {
                    files.insert(self.world.get(place.0.0).modules[place.0.1].source.clone());
                    if !told.insert(place) {
                        parts.push(Part { before: vec!["The same as above".into()], found: Block::default() });
                        continue;
                    }
                }
                types.extend(shown.types);
                titles.extend(shown.reads.iter().map(|name| format!("{}{} Attributes", name[..1].to_uppercase(), &name[1..])));
                let last = want.rsplit("::").next().unwrap_or(want);
                if let Some(best) = best(&shown.examples, last) {
                    let sample = format!("// {want}\n{best}\n");
                    if !samples.iter().any(|known| known.ends_with(&format!("\n{best}\n"))) {
                        samples.push(sample);
                    }
                }
                shown.code.into_iter().for_each(|code| if !bodies.contains(&code) { bodies.push(code) });
                parts.push(Part { before: shown.before, found: shown.block });
            }
            pieces.push(Piece { name: want.clone(), head: format!("\n{}\n", hit.head), parts, asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
        }
        // What belongs to another crate has an answer of its own.
        let ours: HashSet<usize> = self.ways.keys().filter_map(|target| if let Target::Entry(at, _) = target { Some(at.0) } else { None }).collect();
        let (behind, foreign): (Vec<_>, Vec<_>) = self.behind(types, &told).into_iter().partition(|(_, place)| ours.contains(&place.0.0));
        let foreign: Vec<String> = foreign.into_iter().map(|(_, place)| format!("{} (of {})", self.world.entry(place.0, place.1, |entry| entry.name.clone()), self.world.get(place.0.0).package.name)).collect();
        let mut title = "\n## types used above\n".to_owned();
        if !foreign.is_empty() {
            title.push_str(&wide(&format!("// of other crates, which can be asked about, too: {}", foreign.join(", ")), 400));
            title.push('\n');
            if behind.is_empty() {
                pieces.push(Piece { name: String::new(), head: std::mem::take(&mut title), parts: vec![Part { before: Vec::new(), found: Block::default() }], asked: false, rank: 0, measure: Measure { docs: SENTENCE, lines: USED_LINES, wide: 400 }, named: false });
            }
        }
        for (rank, place) in behind {
            let shown = self.declare(place, true);
            let head = std::mem::take(&mut title);
            pieces.push(Piece { name: shown.block.name.clone(), head, parts: vec![Part { before: shown.before, found: shown.block }], asked: false, rank, measure: Measure { docs: SENTENCE, lines: USED_LINES, wide: 400 }, named: false });
        }
        let documents = self.documents(&files);
        let names: Vec<String> = names.iter().filter(|name| !search::worded(name)).cloned().collect();
        let guides = guides::sections(&documents, &[names.as_slice(), titles.as_slice()].concat(), |path| self.shown(path));
        (fit(head, &self.called, pieces, &guides, &[("how this project uses it", self.usage().shown(&names)), ("examples from its docs", samples), ("how it is written", bodies)], match &self.copy { _ if names.is_empty() => "", Some(_) => fetch::ENOUGH, None => ENOUGH }), any)
    }

    /// The types behind the asked ones, each once and those that matter first,
    /// with what the options among them take.
    fn behind(&self, types: Vec<(usize, Place)>, told: &HashSet<Place>) -> Vec<(usize, Place)> {
        let mut out: Vec<(usize, Place)> = Vec::new();
        let add = |out: &mut Vec<(usize, Place)>, rank: usize, place: Place| {
            // A trait that no one can name is only there to keep others out.
            let closed = !self.usable(place) && self.world.entry(place.0, place.1, |entry| matches!(&entry.node, Node::Item(item) if matches!(**item, Item::Trait(_))));
            if told.contains(&place) || closed && place.0.0 == self.root {
                return;
            }
            match out.iter_mut().find(|(_, known)| *known == place) {
                Some(known) => known.0 = known.0.min(rank),
                None => out.push((rank, place)),
            }
        };
        types.into_iter().for_each(|(rank, place)| add(&mut out, rank, place));
        for (rank, place) in out.clone().into_iter().filter(|(rank, _)| *rank < 2) {
            let krate = self.world.get(place.0.0);
            let entry = &krate.modules[place.0.1].entries[place.1];
            if let Node::Item(item) = &entry.node {
                let inner: Vec<Place> = match &**item {
                    Item::Struct(item) => item.fields.iter().filter(|field| matches!(field.vis, Visibility::Public(_))).flat_map(|field| self.world.types_in(place.0, &field.ty)).collect(),
                    Item::Enum(item) => item.variants.iter().flat_map(|one| &one.fields).flat_map(|field| self.world.types_in(place.0, &field.ty)).collect(),
                    Item::Type(item) => self.world.types_in(place.0, &item.ty),
                    _ => Vec::new(),
                };
                inner.into_iter().for_each(|inner| add(&mut out, if rank == 0 && self.rank(inner, true) == 0 { 1 } else { 2 }, inner));
            }
        }
        out.sort_by_key(|(rank, _)| *rank);
        // More of them would not be shown anyway.
        out.truncate(40);
        out
    }

    /// The guides of the crate, its examples, and what its modules say about
    /// themselves. `used` are the files that the asked names are in.
    fn documents(&self, used: &BTreeSet<PathBuf>) -> Vec<Document> {
        let mut out = guides::documents(&self.world.choice.package.dir);
        let krate = self.world.get(self.root);
        let files: BTreeSet<PathBuf> = krate.modules.iter().map(|module| module.source.clone()).chain(used.iter().cloned()).collect();
        for path in files {
            let Some(text) = self.world.text(&path).filter(|text| text.contains("//!")) else { continue };
            // The lines keep their numbers.
            let mut code = false;
            let mut own = String::new();
            for line in text.lines() {
                let line = line.trim_start().strip_prefix("//!").map(|line| line.strip_prefix(' ').unwrap_or(line)).unwrap_or_default();
                code ^= line.trim_start().starts_with("```");
                let hidden = code && (line.trim() == "#" || line.trim_start().starts_with("# "));
                own.push_str(if hidden { "" } else { line });
                own.push('\n');
            }
            out.push(Document { path, text: unfenced(&own), prose: true });
        }
        let mut samples: Vec<PathBuf> = ignore::WalkBuilder::new(self.world.choice.package.dir.join("examples")).standard_filters(false).max_depth(Some(3)).build().filter_map(Result::ok).map(|entry| entry.into_path()).filter(|path| path.extension().is_some_and(|end| end == "rs")).collect();
        samples.sort();
        out.extend(samples.into_iter().filter_map(|path| Some(Document { text: crate::fence::text(&path).ok()?, path, prose: false })));
        out
    }

    /// The names of a module by what they are.
    fn listed(&self, at: At, most: usize) -> String {
        let mut kinds: BTreeMap<usize, (&str, Vec<String>)> = BTreeMap::new();
        for (name, found) in self.world.public(at).iter() {
            for reach in found.iter() {
                let (order, title) = match &reach.target {
                    Target::Module(_) => (9, "modules"),
                    Target::Outside(_) => (8, "from other crates"),
                    Target::Variant(..) => (7, "cases"),
                    Target::Entry(at, place) => self.world.entry(*at, *place, sort),
                };
                // The macro that derives a trait is often hidden behind it.
                if reach.hidden && order != 5 {
                    continue;
                }
                let off = if self.world.open_to(&reach.gates) == Some(false) { "*" } else { "" };
                let list = &mut kinds.entry(order).or_insert((title, Vec::new())).1;
                let name = format!("{name}{off}");
                // They come in order, so the same one again comes right after.
                if list.last() != Some(&name) {
                    list.push(name);
                }
            }
        }
        let mut out = String::new();
        for (title, names) in kinds.into_values() {
            let count = names.len();
            let more = if count > most { format!(", ... {} more", count - most) } else { String::new() };
            out.push_str(&format!("  {title}: {}{more}\n", names[..count.min(most)].join(", ")));
        }
        out
    }

    /// What the crate, or one of its modules, has for others.
    fn overview(&self, head: &str, module: Option<(Vec<String>, At)>) -> String {
        let krate = self.world.get(self.root);
        let all = module.is_none();
        let (path, at) = module.unwrap_or_else(|| (vec![self.called.clone()], (self.root, 0)));
        let source = self.world.get(at.0);
        let mut head = head.to_owned() + &self.usage().names().unwrap_or_default();
        if let Some(about) = said(&docs(&self.world, &source.package, &source.modules[at.1].attrs), 600) {
            head.push_str(&format!("// {about}\n"));
        }
        let off: Vec<String> = krate.package.features().into_iter().filter(|name| self.world.switch(&krate.package, name) == Switch::Off).collect();
        if all && !off.is_empty() {
            head.push_str(&format!("Features that are off: {}\n", wide(&off.join(", "), 600)));
        }
        let mut modules: Vec<(String, At)> = vec![(unwritten(&path), at)];
        for route in self.routes.iter().filter(|route| !route.reach.hidden && route.path.len() > path.len() && route.path.starts_with(&path)) {
            if let Target::Module(at) = route.reach.target
                && !modules.iter().any(|(_, known)| *known == at)
                && (at.0 == self.root || at.1 != 0)
            {
                modules.push((unwritten(&route.path), at));
            }
        }
        let end = |text: &str| if text.contains('*') { format!("\n* needs a feature or a system that is not on here\nSignatures, methods and what is deprecated: byheart look {} <names>\n", unwritten(&path)) } else { format!("\nSignatures, methods and what is deprecated: byheart look {} <names>\n", unwritten(&path)) };
        for most in [(usize::MAX, usize::MAX), (usize::MAX, 60), (usize::MAX, 25), (usize::MAX, 10), (usize::MAX, 0), (300, 0), (100, 0), (40, 0)] {
            let mut out = head.clone();
            for (place, (path, at)) in modules.iter().enumerate() {
                let count = self.world.public(*at).len();
                let most = if place == 0 { most.0 } else { most.1 };
                if count > 0 {
                    out.push_str(&format!("\n{path} ({count})\n"));
                }
                if most > 0 {
                    out.push_str(&self.listed(*at, most));
                }
            }
            let end = end(&out);
            if out.chars().count() + end.chars().count() < MOST - TAIL {
                let left = if most.1 == usize::MAX { String::new() } else { format!("Left out: the rest of the names of some modules. All of them: byheart look {}\n", modules.get(1).map_or(&self.called, |(path, _)| path)) };
                return out + &end + &left;
            }
        }
        let short: String = modules.iter().map(|(path, _)| format!("{path}\n")).collect::<String>().chars().take(MOST - TAIL - head.chars().count()).collect();
        format!("{head}\n{short}\n// Left out: the rest of the modules. One of them: byheart look {}\n", modules.last().map_or(&self.called, |(path, _)| path))
    }
}

/// What an entry is, with its place in a list of all.
fn sort(entry: &Entry) -> (usize, &'static str) {
    match &entry.node {
        Node::Module(_) => (9, "modules"),
        Node::Derive(..) => (5, "derives"),
        Node::Attribute(_) => (6, "attributes"),
        Node::Call(_) => (4, "macros"),
        Node::Raw(_) => (0, "types"),
        Node::Foreign(item) => if matches!(**item, syn::ForeignItem::Fn(_)) { (2, "functions") } else { (3, "constants") },
        Node::Item(item) => match &**item {
            Item::Fn(_) => (2, "functions"),
            Item::Const(_) | Item::Static(_) => (3, "constants"),
            Item::Macro(_) => (4, "macros"),
            Item::Trait(_) | Item::TraitAlias(_) => (1, "traits"),
            _ => (0, "types"),
        },
    }
}

/// What a macro takes, one line for each way to call it.
fn patterns(name: &str, rules: proc_macro2::TokenStream) -> Vec<Line> {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(\w+) ?: (\w+)").expect("a valid pattern"));
    static OFTEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\) ?([,;]?) ?([*+?]) ?").expect("a valid pattern"));
    let mut out: Vec<Line> = Vec::new();
    for (takes, _) in expand::arms(rules) {
        let text = NAMED.replace_all(&tidy(takes), "$$$1:$2").into_owned();
        let text = OFTEN.replace_all(&text, ")$1$2 ").trim_end().to_owned();
        // `@inner` is how a macro calls itself.
        if !text.starts_with('@') {
            out.push(Line { name: String::new(), ..Line::plain(format!("{name}!({text})")) });
        }
    }
    out
}

/// A type of a trait without its attributes, which have a line of their own.
fn strip(mut item: syn::TraitItemType) -> syn::TraitItemType {
    item.attrs.clear();
    item
}

/// Some names in a row, not too many.
fn listing(names: &[String]) -> String {
    let more = names.len().saturating_sub(4);
    format!("{}{}", names.iter().take(4).map(|name| format!("`{name}`")).collect::<Vec<_>>().join(" or "), if more > 0 { format!(" or {more} others") } else { String::new() })
}

/// A text without the code blocks that have nothing in them. The code comes from
/// another file then, which is one of the examples.
fn unfenced(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    let mut open: Option<usize> = None;
    for at in 0..lines.len() {
        if lines[at].trim_start().starts_with("```") {
            match open.take() {
                Some(from) if lines[from + 1..at].iter().all(|line| line.trim().is_empty()) => (lines[from], lines[at]) = ("", ""),
                Some(_) => {}
                None => open = Some(at),
            }
        }
    }
    lines.join("\n")
}

/// The example that says most about a name, and is still short.
fn best(examples: &[String], name: &str) -> Option<String> {
    let count = |text: &str| text.lines().count();
    let score = |text: &String| (usize::from(!text.contains(name)), usize::from(count(text) > EXAMPLE), usize::from(count(text) < 3));
    let found = examples.iter().min_by_key(|text| score(text))?;
    if count(found) <= EXAMPLE {
        return Some(found.clone());
    }
    let lines: Vec<&str> = found.lines().take(EXAMPLE).collect();
    Some(format!("{}\n// ... {} more lines", lines.join("\n"), count(found) - EXAMPLE))
}
