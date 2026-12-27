//! Finds declarations by what they do, for someone who does not know their
//! names. It compares words, and knows nothing of the language that was read.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::answer::optional;

/// So many declarations answer one task.
const MOST: usize = 6;
/// So many names are added to the answer for a name that is not there.
const HINTS: usize = 4;
/// Things of one name, such as a method that six types have, are given so often.
const SAME: usize = 2;
/// What a word for an option counts more for the members of such a type.
const OPTION: f64 = 1.3;
/// Of what fits, only what comes near the best is given.
const NEAR: f64 = 0.4;
/// How much of the asked words a hint has to cover.
const COVERED: f64 = 0.75;
/// Twins, such as the same method of a blocking and of an async client, are
/// named behind the first one.
const TWINS: usize = 3;

/// What a word counts by where it stands.
const NAME: f64 = 3.0;
const OWNER: f64 = 1.1;
const TAKES: f64 = 1.2;
const FIRST: f64 = 1.4;
const LATER: f64 = 0.7;
/// What another word for the same counts, and one that only begins alike.
const LIKE: f64 = 0.5;
const BEGINS: f64 = 0.7;

/// Something that a package has for others, with the words that tell what it does.
#[derive(Default)]
pub struct Entry {
    /// What it is asked for by: `Queue.add`, `sync::Semaphore`.
    pub name: String,
    /// The names of its parameters and options.
    pub takes: Vec<String>,
    pub doc: String,
    /// Deprecated, or only there for the package itself: others come first.
    pub aside: bool,
}

/// One declaration that fits, as it is told.
#[derive(Default)]
pub struct Told {
    pub name: String,
    /// How to import it.
    pub from: String,
    pub place: String,
    /// Its signature on one line.
    pub line: String,
    pub doc: Option<String>,
    /// What has to be known before it is used.
    pub notes: Vec<String>,
    pub also: Vec<String>,
}

/// An entry that fits by the name that it is asked for by, and the names of
/// those that say the same of another type.
#[derive(Debug)]
pub struct Fit {
    pub at: usize,
    pub name: String,
    pub also: Vec<String>,
}

/// Words that APIs use for the same thing.
const LIKES: &[&[&str]] = &[
    &["retry", "attempt", "backoff", "reattempt"],
    &["timeout", "deadline"],
    &["expire", "expiration", "expiry", "ttl", "lifetime", "age"],
    &["delete", "remove", "drop", "destroy", "erase", "unlink"],
    &["clear", "empty", "flush", "purge", "clean", "reset"],
    &["create", "make", "new", "build", "construct"],
    &["add", "insert", "append", "push", "put"],
    &["get", "fetch", "read", "retrieve", "load"],
    &["find", "search", "lookup", "query", "select", "match"],
    &["send", "post", "publish", "emit", "dispatch"],
    &["enqueue", "queue", "schedule"],
    &["close", "shutdown", "stop", "quit", "disconnect", "end", "terminate"],
    &["start", "begin", "launch", "spawn", "run", "execute"],
    &["limit", "max", "maximum", "cap", "most", "semaphore"],
    &["throttle", "rate"],
    &["concurrent", "concurrency", "parallel", "simultaneous"],
    &["wait", "sleep", "delay", "pause"],
    &["later", "delay", "defer"],
    &["cancel", "abort", "interrupt", "kill"],
    &["cron", "repeat", "recurring", "interval", "periodic"],
    &["log", "trace", "debug"],
    &["parse", "decode", "deserialize"],
    &["serialize", "encode", "stringify", "dump"],
    &["error", "exception", "fail", "failure"],
    &["throw", "raise", "panic"],
    &["auth", "authorization", "authentication", "credentials", "login", "bearer"],
    &["url", "uri", "link", "href", "address"],
    &["dir", "directory", "folder"],
    &["validate", "check", "verify", "ensure", "assert"],
    &["callback", "handler", "listener", "hook"],
    &["subscribe", "listen", "on"],
    &["list", "enumerate", "all"],
    &["merge", "combine", "join", "concat"],
    &["split", "chunk", "divide"],
    &["env", "environment"],
    &["temp", "temporary", "tmp"],
    &["config", "configuration", "settings"],
    &["default", "fallback"],
    &["optional", "nullable", "partial"],
    &["required", "mandatory", "must"],
    &["string", "text", "str"],
    &["number", "int", "integer", "float"],
    &["dict", "dictionary", "map", "object"],
    &["ignore", "skip", "exclude"],
    &["sort", "order"],
    &["tls", "ssl", "https", "certificate"],
    &["lock", "mutex"],
    &["hash", "digest", "checksum"],
    &["compress", "gzip", "deflate"],
    &["convert", "transform", "turn", "into"],
    &["change", "update", "set", "modify", "edit"],
    &["replace", "substitute", "swap"],
    &["display", "show", "render", "print"],
    &["symlink", "link", "symbolic"],
    &["flag", "option", "switch"],
    &["argument", "arg", "parameter", "param"],
    &["count", "length", "size"],
    &["regex", "pattern", "regexp"],
    &["ask", "prompt", "confirm"],
    &["copy", "clone", "duplicate"],
    &["field", "column", "property", "attribute"],
    &["finish", "complete", "done"],
];

/// Words that say nothing of what is meant.
const EMPTY: &[&str] = &["a", "an", "the", "to", "of", "in", "on", "for", "with", "from", "by", "at", "as", "and", "or", "is", "are", "be", "been", "it", "its", "this", "that", "these", "those", "there", "how", "do", "does", "can", "could", "should", "i", "my", "me", "we", "you", "your", "when", "what", "which", "where", "who", "if", "so", "then", "than", "want", "need", "use", "using", "used", "way", "some", "any", "one", "other", "another", "not", "no", "via", "per"];
/// Words for a declaration itself, and for what one does with all of them. They
/// help, but nothing has to have them.
const KINDS: &[&str] = &["set", "change", "give", "allow", "setting", "option", "parameter", "function", "method", "class", "type", "value", "api", "helper", "thing", "certain", "given"];

/// Those that ask for an option.
const OPTIONS: &[&str] = &["setting", "option", "parameter", "config"];

/// The words of a name in small letters: `HTTPAdapter`, `iter_bytes`.
fn words(name: &str) -> Vec<String> {
    let letters: Vec<char> = name.chars().collect();
    let mut out: Vec<String> = vec![String::new()];
    for (at, c) in letters.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        let before = at.checked_sub(1).map(|at| letters[at]);
        let starts = c.is_uppercase() && (before.is_some_and(|before| before.is_lowercase() || before.is_ascii_digit()) || before.is_some_and(char::is_uppercase) && letters.get(at + 1).is_some_and(|next| next.is_lowercase()));
        if starts {
            out.push(String::new());
        }
        out.last_mut().expect("never empty").extend(c.to_lowercase());
    }
    out.retain(|word| !word.is_empty());
    out
}

/// What a word has in common with its other forms: `retries` and `retrying`
/// are `retry`. Both sides of a comparison go through this.
fn stem(word: &str) -> String {
    let long = |rest: &str| rest.chars().count() >= 3 && rest.contains(['a', 'e', 'i', 'o', 'u', 'y']);
    let cut = |end: &str| word.strip_suffix(end).filter(|rest| long(rest));
    if !word.is_ascii() || word.len() < 4 {
        return word.to_owned();
    }
    let bare = if let Some(rest) = word.strip_suffix("ies").or_else(|| word.strip_suffix("ied")) {
        format!("{rest}y")
    } else if let Some(rest) = cut("ing").or_else(|| cut("ed")) {
        // `stopped` and `running`, but `pulled`.
        let twice = rest.as_bytes().windows(2).last().is_some_and(|pair| pair[0] == pair[1] && !matches!(pair[0], b'l' | b's' | b'z'));
        rest[..rest.len() - usize::from(twice)].to_owned()
    } else if let Some(rest) = ["sses", "shes", "ches", "xes"].iter().find_map(|end| word.ends_with(end).then(|| &word[..word.len() - 2])) {
        rest.to_owned()
    } else if let Some(rest) = cut("s").filter(|_| !word.ends_with("ss") && !word.ends_with("us") && !word.ends_with("is")) {
        rest.to_owned()
    } else if let Some(rest) = cut("ly") {
        rest.to_owned()
    } else {
        word.to_owned()
    };
    let bare = if bare.len() > 5 && (bare.ends_with("tion") || bare.ends_with("sion")) { bare[..bare.len() - 3].to_owned() } else { bare };
    match bare.strip_suffix('e').filter(|rest| rest.len() >= 3) {
        Some(rest) => rest.to_owned(),
        None => bare,
    }
}

static GROUPS: LazyLock<HashMap<String, Vec<usize>>> = LazyLock::new(|| {
    let mut out: HashMap<String, Vec<usize>> = HashMap::new();
    LIKES.iter().enumerate().for_each(|(at, group)| group.iter().for_each(|word| out.entry(stem(word)).or_default().push(at)));
    out
});

/// Whether these are words for a task, and no name of anything.
pub fn worded(asked: &str) -> bool {
    let asked = asked.trim();
    let import = asked.starts_with("from ") && asked.contains(" import ") || asked.starts_with("import ") || asked.starts_with("use ") && asked.contains("::");
    !import && asked.contains(char::is_whitespace) && asked.chars().all(|c| c.is_alphanumeric() || c.is_whitespace() || "-_'.,?!/:".contains(c))
}

/// What is asked for, each once: names, which a comma parts, as `plain` writes
/// them, and tasks as they stand.
pub fn asked(wanted: &[String], plain: impl Fn(&str) -> String) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for want in wanted {
        let task = worded(want) && want.split(',').any(worded);
        let names: Vec<String> = if task { vec![want.trim().to_owned()] } else { want.split(',').map(&plain).collect() };
        names.into_iter().filter(|name| !name.is_empty()).for_each(|name| if !out.contains(&name) { out.push(name) });
    }
    out
}

/// The entries with their words as numbers, each word once.
struct Index<'a> {
    known: HashMap<String, usize>,
    entries: &'a [Entry],
    parts: Vec<Parts>,
}

struct Parts {
    name: Vec<usize>,
    owner: Vec<usize>,
    takes: Vec<usize>,
    first: Vec<usize>,
    later: Vec<usize>,
}

impl<'a> Index<'a> {
    fn of(entries: &'a [Entry]) -> Self {
        let mut known: HashMap<String, usize> = HashMap::new();
        // Most words of a package stand in it many times.
        let mut stems: HashMap<String, usize> = HashMap::new();
        let mut number = |text: &str| -> Vec<usize> {
            let numbers = words(text).into_iter().map(|word| {
                if let Some(at) = stems.get(&word) {
                    return *at;
                }
                let next = known.len();
                let at = *known.entry(stem(&word)).or_insert(next);
                stems.insert(word, at);
                at
            });
            numbers.collect()
        };
        let parts = entries.iter().map(|entry| {
            let (owner, name) = split(&entry.name);
            let end = entry.doc.find(". ").or_else(|| entry.doc.find("\n\n")).unwrap_or(entry.doc.len());
            Parts { name: number(name), owner: number(owner), takes: number(&entry.takes.join(" ")), first: number(&entry.doc[..end]), later: number(&entry.doc[end..]) }
        });
        let parts = parts.collect();
        Self { known, entries, parts }
    }

    /// The words of a task, each with what else it may be called.
    fn terms(&self, asked: &str) -> Vec<Term> {
        let mut asked: Vec<String> = words(asked);
        // `time out` is written as one word in an API.
        let mut at = 0;
        while at + 1 < asked.len() {
            let both = format!("{}{}", asked[at], asked[at + 1]);
            if both.len() > 5 && (GROUPS.contains_key(&stem(&both)) || self.known.contains_key(&stem(&both))) {
                asked[at] = both;
                asked.remove(at + 1);
            }
            at += 1;
        }
        let mut seen = HashSet::new();
        asked.retain(|word| seen.insert(word.clone()));
        let spare: Vec<String> = asked.iter().filter(|word| !EMPTY.contains(&word.as_str())).cloned().collect();
        // Of a question that has only such words, they are all there is.
        let asked = if spare.is_empty() { asked } else { spare };
        let mut out: Vec<Term> = asked.iter().map(|word| self.term(word)).collect();
        // Of `later` and `delay`, a name with the second has not both.
        for at in 0..out.len() {
            let exact: Vec<usize> = out.iter().enumerate().filter(|(other, _)| *other != at).flat_map(|(_, term)| term.fits.iter().filter(|(_, weight)| **weight == 1.0).map(|(word, _)| *word)).collect();
            out[at].fits.retain(|word, weight| *weight != LIKE || !exact.contains(word));
        }
        out
    }

    fn term(&self, asked: &str) -> Term {
        let one = asked.trim_end_matches('s');
        let (kind, option) = (KINDS.contains(&asked) || KINDS.contains(&one), OPTIONS.contains(&one));
        let word = &*stem(asked);
        let none = Vec::new();
        let groups = GROUPS.get(word).unwrap_or(&none);
        let mut fits: HashMap<usize, f64> = HashMap::new();
        for (other, at) in &self.known {
            let begins = || word.len() > 3 && other.len() > 3 && (other.starts_with(word) || word.starts_with(other.as_str())) && word.len().abs_diff(other.len()) < 6;
            let like = || GROUPS.get(other).is_some_and(|own| own.iter().any(|group| groups.contains(group)));
            let weight = if other == word { 1.0 } else if begins() { BEGINS } else if like() { LIKE } else { continue };
            fits.insert(*at, weight);
        }
        // What stands everywhere tells nothing apart.
        let with: f64 = self.parts.iter().map(|parts| parts.all().filter_map(|at| fits.get(at)).fold(0.0, |most: f64, weight| most.max(*weight))).sum();
        let rare = (1.0 + self.parts.len() as f64 / (1.0 + with)).ln();
        Term { fits, weight: rare * if kind { 0.25 } else { 1.0 }, kind, option }
    }

    /// How well an entry fits, and how much of what was asked it covers.
    fn score(&self, at: usize, terms: &[Term]) -> (f64, f64) {
        let parts = &self.parts[at];
        let (mut score, mut covered, mut all) = (0.0, 0.0, 0.0);
        let mut named: HashSet<usize> = HashSet::new();
        for term in terms {
            let best = |list: &[usize]| list.iter().filter_map(|at| term.fits.get(at)).fold(0.0, |most: f64, weight| most.max(*weight));
            named.extend(parts.name.iter().filter(|at| term.fits.contains_key(at)));
            let fields = [best(&parts.name) * NAME, best(&parts.owner) * OWNER, best(&parts.takes) * TAKES, best(&parts.first) * FIRST, best(&parts.later) * LATER];
            let most = fields.iter().copied().fold(0.0, f64::max);
            // Where the name and the comment both say it, it is meant.
            score += term.weight * (most + 0.35 * (fields.iter().sum::<f64>() - most));
            if !term.kind {
                all += term.weight;
                // Another word for it is still an answer.
                covered += term.weight * [&parts.name, &parts.owner, &parts.takes, &parts.first, &parts.later].iter().map(|list| best(list)).filter(|weight| *weight > 0.0).map(|weight| weight.max(0.8)).fold(0.0, f64::max);
            }
        }
        let covered = if all > 0.0 { covered / all } else { 1.0 };
        // Of two names with the word, the one with less besides it is closer.
        let whole = if parts.name.is_empty() { 0.0 } else { named.len().min(parts.name.len()) as f64 / parts.name.len() as f64 };
        let aside = if self.entries[at].aside { 0.4 } else { 1.0 };
        let meant = if terms.iter().any(|term| term.option) && optional(split(split(&self.entries[at].name).0).1) { OPTION } else { 1.0 };
        (score * (0.35 + 0.65 * covered) * (0.8 + 0.2 * whole) * aside * meant, covered)
    }

    /// What fits a task, the best first.
    fn ranked(&self, asked: &str) -> Vec<(usize, f64, f64)> {
        let terms = self.terms(asked);
        let mut out: Vec<(usize, f64, f64)> = (0..self.parts.len()).map(|at| (at, self.score(at, &terms))).filter(|(_, (score, _))| *score > 0.0).map(|(at, (score, covered))| (at, score, covered)).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| self.entries[a.0].name.len().cmp(&self.entries[b.0].name.len())).then_with(|| self.entries[a.0].name.cmp(&self.entries[b.0].name)));
        out
    }
}

impl Parts {
    fn all(&self) -> impl Iterator<Item = &usize> {
        [&self.name, &self.owner, &self.takes, &self.first, &self.later].into_iter().flatten()
    }
}

struct Term {
    /// The words that stand for it, with what each counts.
    fits: HashMap<usize, f64>,
    weight: f64,
    kind: bool,
    option: bool,
}

/// The type or module that a name stands behind, and the name.
fn split(name: &str) -> (&str, &str) {
    let dot = name.rfind('.').map(|at| (at, at + 1));
    let colons = name.rfind("::").map(|at| (at, at + 2));
    dot.max(colons).map_or(("", name), |(end, start)| (&name[..end], &name[start..]))
}

/// The entries that fit a task best. `called` says what one of them is asked for
/// by, or that code cannot use it. Only those that would be given are asked
/// about, since it may take a while to find out.
pub fn best(entries: &[Entry], asked: &str, mut called: impl FnMut(usize) -> Option<String>) -> Vec<Fit> {
    let index = Index::of(entries);
    let mut out: Vec<Fit> = Vec::new();
    let mut most = None;
    for (at, score, _) in index.ranked(asked) {
        if score < NEAR * *most.get_or_insert(score) && !out.is_empty() {
            break;
        }
        let entry = &entries[at];
        let same = |fit: &&mut Fit| split(&entries[fit.at].name).1 == split(&entry.name).1 && entries[fit.at].doc == entry.doc;
        if let Some(known) = out.iter_mut().find(same) {
            if known.also.len() < TWINS {
                known.also.extend(called(at).filter(|name| *name != known.name && !known.also.contains(name)));
            }
        } else if out.len() == MOST {
            break;
        } else if out.iter().filter(|fit| split(&fit.name).1 == split(&entry.name).1).count() == SAME {
            continue;
        } else if let Some(name) = called(at).filter(|name| !out.iter().any(|fit| fit.name == *name)) {
            out.push(Fit { at, name, also: Vec::new() });
        }
    }
    out
}

/// A line for a name that is not there: what does what the name says.
pub fn hint(entries: &[Entry], asked: &str, mut called: impl FnMut(usize) -> Option<String>) -> Option<String> {
    let index = Index::of(entries);
    let mut out: Vec<String> = Vec::new();
    let mut most = None;
    let (owner, last) = split(asked);
    let owner: HashSet<String> = words(owner).iter().map(|word| stem(word)).collect();
    let mut ranked = index.ranked(last);
    // What the same type has is most likely what was meant.
    for (at, score, _) in &mut ranked {
        let same = words(split(&entries[*at].name).0).iter().map(|word| stem(word)).filter(|word| owner.contains(word)).collect::<HashSet<_>>().len();
        *score *= 1.0 + same as f64 / owner.len().max(1) as f64;
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (at, score, covered) in ranked {
        if out.len() == HINTS || score < 0.6 * *most.get_or_insert(score) {
            break;
        }
        if covered >= COVERED && !out.iter().any(|known| split(known).1 == split(&entries[at].name).1) {
            out.extend(called(at));
        }
    }
    (!out.is_empty()).then(|| format!("// by what it does: {}", out.join(", ")))
}

/// So much of a line, with a mark where it was cut.
pub fn cut(line: &str, most: usize) -> String {
    if line.chars().count() <= most { line.to_owned() } else { format!("{}...", line.chars().take(most).collect::<String>().trim_end()) }
}

/// The answer to a task: what fits it, and how to ask for all of one.
pub fn told(asked: &str, fits: &[Told], package: &str) -> String {
    let asked = asked.trim();
    let Some(first) = fits.first() else { return format!("\n## {asked}: nothing here says that it does this. Other words may find it, and without any the names are listed: byheart look {package}\n") };
    let mut out = format!("\n## {asked}: what fits best, by names and doc comments\n");
    for fit in fits {
        out.push_str(&format!("{}  {}  {}\n", fit.name, fit.from, fit.place));
        fit.notes.iter().for_each(|note| out.push_str(&format!("  {note}\n")));
        let doc = fit.doc.as_ref().map(|doc| format!(" // {doc}")).unwrap_or_default();
        out.push_str(&format!("  {}{doc}\n", fit.line));
        if !fit.also.is_empty() {
            out.push_str(&format!("  // the same: {}\n", fit.also.join(", ")));
        }
    }
    out + &format!("All about one of them, with its options and types: byheart look {package} {}\n", first.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, takes: &[&str], doc: &str) -> Entry {
        Entry { name: name.into(), takes: takes.iter().map(|name| (*name).to_owned()).collect(), doc: doc.into(), aside: false }
    }

    #[test]
    fn a_name_falls_into_its_words() {
        assert_eq!(words("HTTPAdapter"), ["http", "adapter"]);
        assert_eq!(words("iter_bytes toJSON base64Url v2"), ["iter", "bytes", "to", "json", "base64", "url", "v2"]);
        assert_eq!(words(""), Vec::<String>::new());
    }

    #[test]
    fn forms_of_a_word_share_a_stem() {
        for same in [&["retry", "retries", "retrying", "retried"][..], &["stop", "stopped", "stopping", "stops"], &["cache", "cached", "caching", "caches"], &["validate", "validation", "validates"], &["match", "matches", "matching"], &["connect", "connection", "connections"], &["process", "processes", "processed"]] {
            assert!(same.iter().all(|word| stem(word) == stem(same[0])), "{:?}", same.iter().map(|word| stem(word)).collect::<Vec<_>>());
        }
        for apart in [("user", "use"), ("status", "state"), ("sing", "s"), ("red", "r")] {
            assert_ne!(stem(apart.0), stem(apart.1));
        }
    }

    #[test]
    fn only_words_are_a_task() {
        for task in ["retry setting", " time out a request ", "what's the version?"] {
            assert!(worded(task), "{task}");
        }
        for name in ["Queue.add", " Worker", "Map<string, number>", "impl<T> Box<T>", "mpsc::channel", "from httpx import Client", "use tokio::sync::Mutex", ""] {
            assert!(!worded(name), "{name}");
        }
        let all = asked(&["Queue.add, Worker,Queue.add".into(), "wait, then retry".into(), "Job".into()], |name| name.trim().to_owned());
        assert_eq!(all, ["Queue.add", "Worker", "wait, then retry", "Job"]);
    }

    #[test]
    fn what_fits_comes_first_and_twins_stand_together() {
        let mut entries = vec![
            entry("Client.timeout", &[], "How long a request may take."),
            entry("blocking.Client.timeout", &[], "How long a request may take."),
            entry("Client.get", &["url", "timeout"], "Sends a GET request."),
            entry("Job.attempts", &[], "The total number of tries until it completes."),
            entry("Job.backoff", &[], "How long it waits before the next try."),
            entry("Version", &[], "The version."),
            entry("Client.oldTimeout", &[], "How long a request may take, before 2.0."),
        ];
        entries[6].aside = true;
        let all = |at: usize| Some(entries[at].name.clone());
        let names = |asked: &str| best(&entries, asked, all).into_iter().map(|fit| fit.name).collect::<Vec<_>>();
        assert_eq!(names("time out a request")[..2], ["Client.timeout", "Client.get"]);
        assert_eq!(best(&entries, "time out a request", all)[0].also, ["blocking.Client.timeout"]);
        assert_eq!(names("retry setting"), ["Job.backoff", "Job.attempts"]);
        assert_eq!(names("paint the wall"), Vec::<String>::new());
        assert_eq!(best(&entries, "retry setting", |at| all(at).filter(|_| at != 3)).len(), 1, "what nobody can use is left out");
        assert_eq!(hint(&entries, "Job.retries", all).as_deref(), Some("// by what it does: Job.backoff, Job.attempts"));
        assert_eq!(hint(&entries, "Client.expires", all), None);
        assert_eq!(hint(&entries, "Client.deadline", all).as_deref(), Some("// by what it does: Client.timeout"));
        assert_eq!(hint(&entries, "paintRetries", all), None, "half of a name is no hint");
        assert_eq!(hint(&entries, "requestTimeout", all).as_deref(), Some("// by what it does: Client.timeout"));
    }
}
