//! How the code of the project already uses what was asked about. Its own
//! calls show the setup and the habits that no declaration has.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use agent_sessions::hook::project;
use ignore::{WalkBuilder, WalkState};
use regex::Regex;

use crate::answer::wide;
use crate::claim::{Class, Language, found, language, package};
use crate::comments::{Tags, read};
use crate::go::paths as go;

/// Beyond these a file was made by a program, or the project is too large to
/// be read while someone waits.
const LARGE: u64 = 300_000;
const FILES: usize = 6_000;
/// The words of so many places of one name are looked at.
const WORDY: usize = 40;
/// Lines of one place, those of one that an attribute or a decorator marks,
/// and characters of all places.
const LINES: usize = 7;
const MARKED: usize = 4;
const ROOM: usize = 2_000;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[A-Za-z_$][\w$]*"));
/// `Queue as Jobs`, and `Queue: Jobs` where an object is taken apart.
static ALIAS: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:as\s+|:\s*)([A-Za-z_$][\w$]*)"));
/// `name = value`, with the type in between where there is one.
static VALUE: LazyLock<Regex> = LazyLock::new(|| regex(r"([A-Za-z_$][\w$]*)\s*(?::[^=;(){}\n]{1,160})?=\s*((?:(?:await|new|yield|return)\s+|&\s*(?:mut\s+)?)*)([A-Za-z_$][\w$]*)"));
/// `with value as name`.
static HELD: LazyLock<Regex> = LazyLock::new(|| regex(r"\bwith\s+(?:await\s+)?([A-Za-z_]\w*)[^\n]*?\bas\s+([A-Za-z_]\w*)\s*:"));
/// `name: Type`, in a parameter, a field or a variable.
static TYPED: LazyLock<Regex> = LazyLock::new(|| regex(r"([A-Za-z_$][\w$]*)[?!]?\s*:\s*([&\w$][\w$.:<>\[\]|&' ]{0,160})"));
/// What an import takes whole: `import x from`, `* as x` and `x = require(`.
static WHOLE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^import\s+(?:type\s+)?([A-Za-z_$][\w$]*)\s*(?:,|from\b)|\*\s*as\s+([A-Za-z_$][\w$]*)|\b([A-Za-z_$][\w$]*)\s*=\s*(?:await\s+)?(?:require|import)\s*\()"));
/// The same in Go: `name := value`, also the first of several.
static MADE: LazyLock<Regex> = LazyLock::new(|| regex(r"([A-Za-z_]\w*)(?:\s*,\s*[A-Za-z_]\w*)*\s*:?=\s*((?:&\s*)?)([A-Za-z_]\w*)"));
static NOTED: LazyLock<Regex> = LazyLock::new(|| regex(r"\b([A-Za-z_]\w*)[ \t]+((?:[*\[\]]|map\[\w+\])*[A-Za-z_]\w*\.[A-Za-z_][\w.\[\]*]*)"));
static OPENS: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:import|export|const|let|var|from)\b"));

/// Where a value comes from.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Made {
    /// The package as a whole.
    All,
    /// What it exports without a name.
    Default,
    /// This name of the package, or something that it makes.
    By(String),
    /// What this function of a Go package gives, whose name tells nothing.
    Given(String),
}

impl Made {
    /// Whether a member of `owner` may be meant. A function in small letters
    /// can give anything; a class gives itself.
    fn fits(&self, owner: Option<&str>) -> bool {
        match (self, owner) {
            (_, None) | (Self::All | Self::Default | Self::Given(_), _) => true,
            (Self::By(name), Some(owner)) => name == owner || !name.starts_with(char::is_uppercase),
        }
    }
}

struct File {
    /// Seen from the root of the project.
    path: String,
    code: String,
    /// The code without its comments and with nothing in its texts.
    bare: String,
    imports: Vec<Range<usize>>,
    /// What the package gives, by the name it has in this file.
    names: HashMap<String, Made>,
    /// Variables and fields that hold something of the package.
    held: HashMap<String, Made>,
    /// The names that are taken from the package, each with the path in front.
    taken: Vec<(String, String)>,
}

/// A name of the package that the project uses, and where.
pub struct Used {
    /// As one asks for it: `Queue.add`, or `Runtime::block_on` in Rust.
    pub name: String,
    pub places: usize,
    pub first: String,
    /// Whether something is made of it here, with `new` or by a call.
    pub made: bool,
    /// The words that stand in the calls: options, fields and values.
    pub words: BTreeSet<String>,
    /// Every word of the files that use it. A trait lends its methods to values
    /// that do not name it.
    pub near: BTreeSet<String>,
}

struct Place {
    file: usize,
    from: usize,
    at: usize,
    /// Whether it is called or made here, not only named.
    call: bool,
}

/// The code of a project that one package is used in.
pub struct Usage {
    files: Vec<File>,
}

/// The files of the project in one language, without what is ignored.
fn own(root: &Path, wanted: Language) -> Vec<(PathBuf, String)> {
    let all = Mutex::new(Vec::new());
    let walk = WalkBuilder::new(root).filter_entry(move |entry| !["node_modules", "target", "site-packages"].iter().any(|name| entry.file_name() == *name) && !(wanted == Language::Go && entry.file_name() == "vendor") && !entry.path().join("pyvenv.cfg").is_file()).build_parallel();
    walk.run(|| {
        Box::new(|entry| {
            let Ok(entry) = entry else { return WalkState::Continue };
            let path = entry.path();
            let declares = path.to_string_lossy().contains(".d.");
            if !declares && language(&path.to_string_lossy()) == Some(wanted) && entry.metadata().is_ok_and(|data| data.is_file() && data.len() <= LARGE)
                && let Ok(code) = std::fs::read_to_string(path)
            {
                let mut all = all.lock().expect("no reader fails");
                all.push((path.to_path_buf(), code));
                if all.len() >= FILES {
                    return WalkState::Quit;
                }
            }
            WalkState::Continue
        })
    });
    let mut all = all.into_inner().expect("no reader fails");
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

/// The code as far as it can be searched: the same places, but no texts.
fn bare(path: &str, code: &str, language: Language) -> String {
    let plain = read(code, language, Tags::of(path));
    let texts: Vec<Range<usize>> = plain.texts().collect();
    let mut bytes = plain.code.into_bytes();
    for text in texts {
        // The marks stay, so that an argument can be told from none.
        let (from, to) = (text.start + 1, text.end.saturating_sub(1).min(bytes.len()));
        if from < to {
            bytes[from..to].iter_mut().filter(|byte| **byte != b'\n').for_each(|byte| *byte = b' ');
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl File {
    fn new(path: String, code: String, language: Language, called: &str) -> Self {
        let bare = bare(&path, &code, language);
        let mut out = Self { path, bare, imports: Vec::new(), names: HashMap::new(), held: HashMap::new(), taken: Vec::new(), code };
        if out.code.contains(called) && out.bare.len() == out.code.len() {
            out.import(language, called);
            if !out.names.is_empty() {
                out.hold(language);
            }
        }
        out
    }

    /// The names that this file has from the package.
    fn import(&mut self, language: Language, called: &str) {
        if language == Language::Go {
            for (name, line) in go::imported(&self.code, called) {
                self.names.insert(name, Made::All);
                self.imports.push(line);
            }
            return;
        }
        let ours = |path: &str| if language == Language::Script { package(path) == Some(called) } else { path.split([':', '.']).next() == Some(called) };
        for (claim, at) in found(&self.path, &self.code) {
            match claim.class {
                Class::Package if claim.text == called => {
                    let (range, whole) = self.statement(language, at, called);
                    self.names.extend(whole);
                    self.imports.push(range);
                }
                Class::Symbol if claim.of.as_deref().is_some_and(ours) => {
                    let local = ALIAS.captures(&self.bare[at + claim.text.len()..]).map_or(claim.text.as_str(), |hit| hit.get(1).map_or("", |name| name.as_str())).to_owned();
                    // A module in small letters holds names, as the package does.
                    let made = if language == Language::Rust && self.bare[at + claim.text.len()..].starts_with("::") { continue } else { Made::By(claim.text.clone()) };
                    self.names.insert(local, made);
                    self.taken.extend(claim.of.clone().map(|of| (claim.text.clone(), of)));
                }
                _ => {}
            }
        }
        // A path needs no import: `serde_json::to_string(...)`.
        if language == Language::Rust && self.bare.contains(&format!("{called}::")) {
            self.names.insert(called.to_owned(), Made::All);
        }
    }

    /// The import around this place, and what it takes as a whole.
    fn statement(&self, language: Language, at: usize, called: &str) -> (Range<usize>, Vec<(String, Made)>) {
        let line = self.bare[..at].rfind('\n').map_or(0, |end| end + 1);
        let end = |mark: char| self.bare[at..].find(mark).map_or(self.bare.len(), |end| at + end);
        match language {
            Language::Script => {
                // The path comes last, so the words that open it stand before.
                let from = OPENS.find_iter(&self.bare[..at]).filter(|word| word.as_str() != "from").last().map_or(line, |word| word.start());
                let text = &self.bare[from..at];
                let whole = WHOLE.captures_iter(text).filter_map(|hit| {
                    let made = if hit.get(1).is_some() { Made::Default } else { Made::All };
                    hit.iter().skip(1).flatten().next().map(|name| (name.as_str().to_owned(), made))
                });
                let whole = whole.collect();
                (from..end('\n'), whole)
            }
            Language::Python => {
                let text = &self.bare[line..at];
                if text.trim_start().starts_with("from") {
                    let open = self.bare[at..end('\n')].contains('(');
                    return (line..end(if open { ')' } else { '\n' }), Vec::new());
                }
                let local = regex(r"^[\w.]*\s+as\s+(\w+)").captures(&self.bare[at..]).map_or(called.to_owned(), |hit| hit[1].to_owned());
                (line..end('\n'), vec![(local, Made::All)])
            }
            _ => (line..end(';'), Vec::new()),
        }
    }

    /// The variables and fields that hold something of the package.
    fn hold(&mut self, language: Language) {
        let mut held: HashMap<String, Made> = HashMap::new();
        let (typed, value) = if language == Language::Go { (&NOTED, &MADE) } else { (&TYPED, &VALUE) };
        for hit in typed.captures_iter(&self.bare).filter(|hit| !matches!(&hit[1], "return" | "case" | "range" | "chan" | "func" | "go" | "defer")) {
            let made = WORD.find_iter(&hit[2]).find_map(|word| self.names.get(word.as_str()).filter(|made| !matches!(made, Made::All | Made::Default) || language != Language::Script).map(|made| (word, made)));
            if let Some((word, made)) = made {
                // `redis::Client` says more than `redis` does.
                let last = hit[2][word.start()..].split(['<', ' ', '|', '[', '>']).next().and_then(|path| WORD.find_iter(path).last());
                let made = match (made, last) {
                    (Made::All, Some(last)) if last.as_str() != word.as_str() => Made::By(last.as_str().to_owned()),
                    (made, _) => made.clone(),
                };
                held.insert(hit[1].to_owned(), made);
            }
        }
        let values = value.captures_iter(&self.bare).filter_map(|hit| Some((hit[1].to_owned(), hit.get(3)?.start())));
        let with = HELD.captures_iter(&self.bare).filter(|_| language == Language::Python).filter_map(|hit| Some((hit[2].to_owned(), hit.get(1)?.start())));
        for (name, at) in values.chain(with).collect::<Vec<_>>() {
            if self.within(at) {
                continue;
            }
            if let Some(made) = self.maker(language, at) {
                held.entry(name).or_insert(made);
            }
        }
        self.held = held;
    }

    fn within(&self, at: usize) -> bool {
        self.imports.iter().any(|range| range.contains(&at))
    }

    /// What the value that begins here is made by.
    fn maker(&self, language: Language, at: usize) -> Option<Made> {
        let rest = &self.bare[at..];
        let path: Vec<&str> = rest.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | ':'))).next()?.split(['.', ':']).filter(|part| !part.is_empty()).collect();
        let made = self.names.get(*path.first()?)?;
        Some(match made {
            // `redis::Client::open` and `new bullmq.Queue`.
            Made::All => path[1..].iter().find(|part| part.starts_with(char::is_uppercase)).or(path.get(1)).map_or(Made::All, |part| {
                let given = language == Language::Go && rest.find(part).is_some_and(|from| rest[from + part.len()..].starts_with(['(', '[']));
                if given { Made::Given((*part).to_owned()) } else { Made::By((*part).to_owned()) }
            }),
            Made::By(_) | Made::Given(_) | Made::Default => made.clone(),
        })
    }

    /// What stands before the mark at `at`: where it begins, its names, and
    /// whether something on the way is called.
    fn receiver(&self, mut at: usize) -> Option<(usize, Vec<String>, bool)> {
        let bytes = self.bare.as_bytes();
        let (mut names, mut call) = (Vec::new(), false);
        loop {
            while at > 0 && (bytes[at - 1].is_ascii_whitespace() || matches!(bytes[at - 1], b'?' | b'!')) {
                at -= 1;
            }
            while at > 0 && matches!(bytes[at - 1], b')' | b']') {
                call |= bytes[at - 1] == b')';
                at = opened(bytes, at - 1)?;
            }
            let from = self.bare[..at].rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).map_or(0, |end| end + self.bare[end..].chars().next().map_or(1, char::len_utf8));
            if from == at {
                return None;
            }
            names.push(self.bare[from..at].to_owned());
            let before = self.bare[..from].trim_end().trim_end_matches('?');
            let mark = if before.ends_with("::") { 2 } else { usize::from(before.ends_with('.') && !before.ends_with("..")) };
            if mark == 0 {
                names.reverse();
                return Some((from, names, call));
            }
            at = before.len() - mark;
        }
    }

    /// What this file uses of the package, each as one asks for it.
    fn uses(&self, file: usize, language: Language, abroad: &HashMap<String, Made>) -> Vec<(Vec<String>, Place)> {
        let mut out: Vec<(Vec<String>, Place)> = Vec::new();
        let held = |name: &str| self.held.get(name).or_else(|| abroad.get(name));
        let mut called: HashSet<&str> = HashSet::new();
        for word in WORD.find_iter(&self.bare).filter(|word| !self.within(word.start())) {
            let before = self.bare[..word.start()].trim_end();
            let mark = if before.ends_with("::") { 2 } else { usize::from(before.ends_with('.') && !before.ends_with("..")) };
            let place = |from: usize| Place { file, from, at: word.start(), call: true };
            let after = &self.bare[word.end()..];
            if mark == 0 {
                let Some(made) = self.names.get(word.as_str()) else { continue };
                // The path that begins here: `z.object`, `redis::Client::open`.
                let end = after.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | ':'))).unwrap_or(after.len());
                let rest: Vec<&str> = after[..end].split(['.', ':']).filter(|part| !part.is_empty()).collect();
                // `name: value` and `name.` before a line break lead nowhere.
                let rest = if after.starts_with('.') || after.starts_with("::") { rest } else { Vec::new() };
                called.insert(word.as_str());
                let mut path: Vec<String> = match made {
                    Made::All => Vec::new(),
                    Made::Default => vec!["default".into()],
                    Made::By(name) | Made::Given(name) => vec![name.clone()],
                };
                if *made == Made::All {
                    // Modules in Rust lead on to the name.
                    let most = if language == Language::Rust { rest.iter().position(|part| part.starts_with(char::is_uppercase)).map_or(rest.len(), |at| at + 1) } else { 1 };
                    path.extend(rest.iter().take(most).map(|part| (*part).to_owned()));
                }
                if path.is_empty() {
                    continue;
                }
                let deep = if *made == Made::All { path.len() } else { 0 };
                out.push((path.clone(), place(word.start())));
                if let Some(next) = rest.get(deep) {
                    path.push((*next).to_owned());
                    out.push((path, place(word.start())));
                }
                continue;
            }
            // A member of a value that was made before.
            let Some((from, names, false)) = self.receiver(before.len() - mark) else { continue };
            if self.names.contains_key(&names[0]) {
                continue;
            }
            if let Some(Made::By(owner) | Made::Given(owner)) = names.last().and_then(|name| held(name)).filter(|made| matches!(made, Made::By(owner) | Made::Given(owner) if owner.starts_with(char::is_uppercase))) {
                out.push((vec![owner.clone(), word.as_str().to_owned()], place(from)));
            }
        }
        // What is only imported counts too: it has to be there.
        for (local, made) in &self.names {
            if let Made::By(name) = made
                && !called.contains(local.as_str())
                && let Some(range) = self.imports.iter().find(|range| WORD.find_iter(&self.bare[(*range).clone()]).any(|word| word.as_str() == name))
            {
                out.push((vec![name.clone()], Place { file, from: range.start, at: range.start, call: false }));
            }
        }
        out
    }

    /// Where this file uses a name: `owner` is the class that has it, when one
    /// was asked for.
    fn places(&self, file: usize, owner: Option<&str>, name: &str, abroad: &HashMap<String, Made>) -> Vec<Place> {
        let mut out: Vec<Place> = Vec::new();
        let bytes = self.bare.as_bytes();
        let locals: HashSet<&str> = self.names.iter().filter(|(_, made)| owner.is_none() && **made == Made::By(name.to_owned())).map(|(local, _)| local.as_str()).collect();
        let held = |name: &str| self.held.get(name).or_else(|| abroad.get(name));
        for word in WORD.find_iter(&self.bare).filter(|word| word.as_str() == name || locals.contains(word.as_str())) {
            if self.within(word.start()) {
                continue;
            }
            let before = self.bare[..word.start()].trim_end();
            let mark = if before.ends_with("::") { 2 } else { usize::from(before.ends_with('.') && !before.ends_with("..")) };
            let next = bytes[word.end()..].iter().find(|byte| !byte.is_ascii_whitespace());
            let call = matches!(next, Some(b'(' | b'<')) || (next == Some(&b':') && self.bare[word.end()..].starts_with("::")) || (next == Some(&b'!') && !self.bare[word.end()..].trim_start().starts_with("!="));
            if mark == 0 {
                // A key of an object has the same name and says nothing.
                let key = next == Some(&b':') && !call;
                if locals.contains(word.as_str()) && !key {
                    let tag = before.ends_with('<') && word.as_str().starts_with(char::is_uppercase);
                    let from = if tag { before.len() - 1 } else { word.start() };
                    out.push(Place { file, from, at: word.start(), call: call || tag });
                }
                continue;
            }
            if word.as_str() != name {
                continue;
            }
            let Some((from, names, called)) = self.receiver(before.len() - mark) else { continue };
            let first = self.names.get(&names[0]);
            let fits = match first {
                // `z.string().min(1)`: all of it is the package's.
                Some(Made::All | Made::Default) => owner.is_none_or(|owner| names.iter().any(|name| name == owner) || !names[1..].iter().any(|name| name.starts_with(char::is_uppercase))),
                Some(made) => made.fits(owner),
                // After a call the value may be of any kind.
                None => !called && names.last().and_then(|name| held(name)).is_some_and(|made| made.fits(owner)),
            };
            if fits {
                out.push(Place { file, from, at: word.start(), call });
            }
        }
        out
    }

    /// Whether an attribute or a decorator begins here.
    fn marks(&self, at: usize) -> bool {
        self.bare[at..].trim_start().starts_with(['#', '@'])
    }

    /// Where the expression at a place begins, with its line, and ends.
    fn span(&self, place: &Place) -> (usize, usize) {
        let from = self.bare[..place.from].rfind('\n').map_or(0, |end| end + 1);
        let bytes = self.bare.as_bytes();
        let (mut at, mut depth) = (from, 0usize);
        let tag = bytes[place.from] == b'<';
        while at < bytes.len() {
            match bytes[at] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                b'\n' if at > place.at && depth == 0 && (!tag || self.bare[place.from..at].contains('>')) => {
                    // A chain goes on in the next line, and what an attribute or
                    // a decorator belongs to comes after it.
                    let next = self.bare[at..].trim_start();
                    let line = self.bare[..at].rfind('\n').map_or(0, |end| end + 1);
                    if !next.starts_with('.') && !next.starts_with("?.") && !self.marks(line) {
                        break;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        (from, at)
    }

    /// The whole expression at a place, from the start of its line, and the
    /// lines it takes.
    fn shown(&self, place: &Place) -> (String, Range<usize>) {
        let (from, at) = self.span(place);
        let most = if self.marks(from) { MARKED } else { LINES };
        let lines: Vec<&str> = self.code[from..at].trim_end().lines().filter(|line| !line.trim().is_empty()).collect();
        let edge = lines.iter().map(|line| line.len() - line.trim_start().len()).min().unwrap_or(0);
        // What was asked for is in view, also in a long expression.
        let before = self.bare[from..place.at].lines().filter(|line| !line.trim().is_empty()).count().saturating_sub(1);
        let skip = if before >= most { before.saturating_sub(1) } else { 0 };
        let mut out: Vec<String> = Vec::new();
        if skip > 0 {
            out.extend([wide(&lines[0][edge..], 160), "  ...".into()]);
        }
        out.extend(lines.iter().skip(skip).take(most).map(|line| wide(&line[edge..], 160)));
        if lines.len() > skip + most {
            out.push("  ...".into());
        }
        (out.join("\n"), self.line(from)..self.line(at) + 1)
    }

    fn line(&self, at: usize) -> usize {
        self.bare[..at].matches('\n').count() + 1
    }
}

/// Where the bracket that closes at `at` was opened.
fn opened(bytes: &[u8], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (place, byte) in bytes[..=at].iter().enumerate().rev() {
        match byte {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' => {
                depth -= 1;
                if depth == 0 {
                    return Some(place);
                }
            }
            _ => {}
        }
    }
    None
}

fn tests(path: &str) -> bool {
    path.split(['/', '.', '_', '-']).any(|part| matches!(part, "test" | "tests" | "spec" | "specs" | "fixtures" | "__tests__" | "examples"))
}

impl Usage {
    /// Reads the project around a folder. `called` is the package as code
    /// names it.
    pub fn of(folder: &Path, language: Language, called: &str) -> Self {
        let root = project(folder);
        let files = own(&root, language).into_iter().map(|(path, code)| File::new(path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('\\', "/"), code, language, called));
        Self { files: files.collect() }
    }

    /// Every name of the package that the code uses, members too.
    pub fn used(&self, language: Language) -> Vec<Used> {
        let mark = if language == Language::Rust { "::" } else { "." };
        let mut all: BTreeMap<String, Used> = BTreeMap::new();
        for (at, file) in self.files.iter().enumerate() {
            let abroad = self.abroad(at);
            if file.names.is_empty() && abroad.is_empty() {
                continue;
            }
            let mut near: BTreeSet<String> = BTreeSet::new();
            let mut here: BTreeSet<String> = BTreeSet::new();
            for (name, place) in file.uses(at, language, &abroad) {
                let name = name.join(mark);
                if here.is_empty() {
                    near.extend(WORD.find_iter(&file.bare).filter(|word| !file.within(word.start())).map(|word| word.as_str().to_owned()));
                }
                here.insert(name.clone());
                let one = all.entry(name.clone()).or_insert_with(|| Used { name, places: 0, first: format!("{}:{}", file.path, file.line(place.at)), made: false, words: BTreeSet::new(), near: BTreeSet::new() });
                one.places += 1;
                one.made |= if language == Language::Python { place.call } else { file.bare[..place.from].trim_end().ends_with("new") };
                if one.places <= WORDY {
                    let (from, to) = file.span(&place);
                    one.words.extend(WORD.find_iter(&file.bare[from..to]).map(|word| word.as_str().to_owned()));
                }
            }
            for name in here {
                all.get_mut(&name).expect("it was put there").near.extend(near.iter().cloned());
            }
        }
        all.into_values().collect()
    }

    /// The paths that each imported name is taken from.
    pub fn taken(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        self.files.iter().flat_map(|file| &file.taken).for_each(|(name, of)| {
            out.entry(name.clone()).or_default().insert(of.clone());
        });
        out
    }

    /// The names of the package that the project imports, those in most files
    /// first.
    pub fn names(&self) -> Option<String> {
        let mut all: BTreeMap<&str, usize> = BTreeMap::new();
        let using: Vec<&File> = self.files.iter().filter(|file| !file.names.is_empty()).collect();
        for file in &using {
            let names: BTreeSet<&str> = file.names.values().filter_map(|made| if let Made::By(name) = made { Some(name.as_str()) } else { None }).collect();
            names.into_iter().for_each(|name| *all.entry(name).or_default() += 1);
        }
        let mut all: Vec<(&str, usize)> = all.into_iter().collect();
        all.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let first = using.iter().find(|file| !tests(&file.path)).or(using.first())?;
        let names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
        let list = if names.is_empty() { String::new() } else { format!(": {}", wide(&names.join(", "), 300)) };
        Some(format!("This project uses it in {}, such as {}{list}\n", count(using.len(), "file"), first.path))
    }

    /// What a file has from another one of the project: `queue` where that
    /// one exports a queue.
    fn abroad(&self, at: usize) -> HashMap<String, Made> {
        let file = &self.files[at];
        let mut out = HashMap::new();
        for other in self.files.iter().filter(|other| !other.held.is_empty() && other.path != file.path) {
            let path = Path::new(&other.path);
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let folder = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
            let stem = if matches!(&*stem, "index" | "mod" | "__init__" | "lib") { folder } else { stem };
            if stem.is_empty() || !file.code.contains(&*stem) {
                continue;
            }
            for line in file.code.split(['\n', ';']).filter(|line| (line.contains("import") || line.contains("require(") || line.trim_start().starts_with("use ")) && line.contains(&*stem)) {
                let words: HashSet<&str> = WORD.find_iter(line).map(|word| word.as_str()).collect();
                if words.contains(&*stem) || line.contains(&format!("/{stem}")) {
                    out.extend(other.held.iter().filter(|(name, _)| words.contains(name.as_str())).map(|(name, made)| (name.clone(), made.clone())));
                }
            }
        }
        out
    }

    /// Places that use the asked names, each with its file and line.
    pub fn shown(&self, names: &[String]) -> Vec<String> {
        let abroad: Vec<HashMap<String, Made>> = (0..self.files.len()).map(|at| self.abroad(at)).collect();
        let mut told: Vec<(usize, Range<usize>)> = Vec::new();
        let (mut out, mut room) = (Vec::new(), ROOM);
        for want in names {
            let parts: Vec<&str> = want.split(['.', ':']).filter(|part| !part.is_empty()).collect();
            let Some((name, before)) = parts.split_last() else { continue };
            // A name in small letters is a place, not the class that has it.
            let owner = before.last().copied().filter(|owner| owner.starts_with(char::is_uppercase));
            let mut places: Vec<Place> = self.files.iter().enumerate().filter(|(at, file)| !file.names.is_empty() || !abroad[*at].is_empty()).flat_map(|(at, file)| file.places(at, owner, name, &abroad[at])).collect();
            let files = places.iter().map(|place| place.file).collect::<HashSet<_>>().len();
            let all = places.len();
            places.sort_by_key(|place| (!place.call, tests(&self.files[place.file].path), place.file, place.at));
            let most = if names.len() == 1 { 3 } else { 2 };
            let mut chosen: Vec<String> = Vec::new();
            let mut texts: HashSet<String> = HashSet::new();
            let mut from: Vec<usize> = Vec::new();
            // One from each file, then more of the same.
            for again in [false, true] {
                for place in &places {
                    let file = &self.files[place.file];
                    let spot = (place.file, file.line(place.at));
                    if chosen.len() == most || from.contains(&place.file) != again || told.iter().any(|(file, lines)| *file == place.file && lines.contains(&spot.1)) {
                        continue;
                    }
                    let (text, lines) = file.shown(place);
                    let block = format!("// {}:{}\n{text}\n", file.path, spot.1);
                    let long = block.chars().count();
                    if long <= room && texts.insert(text.split_whitespace().collect()) {
                        room -= long;
                        told.push((place.file, lines));
                        from.push(place.file);
                        chosen.push(block);
                    }
                }
            }
            if !chosen.is_empty() {
                let more = if all > chosen.len() { format!("// {want}: {} in {}\n", count(all, "place"), count(files, "file")) } else { String::new() };
                out.push(more + &chosen.concat());
            }
        }
        out
    }
}

fn count(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}
