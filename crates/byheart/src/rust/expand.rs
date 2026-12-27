//! Expands the `macro_rules!` that a crate declares its own items with, such
//! as `cfg_rt! { pub mod runtime; }`. Without that, half of some crates would
//! be missing, and nobody would hear that the other half needs a feature.

use std::collections::HashMap;

use proc_macro2::{Delimiter, Group, Ident, Punct, TokenStream, TokenTree};
use quote::ToTokens;
use syn::parse::{ParseStream, Parser};

/// A part of a pattern, or of what is written in its place.
enum Part {
    Token(TokenTree),
    Group(Delimiter, Vec<Part>, proc_macro2::Span),
    /// `$name:kind`, or `$name` without a kind.
    Name(String, String),
    /// `$( ... ),*`
    Many(Vec<Part>, Vec<TokenTree>, char),
}

enum Bound {
    One(TokenStream),
    Many(Vec<Bound>),
}

type Names = HashMap<String, Bound>;

/// The arms of a macro: what each takes, and what it writes.
pub fn arms(rules: TokenStream) -> Vec<(TokenStream, TokenStream)> {
    let mut out = Vec::new();
    let mut takes = None;
    for token in rules {
        if let TokenTree::Group(group) = token {
            match takes.take() {
                None => takes = Some(group.stream()),
                Some(before) => out.push((before, group.stream())),
            }
        }
    }
    out
}

/// What a macro with these rules writes for this input.
pub fn expand(rules: TokenStream, input: &TokenStream) -> Option<TokenStream> {
    arms(rules).into_iter().find_map(|(takes, gives)| {
        let takes = parts(takes, true);
        let match_all = |input: ParseStream| {
            let mut names = Names::new();
            take(&takes, input, &mut names)?;
            if input.is_empty() { Ok(names) } else { Err(input.error("more than the pattern has")) }
        };
        let names = match_all.parse2(input.clone()).ok()?;
        let mut out = TokenStream::new();
        give(&parts(gives, false), &names, &mut Vec::new(), &mut out)?;
        Some(out)
    })
}

fn parts(tokens: TokenStream, pattern: bool) -> Vec<Part> {
    let mut out = Vec::new();
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(mark) if mark.as_char() == '$' => match tokens.next() {
                Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis => {
                    let often = |token: &TokenTree| matches!(token, TokenTree::Punct(mark) if matches!(mark.as_char(), '*' | '+' | '?')).then(|| token.to_string().chars().next()).flatten();
                    // What stands between two rounds may be two marks, as in `::`.
                    let mut between = Vec::new();
                    let mut count = '*';
                    for token in tokens.by_ref() {
                        if let Some(found) = often(&token) {
                            count = found;
                            break;
                        }
                        between.push(token);
                    }
                    out.push(Part::Many(parts(group.stream(), pattern), between, count));
                }
                Some(TokenTree::Ident(name)) if name == "crate" => out.push(Part::Token(TokenTree::Ident(name))),
                Some(TokenTree::Ident(name)) => {
                    let mut kind = String::new();
                    if pattern && matches!(tokens.peek(), Some(TokenTree::Punct(mark)) if mark.as_char() == ':') {
                        tokens.next();
                        kind = tokens.next().map(|kind| kind.to_string()).unwrap_or_default();
                    }
                    out.push(Part::Name(name.to_string(), kind));
                }
                Some(other) => out.extend([Part::Token(TokenTree::Punct(mark)), Part::Token(other)]),
                None => out.push(Part::Token(TokenTree::Punct(mark))),
            },
            TokenTree::Group(group) => out.push(Part::Group(group.delimiter(), parts(group.stream(), pattern), group.span())),
            other => out.push(Part::Token(other)),
        }
    }
    out
}

fn next(input: ParseStream) -> syn::Result<TokenTree> {
    input.step(|cursor| cursor.token_tree().ok_or_else(|| cursor.error("nothing left")))
}

fn same(a: &TokenTree, b: &TokenTree) -> bool {
    match (a, b) {
        (TokenTree::Punct(a), TokenTree::Punct(b)) => a.as_char() == b.as_char(),
        (TokenTree::Group(_), _) | (_, TokenTree::Group(_)) => false,
        _ => a.to_string() == b.to_string(),
    }
}

fn take(parts: &[Part], input: ParseStream, names: &mut Names) -> syn::Result<()> {
    for part in parts {
        match part {
            Part::Token(wanted) => {
                if !same(wanted, &next(input)?) {
                    return Err(input.error("another token"));
                }
            }
            Part::Group(delimiter, inner, _) => {
                let TokenTree::Group(group) = next(input)? else { return Err(input.error("no group")) };
                if group.delimiter() != *delimiter {
                    return Err(input.error("another bracket"));
                }
                let whole = |input: ParseStream| {
                    take(inner, input, names)?;
                    if input.is_empty() { Ok(()) } else { Err(input.error("more than the pattern has")) }
                };
                whole.parse2(group.stream())?;
            }
            Part::Name(name, kind) => {
                names.insert(name.clone(), Bound::One(fragment(kind, input)?));
            }
            Part::Many(inner, between, count) => {
                let mut rounds: Vec<Names> = Vec::new();
                while !input.is_empty() {
                    let ahead = input.fork();
                    let mut round = Names::new();
                    let comma = |ahead: ParseStream| rounds.is_empty() || between.iter().all(|mark| next(ahead).is_ok_and(|token| same(mark, &token)));
                    let from = ahead.cursor();
                    if !comma(&ahead) || take(inner, &ahead, &mut round).is_err() || from == ahead.cursor() {
                        break;
                    }
                    syn::parse::discouraged::Speculative::advance_to(input, &ahead);
                    rounds.push(round);
                    if *count == '?' {
                        break;
                    }
                }
                if *count == '+' && rounds.is_empty() {
                    return Err(input.error("at least one"));
                }
                let mut all = Vec::new();
                named(inner, &mut all);
                for name in all {
                    let list = rounds.iter_mut().filter_map(|round| round.remove(&name)).collect();
                    names.insert(name, Bound::Many(list));
                }
            }
        }
    }
    Ok(())
}

/// The names that a part of a pattern gives.
fn named(parts: &[Part], out: &mut Vec<String>) {
    for part in parts {
        match part {
            Part::Name(name, _) => out.push(name.clone()),
            Part::Group(_, inner, _) | Part::Many(inner, ..) => named(inner, out),
            Part::Token(_) => {}
        }
    }
}

fn fragment(kind: &str, input: ParseStream) -> syn::Result<TokenStream> {
    fn read<T: syn::parse::Parse + ToTokens>(input: ParseStream) -> syn::Result<TokenStream> {
        Ok(input.parse::<T>()?.into_token_stream())
    }
    match kind {
        "item" => read::<syn::Item>(input),
        "ident" => Ok(input.call(<Ident as syn::ext::IdentExt>::parse_any)?.into_token_stream()),
        "ty" => read::<syn::Type>(input),
        "path" => read::<syn::Path>(input),
        "expr" | "expr_2021" => read::<syn::Expr>(input),
        "literal" => read::<syn::Lit>(input),
        "lifetime" => read::<syn::Lifetime>(input),
        "vis" => read::<syn::Visibility>(input),
        "meta" => read::<syn::Meta>(input),
        "block" => read::<syn::Block>(input),
        "stmt" => read::<syn::Stmt>(input),
        "pat" => Ok(input.call(syn::Pat::parse_multi_with_leading_vert)?.into_token_stream()),
        "pat_param" => Ok(input.call(syn::Pat::parse_single)?.into_token_stream()),
        // Only a lifetime is one of these in two tokens.
        "tt" if input.peek(syn::Lifetime) => read::<syn::Lifetime>(input),
        "tt" => Ok(next(input)?.into()),
        _ => Err(input.error("no such fragment")),
    }
}

/// What a name stands for in this round of each repetition around it.
fn bound<'a>(names: &'a Names, name: &str, rounds: &[usize]) -> Option<&'a Bound> {
    let mut found = names.get(name)?;
    for round in rounds {
        match found {
            Bound::One(_) => break,
            Bound::Many(list) => found = list.get(*round)?,
        }
    }
    Some(found)
}

fn give(parts: &[Part], names: &Names, rounds: &mut Vec<usize>, out: &mut TokenStream) -> Option<()> {
    for part in parts {
        match part {
            Part::Token(token) => out.extend([token.clone()]),
            Part::Group(delimiter, inner, span) => {
                let mut tokens = TokenStream::new();
                give(inner, names, rounds, &mut tokens)?;
                let mut group = Group::new(*delimiter, tokens);
                group.set_span(*span);
                out.extend([TokenTree::Group(group)]);
            }
            Part::Name(name, _) => match bound(names, name, rounds) {
                Some(Bound::One(tokens)) => out.extend(tokens.clone()),
                Some(Bound::Many(_)) => return None,
                // A macro that this one declares has names of its own.
                None => out.extend([TokenTree::Punct(Punct::new('$', proc_macro2::Spacing::Alone)), TokenTree::Ident(word(name))]),
            },
            Part::Many(inner, between, count) => {
                let mut all = Vec::new();
                named(inner, &mut all);
                let lengths = all.iter().filter_map(|name| match bound(names, name, rounds)? {
                    Bound::Many(list) => Some(list.len()),
                    Bound::One(_) => None,
                });
                let Some(length) = lengths.max() else {
                    // Nothing in it repeats here, so it belongs to a macro inside.
                    let mut tokens = TokenStream::new();
                    give(inner, names, rounds, &mut tokens)?;
                    out.extend([TokenTree::Punct(Punct::new('$', proc_macro2::Spacing::Alone)), TokenTree::Group(Group::new(Delimiter::Parenthesis, tokens))]);
                    out.extend(between.clone());
                    out.extend([TokenTree::Punct(Punct::new(*count, proc_macro2::Spacing::Alone))]);
                    continue;
                };
                for round in 0..length {
                    if round > 0 {
                        out.extend(between.clone());
                    }
                    rounds.push(round);
                    let done = give(inner, names, rounds, out);
                    rounds.pop();
                    done?;
                }
            }
        }
    }
    Some(())
}

/// Makes an identifier of any word.
fn word(name: &str) -> Ident {
    let here = proc_macro2::Span::call_site();
    name.strip_prefix("r#").map_or_else(|| Ident::new(name, here), |name| Ident::new_raw(name, here))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(rules: &str, input: &str) -> Option<String> {
        let plain = |text: String| text.parse::<TokenStream>().unwrap().to_string();
        expand(rules.parse().unwrap(), &input.parse().unwrap()).map(|out| plain(out.to_string()))
    }

    fn text(code: &str) -> Option<String> {
        Some(code.parse::<TokenStream>().unwrap().to_string())
    }

    #[test]
    fn a_macro_writes_what_its_rules_say() {
        let gate = "($($item:item)*) => { $( #[cfg(feature = \"x\")] $item )* }";
        assert_eq!(run(gate, "pub mod a; /// Doc.\n pub fn b() {}"), text("#[cfg(feature = \"x\")] pub mod a; #[cfg(feature = \"x\")] #[doc = \" Doc.\"] pub fn b() {}"));
        let error = "(Error: Sized $(+ $($super:ident)::+)*) => { pub trait Error: Sized $(+ $($super)::+)* {} }";
        assert_eq!(run(error, "Error: Sized + Debug + fmt::Display"), text("pub trait Error: Sized + Debug + fmt::Display {}"));
        let list = "($(#[$meta:meta])* $vis:vis struct $name:ident { $($field:ident : $ty:ty),* $(,)? }) => { $(#[$meta])* $vis struct $name { $($vis $field: Option<$ty>,)* } }";
        assert_eq!(run(list, "#[derive(Clone)] pub struct A { b: Vec<u8>, c: u8, }"), text("#[derive(Clone)] pub struct A { pub b: Option<Vec<u8> >, pub c: Option<u8>, }"));
        assert_eq!(run(list, "struct A {}"), text("struct A {}"));
        assert_eq!(run(list, "enum A {}"), None);
        // Each arm has its turn, and a macro inside keeps its own names.
        let two = "(a) => { fn a() {} }; ($($rest:tt)*) => { macro_rules! inner { ($e:expr) => { $e }; ($($t:tt),*) => {} } }";
        assert_eq!(run(two, "a"), text("fn a() {}"));
        assert_eq!(run(two, "b c"), text("macro_rules! inner { ($e:expr) => { $e }; ($($t:tt),*) => {} }"));
    }
}
