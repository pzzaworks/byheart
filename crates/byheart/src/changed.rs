//! What another version of a package changes for the code of this project:
//! only the names that it uses, read from both versions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::answer::{optional, wide};
use crate::go;
use crate::origin::holds;
use crate::usage::Used;

/// The characters of an answer, and of one declaration in it.
pub const MOST: usize = 9_000;
const LONG: usize = 420;
/// So many forms of one name.
const FORMS: usize = 2;
/// So many lines are taken from a changelog.
const NOTES: usize = 10;

/// What a version has under a name.
#[derive(Default)]
pub struct Said {
    /// Its declarations, each in lines as they are printed.
    pub own: Vec<Vec<String>>,
    /// The types behind it, by name.
    pub behind: Vec<(String, Vec<String>)>,
    /// What it says of its end.
    pub outdated: Option<String>,
}

pub enum Told {
    Said(Said),
    /// Surely not there, with the names that are like it.
    Gone(Vec<String>),
    /// It may be there, but was not seen.
    Unsure,
}

/// One version of a package, as its reader sees it.
pub trait Version {
    fn number(&self) -> String;
    fn dir(&self) -> PathBuf;
    fn told(&mut self, name: &str) -> Told;
}

static HOLDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:export |declare |default |abstract |pub |unsafe |const )*(class|interface|enum|struct|union|trait|type)\b[^\n]*\{$").expect("a valid pattern"));
/// A class of Python, and what stands in it.
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^class \w+.*:$").expect("a valid pattern"));
static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:@.*?\s)?(?:(?:async\s+)?def\s+)?(\w+)").expect("a valid pattern"));
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^(?:(?:pub|readonly|static|get|set|async|abstract|unsafe|const|fn|type)\s+)*(?:"([^"]+)"|'([^']+)'|([A-Za-z_$][\w$]*))"#).expect("a valid pattern"));

/// A declaration taken apart.
#[derive(Default)]
struct Shape {
    /// Its members, where it holds some, each with all its forms.
    members: BTreeMap<String, Vec<String>>,
    outdated: BTreeMap<String, String>,
    holds: bool,
    class: bool,
    text: String,
}

/// A line of code and the remark behind it.
fn apart(line: &str) -> (&str, &str) {
    let mut quote = None;
    for (at, char) in line.char_indices() {
        match (quote, char) {
            (None, '"' | '\'' | '`') => quote = Some(char),
            (Some(open), _) if open == char => quote = None,
            // A lifetime opens no text.
            (Some('\''), ' ' | ',' | '>') => quote = None,
            (None, '/') if line[at..].starts_with("//") => return (line[..at].trim_end(), line[at + 2..].trim()),
            _ => {}
        }
    }
    (line.trim_end(), "")
}

fn plain(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut text = text.trim_end_matches([';', ',']);
    for word in ["export ", "declare ", "default ", "pub "] {
        text = text.strip_prefix(word).unwrap_or(text);
    }
    text.to_owned()
}

fn depth(text: &str) -> i32 {
    text.chars().map(|char| match char { '(' | '[' | '{' => 1, ')' | ']' | '}' => -1, _ => 0 }).sum()
}

fn shape(lines: &[String]) -> Shape {
    let mut out = Shape::default();
    let code: Vec<(&str, &str)> = lines.iter().map(|line| apart(line)).filter(|(code, _)| !code.trim().is_empty()).collect();
    let Some((first, _)) = code.first() else { return out };
    out.text = plain(&code.iter().map(|(code, _)| *code).collect::<Vec<_>>().join("\n"));
    if CLASS.is_match(first) {
        // One that is a dictionary is made and read by its keys.
        (out.holds, out.class) = (true, !first.ends_with("(TypedDict):"));
        for (line, _) in &code[1..] {
            if let Some(key) = FIELD.captures(line.trim()) {
                out.members.entry(key[1].to_owned()).or_default().push(plain(line));
            }
        }
        return out;
    }
    // All of it may stand on one line.
    let one = first.trim_end();
    let body = one.find(" {").map(|at| at + 1).filter(|at| code.len() == 1 && closes(&one[*at..]) == Some(one.len() - at - 1));
    let Some(kind) = HOLDS.captures(body.map_or(first, |at| &one[..=at])) else { return out };
    (out.holds, out.class) = (true, &kind[1] == "class");
    if let Some(at) = body {
        for part in split(&one[at + 1..one.len() - 1], b";,") {
            if let Some(key) = KEY.captures(&part).and_then(|hit| hit.iter().skip(1).flatten().next().map(|key| key.as_str().to_owned())) {
                out.members.entry(key).or_default().push(plain(&part));
            }
        }
        return out;
    }
    let (mut open, mut text, mut notes) = (0, String::new(), Vec::new());
    for (code, note) in &code[1..] {
        if open == 0 && code.starts_with('}') {
            // What comes after it are methods, which are asked for by name.
            break;
        }
        open += depth(code);
        text.push_str(code);
        text.push('\n');
        notes.push(*note);
        if open > 0 {
            continue;
        }
        if let Some(key) = KEY.captures(text.trim_start()).and_then(|hit| hit.iter().skip(1).flatten().next().map(|key| key.as_str().to_owned())) {
            if let Some(note) = notes.iter().find_map(|note| note.find("deprecated").map(|at| note[at..].to_owned())) {
                out.outdated.insert(key.clone(), note);
            }
            out.members.entry(key).or_default().push(plain(&text));
        }
        (open, text, notes) = (0, String::new(), Vec::new());
    }
    out
}

/// The parts of a list that no bracket holds together.
fn parts(list: &str) -> Vec<String> {
    split(list, b",")
}

/// The parts between these signs, but not between those inside of brackets.
fn split(list: &str, signs: &[u8]) -> Vec<String> {
    let (mut out, mut open, mut from) = (Vec::new(), 0, 0);
    let bytes = list.as_bytes();
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'(' | b'[' | b'{' | b'<' => open += 1,
            b')' | b']' | b'}' => open -= 1,
            b'>' if at > 0 && !matches!(bytes[at - 1], b'=' | b'-') => open -= 1,
            sign if open == 0 && signs.contains(sign) => {
                out.push(list[from..at].trim().to_owned());
                from = at + 1;
            }
            _ => {}
        }
    }
    out.push(list[from..].trim().to_owned());
    out.retain(|part| !part.is_empty());
    out
}

/// Where the bracket that opens at the start of a text is closed.
fn closes(text: &str) -> Option<usize> {
    let mut open = 0;
    let bytes = text.as_bytes();
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'(' | b'[' | b'{' | b'<' => open += 1,
            b'>' if at > 0 && matches!(bytes[at - 1], b'=' | b'-') => {}
            b')' | b']' | b'}' | b'>' => {
                open -= 1;
                if open == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// One thing that is given or held: `name?: Type`.
#[derive(Clone)]
struct Slot {
    free: bool,
    kind: String,
}

/// A declaration as its callers see it.
struct Form {
    takes: Option<Vec<Slot>>,
    /// What comes back, or the type of what is no function.
    gives: String,
    free: bool,
}

/// A type without what rarely matters to a caller: what stands in its angles,
/// the namespace it is taken from, and the names of type parameters. What a
/// promise or a list holds does matter.
fn loose(kind: &str, generics: &[String]) -> String {
    const HOLD: [&str; 8] = ["Promise", "Array", "Option", "Result", "Vec", "Box", "Partial", "Record"];
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[a-z][\w$]*(?:\.|::)([A-Z$])").expect("a valid pattern"));
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_$][\w$]*").expect("a valid pattern"));
    let kind = SPACE.replace_all(kind, "$1");
    let mut out = String::new();
    let mut at = 0;
    while at < kind.len() {
        let rest = &kind[at..];
        if rest.starts_with('<') && !rest.starts_with("<=") {
            let Some(end) = closes(rest) else { break };
            let holder = WORD.find_iter(&out).last().filter(|word| word.end() == out.len()).is_some_and(|word| HOLD.contains(&word.as_str()));
            if holder {
                out.push_str(&format!("<{}>", loose(&rest[1..end], generics)));
            }
            at += end + 1;
            continue;
        }
        let char = rest.chars().next().expect("not at the end");
        if !char.is_whitespace() {
            out.push(char);
        }
        at += char.len_utf8();
    }
    WORD.replace_all(&out, |word: &regex::Captures| if generics.iter().any(|name| *name == word[0]) { "_".to_owned() } else { word[0].to_owned() }).into_owned()
}

fn slot(text: &str, generics: &[String]) -> Slot {
    let rest = text.starts_with("...");
    let mut open = 0;
    let colon = text.char_indices().find(|(at, char)| {
        open += match char { '(' | '[' | '{' => 1, ')' | ']' | '}' => -1, _ => 0 };
        *char == ':' && open == 0 && !text[at + 1..].starts_with(':') && !text[..*at].ends_with(':')
    });
    let (name, kind) = colon.map_or((text, text), |(at, _)| (text[..at].trim(), text[at + 1..].trim()));
    Slot { free: rest || name.ends_with('?'), kind: loose(kind, generics) }
}

fn form(text: &str) -> Form {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:(?:function|const|let|var|async|static|readonly|get|set|abstract|unsafe|fn|type|enum)\s+)*").expect("a valid pattern"));
    let text = &text[WORDS.find(text).map_or(0, |words| words.end())..];
    let name = text.find(|char: char| !(char.is_alphanumeric() || "_$?\"'-".contains(char))).unwrap_or(text.len());
    let free = text[..name].ends_with('?');
    let mut rest = text[name..].trim_start();
    // `const read: (path: string) => string` is called like a function.
    if let Some(kind) = rest.strip_prefix(':').map(str::trim_start)
        && kind.starts_with(['(', '<'])
        && let Some(end) = closes(kind)
        && (kind.starts_with('<') || kind[end + 1..].trim_start().starts_with("=>"))
    {
        rest = kind;
    }
    let mut generics: Vec<String> = Vec::new();
    if rest.starts_with('<')
        && let Some(end) = closes(rest)
    {
        generics = parts(&rest[1..end]).iter().filter_map(|part| part.trim_start_matches("const ").split([' ', ':', '=']).next().map(str::to_owned)).filter(|name| !name.starts_with('\'')).collect();
        rest = rest[end + 1..].trim_start();
    }
    if rest.starts_with('(')
        && let Some(end) = closes(rest)
    {
        let takes = parts(&rest[1..end]).iter().map(|part| slot(part, &generics)).collect();
        let gives = rest[end + 1..].trim_start().trim_start_matches("=>").trim_start_matches("->").trim_start_matches(':');
        // The bounds of Rust are like type parameters.
        let gives = gives.split(" where ").next().unwrap_or(gives);
        return Form { takes: Some(takes), gives: loose(gives, &generics), free };
    }
    Form { takes: None, gives: loose(rest.trim_start_matches(':'), &generics), free }
}

/// The name that a function was declared with.
fn named(line: &str) -> Option<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:function|fn|def)\s+([A-Za-z_$][\w$]*)").expect("a valid pattern"));
    NAME.captures(line).map(|hit| hit[1].to_owned())
}

/// How much one form differs from another, for code that was written for it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Grade {
    Same,
    /// Only in what may be left out, or in type parameters.
    Slight,
    Changed,
}

/// A function of Python as its callers see it.
struct Call {
    takes: Vec<Taken>,
    gives: BTreeSet<String>,
    waits: bool,
}

struct Taken {
    name: String,
    stars: usize,
    kind: BTreeSet<String>,
    free: bool,
    /// It can only be given by name.
    named: bool,
}

/// The types that one of Python stands for: `Optional[str]` is `str | None`.
fn kinds(text: &str) -> BTreeSet<String> {
    static FROM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[a-z_][\w]*\.").expect("a valid pattern"));
    static OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:List|Dict|Set|Tuple|Type|FrozenSet)\[").expect("a valid pattern"));
    let text: String = text.chars().filter(|char| !char.is_whitespace() && !matches!(char, '"' | '\'')).collect();
    let text = FROM.replace_all(&text, "");
    let text = OLD.replace_all(&text, |hit: &regex::Captures| hit[0].to_lowercase());
    let inner = |name: &str| text.strip_prefix(name).filter(|rest| closes(&format!("[{rest}")) == Some(rest.len())).map(|rest| &rest[..rest.len() - 1]);
    if let Some(one) = inner("Optional[") {
        return kinds(one).into_iter().chain(["None".to_owned()]).collect();
    }
    let list = inner("Union[").map(|list| split(list, b",")).unwrap_or_else(|| split(&text, b"|"));
    if list.len() < 2 { list.into_iter().collect() } else { list.iter().flat_map(|one| kinds(one)).collect() }
}

fn call(text: &str) -> Option<Call> {
    static DEF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:@.*?\s)?(async\s+)?def\s+\w+(?:\[[^(]*\])?\(").expect("a valid pattern"));
    let hit = DEF.captures(text)?;
    let rest = &text[hit[0].len() - 1..];
    let end = closes(rest)?;
    let mut takes: Vec<Taken> = Vec::new();
    let mut named = false;
    for part in parts(&rest[1..end]) {
        if part == "/" {
            continue;
        }
        let stars = part.len() - part.trim_start_matches('*').len();
        let (whole, value) = split_value(part.trim_start_matches('*'));
        let (name, kind) = whole.split_once(':').unwrap_or((whole, ""));
        if !name.is_empty() {
            takes.push(Taken { name: name.trim().to_owned(), stars, kind: kinds(kind), free: value || stars > 0, named });
        }
        named |= stars == 1;
    }
    Some(Call { takes, gives: kinds(rest[end + 1..].trim_start().trim_start_matches("->")), waits: hit.get(1).is_some() })
}

/// What stands before the `=` of a parameter, and whether there is one.
fn split_value(text: &str) -> (&str, bool) {
    text.split_once('=').map_or((text, false), |(before, _)| (before.trim(), true))
}

/// The same as `grade`, for calls in Python: they give by place or by name.
fn felt(old: &Call, new: &Call) -> Grade {
    // Many have no types, or got them only later.
    let fits = |few: &BTreeSet<String>, all: &BTreeSet<String>| few.is_empty() || all.is_empty() || all.contains("Any") || few.contains("Any") || few.is_subset(all);
    let stars = |call: &Call, stars: usize| call.takes.iter().any(|one| one.stars == stars);
    let plain = |call: &Call, name: &str| call.takes.iter().filter(|one| one.stars == 0).position(|one| one.name == name);
    let taken = old.takes.iter().filter(|one| !one.name.starts_with('_')).all(|one| {
        if one.stars > 0 {
            return stars(new, one.stars);
        }
        let Some(at) = plain(new, &one.name) else { return one.named && stars(new, 2) };
        let next = new.takes.iter().filter(|one| one.stars == 0).nth(at).expect("it was found there");
        fits(&one.kind, &next.kind) && (next.free || !one.free) && (one.named || !next.named && plain(old, &one.name) == Some(at))
    });
    let given = new.takes.iter().all(|one| one.free || plain(old, &one.name).is_some());
    if old.waits != new.waits || !taken || !given || !fits(&new.gives, &old.gives) {
        return Grade::Changed;
    }
    let same = old.gives == new.gives && old.takes.iter().all(|one| new.takes.iter().any(|next| next.name == one.name && next.kind == one.kind));
    if same { Grade::Same } else { Grade::Slight }
}

fn grade(old: &str, new: &str) -> Grade {
    if old == new {
        return Grade::Same;
    }
    if let Some(alike) = go::alike(old, new) {
        return match alike {
            go::Alike::Same => Grade::Same,
            go::Alike::More => Grade::Slight,
            go::Alike::Not => Grade::Changed,
        };
    }
    match (call(old), call(new)) {
        (Some(old), Some(new)) => return felt(&old, &new),
        (None, None) => {}
        _ => return Grade::Changed,
    }
    let (old, new) = (form(old), form(new));
    if old.gives != new.gives || (old.free && !new.free) {
        return Grade::Changed;
    }
    match (&old.takes, &new.takes) {
        (None, None) => Grade::Slight,
        (Some(old), Some(new)) => {
            let given = new.iter().enumerate().all(|(at, slot)| slot.free || old.get(at).is_some_and(|old| !old.free && old.kind == slot.kind));
            let taken = old.iter().enumerate().all(|(at, slot)| new.get(at).is_some_and(|new| slot.free || new.kind == slot.kind));
            if !given || !taken {
                return Grade::Changed;
            }
            if old.iter().zip(new).all(|(old, new)| old.kind == new.kind) { Grade::Same } else { Grade::Slight }
        }
        _ => Grade::Changed,
    }
}

/// How far the forms of one name went from what they were, with those that
/// are gone and those that came.
fn differs(old: &[String], new: &[String]) -> (Grade, Vec<String>, Vec<String>) {
    let best = |old: &String| new.iter().map(|new| grade(old, new)).min().unwrap_or(Grade::Changed);
    let graded: Vec<(&String, Grade)> = old.iter().map(|old| (old, best(old))).collect();
    let gone = graded.iter().filter(|(_, grade)| *grade == Grade::Changed).map(|(old, _)| (*old).clone()).collect();
    let came = new.iter().filter(|new| old.iter().all(|old| grade(old, new) != Grade::Same)).cloned().collect();
    (graded.iter().map(|(_, grade)| *grade).max().unwrap_or(Grade::Same), gone, came)
}

/// A form to be read: long type parameters say little.
fn brief(text: &str) -> String {
    let short = text.find('<').filter(|at| text.find('(').is_none_or(|call| *at < call)).and_then(|at| {
        let end = closes(&text[at..])?;
        (end > 60).then(|| format!("{}<...>{}", &text[..at], &text[at + end + 1..]))
    });
    wide(&short.unwrap_or_else(|| text.to_owned()), LONG)
}

fn shown(texts: &[String]) -> String {
    let more = if texts.len() > FORMS { format!(" (and {} more forms)", texts.len() - FORMS) } else { String::new() };
    texts.iter().take(FORMS).map(|text| brief(text)).collect::<Vec<_>>().join("\n          ") + &more
}

fn change(old: &[String], new: &[String]) -> String {
    if new.is_empty() { format!("  before: {}\n", shown(old)) } else { format!("  before: {}\n  now:    {}\n", shown(old), shown(new)) }
}

/// What the name itself went through, and which of its members changed that
/// this code does not name.
fn own(old: &[Shape], new: &[Shape], used: &Used) -> (Grade, String, Vec<String>) {
    let loose = |shapes: &[Shape]| shapes.iter().filter(|shape| !shape.holds).map(|shape| shape.text.clone()).collect::<Vec<String>>();
    let (was, is) = (loose(old), loose(new));
    let (mut grade, mut out, mut others) = (Grade::Same, String::new(), Vec::new());
    if old.iter().any(|shape| shape.holds) != new.iter().any(|shape| shape.holds) {
        let first = |shapes: &[Shape]| shapes.iter().map(|shape| wide(&shape.text, 200)).take(1).collect::<Vec<_>>();
        return (Grade::Changed, change(&first(old), &first(new)), others);
    }
    if !was.is_empty() {
        let (how, gone, came) = differs(&was, &is);
        grade = how;
        if how == Grade::Changed {
            out.push_str(&change(&gone, &came));
        }
    }
    for (shape, next) in old.iter().filter(|shape| shape.holds).filter_map(|shape| Some((shape, new.iter().find(|next| next.holds && next.class == shape.class)?))) {
        // The methods of a class are compared where they are called, and how
        // it is made only where it is made.
        for (key, texts) in shape.members.iter().filter(|(key, _)| !shape.class || used.made && matches!(key.as_str(), "constructor" | "__init__")) {
            let known = shape.class || used.near.contains(key);
            if !known && next.members.get(key).is_none_or(|next| differs(texts, next).0 == Grade::Changed) {
                others.push(key.clone());
            }
            if !known {
                continue;
            }
            let Some(next) = next.members.get(key) else {
                grade = Grade::Changed;
                out.push_str(&format!("  `{key}` is gone. It was: {}\n", shown(texts)));
                continue;
            };
            let (how, gone, came) = differs(texts, next);
            grade = grade.max(how);
            if how == Grade::Changed {
                let title = if shape.class { String::new() } else { format!("  `{key}`\n") };
                out.push_str(&(title + &change(&gone, &came)));
            }
        }
    }
    (grade, out, others)
}

/// The types behind the names, each with the names it stands behind.
#[derive(Default)]
struct Behind {
    old: Shape,
    by: Vec<String>,
    words: BTreeSet<String>,
}

impl Behind {
    /// What changed in it: what this code gives or reads, what it now has to
    /// give, and the names of the rest.
    fn changes(&self, name: &str, new: &Shape) -> (String, Vec<&str>) {
        let (mut out, mut others) = (String::new(), Vec::new());
        for (key, texts) in &self.old.members {
            let known = self.words.contains(key);
            match new.members.get(key).map(|next| differs(texts, next)) {
                None if known => out.push_str(&format!("  `{key}` is gone. It was: {}\n", shown(texts))),
                Some((Grade::Changed, gone, came)) if known => out.push_str(&format!("  `{key}`\n{}", change(&gone, &came))),
                None | Some((Grade::Changed, ..)) => others.push(key.as_str()),
                Some(_) => {}
            }
            if let Some(note) = new.outdated.get(key).filter(|_| known && !self.old.outdated.contains_key(key)) {
                out.push_str(&format!("  `{key}` is {note}\n"));
            }
        }
        // Only what one has to fill in can lack something.
        for texts in new.members.iter().filter(|(key, _)| optional(name) && !self.old.members.contains_key(*key)).map(|(_, texts)| texts) {
            if texts.iter().all(|text| !form(text).free && text.contains(':')) {
                out.push_str(&format!("  now needed: {}\n", shown(texts)));
            }
        }
        (out, others)
    }
}

static LIKELY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:removed?|renamed?|dropp?(?:ed|s)?|no longer|must now|instead of)\b").expect("a valid pattern"));

fn changelog(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|entry| entry.path()).find(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        ["changelog.md", "changes.md", "history.md"].contains(&name.as_str())
    })
}

/// The newest line in the changelog of a package that says where a name went.
pub fn mention(dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(changelog(dir)?).ok()?;
    let line = text.lines().find(|line| line.contains(name) && holds(line, name) && LIKELY.is_match(line))?;
    Some(wide(line.trim().trim_start_matches(['-', '*', ' ']), 220))
}

/// What the changelog that came with the new version calls a break, between
/// the two versions. What names something of this project comes first, then
/// what a new major version says.
fn notes(dir: &Path, old: &str, new: &str, words: &BTreeSet<&str>) -> Option<(PathBuf, Vec<String>)> {
    static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#{1,4}\s.*?\bv?(\d+\.\d+\.\d+[\w.+-]*|\d+\.\d+)\b").expect("a valid pattern"));
    static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bbreaking\b").expect("a valid pattern"));
    let version = |text: &str| semver::Version::parse(text).or_else(|_| semver::Version::parse(&format!("{text}.0"))).ok();
    let (old, new) = (version(old)?, version(new)?);
    let file = changelog(dir)?;
    let text = std::fs::read_to_string(&file).ok()?;
    let mut at: Option<semver::Version> = None;
    let (mut breaks, mut out) = (false, Vec::new());
    for line in text.lines() {
        if let Some(found) = HEAD.captures(line).and_then(|hit| version(&hit[1])) {
            (at, breaks) = (Some(found).filter(|found| *found > old && *found <= new), false);
            continue;
        }
        if line.starts_with('#') {
            breaks = BREAK.is_match(line) || line.contains("Major");
            continue;
        }
        let words_of = line.trim().trim_start_matches(['-', '*', ' ']);
        let Some(at) = at.as_ref().filter(|_| !words_of.is_empty()) else { continue };
        // A small version that removes something repairs, as a rule.
        if breaks || BREAK.is_match(words_of) || at.patch == 0 && LIKELY.is_match(words_of) {
            let named = words_of.split(|char: char| !(char.is_alphanumeric() || matches!(char, '_' | '$'))).any(|word| words.contains(word));
            out.push(((!named, at.minor > 0 || at.patch > 0), format!("- {at}: {}", wide(words_of, 220))));
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    Some((file, out.into_iter().map(|(_, note)| note).collect()))
}

fn list(title: &str, names: &[String], most: usize) -> String {
    if names.is_empty() { String::new() } else { format!("{title}: {}\n", wide(&names.join(", "), most)) }
}

/// All of it as text, and whether something changed that this code may feel.
pub fn report(name: &str, old: &mut dyn Version, new: &mut dyn Version, used: &[Used], shown: impl Fn(&Path) -> String, most: usize) -> (String, bool) {
    let (from, to) = (old.number(), new.number());
    let (mut gone, mut changed, mut outdated) = (Vec::new(), Vec::new(), Vec::new());
    let (mut same, mut slight, mut never, mut unsure) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut behind: BTreeMap<String, Behind> = BTreeMap::new();
    // A type may stand behind another name than before.
    let mut now: BTreeMap<String, Shape> = BTreeMap::new();
    let (mut called, mut quiet): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let shapes = |said: &Said| said.own.iter().map(|lines| shape(lines)).collect::<Vec<Shape>>();
    for one in used {
        let place = format!("{}, used in {}{}", one.name, one.first, if one.places > 1 { format!(" and {} more", one.places - 1) } else { String::new() });
        let (before, after) = match (old.told(&one.name), new.told(&one.name)) {
            (Told::Said(before), Told::Said(after)) => (before, after),
            (Told::Said(_), Told::Gone(close)) => {
                gone.push(format!("- {place}{}\n", if close.is_empty() { String::new() } else { format!(". Close: {}", close.join(", ")) }));
                continue;
            }
            // The code is ahead of the version it came from.
            (Told::Gone(_), Told::Said(_)) => {
                same.push(one.name.clone());
                continue;
            }
            (Told::Gone(_), Told::Gone(_)) => {
                never.push(place);
                continue;
            }
            _ => {
                unsure.push(one.name.clone());
                continue;
            }
        };
        let (grade, text, others) = own(&shapes(&before), &shapes(&after), one);
        if !others.is_empty() {
            quiet.push(format!("{} ({})", one.name, wide(&others.join(", "), 100)));
        }
        let ends = after.outdated.as_ref().filter(|_| before.outdated.is_none());
        if let Some(note) = ends {
            outdated.push(format!("- {place}: {}\n", note.trim_start_matches("deprecated").trim_start_matches(':').trim()));
        }
        match grade {
            Grade::Changed => changed.push(format!("- {place}\n{text}")),
            Grade::Slight => slight.push(one.name.clone()),
            Grade::Same if ends.is_none() => same.push(one.name.clone()),
            Grade::Same => {}
        }
        for (name, lines) in &before.behind {
            let known = behind.entry(name.clone()).or_insert_with(|| Behind { old: shape(lines), ..Behind::default() });
            known.by.push(one.name.clone());
            known.words.extend(one.words.iter().cloned());
        }
        for (name, lines) in &after.behind {
            now.entry(name.clone()).or_insert_with(|| shape(lines));
        }
        // An old name that stays for a while leads to the new one.
        let own = |said: &Said| said.own.first().and_then(|lines| lines.first()).and_then(|line| named(line));
        let last = one.name.rsplit(['.', ':']).next().unwrap_or_default();
        if let (Some(was), Some(is)) = (own(&before), own(&after))
            && was == last
            && is != last
            && matches!(new.told(&is), Told::Said(_))
        {
            called.push(format!("{} (now {is})", one.name));
        }
    }
    let mut types = Vec::new();
    for (name, one) in behind.iter().filter(|(_, one)| one.old.holds && !one.old.class) {
        let Some(new) = now.get(name).filter(|new| new.holds && !new.class) else { continue };
        let (text, others) = one.changes(name, new);
        if !text.is_empty() {
            types.push(format!("- {name}, behind {}\n{text}", wide(&one.by.join(", "), 120)));
        }
        if !others.is_empty() {
            quiet.push(format!("{name} ({})", wide(&others.join(", "), 100)));
        }
    }
    let any = !(gone.is_empty() && changed.is_empty() && outdated.is_empty() && types.is_empty() && called.is_empty());
    let mut out = format!("{name} {from} -> {to}: what this changes for the names that this project uses, read from both versions\n");
    let mut left = 0;
    for (title, lines) in [("Gone", gone), ("Changed", changed), ("Changed in what they take and give, and named in this code", types), ("Deprecated since", outdated)] {
        if lines.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{title}:\n"));
        for line in lines {
            if out.chars().count() + line.chars().count() <= most { out.push_str(&line) } else { left += 1 }
        }
    }
    if left > 0 {
        out.push_str(&format!("// {left} more did not fit\n"));
    }
    out.push('\n');
    out.push_str(&list("Renamed, the old name still works", &called, 300));
    out.push_str(&list("Declared as before", &same, 500));
    out.push_str(&list("Different only in type parameters or in what may be left out", &slight, 300));
    out.push_str(&list("In neither version, so this code was wrong before", &never, 300));
    out.push_str(&list("Not compared, because one of the versions does not show them", &unsure, 300));
    out.push_str(&list("Changed as well, but not seen in this code", &quiet, 500));
    let words: BTreeSet<&str> = used.iter().flat_map(|one| one.name.split(['.', ':'])).filter(|word| word.len() > 3).collect();
    match notes(&new.dir(), &from, &to, &words) {
        Some((file, notes)) if !notes.is_empty() => {
            let more = if notes.len() > NOTES { format!(" ({NOTES} of {} lines)", notes.len()) } else { String::new() };
            out.push_str(&format!("\nWhat its changelog says of breaks{more}, in {}:\n{}\n", shown(&file), notes.into_iter().take(NOTES).collect::<Vec<_>>().join("\n")));
        }
        Some((file, _)) => out.push_str(&format!("Its changelog: {}\n", shown(&file))),
        None => {}
    }
    out.push_str("Only declarations were compared. What a function does can change without them.\n");
    (out, any)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn what_a_caller_feels_is_a_change() {
        let old = "add(name: string, data: Map<string, number>): Job";
        let same = |new: &str| grade(old, new);
        assert!(same("add(name: string, data: Map<string, number>, options?: { a: 1 }): Job") == Grade::Same);
        assert!(same("add(name: string, data: Map<string, number>, ...rest: string[]): Job") == Grade::Same);
        assert!(same("add<T>(name: string, data: core.Map<T, number>): Job<T>") == Grade::Same);
        for new in ["add(name: string, data: Map<string, number>, options: Options): Job", "add(name: string): Job", "add(name: string, data: Map<string, number>): Promise<Job>", "add(name: number, data: Map<string, number>): Job"] {
            assert!(same(new) == Grade::Changed, "{new}");
        }
        assert!(grade("fn add(&self, name: &str) -> Job", "fn add(&self, name: &str, last: bool) -> Job") == Grade::Changed);
        assert!(grade("const text: (params?: Raw) => Text", "function text(params?: string | Params): Text") == Grade::Slight);
        assert!(grade("const list: <A extends B>(of: A) => List<A>", "function list<T>(of: T): List<T>") == Grade::Same);
        assert!(grade("url?: string", "url: string") == Grade::Changed && grade("url: string", "url?: string") == Grade::Slight);
        assert!(grade("read(a: string): Promise<string>", "read(a: string): Promise<number>") == Grade::Changed);
    }

    #[test]
    fn calls_of_python_give_by_place_or_by_name() {
        let old = "def send(self, to: str, body: Optional[bytes] = None, *, wait: float = 1.0) -> Union[Job, None]";
        for (new, want) in [
            ("def send(self, to: str, body: bytes | None = None, *, wait: float = 2.0, last: bool = False) -> Job | None", Grade::Same),
            ("def send(self, to: str | URL, body: bytes | None = None, *, wait: float = 2.0) -> Job", Grade::Slight),
            ("def send(self, to, body=None, *, wait=1.0)", Grade::Slight),
            ("def send(self, to: str, body: bytes | None = None, *, delay: float = 1.0) -> Job | None", Grade::Changed),
            ("def send(self, to: str, *, body: bytes | None = None, wait: float = 1.0) -> Job | None", Grade::Changed),
            ("def send(self, to: str, body: bytes, *, wait: float = 1.0) -> Job | None", Grade::Changed),
            ("def send(self, to: str, body: bytes | None = None, *, wait: float = 1.0, key: str) -> Job | None", Grade::Changed),
            ("def send(self, first: int = 1, to: str = '', body: bytes | None = None, *, wait: float = 1.0) -> Job | None", Grade::Changed),
            ("async def send(self, to: str, body: Optional[bytes] = None, *, wait: float = 1.0) -> Union[Job, None]", Grade::Changed),
            ("def send(self, to: str, body: Optional[bytes] = None, *, wait: float = 1.0) -> Union[Task, None]", Grade::Changed),
        ] {
            assert!(grade(old, new) == want, "{new}");
        }
        assert!(grade("def get(url, **more)", "def get(url)") == Grade::Changed && grade("def get(url, *, a=1)", "def get(url, **more)") == Grade::Slight);
    }

    #[test]
    fn members_are_told_apart_and_remarks_are_none() {
        let shape = shape(&text("export interface Options {\n  url?: string; // deprecated: use `link`\n  retry: { // How often\n    times: number;\n  };\n  'a-b': \"x // y\";\n  on(a: string): void;\n  on(b: number): void;\n}\nimpl Options {\n  fn other();\n}"));
        assert_eq!(shape.members.keys().collect::<Vec<_>>(), ["a-b", "on", "retry", "url"]);
        assert_eq!((shape.members["on"].len(), shape.members["a-b"][0].as_str(), shape.members["retry"][0].as_str()), (2, "'a-b': \"x // y\"", "retry: { times: number; }"));
        assert_eq!(shape.outdated["url"], "deprecated: use `link`");
    }

    #[test]
    fn breaks_between_two_versions_come_from_the_changelog() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CHANGELOG.md"), "# Changes\n\n## 3.0.0\n- Removed too late\n\n## [2.0.0](https://example.com) (2026-01-01)\n### BREAKING CHANGES\n* `send` waits now\n### Features\n- Better\n- Renamed `a` to `b`\n\n## 1.0.0\n- Removed long ago\n").unwrap();
        let (_, found) = notes(dir.path(), "1.0.0", "2.1.0", &BTreeSet::from(["b"])).unwrap();
        assert_eq!(found, ["- 2.0.0: Renamed `a` to `b`", "- 2.0.0: `send` waits now"]);
    }
}
