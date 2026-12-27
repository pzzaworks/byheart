//! Finds the sections of a package's own guides that say most about a name.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use crate::origin::holds;

/// Where packages keep what they wrote for their readers.
pub const PLACES: &[&str] = &["AGENTS.md", "docs", "ai-docs"];
const MOST: usize = 6;
/// A guide says something once; more of the same file is found from there.
const PER_FILE: usize = 2;
/// The lines of a section that are given with it.
const LINES: usize = 90;

/// A section that covers an asked name.
pub struct Passage {
    /// `path:line  ## Title (12 lines)`
    pub head: String,
    pub text: String,
}

struct Section {
    file: usize,
    line: usize,
    /// The lines up to the next heading that is no smaller.
    lines: usize,
    title: String,
    /// How often it names each of the asked names, and whether its title does.
    hits: Vec<(usize, bool)>,
}

/// What an asked name looks like in a text.
struct Term {
    /// `Queue.add`, and `add` when that is no common word.
    words: Vec<String>,
    /// `tool approval` of `ToolApprovalResponse`.
    pairs: Vec<String>,
}

impl Term {
    fn of(name: &str) -> Self {
        let last = name.rsplit(['.', ':']).next().unwrap_or(name);
        let common = last.chars().all(|c| c.is_ascii_lowercase());
        let mut words: Vec<String> = if common { ["`", "("].map(|end| format!("{last}{end}")).into() } else { vec![last.to_owned()] };
        if name.contains(['.', ':']) {
            // `add(` alone could be anything's.
            words.truncate(usize::from(!common));
            words.push(name.to_owned());
        }
        let mut parts: Vec<String> = Vec::new();
        for c in last.chars() {
            match parts.last_mut() {
                Some(part) if !c.is_uppercase() => part.push(c),
                _ => parts.push(c.to_lowercase().collect()),
            }
        }
        let pairs = parts.windows(2).filter(|pair| pair.iter().all(|part| part.len() > 2)).map(|pair| pair.join(" ")).collect();
        Self { words, pairs }
    }

    fn count(&self, text: &str) -> usize {
        self.words.iter().map(|word| text.lines().filter(|line| line.contains(word.as_str()) && holds(line, word)).count()).sum()
    }
}

/// A text that explains a package, or shows how to use it.
pub struct Document {
    pub path: PathBuf,
    pub text: String,
    /// It has headings. An example is only code.
    pub prose: bool,
}

/// The files of a package that are guides, its README last.
fn files(dir: &Path) -> Vec<PathBuf> {
    let guide = |path: &Path| path.extension().is_some_and(|end| ["md", "mdx", "ts", "tsx"].iter().any(|known| end == *known)) && path.file_name().is_some_and(|name| name != "CHANGELOG.md");
    let mut out = Vec::new();
    for place in PLACES.iter().chain(&["README.md"]) {
        let walk = WalkBuilder::new(dir.join(place)).standard_filters(false).build().filter_map(Result::ok);
        let mut found: Vec<PathBuf> = walk.map(|entry| entry.into_path()).filter(|path| guide(path) && path.is_file()).collect();
        found.sort();
        out.append(&mut found);
    }
    out
}

/// What a package keeps in the places where guides are.
pub fn documents(dir: &Path) -> Vec<Document> {
    files(dir).into_iter().filter_map(|path| Some(Document { text: std::fs::read_to_string(&path).ok()?, prose: path.extension().is_some_and(|end| end == "md" || end == "mdx"), path })).collect()
}

/// The best sections, each with the line that leads to it.
pub fn sections(files: &[Document], names: &[String], shown: impl Fn(&Path) -> String) -> Vec<Passage> {
    let terms: Vec<Term> = names.iter().map(|name| Term::of(name)).collect();
    let mut found = Vec::new();
    for (at, Document { text, prose, .. }) in files.iter().enumerate() {
        if terms.iter().any(|term| term.words.iter().any(|word| text.contains(word.as_str()))) {
            read(at, text, *prose, &terms, &mut found);
        }
    }
    // A name that stands everywhere tells no section from another.
    let mut weights: Vec<f64> = (0..terms.len()).map(|term| (1.0 + found.len() as f64 / (1 + found.iter().filter(|section| section.hits[term].0 > 0).count()) as f64).ln()).collect();
    let mut out = Vec::new();
    let mut taken: HashSet<usize> = HashSet::new();
    while out.len() < MOST {
        let score = |section: &Section| -> f64 {
            let named: f64 = section.hits.iter().zip(&weights).map(|((count, title), weight)| weight * (if *count > 0 { 1.0 + 0.25 * (*count).min(4) as f64 } else { 0.0 } + if *title { 2.0 } else { 0.0 })).sum();
            // How it was in another version is seldom the question.
            let past = files[section.file].path.to_string_lossy().contains("migrat");
            named / (1.0 + section.lines as f64 / 400.0) * if past { 0.4 } else { 1.0 }
        };
        let open = |at: &usize| !taken.contains(at) && taken.iter().filter(|other| found[**other].file == found[*at].file).count() < PER_FILE;
        let Some((best, value)) = (0..found.len()).filter(open).map(|at| (at, score(&found[at]))).max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))) else { break };
        if value < 0.2 {
            break;
        }
        taken.insert(best);
        let section = &found[best];
        let head = format!("{}:{}  {} ({} lines)", shown(&files[section.file].path), section.line, section.title, section.lines);
        out.push(Passage { head, text: passage(&files[section.file].text, section) });
        // The next one should rather say something about the other names.
        section.hits.iter().zip(&mut weights).filter(|((count, _), _)| *count > 0).for_each(|(_, weight)| *weight *= 0.6);
    }
    out
}

/// What a section says, without its title.
fn passage(text: &str, section: &Section) -> String {
    let skip = section.line - usize::from(!section.title.starts_with('#'));
    let lines: Vec<&str> = text.lines().skip(skip).take(section.line - 1 + section.lines - skip).collect();
    let mut out: Vec<String> = Vec::new();
    for line in lines.iter().take(LINES) {
        let line: String = line.chars().filter(|c| *c == '\t' || !c.is_control()).take(400).collect();
        if !line.trim().is_empty() || out.last().is_some_and(|last| !last.is_empty()) {
            out.push(line.trim_end().to_owned());
        }
    }
    if lines.len() > LINES {
        out.push(format!("... {} more lines", lines.len() - LINES));
    }
    out.join("\n").trim_end().to_owned()
}

fn read(file: usize, text: &str, prose: bool, terms: &[Term], out: &mut Vec<Section>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut heads: Vec<(usize, usize, String)> = Vec::new();
    if prose {
        let mut code = false;
        for (at, line) in lines.iter().enumerate() {
            code ^= line.trim_start().starts_with("```");
            let level = line.bytes().take_while(|byte| *byte == b'#').count();
            if !code && (1..=6).contains(&level) && line[level..].starts_with(' ') {
                heads.push((at, level, line.trim_end().to_owned()));
            }
        }
    }
    if heads.first().is_none_or(|(at, ..)| *at > 0) {
        // The part before the first heading, or a guide that is all code.
        let titled = lines.iter().take(12).map(|line| line.trim_start_matches(['/', '*', ' '])).find_map(|line| line.strip_prefix("@title ").or(line.strip_prefix("title: ")));
        let title = titled.or(lines.iter().map(|line| line.trim_matches(['/', '*', ' ', '-'])).find(|line| !line.is_empty())).unwrap_or_default();
        heads.insert(0, (0, 7, title.trim_matches(['"', '\'']).chars().take(100).collect()));
    }
    for (at, (line, level, title)) in heads.iter().enumerate() {
        let own = &lines[*line..heads.get(at + 1).map_or(lines.len(), |next| next.0)];
        let end = heads[at + 1..].iter().find(|next| next.1 <= *level).map_or(lines.len(), |next| next.0);
        let (own, low) = (own.join("\n"), title.to_lowercase());
        let hits: Vec<(usize, bool)> = terms.iter().map(|term| (term.count(&own), term.words.iter().any(|word| holds(title, word)) || term.pairs.iter().any(|pair| low.contains(pair.as_str())))).collect();
        if hits.iter().any(|(count, _)| *count > 0) {
            let title = title.chars().filter(|c| !c.is_control()).take(120).collect();
            out.push(Section { file, line: line + 1, lines: end - line, title, hits });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sections_that_say_most_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("docs/tools.mdx", "---\ntitle: Tools\n---\n\n# Tools\n\nA tool runs.\n\n## Tool approval\n\nSet `needsApproval`.\n\n```ts\n# needsApproval\n## not a heading\ntool({ needsApproval: true })\n```\n\n### Automatic\n\nMore.\n\n## Other\n\nNothing.\n");
        write("ai-docs/10_run.ts", "/**\n * @title Run it\n */\nstart({ needsApproval: 1 })\n");
        write("README.md", "# Tiny\n\nIt adds. add up.\n");
        write("CHANGELOG.md", "# needsApproval\n");
        let of = |names: &[&str]| sections(&documents(dir.path()), &names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>(), |path| path.strip_prefix(dir.path()).unwrap().display().to_string());
        let heads = |names: &[&str]| of(names).into_iter().map(|passage| passage.head).collect::<Vec<_>>();
        assert_eq!(heads(&["Tool.needsApproval"]), ["docs/tools.mdx:9  ## Tool approval (14 lines)", "ai-docs/10_run.ts:1  Run it (4 lines)"]);
        let said: Vec<String> = of(&["needsApproval"]).into_iter().map(|passage| passage.text).collect();
        assert!(said[0].starts_with("Set `needsApproval`.\n\n```ts") && said[0].ends_with("### Automatic\n\nMore."), "{}", said[0]);
        assert!(said[1].starts_with("/**\n * @title Run it") && said[1].ends_with("1 })"), "{}", said[1]);
        assert!(of(&["Queue.add", "add"]).is_empty(), "a common word alone is no name");
    }
}
