//! What a file of Go takes from other packages, and whether the versions that
//! `go.mod` asks for have it. It speaks only when all that could have it was
//! read, and is silent about everything else.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::mods::{Env, Kind, Module, Place, dotted, major};
use super::read::{self, Import, Parser};
use super::scan::{Kind as Token, Scan, exported};
use super::tags;
use super::world::{self, Package, World, guesses, internal};
use crate::calls::closest;
use crate::changed::mention;
use crate::exports::near;
use crate::origin::holds;

/// So many packages of a module are looked through for a name.
const PACKAGES: usize = 400;

pub enum End {
    /// It is there, in this module.
    Open(String),
    /// It is not, and this is why.
    Closed(String),
    Unsure,
}

/// `http.Client`, where `http` can only be the package.
pub struct Use {
    pub local: String,
    pub name: String,
    pub line: usize,
    /// The token of the name.
    pub at: usize,
}

/// What a file takes from others.
pub struct Sight {
    pub imports: Vec<Import>,
    pub uses: Vec<Use>,
}

/// Whether the tools of Go pass over a file or a folder.
fn aside(file: &Path) -> bool {
    file.components().any(|part| {
        let name = part.as_os_str().to_string_lossy();
        matches!(&*name, "testdata" | "vendor") || name.starts_with('_') || name.starts_with('.') && name.len() > 2
    })
}

impl Sight {
    /// None for a file that is never compiled, or that has something in it which
    /// is no Go.
    pub fn of(file: &str, scan: &Scan, minor: u32) -> Option<Self> {
        let read = read::file(scan.text);
        let name = Path::new(file).file_name().unwrap_or_default().to_string_lossy();
        if read.broken || aside(Path::new(file)) || !tags::needs(&name, scan.text, minor).anywhere {
            return None;
        }
        // Each name belongs to the package until something else is called so in
        // the same declaration.
        let mut uses = Vec::new();
        let mut taken: HashSet<&str> = HashSet::new();
        let mut deep = 0;
        for (at, token) in scan.tokens.iter().enumerate() {
            match token.kind {
                Token::Mark(b'(' | b'[' | b'{') => deep += 1,
                Token::Mark(b')' | b']' | b'}') => deep -= 1,
                Token::End if deep == 0 => taken.clear(),
                Token::Word if at == 0 || !scan.is(at - 1, b'.') => {
                    let word = scan.word(at);
                    if scan.is(at + 1, b'.') {
                        if scan.kind(at + 2) == Token::Word && !taken.contains(word) {
                            uses.push(Use { local: word.to_owned(), name: scan.word(at + 2).to_owned(), line: scan.tokens[at + 2].line, at: at + 2 });
                        }
                    } else if !scan.is(at + 1, b':') {
                        taken.insert(word);
                    }
                }
                _ => {}
            }
        }
        Some(Self { imports: read.imports, uses })
    }

    /// The names that code takes from packages, as far as the file alone tells
    /// which: each with the path of the package and its line.
    pub fn names(&self) -> Vec<(String, String, usize)> {
        let mut out = Vec::new();
        let bare: Vec<(&Import, Vec<String>)> = self.imports.iter().filter(|import| import.name.is_none()).map(|import| (import, guesses(&import.path))).collect();
        for one in &self.uses {
            if let Some(own) = self.imports.iter().find(|import| import.name.as_deref() == Some(&one.local)) {
                out.push((one.name.clone(), own.path.clone(), one.line));
                continue;
            }
            let fits: Vec<&Import> = bare.iter().filter(|(_, guesses)| guesses.contains(&one.local)).map(|(import, _)| *import).collect();
            // A package may be called what its path does not show. Those that
            // have no use yet are what it can be.
            let open = || bare.iter().filter(|(_, guesses)| !self.uses.iter().any(|other| guesses.contains(&other.local))).map(|(import, _)| *import).collect();
            let fits: Vec<&Import> = if fits.is_empty() { open() } else { fits };
            out.extend(fits.into_iter().map(|import| (one.name.clone(), import.path.clone(), one.line)));
        }
        out
    }
}

/// The packages that code in a file takes names from.
pub fn names(file: &str, code: &str) -> Vec<(String, String, usize)> {
    Sight::of(file, &Scan::of(code), u32::MAX).map(|sight| sight.names()).unwrap_or_default()
}

/// The packages of the standard library that a file imports, with their lines.
pub fn library(code: &str) -> Vec<(String, usize)> {
    read::file(code).imports.into_iter().filter(|import| !dotted(&import.path) && import.path != "C").map(|import| (import.path, import.line)).collect()
}

/// Whether an import leads to the code of the project that a file is in.
pub fn owns(file: &Path, path: &str) -> bool {
    file.parent().is_some_and(|folder| Env::of(folder).owns(path))
}

/// What a file calls a package, with the place of each import of it.
pub fn imported(code: &str, path: &str) -> Vec<(String, Range<usize>)> {
    if !code.contains(path) {
        return Vec::new();
    }
    let own = |import: &Import| match import.name.as_deref() {
        Some("_" | ".") => None,
        Some(name) => Some(name.to_owned()),
        None => guesses(path).into_iter().find(|guess| code.contains(&format!("{guess}."))),
    };
    let line = |line: usize| {
        let from = code.split_inclusive('\n').take(line - 1).map(str::len).sum::<usize>();
        from..code[from..].find('\n').map_or(code.len(), |end| from + end)
    };
    read::file(code).imports.iter().filter(|import| import.path == path).filter_map(|import| Some((own(import)?, line(import.line)))).collect()
}

/// All packages of the standard library.
pub fn std(dir: &Path) -> BTreeSet<String> {
    let module = Module { path: String::new(), version: String::new(), dir: dir.to_path_buf(), kind: Kind::Std, indirect: false, swapped: None };
    World::new(Env::of(Path::new("/"))).below(&module, "", PACKAGES).into_iter().map(|(path, _)| path).collect()
}

/// What the files of a folder can take from others.
pub struct Paths {
    pub world: World,
    /// The imports and the names of each file, as it is read now.
    files: RefCell<HashMap<PathBuf, Rc<Seen>>>,
}

#[derive(Default)]
struct Seen {
    imports: BTreeSet<String>,
    /// `(path, name)`
    names: BTreeSet<(String, String)>,
}

pub fn paths(folder: &Path) -> Paths {
    Paths { world: World::new(Env::of(folder)), files: RefCell::default() }
}

/// `example.com/shop v1.2.0`, or `Go 1.27.5`.
fn title(module: &Module) -> String {
    if module.kind == Kind::Std { format!("Go {}", module.version) } else { format!("{} {}", module.path, module.version) }
}

fn quoted<T: std::fmt::Display>(list: impl IntoIterator<Item = T>) -> String {
    list.into_iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ")
}

impl Paths {
    /// The package behind each name in a file that stands for one.
    pub fn packages(&self, sight: &Sight) -> BTreeMap<String, Rc<Package>> {
        let mut out = BTreeMap::new();
        let mut twice = BTreeSet::new();
        for import in &sight.imports {
            if matches!(import.name.as_deref(), Some("_" | ".")) || import.path == "C" {
                continue;
            }
            let Some(package) = self.world.package(&import.path) else {
                // It may have any name, but one that is given is certain.
                import.name.iter().for_each(|name| { twice.insert(name.clone()); });
                continue;
            };
            let name = import.name.clone().unwrap_or_else(|| package.name.clone());
            if out.insert(name.clone(), package).is_some() {
                twice.insert(name);
            }
        }
        twice.iter().for_each(|name| { out.remove(name); });
        out
    }

    /// A file as it is seen from the root of its module.
    pub fn within(&self, file: &Path) -> String {
        self.world.env.file.as_ref().and_then(|root| file.strip_prefix(root.parent()?).ok()).unwrap_or(file).to_string_lossy().into_owned()
    }

    fn seen(&self, file: &Path) -> Rc<Seen> {
        if let Some(known) = self.files.borrow().get(file) {
            return known.clone();
        }
        let code = std::fs::read_to_string(file).unwrap_or_default();
        let scan = Scan::of(&code);
        let out = Sight::of(&self.within(file), &scan, self.world.minor()).map(|sight| {
            let packages = self.packages(&sight);
            let names = sight.uses.iter().filter_map(|one| Some((packages.get(&one.local)?.path.clone(), one.name.clone()))).collect();
            Seen { imports: sight.imports.into_iter().map(|import| import.path).collect(), names }
        });
        let out = Rc::new(out.unwrap_or_default());
        self.files.borrow_mut().insert(file.to_path_buf(), out.clone());
        out
    }

    /// Whether the package that a file imports is there.
    pub fn import(&self, file: &Path, path: &str) -> End {
        let env = &self.world.env;
        if env.file.is_none() || env.owns(path) || !self.seen(file).imports.contains(path) {
            return End::Unsure;
        }
        match env.place(path) {
            Place::Here(_, module) if !file.parent().is_some_and(|folder| env.may(folder, path)) => End::Closed(format!("it is internal, so only {} itself can import it", title(&module))),
            Place::Here(_, module) => End::Open(title(&module)),
            Place::Without(module) => {
                let unsure = match module.kind {
                    Kind::Std => env.std().is_none_or(|std| std.old),
                    // Another module may be meant that has yet to be asked for.
                    Kind::Taken => env.nested(&module.path),
                    Kind::Own => true,
                };
                if unsure { End::Unsure } else { End::Closed(format!("{} has no such package", title(&module))) }
            }
            Place::Unknown => match env.other_major(path).filter(|other| version(other) > version(path)) {
                Some(_) => End::Closed("go.mod asks for another major version, which has a path of its own".into()),
                None => End::Unsure,
            },
            Place::Away(..) => End::Unsure,
        }
    }

    /// The package that an import leads to, when all of it could be read and it
    /// is not the project's own.
    pub fn whole(&self, path: &str) -> Option<Rc<Package>> {
        let package = self.world.package(path)?;
        let sure = match package.module.kind {
            Kind::Std => self.world.env.std().is_some_and(|std| !std.old),
            Kind::Taken => true,
            Kind::Own => false,
        };
        (sure && package.exact && path != "unsafe").then_some(package)
    }

    /// Whether a package has a name that a file takes from it.
    pub fn name(&self, file: &Path, path: &str, name: &str) -> End {
        if !self.seen(file).names.contains(&(path.to_owned(), name.to_owned())) {
            return End::Unsure;
        }
        let Some(package) = self.whole(path) else { return End::Unsure };
        let what = if package.module.path == path { title(&package.module) } else { format!("{path} of {}", title(&package.module)) };
        match (exported(name), package.top(name)) {
            (true, Some(_)) => End::Open(title(&package.module)),
            (false, Some(_)) => End::Closed(format!("{what} keeps it to itself: it is not exported")),
            _ => End::Closed(format!("{what} has no such name")),
        }
    }

    /// The path to import instead.
    pub fn other_path(&self, path: &str) -> Option<String> {
        let env = &self.world.env;
        if let Some(other) = env.other_major(path) {
            return Some(format!("Import `{other}`"));
        }
        let Place::Without(module) = env.place(path) else { return None };
        let known: BTreeSet<String> = if module.kind == Kind::Std { std(&module.dir) } else {
            let root = self.world.package(&module.path).map(|_| module.path.clone());
            root.into_iter().chain(self.world.below(&module, &module.path, PACKAGES).into_iter().map(|(path, _)| path)).filter(|path| !internal(path)).collect()
        };
        // It may have moved to another folder and kept its own name.
        let end = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
        let same: Vec<String> = known.iter().filter(|other| end(other) == end(path)).cloned().collect();
        let close = if same.is_empty() { near(&known, path) } else { same };
        let has = match (close.is_empty(), known.len()) {
            (false, _) => Some(format!("{} has {}", title(&module), quoted(close.iter().take(4)))),
            (true, 1..=12) => Some(format!("{} has {}", title(&module), quoted(&known))),
            _ => None,
        };
        // It may just as well be a module that nobody has asked for yet.
        let own = (module.kind == Kind::Taken && !known.iter().any(|other| end(other) == end(path))).then(|| format!("If it is a module of its own, `go get {path}` adds it"));
        let out: Vec<String> = has.into_iter().chain(own).collect();
        (!out.is_empty()).then(|| out.join(". "))
    }

    /// Where a name that a package lacks really is, or what it may be called.
    pub fn other_name(&self, path: &str, name: &str) -> Option<String> {
        let package = self.whole(path)?;
        let public = package.public();
        if let Some(same) = public.iter().find(|other| other.eq_ignore_ascii_case(name)) {
            return Some(format!("It is `{}.{same}`", package.name));
        }
        // It may be a method that was taken for a function.
        let having: Vec<String> = package.having(name).into_iter().filter(|kind| exported(kind) && exported(name)).map(|kind| format!("{kind}.{name}")).collect();
        let module = &package.module;
        let std = module.kind == Kind::Std;
        let root = if std { "" } else { &module.path };
        let others: Vec<(String, PathBuf)> = (!std).then(|| (module.path.clone(), module.dir.clone())).into_iter().chain(self.world.below(module, root, PACKAGES)).filter(|(other, _)| other != path && !internal(other)).collect();
        let declares = |(_, dir): &(String, PathBuf)| std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "go") && !path.to_string_lossy().ends_with("_test.go")).any(|path| std::fs::read_to_string(path).is_ok_and(|text| holds(&text, name)));
        let found = if exported(name) { world::each(&others, declares) } else { Vec::new() };
        let found: Vec<&String> = others.iter().zip(found).filter(|(_, holds)| *holds).filter(|((other, dir), _)| self.world.package_in(other, dir, module).is_some_and(|other| other.name != "main" && other.top(name).is_some())).map(|((path, _), _)| path).collect();
        let close = closest(&public, name);
        if (1..=3).contains(&found.len()) && (!std || close.is_empty()) {
            return Some(format!("It is in {}", quoted(found)));
        }
        if !close.is_empty() {
            return Some(format!("{} has {}", package.name, quoted(close)));
        }
        if !having.is_empty() {
            return Some(format!("It is a method: {}", quoted(having.iter().take(3))));
        }
        if std { None } else { mention(&module.dir, name).map(|line| format!("Its changelog says: {line}")) }
    }
}

/// The major version that a path names. What names none is 0 or 1.
fn version(path: &str) -> u32 {
    path.split(['/', '.']).filter(|part| major(part)).filter_map(|part| part[1..].parse().ok()).next_back().unwrap_or(1)
}

/// The braces that begin the body of a function, not a value.
pub fn bodies(scan: &Scan) -> HashSet<usize> {
    (0..scan.tokens.len()).filter(|at| scan.says(*at, "func")).filter_map(|at| {
        // A method has its receiver and its name before what it takes.
        let mut from = at + 1;
        if scan.is(from, b'(') && scan.kind(scan.closing(from)? + 1) == Token::Word && scan.is(scan.closing(from)? + 2, b'(') {
            from = scan.closing(from)? + 1;
        }
        if scan.kind(from) == Token::Word {
            from += 1;
            if scan.is(from, b'[') {
                from = scan.closing(from)? + 1;
            }
        }
        let mut parser = Parser::new(scan, from);
        parser.sign().ok()?;
        scan.is(parser.at, b'{').then_some(parser.at)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_counts_until_something_else_is_called_so() {
        let code = "package a\nimport (\n\t\"net/url\"\n\tm \"example.com/money\"\n\t\"example.com/go-shop/v2\"\n)\nvar one = url.Parse\nfunc a(in string) {\n\tu := url.QueryEscape(in)\n\turl := shop.New(m.Cent, shop.Options{url: 1})\n\turl.Nothing()\n\tin.url.Nope()\n}\nfunc b() { url.PathEscape(\"\") }\n";
        let found = names("a.go", code);
        assert_eq!(found.iter().map(|(name, path, line)| format!("{path} {name} {line}")).collect::<Vec<_>>(), ["net/url Parse 7", "net/url QueryEscape 9", "example.com/go-shop/v2 New 10", "example.com/money Cent 10", "example.com/go-shop/v2 Options 10", "net/url PathEscape 14"]);
        for file in ["testdata/a.go", "_old/a.go"] {
            assert!(names(file, code).is_empty(), "{file}");
        }
        assert!(names("a.go", &format!("//go:build ignore\n\n{code}")).is_empty());
        assert_eq!(library(code), [("net/url".to_owned(), 3)]);
    }

    #[test]
    fn a_body_is_told_from_a_value() {
        let scan = Scan::of("package a\nfunc a() b.T { return b.T{} }\nfunc (x X) c(d int) (e b.T) { f := func() b.T { g() } }\n");
        let bodies = bodies(&scan);
        assert_eq!(bodies.len(), 3);
        assert_eq!((0..scan.tokens.len()).filter(|at| scan.is(*at, b'{') && !bodies.contains(at)).count(), 1);
    }
}
