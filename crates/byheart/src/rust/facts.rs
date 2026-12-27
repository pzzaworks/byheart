//! What a crate says about a type or a trait besides its declaration: its
//! methods, the traits it has, how one gets a value of it and where that goes.

use std::collections::HashSet;

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;
use syn::{FnArg, ImplItem, Item, ReturnType, Signature, TraitItem, Type, Visibility};

use super::calls::Body;
use super::names::{Reach, Target};
use super::print::{derives, marked, signature, tidy};
use super::gates::Cfg;
use super::tree::{At, Gate, Impl, Node, Seen, World, conditions, hidden};

/// Attributes that the compiler and its tools read.
pub const KNOWN: &[&str] = &["allow", "automatically_derived", "cfg", "cfg_attr", "clippy", "cold", "coverage", "deny", "deprecated", "diagnostic", "doc", "expect", "forbid", "inline", "must_use", "optimize", "rustfmt", "warn"];

/// Where something is declared: a module, and the place of the entry in it.
pub type Place = (At, usize);

/// The paths in some code, with the arguments in their brackets.
#[derive(Default)]
struct Paths(Vec<(Vec<String>, bool)>);

impl<'a> Visit<'a> for Paths {
    fn visit_path(&mut self, path: &'a syn::Path) {
        self.0.push((path.segments.iter().map(|part| part.ident.to_string()).collect(), path.leading_colon.is_some()));
        syn::visit::visit_path(self, path);
    }

    fn visit_attribute(&mut self, _: &'a syn::Attribute) {}
}

pub fn paths_in(look: impl FnOnce(&mut dyn FnMut(&Type), &mut dyn FnMut(&syn::Generics))) -> Vec<(Vec<String>, bool)> {
    let out = std::cell::RefCell::new(Paths::default());
    look(&mut |ty| out.borrow_mut().visit_type(ty), &mut |generics| out.borrow_mut().visit_generics(generics));
    out.into_inner().0
}

fn within(ty: &Type) -> Vec<(Vec<String>, bool)> {
    paths_in(|types, _| types(ty))
}

/// The last word of a type, behind `&` and the like.
fn word(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last().map(|part| part.ident.to_string()),
        Type::Reference(inner) => word(&inner.elem),
        Type::Group(inner) => word(&inner.elem),
        Type::Paren(inner) => word(&inner.elem),
        _ => None,
    }
}

/// What a function takes, by the names of its arguments.
pub fn takes(sig: &Signature) -> String {
    let name = |input: &FnArg| match input {
        FnArg::Receiver(input) => if input.reference.is_none() { "self".into() } else if input.mutability.is_some() { "&mut self".into() } else { "&self".into() },
        FnArg::Typed(input) => tidy(&input.pat).trim_start_matches("mut ").to_owned(),
    };
    sig.inputs.iter().map(name).collect::<Vec<String>>().join(", ")
}

fn result(sig: &Signature) -> Option<&Type> {
    if let ReturnType::Type(_, ty) = &sig.output { Some(ty) } else { None }
}

pub fn named(sig: &Signature) -> bool {
    matches!(sig.inputs.first(), Some(FnArg::Receiver(_)))
}

impl World {
    /// The types and traits of crates that these paths lead to.
    pub fn resolve(&self, at: At, paths: Vec<(Vec<String>, bool)>) -> Vec<Place> {
        let mut out = Vec::new();
        for (path, outside) in paths {
            for Reach { target, .. } in self.follow(at, &path, outside, Seen::Here, &mut Vec::new()) {
                if let Target::Entry(at, place) = target
                    && !out.contains(&(at, place))
                    && self.entry(at, place, |entry| matches!(&entry.node, Node::Raw(_)) || matches!(&entry.node, Node::Item(item) if matches!(&**item, Item::Struct(_) | Item::Enum(_) | Item::Union(_) | Item::Trait(_) | Item::Type(_))))
                {
                    out.push((at, place));
                }
            }
        }
        out
    }

    /// Whether a type is this very one, or a reference to it.
    fn is(&self, at: At, ty: &Type, of: Place, name: &str) -> bool {
        word(ty).is_some_and(|word| word == name) && self.resolve(at, within(ty).into_iter().take(1).collect()).contains(&of)
    }

    /// The blocks that say something about a type, with its own first.
    pub fn impls<T>(&self, of: Place, mut then: impl FnMut(&Impl) -> Option<T>) -> Vec<T> {
        let krate = self.get(of.0.0);
        let name = krate.modules[of.0.1].entries[of.1].name.clone();
        krate.impls.iter().filter(|one| self.is((of.0.0, one.module), &one.item.self_ty, of, &name)).filter_map(&mut then).collect()
    }

    /// The traits that a type has, with what they give: `Iterator<Item = u8>`.
    pub fn traits(&self, of: Place, usable: &dyn Fn(Place) -> bool) -> Vec<String> {
        /// Nobody asks for these, or they come with one that is told.
        const QUIET: &[&str] = &["StructuralPartialEq", "Drop", "Freeze", "RefUnwindSafe", "UnwindSafe", "Unpin", "Sealed"];
        let krate = self.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let gate = |cfg: &Cfg| if self.holds(&krate.package, cfg) == Some(true) { String::new() } else { format!(" (only with {})", cfg.said()) };
        let mut out: Vec<String> = derives(self, &krate.package, entry.attrs()).into_iter().map(|(name, when)| format!("{name}{}", when.as_ref().map(gate).unwrap_or_default())).collect();
        // Those of another system do not matter here.
        let foreign = |cfg: &Gate| {
            let mut features = Vec::new();
            cfg.features(&mut features);
            features.is_empty() && self.holds(&krate.package, cfg) == Some(false)
        };
        let own = entry.gates.clone();
        out.extend(self.impls(of, |one| {
            if one.gates.iter().any(foreign) {
                return None;
            }
            let (not, path, _) = one.item.trait_.as_ref()?;
            let last = path.segments.last()?;
            if hidden(self, &krate.package, &one.item.attrs) || QUIET.iter().any(|name| last.ident == name) {
                return None;
            }
            // A trait that is not public is no one else's business.
            let names = path.segments.iter().map(|part| part.ident.to_string()).collect();
            if self.resolve((of.0.0, one.module), vec![(names, path.leading_colon.is_some())]).iter().any(|place| place.0.0 == of.0.0 && !usable(*place)) {
                return None;
            }
            let given: Vec<String> = one.item.items.iter().filter_map(|item| if let ImplItem::Type(item) = item { Some(format!("{} = {}", item.ident, tidy(&item.ty))) } else { None }).collect();
            let mut said = tidy(last);
            if !given.is_empty() && given.iter().all(|given| given.len() < 80) {
                said = said.strip_suffix('>').map_or_else(|| format!("{said}<{}>", given.join(", ")), |said| format!("{said}, {}>", given.join(", ")));
            }
            let whom = if matches!(*one.item.self_ty, Type::Reference(_)) { format!(" for {}", tidy(&one.item.self_ty)) } else { String::new() };
            let when: String = one.gates.iter().filter(|cfg| !own.contains(cfg)).map(|cfg| gate(cfg)).collect();
            Some(format!("{}{said}{whom}{when}", if not.is_some() { "!" } else { "" }))
        }));
        let mut seen = HashSet::new();
        out.retain(|name| seen.insert(name.clone()));
        out
    }

    /// How to get a value of a type without having one: `new`, `Default`.
    pub fn made(&self, of: Place, traits: &[String]) -> Vec<String> {
        let krate = self.get(of.0.0);
        let entry = &krate.modules[of.0.1].entries[of.1];
        let name = &entry.name;
        let mut out: Vec<(usize, String)> = Vec::new();
        self.impls(of, |one| {
            for item in one.item.items.iter().filter(|_| one.item.trait_.is_none()) {
                let ImplItem::Fn(item) = item else { continue };
                let off = conditions(&item.attrs).is_none_or(|own| own.iter().chain(&one.gates).any(|gate| self.opens(of.0.0, gate) == Some(false)));
                if off || !matches!(item.vis, Visibility::Public(_)) || named(&item.sig) || hidden(self, &krate.package, &item.attrs) || marked(self, &krate.package, &item.attrs, "deprecated") {
                    continue;
                }
                let gives = result(&item.sig).map(within).unwrap_or_default();
                let own = gives.iter().any(|(path, _)| path.last().is_some_and(|word| word == "Self" || word == name));
                let builder = item.sig.ident == "builder" || gives.iter().any(|(path, _)| path.last().is_some_and(|word| word.ends_with("Builder")));
                // `Guard::map(guard, f)` has to have one already.
                let has = item.sig.inputs.iter().any(|input| matches!(input, FnArg::Typed(input) if word(&input.ty).is_some_and(|word| word == "Self" || word == *name)));
                if (own || builder) && !has {
                    let first = usize::from(item.sig.ident != "new");
                    let fails = result(&item.sig).and_then(word).is_some_and(|word| word.ends_with("Result"));
                    let how = match (item.sig.asyncness.is_some(), fails) {
                        (true, true) => ".await?",
                        (true, false) => ".await",
                        (false, true) => "?",
                        (false, false) => "",
                    };
                    out.push((first, format!("{name}::{}({}){}", item.sig.ident, takes(&item.sig), how)));
                }
            }
            None::<()>
        });
        out.sort_by_key(|(first, _)| *first);
        let mut out: Vec<String> = out.into_iter().map(|(_, way)| way).collect();
        let has = |wanted: &str| traits.iter().any(|name| name == wanted);
        if has("Default") {
            out.push(format!("{name}::default()"));
        }
        out.extend(traits.iter().filter_map(|name| name.strip_prefix("From<")?.strip_suffix('>')).map(|from| format!("from {from}")));
        if traits.iter().any(|name| name.starts_with("FromStr")) {
            out.push("\"...\".parse()".into());
        }
        if let Node::Item(item) = &entry.node
            && let Item::Struct(item) = &**item
            && !item.fields.is_empty()
            && item.fields.iter().all(|field| matches!(field.vis, Visibility::Public(_)))
            && !marked(self, &krate.package, &item.attrs, "non_exhaustive")
        {
            out.insert(0, if has("Default") { format!("{name} {{ ..., ..Default::default() }}") } else { format!("{name} {{ ... }} with every field") });
        }
        out
    }

    /// The functions that code outside can call and that name a type: those
    /// that give one, and those that take one.
    pub fn flows(&self, of: Place, usable: &dyn Fn(Place) -> bool) -> (Vec<String>, Vec<String>) {
        let krate = self.get(of.0.0);
        let name = krate.modules[of.0.1].entries[of.1].name.clone();
        let mut comes: Vec<(usize, String)> = Vec::new();
        let mut goes: Vec<(usize, String)> = Vec::new();
        let has = |module: usize, ty: &Type| {
            let paths: Vec<_> = within(ty).into_iter().filter(|(path, _)| path.last() == Some(&name)).collect();
            !paths.is_empty() && self.resolve((of.0.0, module), paths).contains(&of)
        };
        let off = |cfg: &Gate| self.holds(&krate.package, cfg) == Some(false);
        let mut look = |module: usize, owner: Option<&str>, sig: &Signature, attrs: &[syn::Attribute]| {
            // Most functions have nothing to do with it.
            let gives = result(sig).is_some_and(|ty| has(module, ty));
            let bounds = paths_in(|_, generics| generics(&sig.generics)).into_iter().filter(|(path, _)| path.last() == Some(&name)).collect::<Vec<_>>();
            let given = sig.inputs.iter().any(|input| matches!(input, FnArg::Typed(input) if has(module, &input.ty))) || !bounds.is_empty() && self.resolve((of.0.0, module), bounds).contains(&of);
            if !(gives || given) || hidden(self, &krate.package, attrs) || marked(self, &krate.package, attrs, "deprecated") || conditions(attrs).is_none() {
                return;
            }
            let called = owner.map(|owner| format!("{owner}::")).unwrap_or_default();
            let way = format!("{called}{}({})", sig.ident, takes(sig));
            // What every value can do says least.
            let rank = if owner.is_none() || owner.is_some_and(|owner| owner.ends_with("Builder")) { 0 } else if named(sig) { 2 } else { 1 };
            if gives {
                comes.push((rank, format!("{way} -> {}", result(sig).map(tidy).unwrap_or_default())));
            } else {
                goes.push((rank, way));
            }
        };
        for (at, module) in krate.modules.iter().enumerate() {
            for (place, entry) in module.entries.iter().enumerate().filter(|(_, entry)| !entry.gates.iter().any(off)) {
                let Node::Item(item) = &entry.node else { continue };
                match &**item {
                    Item::Fn(item) if usable(((of.0.0, at), place)) => look(at, None, &item.sig, &item.attrs),
                    Item::Trait(item) if ((of.0.0, at), place) != of && usable(((of.0.0, at), place)) => item.items.iter().for_each(|part| if let TraitItem::Fn(part) = part { look(at, Some(&entry.name), &part.sig, &part.attrs) }),
                    _ => {}
                }
            }
        }
        for one in krate.impls.iter().filter(|one| one.item.trait_.is_none() && !one.gates.iter().any(off)) {
            let Some(owner) = word(&one.item.self_ty).filter(|owner| *owner != name) else { continue };
            let known = self.resolve((of.0.0, one.module), within(&one.item.self_ty).into_iter().take(1).collect());
            if known.iter().any(|place| usable(*place)) {
                one.item.items.iter().for_each(|part| if let ImplItem::Fn(part) = part && matches!(part.vis, Visibility::Public(_)) { look(one.module, Some(&owner), &part.sig, &part.attrs) });
            }
        }
        let best = |mut list: Vec<(usize, String)>| {
            list.sort_by_key(|(rank, way)| (*rank, way.len()));
            let mut seen = HashSet::new();
            list.into_iter().map(|(_, way)| way).filter(|way| seen.insert(way.clone())).take(3).collect::<Vec<_>>()
        };
        (best(comes), best(goes))
    }

    /// Who has a trait: every type of a kind, or some that are named.
    pub fn havers(&self, of: Place) -> Vec<String> {
        let krate = self.get(of.0.0);
        let name = &krate.modules[of.0.1].entries[of.1].name;
        let mut out: Vec<(bool, String)> = Vec::new();
        for one in &krate.impls {
            let Some((None, path, _)) = &one.item.trait_ else { continue };
            if path.segments.last().is_none_or(|last| last.ident != name) || !self.resolve((of.0.0, one.module), vec![(path.segments.iter().map(|part| part.ident.to_string()).collect(), path.leading_colon.is_some())]).contains(&of) {
                continue;
            }
            let open = one.item.generics.type_params().any(|param| word(&one.item.self_ty).is_some_and(|word| param.ident == word));
            let mut said = tidy(&one.item.self_ty);
            if open {
                let bounds = one.item.generics.type_params().filter(|param| said.contains(&param.ident.to_string())).map(tidy).chain(one.item.generics.where_clause.iter().map(|clause| tidy(&clause.predicates).trim_end_matches([',', ' ']).to_owned())).filter(|bound| bound.contains(':')).collect::<Vec<_>>();
                said = format!("every {said}{}", if bounds.is_empty() { String::new() } else { format!(" with {}", bounds.join(", ")) });
            }
            out.push((!open, said));
        }
        out.sort_by_key(|(open, _)| *open);
        let mut seen = HashSet::new();
        out.into_iter().map(|(_, said)| said).filter(|said| seen.insert(alike(said))).collect()
    }

    /// The types and traits that a signature names, and whether it takes them.
    pub fn mentioned(&self, at: At, sig: &Signature) -> Vec<(bool, Place)> {
        let given = paths_in(|types, generics| {
            sig.inputs.iter().for_each(|input| if let FnArg::Typed(input) = input { types(&input.ty) });
            generics(&sig.generics);
        });
        let mut out: Vec<(bool, Place)> = self.resolve(at, given).into_iter().map(|place| (true, place)).collect();
        let gives = result(sig).map(|ty| self.resolve(at, within(ty))).unwrap_or_default();
        gives.into_iter().for_each(|place| if !out.iter().any(|(_, known)| *known == place) { out.push((false, place)) });
        out
    }

    /// The types in a type.
    pub fn types_in(&self, at: At, ty: &Type) -> Vec<Place> {
        self.resolve(at, within(ty))
    }

    /// What a type hands on with `Deref`, or stands for as an alias.
    pub fn beneath(&self, of: Place) -> Option<Place> {
        let krate = self.get(of.0.0);
        if let Node::Item(item) = &krate.modules[of.0.1].entries[of.1].node
            && let Item::Type(item) = &**item
        {
            return self.types_in(of.0, &item.ty).into_iter().next();
        }
        self.impls(of, |one| {
            one.item.trait_.as_ref().filter(|(_, path, _)| path.segments.last().is_some_and(|last| last.ident == "Deref"))?;
            one.item.items.iter().find_map(|item| if let ImplItem::Type(item) = item { self.types_in((of.0.0, one.module), &item.ty).into_iter().next() } else { None })
        }).into_iter().next()
    }

    /// The traits a type has that are declared where they can be read.
    pub fn own_traits(&self, of: Place) -> Vec<Place> {
        let krate = self.get(of.0.0);
        let found = self.impls(of, |one| one.item.trait_.as_ref().map(|(_, path, _)| self.resolve((of.0.0, one.module), vec![(path.segments.iter().map(|part| part.ident.to_string()).collect(), path.leading_colon.is_some())])));
        let mut out: Vec<Place> = found.into_iter().flatten().collect();
        // What a trait builds on has methods for it, too.
        let Node::Item(item) = &krate.modules[of.0.1].entries[of.1].node else { return out };
        if let Item::Trait(item) = &**item {
            for bound in &item.supertraits {
                if let syn::TypeParamBound::Trait(bound) = bound {
                    out.extend(self.resolve(of.0, vec![(bound.path.segments.iter().map(|part| part.ident.to_string()).collect(), bound.path.leading_colon.is_some())]));
                }
            }
        }
        out.dedup();
        out
    }

    /// What a type has from traits that are declared elsewhere, mostly in the
    /// standard library: the one that gives it this member, if that is known,
    /// and those that may.
    pub fn lent(&self, of: Place, member: &str) -> (Option<&'static str>, Vec<String>) {
        /// Every type has these.
        const ALL: &[(&str, &str)] = &[("into", "Into"), ("try_into", "TryInto"), ("borrow", "Borrow"), ("borrow_mut", "BorrowMut"), ("type_id", "Any")];
        /// What these give besides the members that an impl has to write.
        const GIVE: &[(&str, &[&str])] = &[
            ("Clone", &["clone", "clone_from", "to_owned"]),
            ("Display", &["to_string", "fmt"]),
            ("Debug", &["fmt"]),
            ("Default", &["default"]),
            ("PartialEq", &["eq", "ne"]),
            ("PartialOrd", &["partial_cmp", "lt", "le", "gt", "ge"]),
            ("Ord", &["cmp", "max", "min", "clamp"]),
            ("Hash", &["hash", "hash_slice"]),
        ];
        /// An impl of these writes all that there is, or there is nothing.
        const DONE: &[&str] = &[
            "Copy", "Eq", "Send", "Sync", "Unpin", "Drop", "Freeze", "RefUnwindSafe", "UnwindSafe", "StructuralPartialEq", "From", "TryFrom", "Into", "TryInto", "FromStr", "AsRef", "AsMut", "Borrow", "BorrowMut", "DerefMut", "Index", "IndexMut",
            "IntoIterator", "FromIterator", "Extend", "Sum", "Product", "Add", "Sub", "Mul", "Div", "Rem", "Neg", "Not", "BitAnd", "BitOr", "BitXor", "Shl", "Shr", "AddAssign", "SubAssign", "MulAssign", "DivAssign", "RemAssign", "BitAndAssign",
            "BitOrAssign", "BitXorAssign", "ShlAssign", "ShrAssign", "Serialize", "Deserialize",
        ];
        let mut may: Vec<String> = Vec::new();
        let mut gives = ALL.iter().find(|(name, _)| *name == member).map(|(_, from)| *from);
        let mut see = |name: &str, said: String| match GIVE.iter().find(|(known, _)| *known == name) {
            Some((known, members)) => {
                if members.contains(&member) {
                    gives = Some(known);
                }
            }
            None if DONE.contains(&name) || may.contains(&said) => {}
            None => may.push(said),
        };
        for place in self.around(of) {
            let krate = self.get(place.0.0);
            derives(self, &krate.package, krate.modules[place.0.1].entries[place.1].attrs()).into_iter().filter(|(name, _)| GIVE.iter().any(|(known, _)| known == name)).for_each(|(name, _)| see(&name, String::new()));
            self.impls(place, |one| {
                let (_, path, _) = one.item.trait_.as_ref().filter(|_| !one.gates.iter().any(|gate| self.opens(place.0.0, gate) == Some(false)))?;
                let last = path.segments.last()?;
                let at = (place.0.0, one.module);
                if last.ident == "Deref" {
                    let target = one.item.items.iter().find_map(|item| if let ImplItem::Type(item) = item { Some(&item.ty) } else { None })?;
                    if self.types_in(at, target).is_empty() {
                        see("Deref", format!("Deref<Target = {}>", tidy(target)));
                    }
                } else if self.resolve(at, vec![(path.segments.iter().map(|part| part.ident.to_string()).collect(), path.leading_colon.is_some())]).is_empty() {
                    see(&last.ident.to_string(), last.ident.to_string());
                }
                None::<()>
            });
        }
        (gives, may)
    }

    /// The macros that may write more of a type or a trait than what was read:
    /// those whose rules are not known here, and derives of other crates.
    pub fn gaps(&self, of: Place, derived: bool) -> Vec<String> {
        /// These write only the trait of their name, or nothing that is called.
        const PLAIN: &[&str] = &["Clone", "Copy", "Debug", "Default", "Eq", "Hash", "Ord", "PartialEq", "PartialOrd", "Serialize", "Deserialize", "Error", "thread_local", "lazy_static", "compile_error", "macro_rules"];
        let mut out: Vec<String> = Vec::new();
        let mut add = |said: String| if !out.contains(&said) { out.push(said) };
        for place in self.around(of) {
            let krate = self.get(place.0.0);
            let entry = &krate.modules[place.0.1].entries[place.1];
            if let Node::Item(item) = &entry.node
                && let Item::Trait(item) = &**item
            {
                item.items.iter().filter_map(Body::call).for_each(|call| add(format!("{}!", tidy(&call.path))));
            }
            self.impls(place, |one| {
                one.item.items.iter().filter_map(Body::call).for_each(|call| add(format!("{}!", tidy(&call.path))));
                one.item.attrs.iter().filter(|attr| attr.path().segments.first().is_some_and(|first| KNOWN.iter().all(|known| first.ident != known))).for_each(|attr| add(format!("#[{}]", tidy(attr.path()))));
                None::<()>
            });
            for call in &krate.closed {
                let last = call.mac.path.segments.last().map(|last| last.ident.to_string()).unwrap_or_default();
                if !PLAIN.contains(&last.as_str()) && !last.contains("assert") && stands(&call.mac.tokens, &entry.name) {
                    add(format!("{}!", tidy(&call.mac.path)));
                }
            }
            if derived {
                derives(self, &krate.package, entry.attrs()).into_iter().filter(|(name, _)| !PLAIN.contains(&name.as_str())).for_each(|(name, _)| add(format!("#[derive({name})]")));
            }
        }
        out
    }

    /// A type or a trait with what one can call on it as well.
    pub fn around(&self, of: Place) -> Vec<Place> {
        let mut out = vec![of];
        let mut from = 0;
        for _ in 0..2 {
            let to = out.len();
            for at in from..to {
                for place in self.own_traits(out[at]).into_iter().chain(self.beneath(out[at])) {
                    if !out.contains(&place) {
                        out.push(place);
                    }
                }
            }
            from = to;
        }
        out
    }
}

/// Whether a name stands anywhere in these tokens.
pub fn stands(tokens: &TokenStream, name: &str) -> bool {
    tokens.clone().into_iter().any(|token| match token {
        TokenTree::Ident(word) => word == name,
        TokenTree::Group(group) => stands(&group.stream(), name),
        _ => false,
    })
}

/// Arrays of each length, and tuples, are one kind of thing.
fn alike(said: &str) -> String {
    match said.chars().next() {
        Some('[') => said.chars().filter(|c| !c.is_ascii_digit()).collect(),
        Some('(') if said.contains(',') => "(,)".to_owned(),
        _ => said.to_owned(),
    }
}

/// A function as it is declared, for a line of its own.
pub fn declared(sig: &Signature) -> String {
    format!("{};", signature(sig).trim_end_matches(','))
}
