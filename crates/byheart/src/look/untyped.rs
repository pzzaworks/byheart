//! The answer for an npm package that has no types: what its code says.

use std::path::Path;
use std::process::ExitCode;

use super::Installed;
use super::source::{Exports, Said, Sort, Source, Thing};
use crate::answer::MOST;
use crate::fetch::retold;
use crate::search::{self, Entry, Told};
use crate::show::{SENTENCE, note};

/// So many exports are listed with what they take.
const LISTED: usize = 80;
/// So many lines tell what one name is.
const LINES: usize = 80;
/// So deep are members gone into for a search.
const DEEP: usize = 2;
const READ: &str = "Read from the code, not from types: it shows what a function takes and its defaults, and only its comments say of what type that is.\n";

impl Installed {
    /// Says that there are no types, and what the code has instead.
    pub fn untyped(&mut self, head: &str, sub: &str, names: &[String]) -> ExitCode {
        let name = self.name.clone();
        let mut out = format!("{head}{name} ships no types, and @types/{} is not installed.\n", name.trim_start_matches('@').replace('/', "__"));
        let Some(script) = self.script(sub) else {
            println!("{out}Its code was not found either.");
            return ExitCode::FAILURE;
        };
        out.push_str(&format!("Its code begins in {}\n", self.shown(&script)));
        let path = if sub.is_empty() { name } else { format!("{name}/{sub}") };
        let source = Source::new(&self.dir);
        let mut missed = names.len();
        let mut told = String::new();
        for want in names {
            let (text, found) = self.said(&source, &script, want, &path);
            told.push_str(&text);
            missed -= usize::from(found);
        }
        if names.is_empty() {
            told = listed(&source.exports(&script), &path);
        }
        if told.contains("  from '") || names.is_empty() && !told.is_empty() {
            out.push_str(READ);
        }
        out.push_str(&told);
        // Without types, what works here already says the most.
        let used = self.usage().shown(&names.iter().filter(|name| !search::worded(name)).cloned().collect::<Vec<_>>()).concat();
        if !used.is_empty() {
            out.push_str(&format!("\n## how this project uses it\n{used}"));
        }
        let out = if out.chars().count() > MOST { format!("{}\n// Left out: the rest. Ask for fewer names\n", out.chars().take(MOST).collect::<String>()) } else { out };
        print!("{}", retold(out, self.copy.as_ref(), &self.name));
        if names.is_empty() || missed < names.len() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    /// What there is to say about one asked name, and whether it was found.
    fn said(&mut self, source: &Source, script: &Path, want: &str, path: &str) -> (String, bool) {
        if let Some(thing) = source.find(script, want, path) {
            if let Some(other) = thing.outside() {
                return (format!("## {want}  from '{path}': it is handed on from another package: byheart look {other}\n"), true);
            }
            let itself = if want.contains('.') || source.exports(script).known.contains_key(want) { String::new() } else { format!(": what `require('{path}')` itself gives, not a name in it") };
            let Said { path: file, line, about, lines } = thing.said(want.rsplit('.').next().unwrap_or(want));
            let mut out = format!("## {want}  from '{path}'{itself}\n{}:{line}\n", self.shown(&file));
            out.extend(about.map(|about| format!("// {about}\n")));
            lines.iter().take(LINES).for_each(|line| out.push_str(&format!("{line}\n")));
            if lines.len() > LINES {
                out.push_str(&format!("// ... {} more lines. Ask for a member by name: {want}.<name>\n", lines.len() - LINES));
            }
            return (out, true);
        }
        if search::worded(want) {
            return self.fitting(source, script, want, path);
        }
        let (owner, last) = want.rsplit_once('.').map_or((None, want), |(owner, last)| (owner.rsplit('.').next(), last));
        match self.defined(std::slice::from_ref(&script.to_path_buf()), owner, last) {
            Some((path, line)) => (format!("## {want}  code: {}:{line}\n", self.shown(&path)), true),
            None => (format!("## {want}: no line there defines it\n"), false),
        }
    }

    /// What does what some words say.
    fn fitting(&self, source: &Source, script: &Path, asked: &str, path: &str) -> (String, bool) {
        let mut all: Vec<(String, Thing)> = Vec::new();
        for (name, thing) in source.exports(script).known {
            let name = if name.is_empty() { "default".to_owned() } else { name };
            behind(name, thing, DEEP, &mut all);
        }
        let entries: Vec<Entry> = all.iter().map(|(name, thing)| {
            let doc = thing.doc();
            Entry { name: name.clone(), takes: thing.takes(), aside: doc.contains("@deprecated"), doc: doc.replace(['*', '/', '@'], " ") }
        }).collect();
        let fits = search::best(&entries, asked, |at| Some(entries[at].name.clone()));
        let told: Vec<Told> = fits.into_iter().map(|fit| {
            let thing = &all[fit.at].1;
            let said = thing.said(&fit.name);
            Told { from: format!("from '{path}'"), place: format!("{}:{}", self.shown(&said.path), said.line), line: thing.line(fit.name.rsplit('.').next().unwrap_or(&fit.name)), doc: note(&thing.doc(), SENTENCE), notes: Vec::new(), name: fit.name, also: fit.also }
        }).collect();
        (search::told(asked, &told, path), !told.is_empty())
    }
}

/// Something and what stands behind it.
fn behind(name: String, thing: Thing, deep: usize, out: &mut Vec<(String, Thing)>) {
    if deep > 0 {
        for (inner, member) in thing.inside().into_iter().filter(|(inner, _)| !inner.starts_with('_')) {
            behind(format!("{name}.{inner}"), member, deep - 1, out);
        }
    }
    out.push((name, thing));
}

/// The exports of a module with what they take.
fn listed(exports: &Exports, path: &str) -> String {
    if exports.known.is_empty() {
        return String::new();
    }
    let mut out = format!("\n{path} ({})\n", exports.known.len() + exports.missed.len());
    for (name, thing) in exports.known.iter().take(LISTED) {
        let own = path.rsplit('/').next().unwrap_or(path);
        let line = match (thing.outside(), name.as_str()) {
            (Some(other), _) => format!("{name} // handed on from another package: byheart look {other}"),
            (_, "") => format!("{} // the module itself", thing.line(own)),
            _ if thing.sort == Sort::Module => format!("{name} // a module"),
            _ => thing.line(name),
        };
        let doc = note(&thing.doc(), SENTENCE).map(|doc| format!(" // {doc}")).unwrap_or_default();
        out.push_str(&format!("  {line}{doc}\n"));
    }
    let more: Vec<&str> = exports.known.keys().skip(LISTED).map(String::as_str).collect();
    if !more.is_empty() {
        out.push_str(&format!("  ... {} more: {}\n", more.len(), more.join(", ")));
    }
    if !exports.missed.is_empty() {
        out.push_str(&format!("  exported, too, but the code does not say plainly what they are: {}\n", exports.missed.iter().map(String::as_str).collect::<Vec<_>>().join(", ")));
    }
    if !exports.all.is_empty() {
        out.push_str(&format!("  and all of {}\n", exports.all.iter().map(String::as_str).collect::<Vec<_>>().join(", ")));
    }
    out + &format!("What one of them reads from its options, and its comments: byheart look {path} <names>\n")
}
