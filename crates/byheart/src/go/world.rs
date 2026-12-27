//! The packages behind an answer, each read once: what they declare, what a
//! name in one of their files means, and what a type has with all that is
//! embedded in it.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::mods::{Env, Kind, Module, Place, dotted, major};
use super::read::{self, Declared, Field, File, Item, Made, Node, Shape, Type, last};
use super::scan::exported;
use super::tags::{self, Needs};

/// From so many files on, a package is read by several threads.
const MANY: usize = 24;
/// Types that embed types that embed types are followed so far.
const DEEP: usize = 8;

pub struct Source {
    pub path: PathBuf,
    pub text: String,
    pub needs: Needs,
    pub file: File,
}

pub struct Package {
    /// What an import names it by.
    pub path: String,
    /// What code calls it.
    pub name: String,
    pub dir: PathBuf,
    pub module: Module,
    pub files: Vec<Source>,
    /// Everything at the top of its files, what is built here first.
    index: HashMap<String, Vec<(usize, usize)>>,
    /// The methods of each type.
    methods: HashMap<String, Vec<(usize, usize)>>,
    /// Every file was read, and they agree on the name of the package.
    pub exact: bool,
    examples: OnceCell<Vec<Example>>,
}

/// `ExampleClient_Do`, for `Client.Do`.
pub struct Example {
    pub of: String,
    pub code: String,
}

/// A declaration, or a part of a type that is one.
#[derive(Clone)]
pub struct Spot {
    pub package: Rc<Package>,
    pub file: usize,
    pub item: usize,
    /// The field of a struct, or what an interface asks for.
    pub inner: Option<usize>,
}

/// A type that is still to be looked into, the embedded types on the way to it,
/// and whether its methods count.
type Step = (Spot, Vec<String>, bool);

impl PartialEq for Spot {
    fn eq(&self, other: &Self) -> bool {
        self.package.path == other.package.path && (self.file, self.item, self.inner) == (other.file, other.item, other.inner)
    }
}

/// What a type has, by its own or from what is embedded in it.
#[derive(Clone)]
pub struct Member {
    pub spot: Spot,
    pub name: String,
    /// The embedded types on the way to it, the nearest first.
    pub via: Vec<String>,
    pub method: bool,
}

/// All that a type has, and what of it could not be read.
#[derive(Default)]
pub struct Members {
    pub all: Vec<Member>,
    pub gaps: Vec<String>,
}

pub struct World {
    pub env: Env,
    packages: RefCell<HashMap<String, Option<Rc<Package>>>>,
}

/// The files of a folder that belong to a package, by name.
fn files(dir: &Path, tests: bool) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path());
    let mut out: Vec<PathBuf> = entries.filter(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.ends_with(".go") && !name.starts_with(['_', '.']) && name.ends_with("_test.go") == tests && path.is_file()
    }).collect();
    out.sort();
    out
}

/// Does the same for every one of these, with several threads when they are many.
pub fn each<T: Sync, U: Send>(all: &[T], one: impl Fn(&T) -> U + Sync) -> Vec<U> {
    if all.len() < MANY {
        return all.iter().map(one).collect();
    }
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    let mut out: Vec<(usize, U)> = std::thread::scope(|scope| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = all.get(at) else { return out };
                out.push((at, one(item)));
            }
        };
        let running: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        running.into_iter().flat_map(|thread| thread.join().expect("no reader fails")).collect()
    });
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, item)| item).collect()
}

impl Package {
    /// Reads the package in a folder. None when it has no code that is meant to
    /// be imported.
    pub fn read(path: &str, dir: &Path, module: Module, minor: u32) -> Option<Self> {
        let paths = files(dir, false);
        let read = |path: &PathBuf| {
            let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
            let needs = tags::needs(&path.file_name().unwrap_or_default().to_string_lossy(), &text, minor);
            Some(Source { path: path.clone(), file: read::file(&text), needs, text })
        };
        let found = each(&paths, read);
        let mut whole = found.iter().all(Option::is_some);
        let mut files: Vec<Source> = found.into_iter().flatten().filter(|source| !source.needs.never && source.file.package != "documentation").collect();
        // A program beside a library has another name, and is left out.
        let mut names: HashMap<String, (bool, bool, usize)> = HashMap::new();
        for source in &files {
            let known = names.entry(source.file.package.clone()).or_default();
            *known = (known.0 || source.needs.met, source.file.package != "main", known.2 + 1);
        }
        let name = names.iter().max_by_key(|(name, about)| (**about, std::cmp::Reverse((*name).clone()))).map(|(name, _)| name.clone())?;
        whole &= names.keys().all(|other| *other == name || other == "main");
        files.retain(|source| source.file.package == name);
        whole &= files.iter().all(|source| !source.file.broken);
        let mut order: Vec<usize> = (0..files.len()).collect();
        order.sort_by_key(|at| !files[*at].needs.met);
        let mut out = Self { path: path.to_owned(), name, dir: dir.to_path_buf(), module, files, index: HashMap::new(), methods: HashMap::new(), exact: whole, examples: OnceCell::new() };
        for file in order {
            for (at, item) in out.files[file].file.items.iter().enumerate() {
                match item.func().and_then(|func| func.of.as_ref()) {
                    Some(of) => out.methods.entry(of.name.clone()).or_default().push((file, at)),
                    None => out.index.entry(item.name.clone()).or_default().push((file, at)),
                }
            }
        }
        Some(out)
    }

    /// Everything that is declared at the top under a name.
    pub fn all(self: &Rc<Self>, name: &str) -> Vec<Spot> {
        self.index.get(name).into_iter().flatten().map(|(file, item)| Spot { package: self.clone(), file: *file, item: *item, inner: None }).collect()
    }

    pub fn top(self: &Rc<Self>, name: &str) -> Option<Spot> {
        let (file, item) = *self.index.get(name)?.first()?;
        Some(Spot { package: self.clone(), file, item, inner: None })
    }

    /// The names that others can use.
    pub fn public(&self) -> BTreeSet<String> {
        self.index.keys().filter(|name| exported(name)).cloned().collect()
    }

    /// Everything that others can use, each name once, by file and place.
    pub fn items(self: &Rc<Self>) -> Vec<Spot> {
        let mut out: Vec<Spot> = self.index.iter().filter(|(name, _)| exported(name)).map(|(_, places)| Spot { package: self.clone(), file: places[0].0, item: places[0].1, inner: None }).collect();
        out.sort_by_key(|spot| (spot.file, spot.item));
        out
    }

    /// The methods that a type has by itself.
    pub fn methods(self: &Rc<Self>, name: &str) -> Vec<Spot> {
        let mut known = HashSet::new();
        let mut out: Vec<Spot> = self.methods.get(name).into_iter().flatten().map(|(file, item)| Spot { package: self.clone(), file: *file, item: *item, inner: None }).filter(|spot| known.insert(spot.item().name.clone())).collect();
        out.sort_by_key(|spot| (spot.file, spot.item));
        out
    }

    /// The types that have a method of this name.
    pub fn having(&self, method: &str) -> Vec<String> {
        let mut out: Vec<String> = self.methods.iter().filter(|(_, places)| places.iter().any(|(file, item)| self.files[*file].file.items[*item].name == method)).map(|(name, _)| name.clone()).collect();
        out.sort();
        out
    }

    /// What the package says of itself.
    pub fn doc(&self) -> &str {
        self.files.iter().map(|source| source.file.doc.as_str()).max_by_key(|doc| doc.len()).unwrap_or_default()
    }

    pub fn examples(&self) -> &[Example] {
        self.examples.get_or_init(|| {
            let mut out = Vec::new();
            for path in files(&self.dir, true) {
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if !text.contains("func Example") {
                    continue;
                }
                for item in read::file(&text).items {
                    let Some(body) = item.func().and_then(|func| func.body.clone()) else { continue };
                    let Some(name) = item.name.strip_prefix("Example") else { continue };
                    // What begins with a small letter tells two examples apart.
                    let parts: Vec<&str> = name.split('_').filter(|part| exported(part)).collect();
                    out.push(Example { of: parts.join("."), code: dedent(&text[body.start + 1..body.end - 1]) });
                }
            }
            out
        })
    }
}

/// The lines of a body, as far left as they go.
pub fn dedent(body: &str) -> String {
    if !body.contains('\n') {
        return body.trim().to_owned();
    }
    let lines: Vec<&str> = body.lines().skip_while(|line| line.trim().is_empty()).collect();
    let deep = lines.iter().filter(|line| !line.trim().is_empty()).map(|line| line.len() - line.trim_start_matches('\t').len()).min().unwrap_or(0);
    let text = lines.iter().map(|line| line.get(deep..).unwrap_or_default().trim_end().replace('\t', "    ")).collect::<Vec<_>>().join("\n");
    text.trim_end().to_owned()
}

impl Spot {
    pub fn source(&self) -> &Source {
        &self.package.files[self.file]
    }

    pub fn item(&self) -> &Item {
        &self.source().file.items[self.item]
    }

    pub fn declared(&self) -> Option<&Declared> {
        if let (Node::Type(kind), None) = (&self.item().node, self.inner) { Some(kind) } else { None }
    }

    pub fn field(&self) -> Option<&Field> {
        let (Node::Type(kind), Some(at)) = (&self.item().node, self.inner) else { return None };
        if let Shape::Struct(fields) | Shape::Interface(fields) = &kind.kind.shape { fields.get(at) } else { None }
    }

    pub fn doc(&self) -> &str {
        self.field().map_or(&self.item().doc, |field| &field.doc)
    }

    pub fn line(&self) -> usize {
        self.field().map_or(self.item().line, |field| field.line)
    }

    /// `Client.Do`, and `Client` for the type itself.
    pub fn called(&self) -> String {
        let item = self.item();
        match (self.field(), item.func().and_then(|func| func.of.as_ref())) {
            (Some(field), _) => format!("{}.{}", item.name, field.name),
            (_, Some(of)) => format!("{}.{}", of.name, item.name),
            _ => item.name.clone(),
        }
    }

    /// The type that it is a part of.
    pub fn owner(&self) -> Option<Self> {
        if self.inner.is_some() {
            return Some(Self { inner: None, ..self.clone() });
        }
        self.package.top(&self.item().func()?.of.as_ref()?.name)
    }
}

/// The names that a package is likely to have, judged by its path.
pub fn guesses(path: &str) -> Vec<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    if parts.len() > 1 && parts.last().is_some_and(|part| major(part)) {
        parts.pop();
    }
    let end = parts.last().copied().unwrap_or_default();
    // `gopkg.in/yaml.v3`, `go-redis`, `nats.go`.
    let end = end.rsplit_once('.').filter(|(_, part)| major(part)).map_or(end, |(name, _)| name);
    let mut out = vec![end.to_owned()];
    let bare = end.strip_prefix("go-").or_else(|| end.strip_prefix("go.")).unwrap_or(end);
    let bare = ["-go", ".go"].iter().find_map(|tail| bare.strip_suffix(tail)).unwrap_or(bare);
    for more in [bare.to_owned(), bare.replace(['-', '.'], ""), bare.replace(['-', '.'], "_"), bare.rsplit(['-', '.']).next().unwrap_or(bare).to_owned()] {
        if !more.is_empty() && !out.contains(&more) {
            out.push(more);
        }
    }
    out
}

impl World {
    pub fn new(env: Env) -> Self {
        Self { env, packages: RefCell::default() }
    }

    /// That of the Go which builds the project.
    pub fn minor(&self) -> u32 {
        self.env.std().and_then(|std| std.version.split('.').nth(1)?.parse().ok()).unwrap_or(self.env.asked().1)
    }

    pub fn package(&self, path: &str) -> Option<Rc<Package>> {
        if let Some(known) = self.packages.borrow().get(path) {
            return known.clone();
        }
        let found = match self.env.place(path) {
            Place::Here(dir, module) => Package::read(path, &dir, module, self.minor()).map(Rc::new),
            _ => None,
        };
        self.packages.borrow_mut().insert(path.to_owned(), found.clone());
        found
    }

    /// The same for a folder that is known already.
    pub fn package_in(&self, path: &str, dir: &Path, module: &Module) -> Option<Rc<Package>> {
        if let Some(known) = self.packages.borrow().get(path) {
            return known.clone();
        }
        let found = Package::read(path, dir, module.clone(), self.minor()).map(Rc::new);
        self.packages.borrow_mut().insert(path.to_owned(), found.clone());
        found
    }

    /// The path of the package that a file calls by this name.
    pub fn imported(&self, file: &File, name: &str) -> Option<String> {
        if let Some(own) = file.imports.iter().find(|import| import.name.as_deref() == Some(name)) {
            return Some(own.path.clone());
        }
        let bare: Vec<&str> = file.imports.iter().filter(|import| import.name.is_none()).map(|import| import.path.as_str()).collect();
        // Most are called what their path ends in, and need not be opened.
        let guessed = bare.iter().find(|path| guesses(path).first().is_some_and(|guess| guess == name));
        guessed.or_else(|| bare.iter().find(|path| self.package(path).is_some_and(|package| package.name == name))).map(|path| (*path).to_owned())
    }

    /// The declaration that a type's name means in a file: `Router` or `http.Client`.
    pub fn named(&self, at: &Spot, name: &str) -> Option<Spot> {
        match name.split_once('.') {
            Some((package, name)) => self.package(&self.imported(&at.source().file, package)?)?.top(name),
            None => at.package.top(name),
        }
    }

    /// The type of a value, as far as its declaration tells.
    pub fn held(&self, spot: &Spot) -> Option<Spot> {
        if spot.declared().is_some() {
            return Some(spot.clone());
        }
        let of = |at: &Spot, kind: &Type| kind.name().and_then(|name| self.named(at, name)).filter(|spot| spot.declared().is_some());
        if let Some(field) = spot.field() {
            return of(spot, &field.kind);
        }
        match &spot.item().node {
            Node::Var(value) | Node::Const(value) => match (&value.kind, &value.made) {
                (Some(kind), _) | (None, Some(Made::Of(kind))) => of(spot, kind),
                (None, Some(Made::By(name))) => {
                    let by = self.named(spot, name)?;
                    of(&by, &by.item().func()?.sign.gives.first()?.kind)
                }
                _ => None,
            },
            Node::Func(func) => of(spot, &func.sign.gives.first()?.kind),
            Node::Type(_) => None,
        }
    }

    /// All that a type has. What stands nearer hides what is embedded deeper.
    pub fn members(&self, spot: &Spot) -> Members {
        let mut out = Members::default();
        let mut known: HashSet<String> = HashSet::new();
        let mut seen: Vec<Spot> = Vec::new();
        let mut level: Vec<Step> = vec![(spot.clone(), Vec::new(), true)];
        for _ in 0..DEEP {
            let (mut next, mut here): (Vec<Step>, Vec<Member>) = (Vec::new(), Vec::new());
            while let Some((at, via, methods)) = level.pop() {
                if seen.contains(&at) {
                    continue;
                }
                seen.push(at.clone());
                let Some(declared) = at.declared() else { continue };
                if methods && !declared.alias {
                    here.extend(at.package.methods(&at.item().name).into_iter().map(|spot| Member { name: spot.item().name.clone(), spot, via: via.clone(), method: true }));
                }
                match &declared.kind.shape {
                    Shape::Struct(fields) => for (inner, field) in fields.iter().enumerate() {
                        here.push(Member { spot: Spot { inner: Some(inner), ..at.clone() }, name: field.name.clone(), via: via.clone(), method: false });
                        if field.embedded {
                            match field.kind.name().and_then(|name| self.named(&at, name)) {
                                Some(found) => next.push((found, [via.as_slice(), std::slice::from_ref(&field.name)].concat(), true)),
                                None => out.gap(&field.kind.text),
                            }
                        }
                    },
                    Shape::Interface(fields) => for (inner, field) in fields.iter().enumerate() {
                        if !field.embedded {
                            here.push(Member { spot: Spot { inner: Some(inner), ..at.clone() }, name: field.name.clone(), via: via.clone(), method: true });
                        } else if let Some(name) = field.kind.name() {
                            // What an interface embeds it asks for by itself.
                            match self.named(&at, name) {
                                Some(found) => level.push((found, [via.as_slice(), std::slice::from_ref(&field.name)].concat(), true)),
                                None if matches!(name, "comparable" | "any") => {}
                                None if name == "error" => {}
                                None => out.gap(&field.kind.text),
                            }
                        }
                    },
                    // `type A B` has the fields of B, `type A = B` its methods too.
                    Shape::Named(name) => match self.named(&at, name) {
                        Some(found) => {
                            let asks = matches!(found.declared().map(|kind| &kind.kind.shape), Some(Shape::Interface(_)));
                            level.push((found, via, declared.alias || asks));
                        }
                        None if name.contains('.') => out.gap(name),
                        None => {}
                    },
                    Shape::Pointer(kind) => if let Some(found) = kind.name().and_then(|name| self.named(&at, name)) {
                        level.push((found, via, declared.alias));
                    },
                    _ => {}
                }
            }
            let names: Vec<String> = here.iter().map(|member| member.name.clone()).collect();
            for member in here {
                if !known.contains(&member.name) && !out.all.iter().any(|other| other.name == member.name) {
                    out.all.push(member);
                }
            }
            known.extend(names);
            if next.is_empty() {
                break;
            }
            level = next;
        }
        out
    }

    /// The packages that lie below a folder of a module, with their folders. What
    /// is only for the module itself, a test or a program is left out.
    pub fn below(&self, module: &Module, path: &str, most: usize) -> Vec<(String, PathBuf)> {
        let base = if module.kind == Kind::Std { module.dir.join(path) } else { module.dir.join(path.strip_prefix(&module.path).unwrap_or_default().trim_start_matches('/')) };
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        let mut next = std::collections::VecDeque::from([(path.to_owned(), base)]);
        while let Some((path, dir)) = next.pop_front() {
            let mut folders: Vec<(String, PathBuf)> = Vec::new();
            for entry in std::fs::read_dir(&dir).into_iter().flatten().filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                // Another module may lie in a folder of a repository.
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) && !name.starts_with(['_', '.']) && !matches!(name.as_str(), "internal" | "testdata" | "vendor" | "node_modules" | "cmd") && !entry.path().join("go.mod").is_file() {
                    folders.push((if path.is_empty() { name } else { format!("{path}/{name}") }, entry.path()));
                }
            }
            folders.sort();
            for (path, dir) in folders {
                if out.len() == most {
                    return out;
                }
                if !files(&dir, false).is_empty() {
                    out.push((path.clone(), dir.clone()));
                }
                next.push_back((path, dir));
            }
        }
        out
    }
}

impl Members {
    fn gap(&mut self, of: &str) {
        if !self.gaps.iter().any(|gap| gap == of) {
            self.gaps.push(of.to_owned());
        }
    }

    pub fn get(&self, name: &str) -> Option<&Member> {
        self.all.iter().find(|member| member.name == name)
    }

    /// The names that others can use.
    pub fn public(&self) -> BTreeSet<String> {
        self.all.iter().map(|member| member.name.clone()).filter(|name| exported(name)).collect()
    }
}

/// Whether only code beside a package may import it.
pub fn internal(path: &str) -> bool {
    path.split('/').any(|part| part == "internal") || !dotted(path) && path.starts_with("vendor/")
}

/// The type's own name in what a signature says: `*http.Client` is `Client`.
pub fn is(world: &World, at: &Spot, kind: &Type, wanted: &Spot) -> bool {
    let name = &wanted.item().name;
    kind.name().is_some_and(|text| last(text) == name && world.named(at, text).is_some_and(|found| found == *wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_tells_what_a_package_may_be_called() {
        for (path, name) in [("net/http", "http"), ("example.com/chi/v5", "chi"), ("gopkg.in/yaml.v3", "yaml"), ("example.com/go-redis/v9", "redis"), ("example.com/nats.go", "nats"), ("example.com/go-shell-words", "shellwords"), ("example.com/kafka-go", "kafka"), ("v2", "v2")] {
            assert!(guesses(path).contains(&name.to_owned()), "{path}: {:?}", guesses(path));
        }
    }

    #[test]
    fn a_body_loses_what_all_its_lines_begin_with() {
        assert_eq!(dedent("\n\ta()\n\n\tif b {\n\t\tc()\n\t}\n"), "a()\n\nif b {\n    c()\n}");
    }
}
