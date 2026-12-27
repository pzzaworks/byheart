//! What a package without types has, read from its code: which function an
//! export is, what that takes, and what its comments say. A way that cannot be
//! followed to its end leads to nothing here, never to a guess.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::declare::{Code, Kind};
use crate::exports::manifest;
use crate::search::cut;
use crate::show::{WHOLE, note};

/// So many files and names are followed for one export.
const STEPS: usize = 12;
/// The characters of a signature.
const WIDE: usize = 400;
/// So many options that a function reads are named.
const READS: usize = 30;
/// Code with longer lines than this was not written by anyone.
const DENSE: usize = 300;

/// What a name in a file stands for.
#[derive(Clone, Debug)]
enum Is {
    /// The declaration or the value that begins at this token.
    At(usize),
    /// A name of another module, or all of it.
    From(String, Option<String>),
    /// It is written more than once, or only in some cases.
    Unsure,
}

/// A name that something outside of it was put behind: `Queue.prototype.add`.
#[derive(Debug)]
struct Added {
    owner: String,
    name: String,
    /// It is there for what `new` makes.
    made: bool,
    at: usize,
    /// The statement, which has the comment.
    from: usize,
}

struct File {
    path: PathBuf,
    code: Code,
    /// What the names of the file stand for, with the statement of each.
    names: HashMap<String, (Is, usize)>,
    exports: BTreeMap<String, (Is, usize)>,
    /// `module.exports = ...`
    whole: Option<(Is, usize)>,
    stars: Vec<String>,
    added: Vec<Added>,
    /// What a bundler lists for others: `__export(all, { a: () => a })`.
    tables: HashMap<String, BTreeMap<String, usize>>,
}

/// Something that was found at the end of the way.
#[derive(Clone)]
pub struct Thing {
    file: Rc<File>,
    pub sort: Sort,
    /// The token that it begins at, and that of the statement it stands in.
    at: usize,
    from: usize,
    /// The name it has in its file.
    called: String,
    /// The file that took it in under a name, and may put more behind that.
    taken: Option<(Rc<File>, String)>,
}

/// What a module has for others.
#[derive(Default)]
pub struct Exports {
    pub known: BTreeMap<String, Thing>,
    /// Exported, but where these come from could not be followed.
    pub missed: BTreeSet<String>,
    /// Modules of other packages that are handed on whole.
    pub all: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    /// With the token of its parameters.
    Function(usize),
    /// With the brace of its body.
    Class(usize),
    Object(usize),
    /// A text or a number.
    Value,
    /// Something of another package.
    Outside,
    /// A module, by its names.
    Module,
}

/// A member of a class or an object.
struct Part {
    name: String,
    /// Such words as `static` and `async` before it.
    marks: Vec<String>,
    from: usize,
    /// Its parameters, or its value.
    at: usize,
    method: bool,
}

/// What is told about something.
pub struct Said {
    pub path: PathBuf,
    pub line: usize,
    pub about: Option<String>,
    pub lines: Vec<String>,
}

pub struct Source {
    /// The folder of the package. Nothing outside of it is read.
    root: PathBuf,
    files: RefCell<HashMap<PathBuf, Option<Rc<File>>>>,
}

impl File {
    fn read(path: &Path) -> Option<Self> {
        let text = crate::fence::text(path).ok()?;
        if text.len() > DENSE * (text.lines().count() + 1) {
            return None;
        }
        let code = Code::read(text);
        let mut out = Self { path: path.to_path_buf(), code, names: HashMap::new(), exports: BTreeMap::new(), whole: None, stars: Vec::new(), added: Vec::new(), tables: HashMap::new() };
        let end = out.code.tokens.len();
        let (mut at, mut only) = (0, false);
        while at < end {
            let starts = at == 0 || out.code.tokens[at].first || out.code.is(at - 1, b';') || out.code.is(at - 1, b'}');
            let next = if starts || only { out.statement(at, only) } else { at };
            // What stands behind `if (...)` or `else` holds only sometimes.
            only = matches!(out.word(at), "else") || out.code.is(at, b'(') && at > 0 && matches!(out.word(at - 1), "if" | "for" | "while");
            at = next.max(out.step(at)).max(at + 1);
        }
        Some(out)
    }

    fn word(&self, at: usize) -> &str {
        self.code.word(at)
    }

    /// The token behind this one, or behind what it opens. An angle opens
    /// nothing in code.
    fn step(&self, at: usize) -> usize {
        if self.code.is(at, b'<') { at + 1 } else { self.code.next(at) }
    }

    fn is_word(&self, at: usize) -> bool {
        self.code.kind(at) == Some(Kind::Word)
    }

    /// Two marks that stand right behind each other: `==`, `=>`.
    fn doubled(&self, at: usize) -> bool {
        self.code.is(at + 1, b'=') && self.code.tokens[at].at.end == self.code.tokens[at + 1].at.start
    }

    fn assigns(&self, at: usize) -> bool {
        self.code.is(at, b'=') && !self.doubled(at)
    }

    fn put(names: &mut impl Extend<(String, (Is, usize))>, known: bool, name: &str, is: Is, from: usize) {
        names.extend([(name.to_owned(), (if known { Is::Unsure } else { is }, from))]);
    }

    /// Reads what one statement says about names. Returns a token up to which
    /// it was read.
    fn statement(&mut self, from: usize, only: bool) -> usize {
        let is = |at: usize| if only { Is::Unsure } else { Is::At(at) };
        match self.word(from) {
            "import" if !self.code.is(from + 1, b'(') && !self.code.is(from + 1, b'.') => return from + 1,
            "export" => return self.export(from),
            "async" if self.word(from + 1) == "function" => return self.declares(from, from, only).unwrap_or(from + 1),
            "function" | "class" => return self.declares(from, from, only).unwrap_or(from + 1),
            "const" | "let" | "var" => return self.variables(from + 1, from, only, false),
            _ => {}
        }
        let (targets, at) = self.targets(from);
        // `exports.a = void 0` only says that there will be one.
        if self.word(at) == "void" || self.word(at) == "undefined" {
            return at;
        }
        for path in &targets {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            match path.as_slice() {
                ["module", "exports"] => self.whole = Some((if self.whole.is_some() { Is::Unsure } else { is(at) }, from)),
                ["exports", name] | ["module", "exports", name] => {
                    let known = self.exports.contains_key(*name);
                    Self::put(&mut self.exports, known, name, is(at), from);
                }
                ["exports" | "module", ..] => {}
                [name] => {
                    let known = self.names.contains_key(*name);
                    Self::put(&mut self.names, known, name, is(at), from);
                }
                [owner, "prototype", name] => self.added.push(Added { owner: (*owner).to_owned(), name: (*name).to_owned(), made: true, at, from }),
                [_, "prototype"] => {}
                [owner, name] if !only => self.added.push(Added { owner: (*owner).to_owned(), name: (*name).to_owned(), made: false, at, from }),
                _ => {}
            }
        }
        if targets.is_empty() { self.called(from, only) } else { at }
    }

    /// `a.b = module.exports = value`: the names, and where the value begins.
    fn targets(&self, from: usize) -> (Vec<Vec<String>>, usize) {
        let (mut at, mut out) = (from, Vec::new());
        while let Some((path, next)) = self.path(at).filter(|(_, next)| self.assigns(*next)) {
            out.push(path);
            at = next + 1;
        }
        (out, at)
    }

    /// Calls that make exports: `Object.defineProperty`, and those of compilers.
    fn called(&mut self, from: usize, only: bool) -> usize {
        let Some((path, open)) = self.path(from).filter(|(_, next)| self.code.is(*next, b'(')) else { return from };
        let args = self.code.parts(open + 1..self.code.next(open).saturating_sub(1).max(open + 1), b',');
        let exports = |at: usize| self.word(at) == "exports" || self.word(at) == "module" && self.word(at + 2) == "exports";
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match (path.as_slice(), args.as_slice()) {
            (["Object", "defineProperty"], [target, name, how]) if exports(target.start) => {
                let Some(name) = self.code.quoted(name.start).filter(|name| *name != "__esModule").map(str::to_owned) else { return from };
                let gives = how.clone().find(|at| self.word(*at) == "return" || self.word(*at) == "value" && self.code.is(at + 1, b':'));
                let value = gives.map(|at| if self.word(at) == "return" { at + 1 } else { at + 2 });
                let known = self.exports.contains_key(&name);
                Self::put(&mut self.exports, known, &name, value.filter(|_| !only).map_or(Is::Unsure, Is::At), from);
            }
            ([.., "__exportStar" | "__reExport"], args) => {
                let module = args.iter().find(|part| self.word(part.start) == "require").and_then(|part| self.code.quoted(part.start + 2));
                self.stars.extend(module.map(str::to_owned));
            }
            (["__export"], [target, list]) if self.code.is(list.start, b'{') => {
                let table = self.parts(list.start).into_iter().filter(|part| self.code.is(part.at, b'(') && self.code.kind(part.at + 2) == Some(Kind::Arrow)).map(|part| (part.name, part.at + 3)).collect();
                self.tables.insert(self.word(target.start).to_owned(), table);
            }
            _ => {}
        }
        from
    }

    /// `a.b.c`, and the token behind it.
    fn path(&self, at: usize) -> Option<(Vec<String>, usize)> {
        let mut out = vec![self.word(at).to_owned()];
        let mut next = at + 1;
        if !self.is_word(at) {
            return None;
        }
        while self.code.is(next, b'.') && self.is_word(next + 1) {
            out.push(self.word(next + 1).to_owned());
            next += 2;
        }
        Some((out, next))
    }

    /// `function a() {}` and `class A {}`. Returns the token of its name.
    fn declares(&mut self, at: usize, from: usize, only: bool) -> Option<usize> {
        let key = at + usize::from(self.word(at) == "async");
        let name = key + 1 + usize::from(self.code.is(key + 1, b'*'));
        let called = self.is_word(name).then(|| self.word(name).to_owned())?;
        let known = self.names.contains_key(&called);
        Self::put(&mut self.names, known, &called, if only { Is::Unsure } else { Is::At(at) }, from);
        Some(name)
    }

    /// `a = 1, { b, c: d } = require("x")`, behind `const`. Returns where it ends.
    fn variables(&mut self, start: usize, from: usize, only: bool, exported: bool) -> usize {
        let mut at = start;
        loop {
            let mut found: Vec<(String, Is)> = Vec::new();
            let mut next = self.step(at);
            if self.is_word(at) {
                let name = self.word(at).to_owned();
                if self.assigns(next) {
                    let (targets, value) = self.targets(next + 1);
                    if targets.iter().any(|path| path.join(".") == "module.exports") {
                        self.whole = Some((if only || self.whole.is_some() { Is::Unsure } else { Is::At(value) }, from));
                    }
                    found.push((name, Is::At(value)));
                }
            } else if self.code.is(at, b'{') && self.assigns(next) && self.word(next + 1) == "require" && let Some(module) = self.code.quoted(next + 3).map(str::to_owned) {
                let names = self.code.parts(at + 1..next - 1, b',').into_iter().filter(|part| self.is_word(part.start) && !part.clone().any(|at| self.code.is(at, b'=')));
                found.extend(names.map(|part| (self.word(part.end - 1).to_owned(), Is::From(module.clone(), Some(self.word(part.start).to_owned())))));
            }
            for (name, is) in found {
                let known = self.names.contains_key(&name);
                let is = if only { Is::Unsure } else { is };
                if exported {
                    Self::put(&mut self.exports, known, &name, is.clone(), from);
                }
                Self::put(&mut self.names, known, &name, is, from);
            }
            // To the comma of the next one, or to the end of the statement.
            while next < self.code.tokens.len() && !self.code.is(next, b',') {
                if self.code.is(next, b';') || self.ends(next) {
                    return next;
                }
                next = self.step(next);
            }
            if next >= self.code.tokens.len() {
                return next;
            }
            at = next + 1;
        }
    }

    /// Whether a line begins here that goes on with nothing before it.
    fn ends(&self, at: usize) -> bool {
        let Some(token) = self.code.tokens.get(at) else { return true };
        let open = at > 0 && matches!(self.code.kind(at - 1), Some(Kind::Arrow | Kind::Mark(b'=' | b'|' | b'&' | b'?' | b':' | b'+' | b'-' | b'*' | b'/' | b'%' | b'<' | b'>' | b'!' | b'.' | b',' | b'~' | b'^')));
        token.first && !open && !matches!(token.kind, Kind::Arrow | Kind::Mark(b'.' | b'(' | b'[' | b'=' | b'|' | b'&' | b'?' | b':' | b'+' | b'-' | b'*' | b'/' | b'%' | b'<' | b'>' | b',' | b'^')) && !matches!(self.word(at), "in" | "instanceof")
    }

    /// Whether nothing more belongs to a value that ends before this token.
    fn over(&self, at: usize) -> bool {
        at >= self.code.tokens.len() || matches!(self.code.kind(at), Some(Kind::Mark(b';' | b',' | b'}' | b')' | b']'))) || self.ends(at)
    }

    fn export(&mut self, from: usize) -> usize {
        let at = from + 1;
        match self.word(at) {
            "default" => {
                let named = matches!(self.word(at + 1), "function" | "class") || self.word(at + 1) == "async" && self.word(at + 2) == "function";
                Self::put(&mut self.exports, false, "default", Is::At(at + 1), from);
                if named { self.declares(at + 1, from, false).unwrap_or(at + 1) } else { at + 1 }
            }
            "const" | "let" | "var" => self.variables(at + 1, from, false, true),
            "async" | "function" | "class" => {
                let Some(name) = self.declares(at, from, false) else { return at };
                let called = self.word(name).to_owned();
                Self::put(&mut self.exports, false, &called, Is::At(at), from);
                name
            }
            _ => at,
        }
    }

    /// What the imports and the lists of exports say, which the reader of
    /// declarations knows already.
    fn links(&mut self) {
        use crate::declare::What;
        for link in self.code.scope.imports.iter().filter(|link| link.from.is_some()) {
            let name = if let What::Name(name) = &link.what { Some(name.clone()) } else { None };
            self.names.insert(link.name.clone(), (Is::From(link.from.clone().unwrap_or_default(), name), 0));
        }
        for link in &self.code.scope.exports {
            let name = if let What::Name(name) = &link.what { Some(name.clone()) } else { None };
            let is = match (&link.from, name) {
                (Some(from), name) => Is::From(from.clone(), name),
                (None, Some(name)) => self.names.get(&name).map_or(Is::Unsure, |(is, _)| is.clone()),
                (None, None) => continue,
            };
            let from = if let What::Name(name) = &link.what { self.names.get(name).map_or(0, |(_, from)| *from) } else { 0 };
            self.exports.entry(link.name.clone()).or_insert((is, from));
        }
        self.stars.extend(self.code.scope.stars.iter().cloned());
    }

    /// The parts of an object, whose brace opens at `open`.
    fn parts(&self, open: usize) -> Vec<Part> {
        let end = self.code.next(open).saturating_sub(1).max(open + 1);
        let of = |part: Range<usize>| {
            let mut at = part.start;
            let mut marks = Vec::new();
            while matches!(self.word(at), "async" | "get" | "set") && at + 1 < part.end && !matches!(self.code.kind(at + 1), Some(Kind::Mark(b'(' | b':' | b','))) {
                marks.push(self.word(at).to_owned());
                at += 1;
            }
            at += usize::from(self.code.is(at, b'*'));
            let name = self.code.quoted(at).unwrap_or(self.word(at)).to_owned();
            let named = matches!(self.code.kind(at), Some(Kind::Word | Kind::Text));
            let method = self.code.is(at + 1, b'(');
            let value = if self.code.is(at + 1, b':') { at + 2 } else if method { at + 1 } else { at };
            named.then_some(Part { name, marks, from: part.start, at: value, method })
        };
        self.code.parts(open + 1..end, b',').into_iter().filter_map(of).collect()
    }

    /// The methods and the fields of a class, whose brace opens at `open`.
    fn members(&self, open: usize) -> Vec<Part> {
        let end = self.code.next(open).saturating_sub(1).max(open + 1);
        let (mut out, mut at) = (Vec::new(), open + 1);
        while at < end {
            let from = at;
            let mut marks = Vec::new();
            while matches!(self.word(at), "static" | "async" | "get" | "set") && !matches!(self.code.kind(at + 1), Some(Kind::Mark(b'(' | b'=' | b';' | b'}' | b'{'))) {
                marks.push(self.word(at).to_owned());
                at += 1;
            }
            at += usize::from(self.code.is(at, b'*'));
            let name = self.code.quoted(at).unwrap_or(self.word(at)).to_owned();
            let named = matches!(self.code.kind(at), Some(Kind::Word | Kind::Text));
            if named && self.code.is(at + 1, b'(') {
                out.push(Part { name, marks, from, at: at + 1, method: true });
                at = self.step(self.step(at + 1));
            } else {
                if named && self.assigns(at + 1) {
                    out.push(Part { name, marks, from, at: at + 2, method: false });
                }
                at = self.step(at);
                while at < end && !self.code.is(at - 1, b';') && !self.ends(at) {
                    at = self.step(at);
                }
            }
        }
        out
    }

    /// Code on one line, with what a function in it does left out.
    fn text(&self, range: Range<usize>) -> String {
        let (mut out, mut at) = (String::new(), range.start);
        while at < range.end {
            let gap = at > range.start && self.code.tokens[at - 1].at.end < self.code.tokens[at].at.start;
            out.push_str(if gap { " " } else { "" });
            let body = self.code.is(at, b'{') && at > range.start && (self.code.is(at - 1, b')') || self.code.kind(at - 1) == Some(Kind::Arrow));
            if body {
                out.push_str("{ ... }");
                at = self.step(at);
            } else {
                out.push_str(self.word(at));
                at += 1;
            }
        }
        out.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
    }

    /// The comment of a statement, or that of the value in it.
    fn doc(&self, from: usize, at: usize) -> Option<&str> {
        let doc = |at: usize| self.code.tokens.get(at).and_then(|token| token.doc.clone());
        doc(from).or_else(|| doc(at)).map(|doc| &self.code.text[doc])
    }
}

impl Thing {
    fn to(&self, sort: Sort, at: usize, from: usize, called: &str) -> Self {
        Self { file: self.file.clone(), sort, at, from, called: called.to_owned(), taken: None }
    }

    /// What its comment says, for a search.
    pub fn doc(&self) -> String {
        self.file.doc(self.from, self.at).unwrap_or_default().to_owned()
    }

    /// The names of what it takes.
    pub fn takes(&self) -> Vec<String> {
        let file = &self.file;
        let open = match self.sort {
            Sort::Function(open) => open,
            Sort::Class(open) => match file.members(open).into_iter().find(|part| part.name == "constructor") {
                Some(part) => part.at,
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        (open..file.step(open)).filter(|at| file.is_word(*at)).map(|at| file.word(at).to_owned()).chain(self.reads(open).into_iter().map(|(_, names)| names)).collect()
    }

    /// The parameters of a function, as they are written.
    fn params(&self, open: usize) -> String {
        let text = self.file.text(open..self.file.step(open));
        // `x => ...` has no brackets.
        if text.starts_with('(') { text } else { format!("({text})") }
    }

    /// What the body of a function takes out of its parameters: the options that
    /// it unpacks, with their defaults, and those that it reads one by one.
    fn reads(&self, open: usize) -> Vec<(String, String)> {
        let file = &self.file;
        let mut body = file.step(open);
        body += usize::from(file.code.kind(body) == Some(Kind::Arrow));
        if !file.code.is(body, b'{') {
            return Vec::new();
        }
        let end = file.step(body).saturating_sub(1);
        let params: Vec<&str> = (open..file.step(open)).filter(|at| file.is_word(*at) && (file.code.is(at - 1, b'(') || file.code.is(at - 1, b',') || *at == open)).map(|at| file.word(at)).collect();
        let mut out: Vec<(String, String)> = Vec::new();
        for name in params {
            let unpacked = (body + 1..end).find(|at| matches!(file.word(at - 1), "const" | "let" | "var") && file.code.is(*at, b'{') && file.assigns(file.step(*at)) && file.word(file.step(*at) + 1) == name && !file.code.is(file.step(*at) + 2, b'.'));
            if let Some(at) = unpacked {
                out.push((name.to_owned(), format!("takes from `{name}`: {}", file.text(at..file.step(at)))));
                continue;
            }
            let low = name.to_lowercase();
            if !["opt", "config", "setting", "params", "props"].iter().any(|word| low.contains(word)) {
                continue;
            }
            let mut read: Vec<&str> = Vec::new();
            for at in (body + 1..end).filter(|at| file.word(*at) == name && !file.code.is(at - 1, b'.') && file.code.is(at + 1, b'.') && file.is_word(at + 2) && !file.code.is(at + 3, b'(')) {
                if !read.contains(&file.word(at + 2)) {
                    read.push(file.word(at + 2));
                }
            }
            if !read.is_empty() {
                let more = if read.len() > READS { ", ..." } else { "" };
                read.truncate(READS);
                out.push((name.to_owned(), format!("reads from `{name}`: {}{more}", read.join(", "))));
            }
        }
        out
    }

    /// A function on one line, by the name that it is asked for by.
    pub fn line(&self, name: &str) -> String {
        let file = &self.file;
        let waits = if file.word(self.at) == "async" { "async " } else { "" };
        let text = match self.sort {
            Sort::Function(open) => format!("{waits}{name}{}", self.params(open)),
            Sort::Class(open) => {
                let base = self.base().map(|base| format!(" extends {base}")).unwrap_or_default();
                let made = file.members(open).into_iter().find(|part| part.name == "constructor").map_or_else(String::new, |part| self.params(part.at));
                format!("class {name}{base}{}", if made.is_empty() { String::new() } else { format!(" // new {name}{made}") })
            }
            Sort::Object(open) => {
                let mut names: Vec<String> = file.parts(open).into_iter().map(|part| part.name).collect();
                self.put().map(|(_, one)| &one.name).for_each(|name| if !names.contains(name) { names.push(name.clone()) });
                if names.is_empty() { format!("{name} = {{}} // what is in it is only known when the code runs") } else { format!("{name} = {{ {} }}", names.join(", ")) }
            }
            Sort::Value => format!("{name} = {}", file.text(self.at..self.at + 1)),
            Sort::Outside | Sort::Module => name.to_owned(),
        };
        cut(&text, WIDE)
    }

    /// What stands behind `extends`.
    fn base(&self) -> Option<String> {
        let Sort::Class(open) = self.sort else { return None };
        let at = (self.at..open).find(|at| self.file.word(*at) == "extends")?;
        Some(self.file.text(at + 1..open))
    }

    /// Everything that its code says about it.
    pub fn said(&self, name: &str) -> Said {
        let file = &self.file;
        let doc = file.doc(self.from, self.at).unwrap_or_default();
        let mut lines = vec![self.line(name)];
        let mut open = None;
        match self.sort {
            Sort::Function(at) => open = Some(at),
            Sort::Class(at) => {
                let base = self.base().map(|base| format!(" extends {base}")).unwrap_or_default();
                lines = vec![format!("class {name}{base} {{")];
                for part in file.members(at).iter().filter(|part| !part.name.starts_with(['_', '#'])) {
                    lines.push(format!("  {}", self.member(part)));
                }
                lines.extend(self.added(true).map(|(name, thing)| format!("  {}", thing.line(name))));
                lines.push("}".into());
                open = file.members(at).into_iter().find(|part| part.name == "constructor").map(|part| part.at);
            }
            Sort::Object(at) => {
                lines = vec![format!("{name} = {{")];
                lines.extend(file.parts(at).iter().map(|part| format!("  {}", self.member(part))));
                lines.push("}".into());
            }
            _ => {}
        }
        lines.extend(tags(doc));
        if let Some(open) = open {
            lines.extend(self.reads(open).into_iter().map(|(_, text)| format!("// {}", cut(&text, WIDE))));
            let body = file.step(open);
            if file.code.is(body, b'{') && (body..file.step(body)).any(|at| file.word(at) == "arguments") {
                lines.push("// its code reads `arguments` too, so it may take more than that".into());
            }
        }
        if !matches!(self.sort, Sort::Class(_)) {
            lines.extend(self.added(true).map(|(name, thing)| format!("// new: {}", thing.line(name))));
        }
        lines.extend(self.added(false).map(|(inner, thing)| format!("// also: {}", thing.line(&format!("{name}.{inner}")))));
        Said { path: file.path.clone(), line: file.code.line(self.at), about: note(doc, WHOLE), lines }
    }

    /// One member on its line, with the first sentence about it.
    fn member(&self, part: &Part) -> String {
        let file = &self.file;
        let marks = part.marks.iter().map(|mark| format!("{mark} ")).collect::<String>();
        let text = if part.method { format!("{marks}{}{}", part.name, self.params(part.at)) } else { file.value(part.at).map_or_else(|| part.name.clone(), |sort| self.to(sort, part.at, part.from, &part.name).line(&part.name)) };
        let doc = file.doc(part.from, part.from).and_then(|doc| note(doc, crate::show::SENTENCE)).map(|doc| format!(" // {doc}")).unwrap_or_default();
        cut(&format!("{text}{doc}"), WIDE)
    }

    /// The statements that put something behind it, each with its file.
    fn put(&self) -> impl Iterator<Item = (&Rc<File>, &Added)> {
        let places = std::iter::once((&self.file, &self.called)).chain(self.taken.as_ref().map(|(file, name)| (file, name)));
        places.filter(|(_, name)| !name.is_empty()).flat_map(|(file, name)| file.added.iter().filter(move |one| one.owner == *name).map(move |one| (file, one)))
    }

    /// What they put there, as far as it says itself what it is.
    fn added(&self, made: bool) -> impl Iterator<Item = (&str, Self)> {
        self.put().filter(move |(_, one)| one.made == made).filter_map(|(file, one)| Some((one.name.as_str(), Self { file: file.clone(), sort: file.value(one.at)?, at: one.at, from: one.from, called: one.name.clone(), taken: None })))
    }

    /// The names that stand behind it, each with what it is.
    pub fn inside(&self) -> Vec<(String, Self)> {
        let parts = match self.sort {
            Sort::Class(open) => self.file.members(open),
            Sort::Object(open) => self.file.parts(open),
            _ => Vec::new(),
        };
        let own = parts.into_iter().filter(|part| part.name != "constructor").filter_map(|part| {
            let sort = if part.method { Sort::Function(part.at) } else { self.file.value(part.at)? };
            Some((part.name.clone(), self.to(sort, if part.method { part.from } else { part.at }, part.from, &part.name)))
        });
        own.chain(self.added(true).chain(self.added(false)).map(|(name, thing)| (name.to_owned(), thing))).collect()
    }
}

impl File {
    /// What a value is that says so itself.
    fn value(&self, at: usize) -> Option<Sort> {
        let key = at + usize::from(self.word(at) == "async" && !self.code.tokens.get(at + 1)?.first);
        let (sort, end) = match self.code.kind(key)? {
            Kind::Word if self.word(key) == "function" => {
                let open = (key + 1..key + 4).find(|at| self.code.is(*at, b'('))?;
                (Sort::Function(open), self.step(self.step(open)))
            }
            Kind::Word if self.word(key) == "class" => {
                let mut open = key + 1;
                while open < self.code.tokens.len() && !self.code.is(open, b'{') {
                    open = self.step(open);
                }
                self.code.kind(open)?;
                (Sort::Class(open), self.step(open))
            }
            // What an arrow gives ends where the statement does.
            Kind::Word if self.code.kind(key + 1) == Some(Kind::Arrow) => return Some(Sort::Function(key)),
            Kind::Mark(b'(') if self.code.kind(self.step(key)) == Some(Kind::Arrow) => return Some(Sort::Function(key)),
            Kind::Mark(b'{') => (Sort::Object(key), self.step(key)),
            Kind::Text => (Sort::Value, key + 1),
            Kind::Word if self.word(key).starts_with(|c: char| c.is_ascii_digit()) || matches!(self.word(key), "true" | "false" | "null") => (Sort::Value, key + 1),
            _ => return None,
        };
        // `function () {}.bind(this)` is another one.
        let declared = matches!(sort, Sort::Function(_) | Sort::Class(_)) && self.is_word(key + 1) && end < self.code.tokens.len() && self.is_word(end);
        (self.over(end) || declared).then_some(sort)
    }
}

/// What `@param` and `@returns` say, a line for each.
fn tags(doc: &str) -> Vec<String> {
    let doc = doc.trim_start_matches("/**").trim_end_matches("*/");
    let mut found: Vec<String> = Vec::new();
    for line in doc.lines().map(|line| line.trim().trim_start_matches('*').trim()) {
        if line.starts_with('@') {
            found.push(line.to_owned());
        } else if let Some(last) = found.last_mut().filter(|_| !line.is_empty()) {
            last.push_str(&format!(" {line}"));
        }
    }
    found.iter().filter_map(|tag| {
        let (word, rest) = tag.split_once(char::is_whitespace)?;
        let returns = matches!(word, "@returns" | "@return");
        if !returns && !matches!(word, "@param" | "@arg" | "@argument") {
            return None;
        }
        let rest = rest.trim();
        let (kind, rest) = braced(rest).map_or((String::new(), rest), |(kind, rest)| (format!(": {kind}"), rest.trim()));
        let (name, words) = if returns { ("returns", rest) } else { rest.split_once(char::is_whitespace).unwrap_or((rest, "")) };
        let words = words.trim().trim_start_matches(['-', ' ']);
        Some(cut(&format!("//   {name}{kind}{}", if words.is_empty() { String::new() } else { format!(" - {words}") }), WIDE))
    }).collect()
}

/// What stands in the braces that a text begins with, and what follows them.
fn braced(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return Some((&text[1..at], &text[at + 1..])),
            '}' => depth -= 1,
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

impl Source {
    pub fn new(root: &Path) -> Self {
        Self { root: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()), files: RefCell::default() }
    }

    fn file(&self, path: &Path) -> Option<Rc<File>> {
        let path = path.canonicalize().ok().filter(|path| path.starts_with(&self.root))?;
        if let Some(known) = self.files.borrow().get(&path) {
            return known.clone();
        }
        let read = File::read(&path).map(|mut file| { file.links(); Rc::new(file) });
        self.files.borrow_mut().insert(path, read.clone());
        read
    }

    /// The file that a module of this package names.
    fn module(&self, from: &File, name: &str) -> Option<Rc<File>> {
        let base = from.path.parent()?.join(name);
        let text = base.to_string_lossy().into_owned();
        let main = || manifest(&base)["main"].as_str().map(|main| base.join(main));
        let mut near: Vec<PathBuf> = ["", ".js", ".mjs", ".cjs"].iter().map(|end| PathBuf::from(format!("{text}{end}"))).collect();
        near.extend(main());
        near.extend(["index.js", "index.mjs", "index.cjs"].iter().map(|file| base.join(file)));
        near.iter().find(|path| path.is_file() && path.extension().is_some_and(|end| end != "json")).and_then(|path| self.file(path))
    }

    /// What a name of a module leads to. Without a name it is all of it.
    fn from(&self, file: &Rc<File>, module: &str, name: Option<&str>, steps: usize) -> Option<Thing> {
        if !module.starts_with('.') {
            let called = name.map_or_else(|| module.to_owned(), |name| format!("{module} {name}"));
            return Some(Thing { file: file.clone(), sort: Sort::Outside, at: 0, from: 0, called, taken: None });
        }
        let next = self.module(file, module)?;
        match name {
            // What code of the older kind exports is the default of the newer.
            Some("default") if next.whole.is_some() => self.whole(&next, steps),
            Some(name) => self.exported(&next, name, steps),
            None if next.whole.is_some() => self.whole(&next, steps),
            None => Some(Thing { file: next, sort: Sort::Module, at: 0, from: 0, called: String::new(), taken: None }),
        }
    }

    fn whole(&self, file: &Rc<File>, steps: usize) -> Option<Thing> {
        let (is, from) = file.whole.clone()?;
        self.follow(file, &is, from, steps)
    }

    /// What something is after all names were followed.
    fn follow(&self, file: &Rc<File>, is: &Is, from: usize, steps: usize) -> Option<Thing> {
        let steps = steps.checked_sub(1)?;
        let at = match is {
            Is::Unsure => return None,
            Is::From(module, name) => return self.from(file, module, name.as_deref(), steps),
            Is::At(at) => *at,
        };
        if let Some(sort) = file.value(at) {
            // Its name in the file, which others are put behind.
            let own = file.names.iter().find(|(_, (is, _))| matches!(is, Is::At(known) if *known == at)).map(|(name, _)| name.clone());
            let own = own.or_else(|| Some(at + 1 + usize::from(file.word(at) == "async")).filter(|name| file.is_word(*name) && matches!(file.word(name - 1), "function" | "class")).map(|name| file.word(name).to_owned())).unwrap_or_default();
            return Some(Thing { file: file.clone(), sort, at, from, called: own, taken: None });
        }
        let (path, next) = file.path(at)?;
        if file.code.is(next, b'(') {
            return self.required(file, &path, next, steps);
        }
        // `a = b = value`
        if file.assigns(next) {
            return self.follow(file, &Is::At(next + 1), from, steps);
        }
        if !file.over(next) {
            return None;
        }
        let (is, from) = file.names.get(&path[0])?;
        let mut thing = self.follow(file, is, *from, steps)?;
        if file.path != thing.file.path {
            thing.taken = Some((file.clone(), path[0].clone()));
        }
        for name in &path[1..] {
            // `x_1.default` of a module that has no default is the module.
            thing = if name == "default" && thing.sort != Sort::Module { thing } else { self.member(&thing, name, steps)? };
        }
        Some(thing)
    }

    /// `require("./x")`, also with `.name` behind it or with a helper of a
    /// compiler around it.
    fn required(&self, file: &Rc<File>, path: &[String], open: usize, steps: usize) -> Option<Thing> {
        let end = file.step(open);
        let mut out = match path {
            [name] if name == "require" => self.from(file, file.code.quoted(open + 1)?, None, steps)?,
            [.., name] if ["__importDefault", "__importStar", "__toESM", "_interopRequireDefault", "_interopRequireWildcard", "_interopDefault"].contains(&name.as_str()) && file.word(open + 1) == "require" => self.from(file, file.code.quoted(open + 3)?, None, steps)?,
            [name] if name == "__toCommonJS" => Thing { file: file.clone(), sort: Sort::Module, at: open, from: open, called: file.word(open + 1).to_owned(), taken: None },
            _ => return None,
        };
        let mut at = end;
        while file.code.is(at, b'.') && file.is_word(at + 1) {
            out = self.member(&out, file.word(at + 1), steps)?;
            at += 2;
        }
        file.over(at).then_some(out)
    }

    /// Whether something is what its file exports as a whole, so that the names
    /// which that file exports stand behind it.
    fn is_whole(&self, thing: &Thing, steps: usize) -> bool {
        self.whole(&thing.file, steps).is_some_and(|whole| whole.at == thing.at && whole.file.path == thing.file.path)
    }

    /// What a module exports by a name.
    fn exported(&self, file: &Rc<File>, name: &str, steps: usize) -> Option<Thing> {
        let steps = steps.checked_sub(1)?;
        if let Some((is, from)) = file.exports.get(name) {
            return self.follow(file, is, *from, steps);
        }
        if let Some(found) = self.whole(file, steps).and_then(|whole| self.member(&whole, name, steps)) {
            return Some(found);
        }
        file.stars.iter().filter(|module| module.starts_with('.')).find_map(|module| self.exported(&self.module(file, module)?, name, steps))
    }

    /// What stands behind something by a name.
    fn member(&self, of: &Thing, name: &str, steps: usize) -> Option<Thing> {
        let steps = steps.checked_sub(1)?;
        let file = &of.file;
        if of.sort == Sort::Module {
            if let Some(at) = file.tables.get(&of.called).and_then(|table| table.get(name)) {
                return self.follow(file, &Is::At(*at), *at, steps);
            }
            return if of.called.is_empty() { self.exported(file, name, steps) } else { None };
        }
        if of.sort == Sort::Outside {
            let called = format!("{}{}{name}", of.called, if of.called.contains(' ') { "." } else { " " });
            return Some(Thing { called, ..of.clone() });
        }
        let of_parts = |parts: Vec<Part>| {
            let part = parts.into_iter().find(|part| part.name == name)?;
            if part.method {
                return Some(of.to(Sort::Function(part.at), part.from, part.from, name));
            }
            self.follow(file, &Is::At(part.at), part.from, steps)
        };
        let own = match of.sort {
            Sort::Class(open) => of_parts(file.members(open)),
            Sort::Object(open) => of_parts(file.parts(open)),
            _ => None,
        };
        let beside = || file.exports.get(name).filter(|_| self.is_whole(of, steps)).and_then(|(is, from)| self.follow(file, is, *from, steps));
        own.or_else(beside).or_else(|| {
            let (file, one) = of.put().find(|(_, one)| one.name == name)?;
            self.follow(file, &Is::At(one.at), one.from, steps).map(|thing| if thing.called.is_empty() && thing.sort != Sort::Module { Thing { called: one.name.clone(), ..thing } } else { thing })
        }).or_else(|| {
            // What the class is built on has it.
            let base = of.base()?;
            let (is, from) = file.names.get(&base)?;
            self.member(&self.follow(file, is, *from, steps)?, name, steps)
        })
    }

    /// Everything that a file exports, the module itself under an empty name.
    pub fn exports(&self, entry: &Path) -> Exports {
        let mut out = Exports::default();
        if let Some(file) = self.file(entry) {
            self.collect(&file, STEPS, &mut out);
        }
        out.missed.retain(|name| !out.known.contains_key(name));
        out
    }

    fn collect(&self, file: &Rc<File>, steps: usize, out: &mut Exports) {
        let Some(steps) = steps.checked_sub(1) else { return };
        let mut add = |name: &str, thing: Option<Thing>| match thing {
            Some(thing) => drop(out.known.entry(name.to_owned()).or_insert(thing)),
            None => drop(out.missed.insert(name.to_owned())),
        };
        for (name, (is, from)) in &file.exports {
            add(name, self.follow(file, is, *from, steps));
        }
        if let Some(whole) = self.whole(file, steps) {
            let behind = |thing: &Thing| thing.put().filter(|(_, one)| !one.made).map(|(_, one)| one.name.clone()).collect::<Vec<_>>();
            let names: Vec<String> = match whole.sort {
                Sort::Module => whole.file.tables.get(&whole.called).into_iter().flat_map(BTreeMap::keys).cloned().collect(),
                Sort::Object(open) => whole.file.parts(open).into_iter().map(|part| part.name).chain(behind(&whole)).collect(),
                _ => behind(&whole),
            };
            names.iter().for_each(|name| add(name, self.member(&whole, name, steps)));
            let next = whole.file.clone();
            let all = whole.sort == Sort::Module && whole.called.is_empty() || next.path != file.path && self.is_whole(&whole, steps);
            if !matches!(whole.sort, Sort::Module | Sort::Object(_)) {
                add("", Some(whole));
            }
            if all {
                self.collect(&next, steps, out);
            }
        }
        for module in &file.stars {
            if let Some(next) = self.module(file, module).filter(|_| module.starts_with('.')) {
                self.collect(&next, steps, out);
            } else {
                out.all.insert(module.clone());
            }
        }
    }

    /// What an asked name is. `Queue.add` goes on from `Queue`.
    pub fn find(&self, entry: &Path, want: &str, package: &str) -> Option<Thing> {
        let file = self.file(entry)?;
        let mut parts = want.split('.');
        let first = parts.next()?;
        // A module that is one function is called as the reader likes.
        let own = |thing: &Thing| first == "default" || thing.called == first || package.rsplit('/').next().is_some_and(|name| plain(name) == plain(first));
        let mut thing = self.exported(&file, first, STEPS).or_else(|| self.whole(&file, STEPS).filter(own))?;
        for part in parts {
            thing = self.member(&thing, part, STEPS)?;
        }
        Some(thing)
    }
}

impl Thing {
    /// The package and the name in it, when it only comes from there.
    pub fn outside(&self) -> Option<&str> {
        (self.sort == Sort::Outside).then_some(&self.called)
    }
}

fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
