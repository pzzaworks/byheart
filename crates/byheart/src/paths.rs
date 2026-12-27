//! The paths that Rust code writes, in a `use` and in the code itself.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::comments::Plain;

static USE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?use\s+(?:::)?([^;]*);").expect("a valid pattern"));
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$?(?:r#)?[A-Za-z_]\w*|[{},*]").expect("a valid pattern"));
static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_]\w*(?:::[A-Za-z_]\w*)+").expect("a valid pattern"));
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_]\w*").expect("a valid pattern"));
/// Names that come from above the file, which nobody sees in it.
static ABOVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?use\s+(?:super|crate)\b[^;]*\*").expect("a valid pattern"));

/// A path with the place of its last word. The first word may be a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub path: Vec<String>,
    /// Where the first word stands, and the last.
    pub from: usize,
    pub at: usize,
    /// The name that the code has for it from then on.
    pub called: Option<String>,
}

fn uses(plain: &Plain) -> impl Iterator<Item = (Range<usize>, Range<usize>)> {
    USE.captures_iter(&plain.code).filter_map(|hit| {
        let (all, tree) = (hit.get(0)?, hit.get(1)?);
        (!plain.quotes(all.end() - 1)).then(|| (all.range(), tree.range()))
    })
}

/// Every path that a `use` names. One that ends in `*` is told without it.
pub fn used(plain: &Plain) -> Vec<Written> {
    let mut out: Vec<Written> = Vec::new();
    for (_, tree) in uses(plain) {
        let text = &plain.code[tree.clone()];
        // The path so far, and what it was where each brace opened.
        let mut path: Vec<(String, usize)> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut renames = false;
        let mut told = false;
        let mut end = |path: &[(String, usize)], told: &mut bool, called: Option<String>| {
            let named: Vec<&(String, usize)> = path.iter().filter(|(word, _)| word != "self" || path[0].0 == "self").collect();
            // What a macro fills in may be any name.
            let open = named.iter().any(|(word, _)| word.starts_with('$'));
            if let (false, Some(first), Some(last)) = (*told || open, named.first(), named.last()) {
                out.push(Written { path: named.iter().map(|(word, _)| word.clone()).collect(), from: first.1, at: last.1, called: called.or_else(|| Some(last.0.clone())) });
            }
            *told = true;
        };
        for token in TOKEN.find_iter(text) {
            let at = tree.start + token.start();
            match token.as_str() {
                "{" => open.push(path.len()),
                "}" | "," => {
                    // Nothing stands between a last comma and the brace.
                    if path.len() > open.last().copied().unwrap_or(0) {
                        end(&path, &mut told, None);
                    }
                    path.truncate(open.last().copied().unwrap_or(0));
                    // What stands behind a closed brace belongs to the list around it.
                    told = token.as_str() == "}";
                    if told {
                        open.pop();
                    }
                }
                "*" => {
                    end(&path, &mut told, Some("*".to_owned()));
                }
                "as" => renames = true,
                word if renames => {
                    end(&path, &mut told, Some(word.to_owned()));
                    renames = false;
                }
                word => path.push((word.trim_start_matches("r#").to_owned(), at)),
            }
        }
        end(&path, &mut told, None);
    }
    out
}

/// The paths that stand in the code itself, such as `rand::random` in
/// `rand::random()`. Those that begin with a name which means something else
/// in this file are left out, as is everything where names come from above it.
pub fn inline(plain: &Plain) -> Vec<Written> {
    if ABOVE.is_match(&plain.code) {
        return Vec::new();
    }
    let ranges: Vec<Range<usize>> = uses(plain).map(|(all, _)| all).collect();
    let own = own(plain);
    let starts = |at: usize| !plain.code[..at].ends_with(|char: char| char.is_alphanumeric() || matches!(char, '_' | ':' | '.' | '$' | '\'' | '#'));
    let mut out = Vec::new();
    for hit in INLINE.find_iter(&plain.code).filter(|hit| starts(hit.start()) && !plain.quotes(hit.start()) && !ranges.iter().any(|range| range.contains(&hit.start()))) {
        let words: Vec<_> = WORD.find_iter(hit.as_str()).collect();
        let path: Vec<String> = words.iter().map(|word| word.as_str().to_owned()).collect();
        if path[0].starts_with(|char: char| char.is_ascii_lowercase()) && !own.contains(&path[0]) {
            out.push(Written { path, from: hit.start(), at: hit.start() + words[words.len() - 1].start(), called: None });
        }
    }
    out
}

/// The names that a file gives to things of its own or takes in, so that a path
/// which begins with one leads there and not into a crate.
pub fn own(plain: &Plain) -> Vec<String> {
    static MODULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)").expect("a valid pattern"));
    let modules = MODULE.captures_iter(&plain.code).map(|hit| hit[1].to_owned());
    let taken = used(plain).into_iter().filter(|one| one.path.len() > 1).filter_map(|one| one.called);
    modules.chain(taken).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claim::Language;
    use crate::comments::{Tags, read};

    fn said(list: &[Written]) -> Vec<String> {
        list.iter().map(|one| one.path.join("::")).collect()
    }

    #[test]
    fn every_path_of_a_use_is_told_whole() {
        let code = "use a::{self, b::{C as D, E}, f::*};\npub use g::H;\nuse alone;\n// use not::This;\nlet x = \"\nuse not::That;\n\";\nuse ::i::{j::K, l::{M,}, N, o::{*},};\nuse self::o::P;\nuse q::$name;\nuse $crate::r::{S, T};\n";
        let found = used(&read(code, Language::Rust, Tags::None));
        assert_eq!(said(&found), ["a", "a::b::C", "a::b::E", "a::f", "g::H", "alone", "i::j::K", "i::l::M", "i::N", "i::o", "self::o::P"]);
        assert_eq!(found.iter().map(|one| one.called.as_deref().unwrap()).collect::<Vec<_>>(), ["a", "D", "E", "*", "H", "alone", "K", "M", "N", "*", "P"]);
        assert!(found.iter().all(|one| code[one.at..].starts_with(one.path.last().unwrap()) && code[one.from..].starts_with(&one.path[0])));
    }

    #[test]
    fn a_path_in_the_code_begins_with_a_crate() {
        let code = "use std::fs;\nmod own;\nfn main() { rand::rngs::small(); fs::read(\"b::c\"); Vec::new(); self::x::y(); a.b::<c::D>(); $crate::z::Z; own::go(); }\n";
        assert_eq!(said(&inline(&read(code, Language::Rust, Tags::None))), ["rand::rngs::small", "self::x::y", "c::D"]);
        assert!(inline(&read(&format!("use super::*;\n{code}"), Language::Rust, Tags::None)).is_empty(), "it may come from above");
    }
}
