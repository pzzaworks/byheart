//! Puts an answer of `byheart look` together, in as many characters as an agent
//! is shown at once. It knows nothing of the language that was read.

use std::collections::BTreeSet;

use crate::exports::{near, plain};
use crate::guides::Passage;
use crate::show::{Measure, SENTENCE, WHOLE as WORDS, sentences};

/// Agents put longer output in a file, and reading that costs them a step.
pub const MOST: usize = 27_000;
/// Left free for the line that says what is missing.
pub const TAIL: usize = 900;
/// What the types behind the asked names get, by how much they matter. The
/// rest of them are only named.
const USED: [usize; 4] = [12_000, 4_000, 4_000, 0];
/// A short answer gives every type behind it until it is this long.
const EASY: usize = 11_000;
pub const USED_LINES: usize = 60;
/// A declaration of so many characters may come with its whole comments.
const SHORT: usize = 3_000;
/// These comments may take so much from the types behind the asked names.
const WORDY: usize = 5_000;
/// What is longer and no list of options gives up its comments for them.
const LONG: usize = 700;
/// What the code of the asked names and the guides may add, as far as the
/// declarations leave room.
const MORE: usize = 11_000;
/// Lines of code that are given for one name.
pub const BODY: usize = 45;
/// Lines of one asked declaration, at first and when that is too much.
pub const LINES: [usize; 8] = [400, 110, 60, 40, 25, 15, 8, 3];

/// A declaration, as the reader of its language knows it.
pub trait Declared {
    fn name(&self) -> Option<&str>;
    /// What its doc comment says, in so many characters.
    fn about(&self, docs: usize) -> Option<String>;
    /// `told` is what was told of it already.
    fn lines(&self, measure: Measure, told: Option<&str>) -> Vec<String>;
    fn size(&self) -> usize;
    /// How to see what comes after so many lines.
    fn rest(&self, shown: usize) -> String;
}

/// A declaration that its reader has put in lines already.
#[derive(Default)]
pub struct Block {
    pub name: String,
    pub doc: String,
    pub lines: Vec<Line>,
    pub rest: String,
}

#[derive(Default, Clone)]
pub struct Line {
    pub text: String,
    /// Its doc comment, in Markdown.
    pub doc: String,
    /// What has to be said however short the answer is.
    pub note: Option<String>,
    /// What it declares, to be named when the line is left out.
    pub name: String,
}

impl Line {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }
}

impl Declared for Block {
    fn name(&self) -> Option<&str> {
        Some(&self.name)
    }

    fn about(&self, docs: usize) -> Option<String> {
        said(&self.doc, docs)
    }

    fn lines(&self, measure: Measure, _: Option<&str>) -> Vec<String> {
        let all = self.lines.len();
        let kept = if all > measure.lines.saturating_add(1) { measure.lines } else { all };
        let mut out: Vec<String> = Vec::new();
        for line in &self.lines[..kept] {
            let text = wide(&line.text, measure.wide);
            let notes: Vec<String> = said(&line.doc, measure.docs.min(WORDS / 2)).into_iter().chain(line.note.clone()).collect();
            out.push(if notes.is_empty() { text } else { format!("{text} // {}", notes.join("; ")) });
        }
        if kept < all {
            let names: Vec<&str> = self.lines[kept..].iter().map(|line| line.name.as_str()).filter(|name| !name.is_empty()).collect();
            out.push(if names.is_empty() { format!("  // ... {} more lines", all - kept) } else { wide(&format!("  // ... {} more: {}", names.len(), names.join(", ")), 1200) });
        }
        out
    }

    fn size(&self) -> usize {
        self.lines.len()
    }

    fn rest(&self, _: usize) -> String {
        self.rest.clone()
    }
}

pub fn wide(line: &str, most: usize) -> String {
    let count = line.chars().count();
    if count <= most + 40 { line.to_owned() } else { format!("{}... // {} more characters", line.chars().take(most).collect::<String>(), count - most) }
}

/// What a doc comment in Markdown says in so many characters, without its
/// examples, tables and headings. When it fails or panics counts too.
pub fn said(doc: &str, docs: usize) -> Option<String> {
    if docs == 0 || doc.is_empty() {
        return None;
    }
    let (mut parts, mut code, mut title): (Vec<String>, bool, String) = (vec![String::new()], false, String::new());
    for line in doc.lines().map(|line| line.trim().trim_start_matches("> ")) {
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            parts.push(String::new());
        } else if code || line.starts_with(['|', '<']) || line.starts_with("[!") || line.starts_with("![") || (line.starts_with('[') && line.contains("]: ")) {
            continue;
        } else if line.starts_with('#') {
            title = line.trim_matches(['#', ' ']).to_owned();
            parts.push(if ["Errors", "Panics", "Safety", "Cancel safety"].contains(&title.as_str()) { format!("{title}:") } else { String::new() });
        } else if line.is_empty() {
            parts.push(String::new());
        } else if let Some(last) = parts.last_mut().filter(|_| !matches!(title.as_str(), "Example" | "Examples" | "See also")) {
            // The first of a list, and those after it, are sentences of their own.
            let item = line.strip_prefix("* ").or(line.strip_prefix("- "));
            if item.is_some() && !last.is_empty() && !last.ends_with([':', '.', ';', ',']) {
                last.push(';');
            }
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(item.unwrap_or(line));
        }
    }
    let mut parts = parts.into_iter().filter(|part| !part.is_empty()).map(|part| linkless(&part));
    if docs <= SENTENCE {
        return sentences(&parts.next()?, 0);
    }
    let whole = parts.fold(String::new(), |all, part| if all.is_empty() { part } else if all.ends_with(['.', ':', '!', '?', ';']) { format!("{all} {part}") } else { format!("{all}. {part}") });
    sentences(&whole, docs)
}

/// `[Queue](crate::Queue)` and `[Queue]` are only `Queue`.
fn linkless(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        let (before, link) = rest.split_at(at);
        let end = link.find(']').filter(|end| *end > 1);
        let code = before.matches('`').count() % 2 == 1;
        let Some(end) = end.filter(|_| !code) else {
            out.push_str(before);
            out.push('[');
            rest = &link[1..];
            continue;
        };
        out.push_str(before);
        out.push_str(&link[1..end]);
        rest = &link[end + 1..];
        for (open, close) in [('(', ')'), ('[', ']')] {
            if rest.starts_with(open)
                && let Some(end) = rest.find(close)
            {
                rest = &rest[end + 1..];
                break;
            }
        }
    }
    out.push_str(rest);
    out.chars().filter(|c| !c.is_control()).collect()
}

/// One asked name, or one type that goes with them.
pub struct Piece<D> {
    pub name: String,
    pub head: String,
    pub parts: Vec<Part<D>>,
    pub asked: bool,
    /// How much a type behind the names matters, from 0 on.
    pub rank: usize,
    pub measure: Measure,
    /// Too much for this answer: only its name is told.
    pub named: bool,
}

pub struct Part<D> {
    /// Lines that stand before the declaration.
    pub before: Vec<String>,
    pub found: D,
}

impl<D: Declared> Piece<D> {
    pub fn text(&self) -> String {
        let mut out = self.head.clone();
        let mut said = None;
        for part in &self.parts {
            part.before.iter().for_each(|line| out.push_str(&format!("{line}\n")));
            // Overloads mostly repeat what the first one says.
            let about = part.found.about(self.measure.docs);
            if about != said && about.as_deref() != part.found.name() {
                about.iter().for_each(|about| out.push_str(&format!("// {about}\n")));
                said = about;
            }
            part.found.lines(self.measure, said.as_deref()).iter().for_each(|line| out.push_str(&format!("{line}\n")));
        }
        out
    }

    fn long(&self) -> usize {
        self.parts.iter().map(|part| part.found.lines(Measure { lines: usize::MAX, ..self.measure }, None).len()).max().unwrap_or_default()
    }
}

/// Whether a type is named like the options of something.
pub fn optional(name: &str) -> bool {
    ["Options", "Option", "Opts", "Params", "Config", "Configuration", "Settings", "Init", "Props", "Args", "Input"].iter().any(|end| name.ends_with(end))
}

/// Names like this one, or with this one in them.
pub fn close(names: &BTreeSet<String>, wanted: &str) -> Vec<String> {
    let low = wanted.to_lowercase();
    let mut out: Vec<String> = names.iter().filter(|name| name.to_lowercase() == low && plain(name)).cloned().collect();
    near(names, wanted).into_iter().for_each(|name| if !out.contains(&name) { out.push(name) });
    let mut holding: Vec<&String> = names.iter().filter(|name| plain(name) && low.len() > 2 && (name.to_lowercase().contains(&low) || (name.len() > 3 && low.contains(&name.to_lowercase())))).collect();
    holding.sort_by_key(|name| name.len().abs_diff(wanted.len()));
    holding.into_iter().for_each(|name| if !out.contains(name) { out.push(name.clone()) });
    out.truncate(8);
    out
}

/// Lets short declarations say all that their comments do, options before the
/// rest and the shortest first, in so many more characters.
fn enrich<D: Declared>(pieces: &mut [Piece<D>], texts: &mut [String], sizes: &mut [usize], most: usize) {
    let mut order: Vec<usize> = (0..pieces.len()).filter(|at| sizes[*at] <= SHORT && pieces[*at].measure.docs == SENTENCE).collect();
    order.sort_by_key(|at| (!optional(&pieces[*at].name), sizes[*at]));
    let mut spent = 0;
    for at in order {
        pieces[at].measure.docs = WORDS;
        let text = pieces[at].text();
        let more = text.chars().count().saturating_sub(sizes[at]);
        if spent + more > most {
            pieces[at].measure.docs = SENTENCE;
            continue;
        }
        spent += more;
        sizes[at] += more;
        texts[at] = text;
    }
}

/// Puts the pieces together in as many characters as an agent is shown at
/// once. What has to go goes in this order: the doc comments of long classes,
/// the types behind the asked names, the ends of long declarations. An asked name always stays.
pub fn fit<D: Declared>(head: &str, path: &str, mut pieces: Vec<Piece<D>>, passages: &[Passage], more: &[(&str, Vec<String>)], enough: &str) -> String {
    let size = |text: &str| text.chars().count();
    let guides = &if passages.is_empty() { String::new() } else { format!("\n## in its guides\n{}\n", passages.iter().map(|passage| passage.head.as_str()).collect::<Vec<_>>().join("\n")) };
    let mut texts: Vec<String> = pieces.iter().map(Piece::text).collect();
    // Types that are only named cost their names.
    let mut sizes: Vec<usize> = texts.iter().map(|text| size(text)).collect();
    let room = MOST - TAIL - size(head) - size(guides);
    let used = pieces.iter().position(|piece| !piece.asked).unwrap_or(pieces.len());
    let mut mute = false;
    // A long class says little of each method; a few options say what matters.
    let mut order: Vec<usize> = (0..used).collect();
    order.sort_by_key(|at| (optional(&pieces[*at].name), std::cmp::Reverse(sizes[*at])));
    for at in order {
        let all: usize = sizes[..used].iter().sum();
        let yields = !optional(&pieces[at].name) && sizes[at] > LONG;
        if all + if yields { WORDY } else { 0 } <= room {
            continue;
        }
        pieces[at].measure.docs = 0;
        mute = true;
        texts[at] = pieces[at].text();
        sizes[at] = size(&texts[at]);
    }
    let free = room.saturating_sub(sizes[..used].iter().sum());
    enrich(&mut pieces[..used], &mut texts, &mut sizes, free.min(WORDY));
    let mut spent = [0; USED.len()];
    let asked: usize = pieces.iter().zip(&sizes).filter(|(piece, _)| piece.asked).map(|(_, size)| size).sum();
    for (at, piece) in pieces.iter_mut().enumerate().filter(|(_, piece)| !piece.asked) {
        // Where the first ones were enough to read, the last ones stay away.
        let all: usize = spent.iter().sum();
        let before = if piece.rank >= 2 { all } else { spent[piece.rank] };
        let fits = before + sizes[at] <= USED[piece.rank] || asked + all + sizes[at] <= EASY;
        if (before > 0 || piece.rank == 3) && !fits {
            piece.named = true;
            texts[at] = String::new();
            sizes[at] = 0;
        }
        spent[piece.rank] += sizes[at];
    }
    let mut total: usize = sizes.iter().sum();
    // From the last type to the first: first what is said of it, then all of it.
    for bare in [false, true] {
        for at in (used..pieces.len()).rev() {
            if total <= room {
                break;
            }
            if pieces[at].named {
                continue;
            }
            pieces[at].measure.docs = 0;
            pieces[at].named = bare;
            mute |= !bare;
            texts[at] = if bare { String::new() } else { pieces[at].text() };
            total = total - sizes[at] + size(&texts[at]);
            sizes[at] = size(&texts[at]);
        }
    }
    // What is longer than the first measure is cut from the start.
    let mut cut: BTreeSet<usize> = (0..used).filter(|at| pieces[*at].long() > pieces[*at].measure.lines + 1).collect();
    for step in LINES.iter().skip(1) {
        let mut order: Vec<usize> = (0..used).collect();
        order.sort_by_key(|at| std::cmp::Reverse(sizes[*at]));
        for at in order {
            if total <= room {
                break;
            }
            if pieces[at].long() > *step + 1 {
                pieces[at].measure.lines = *step;
                pieces[at].measure.wide = if *step < 40 { 300 } else { 600 };
                texts[at] = pieces[at].text();
                total = total - sizes[at] + size(&texts[at]);
                sizes[at] = size(&texts[at]);
                cut.insert(at);
            }
        }
    }
    // With room to spare, more of them do.
    enrich(&mut pieces[..used], &mut texts, &mut sizes, room.saturating_sub(total));
    let mut out = head.to_owned();
    let mut over: Vec<&str> = Vec::new();
    for (at, text) in texts.iter().enumerate().take(used) {
        let used = size(&out) + size(guides);
        if used + size(text) <= MOST - TAIL {
            out.push_str(text);
        } else {
            over.push(&pieces[at].name);
        }
    }
    texts[used..].iter().filter(|text| !text.is_empty()).for_each(|text| out.push_str(text));
    // The first few say where to go on; a long list would only be noise.
    let names = |list: &[&str]| -> String {
        let (mut out, mut length): (Vec<&str>, usize) = (Vec::new(), 0);
        for name in list {
            length += name.len() + 2;
            if length > 160 {
                break;
            }
            out.push(*name);
        }
        let more = list.len() - out.len();
        out.join(" ") + &if more > 0 { format!(" (and {more} more)") } else { String::new() }
    };
    let mut rest: Vec<&str> = Vec::new();
    let mut behind: Vec<&Piece<D>> = pieces.iter().filter(|piece| piece.named && piece.rank < 3).collect();
    behind.sort_by_key(|piece| !(piece.rank == 0 || optional(&piece.name)));
    behind.iter().map(|piece| piece.name.as_str()).for_each(|name| if !rest.contains(&name) { rest.push(name) });
    let mut left: Vec<String> = Vec::new();
    if !over.is_empty() {
        left.push(format!("the names that did not fit: byheart look {path} {}", names(&over)));
    }
    if !cut.is_empty() {
        let long: Vec<&str> = cut.iter().map(|at| pieces[*at].name.as_str()).collect();
        let only = &pieces[*cut.first().expect("not empty")];
        // Asked for alone, it would be cut again.
        match only.parts.iter().max_by_key(|part| part.found.size()).filter(|_| used == 1) {
            Some(part) => left.push(format!("the end of {}: {}", only.name, part.found.rest(only.measure.lines))),
            None => left.push(format!("the ends of long declarations: byheart look {path} {}", names(&long[..1]))),
        }
    }
    if !rest.is_empty() {
        left.push(format!("more types: byheart look {path} {}", names(&rest)));
    }
    if mute {
        left.push("some doc comments".into());
    }
    // What the declarations left free goes to how it works: the code first, but
    // no more than half of it, then the guides.
    let mut spare = (MOST - TAIL).saturating_sub(size(&out) + size(guides)).min(MORE);
    for (title, texts) in more {
        let half = spare / 2;
        let mut code = String::new();
        for body in texts {
            if size(&code) + size(body) <= half {
                code.push_str(body);
            }
        }
        if !code.is_empty() {
            spare = spare.saturating_sub(size(&code) + 20);
            out.push_str(&format!("\n## {title}\n{code}"));
        }
    }
    if !passages.is_empty() {
        out.push_str("\n## in its guides\n");
        for passage in passages {
            out.push_str(&format!("{}\n", passage.head));
            let long = size(&passage.text) + 2;
            if !passage.text.is_empty() && long <= spare {
                spare -= long;
                out.push_str(&format!("{}\n\n", passage.text));
            }
        }
    }
    if !left.is_empty() {
        out.push_str(&format!("\n// Left out: {}\n", left.join("; ")));
    }
    out.push_str(enough);
    out
}
