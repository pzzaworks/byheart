//! What a docstring says, whichever of the usual styles it is written in: what
//! the thing does, what each parameter is for, and its examples.

use std::sync::LazyLock;

use regex::Regex;

/// A docstring in its parts.
#[derive(Default)]
pub struct Doc {
    /// Everything that has no part of its own, in Markdown.
    pub about: String,
    /// `(name, type, words)`
    pub params: Vec<(String, String, String)>,
    pub returns: String,
    pub examples: Vec<String>,
    pub old: Option<String>,
}

/// The text without the indentation it has in the source.
pub fn clean(text: &str) -> String {
    let deep = text.lines().skip(1).filter(|line| !line.trim().is_empty()).map(|line| line.len() - line.trim_start().len()).min().unwrap_or(0);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default().trim();
    let rest: Vec<&str> = lines.map(|line| line.get(deep..).unwrap_or_default().trim_end()).collect();
    format!("{first}\n{}", rest.join("\n")).trim().to_owned()
}

/// What the lines under a title are about.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    About,
    Params,
    Returns,
    Raises,
    Examples,
    Skipped,
}

fn part(title: &str) -> Option<Part> {
    Some(match title.trim_matches(['*', ':', ' ']).to_lowercase().as_str() {
        "args" | "arguments" | "parameters" | "params" | "keyword args" | "keyword arguments" | "other parameters" | "attributes" | "fields" | "options" | "kwargs" => Part::Params,
        "returns" | "return" | "yields" | "return value" => Part::Returns,
        "raises" | "exceptions" => Part::Raises,
        "example" | "examples" | "usage" => Part::Examples,
        "note" | "notes" | "warning" | "warnings" | "important" => Part::About,
        "see also" | "references" | "todo" | "methods" | "version added" => Part::Skipped,
        _ => return None,
    })
}

fn deep(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Reads a text that has been cleaned.
pub fn read(text: &str) -> Doc {
    static FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:(param|parameter|arg|argument|key|keyword|kwarg|kwparam|ivar|cvar|var|type|returns?|rtype|raises?|except|exception|yields?)\b\s*([^:]*):\s*(.*)$").expect("a valid pattern"));
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\w+ = [\w.]+\(.*\)$").expect("a valid pattern"));
    static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\.\. ([\w:-]+)::\s*(.*)$").expect("a valid pattern"));
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Doc::default();
    let (mut about, mut raises, mut returns): (Vec<String>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
    let mut now = Part::About;
    // The indentation of the title. What is no deeper ends its part, unless
    // the title was underlined.
    let mut base: Option<usize> = None;
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        let (bare, indent) = (line.trim(), deep(line));
        let next = lines.get(at + 1).map_or("", |line| line.trim());
        let ruled = bare.len() > 1 && next.len() + 2 >= bare.chars().count().min(5) && next.len() >= 3 && ["-", "=", "~", "^"].iter().any(|mark| next.replace(mark, "").is_empty());
        if ruled {
            now = part(bare).unwrap_or(Part::About);
            base = None;
            if part(bare).is_none() {
                about.push(format!("\n# {bare}\n"));
            }
            at += 2;
            continue;
        }
        if (bare.ends_with(':') || bare.ends_with(":**") || bare.starts_with('#'))
            && let Some(found) = part(bare.trim_start_matches('#'))
            && !bare.ends_with("::")
        {
            now = found;
            // `**Parameters:**` has its list on the same level.
            base = if bare.starts_with(['*', '#']) || lines[at + 1..].iter().find(|line| !line.trim().is_empty()).is_some_and(|line| deep(line) <= indent) { None } else { Some(indent) };
            at += 1;
            continue;
        }
        if base.is_some_and(|base| !bare.is_empty() && indent <= base) {
            (now, base) = (Part::About, None);
        }
        // The lines that are deeper than this one, with what is empty between.
        let below = |from: usize, indent: usize| {
            let mut end = from;
            while lines.get(end).is_some_and(|line| line.trim().is_empty() || deep(line) > indent) {
                end += 1;
            }
            end
        };
        if let Some(hit) = FIELD.captures(bare) {
            let end = below(at + 1, indent);
            let words = joined(&hit[3], &lines[at + 1..end]);
            let what = hit[2].trim();
            match &hit[1] {
                "type" => match out.params.iter_mut().find(|(name, ..)| name == what) {
                    Some(known) => known.1 = words,
                    None => out.params.push((what.to_owned(), words, String::new())),
                },
                "return" | "returns" | "yield" | "yields" => returns.push(words),
                "rtype" => {}
                "raise" | "raises" | "except" | "exception" => raises.push(format!("{what}: {words}")),
                _ => {
                    // `:param int size: How many`
                    let (kind, name) = what.rsplit_once(' ').unwrap_or(("", what));
                    match out.params.iter_mut().find(|(known, ..)| known == name) {
                        Some(known) => known.2 = words,
                        None => out.params.push((name.to_owned(), kind.to_owned(), words)),
                    }
                }
            }
            at = end;
            continue;
        }
        if let Some(hit) = DIRECTIVE.captures(bare) {
            let end = below(at + 1, indent);
            let inner = &lines[at + 1..end];
            match &hit[1] {
                "deprecated" | "versionremoved" => out.old = Some(plain(&joined(&format!("since {}:", hit[2].trim_end_matches(':')), inner))),
                "code-block" | "code" | "sourcecode" | "testcode" | "ipython" => if hit[2].is_empty() || hit[2].starts_with("py") || &hit[2] == "default" { example(&mut out.examples, inner) },
                "note" | "warning" | "important" | "caution" | "attention" | "tip" | "hint" => about.push(format!("\n{}\n", joined(&hit[2], inner))),
                _ => {}
            }
            at = end;
            continue;
        }
        // `!!! note "Title"` has its words below.
        if let Some(kind) = bare.strip_prefix("!!!").or(bare.strip_prefix("???")) {
            let end = below(at + 1, indent);
            if !kind.contains("Usage Documentation") && !kind.contains("example") {
                about.push(format!("\n{}\n", joined("", &lines[at + 1..end])));
            }
            at = end;
            continue;
        }
        if bare.starts_with(">>>") {
            let end = lines[at..].iter().position(|line| line.trim().is_empty()).map_or(lines.len(), |end| at + end);
            example(&mut out.examples, &lines[at..end]);
            at = end;
            continue;
        }
        if bare.starts_with("```") || bare.starts_with("~~~") {
            let end = lines[at + 1..].iter().position(|line| line.trim().starts_with(&bare[..3])).map_or(lines.len(), |end| at + 1 + end);
            let language = bare[3..].trim().to_lowercase();
            if language.is_empty() || language.starts_with("py") || language.starts_with("{") {
                example(&mut out.examples, &lines[at + 1..end]);
            }
            at = end + 1;
            continue;
        }
        if bare.ends_with("::") {
            let end = below(at + 1, indent);
            example(&mut out.examples, &lines[at + 1..end]);
            if now == Part::About && bare.len() > 2 {
                about.push(bare.trim_end_matches(':').to_owned());
            }
            at = end;
            continue;
        }
        match now {
            Part::Params if !bare.is_empty() => {
                // With a ruled title the entries stand on the left.
                let mut end = below(at + 1, indent);
                if bare.starts_with("* ") || bare.starts_with("- ") {
                    // Words of a list may go on right below its first line.
                    end = lines[at + 1..].iter().position(|line| line.trim().is_empty() || line.trim_start().starts_with(['*', '-'])).map_or(lines.len(), |end| at + 1 + end);
                }
                param(bare, &lines[at + 1..end], &mut out.params);
                at = end;
                continue;
            }
            Part::Raises if !bare.is_empty() => {
                let end = below(at + 1, indent);
                raises.push(joined(bare, &lines[at + 1..end]));
                at = end;
                continue;
            }
            Part::Returns if !bare.is_empty() => returns.push(bare.to_owned()),
            Part::Examples if !bare.is_empty() => {
                let end = lines[at..].iter().position(|line| line.trim().is_empty()).map_or(lines.len(), |end| at + end);
                // A sentence between two of them is none.
                if end > at + 1 || !bare.ends_with([':', '.']) {
                    example(&mut out.examples, &lines[at..end]);
                }
                at = end;
                continue;
            }
            Part::About if CALL.is_match(bare) && about.iter().all(|line| line.is_empty()) => example(&mut out.examples, &lines[at..=at]),
            Part::About => about.push(bare.to_owned()),
            _ => {}
        }
        at += 1;
    }
    out.about = plain(&about.join("\n"));
    out.returns = plain(&returns.join(" "));
    if !raises.is_empty() {
        out.about.push_str(&format!("\n\n# Errors\n\n{}", plain(&raises.join("; "))));
    }
    out.params.iter_mut().for_each(|(_, _, words)| *words = plain(words));
    out
}

/// One parameter: `name (int, optional): words`, `name : int`, `* **name** - words`.
fn param(first: &str, rest: &[&str], out: &mut Vec<(String, String, String)>) {
    static GOOGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[*-]?\s*`{0,2}(\*{0,2}\w+)`{0,2}\s*(?:\(([^)]*(?:\([^)]*\)[^)]*)*)\))?\s*:(?:\s+(.*))?$").expect("a valid pattern"));
    static LISTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[*-]\s+(?:\*\*|`)(\*{0,2}\w+)(?:\*\*|`)\s*(?:[-:]|--)?\s*(.*)$").expect("a valid pattern"));
    static NUMPY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^((?:\*{0,2}\w+)(?:\s*,\s*\*{0,2}\w+)*)\s*(?: : ?(.*)|:\s*)?$").expect("a valid pattern"));
    let mut add = |name: &str, kind: &str, words: String| out.push((name.trim().trim_start_matches('*').to_owned(), kind.trim().to_owned(), words));
    if let Some(hit) = LISTED.captures(first) {
        add(&hit[1], "", joined(hit.get(2).map_or("", |words| words.as_str()).trim_start_matches("*(optional)*"), rest));
    } else if let Some(hit) = NUMPY.captures(first).filter(|_| !rest.iter().all(|line| line.trim().is_empty()) || first.contains(" : ")) {
        hit[1].split(',').for_each(|name| add(name, hit.get(2).map_or("", |kind| kind.as_str()), joined("", rest)));
    } else if let Some(hit) = GOOGLE.captures(first) {
        add(&hit[1], hit.get(2).map_or("", |kind| kind.as_str()), joined(hit.get(3).map_or("", |words| words.as_str()), rest));
    }
}

fn joined(first: &str, rest: &[&str]) -> String {
    let mut out = first.trim().to_owned();
    for line in rest.iter().map(|line| line.trim()).filter(|line| !line.is_empty() && !line.starts_with(".. ")) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

fn example(out: &mut Vec<String>, lines: &[&str]) {
    let from = lines.iter().position(|line| !line.trim().is_empty() && !line.trim().starts_with(':')).unwrap_or(lines.len());
    let least = lines[from..].iter().filter(|line| !line.trim().is_empty()).map(|line| deep(line)).min().unwrap_or(0);
    let text = lines[from..].iter().map(|line| line.get(least..).unwrap_or_default().trim_end()).collect::<Vec<_>>().join("\n");
    if !text.trim().is_empty() {
        out.push(text.trim_end().to_owned());
    }
}

/// Markup of Sphinx as Markdown: `` :class:`~a.b.C` `` is only `C`.
pub fn plain(text: &str) -> String {
    static ROLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":(?:\w+:)*\w+:`([^`]*)`").expect("a valid pattern"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`<]+?)\s*<[^>`]*>`_{1,2}").expect("a valid pattern"));
    let text = ROLE.replace_all(text, |hit: &regex::Captures| {
        let inner = hit[1].split('<').next().unwrap_or_default().trim();
        format!("`{}`", inner.strip_prefix('~').map_or(inner, |path| path.rsplit('.').next().unwrap_or(path)).trim_start_matches(['.', '!']))
    });
    LINK.replace_all(&text, "$1").replace("``", "`").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(doc: &Doc) -> Vec<String> {
        doc.params.iter().map(|(name, kind, words)| format!("{name}|{kind}|{words}")).collect()
    }

    #[test]
    fn parameters_are_read_in_every_style() {
        let google = read(&clean("Sends it.\n\n    Longer words.\n\n    Args:\n        size (int, optional): How many\n            of them.\n        *args: The rest.\n\n    Returns:\n        A number.\n\n    Raises:\n        ValueError: When it is full.\n    "));
        assert_eq!(told(&google), ["size|int, optional|How many of them.", "args||The rest."]);
        assert_eq!((google.about.as_str(), google.returns.as_str()), ("Sends it.\n\nLonger words.\n\n# Errors\n\nValueError: When it is full.", "A number."));
        let numpy = read(&clean("Sends it.\n\n    Parameters\n    ----------\n    x, y : array_like\n        Where it is.\n    size : int\n        How many.\n\n    Returns\n    -------\n    out : ndarray\n\n    Examples\n    --------\n    >>> send(1)\n    2\n\n    "));
        assert_eq!(told(&numpy), ["x|array_like|Where it is.", "y|array_like|Where it is.", "size|int|How many."]);
        assert_eq!(numpy.examples, [">>> send(1)\n2"]);
        let sphinx = read("Sends a :class:`~shop.Cart`.\n\n:param int size: How ``many``\n    of them.\n:param name: Whose.\n:type name: str\n:returns: A number.\n\n.. deprecated:: 2.1\n    Use :func:`post`.\n");
        assert_eq!(told(&sphinx), ["size|int|How `many` of them.", "name|str|Whose."]);
        assert_eq!((sphinx.about.as_str(), sphinx.old.as_deref()), ("Sends a `Cart`.", Some("since 2.1: Use `post`.")));
        let listed = read("Sends it.\n\n**Parameters:**\n\n* **size** - *(optional)* How many.\n* **name** - Whose.\n\nUsage:\n\n```python\n>>> send(1)\n```\n");
        assert_eq!((told(&listed), listed.examples.len()), (vec!["size||How many.".into(), "name||Whose.".into()], 1));
    }
}
