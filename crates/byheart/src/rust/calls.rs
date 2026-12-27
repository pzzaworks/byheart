//! Reads what stands in the call of a macro whose rules are not known here, or
//! are too much for this reader. Most of these take functions and types nearly
//! as one writes them, so what they declare can be told without running them.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::parse::discouraged::Speculative;
use syn::parse::{Parse, ParseStream, Parser};
use syn::{Attribute, ImplItem, Item, Signature, Token, TraitItem, Visibility, token};

/// A function of which only the head counts.
pub struct Bare {
    attrs: Vec<Attribute>,
    vis: Visibility,
    sig: Signature,
    /// It has a body, or something in place of one.
    full: bool,
}

/// What stands in an `impl` or in a trait.
pub trait Body: Parse {
    /// The macro that this is a call of.
    fn call(&self) -> Option<&syn::Macro>;
    /// What the parser could not make sense of, such as a method without a body.
    fn loose(&self) -> Option<&TokenStream>;
    fn attrs(&mut self) -> Option<&mut Vec<Attribute>>;
    fn bare(bare: Bare) -> Self;
}

impl Body for ImplItem {
    fn call(&self) -> Option<&syn::Macro> {
        if let Self::Macro(call) = self { Some(&call.mac) } else { None }
    }

    fn loose(&self) -> Option<&TokenStream> {
        if let Self::Verbatim(tokens) = self { Some(tokens) } else { None }
    }

    fn attrs(&mut self) -> Option<&mut Vec<Attribute>> {
        match self {
            Self::Const(item) => Some(&mut item.attrs),
            Self::Fn(item) => Some(&mut item.attrs),
            Self::Type(item) => Some(&mut item.attrs),
            Self::Macro(item) => Some(&mut item.attrs),
            _ => None,
        }
    }

    fn bare(Bare { attrs, vis, sig, .. }: Bare) -> Self {
        Self::Fn(syn::ImplItemFn { attrs, vis, defaultness: None, sig, block: empty() })
    }
}

impl Body for TraitItem {
    fn call(&self) -> Option<&syn::Macro> {
        if let Self::Macro(call) = self { Some(&call.mac) } else { None }
    }

    fn loose(&self) -> Option<&TokenStream> {
        if let Self::Verbatim(tokens) = self { Some(tokens) } else { None }
    }

    fn attrs(&mut self) -> Option<&mut Vec<Attribute>> {
        match self {
            Self::Const(item) => Some(&mut item.attrs),
            Self::Fn(item) => Some(&mut item.attrs),
            Self::Type(item) => Some(&mut item.attrs),
            Self::Macro(item) => Some(&mut item.attrs),
            _ => None,
        }
    }

    fn bare(Bare { attrs, sig, full, .. }: Bare) -> Self {
        Self::Fn(syn::TraitItemFn { attrs, sig, default: full.then(empty), semi_token: (!full).then(Default::default) })
    }
}

fn empty() -> syn::Block {
    syn::Block { brace_token: Default::default(), stmts: Vec::new() }
}

/// Says where the head of a function ends: at its body, or at what a macro has
/// in place of one, as in `fn len(&self) -> usize = count;`.
#[derive(Default)]
struct Head {
    /// How many `<` are open. `Item = u8` in them ends nothing.
    deep: usize,
    /// The mark before this one, for `->`.
    last: char,
    bounds: bool,
}

impl Head {
    fn ends(&mut self, token: &TokenTree) -> bool {
        let last = std::mem::take(&mut self.last);
        match token {
            TokenTree::Punct(mark) => {
                self.last = mark.as_char();
                match mark.as_char() {
                    '<' => self.deep += 1,
                    '>' if last != '-' && last != '=' => self.deep = self.deep.saturating_sub(1),
                    ';' => return true,
                    '=' => return self.deep == 0,
                    ',' => return self.deep == 0 && !self.bounds,
                    _ => {}
                }
            }
            TokenTree::Ident(word) if word == "where" => self.bounds = true,
            TokenTree::Group(group) => return self.deep == 0 && group.delimiter() == Delimiter::Brace,
            _ => {}
        }
        false
    }
}

fn bare(input: ParseStream) -> syn::Result<Bare> {
    let attrs = input.call(Attribute::parse_outer)?;
    let vis = input.parse()?;
    let mut head = Head::default();
    let mut tokens = TokenStream::new();
    while !input.is_empty() {
        let ahead = input.fork();
        let token: TokenTree = ahead.parse()?;
        if head.ends(&token) {
            break;
        }
        input.advance_to(&ahead);
        tokens.extend([token]);
    }
    let sig = syn::parse2(tokens)?;
    let full = !input.is_empty() && !input.peek(Token![;]) && !input.peek(Token![,]);
    if input.peek(Token![=>]) {
        input.parse::<Token![=>]>()?;
    }
    // Functions inside a body are its own business.
    if input.peek(token::Brace) {
        input.parse::<TokenTree>()?;
    }
    Ok(Bare { attrs, vis, sig, full })
}

/// The functions in these tokens, also those in a block, as `delegate!` has
/// them: `to self.inner { pub fn len(&self) -> usize; }`.
pub fn functions(tokens: TokenStream) -> Vec<Bare> {
    fn all(input: ParseStream) -> syn::Result<Vec<Bare>> {
        let mut out = Vec::new();
        while !input.is_empty() {
            if input.peek(Token![#]) || input.peek(Token![pub]) || input.peek(Token![fn]) || input.peek(Token![const]) || input.peek(Token![async]) || input.peek(Token![unsafe]) || input.peek(Token![extern]) {
                let ahead = input.fork();
                if let Ok(found) = bare(&ahead) {
                    input.advance_to(&ahead);
                    out.push(found);
                    continue;
                }
            }
            if let TokenTree::Group(group) = input.parse()? {
                out.extend(functions(group.stream()));
            }
        }
        Ok(out)
    }
    all.parse2(tokens).unwrap_or_default()
}

/// The whole items in these tokens, whatever stands between them.
pub fn items(tokens: TokenStream) -> Vec<Item> {
    let all = |input: ParseStream| {
        let mut out = Vec::new();
        while !input.is_empty() {
            let word = input.fork().call(syn::Ident::parse_any).map(|word| word.to_string()).unwrap_or_default();
            let begins = input.peek(Token![#]) || input.peek2(Token![!]) || ["pub", "struct", "enum", "union", "trait", "fn", "type", "const", "static", "impl", "mod", "use", "unsafe", "async", "extern"].contains(&word.as_str());
            if begins {
                let ahead = input.fork();
                if let Some(item) = ahead.parse::<Item>().ok().filter(|item| !matches!(item, Item::Verbatim(_))) {
                    input.advance_to(&ahead);
                    out.push(item);
                    continue;
                }
                let ahead = input.fork();
                if let Ok(item) = block(&ahead) {
                    input.advance_to(&ahead);
                    out.push(item);
                    continue;
                }
                let ahead = input.fork();
                if let Ok(Bare { attrs, vis, sig, .. }) = bare(&ahead) {
                    input.advance_to(&ahead);
                    out.push(Item::Fn(syn::ItemFn { attrs, vis, sig, block: Box::new(empty()) }));
                    continue;
                }
            }
            input.parse::<TokenTree>()?;
        }
        Ok(out)
    };
    all.parse2(tokens).unwrap_or_default()
}

/// An `impl` or a trait whose inside is not plain Rust.
fn block(input: ParseStream) -> syn::Result<Item> {
    let mut head = Head::default();
    let mut tokens = TokenStream::new();
    loop {
        let token: TokenTree = input.parse()?;
        match token {
            TokenTree::Group(group) if head.deep == 0 && group.delimiter() == Delimiter::Brace => {
                tokens.extend([TokenTree::Group(proc_macro2::Group::new(Delimiter::Brace, TokenStream::new()))]);
                let mut item: Item = syn::parse2(tokens)?;
                match &mut item {
                    Item::Impl(item) => item.items = functions(group.stream()).into_iter().map(Body::bare).collect(),
                    Item::Trait(item) => item.items = functions(group.stream()).into_iter().map(Body::bare).collect(),
                    _ => return Err(input.error("neither of them")),
                }
                return Ok(item);
            }
            token if !matches!(token, TokenTree::Group(_)) && head.ends(&token) => return Err(input.error("no block")),
            token => tokens.extend([token]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust::print::signature;

    #[test]
    fn heads_are_read_from_any_call() {
        let call = "self.inner; /// How long it is.\n #[inline] pub fn len(&self) -> usize; pub fn add<T: Into<u8>>(&mut self, one: T) -> Result<(), E> where T: Iterator<Item = u8>, E: X = push;
            fn quiet() => { fn inside() {} } pub const fn empty() -> Self { Self } pub async unsafe fn go() => self.go_(|| 1).map(X::y); pub const ONE: u8 = 1; #[into] to self.other { pub fn deep(&self) -> fn(u8) -> u8; }";
        let found = functions(call.parse().unwrap());
        let heads: Vec<String> = found.iter().map(|one| signature(&one.sig)).collect();
        assert_eq!(heads, ["fn len(&self) -> usize", "fn add<T: Into<u8>>(&mut self, one: T) -> Result<(), E> where T: Iterator<Item = u8>, E: X", "fn quiet()", "const fn empty() -> Self", "async unsafe fn go()", "fn deep(&self) -> fn(u8) -> u8"]);
        assert_eq!(found[0].attrs.len(), 2);
        assert!(matches!(found[2].vis, Visibility::Inherited) && matches!(found[5].vis, Visibility::Public(_)));
    }

    #[test]
    fn whole_items_are_read_between_other_words() {
        let call = "name = One; pub struct One { pub a: u8 } with pub fn make() -> One = other; impl One { pub fn a(&self) -> u8 = a; } pub struct Half: u8 { const A = 1; } inner! { fn b() {} } pub enum Two { A }";
        let kinds: Vec<&str> = items(call.parse().unwrap()).iter().map(|item| match item {
            Item::Struct(_) => "struct",
            Item::Fn(_) => "fn",
            Item::Impl(item) if item.items.len() == 1 => "impl",
            Item::Macro(_) => "macro",
            Item::Enum(_) => "enum",
            _ => "other",
        }).collect();
        assert_eq!(kinds, ["struct", "fn", "impl", "macro", "enum"]);
    }
}
