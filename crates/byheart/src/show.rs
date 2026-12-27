//! Prints declarations as briefly as they can be read: without their doc
//! comments, but with what those say first, what is out of date, and defaults.

use std::ops::Range;
use std::path::Path;

use crate::dated;
use crate::declare::{Code, Kind, Sort};
use crate::library::{Found, declares};

/// The characters of a doc comment that are kept: its first sentence.
pub const SENTENCE: usize = 110;
/// As many of its sentences as fit in this.
pub const WHOLE: usize = 600;

/// What an event emitter has besides `on`, and takes the same as that does.
const TWINS: [&str; 8] = ["addListener", "emit", "off", "once", "prependListener", "prependOnceListener", "removeListener", "removeAllListeners"];

/// The overloads of one member that are printed when there are many.
const OVERLOADS: usize = 3;

/// How much of a declaration is printed.
#[derive(Debug, Clone, Copy)]
pub struct Measure {
    /// The characters of a doc comment.
    pub docs: usize,
    pub lines: usize,
    /// The characters of one line.
    pub wide: usize,
}

/// What a doc comment says in short.
pub fn note(doc: &str, docs: usize) -> Option<String> {
    let doc = doc.trim_start_matches("/**").trim_end_matches("*/");
    let text: Vec<&str> = doc.lines().map(|line| line.trim_start()).map(|line| line.strip_prefix('*').unwrap_or(line)).map(|line| line.strip_prefix(' ').unwrap_or(line).trim_end()).collect();
    let tags = text.iter().position(|line| line.trim_start().starts_with('@')).unwrap_or(text.len());
    let tag = |names: &[&str]| {
        let at = text.iter().position(|line| line.trim_start().strip_prefix('@').is_some_and(|line| names.contains(&line.split_whitespace().next().unwrap_or_default())))?;
        let first = text[at].trim_start().split_once(char::is_whitespace).map_or("", |(_, rest)| rest);
        let more = text[at + 1..].iter().take_while(|line| !line.trim_start().starts_with('@'));
        dated::note([first].into_iter().chain(more.copied()).collect::<Vec<_>>().join("\n").trim())
    };
    let mut out = Vec::new();
    let old = text.iter().any(|line| line.trim_start().starts_with("@deprecated"));
    // What nobody should use needs no more words than that.
    if docs > 0 && !old {
        // A title or an example says nothing by itself.
        let plain = |part: &&str| !part.trim().is_empty() && !part.trim_start().starts_with(['#', '`', '|', '<']) && !part.starts_with("**");
        let whole = text[..tags].join("\n");
        let mut parts = whole.split("\n\n").filter(plain).map(dated::paragraph);
        if docs > SENTENCE {
            out.extend(sentences(&parts.collect::<Vec<_>>().join(" "), docs));
        } else {
            out.extend(sentence(&parts.next().unwrap_or_default()));
        }
    }
    out.extend(tag(&["default", "defaultValue", "defaultvalue"]).filter(|value| value != "undefined").map(|value| format!("default: {}", value.trim_matches('`'))));
    if old {
        out.push(tag(&["deprecated"]).map_or_else(|| "deprecated".to_owned(), |advice| format!("deprecated: {advice}")));
    }
    (!out.is_empty()).then(|| out.join("; "))
}

/// Where a sentence ends.
fn stops(text: &str) -> impl Iterator<Item = usize> {
    let ends = |at: usize| text[at + 1..].starts_with(' ') && !["e.g", "i.e", "etc", "vs"].iter().any(|short| text[..at].ends_with(short));
    text.match_indices(['.', '!', '?']).map(|(at, _)| at).filter(move |at| ends(*at))
}

/// As many whole sentences as fit, and at least the first.
pub fn sentences(text: &str, most: usize) -> Option<String> {
    let text = text.trim_end_matches(['.', ':']);
    if text.chars().count() <= most {
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let last = stops(text).take_while(|at| text[..*at].chars().count() <= most).last();
    last.map_or_else(|| sentence(text), |at| Some(text[..at].to_owned()))
}

/// The first sentence, or as much of it as is kept.
fn sentence(text: &str) -> Option<String> {
    let end = stops(text).next().unwrap_or(text.len());
    let text = text[..end].trim_end_matches(['.', ':']);
    if text.chars().count() <= SENTENCE {
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let cut: String = text.chars().take(SENTENCE - 3).collect();
    Some(format!("{}...", cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words)))
}

/// What the doc comment of a declaration says, without its members.
pub fn about(found: &Found, docs: usize) -> Option<String> {
    let code = &found.space().file.code;
    let doc = code.tokens.get(found.tokens().start)?.doc.clone()?;
    note(&code.text[doc], docs)
}

/// A declaration in lines, as far as the measure allows.
/// `told` is what was told of it already.
pub fn lines(found: &Found, measure: Measure, told: Option<&str>) -> Vec<String> {
    let code = &found.space().file.code;
    let mut skipped: Vec<(Range<usize>, Option<String>)> = Vec::new();
    let mut opens = None;
    if let Some(item) = found.item() {
        opens = Some(item.body.start.saturating_sub(1));
        match item.sort {
            Sort::Class | Sort::Interface => {
                let members = code.members(item.body.clone());
                let listens = members.iter().any(|member| member.name == "on");
                let twin = |name: &str| listens && TWINS.contains(&name);
                skipped.extend(members.iter().filter(|member| member.hidden || twin(&member.name)).map(|member| (member.all.clone(), None)));
                // Twenty ways to call `pipe` say no more than three.
                for same in members.chunk_by(|a, b| a.name == b.name).filter(|same| same.len() > OVERLOADS + 2 && !same[0].name.is_empty() && !twin(&same[0].name)) {
                    let rest = same[OVERLOADS].all.start..same[same.len() - 1].all.end;
                    skipped.push((rest, Some(format!("  // ... {} more overloads of {}", same.len() - OVERLOADS, same[0].name))));
                }
            }
            // A namespace is told by its names.
            Sort::Namespace => {
                let mut names: Vec<&str> = item.inner.iter().flat_map(|scope| scope.items.iter().map(|item| item.name.as_str()).chain(scope.exports.iter().map(|link| link.name.as_str()))).collect();
                names.dedup();
                return vec![wide(&format!("namespace {} {{ {} }}", item.name, names.join(", ")), measure.wide.max(1200))];
            }
            _ => {}
        }
    }
    let mut out = pour(code, found.tokens(), &skipped, opens.filter(|_| !declares(&found.space().file.path)), measure, told);
    if out.len().saturating_sub(1) > measure.lines {
        let more = out.len() - measure.lines;
        out.truncate(measure.lines);
        out.push(format!("  // ... {more} more lines"));
    }
    out
}

fn wide(line: &str, most: usize) -> String {
    let count = line.chars().count();
    if count <= most + 40 { line.to_owned() } else { format!("{}... // {} more characters", line.chars().take(most).collect::<String>(), count - most) }
}

/// Puts the tokens on lines as they were, with what a doc comment says behind
/// the line it stood above. In the sources of a workspace, which have code in
/// their functions, `opens` is the only brace that is no such code.
fn pour(code: &Code, range: Range<usize>, skipped: &[(Range<usize>, Option<String>)], opens: Option<usize>, measure: Measure, told: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let (mut line, mut said): (String, Option<String>) = (String::new(), None);
    // Overloads say the same again.
    let mut last: Option<String> = told.map(str::to_owned);
    // The lines that opened what is still open. `({` moves the next one once.
    let (mut open, mut row): (Vec<usize>, usize) = (Vec::new(), 0);
    let mut finish = |line: &mut String, said: &mut Option<String>| {
        let text = wide(line.trim_end(), measure.wide);
        // Only a mark that closes something has nothing to say.
        out.push(said.take().map_or(text.clone(), |said: String| format!("{text} // {said}")));
        line.clear();
    };
    let mut at = range.start;
    while at < range.end {
        if let Some((part, instead)) = skipped.iter().find(|(part, _)| part.start == at) {
            if let Some(instead) = instead {
                finish(&mut line, &mut said);
                line.push_str(instead);
            }
            at = part.end;
            continue;
        }
        let token = &code.tokens[at];
        let closes = matches!(token.kind, Kind::Mark(b')' | b']' | b'}' | b'>'));
        let opened = if closes { open.pop() } else { None };
        if token.first && at > range.start {
            if !line.trim().is_empty() {
                finish(&mut line, &mut said);
                row += 1;
            }
            // What closes stands below the line that opened it.
            let depth = open.chunk_by(|a, b| a == b).filter(|rows| opened != Some(rows[0])).count();
            let goes_on = matches!(token.kind, Kind::Mark(b'|' | b'&' | b'?' | b':'));
            line = "  ".repeat(depth + usize::from(goes_on));
        } else if at > range.start && code.tokens[at - 1].at.end < token.at.start {
            line.push(' ');
        }
        if let Some(doc) = token.doc.clone().filter(|_| at > range.start && said.is_none()) {
            said = note(&code.text[doc], measure.docs).filter(|said| last.as_ref() != Some(said));
            last = said.clone().or(last);
        }
        let body = opens.is_some_and(|opens| at != opens) && token.kind == Kind::Mark(b'{') && at > range.start && matches!(code.tokens[at - 1].kind, Kind::Mark(b')' | b'>' | b']' | b'}') | Kind::Word | Kind::Arrow);
        if body {
            line.push_str("{ ... }");
            at = code.next(at);
            continue;
        }
        // An agent reads this, and a terminal shows it.
        line.extend(code.word(at).chars().filter(|c| *c == '\n' || *c == '\t' || !c.is_control()));
        if matches!(token.kind, Kind::Mark(b'(' | b'[' | b'{' | b'<')) {
            open.push(row);
        }
        at += 1;
    }
    finish(&mut line, &mut said);
    out
}

/// The line of `code` that defines `name`, in `owner` when it is a member.
pub fn defines(code: &str, owner: Option<&str>, name: &str) -> Option<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Behind `name` in a line, when it stands there as a whole word.
    let behind = |line: &'_ str, name: &str| -> Option<(String, String)> {
        let at = line.match_indices(name).map(|(at, _)| at).find(|at| !line[..*at].ends_with(word) && !line[at + name.len()..].starts_with(word))?;
        Some((line[..at].trim().to_owned(), line[at + name.len()..].trim_start().to_owned()))
    };
    const KEYWORDS: &[&str] = &["async", "class", "const", "default", "export", "function", "function*", "let", "var"];
    let top = |line: &str, name: &str| {
        behind(line, name).is_some_and(|(before, after)| {
            let words: Vec<&str> = before.split_whitespace().collect();
            let declared = !words.is_empty() && words.iter().all(|word| KEYWORDS.contains(word)) && words.iter().any(|word| !matches!(*word, "export" | "default" | "async"));
            declared && (after.is_empty() || after.starts_with(['(', '=', '{', '<', ';']) || after.starts_with("extends")) || matches!(before.as_str(), "exports." | "module.exports." | "this.") && after.starts_with('=') && !after.starts_with("==") && !after.contains("void 0")
        })
    };
    let held = |line: &str| {
        behind(line, name).is_some_and(|(before, after)| {
            let modified = before.split_whitespace().all(|word| matches!(word, "async" | "static" | "get" | "set" | "*" | "async*"));
            let method = after.starts_with('(') && (after.ends_with('{') || after.ends_with('(') || after.ends_with('}') || after.ends_with(','));
            modified && (method || (after.starts_with([':', '=']) && !after.starts_with("=="))) || before.ends_with(".prototype.") && after.starts_with('=') || before == "this." && after.starts_with('=') && !after.starts_with("==")
        })
    };
    let Some(owner) = owner else { return code.lines().position(|line| line.contains(name) && top(line, name)).map(|at| at + 1) };
    // A class may stand under another name in a bundle, but a method with no
    // class before it could be anyone's.
    let start = code.lines().position(|line| line.contains(owner) && top(line, owner))?;
    code.lines().enumerate().skip(start + 1).find(|(_, line)| line.contains(name) && held(line)).map(|(at, _)| at + 1)
}

/// The function that begins on a line, when it is short enough to be read in
/// passing. Formatted code closes what it opened as far in as it began.
pub fn body(code: &str, line: usize, most: usize) -> Option<String> {
    let mut lines = code.lines().skip(line.checked_sub(1)?);
    let first = lines.next()?;
    let deep = |line: &str| line.len() - line.trim_start().len();
    let start = deep(first);
    let mut out = vec![first.get(start..)?.to_owned()];
    let open = first.trim_end().ends_with(['{', '(', '[', ',', '>', '=']);
    if open {
        loop {
            let line = lines.next()?;
            let text = line.trim();
            // Its comments are for those who change it.
            if text.is_empty() || text.starts_with("//") || text.starts_with("/*") || text.starts_with("* ") || text == "*" || text == "*/" {
                continue;
            }
            if deep(line) < start || out.len() == most {
                return None;
            }
            out.push(line.get(start..)?.trim_end().to_owned());
            let more = text.ends_with(['{', '(', '[', ',', '>', '=']);
            if deep(line) == start && text.starts_with(['}', ')', ']']) && !more {
                break;
            }
        }
    }
    // Code on one endless line was not made to be read.
    out.iter().all(|line| line.chars().count() <= 400).then(|| out.join("\n"))
}

/// The code that a declaration file stands beside.
pub fn beside(file: &Path) -> Option<std::path::PathBuf> {
    let text = file.to_string_lossy();
    let swaps = [(".d.ts", ".js"), (".d.mts", ".mjs"), (".d.cts", ".cjs"), (".d.ts", ".mjs"), (".d.ts", ".cjs"), (".d.mts", ".js")];
    swaps.iter().filter_map(|(from, to)| Some(std::path::PathBuf::from(format!("{}{to}", text.strip_suffix(from)?)))).find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doc_comment_becomes_one_line() {
        let of = |doc: &str| note(doc, SENTENCE);
        assert_eq!(of("/** How often, e.g. twice. Then more. */").unwrap(), "How often, e.g. twice");
        assert_eq!(of("/**\n   * ## Title\n   *\n   * Uses {@link Retry | it} for\n   * a job.\n   *\n   * More.\n   * @default 5\n   * @deprecated Use `x`\n   *   instead.\n   * @see y\n   */").unwrap(), "default: 5; deprecated: Use `x` instead.");
        assert_eq!(of("/**\n   * ## Title\n   *\n   * Uses {@link Retry | it} for\n   * a job.\n   */").unwrap(), "Uses Retry for a job");
        assert_eq!(note("/** Words. @no\n * @defaultValue `true` */", 0).unwrap(), "default: true");
        let all = |most: usize| note("/**\n * Keeps so many. Or give an age, e.g. 5.\n *\n * # Title\n *\n * It runs when another one ends.\n * @default 5\n */", most).unwrap();
        assert_eq!(all(WHOLE), "Keeps so many. Or give an age, e.g. 5. It runs when another one ends; default: 5");
        assert_eq!(all(SENTENCE), "Keeps so many; default: 5");
        assert_eq!(sentences("One two. Three four. Five six.", 20).unwrap(), "One two. Three four");
        assert_eq!(sentences("One two. Three four.", 3).unwrap(), "One two", "the first one always stays");
        assert_eq!(of("/** @deprecated */").unwrap(), "deprecated");
        assert_eq!(of("/** @internal */"), None);
        let long = of(&format!("/** {}*/", "word ".repeat(60))).unwrap();
        assert!(long.ends_with("word...") && long.chars().count() <= SENTENCE, "{long}");
    }

    #[test]
    fn a_short_function_is_given_whole() {
        let code = "class Queue {\n  // Adds it.\n  async add(name) {\n    // Twice.\n    if (name) {\n      return 1;\n    }\n\n    return 2;\n  }\n}\nexport const retry = dual(2, (self) => {\n  return self;\n});\nconst x = 1;\nfunction f(\n  a,\n) {\n  a();\n}\n";
        assert_eq!(body(code, 3, 20).unwrap(), "async add(name) {\n  if (name) {\n    return 1;\n  }\n  return 2;\n}");
        assert_eq!(body(code, 12, 20).unwrap(), "export const retry = dual(2, (self) => {\n  return self;\n});");
        assert_eq!(body(code, 15, 20).unwrap(), "const x = 1;");
        assert_eq!(body(code, 16, 20).unwrap(), "function f(\n  a,\n) {\n  a();\n}");
        assert_eq!((body(code, 3, 4), body(code, 99, 9)), (None, None));
    }

    #[test]
    fn the_line_that_defines_a_name_is_found() {
        let code = "import { add } from './add.js';\nadd(1);\nclass Queue extends Base {\n  constructor() {\n    this.opts = 1;\n  }\n  async add(name, data) {\n    return add(name);\n  }\n}\nexport const retry = 1, x = 2;\nexports.serve = void 0;\nexports.serve = serve;\nfunction add$1() {}\nvar tool = (a) => a;\n";
        let at = |owner, name| defines(code, owner, name);
        assert_eq!([at(None, "Queue"), at(Some("Queue"), "add"), at(Some("Queue"), "opts"), at(None, "retry"), at(None, "serve"), at(None, "add$1"), at(None, "tool")], [Some(3), Some(7), Some(5), Some(11), Some(13), Some(14), Some(15)]);
        assert_eq!([at(None, "add"), at(Some("Worker"), "add"), at(None, "Base")], [None; 3]);
    }
}
