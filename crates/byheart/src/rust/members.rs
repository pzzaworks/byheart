//! Whether Rust code calls something on a type of a crate that the type does not
//! have. It speaks only where the code itself names the type, and where nothing
//! that was not read could bring the name: a trait, a macro, a build script.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, FnArg, GenericArgument, ImplItem, Item, Pat, PathArguments, ReturnType, Signature, TraitItem, Type, Visibility};

use super::calls::Body;
use super::facts::{self, KNOWN, Place};
use super::names::{Reach, Target};
use super::paths::Paths;
use super::tree::{Node, Seen, flatten, hidden};
use crate::calls::{Unfit, like};

/// Every type has these, or gets them from a trait that is always in scope, or
/// from a `derive`.
const ALWAYS: [&str; 24] = ["clone", "clone_from", "eq", "ne", "cmp", "partial_cmp", "hash", "fmt", "default", "from", "try_from", "into", "try_into", "borrow", "borrow_mut", "type_id", "to_owned", "clone_into", "to_string", "serialize", "deserialize", "deserialize_in_place", "source", "description"];

/// How a variable came to its value.
#[derive(Clone)]
enum Held {
    /// By a call, taken out of a `Result` or an `Option`, and waited for.
    Made { path: Vec<String>, out: bool, waited: bool },
    /// It says itself which type it has.
    Typed(Vec<String>),
    Other,
}

/// A call of `name` on a type, or on what a variable holds.
struct Call {
    line: usize,
    said: String,
    name: String,
    on: Held,
}

/// A `use` in the file. Without a name it takes everything.
struct Taken {
    name: Option<String>,
    path: Vec<String>,
    /// It stands so many modules deep in the file.
    depth: usize,
}

#[derive(Default)]
struct Sight {
    /// A macro or another file may declare traits in this one.
    open: bool,
    taken: Vec<Taken>,
    /// What the file declares itself.
    own: HashSet<String>,
    depth: usize,
    /// So many conditions around this place ask for another build.
    wary: usize,
    /// The variables of each function around this place, and the calls on them.
    bound: Vec<HashMap<String, Vec<Held>>>,
    waiting: Vec<Vec<(String, Call)>>,
    calls: Vec<Call>,
}

fn words(path: &syn::Path) -> Vec<String> {
    path.segments.iter().map(|part| part.ident.unraw().to_string()).collect()
}

/// The path of a type, behind `&`.
fn typed(ty: &Type) -> Option<&syn::Path> {
    match ty {
        Type::Path(path) if path.qself.is_none() => Some(&path.path),
        Type::Reference(inner) => typed(&inner.elem),
        Type::Paren(inner) => typed(&inner.elem),
        Type::Group(inner) => typed(&inner.elem),
        _ => None,
    }
}

fn made(value: &Expr, out: bool, waited: bool) -> Held {
    match value {
        Expr::Reference(inner) => made(&inner.expr, out, waited),
        Expr::Paren(inner) => made(&inner.expr, out, waited),
        Expr::Group(inner) => made(&inner.expr, out, waited),
        Expr::Try(inner) if !out => made(&inner.expr, true, waited),
        Expr::MethodCall(call) if !out && (call.method == "unwrap" || call.method == "expect") => made(&call.receiver, true, waited),
        Expr::Await(inner) if !waited => made(&inner.base, out, true),
        Expr::Call(call) => match &*call.func {
            Expr::Path(path) if path.qself.is_none() && path.path.segments.len() > 1 => Held::Made { path: words(&path.path), out, waited },
            _ => Held::Other,
        },
        _ => Held::Other,
    }
}

impl Sight {
    fn bind(&mut self, name: String, held: Held) {
        if let Some(bound) = self.bound.last_mut() {
            bound.entry(name).or_default().push(held);
        }
    }

    fn pattern(&mut self, pat: &Pat, held: Held) {
        match pat {
            Pat::Ident(one) if one.subpat.is_none() => self.bind(one.ident.unraw().to_string(), held),
            Pat::Type(one) => {
                let held = typed(&one.ty).map_or(Held::Other, |path| Held::Typed(words(path)));
                self.visit_type(&one.ty);
                self.pattern(&one.pat, held);
            }
            _ => self.visit_pat(pat),
        }
    }

    fn function(&mut self, sig: &Signature, body: &syn::Block) {
        self.bound.push(HashMap::new());
        self.waiting.push(Vec::new());
        self.visit_generics(&sig.generics);
        for input in &sig.inputs {
            if let FnArg::Typed(input) = input {
                self.pattern(&Pat::Type(input.clone()), Held::Other);
            }
        }
        self.visit_block(body);
        let (bound, waiting) = (self.bound.pop().unwrap_or_default(), self.waiting.pop().unwrap_or_default());
        for (name, call) in waiting {
            // One that is bound twice may hold something else here.
            if let Some([held]) = bound.get(&name).map(Vec::as_slice)
                && !matches!(held, Held::Other)
            {
                self.calls.push(Call { on: held.clone(), ..call });
            }
        }
    }
}

/// Whether something is only there in another build than that of the tests.
fn gated(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("cfg") && !attr.parse_args::<syn::Path>().is_ok_and(|path| path.is_ident("test")))
}

/// The name of what a path can begin with, which a function cannot be.
fn name_of(item: &Item) -> Option<&syn::Ident> {
    match item {
        Item::Enum(item) => Some(&item.ident),
        Item::Mod(item) => Some(&item.ident),
        Item::Struct(item) => Some(&item.ident),
        Item::Trait(item) => Some(&item.ident),
        Item::TraitAlias(item) => Some(&item.ident),
        Item::Type(item) => Some(&item.ident),
        Item::Union(item) => Some(&item.ident),
        _ => None,
    }
}

fn attrs_of(item: &Item) -> &[syn::Attribute] {
    match item {
        Item::Fn(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::Const(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        _ => &[],
    }
}

impl<'a> Visit<'a> for Sight {
    fn visit_item(&mut self, item: &'a Item) {
        self.own.extend(name_of(item).map(|name| name.unraw().to_string()));
        let wary = usize::from(gated(attrs_of(item)));
        self.wary += wary;
        match item {
            Item::Use(item) => {
                let depth = self.depth;
                flatten(&item.tree, &mut Vec::new(), &mut |name, path| self.taken.push(Taken { name, path, depth }));
            }
            Item::ExternCrate(item) => {
                self.own.insert(item.rename.as_ref().map_or(&item.ident, |(_, name)| name).to_string());
            }
            Item::Mod(inner) => {
                self.depth += 1;
                visit::visit_item_mod(self, inner);
                self.depth -= 1;
            }
            Item::Fn(item) => self.function(&item.sig, &item.block),
            Item::Macro(item) => self.open |= !["macro_rules", "thread_local", "lazy_static"].iter().any(|plain| item.mac.path.segments.last().is_some_and(|last| last.ident == plain)),
            _ => visit::visit_item(self, item),
        }
        self.wary -= wary;
    }

    fn visit_impl_item_fn(&mut self, item: &'a syn::ImplItemFn) {
        let wary = usize::from(gated(&item.attrs));
        self.wary += wary;
        self.function(&item.sig, &item.block);
        self.wary -= wary;
    }

    fn visit_trait_item_fn(&mut self, item: &'a syn::TraitItemFn) {
        if let Some(body) = &item.default {
            self.function(&item.sig, body);
        }
    }

    fn visit_type_param(&mut self, param: &'a syn::TypeParam) {
        self.own.insert(param.ident.unraw().to_string());
        visit::visit_type_param(self, param);
    }

    fn visit_local(&mut self, local: &'a syn::Local) {
        let wary = usize::from(gated(&local.attrs));
        self.wary += wary;
        let held = local.init.as_ref().filter(|init| init.diverge.is_none()).map_or(Held::Other, |init| made(&init.expr, false, false));
        if let Some(init) = &local.init {
            visit::visit_local_init(self, init);
        }
        self.pattern(&local.pat, held);
        self.wary -= wary;
    }

    fn visit_pat_ident(&mut self, one: &'a syn::PatIdent) {
        self.bind(one.ident.unraw().to_string(), Held::Other);
        visit::visit_pat_ident(self, one);
    }

    fn visit_expr_block(&mut self, block: &'a syn::ExprBlock) {
        let wary = usize::from(gated(&block.attrs));
        self.wary += wary;
        visit::visit_expr_block(self, block);
        self.wary -= wary;
    }

    fn visit_expr_call(&mut self, call: &'a syn::ExprCall) {
        if let Expr::Path(path) = &*call.func
            && path.qself.is_none()
            && let Some((name, of)) = words(&path.path).split_last()
            && !of.is_empty()
            && self.wary == 0
        {
            self.calls.push(Call { line: path.path.segments.last().span().start().line, said: words(&path.path).join("::"), name: name.clone(), on: Held::Typed(of.to_vec()) });
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        if let Expr::Path(path) = &*call.receiver
            && let Some(on) = path.path.get_ident()
            && on != "self"
            && self.wary == 0
            && let Some(waiting) = self.waiting.last_mut()
        {
            let (on, name) = (on.unraw().to_string(), call.method.unraw().to_string());
            waiting.push((on.clone(), Call { line: call.method.span().start().line, said: format!("{on}.{name}"), name, on: Held::Other }));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, call: &'a syn::Macro) {
        // It may bind any of the names that stand in it.
        let mut names = Vec::new();
        if let Some(bound) = self.bound.last()
            && facts::stands(&call.tokens, "let")
        {
            names.extend(bound.keys().filter(|name| facts::stands(&call.tokens, name)).cloned());
        }
        names.into_iter().for_each(|name| self.bind(name, Held::Other));
    }
}

/// What the crates and the project around a file say.
pub struct Around<'a> {
    /// The crate behind a name, unless it is a part of the project.
    pub open: &'a dyn Fn(&str) -> Option<Rc<Paths>>,
    /// Whether the project has code that matches this.
    pub has: &'a dyn Fn(&str) -> bool,
}

/// The calls in a file that do not fit, on the lines that are `wanted`.
pub fn unfit(code: &str, around: &Around, wanted: &dyn Fn(usize) -> bool) -> Vec<Unfit> {
    let Ok(file) = syn::parse_file(code) else { return Vec::new() };
    let mut sight = Sight::default();
    sight.visit_file(&file);
    if sight.open {
        return Vec::new();
    }
    let mut out: Vec<Unfit> = Vec::new();
    for call in sight.calls.iter().filter(|call| wanted(call.line)) {
        let of = match &call.on {
            Held::Made { path, .. } => &path[..path.len() - 1],
            Held::Typed(path) => path,
            Held::Other => continue,
        };
        let Some(path) = sight.whole(of) else { continue };
        let Some(krate) = (around.open)(&path[0]) else { continue };
        let Some(of) = krate.of(&path[1..]) else { continue };
        if let Held::Made { path, out, waited } = &call.on
            && !krate.gives(of, &path[path.len() - 1], *out, *waited)
        {
            continue;
        }
        let Some(names) = krate.lacks(of, &call.name) else { continue };
        // What has to be read first is asked last.
        if sight.lent(&call.name, around) || !krate.sure(of, &call.name) {
            continue;
        }
        let known = Unfit { line: call.line, name: call.said.clone(), why: format!("`{}` of {} has no `{}`{}", path.join("::"), krate.name(), call.name, like(&names, &call.name, "has")) };
        if !out.iter().any(|other| (other.line, &other.name) == (known.line, &known.name)) {
            out.push(known);
        }
    }
    out
}

impl Sight {
    /// A path as it is seen from the crates: `Client` that comes from a `use`
    /// is `net::Client`.
    fn whole(&self, path: &[String]) -> Option<Vec<String>> {
        let first = path.first()?;
        if self.own.contains(first) || matches!(first.as_str(), "Self" | "self" | "super" | "crate" | "std" | "core" | "alloc") {
            return None;
        }
        let mut from = self.taken.iter().filter(|one| one.name.as_ref() == Some(first));
        let Some(one) = from.next() else {
            // Without a `use`, only a crate has a name here.
            let plain = path.len() > 1 && first.starts_with(|char: char| char.is_ascii_lowercase()) && !self.taken.iter().any(|one| one.name.is_none());
            return plain.then(|| path.to_vec());
        };
        let known = from.all(|other| other.path == one.path) && one.path.first().is_some_and(|first| !self.own.contains(first));
        known.then(|| [&one.path, &path[1..]].concat())
    }

    /// Whether a trait that this file has in scope may give a type this name.
    fn lent(&self, name: &str, around: &Around) -> bool {
        // One of the project, wherever it stands.
        if (around.has)(&format!(r"\bfn\s+(?:r#)?{name}\b")) {
            return true;
        }
        self.taken.iter().any(|one| {
            let Some(first) = one.path.first() else { return true };
            // What a test module takes from the file around it was seen here.
            if one.name.is_none() && one.path.len() <= one.depth && one.path.iter().all(|part| part == "super") || matches!(first.as_str(), "std" | "core" | "alloc") {
                return false;
            }
            let last = one.path.last().unwrap_or(first);
            // A module or a function brings no trait.
            if one.name.is_some() && last.starts_with(|char: char| char.is_lowercase()) {
                return false;
            }
            match (around.open)(first).filter(|_| !self.own.contains(first)) {
                Some(krate) => krate.brings(&one.path[1..], one.name.is_none(), name),
                None => one.name.is_none() || !(around.has)(&format!(r"\b(?:struct|enum|union|type|trait|const|static|fn)\s+{last}\b")),
            }
        })
    }
}

/// The names that a trait gives.
fn gives(part: &TraitItem) -> Option<&syn::Ident> {
    match part {
        TraitItem::Fn(part) => Some(&part.sig.ident),
        TraitItem::Const(part) => Some(&part.ident),
        TraitItem::Type(part) => Some(&part.ident),
        _ => None,
    }
}

impl Paths {
    /// The one type that a path leads to.
    fn of(&self, path: &[String]) -> Option<Place> {
        if path.is_empty() {
            return None;
        }
        let found = self.world.follow((self.root, 0), path, false, Seen::All, &mut Vec::new());
        let [Reach { target: Target::Entry(at, place), .. }] = &found[..] else { return None };
        let krate = self.world.get(at.0);
        let module = &krate.modules[at.1];
        let entry = &module.entries[*place];
        let plain = |entry: &super::tree::Entry| matches!(&entry.node, Node::Item(item) if matches!(&**item, Item::Struct(_) | Item::Enum(_) | Item::Union(_)));
        // Another form of it may be for another build.
        let alone = module.entries.iter().filter(|other| other.name == entry.name && !matches!(&other.node, Node::Item(item) if matches!(&**item, Item::Fn(_) | Item::Macro(_)))).count() == 1;
        (plain(entry) && alone).then_some((*at, *place))
    }

    /// Whether a function of a type surely gives that type itself.
    fn gives(&self, of: Place, by: &str, out: bool, waited: bool) -> bool {
        let name = self.world.entry(of.0, of.1, |entry| entry.name.clone());
        let own = |ty: &Type| matches!(ty, Type::Path(path) if path.qself.is_none() && path.path.get_ident().is_some_and(|word| word == "Self")) || matches!(ty, Type::Path(path) if path.qself.is_none() && path.path.segments.len() == 1 && path.path.segments[0].ident == name);
        let fits = |sig: &Signature| {
            let ReturnType::Type(_, ty) = &sig.output else { return false };
            let inner = match &**ty {
                Type::Path(path) if out => path.path.segments.last().filter(|last| last.ident == "Option" || last.ident.to_string().ends_with("Result")).and_then(|last| if let PathArguments::AngleBracketed(list) = &last.arguments { list.args.first() } else { None }).and_then(|first| if let GenericArgument::Type(ty) = first { Some(ty) } else { None }),
                _ if out => None,
                ty => Some(ty),
            };
            sig.asyncness.is_some() == waited && inner.is_some_and(own)
        };
        let found: Vec<bool> = self.world.impls(of, |one| Some(one.item.items.iter().filter_map(|part| if let ImplItem::Fn(part) = part { (part.sig.ident == by).then(|| fits(&part.sig)) } else { None }).collect::<Vec<_>>())).concat();
        !found.is_empty() && found.into_iter().all(|fits| fits)
    }

    /// The names that a type has, when this one is none of them.
    fn lacks(&self, of: Place, name: &str) -> Option<BTreeSet<String>> {
        if ALWAYS.contains(&name) {
            return None;
        }
        let world = &self.world;
        let krate = world.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let mut names = BTreeSet::new();
        let mut taken = false;
        let mut see = |ident: &syn::Ident, open: bool| {
            taken |= ident == name;
            if open {
                names.insert(ident.unraw().to_string());
            }
        };
        if let Node::Item(item) = &entry.node {
            match &**item {
                Item::Struct(item) => item.fields.iter().filter_map(|field| field.ident.as_ref()).for_each(|ident| see(ident, false)),
                Item::Union(item) => item.fields.named.iter().filter_map(|field| field.ident.as_ref()).for_each(|ident| see(ident, false)),
                Item::Enum(item) => item.variants.iter().for_each(|one| see(&one.ident, true)),
                _ => return None,
            }
        }
        for one in krate.impls.iter().filter(|one| typed(&one.item.self_ty).and_then(|path| path.segments.last()).is_some_and(|last| last.ident == entry.name.as_str())) {
            // What it hands on with `Deref` can be anything.
            if one.item.trait_.as_ref().is_some_and(|(_, path, _)| path.segments.last().is_some_and(|last| last.ident == "Deref")) {
                return None;
            }
            for part in &one.item.items {
                let shown = |vis: &Visibility, attrs: &[syn::Attribute]| one.item.trait_.is_none() && matches!(vis, Visibility::Public(_)) && !hidden(world, &krate.package, attrs);
                match part {
                    ImplItem::Fn(part) => see(&part.sig.ident, shown(&part.vis, &part.attrs)),
                    ImplItem::Const(part) => see(&part.ident, shown(&part.vis, &part.attrs)),
                    ImplItem::Type(part) => see(&part.ident, false),
                    part if part.call().is_some() => return None,
                    _ => {}
                }
            }
        }
        // A trait of its crates may be there for every type.
        let traits = || [of.0.0, self.root].iter().any(|at| world.get(*at).modules.iter().flat_map(|module| &module.entries).any(|entry| lends(entry, name)));
        (!taken && !traits()).then_some(names)
    }

    /// Whether nothing else could give a type this name.
    fn sure(&self, of: Place, name: &str) -> bool {
        let world = &self.world;
        let entry = &world.get(of.0.0).modules[of.0.1].entries[of.1];
        // An attribute of another crate may write more than it stands on.
        let quiet = |attr: &syn::Attribute| attr.path().get_ident().is_some_and(|word| ["derive", "repr", "non_exhaustive"].iter().any(|known| word == known)) || attr.path().segments.first().is_some_and(|first| KNOWN.iter().any(|known| first.ident == known));
        let whole = [of.0.0, self.root].iter().all(|at| {
            let krate = world.get(*at);
            (krate.generated.is_empty() || !krate.package.may_write(name)) && krate.unread.is_empty() && !krate.closed.iter().any(|call| facts::stands(&call.mac.tokens, name))
        });
        whole && entry.attrs().iter().all(quiet) && world.lent(of, name) == (None, Vec::new()) && world.gaps(of, true).is_empty() && !world.around(of).into_iter().any(|(at, place)| world.entry(at, place, |entry| lends(entry, name)))
    }

    /// Whether what a `use` takes from this crate may be a trait with this name.
    fn brings(&self, path: &[String], all: bool, name: &str) -> bool {
        let found = if path.is_empty() { vec![Target::Module((self.root, 0))] } else { self.world.follow((self.root, 0), path, false, Seen::All, &mut Vec::new()).into_iter().map(|reach| reach.target).collect() };
        let may = |target: &Target| match target {
            Target::Entry(at, place) => self.world.entry(*at, *place, |entry| lends(entry, name)),
            Target::Outside(path) => !path.starts_with("std::") && !path.starts_with("core::") && !path.starts_with("alloc::"),
            Target::Module(_) | Target::Variant(..) => false,
        };
        found.is_empty() || found.iter().any(|target| match target {
            Target::Module(at) if all => {
                let krate = self.world.get(at.0);
                // A list that was not read in full may have any trait.
                !krate.unread.is_empty() || krate.generated.contains(&at.1) || self.world.globs(*at).iter().any(|(_, reach)| matches!(&reach.target, Target::Outside(_)) && may(&reach.target)) || self.world.public(*at).values().flatten().any(|reach| may(&reach.target))
            }
            target => may(target),
        })
    }
}

/// Whether an entry is a trait that has this name, or may have it.
fn lends(entry: &super::tree::Entry, name: &str) -> bool {
    match &entry.node {
        Node::Item(item) => match &**item {
            Item::Trait(item) => item.items.iter().any(|part| part.call().is_some() || gives(part).is_some_and(|ident| ident == name)),
            Item::TraitAlias(_) => true,
            _ => false,
        },
        Node::Raw(call) => facts::stands(&call.mac.tokens, name),
        _ => false,
    }
}
