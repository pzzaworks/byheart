//! Reads the source of a crate into its modules, with what every item needs
//! to be there. Nothing is built, and a file that cannot be parsed is left out.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::{Attribute, Item, Meta, UseTree, Visibility};

use super::calls::{self, Body};
use super::expand::expand;
use super::gates::Cfg;
use crate::cargo::{Choice, Package, Project, Switch};

/// A macro that writes a call of itself ends somewhere.
const DEEP: usize = 128;

/// A condition that many items share.
pub type Gate = Rc<Cfg>;

/// Who can use something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Seen {
    /// Only its own module and those inside.
    Here,
    /// Some part of its crate.
    Inside,
    All,
}

/// A module, by its crate and its place in that.
pub type At = (usize, usize);

pub enum Node {
    Item(Box<Item>),
    /// Something of C that is only declared.
    Foreign(Box<syn::ForeignItem>),
    Module(usize),
    /// What a crate of macros gives, with the attributes that a derive reads.
    Derive(Box<syn::ItemFn>, Vec<String>),
    Attribute(Box<syn::ItemFn>),
    Call(Box<syn::ItemFn>),
    /// Declared in a macro of another crate, whose rules are not known.
    Raw(Rc<syn::ItemMacro>),
}

pub struct Entry {
    pub name: String,
    pub node: Node,
    pub seen: Seen,
    pub gates: Vec<Gate>,
    pub hidden: bool,
}

impl Entry {
    pub fn attrs(&self) -> &[Attribute] {
        match &self.node {
            Node::Item(item) => attrs_of(item),
            Node::Foreign(item) => match &**item {
                syn::ForeignItem::Fn(item) => &item.attrs,
                syn::ForeignItem::Static(item) => &item.attrs,
                syn::ForeignItem::Type(item) => &item.attrs,
                _ => &[],
            },
            Node::Derive(item, _) | Node::Attribute(item) | Node::Call(item) => &item.attrs,
            Node::Raw(item) => &item.attrs,
            Node::Module(_) => &[],
        }
    }
}

/// One name that a `use` brings in, or all of a module.
pub struct Use {
    /// None for `*`.
    pub name: Option<String>,
    pub path: Vec<String>,
    /// It began with `::`.
    pub outside: bool,
    pub seen: Seen,
    pub gates: Vec<Gate>,
    pub hidden: bool,
    pub attrs: Rc<Vec<Attribute>>,
}

pub struct Module {
    pub up: Option<usize>,
    pub entries: Vec<Entry>,
    pub uses: Vec<Use>,
    pub attrs: Vec<Attribute>,
    pub source: PathBuf,
    pub line: usize,
}

pub struct Impl {
    pub module: usize,
    pub item: syn::ItemImpl,
    pub gates: Vec<Gate>,
}

pub struct Crate {
    pub package: Rc<Package>,
    pub modules: Vec<Module>,
    pub impls: Vec<Impl>,
    /// The modules that hold a part which its build script writes. It is not run
    /// here.
    pub generated: Vec<usize>,
    /// Calls of macros that were not read in full: they may write more.
    pub closed: Vec<Rc<syn::ItemMacro>>,
    /// The files that could not be read.
    pub unread: Vec<PathBuf>,
}

/// A crate that came up, with the file it begins with. One that is only handed
/// on is never read.
type Known = (Rc<Package>, PathBuf, Option<Rc<Crate>>);

/// A gate, by the crate it stands in and where it is kept.
type Key = (usize, *const Cfg);

/// The asked crate and those behind it, each read when it is first needed.
pub struct World {
    pub project: Project,
    pub choice: Choice,
    told: HashMap<(String, String), BTreeSet<String>>,
    crates: RefCell<Vec<Known>>,
    known: RefCell<HashMap<(String, String), Option<usize>>>,
    /// The crates that one finds under a name, which its code asks for often.
    beside: RefCell<HashMap<(usize, String), Option<usize>>>,
    files: RefCell<HashMap<String, PathBuf>>,
    texts: RefCell<HashMap<PathBuf, Rc<str>>>,
    /// Which gates are open, by the crate and the gate, which stays here so that
    /// no other one gets its address.
    open: RefCell<HashMap<Key, (Gate, Option<bool>)>>,
    pub names: super::names::Known,
}

impl World {
    pub fn new(project: Project, choice: Choice) -> Self {
        let told = project.told(&choice, None);
        Self { project, choice, told, crates: RefCell::default(), known: RefCell::default(), beside: RefCell::default(), files: RefCell::default(), texts: RefCell::default(), open: RefCell::default(), names: Default::default() }
    }

    /// Gives a crate its place. It is read when something in it is asked for.
    pub fn open(&self, package: &Rc<Package>) -> Option<usize> {
        *self.known.borrow_mut().entry(package.id()).or_insert_with(|| {
            let file = package.begins()?;
            self.crates.borrow_mut().push((package.clone(), file, None));
            Some(self.crates.borrow().len() - 1)
        })
    }

    pub fn package(&self, at: usize) -> Rc<Package> {
        self.crates.borrow()[at].0.clone()
    }

    pub fn get(&self, at: usize) -> Rc<Crate> {
        let (package, file) = match &self.crates.borrow()[at] {
            (.., Some(read)) => return read.clone(),
            (package, file, None) => (package.clone(), file.clone()),
        };
        let read = Rc::new(Reader::read(self, &package, &file));
        self.crates.borrow_mut()[at].2 = Some(read.clone());
        read
    }

    /// The crate that code in another one finds under a name.
    pub fn outside(&self, from: usize, name: &str) -> Option<usize> {
        let key = (from, name.to_owned());
        if let Some(known) = self.beside.borrow().get(&key) {
            return *known;
        }
        let found = self.project.named(&self.package(from), name).and_then(|package| self.open(&package));
        self.beside.borrow_mut().insert(key, found);
        found
    }

    pub fn switch(&self, package: &Package, feature: &str) -> Switch {
        self.project.switch(&self.told, package, feature)
    }

    /// Whether the build of this project has it, as far as that is known.
    pub fn holds(&self, package: &Package, cfg: &Cfg) -> Option<bool> {
        cfg.holds(&|feature| self.switch(package, feature) != Switch::Off)
    }

    pub fn likely(&self, package: &Package, cfg: &Cfg) -> bool {
        cfg.likely(&|feature| self.switch(package, feature) != Switch::Off)
    }

    /// The same for a gate in a crate, of which there are many alike.
    pub fn opens(&self, at: usize, gate: &Gate) -> Option<bool> {
        let key = (at, Rc::as_ptr(gate));
        if let Some((_, state)) = self.open.borrow().get(&key) {
            return *state;
        }
        let state = self.holds(&self.package(at), gate);
        self.open.borrow_mut().insert(key, (gate.clone(), state));
        state
    }

    /// The features of the asked crate that the project turns on.
    pub fn told(&self) -> Vec<String> {
        self.told.get(&self.choice.package.id()).into_iter().flatten().filter(|name| *name != "default").cloned().collect()
    }

    pub fn text(&self, path: &Path) -> Option<Rc<str>> {
        if let Some(text) = self.texts.borrow().get(path) {
            return Some(text.clone());
        }
        let text: Rc<str> = crate::fence::text(path).ok()?.into();
        self.texts.borrow_mut().insert(path.to_path_buf(), text.clone());
        Some(text)
    }

    /// The file and the line of a piece of code.
    pub fn place(&self, span: Span) -> Option<(PathBuf, usize)> {
        Some((self.files.borrow().get(&span.file())?.clone(), span.start().line))
    }

    fn parse(&self, path: &Path) -> Option<syn::File> {
        let text = self.text(path)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        // An attribute of the whole file begins like the line of a script.
        let script = text.starts_with("#!") && !text[2..].trim_start().starts_with('[');
        let tokens: TokenStream = if script { format!("//{text}").parse().ok()? } else { text.parse().ok()? };
        if let Some(first) = tokens.clone().into_iter().next() {
            self.files.borrow_mut().insert(first.span().file(), path.to_path_buf());
        }
        syn::parse2(tokens).ok()
    }
}

/// Where the items stand that are being read.
#[derive(Clone)]
struct Spot {
    module: usize,
    file: PathBuf,
    /// Where the files of its modules are.
    dir: PathBuf,
    gates: Vec<Gate>,
    depth: usize,
}

struct Reader<'a> {
    world: &'a World,
    out: Crate,
    /// The macros that were declared so far, by name.
    rules: HashMap<String, TokenStream>,
    /// Those that are declared twice, and nobody can tell here which one counts.
    double: HashSet<String>,
    /// Calls of macros that were not declared yet.
    waiting: Vec<(Spot, syn::ItemMacro)>,
}

impl<'a> Reader<'a> {
    fn read(world: &'a World, package: &Rc<Package>, file: &Path) -> Crate {
        let parsed = world.parse(file);
        let unread = if parsed.is_none() { vec![file.to_path_buf()] } else { Vec::new() };
        let parsed = parsed.unwrap_or(syn::File { shebang: None, attrs: Vec::new(), items: Vec::new() });
        let root = Module { up: None, entries: Vec::new(), uses: Vec::new(), attrs: parsed.attrs, source: file.to_path_buf(), line: 1 };
        let mut reader = Self { world, out: Crate { package: package.clone(), modules: vec![root], impls: Vec::new(), generated: Vec::new(), closed: Vec::new(), unread }, rules: HashMap::new(), double: HashSet::new(), waiting: Vec::new() };
        let spot = Spot { module: 0, file: file.to_path_buf(), dir: file.parent().unwrap_or(file).to_path_buf(), gates: Vec::new(), depth: 0 };
        reader.items(&spot, parsed.items);
        // A macro that is brought in by a path may stand further down.
        for (spot, call) in std::mem::take(&mut reader.waiting) {
            reader.call(&spot, call, true);
        }
        reader.fill();
        reader.out
    }

    fn items(&mut self, spot: &Spot, items: Vec<Item>) {
        for item in items {
            let Some(gates) = conditions(attrs_of(&item)) else { continue };
            self.item(spot, item, gates);
        }
    }

    fn add(&mut self, spot: &Spot, name: &syn::Ident, vis: &Visibility, gates: Vec<Gate>, node: Node) {
        let mut entry = Entry { name: name.unraw().to_string(), node, seen: seen(vis), gates: join(&spot.gates, gates), hidden: false };
        entry.hidden = self.hidden(entry.attrs());
        self.out.modules[spot.module].entries.push(entry);
    }

    fn hidden(&self, attrs: &[Attribute]) -> bool {
        hidden(self.world, &self.out.package, attrs)
    }

    fn item(&mut self, spot: &Spot, item: Item, gates: Vec<Gate>) {
        let item = match item {
            Item::Fn(item) if self.out.package.makes_macros() => return self.made(spot, item, gates),
            item => item,
        };
        match item {
            Item::Mod(item) => self.module(spot, item, gates),
            Item::Use(item) => {
                let attrs = Rc::new(item.attrs);
                let hidden = self.hidden(&attrs);
                let uses = &mut self.out.modules[spot.module].uses;
                flatten(&item.tree, &mut Vec::new(), &mut |name, path| uses.push(Use { name, path, outside: item.leading_colon.is_some(), seen: seen(&item.vis), gates: join(&spot.gates, gates.clone()), hidden, attrs: attrs.clone() }));
            }
            Item::ExternCrate(item) => {
                let (name, own) = (item.ident.to_string(), item.ident == "self");
                let alias = item.rename.as_ref().map_or_else(|| name.clone(), |(_, alias)| alias.to_string());
                let hidden = self.hidden(&item.attrs);
                self.out.modules[spot.module].uses.push(Use { name: Some(alias), path: vec![if own { "crate".into() } else { name }], outside: !own, seen: seen(&item.vis), gates: join(&spot.gates, gates), hidden, attrs: Rc::new(item.attrs) });
            }
            Item::Macro(item) => match &item.ident {
                Some(name) if item.mac.path.is_ident("macro_rules") => {
                    let name = name.clone();
                    let off = gates.iter().chain(&spot.gates).any(|cfg| self.world.holds(&self.out.package, cfg) == Some(false));
                    if !off && gates.iter().chain(&spot.gates).any(|cfg| self.world.holds(&self.out.package, cfg).is_none()) && self.rules.contains_key(&name.to_string()) {
                        self.double.insert(name.to_string());
                    }
                    if !off || !self.rules.contains_key(&name.to_string()) {
                        self.rules.insert(name.to_string(), item.mac.tokens.clone());
                    }
                    let exported = item.attrs.iter().any(|attr| attr.path().is_ident("macro_export"));
                    // `#[macro_export]` puts it at the root, wherever it stands.
                    let at = if exported { Spot { module: 0, ..spot.clone() } } else { spot.clone() };
                    let vis = if exported { Visibility::Public(Default::default()) } else { Visibility::Inherited };
                    self.add(&at, &name, &vis, gates, Node::Item(Box::new(Item::Macro(item))));
                }
                _ => {
                    let spot = Spot { gates: join(&spot.gates, gates), ..spot.clone() };
                    self.call(&spot, item, false);
                }
            },
            Item::Impl(mut item) => {
                item.items = self.unfold(std::mem::take(&mut item.items), false);
                self.out.impls.push(Impl { module: spot.module, item, gates: join(&spot.gates, gates) });
            }
            Item::Trait(mut item) => {
                item.items = self.unfold(std::mem::take(&mut item.items), false);
                let (name, vis) = (item.ident.clone(), item.vis.clone());
                self.add(spot, &name, &vis, gates, Node::Item(Box::new(Item::Trait(item))));
            }
            Item::ForeignMod(block) => {
                for item in block.items {
                    let (name, vis, attrs) = match &item {
                        syn::ForeignItem::Fn(item) => (item.sig.ident.clone(), item.vis.clone(), &item.attrs),
                        syn::ForeignItem::Static(item) => (item.ident.clone(), item.vis.clone(), &item.attrs),
                        syn::ForeignItem::Type(item) => (item.ident.clone(), item.vis.clone(), &item.attrs),
                        _ => continue,
                    };
                    if let Some(own) = conditions(attrs) {
                        self.add(spot, &name, &vis, join(&gates, own), Node::Foreign(Box::new(item)));
                    }
                }
            }
            item => {
                let known = match &item {
                    Item::Const(item) => Some((&item.ident, &item.vis)),
                    Item::Enum(item) => Some((&item.ident, &item.vis)),
                    Item::Fn(item) => Some((&item.sig.ident, &item.vis)),
                    Item::Static(item) => Some((&item.ident, &item.vis)),
                    Item::Struct(item) => Some((&item.ident, &item.vis)),
                    Item::TraitAlias(item) => Some((&item.ident, &item.vis)),
                    Item::Type(item) => Some((&item.ident, &item.vis)),
                    Item::Union(item) => Some((&item.ident, &item.vis)),
                    _ => None,
                };
                if let Some((name, vis)) = known.map(|(name, vis)| (name.clone(), vis.clone())) {
                    self.add(spot, &name, &vis, gates, Node::Item(Box::new(item)));
                }
            }
        }
    }

    /// Of a crate of macros, only those can be used.
    fn made(&mut self, spot: &Spot, item: syn::ItemFn, gates: Vec<Gate>) {
        let public = Visibility::Public(Default::default());
        let by = |name: &str| item.attrs.iter().find(|attr| attr.path().is_ident(name));
        if let Some(Meta::List(list)) = by("proc_macro_derive").map(|attr| attr.meta.clone()) {
            let mut tokens = list.tokens.into_iter();
            let Some(TokenTree::Ident(name)) = tokens.next() else { return };
            let reads = tokens.find_map(|token| if let TokenTree::Group(group) = token { Some(group.stream()) } else { None });
            let reads = reads.into_iter().flatten().filter(|token| matches!(token, TokenTree::Ident(_))).map(|token| token.to_string()).collect();
            self.add(spot, &name, &public, gates, Node::Derive(Box::new(item), reads));
        } else if by("proc_macro_attribute").is_some() {
            self.add(spot, &item.sig.ident.clone(), &public, gates, Node::Attribute(Box::new(item)));
        } else if by("proc_macro").is_some() {
            self.add(spot, &item.sig.ident.clone(), &public, gates, Node::Call(Box::new(item)));
        }
    }

    fn module(&mut self, spot: &Spot, item: syn::ItemMod, gates: Vec<Gate>) {
        let name = item.ident.unraw().to_string();
        let line = item.ident.span().start().line;
        let gates = join(&spot.gates, gates);
        let path = metas(self.world, &self.out.package, &item.attrs).into_iter().find_map(|(meta, when)| match meta {
            Meta::NameValue(pair) if pair.path.is_ident("path") && when.is_none_or(|cfg| self.world.holds(&self.out.package, &cfg) == Some(true)) => text_of(&pair.value),
            _ => None,
        });
        let mut inner = Vec::new();
        let (file, dir, mut attrs, items) = match item.content {
            Some((_, items)) => (spot.file.clone(), spot.dir.join(path.as_deref().unwrap_or(&name)), item.attrs, items),
            None => {
                let file = match path {
                    Some(path) => spot.file.parent().map(|dir| dir.join(path)).into_iter().collect::<Vec<_>>(),
                    None => vec![spot.dir.join(format!("{name}.rs")), spot.dir.join(&name).join("mod.rs")],
                };
                let Some(file) = file.into_iter().find(|file| file.is_file()) else { return };
                let Some(parsed) = self.world.parse(&file) else { return self.out.unread.push(file) };
                let whole = file.file_name().is_some_and(|name| name == "mod.rs");
                let dir = file.parent().map(|dir| if whole { dir.to_path_buf() } else { dir.join(file.file_stem().unwrap_or_default()) }).unwrap_or_default();
                inner = parsed.attrs;
                (file, dir, item.attrs, parsed.items)
            }
        };
        // A condition at the top of a file counts for all of it.
        let Some(own) = conditions(&inner) else { return };
        attrs.append(&mut inner);
        let gates = join(&gates, own);
        let at = self.out.modules.len();
        let hidden = self.hidden(&attrs);
        self.out.modules.push(Module { up: Some(spot.module), entries: Vec::new(), uses: Vec::new(), attrs, source: file.clone(), line });
        self.out.modules[spot.module].entries.push(Entry { name, node: Node::Module(at), seen: seen(&item.vis), gates: gates.clone(), hidden });
        self.items(&Spot { module: at, file, dir, gates, depth: spot.depth }, items);
    }

    /// Reads what the call of a macro declares.
    fn call(&mut self, spot: &Spot, call: syn::ItemMacro, last: bool) {
        let Some(name) = call.mac.path.segments.last().map(|part| part.ident.to_string()) else { return };
        let inner = Spot { depth: spot.depth + 1, ..spot.clone() };
        if spot.depth > DEEP {
            return self.out.closed.push(Rc::new(call));
        }
        if name == "include" {
            let Ok(path) = call.mac.parse_body::<syn::LitStr>() else {
                self.out.generated.push(spot.module);
                return;
            };
            let file = spot.file.with_file_name("").join(path.value());
            match self.world.parse(&file) {
                Some(parsed) => self.items(&Spot { file, ..inner }, parsed.items),
                None => self.out.unread.push(file),
            }
            return;
        }
        if name == "cfg_if" {
            let mut before: Vec<Cfg> = Vec::new();
            for (cfg, tokens) in choices.parse2(call.mac.tokens.clone()).unwrap_or_default() {
                let cfg = cfg.and_then(Cfg::read);
                let items = syn::parse2::<syn::File>(tokens).map(|file| file.items).unwrap_or_default();
                let mut gates: Vec<Cfg> = before.iter().map(|cfg| Cfg::Not(Box::new(cfg.clone()))).collect();
                gates.extend(cfg.clone());
                before.extend(cfg);
                let whole = Cfg::All(gates).plain();
                if !whole.never() {
                    let gates = if whole.always() { Vec::new() } else { vec![Rc::new(whole)] };
                    self.items(&Spot { gates: join(&spot.gates, gates), ..inner.clone() }, items);
                }
            }
            return;
        }
        // The other one may keep what this one drops.
        let dropped = |tokens: &TokenStream| tokens.is_empty() && self.double.contains(&name);
        let written = self.rules.get(&name).and_then(|rules| expand(rules.clone(), &call.mac.tokens)).filter(|tokens| !dropped(tokens));
        if let Some(parsed) = written.clone().and_then(|tokens| syn::parse2::<syn::File>(tokens).ok()) {
            return self.items(&inner, parsed.items);
        }
        if !last && !self.rules.contains_key(&name) {
            return self.waiting.push((spot.clone(), call));
        }
        // Many macros take items as one writes them and add something.
        let call = Rc::new(call);
        self.out.closed.push(call.clone());
        let before = self.out.modules[spot.module].entries.len();
        self.items(&inner, calls::items(written.unwrap_or_else(|| call.mac.tokens.clone())));
        let tokens: Vec<TokenTree> = call.mac.tokens.clone().into_iter().collect();
        for part in tokens.windows(3) {
            if let [TokenTree::Ident(vis), TokenTree::Ident(kind), TokenTree::Ident(name)] = part
                && vis == "pub"
                && ["struct", "enum", "union", "trait", "fn", "type", "const", "static"].iter().any(|word| kind == word)
                && !self.out.modules[spot.module].entries[before..].iter().any(|entry| name == entry.name.as_str())
            {
                self.add(spot, name, &Visibility::Public(Default::default()), Vec::new(), Node::Raw(call.clone()));
            }
        }
    }

    /// Reads the calls that are left in a trait or an `impl`, now that every
    /// macro of the crate is known.
    fn fill(&mut self) {
        let mut impls = std::mem::take(&mut self.out.impls);
        for one in impls.iter_mut().filter(|one| one.item.items.iter().any(|part| part.call().is_some())) {
            one.item.items = self.unfold(std::mem::take(&mut one.item.items), true);
        }
        self.out.impls = impls;
        let mut modules = std::mem::take(&mut self.out.modules);
        for entry in modules.iter_mut().flat_map(|module| &mut module.entries) {
            if let Node::Item(item) = &mut entry.node
                && let Item::Trait(item) = &mut **item
                && item.items.iter().any(|part| part.call().is_some())
            {
                item.items = self.unfold(std::mem::take(&mut item.items), true);
            }
        }
        self.out.modules = modules;
    }

    /// Puts what the macros in a trait or an `impl` write in their place. A call
    /// that is not read in full stays there, so that this can be told.
    fn unfold<T: Body>(&self, items: Vec<T>, last: bool) -> Vec<T> {
        let mut out = Vec::new();
        self.unfold_into(items, last, 0, &mut out);
        out
    }

    fn unfold_into<T: Body>(&self, items: Vec<T>, last: bool, depth: usize, out: &mut Vec<T>) {
        let all = |input: ParseStream| {
            let mut out = Vec::new();
            while !input.is_empty() {
                out.push(input.parse::<T>()?);
            }
            Ok(out)
        };
        for item in items {
            if let Some(tokens) = item.loose() {
                out.extend(calls::functions(tokens.clone()).into_iter().map(T::bare));
                continue;
            }
            let Some(mac) = item.call() else {
                out.push(item);
                continue;
            };
            let name = mac.path.segments.last().map(|part| part.ident.to_string()).unwrap_or_default();
            if name == "cfg_if" && let Ok(choices) = choices.parse2(mac.tokens.clone()) {
                let mut before: Vec<TokenStream> = Vec::new();
                for (cfg, tokens) in choices {
                    let gate: Attribute = syn::parse_quote!(#[cfg(all(#(not(#before),)* #cfg))]);
                    before.extend(cfg);
                    let mut own = Vec::new();
                    self.unfold_into(all.parse2(tokens).unwrap_or_default(), last, depth + 1, &mut own);
                    own.iter_mut().filter_map(Body::attrs).for_each(|attrs| attrs.push(gate.clone()));
                    out.extend(own);
                }
                continue;
            }
            let written = self.rules.get(&name).filter(|_| depth < DEEP).and_then(|rules| expand(rules.clone(), &mac.tokens));
            let parsed = written.clone().and_then(|tokens| all.parse2(tokens).ok());
            // What a macro writes may be a call again, often of itself.
            if let Some(parsed) = parsed {
                self.unfold_into(parsed, last, depth + 1, out);
                continue;
            }
            if last {
                let tokens = written.unwrap_or_else(|| mac.tokens.clone());
                match all.parse2(tokens.clone()) {
                    Ok(parsed) if depth < DEEP => self.unfold_into(parsed, last, depth + 1, out),
                    _ => out.extend(calls::functions(tokens).into_iter().map(T::bare)),
                }
            }
            out.push(item);
        }
    }
}

/// The conditions on something, or none when it is never there for users.
pub fn conditions(attrs: &[Attribute]) -> Option<Vec<Gate>> {
    let mut out = Vec::new();
    for attr in attrs {
        let cfg = match &attr.meta {
            Meta::List(list) if attr.path().is_ident("cfg") => Cfg::read(list.tokens.clone()),
            _ => None,
        };
        if let Some(cfg) = cfg.map(Cfg::plain).filter(|cfg| !cfg.always()) {
            if cfg.never() {
                return None;
            }
            out.push(Rc::new(cfg));
        }
    }
    Some(out)
}

pub fn hidden(world: &World, package: &Package, attrs: &[Attribute]) -> bool {
    let doc = |attr: &&Attribute| attr.path().is_ident("doc") && matches!(attr.meta, Meta::List(_)) || attr.path().is_ident("cfg_attr");
    let few: Vec<Attribute> = attrs.iter().filter(doc).cloned().collect();
    !few.is_empty() && metas(world, package, &few).iter().any(|(meta, _)| matches!(meta, Meta::List(list) if list.path.is_ident("doc") && list.tokens.to_string() == "hidden"))
}

/// `if #[cfg(a)] { ... } else if #[cfg(b)] { ... } else { ... }`
fn choices(input: ParseStream) -> syn::Result<Vec<(Option<TokenStream>, TokenStream)>> {
    let mut out = Vec::new();
    loop {
        let mut cfg = None;
        if input.peek(syn::Token![if]) {
            input.parse::<syn::Token![if]>()?;
            let attrs = input.call(Attribute::parse_outer)?;
            cfg = attrs.first().and_then(|attr| if let Meta::List(list) = &attr.meta { Some(list.tokens.clone()) } else { None });
        }
        let inner;
        syn::braced!(inner in input);
        out.push((cfg, inner.parse()?));
        if !input.peek(syn::Token![else]) {
            return Ok(out);
        }
        input.parse::<syn::Token![else]>()?;
    }
}

pub fn flatten(tree: &UseTree, path: &mut Vec<String>, out: &mut dyn FnMut(Option<String>, Vec<String>)) {
    let with = |path: &[String], name: &syn::Ident| [path, &[name.unraw().to_string()]].concat();
    match tree {
        UseTree::Path(part) => {
            path.push(part.ident.unraw().to_string());
            flatten(&part.tree, path, out);
            path.pop();
        }
        // `a::{self}` is `a`.
        UseTree::Name(name) if name.ident == "self" => out(path.last().cloned(), path.clone()),
        UseTree::Name(name) => out(Some(name.ident.unraw().to_string()), with(path, &name.ident)),
        UseTree::Rename(name) if name.ident == "self" => out(Some(name.rename.unraw().to_string()), path.clone()),
        UseTree::Rename(name) => out(Some(name.rename.unraw().to_string()), with(path, &name.ident)),
        UseTree::Glob(_) => out(None, path.clone()),
        UseTree::Group(group) => group.items.iter().for_each(|tree| flatten(tree, path, out)),
    }
}

pub fn join(around: &[Gate], own: Vec<Gate>) -> Vec<Gate> {
    let mut out = around.to_vec();
    own.into_iter().for_each(|cfg| if !out.contains(&cfg) { out.push(cfg) });
    out
}

pub fn seen(vis: &Visibility) -> Seen {
    match vis {
        Visibility::Public(_) => Seen::All,
        Visibility::Restricted(to) if !to.path.is_ident("self") => Seen::Inside,
        _ => Seen::Here,
    }
}

fn attrs_of(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

/// What attributes say, with those inside a `cfg_attr` and what they need.
/// Those that are only for the documentation of the crate are left out, and so
/// is what is surely off, unless it derives something or says that the item is
/// out of date.
pub fn metas(world: &World, package: &Package, attrs: &[Attribute]) -> Vec<(Meta, Option<Cfg>)> {
    let mut out = Vec::new();
    for attr in attrs {
        let list = match &attr.meta {
            Meta::List(list) if list.path.is_ident("cfg_attr") => list,
            meta => {
                out.push((meta.clone(), None));
                continue;
            }
        };
        let mut tokens = list.tokens.clone().into_iter();
        let when: TokenStream = tokens.by_ref().take_while(|token| !matches!(token, TokenTree::Punct(mark) if mark.as_char() == ',')).collect();
        let Some(when) = Cfg::read(when).map(Cfg::plain).filter(|cfg| !cfg.never()) else { continue };
        let inner = |input: ParseStream| input.parse_terminated(<Meta as syn::parse::Parse>::parse, syn::Token![,]);
        for meta in inner.parse2(tokens.collect()).into_iter().flatten() {
            if meta.path().is_ident("deprecated") || meta.path().is_ident("derive") || world.holds(package, &when) != Some(false) {
                out.push((meta, (!when.always()).then(|| when.clone())));
            }
        }
    }
    out
}

pub fn text_of(value: &syn::Expr) -> Option<String> {
    match value {
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => Some(text.value()),
        syn::Expr::Group(group) => text_of(&group.expr),
        _ => None,
    }
}
