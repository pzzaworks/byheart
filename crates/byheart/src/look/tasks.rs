//! What an npm package declares, as it is searched by what it does.

use std::collections::HashSet;
use std::ops::Range;

use super::{Installed, space_of};
use crate::declare::{Code, Kind, Sort};
use crate::library::{Found, Library, Place, Role, Space};
use crate::search::{self, Entry, Told};
use crate::show::{Measure, SENTENCE, about, lines};

/// So deep are namespaces and the bases of a type followed.
const DEEP: usize = 3;
/// The characters of a declaration that are given on its line.
const WIDE: usize = 260;

/// A declaration that can be found, with the import path that has it.
struct Known {
    found: Found,
    path: String,
}

/// Everything that code can name in a package.
#[derive(Default)]
pub struct Shelf {
    entries: Vec<Entry>,
    known: Vec<Known>,
}

impl Installed {
    fn shelf(&mut self) -> &Shelf {
        if self.shelf.is_none() {
            let mut shelf = Shelf::default();
            let mut seen: HashSet<Place> = HashSet::new();
            // Who asks at one path wants what is there.
            let most = if self.paths.first().is_some_and(|(path, _)| *path != self.name) { 1 } else { usize::MAX };
            for (path, spaces) in self.paths.clone().into_iter().take(most) {
                for space in &spaces {
                    self.gather(space, "", &path, &mut seen, &mut shelf);
                }
            }
            self.members(&mut shelf);
            self.shelf = Some(shelf);
        }
        self.shelf.get_or_insert_default()
    }

    /// The exports of a space, and those of the namespaces in it.
    fn gather(&mut self, space: &Space, before: &str, path: &str, seen: &mut HashSet<Place>, shelf: &mut Shelf) {
        let mut names: Vec<String> = self.library.names(space).into_iter().map(|(name, _)| name).collect();
        // What is exported by a name, too, is asked for by that.
        names.sort_by_key(|name| name == "default");
        for name in names {
            let full = format!("{before}{name}");
            let found: Vec<Found> = self.library.exported(space, &name).into_iter().filter(|found| seen.insert(found.place())).collect();
            for found in found {
                if let Some(inner) = space_of(&found).filter(|_| full.matches('.').count() < DEEP) {
                    self.gather(&inner, &format!("{full}."), path, seen, shelf);
                }
                shelf.add(full.clone(), found, path);
            }
        }
    }

    /// The members of all types, those of a base that nobody can name included.
    fn members(&mut self, shelf: &mut Shelf) {
        let own: HashSet<Place> = shelf.known.iter().map(|known| known.found.place()).collect();
        for at in 0..shelf.known.len() {
            let (name, path) = (shelf.entries[at].name.clone(), shelf.known[at].path.clone());
            let mut held: HashSet<String> = HashSet::new();
            let mut next = vec![shelf.known[at].found.clone()];
            for _ in 0..DEEP {
                for found in &next {
                    for member in inside(found) {
                        if let Found::Member(_, _, inner) = &member
                            && held.insert(inner.name.clone())
                        {
                            shelf.add(format!("{name}.{}", inner.name), member, &path);
                        }
                    }
                }
                next = next.iter().flat_map(|found| self.bases(found)).filter(|base| !own.contains(&base.place())).collect();
            }
        }
    }

    /// What a type is made from, as far as this package declares it.
    fn bases(&mut self, found: &Found) -> Vec<Found> {
        let Some(item) = found.item().filter(|item| matches!(item.sort, Sort::Class | Sort::Interface | Sort::Type)) else { return Vec::new() };
        let (sort, body, space) = (item.sort, item.body.start, found.space().clone());
        let bases: Vec<_> = Library::mentions(found).into_iter().filter(|mention| mention.role == Role::Part && (sort == Sort::Type || mention.at < body)).collect();
        let own = self.types.canonicalize().unwrap_or_else(|_| self.types.clone());
        bases.iter().flat_map(|base| self.library.resolve(&space, &base.path)).filter(|base| base.space().file.path.starts_with(&own)).collect()
    }

    /// What does what these words say. None when nothing does.
    pub fn task(&mut self, asked: &str, package: &str) -> (String, bool) {
        self.shelf();
        let shelf = self.shelf.take().unwrap_or_default();
        let fits = search::best(&shelf.entries, asked, |at| Some(shelf.entries[at].name.clone()));
        let told: Vec<Told> = fits.into_iter().map(|fit| {
            let Known { found, path } = &shelf.known[fit.at];
            let doc = about(found, SENTENCE);
            Told { from: format!("from '{path}'"), place: self.place(found), line: line(found), notes: Vec::new(), doc, name: fit.name, also: fit.also }
        }).collect();
        self.shelf = Some(shelf);
        (search::told(asked, &told, package), !told.is_empty())
    }

    /// A line that names what does what a missing name says.
    pub fn alike(&mut self, asked: &str, said: &str) -> Option<String> {
        let shelf = self.shelf();
        search::hint(&shelf.entries, asked, |at| Some(shelf.entries[at].name.clone()).filter(|name| !said.contains(name.as_str())))
    }
}

impl Shelf {
    fn add(&mut self, name: String, found: Found, path: &str) {
        let code = &found.space().file.code;
        let range = found.tokens();
        let doc = code.tokens.get(range.start).filter(|_| !matches!(found, Found::Space(_))).and_then(|token| token.doc.clone()).map(|doc| &code.text[doc]).unwrap_or_default();
        // An overload or the type beside a value adds its words to the first.
        if let Some(last) = self.entries.last_mut().filter(|last| last.name == name) {
            if last.doc.is_empty() {
                last.doc = words(doc);
            }
            last.takes.extend(takes(code, &found));
        } else {
            self.entries.push(Entry { takes: takes(code, &found), doc: words(doc), aside: doc.contains("@deprecated"), name });
            self.known.push(Known { found, path: path.to_owned() });
            return;
        }
        // What has members is searched for them.
        if found.item().is_some_and(|item| matches!(item.sort, Sort::Class | Sort::Interface | Sort::Type | Sort::Enum)) && self.known.last().is_some_and(|known| inside(&known.found).is_empty())
            && let Some(known) = self.known.last_mut()
        {
            known.found = found;
        }
    }
}

/// The members that code can use of a type or of a value with one in braces.
fn inside(found: &Found) -> Vec<Found> {
    let Some(item) = found.item() else { return Vec::new() };
    let code = &found.space().file.code;
    let braces = |range: Range<usize>| -> Vec<Range<usize>> {
        code.parts(range, b'&').into_iter().filter(|part| code.is(part.start, b'{')).map(|part| part.start + 1..code.next(part.start).saturating_sub(1).max(part.start + 1)).collect()
    };
    let ranges = match item.sort {
        Sort::Class | Sort::Interface | Sort::Enum => vec![item.body.clone()],
        Sort::Type | Sort::Variable => braces(item.body.clone()),
        _ => Vec::new(),
    };
    let named = |name: &str| !name.is_empty() && name != "constructor" && !name.starts_with(['[', '_', '#', '~']);
    ranges.into_iter().flat_map(|range| code.members(range)).filter(|member| !member.hidden && named(&member.name)).map(|member| Found::Member(found.space().clone(), item.name.clone(), member)).collect()
}

/// The names of the parameters, and of the options in their braces.
fn takes(code: &Code, found: &Found) -> Vec<String> {
    let range = match (found, found.item()) {
        (Found::Member(_, _, member), _) => member.rest.clone(),
        (_, Some(item)) if matches!(item.sort, Sort::Function | Sort::Variable) => item.all.clone(),
        _ => return Vec::new(),
    };
    let Some(open) = range.clone().find(|at| code.is(*at, b'(')) else { return Vec::new() };
    let named = |at: &usize| code.kind(*at) == Some(Kind::Word) && !code.is(at - 1, b'?') && (code.is(at + 1, b':') || code.is(at + 1, b'?') && code.is(at + 2, b':'));
    (open + 1..code.next(open).min(range.end)).filter(named).map(|at| code.word(at).to_owned()).collect()
}

/// A doc comment without its marks and its examples.
fn words(doc: &str) -> String {
    let doc = doc.trim_start_matches("/**").trim_end_matches("*/");
    let (mut out, mut skips) = (String::new(), false);
    for line in doc.lines().map(|line| line.trim().trim_start_matches('*').trim()) {
        if line.starts_with("```") {
            skips = !skips;
        } else if let Some(tag) = line.strip_prefix('@') {
            skips = tag.starts_with("example") || tag.starts_with("see") || tag.starts_with("since");
        }
        if !skips && !line.starts_with(['#', '`', '@']) {
            out.push_str(line);
            out.push('\n');
        } else if !skips && let Some((_, rest)) = line.split_once(char::is_whitespace) {
            out.push_str(rest);
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

/// A declaration on one line, a type by how it begins.
fn line(found: &Found) -> String {
    let all = lines(found, Measure { docs: 0, lines: 12, wide: 400 }, None);
    let whole = found.item().is_none_or(|item| !matches!(item.sort, Sort::Class | Sort::Interface | Sort::Enum));
    let text = if whole { all.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ") } else { all.first().map(|line| line.trim_end_matches(['{', ' ']).to_owned()).unwrap_or_default() };
    search::cut(&text, WIDE)
}
