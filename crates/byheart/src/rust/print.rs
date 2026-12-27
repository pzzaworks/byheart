//! Writes Rust declarations as one would by hand, each on one line, with what
//! their attributes and doc comments say.

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{Attribute, Fields, Meta, Signature};

use super::gates::Cfg;
use super::tree::{World, conditions, metas, text_of};
use crate::answer::Line;
use crate::cargo::Package;
use crate::dated;

/// Words that a bracket or a mark stands apart from.
const APART: &[&str] = &["as", "async", "const", "dyn", "else", "extern", "for", "if", "impl", "in", "let", "match", "mut", "return", "static", "unsafe", "where", "move", "ref", "type", "use", "fn", "struct", "enum", "trait", "pub"];

/// Tokens as they are usually written, on one line.
pub fn tidy(tokens: impl ToTokens) -> String {
    let mut out = String::new();
    pour(tokens.into_token_stream(), &mut out);
    out
}

fn pour(tokens: TokenStream, out: &mut String) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut at = 0;
    // What came last decides how the next one stands beside it.
    let mut last = String::new();
    while at < tokens.len() {
        let (word, step) = match &tokens[at] {
            TokenTree::Punct(first) => {
                let mark = |more: usize| match tokens.get(at + more) {
                    Some(TokenTree::Punct(mark)) => Some(mark.as_char()),
                    _ => None,
                };
                let three: String = [Some(first.as_char()), mark(1), mark(2)].into_iter().map_while(|c| c).collect();
                let joint = first.spacing() == Spacing::Joint;
                match ["..=", "...", "::", "->", "=>", "..", "==", "!=", "<=", "&&", "||"].iter().find(|known| joint && three.starts_with(**known)) {
                    Some(known) => ((*known).to_owned(), known.len()),
                    None => (first.to_string(), 1),
                }
            }
            TokenTree::Group(_) => (String::new(), 1),
            other => (other.to_string(), 1),
        };
        let ends = |marks: &[&str]| marks.contains(&last.as_str());
        let name = !last.starts_with('\'') && last.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '"') && !APART.contains(&last.as_str());
        let value = name || ends(&[")", "]", ">"]);
        // Nothing stands apart from what opens, or from a mark before a name.
        let tight = last.is_empty() || ends(&["::", "<", "&", "'", "!", "#", "$", ".", "..", "..=", "?", "-1", "*1", "|1"]);
        match &tokens[at] {
            TokenTree::Group(group) => {
                let (open, close) = match group.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::Brace => ("{ ", " }"),
                    Delimiter::None => ("", ""),
                };
                let called = value && group.delimiter() != Delimiter::Brace || last == "!" || ends(&["pub", "fn"]) && group.delimiter() == Delimiter::Parenthesis;
                if !(tight || called) {
                    out.push(' ');
                }
                let mut inner = String::new();
                pour(group.stream(), &mut inner);
                // The comma of a list that took several lines goes, that of a
                // tuple with one part stays.
                if let Some(short) = inner.strip_suffix(',').filter(|short| called || short.contains(',')) {
                    inner = short.to_owned();
                }
                out.push_str(&if inner.is_empty() { format!("{}{}", open.trim(), close.trim()) } else { format!("{open}{inner}{close}") });
                last = if group.delimiter() == Delimiter::Bracket && last == "#" { "]#".into() } else { close.trim().to_owned() };
            }
            TokenTree::Punct(_) => {
                let word = word.as_str();
                let mut kept = word.to_owned();
                let space = match word {
                    "," | ";" | "." | ".." | "..=" | ":" => false,
                    "::" => !(tight || value),
                    // `for<'a> Fn(&'a T)`, but `impl X for <T as Y>::Z`.
                    "<" => !(tight || name || ends(&["impl", "use"]) || last == "for" && matches!(tokens.get(at + 1), Some(TokenTree::Punct(mark)) if mark.as_char() == '\'')),
                    ">" => false,
                    "?" | "!" => !(tight || value),
                    "-" | "*" | "|" => {
                        // As a sign it belongs to what follows.
                        if !value {
                            kept = format!("{word}1");
                        }
                        !tight
                    }
                    _ => !tight,
                };
                if word == ">" && out.ends_with(',') {
                    out.pop();
                }
                if space {
                    out.push(' ');
                }
                out.push_str(word);
                last = kept;
            }
            _ => {
                if !tight {
                    out.push(' ');
                }
                out.push_str(&word);
                // A lifetime is a mark and a name, and what follows is apart.
                last = if last == "'" { format!("{last}{word}") } else { word };
            }
        }
        at += step;
    }
}

/// The doc comment of something, in Markdown.
pub fn docs(world: &World, package: &Package, attrs: &[Attribute]) -> String {
    let mut out = String::new();
    for (meta, _) in metas(world, package, attrs) {
        let Meta::NameValue(pair) = meta else { continue };
        if !pair.path.is_ident("doc") {
            continue;
        }
        let text = match (&pair.value, text_of(&pair.value)) {
            (_, Some(text)) => text,
            (syn::Expr::Macro(call), _) if call.mac.path.is_ident("include_str") => {
                let near = world.place(syn::spanned::Spanned::span(&pair.path)).and_then(|(file, _)| Some(file.parent()?.join(call.mac.parse_body::<syn::LitStr>().ok()?.value())));
                near.and_then(|file| std::fs::read_to_string(file).ok()).unwrap_or_default()
            }
            _ => continue,
        };
        // `/** ... */` has a star before each line.
        let starred = text.contains('\n') && text.lines().skip(1).filter(|line| !line.trim().is_empty()).all(|line| line.trim_start().starts_with('*'));
        for line in text.split('\n') {
            let line = if starred { line.trim_start().trim_start_matches('*') } else { line };
            out.push_str(line.strip_prefix(' ').unwrap_or(line).trim_end());
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

/// What `#[deprecated]` says.
pub fn deprecated(world: &World, package: &Package, attrs: &[Attribute]) -> Option<String> {
    let (meta, _) = metas(world, package, attrs).into_iter().find(|(meta, _)| meta.path().is_ident("deprecated"))?;
    let advice = match meta {
        Meta::NameValue(pair) => text_of(&pair.value),
        Meta::List(list) => {
            let mut note = None;
            // An argument that is not known here is of no interest.
            let _ = list.parse_nested_meta(|meta| {
                let value: syn::Expr = meta.value()?.parse()?;
                if meta.path.is_ident("note") {
                    note = text_of(&value);
                }
                Ok(())
            });
            note
        }
        Meta::Path(_) => None,
    };
    Some(advice.and_then(|advice| dated::note(&advice)).map_or_else(|| "deprecated".into(), |advice| format!("deprecated: {advice}")))
}

/// What has to be said beside one part of a declaration: that it is out of
/// date, and what has to be on for it.
pub fn note(world: &World, at: usize, attrs: &[Attribute]) -> Option<String> {
    let krate = world.get(at);
    let gates = conditions(attrs).unwrap_or_default();
    let mut out: Vec<String> = gates.iter().filter_map(|cfg| gate(world, at, cfg)).collect();
    out.extend(deprecated(world, &krate.package, attrs));
    (!out.is_empty()).then(|| out.join("; "))
}

fn gate(world: &World, at: usize, cfg: &Cfg) -> Option<String> {
    let state = match world.holds(&world.get(at).package, cfg) {
        // What works here needs no word.
        Some(true) => return None,
        Some(false) => "OFF here",
        None if world.likely(&world.get(at).package, cfg) => return None,
        None => "not known here",
    };
    Some(format!("only with {}: {state}", cfg.said()))
}

/// The derives of a type, by the last part of their name.
pub fn derives(world: &World, package: &Package, attrs: &[Attribute]) -> Vec<(String, Option<Cfg>)> {
    let mut out = Vec::new();
    for (meta, when) in metas(world, package, attrs) {
        if let Meta::List(list) = meta
            && list.path.is_ident("derive")
        {
            let paths = list.parse_args_with(syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated).unwrap_or_default();
            out.extend(paths.iter().filter_map(|path| path.segments.last()).map(|part| (part.ident.to_string(), when.clone())));
        }
    }
    out
}

pub fn marked(world: &World, package: &Package, attrs: &[Attribute], name: &str) -> bool {
    metas(world, package, attrs).iter().any(|(meta, _)| meta.path().is_ident(name))
}

/// A line for something that has attributes of its own.
pub fn line(world: &World, at: usize, attrs: &[Attribute], name: &str, text: String) -> Line {
    let krate = world.get(at);
    let mut doc = docs(world, &krate.package, attrs);
    if doc.is_empty() {
        // `#[error("no such file")]` says what a variant means.
        doc = attrs.iter().filter(|attr| attr.path().is_ident("error")).find_map(|attr| if let Meta::List(list) = &attr.meta { list.tokens.clone().into_iter().next() } else { None }).filter(|token| matches!(token, TokenTree::Literal(_))).map(|text| format!("shown as {text}")).unwrap_or_default();
    }
    Line { text, doc, note: note(world, at, attrs), name: name.to_owned() }
}

/// A signature without what only its body needs to know, such as `mut`.
pub fn signature(sig: &Signature) -> String {
    let mut sig = sig.clone();
    for input in &mut sig.inputs {
        match input {
            syn::FnArg::Typed(input) => {
                input.attrs.clear();
                if let syn::Pat::Ident(name) = &mut *input.pat {
                    (name.mutability, name.by_ref) = (None, None);
                }
            }
            syn::FnArg::Receiver(input) => {
                input.attrs.clear();
                if input.reference.is_none() {
                    input.mutability = None;
                }
            }
        }
    }
    tidy(&sig)
}

/// The fields of a struct, with a word about those that are private.
pub fn fields(world: &World, at: usize, fields: &Fields, deep: &str) -> (Vec<Line>, usize) {
    let (mut out, mut private) = (Vec::new(), 0);
    for (place, field) in fields.iter().enumerate() {
        if !matches!(field.vis, syn::Visibility::Public(_)) {
            private += 1;
            continue;
        }
        let name = field.ident.as_ref().map_or_else(|| place.to_string(), ToString::to_string);
        out.push(line(world, at, &field.attrs, &name, format!("{deep}pub {name}: {},", tidy(&field.ty))));
    }
    (out, private)
}

/// One case of an enum, whose fields are all public.
pub fn variant(variant: &syn::Variant) -> String {
    let named = |field: &syn::Field| field.ident.as_ref().map(|name| format!("{name}: {}", tidy(&field.ty))).unwrap_or_else(|| tidy(&field.ty));
    let inner: Vec<String> = variant.fields.iter().map(named).collect();
    let value = variant.discriminant.as_ref().map(|(_, value)| format!(" = {}", tidy(value))).unwrap_or_default();
    match variant.fields {
        Fields::Named(_) => format!("{} {{ {} }}{value}", variant.ident, inner.join(", ")),
        Fields::Unnamed(_) => format!("{}({}){value}", variant.ident, inner.join(", ")),
        Fields::Unit => format!("{}{value}", variant.ident),
    }
}

/// The blocks of Rust in a doc comment, as they are shown to a reader.
pub fn examples(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open: Option<(bool, Vec<String>)> = None;
    for line in doc.lines() {
        let text = line.trim_start();
        if let Some(kind) = text.strip_prefix("```").or(text.strip_prefix("~~~")) {
            open = match open.take() {
                Some((rust, lines)) => {
                    if rust && lines.iter().any(|line| !line.trim().is_empty()) {
                        out.push(lines.join("\n").trim_matches('\n').to_owned());
                    }
                    None
                }
                None => {
                    let kinds: Vec<&str> = kind.split([',', ' ', '{', '}']).map(str::trim).filter(|kind| !kind.is_empty()).collect();
                    let rust = kinds.iter().all(|kind| ["rust", "no_run", "should_panic", "ignore", "edition2018", "edition2021", "edition2024"].contains(kind) || kind.starts_with("ignore-"));
                    Some((rust, Vec::new()))
                }
            };
        } else if let Some((_, lines)) = &mut open {
            // A hidden line that brings a name in is still needed.
            // `use a_part as whole` is for the crate's own tests.
            let hidden = text == "#" || text.starts_with("# ") && (!text.starts_with("# use ") || text.contains(" as "));
            if !hidden {
                lines.push(text.strip_prefix("# use ").map_or_else(|| line.replacen("## ", "# ", usize::from(text.starts_with("## "))), |rest| format!("use {rest}")));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_stand_as_one_writes_them() {
        for code in [
            "pub fn new(name: impl Into<Str>) -> Self",
            "fn f<'a, T: ?Sized + 'a, const N: usize>(self: &'a mut Self, x: &[T; N], y: *const u8) -> Result<Vec<(T, u8)>, Box<dyn Error + Send>> where T: for<'b> Fn(&'b str) -> bool, <T as Iterator>::Item: Clone",
            "pub(crate) type A<T = Vec<u8>> = ::std::result::Result<T, !>",
            "impl<T> From<T> for X<T>",
            "const X: i32 = -1 * (2 + 3)",
            "fn g((a, b): (u8, (u8,)), c: Option<fn(u8) -> !>) -> impl Future<Output = ()> + use<'_>",
            "$name => { vec![1, 2] }",
            "extern \"C\" fn(a: &dyn Any, ...)",
            "F: FnOnce() -> T + 'static, [u8]: Sized",
        ] {
            assert_eq!(tidy(code.parse::<TokenStream>().unwrap()), code);
        }
        let long = "fn f(\n  a: Vec<\n    u8,\n  >,\n  b: (u8,),\n) -> (\n  u8,\n  u8,\n)";
        assert_eq!(tidy(long.parse::<TokenStream>().unwrap()), "fn f(a: Vec<u8>, b: (u8,)) -> (u8, u8)");
        let sig: Signature = syn::parse_str("fn f(mut self, mut a: u8, &b: &u8)").unwrap();
        assert_eq!(signature(&sig), "fn f(self, a: u8, &b: &u8)");
    }

    #[test]
    fn examples_keep_what_they_need() {
        let doc = "Words.\n\n```\n# use a::B;\n# fn main() {\nlet b = B::new();\n## no\n# }\n```\n\n```text\nnot this\n```\n\n```rust,no_run\nrun();\n```\n";
        assert_eq!(examples(doc), ["use a::B;\nlet b = B::new();\n# no", "run();"]);
    }
}
