//! `#[cfg(...)]`: what has to be on before the compiler sees an item.

use proc_macro2::{Delimiter, TokenStream, TokenTree};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cfg {
    Feature(String),
    /// Anything else, as it is written: `unix`, `target_os = "linux"`.
    Flag(String),
    All(Vec<Cfg>),
    Any(Vec<Cfg>),
    Not(Box<Cfg>),
}

/// These are for the documentation and the tests of the crate itself.
const OWN: &[&str] = &["test", "doc", "docsrs", "doctest", "rustdoc", "miri", "loom", "fuzzing", "doc_cfg"];

impl Cfg {
    /// Reads what stands in the brackets of a `cfg`.
    pub fn read(tokens: TokenStream) -> Option<Self> {
        let mut parts = split(tokens).into_iter();
        let one = parts.next()?;
        parts.next().is_none().then(|| Self::one(&one))?
    }

    /// Reads `cfg(unix)`, as a manifest has it. The name of a target is none.
    pub fn of_target(target: &str) -> Option<Self> {
        Self::read(target.trim().strip_prefix("cfg(")?.strip_suffix(')')?.parse().ok()?)
    }

    fn one(tokens: &[TokenTree]) -> Option<Self> {
        let TokenTree::Ident(name) = tokens.first()? else { return None };
        let name = name.to_string();
        match tokens.get(1) {
            Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis => {
                let inner = split(group.stream());
                let mut inner: Vec<Self> = inner.iter().map(|part| Self::one(part)).collect::<Option<_>>()?;
                match name.as_str() {
                    "all" => Some(Self::All(inner)),
                    "any" => Some(Self::Any(inner)),
                    "not" => inner.pop().map(|one| Self::Not(Box::new(one))),
                    _ => Some(Self::Flag(name)),
                }
            }
            Some(TokenTree::Punct(_)) => {
                let value = tokens.get(2)?.to_string();
                if name == "feature" { Some(Self::Feature(value.trim_matches('"').to_owned())) } else { Some(Self::Flag(format!("{name} = {value}"))) }
            }
            _ => match name.as_str() {
                "true" => Some(Self::All(Vec::new())),
                "false" => Some(Self::Any(Vec::new())),
                _ => Some(Self::Flag(name)),
            },
        }
    }

    /// Takes out what is only for the crate's own tests and documentation.
    /// `All` of nothing always holds, and `Any` of nothing never does.
    pub fn plain(self) -> Self {
        match self {
            Self::Flag(name) if OWN.contains(&name.as_str()) => Self::Any(Vec::new()),
            Self::Not(inner) => match inner.plain() {
                Self::Any(list) if list.is_empty() => Self::All(list),
                Self::All(list) if list.is_empty() => Self::Any(list),
                Self::Not(inner) => *inner,
                other => Self::Not(Box::new(other)),
            },
            Self::All(list) => {
                let mut out: Vec<Self> = Vec::new();
                for part in list.into_iter().map(Self::plain) {
                    match part {
                        Self::Any(list) if list.is_empty() => return Self::Any(list),
                        Self::All(list) => list.into_iter().for_each(|part| if !out.contains(&part) { out.push(part) }),
                        part => if !out.contains(&part) { out.push(part) },
                    }
                }
                if out.len() == 1 { out.remove(0) } else { Self::All(out) }
            }
            Self::Any(list) => {
                let mut out: Vec<Self> = Vec::new();
                for part in list.into_iter().map(Self::plain) {
                    match part {
                        Self::All(list) if list.is_empty() => return Self::All(list),
                        Self::Any(list) => list.into_iter().for_each(|part| if !out.contains(&part) { out.push(part) }),
                        part => if !out.contains(&part) { out.push(part) },
                    }
                }
                if out.len() == 1 { out.remove(0) } else { Self::Any(out) }
            }
            other => other,
        }
    }

    pub fn never(&self) -> bool {
        matches!(self, Self::Any(list) if list.is_empty())
    }

    pub fn always(&self) -> bool {
        matches!(self, Self::All(list) if list.is_empty())
    }

    /// Whether it holds on this machine, or `None` when only a build can tell.
    pub fn holds(&self, feature: &dyn Fn(&str) -> bool) -> Option<bool> {
        match self {
            Self::Feature(name) => Some(feature(name)),
            Self::Flag(name) => here(name),
            Self::Not(inner) => inner.holds(feature).map(|holds| !holds),
            Self::All(list) => {
                let parts: Vec<Option<bool>> = list.iter().map(|part| part.holds(feature)).collect();
                if parts.contains(&Some(false)) { Some(false) } else { parts.into_iter().collect::<Option<Vec<_>>>().map(|_| true) }
            }
            Self::Any(list) => {
                let parts: Vec<Option<bool>> = list.iter().map(|part| part.holds(feature)).collect();
                if parts.contains(&Some(true)) { Some(true) } else { parts.into_iter().collect::<Option<Vec<_>>>().map(|_| false) }
            }
        }
    }

    /// The same, when nothing is set that has to be set by hand. That is how most
    /// projects are built, and how a new compiler has it.
    pub fn likely(&self, feature: &dyn Fn(&str) -> bool) -> bool {
        match self {
            Self::Feature(name) => feature(name),
            Self::Flag(name) => here(name).unwrap_or(false),
            Self::Not(inner) => !inner.likely(feature),
            Self::All(list) => list.iter().all(|part| part.likely(feature)),
            Self::Any(list) => list.iter().any(|part| part.likely(feature)),
        }
    }

    /// The features in it that would have to be on.
    pub fn features<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Self::Feature(name) => if !out.contains(&name.as_str()) { out.push(name) },
            Self::All(list) | Self::Any(list) => list.iter().for_each(|part| part.features(out)),
            Self::Flag(_) | Self::Not(_) => {}
        }
    }

    /// In words, for a reader who knows Cargo.
    pub fn said(&self) -> String {
        let list = |list: &[Self], word: &str| list.iter().map(|part| if matches!(part, Self::All(_) | Self::Any(_)) { format!("({})", part.said()) } else { part.said() }).collect::<Vec<_>>().join(word);
        match self {
            Self::Feature(name) => format!("feature `{name}`"),
            Self::Flag(name) => format!("cfg({name})"),
            Self::Not(inner) => format!("not {}", inner.said()),
            Self::All(parts) => list(parts, " and "),
            Self::Any(parts) => list(parts, " or "),
        }
    }
}

/// The parts between the commas.
fn split(tokens: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut out: Vec<Vec<TokenTree>> = vec![Vec::new()];
    for token in tokens {
        if matches!(&token, TokenTree::Punct(mark) if mark.as_char() == ',') {
            out.push(Vec::new());
        } else if let Some(last) = out.last_mut() {
            last.push(token);
        }
    }
    out.retain(|part| !part.is_empty());
    out
}

/// What the compiler sets by itself on this machine. A flag that a build script
/// or `RUSTFLAGS` sets is not known.
fn here(flag: &str) -> Option<bool> {
    use std::env::consts::{ARCH, FAMILY, OS};
    let (name, value) = flag.split_once(" = ").map_or((flag, ""), |(name, value)| (name, value.trim_matches('"')));
    match name {
        "unix" | "windows" => Some(name == FAMILY),
        "target_os" => Some(value == OS),
        "target_family" => Some(value == FAMILY),
        "target_vendor" => Some((value == "apple") == (OS == "macos") && matches!(value, "apple" | "unknown" | "pc")),
        "target_arch" => Some(value == ARCH),
        "target_pointer_width" => Some(value == usize::BITS.to_string()),
        "target_endian" => Some((value == "little") == cfg!(target_endian = "little")),
        "target_has_atomic" => Some(value != "128"),
        "panic" => Some(value == "unwind"),
        "proc_macro" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Cfg {
        Cfg::read(text.parse().unwrap()).unwrap().plain()
    }

    #[test]
    fn conditions_are_read_and_said() {
        let of = |text: &str, on: &[&str]| read(text).holds(&|name| on.contains(&name));
        assert_eq!([of("feature = \"a\"", &["a"]), of("feature = \"a\"", &[]), of("not(feature = \"a\")", &[])], [Some(true), Some(false), Some(true)]);
        assert_eq!([of("all(feature = \"a\", odd)", &["a"]), of("all(feature = \"a\", odd)", &[]), of("any(feature = \"a\", odd)", &["a"])], [None, Some(false), Some(true)]);
        assert_eq!(read("all(any(all(doc, docsrs), windows), feature = \"net\")").said(), "cfg(windows) and feature `net`");
        assert!(read("any(test, doc)").never() && read("not(docsrs)").always());
        assert_eq!(read("any(feature = \"a\", all(feature = \"b\", unix))").said(), "feature `a` or (feature `b` and cfg(unix))");
        assert_eq!(Cfg::of_target("cfg(any(unix, windows))").unwrap().holds(&|_| false), Some(true));
        assert_eq!(Cfg::of_target("x86_64-pc-windows-msvc"), None);
    }
}
