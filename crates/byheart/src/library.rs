//! The declarations of installed packages, read when they are needed, and the
//! way from a name to what it stands for.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::declare::{Code, Item, Kind, Link, Member, Scope, Sort, What};
use crate::exports::{declaration, dependency, manifest, near, target};

/// One file that was read.
#[derive(Debug)]
pub struct File {
    pub path: PathBuf,
    pub code: Code,
}

/// A file, or a namespace in it by the items that lead there.
#[derive(Debug, Clone)]
pub struct Space {
    pub file: Rc<File>,
    pub path: Vec<usize>,
}

impl Space {
    pub fn scope(&self) -> &Scope {
        self.path.iter().fold(&self.file.code.scope, |scope, at| scope.items[*at].inner.as_ref().expect("only a namespace leads on"))
    }

    fn inner(&self, at: usize) -> Self {
        Self { file: self.file.clone(), path: self.path.iter().copied().chain([at]).collect() }
    }

    fn place(&self) -> Place {
        (Rc::as_ptr(&self.file) as usize, self.path.clone())
    }
}

/// Where something is, to know it again.
pub type Place = (usize, Vec<usize>);
type Seen = HashSet<(Place, String)>;

/// What a name leads to.
#[derive(Debug, Clone)]
pub enum Found {
    Space(Space),
    Item(Space, usize),
    /// A member, with the type that holds it.
    Member(Space, String, Member),
}

impl Found {
    pub fn space(&self) -> &Space {
        match self {
            Self::Space(space) | Self::Item(space, _) | Self::Member(space, ..) => space,
        }
    }

    pub fn item(&self) -> Option<&Item> {
        match self {
            Self::Item(space, at) => Some(&space.scope().items[*at]),
            _ => None,
        }
    }

    pub fn place(&self) -> Place {
        let (file, mut path) = self.space().place();
        match self {
            Self::Space(_) => {}
            Self::Item(_, at) => path.push(*at),
            Self::Member(_, _, member) => path.extend([usize::MAX, member.all.start]),
        }
        (file, path)
    }

    /// Its name behind those of the namespaces around it.
    pub fn full(&self) -> String {
        let space = self.space();
        let mut scope = &space.file.code.scope;
        let mut out = String::new();
        for at in &space.path {
            let item = &scope.items[*at];
            if item.sort == Sort::Namespace {
                out.push_str(&format!("{}.", item.name));
            }
            scope = item.inner.as_ref().expect("only a namespace leads on");
        }
        out + self.item().map_or("", |item| &item.name)
    }

    /// Everything in it that has a name of its own.
    pub fn tokens(&self) -> Range<usize> {
        match self {
            Self::Space(space) => 0..space.file.code.tokens.len(),
            Self::Item(..) => self.item().expect("an item").all.clone(),
            Self::Member(_, _, member) => member.all.clone(),
        }
    }
}

/// A type that is named in another one: its words, and where they stand.
#[derive(Debug, Clone)]
pub struct Mention {
    pub path: Vec<String>,
    pub at: usize,
    pub role: Role,
}

/// What a mentioned type is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// A part of the type itself.
    Part,
    /// What a function takes.
    Taken,
    /// What a member holds.
    Held,
    /// What a function gives back.
    Given,
}

/// Types that only change others. Nobody declares them, so what counts is
/// what stands in their angles.
const KEYWORDS: &[&str] = &["any", "as", "asserts", "bigint", "boolean", "const", "extends", "false", "in", "infer", "is", "keyof", "never", "new", "null", "number", "object", "out", "readonly", "string", "symbol", "this", "true", "typeof", "undefined", "unique", "unknown", "void"];

/// Types may be made of themselves, and some packages work whole programs out
/// in them. A member that is not found after so many steps is not looked for.
const STEPS: usize = 4_000;

#[derive(Default)]
pub struct Library {
    files: HashMap<PathBuf, Option<Rc<File>>>,
    /// What a name of a module leads to, by the file that uses it.
    opened: HashMap<(PathBuf, String), Vec<Space>>,
    steps: usize,
}

impl Library {
    pub fn load(&mut self, path: &Path) -> Option<Rc<File>> {
        // One file has many names: `./a/../b`, or a link that pnpm made.
        let path = path.canonicalize().ok()?;
        self.files.entry(path).or_insert_with_key(|path| Some(Rc::new(File { path: path.clone(), code: Code::read(crate::fence::text(path).ok()?) }))).clone()
    }

    /// The modules that were named by what was read so far.
    pub fn named(&self) -> HashSet<String> {
        let files = self.files.values().flatten();
        files.flat_map(|file| file.code.scope.imports.iter().chain(&file.code.scope.exports).filter_map(|link| link.from.clone()).chain(file.code.scope.stars.iter().cloned())).collect()
    }

    /// The packages that what was read so far hands on whole, and that are not here.
    pub fn lost(&mut self) -> BTreeSet<String> {
        let files: Vec<Rc<File>> = self.files.values().flatten().cloned().collect();
        let all = files.iter().flat_map(|file| file.code.scope.stars.iter().map(move |star| (file, star))).filter(|(_, star)| !star.starts_with('.'));
        all.filter(|(file, star)| self.open(file, star).is_empty()).map(|(_, star)| star.clone()).collect()
    }

    /// What code that imports `path` finds in this file.
    pub fn module(&mut self, file: &Path, path: &str) -> Vec<Space> {
        let Some(file) = self.load(file) else { return Vec::new() };
        let whole = Space { file: file.clone(), path: Vec::new() };
        let scope = &file.code.scope;
        let mut out: Vec<Space> = scope.items.iter().enumerate().filter(|(_, item)| item.sort == Sort::Module && item.name == path).map(|(at, _)| whole.inner(at)).collect();
        if out.is_empty() || scope.explicit || scope.items.iter().any(|item| item.exported) || !scope.stars.is_empty() {
            out.push(whole);
        }
        out
    }

    /// What a module leads to that is named in `file`.
    fn open(&mut self, file: &File, name: &str) -> Vec<Space> {
        let key = (file.path.clone(), name.to_owned());
        if let Some(known) = self.opened.get(&key) {
            return known.clone();
        }
        let path = if name.starts_with('.') {
            file.path.parent().and_then(|dir| declared(&dir.join(name)))
        } else if name.starts_with('#') {
            own_import(&file.path, name)
        } else {
            dependency(&file.path, name)
        };
        let spaces = path.map_or_else(Vec::new, |path| self.module(&path, name));
        self.opened.insert(key, spaces.clone());
        spaces
    }

    /// What `space` exports as `name`.
    pub fn exported(&mut self, space: &Space, name: &str) -> Vec<Found> {
        self.export(space, name, &mut Seen::new())
    }

    fn export(&mut self, space: &Space, name: &str, seen: &mut Seen) -> Vec<Found> {
        if !seen.insert((space.place(), name.to_owned())) {
            return Vec::new();
        }
        let file = space.file.clone();
        let scope = space.scope();
        let mut out = Vec::new();
        for link in scope.exports.iter().filter(|link| link.name == name) {
            out.extend(match &link.from {
                Some(from) => self.follow(&file, link, from, seen),
                None => match &link.what {
                    What::Name(own) => self.local(space, own, seen),
                    _ => Vec::new(),
                },
            });
        }
        let implicit = !scope.explicit && (!space.path.is_empty() || declares(&file.path));
        let counts = |item: &Item| if item.default { name == "default" } else { item.name == name && (item.exported || implicit) && item.sort != Sort::Module };
        out.extend(scope.items.iter().enumerate().filter(|(_, item)| counts(item)).map(|(at, _)| Found::Item(space.clone(), at)));
        if let Some(assigned) = scope.assigned.as_ref().filter(|_| out.is_empty()) {
            let whole = self.local(space, assigned, seen);
            if name == "default" || name == assigned {
                out.extend(whole);
            } else {
                out.extend(whole.iter().flat_map(|found| self.inside(found, name, seen)).collect::<Vec<_>>());
            }
        }
        if out.is_empty() && name != "default" {
            for star in &scope.stars {
                for next in self.open(&file, star) {
                    out.extend(self.export(&next, name, seen));
                }
            }
        }
        distinct(out)
    }

    fn follow(&mut self, file: &File, link: &Link, from: &str, seen: &mut Seen) -> Vec<Found> {
        let spaces = self.open(file, from);
        match &link.what {
            What::Name(name) => spaces.iter().flat_map(|space| {
                let found = self.export(space, name, seen);
                // `import React from` a module that is one with `export =`, or
                // a default that a bundler made of the whole.
                if found.is_empty() && name == "default" && space.scope().assigned.is_none() && !space.scope().explicit { vec![Found::Space(space.clone())] } else { found }
            }).collect(),
            _ => spaces.into_iter().map(|space| match space.scope().assigned.clone() {
                Some(assigned) => self.local(&space, &assigned, seen),
                None => vec![Found::Space(space)],
            }).collect::<Vec<_>>().concat(),
        }
    }

    /// What `name` means inside `space`: something of its own, of a space
    /// around it, or something it takes from elsewhere.
    fn local(&mut self, space: &Space, name: &str, seen: &mut Seen) -> Vec<Found> {
        if !seen.insert((space.place(), format!("local {name}"))) {
            return Vec::new();
        }
        let file = space.file.clone();
        for depth in (0..=space.path.len()).rev() {
            let around = Space { file: file.clone(), path: space.path[..depth].to_vec() };
            let scope = around.scope();
            let mut out: Vec<Found> = scope.items.iter().enumerate().filter(|(_, item)| item.name == name && item.sort != Sort::Module).map(|(at, _)| Found::Item(around.clone(), at)).collect();
            for link in scope.imports.iter().filter(|link| link.name == name) {
                out.extend(match (&link.from, &link.what) {
                    (Some(from), _) => self.follow(&file, link, from, seen),
                    (None, What::Path(path)) => {
                        let mut found = self.local(&around, &path[0], seen);
                        for part in &path[1..] {
                            found = found.iter().flat_map(|found| self.inside(found, part, seen)).collect();
                        }
                        found
                    }
                    _ => Vec::new(),
                });
            }
            if !out.is_empty() {
                return distinct(out);
            }
        }
        // `interface Window` and the like, which files add for everyone.
        let scope = &file.code.scope;
        let globals = scope.items.iter().enumerate().filter(|(_, item)| item.sort == Sort::Module && item.name == "global").map(|(at, _)| at);
        globals.map(|at| Space { file: file.clone(), path: vec![at] }).flat_map(|space| space.scope().items.iter().enumerate().filter(|(_, item)| item.name == name).map(|(at, _)| Found::Item(space.clone(), at)).collect::<Vec<_>>()).collect()
    }

    /// What a namespace has under `name`.
    fn inside(&mut self, found: &Found, name: &str, seen: &mut Seen) -> Vec<Found> {
        match found {
            Found::Space(space) => self.export(space, name, seen),
            Found::Item(space, at) if space.scope().items[*at].inner.is_some() => self.export(&space.inner(*at), name, seen),
            _ => Vec::new(),
        }
    }

    /// What a mentioned type is, seen from where it is mentioned.
    pub fn resolve(&mut self, space: &Space, path: &[String]) -> Vec<Found> {
        let Some((first, rest)) = path.split_first() else { return Vec::new() };
        let mut found = self.local(space, first, &mut Seen::new());
        for part in rest {
            found = found.iter().flat_map(|found| self.member(found, part)).collect();
        }
        found
    }

    /// What is called `name` in something: an export, a property, a method.
    pub fn member(&mut self, found: &Found, name: &str) -> Vec<Found> {
        self.steps = 0;
        distinct(self.held(found, name, &mut Seen::new()))
    }

    /// `seen` holds what is being looked at right now, to notice a circle.
    fn held(&mut self, found: &Found, name: &str, seen: &mut Seen) -> Vec<Found> {
        self.steps += 1;
        let here = (found.place(), name.to_owned());
        if self.steps > STEPS || seen.len() > 60 || !seen.insert(here.clone()) {
            return Vec::new();
        }
        let out = self.own(found, name, seen);
        seen.remove(&here);
        out
    }

    fn own(&mut self, found: &Found, name: &str, seen: &mut Seen) -> Vec<Found> {
        let space = found.space().clone();
        match found {
            Found::Space(space) => self.exported(space, name),
            Found::Member(_, owner, member) => {
                let kind = space.file.code.kind(member.rest.start);
                // A method has no members, but what a getter gives has.
                let getter = (member.all.start..member.rest.start).any(|at| space.file.code.word(at) == "get");
                let from = match kind {
                    Some(Kind::Mark(b'(')) if getter => space.file.code.next(member.rest.start),
                    Some(Kind::Mark(b'(' | b'<')) => return Vec::new(),
                    _ => member.rest.start,
                };
                let range = space.file.code.annotation(from..member.rest.end);
                self.within(&space, range, owner, name, seen)
            }
            Found::Item(_, at) => {
                let item = &space.scope().items[*at];
                match item.sort {
                    Sort::Namespace | Sort::Module => self.exported(&space.inner(*at), name),
                    Sort::Function => Vec::new(),
                    Sort::Type | Sort::Variable => self.within(&space, item.body.clone(), &item.name, name, seen),
                    Sort::Class | Sort::Interface | Sort::Enum => {
                        let own: Vec<Found> = space.file.code.members(item.body.clone()).into_iter().filter(|member| member.name == name && !member.hidden).map(|member| Found::Member(space.clone(), item.name.clone(), member)).collect();
                        if own.is_empty() { self.within(&space, item.named + 1..item.body.start.saturating_sub(1), &item.name, name, seen) } else { own }
                    }
                }
            }
        }
    }

    /// Looks for a member in a type as it is written: in its braces, in the
    /// types it is made of, and in what those change.
    fn within(&mut self, space: &Space, range: Range<usize>, owner: &str, name: &str, seen: &mut Seen) -> Vec<Found> {
        let code = &space.file.code;
        let mut out = Vec::new();
        let mut at = range.start;
        while at < range.end && out.is_empty() {
            let next = code.next(at).min(range.end);
            match code.tokens[at].kind {
                Kind::Mark(b'{') => out.extend(code.members(at + 1..next.saturating_sub(1).max(at + 1)).into_iter().filter(|member| member.name == name).map(|member| Found::Member(space.clone(), owner.to_owned(), member))),
                // What a function takes or gives is not a member of it.
                Kind::Mark(b'(') if next < range.end && code.kind(next) == Some(Kind::Arrow) => break,
                Kind::Mark(b'(') => out.extend(self.within(space, at + 1..next.saturating_sub(1).max(at + 1), owner, name, seen)),
                Kind::Word if !KEYWORDS.contains(&code.word(at)) => {
                    let (found, end) = self.reference(space, at, range.end, seen);
                    let angle = code.is(end, b'<') && end < range.end;
                    for found in &found {
                        out.extend(self.held(found, name, seen));
                    }
                    // `Omit<Options, 'a'>` has the members of `Options`.
                    if out.is_empty() && angle {
                        out.extend(self.within(space, end + 1..code.next(end).saturating_sub(1).max(end + 1), owner, name, seen));
                    }
                    at = if angle { code.next(end) } else { end };
                    continue;
                }
                _ => {}
            }
            at = next;
        }
        out
    }

    /// What the words at `at` name, and where they end: `A.B`, `import("x").C`,
    /// with a property behind it as in `A["b"]`.
    fn reference(&mut self, space: &Space, at: usize, end: usize, seen: &mut Seen) -> (Vec<Found>, usize) {
        let code = &space.file.code;
        let (mut found, mut here) = if code.word(at) == "import" && code.is(at + 1, b'(') {
            let name = code.word(at + 2).trim_matches(['"', '\'']).to_owned();
            (self.open(&space.file, &name).into_iter().map(Found::Space).collect(), code.next(at + 1))
        } else {
            let word = code.word(at).to_owned();
            (self.local(space, &word, &mut Seen::new()), at + 1)
        };
        while here + 1 < end && code.is(here, b'.') && code.kind(here + 1) == Some(Kind::Word) {
            let part = code.word(here + 1);
            found = found.iter().flat_map(|found| self.held(found, part, seen)).collect();
            here += 2;
        }
        let behind = if code.is(here, b'<') { code.next(here) } else { here };
        if behind + 2 < end && code.is(behind, b'[') && code.kind(behind + 1) == Some(Kind::Text) && code.is(behind + 2, b']') {
            let part = code.word(behind + 1).trim_matches(['"', '\'']).to_owned();
            return (found.iter().flat_map(|found| self.held(found, &part, seen)).collect(), behind + 3);
        }
        (found, here)
    }

    /// Members of what was read so far that are named like this one, each behind
    /// its type.
    pub fn members_like(&self, name: &str) -> Vec<String> {
        let mut held: BTreeMap<String, String> = BTreeMap::new();
        let mut files: Vec<&Rc<File>> = self.files.values().flatten().collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        for file in files {
            for item in file.code.scope.items.iter().filter(|item| matches!(item.sort, Sort::Class | Sort::Interface)) {
                for member in file.code.members(item.body.clone()).into_iter().filter(|member| !member.hidden) {
                    held.entry(member.name).or_insert_with(|| item.name.clone());
                }
            }
        }
        near(&held.keys().cloned().collect(), name).into_iter().map(|name| format!("{}.{name}", held[&name])).collect()
    }

    /// The names a space exports, in order, and whether each is there when the
    /// code runs.
    pub fn names(&mut self, space: &Space) -> Vec<(String, bool)> {
        let mut names = Vec::new();
        self.list(space, &mut names, &mut HashSet::new(), true);
        let mut seen = HashSet::new();
        names.retain(|name| seen.insert(name.clone()));
        let value = |found: &Found| found.item().is_none_or(|item| !matches!(item.sort, Sort::Interface | Sort::Type | Sort::Namespace));
        // A whole module is one, and need not be read to know that.
        let whole = |name: &str| space.scope().exports.iter().any(|link| link.name == name && link.what == What::Whole);
        names.into_iter().map(|name| (whole(&name) || self.exported(space, &name).iter().any(value), name)).map(|(value, name)| (name, value)).collect()
    }

    fn list(&mut self, space: &Space, names: &mut Vec<String>, seen: &mut HashSet<Place>, first: bool) {
        if !seen.insert(space.place()) {
            return;
        }
        let scope = space.scope();
        let implicit = !scope.explicit && (!space.path.is_empty() || declares(&space.file.path));
        names.extend(scope.exports.iter().map(|link| link.name.clone()).filter(|name| first || name != "default"));
        names.extend(scope.items.iter().filter(|item| (item.exported || implicit) && item.sort != Sort::Module && !item.default).map(|item| item.name.clone()));
        if first && scope.items.iter().any(|item| item.default) {
            names.push("default".into());
        }
        if let Some(assigned) = &scope.assigned {
            names.push("default".into());
            for found in self.local(space, assigned, &mut Seen::new()) {
                match &found {
                    Found::Space(next) => self.list(next, names, seen, false),
                    Found::Item(space, at) if found.item().is_some_and(|item| item.inner.is_some()) => self.list(&space.inner(*at), names, seen, false),
                    _ => {}
                }
            }
        }
        for star in &scope.stars {
            for next in self.open(&space.file, star) {
                self.list(&next, names, seen, false);
            }
        }
    }

    /// The types that something mentions, with what each of them is for.
    pub fn mentions(found: &Found) -> Vec<Mention> {
        let code = &found.space().file.code;
        let mut out = Vec::new();
        match found {
            Found::Space(_) => {}
            Found::Member(_, _, member) => {
                let part = if matches!(code.kind(member.rest.start), Some(Kind::Mark(b'(' | b'<'))) { Role::Given } else { Role::Part };
                mention(code, member.rest.clone(), part, &mut out);
            }
            Found::Item(..) => {
                let item = found.item().expect("an item");
                match item.sort {
                    Sort::Function => mention(code, item.body.clone(), Role::Given, &mut out),
                    Sort::Type | Sort::Variable => mention(code, item.body.clone(), Role::Part, &mut out),
                    Sort::Interface => {
                        let heritage = item.named + 1..item.body.start.saturating_sub(1);
                        let from = heritage.clone().find(|at| code.word(*at) == "extends" && (*at == heritage.start || code.is(*at - 1, b'>') && !inside(code, heritage.start, *at)));
                        mention(code, from.unwrap_or(heritage.end)..heritage.end, Role::Part, &mut out);
                        mention(code, item.body.clone(), Role::Held, &mut out);
                    }
                    Sort::Class => {
                        let heritage = item.named + 1..item.body.start.saturating_sub(1);
                        let from = heritage.clone().find(|at| code.word(*at) == "extends" && !inside(code, heritage.start, *at)).map_or(heritage.end, |at| at + 1);
                        mention(code, from..code.next(from.min(heritage.end)).min(heritage.end), Role::Part, &mut out);
                        for member in code.members(item.body.clone()).into_iter().filter(|member| !member.hidden) {
                            let mut own = Vec::new();
                            mention(code, member.rest.clone(), Role::Given, &mut own);
                            // What a class is made with counts for more than what one of its methods takes.
                            let made = member.name == "constructor";
                            out.extend(own.into_iter().filter(|own| own.role == Role::Taken).map(|own| Mention { role: if made { Role::Taken } else { Role::Held }, ..own }));
                        }
                    }
                    Sort::Enum | Sort::Namespace | Sort::Module => {}
                }
            }
        }
        out
    }
}

/// Whether `at` stands inside the angles that open at `open`.
fn inside(code: &Code, open: usize, at: usize) -> bool {
    code.is(open, b'<') && at < code.next(open)
}

/// Collects the types in a piece of code. `role` is what one has that stands
/// in no brackets.
fn mention(code: &Code, range: Range<usize>, role: Role, out: &mut Vec<Mention>) {
    let (mut at, mut now) = (range.start, role);
    while at < range.end {
        let next = code.next(at).min(range.end);
        let inner = at + 1..next.saturating_sub(1).max(at + 1);
        match code.tokens[at].kind {
            Kind::Mark(b';') => now = role,
            Kind::Mark(b'{') => {
                for member in code.members(inner) {
                    let held = if matches!(code.kind(member.rest.start), Some(Kind::Mark(b'(' | b'<'))) || now == Role::Given { Role::Given } else { Role::Held };
                    mention(code, member.rest, if now == Role::Taken { Role::Taken } else { held }, out);
                }
            }
            Kind::Mark(b'(') => {
                let takes = next < range.end && matches!(code.tokens[next].kind, Kind::Arrow | Kind::Mark(b':')) || at == range.start || code.is(at - 1, b'>');
                if takes {
                    mention(code, inner, Role::Taken, out);
                    if now != Role::Taken {
                        now = Role::Given;
                    }
                } else {
                    mention(code, inner, now, out);
                }
            }
            // The types a function leaves open say little about how it is called.
            Kind::Mark(b'<') if next < range.end && code.is(next, b'(') => {}
            Kind::Mark(b'<') => mention(code, inner, now, out),
            Kind::Word if !KEYWORDS.contains(&code.word(at)) => {
                let mut end = at + 1;
                while end + 1 < range.end && code.is(end, b'.') && code.kind(end + 1) == Some(Kind::Word) {
                    end += 2;
                }
                let before = if at == range.start { None } else { Some(code.tokens[at - 1].kind) };
                // `name: Type`, but `a ? Type : Type`.
                let label = matches!(before, None | Some(Kind::Mark(b'(' | b',' | b'[' | b'{' | b';' | b'.'))) && matches!(code.kind(end), Some(Kind::Mark(b':' | b'?')));
                if !label && !matches!(code.kind(end), Some(Kind::Mark(b'('))) {
                    out.push(Mention { path: (at..end).step_by(2).map(|at| code.word(at).to_owned()).collect(), at, role: now });
                }
                at = end;
                continue;
            }
            Kind::Mark(b'[') => mention(code, inner, now, out),
            _ => {}
        }
        at = next;
    }
}

pub fn distinct(found: Vec<Found>) -> Vec<Found> {
    let mut seen = HashSet::new();
    found.into_iter().filter(|found| seen.insert(found.place())).collect()
}

pub fn declares(file: &Path) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|end| file.to_string_lossy().ends_with(end))
}

/// The declarations behind a relative path. Some packages are built with the
/// `./a.ts` of their sources still in it.
fn declared(path: &Path) -> Option<PathBuf> {
    let built = || {
        let text = path.to_string_lossy();
        let swaps = [(".ts", ".d.ts"), (".mts", ".d.mts"), (".cts", ".d.cts"), (".tsx", ".d.ts")];
        swaps.iter().filter_map(|(from, to)| Some(PathBuf::from(format!("{}{to}", text.strip_suffix(from)?)))).find(|path| path.is_file())
    };
    declaration(path).or_else(built)
}

/// What `#name` stands for in the package this file belongs to.
fn own_import(file: &Path, name: &str) -> Option<PathBuf> {
    let dir = file.ancestors().skip(1).find(|dir| dir.join("package.json").is_file())?;
    let manifest = manifest(dir);
    let map = manifest["imports"].as_object()?;
    let path = match map.get(name) {
        Some(value) => target(value)?.to_owned(),
        None => map.iter().find_map(|(key, value)| {
            let (before, after) = key.split_once('*')?;
            Some(target(value)?.replace('*', name.strip_prefix(before)?.strip_suffix(after)?))
        })?,
    };
    if path.starts_with('.') { declared(&dir.join(path.trim_start_matches("./"))) } else { dependency(file, &path) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names and what they lead to, as `name -> declared name in its file`.
    fn leads(files: &[(&str, &str)], names: &[&str]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut library = Library::default();
        let spaces = library.module(&dir.path().join("index.d.ts"), "main");
        let mut out = Vec::new();
        for name in names {
            let mut parts = name.split('.');
            let first = parts.next().unwrap();
            let mut found: Vec<Found> = distinct(spaces.iter().flat_map(|space| library.exported(space, first)).collect());
            for part in parts {
                found = distinct(found.iter().flat_map(|found| library.member(found, part)).collect());
            }
            let file = |space: &Space| space.file.path.file_name().unwrap().to_string_lossy().into_owned();
            let told: Vec<String> = found.iter().map(|found| match found {
                Found::Space(space) => format!("all of {}", file(space)),
                Found::Member(space, owner, member) => format!("{owner}.{} in {}", member.name, file(space)),
                Found::Item(space, _) => format!("{} in {}", found.item().unwrap().name, file(space)),
            }).collect();
            out.push(format!("{name}: {}", if told.is_empty() { "nothing".to_owned() } else { told.join(" + ") }));
        }
        out
    }

    #[test]
    fn exports_are_followed_through_files_and_packages() {
        let files = [
            ("index.d.ts", "import type { A as First } from './a.js';\nexport { First, First as Second };\nexport * from './b';\nexport * as all from './b';\nimport * as inner from './a';\nexport { inner };\nexport { default as made } from './a';\nexport { far } from 'far';\nexport { gone } from './gone';\n"),
            ("a.d.ts", "export interface A { b: { deep: { er: string } }; self: A }\ndeclare const main: A;\nexport default main;\n"),
            // Two files that lead to each other.
            ("b.d.ts", "export * from './index';\nexport declare class B<T> extends Base<T> { own: 1 }\ndeclare class Base<T> { given: T }\nexport default B;\n"),
            ("node_modules/far/package.json", r#"{ "types": "far.d.mts" }"#),
            ("node_modules/far/far.d.mts", "export declare function far(): void;\n"),
        ];
        let names = ["First", "Second", "B", "B.given", "all.B.own", "inner.A", "made", "made.b.deep.er", "First.self.self.b", "far", "gone", "nothing"];
        let want = ["First: A in a.d.ts", "Second: A in a.d.ts", "B: B in b.d.ts", "B.given: Base.given in b.d.ts", "all.B.own: B.own in b.d.ts", "inner.A: A in a.d.ts", "made: main in a.d.ts", "made.b.deep.er: A.er in a.d.ts", "First.self.self.b: A.b in a.d.ts", "far: far in far.d.mts", "gone: nothing", "nothing: nothing"];
        assert_eq!(leads(&files, &names), want);
    }

    #[test]
    fn a_module_may_be_declared_or_be_one_thing() {
        let declared = [("index.d.ts", "declare module 'other' { export const no: 1; }\ndeclare module 'main' {\n  import { Deep } from 'other';\n  export function run(): void;\n  export namespace Kit { const tool: 1; export import Again = Kit; }\n}\n")];
        assert_eq!(leads(&declared, &["run", "Kit.tool", "no"]), ["run: run in index.d.ts", "Kit.tool: tool in index.d.ts", "no: nothing"]);
        let one = [("index.d.ts", "export = make;\ndeclare function make(): make.Made;\ndeclare namespace make { interface Made { stop(): void } }\n")];
        assert_eq!(leads(&one, &["Made", "Made.stop"]), ["Made: Made in index.d.ts", "Made.stop: Made.stop in index.d.ts"]);
    }
}
