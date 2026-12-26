//! Splits a file of type declarations into what it declares, passes on and
//! takes in, by its brackets and words alone. No compiler is asked.

use std::ops::Range;

use crate::claim::Language;
use crate::comments::skip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    /// A string or a template.
    Text,
    /// `=>`, whose `>` closes nothing.
    Arrow,
    Mark(u8),
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: Kind,
    pub at: Range<usize>,
    /// The doc comment right before it.
    pub doc: Option<Range<usize>>,
    /// Whether a line begins with it.
    pub first: bool,
    /// For an opening mark, the token that closes it.
    pub pair: usize,
}

/// What something is a name for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Name(String),
    /// Everything a module exports: `* as ns`.
    Whole,
    /// `import B = A.B`.
    Path(Vec<String>),
}

/// A name that stands for something declared elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub what: What,
    pub from: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Function,
    Class,
    Interface,
    Type,
    Enum,
    Variable,
    Namespace,
    /// `declare module "x"`, also `declare global`.
    Module,
}

#[derive(Debug)]
pub struct Item {
    pub sort: Sort,
    pub name: String,
    pub exported: bool,
    pub default: bool,
    /// All of its tokens.
    pub all: Range<usize>,
    /// The token of its name.
    pub named: usize,
    /// Inside its braces, or behind the `=` or `:` of a type or a variable.
    pub body: Range<usize>,
    /// What stands in a namespace or a module.
    pub inner: Option<Scope>,
}

/// A file, a namespace or a module.
#[derive(Debug, Default)]
pub struct Scope {
    pub items: Vec<Item>,
    pub imports: Vec<Link>,
    pub exports: Vec<Link>,
    /// The modules behind `export *`.
    pub stars: Vec<String>,
    /// `export = name`.
    pub assigned: Option<String>,
    /// It says what it exports, so the rest is its own.
    pub explicit: bool,
}

#[derive(Debug, Clone)]
pub struct Member {
    /// Empty for a call signature.
    pub name: String,
    pub all: Range<usize>,
    /// Behind its name: the `?`, the parameters, the type.
    pub rest: Range<usize>,
    /// Private, protected or internal.
    pub hidden: bool,
}

/// A file with its tokens.
#[derive(Debug)]
pub struct Code {
    pub text: String,
    pub tokens: Vec<Token>,
    pub scope: Scope,
}

fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

/// The end of the template that opens at `at`. Its holes may hold others.
fn template(bytes: &[u8], at: usize) -> usize {
    let mut open: Vec<usize> = vec![0];
    let mut at = at + 1;
    // An even place in `open` is text, an odd one a hole with so many braces.
    while at < bytes.len() {
        let text = open.len() % 2 == 1;
        match bytes[at] {
            b'\\' if text => at += 1,
            b'`' if text => {
                open.pop();
                if open.is_empty() {
                    return at + 1;
                }
            }
            b'$' if text && bytes.get(at + 1) == Some(&b'{') => {
                open.push(0);
                at += 1;
            }
            b'`' => open.push(0),
            b'"' | b'\'' if !text => {
                at = skip(bytes, at, Language::Script);
                continue;
            }
            b'{' if !text => *open.last_mut().expect("in a hole") += 1,
            b'}' if !text => match open.last_mut() {
                Some(0) | None => drop(open.pop()),
                Some(braces) => *braces -= 1,
            },
            _ => {}
        }
        at += 1;
    }
    bytes.len()
}

fn tokens(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut out: Vec<Token> = Vec::with_capacity(bytes.len() / 6);
    let mut open: Vec<(u8, usize)> = Vec::new();
    let (mut at, mut doc, mut first) = (0, None, true);
    while at < bytes.len() {
        let rest = &bytes[at..];
        let find = |mark: &str| text[at..].find(mark).map_or(bytes.len(), |end| at + end);
        match rest[0] {
            b'\n' => {
                first = true;
                at += 1;
            }
            byte if byte.is_ascii_whitespace() => at += 1,
            b'/' if rest.starts_with(b"//") => at = find("\n"),
            b'/' if rest.starts_with(b"/*") => {
                let end = (at + 2..bytes.len()).find(|end| bytes[*end..].starts_with(b"*/")).map_or(bytes.len(), |end| end + 2);
                if rest.starts_with(b"/**") && end > at + 4 {
                    doc = Some(at..end);
                }
                first |= bytes[at..end].contains(&b'\n');
                at = end;
            }
            byte => {
                let (kind, end) = match byte {
                    b'`' => (Kind::Text, template(bytes, at)),
                    b'=' if rest.starts_with(b"=>") => (Kind::Arrow, at + 2),
                    byte if word(byte) => (Kind::Word, at + rest.iter().position(|byte| !word(*byte)).unwrap_or(rest.len())),
                    byte => match skip(bytes, at, Language::Script) {
                        end if end > at + 1 => (Kind::Text, end),
                        end => (Kind::Mark(byte), end),
                    },
                };
                let here = out.len();
                match kind {
                    Kind::Mark(mark @ (b'(' | b'[' | b'{')) => open.push((mark, here)),
                    Kind::Mark(mark @ (b')' | b']' | b'}')) => {
                        let opens = if mark == b')' { b'(' } else { mark - 2 };
                        // One that was never opened closes nothing.
                        if let Some(depth) = open.iter().rposition(|(mark, _)| *mark == opens) {
                            out[open[depth].1].pair = here;
                            open.truncate(depth);
                        }
                    }
                    _ => {}
                }
                out.push(Token { kind, at: at..end, doc: doc.take(), first, pair: usize::MAX });
                first = false;
                at = end;
            }
        }
    }
    let end = out.len();
    out.iter_mut().filter(|token| matches!(token.kind, Kind::Mark(b'(' | b'[' | b'{')) && token.pair == usize::MAX).for_each(|token| token.pair = end);
    out
}

/// Words that begin a statement.
const STARTS: &[&str] = &["abstract", "async", "class", "const", "declare", "enum", "export", "function", "import", "interface", "let", "module", "namespace", "type", "var"];
/// Words that need something behind them, so no line ends a statement there.
const OPEN: &[&str] = &["as", "extends", "implements", "in", "infer", "is", "keyof", "new", "readonly", "typeof", "unique"];
const MODIFIERS: &[&str] = &["abstract", "accessor", "async", "declare", "get", "override", "private", "protected", "public", "readonly", "set", "static"];

impl Code {
    pub fn read(text: String) -> Self {
        let mut code = Self { tokens: tokens(&text), text, scope: Scope::default() };
        code.scope = code.scope(0..code.tokens.len());
        code
    }

    pub fn word(&self, at: usize) -> &str {
        self.tokens.get(at).map_or("", |token| &self.text[token.at.clone()])
    }

    /// What stands between quotes there.
    pub fn quoted(&self, at: usize) -> Option<&str> {
        let token = self.tokens.get(at).filter(|token| token.kind == Kind::Text)?;
        self.text.get(token.at.start + 1..token.at.end - 1)
    }

    pub fn is(&self, at: usize, mark: u8) -> bool {
        self.tokens.get(at).is_some_and(|token| token.kind == Kind::Mark(mark))
    }

    pub fn kind(&self, at: usize) -> Option<Kind> {
        self.tokens.get(at).map(|token| token.kind)
    }

    /// The token behind this one, or behind what it opens.
    pub fn next(&self, at: usize) -> usize {
        match self.tokens[at].kind {
            Kind::Mark(b'(' | b'[' | b'{') => (self.tokens[at].pair + 1).min(self.tokens.len()),
            Kind::Mark(b'<') => self.angle(at),
            _ => at + 1,
        }
    }

    /// The token behind the `>` for the `<` at `at`, or the next one when there
    /// is none before the statement ends.
    fn angle(&self, at: usize) -> usize {
        let (mut depth, mut here) = (0_usize, at);
        while here < self.tokens.len() {
            match self.tokens[here].kind {
                Kind::Mark(b'<') => depth += 1,
                Kind::Mark(b'>') if depth == 1 => return here + 1,
                Kind::Mark(b'>') => depth -= 1,
                Kind::Mark(b';' | b')' | b']' | b'}') => break,
                Kind::Mark(b'(' | b'[' | b'{') => {
                    here = self.tokens[here].pair + 1;
                    continue;
                }
                _ => {}
            }
            here += 1;
        }
        at + 1
    }

    /// Whether what stands before `at` cannot be the end of something.
    fn unfinished(&self, at: usize) -> bool {
        match self.tokens[at - 1].kind {
            Kind::Arrow => true,
            Kind::Mark(mark) => b"=|&:,<?.([{+-".contains(&mark),
            Kind::Word => OPEN.contains(&self.word(at - 1)),
            Kind::Text => false,
        }
    }

    /// Where the statement that begins at `at` ends.
    fn statement(&self, at: usize, end: usize) -> usize {
        let mut here = at;
        while here < end {
            let token = &self.tokens[here];
            if token.kind == Kind::Mark(b';') {
                return here + 1;
            }
            let starts = || token.doc.is_some() || STARTS.contains(&self.word(here));
            if here > at && token.first && token.kind == Kind::Word && starts() && !self.unfinished(here) {
                return here;
            }
            // An angle may be a comparison in real code; a statement has no end inside one.
            here = if token.kind == Kind::Mark(b'<') { here + 1 } else { self.next(here) };
        }
        end
    }

    /// The first `mark` from `at` on that stands in no bracket.
    fn find(&self, at: usize, end: usize, mark: u8) -> Option<usize> {
        let mut here = at;
        while here < end {
            if self.is(here, mark) {
                return Some(here);
            }
            here = self.next(here);
        }
        None
    }

    fn unquoted(&self, at: usize) -> String {
        self.word(at).trim_matches(['"', '\'', '`']).to_owned()
    }

    /// `{ a, b as c, type D }`, and what stands behind it in `from`.
    fn list(&self, open: usize, from: Option<String>) -> Vec<Link> {
        let mut out = Vec::new();
        for part in self.parts(open + 1..self.tokens[open].pair.min(self.tokens.len()), b',') {
            let mut words: Vec<usize> = part.filter(|at| matches!(self.kind(*at), Some(Kind::Word | Kind::Text))).collect();
            if words.len().is_multiple_of(2) && words.first().is_some_and(|at| self.word(*at) == "type") {
                words.remove(0);
            }
            let (Some(first), Some(last)) = (words.first(), words.last()) else { continue };
            out.push(Link { name: self.unquoted(*last), what: What::Name(self.unquoted(*first)), from: from.clone() });
        }
        out
    }

    /// The pieces between marks that stand in no bracket.
    pub fn parts(&self, range: Range<usize>, mark: u8) -> Vec<Range<usize>> {
        let (mut out, mut from) = (Vec::new(), range.start);
        while let Some(at) = self.find(from, range.end, mark) {
            out.push(from..at);
            from = at + 1;
        }
        out.push(from..range.end);
        out.retain(|part| !part.is_empty());
        out
    }

    /// The module named behind `from` between two tokens.
    fn from(&self, range: Range<usize>) -> Option<String> {
        range.clone().find(|at| self.word(*at) == "from" && self.kind(at + 1) == Some(Kind::Text) && at + 1 < range.end).map(|at| self.unquoted(at + 1))
    }

    fn scope(&self, range: Range<usize>) -> Scope {
        let mut scope = Scope::default();
        let mut at = range.start;
        while at < range.end {
            at = self.declaration(at, range.end, &mut scope).max(at + 1);
        }
        scope
    }

    /// Reads one statement into `scope`. Returns where it ends.
    fn declaration(&self, start: usize, end: usize, scope: &mut Scope) -> usize {
        let mut at = start;
        let exported = self.word(at) == "export";
        let mut default = false;
        if exported {
            at += 1;
            let stop = self.statement(start, end);
            if self.word(at) == "type" && (self.is(at + 1, b'{') || self.is(at + 1, b'*')) {
                at += 1;
            }
            if self.is(at, b'=') {
                scope.assigned = Some(self.word(at + 1).to_owned());
                scope.explicit = true;
                return stop;
            }
            if self.is(at, b'{') {
                scope.explicit = true;
                scope.exports.extend(self.list(at, self.from(self.tokens[at].pair..stop)));
                return stop;
            }
            if self.is(at, b'*') {
                scope.explicit = true;
                let Some(from) = self.from(at..stop) else { return stop };
                if self.word(at + 1) == "as" {
                    scope.exports.push(Link { name: self.unquoted(at + 2), what: What::Whole, from: Some(from) });
                } else {
                    scope.stars.push(from);
                }
                return stop;
            }
            // `export as namespace React`.
            if self.word(at) == "as" {
                return stop;
            }
            if self.word(at) == "default" {
                (default, at) = (true, at + 1);
            }
        }
        let mut declares = false;
        while matches!(self.word(at), "declare" | "abstract" | "async") && matches!(self.kind(at + 1), Some(Kind::Word)) && !self.tokens[at + 1].first {
            declares |= self.word(at) == "declare";
            at += 1;
        }
        let next = |at: usize| self.kind(at + 1) == Some(Kind::Word);
        let mut item = Item { sort: Sort::Type, name: String::new(), exported, default, all: start..end, named: at + 1, body: 0..0, inner: None };
        match self.word(at) {
            "import" if !self.is(at + 1, b'(') => return self.import(at, end, exported, scope),
            "const" if self.word(at + 1) == "enum" => {
                item.named = at + 2;
                item.sort = Sort::Enum;
            }
            "enum" if next(at) => item.sort = Sort::Enum,
            "class" => item.sort = Sort::Class,
            "interface" if next(at) => item.sort = Sort::Interface,
            "namespace" | "module" if next(at) || self.kind(at + 1) == Some(Kind::Text) => item.sort = if next(at) { Sort::Namespace } else { Sort::Module },
            "global" if declares => (item.sort, item.named) = (Sort::Module, at),
            "function" => {
                item.sort = Sort::Function;
                item.named += usize::from(self.is(at + 1, b'*'));
            }
            "type" if next(at) => {}
            "const" | "let" | "var" if next(at) || self.is(at + 1, b'{') => {
                let stop = self.statement(at, end);
                let last = if self.is(stop - 1, b';') { stop - 1 } else { stop };
                for part in self.parts(at + 1..last, b',') {
                    let body = self.annotation(part.start + 1..part.end);
                    let name = self.word(part.start).to_owned();
                    scope.items.push(Item { sort: Sort::Variable, name, exported, default, all: start..stop, named: part.start, body, inner: None });
                }
                return stop;
            }
            _ => {
                let stop = self.statement(at, end);
                if default {
                    scope.explicit = true;
                    if self.kind(at) == Some(Kind::Word) {
                        scope.exports.push(Link { name: "default".into(), what: What::Name(self.word(at).to_owned()), from: None });
                    }
                }
                return stop;
            }
        }
        scope.explicit |= default;
        // A default export may have no name.
        let named = self.kind(item.named).is_some_and(|kind| matches!(kind, Kind::Word | Kind::Text)) && !(default && self.word(item.named) == "extends");
        item.name = if named { self.unquoted(item.named) } else { "default".into() };
        let behind = if named { item.named + 1 } else { item.named };
        match item.sort {
            Sort::Function | Sort::Type => {
                let stop = self.statement(at, end);
                let last = if self.is(stop - 1, b';') { stop - 1 } else { stop };
                item.body = if item.sort == Sort::Type { self.find(behind, last, b'=').map_or(last, |is| is + 1)..last } else { behind..last };
                item.all.end = stop;
            }
            _ => {
                // `namespace A.B {}` puts B into A.
                let mut names = Vec::new();
                let mut dot = behind;
                while item.sort == Sort::Namespace && self.is(dot, b'.') {
                    names.push(self.word(dot + 1).to_owned());
                    dot += 2;
                }
                let Some(open) = self.find(behind, end, b'{').filter(|open| self.find(behind, *open, b';').is_none()) else { return self.statement(at, end) };
                let close = self.tokens[open].pair.min(end);
                item.body = open + 1..close;
                item.all.end = (close + 1).min(end);
                if matches!(item.sort, Sort::Namespace | Sort::Module) {
                    let mut inner = self.scope(item.body.clone());
                    for name in names.into_iter().rev() {
                        let part = Item { sort: Sort::Namespace, name, exported: true, default: false, all: item.all.clone(), named: item.named, body: item.body.clone(), inner: Some(inner) };
                        inner = Scope { items: vec![part], ..Scope::default() };
                    }
                    item.inner = Some(inner);
                }
            }
        }
        let stop = item.all.end;
        scope.items.push(item);
        stop
    }

    fn import(&self, at: usize, end: usize, exported: bool, scope: &mut Scope) -> usize {
        let stop = self.statement(at, end);
        let mut here = at + 1;
        if self.word(here) == "type" && !self.is(here + 1, b'=') && self.word(here + 1) != "from" {
            here += 1;
        }
        // `import a = require("b")` and `import a = B.c`.
        if self.is(here + 1, b'=') {
            let link = if self.word(here + 2) == "require" {
                Link { name: self.word(here).to_owned(), what: What::Whole, from: Some(self.unquoted(here + 4)) }
            } else {
                let path = (here + 2..stop).filter(|at| self.kind(*at) == Some(Kind::Word)).map(|at| self.word(at).to_owned()).collect();
                Link { name: self.word(here).to_owned(), what: What::Path(path), from: None }
            };
            if exported {
                scope.exports.push(Link { name: link.name.clone(), what: What::Name(link.name.clone()), from: None });
            }
            scope.imports.push(link);
            return stop;
        }
        let Some(from) = self.from(at..stop) else { return stop };
        while here < stop && self.word(here) != "from" {
            if self.is(here, b'{') {
                scope.imports.extend(self.list(here, Some(from.clone())));
            } else if self.is(here, b'*') {
                scope.imports.push(Link { name: self.word(here + 2).to_owned(), what: What::Whole, from: Some(from.clone()) });
                here += 2;
            } else if self.kind(here) == Some(Kind::Word) {
                scope.imports.push(Link { name: self.word(here).to_owned(), what: What::Name("default".into()), from: Some(from.clone()) });
            }
            here = self.next(here);
        }
        stop
    }

    /// The type behind the `:` of a variable or a property, or its value.
    pub fn annotation(&self, range: Range<usize>) -> Range<usize> {
        let mut at = range.start;
        while at < range.end {
            if self.is(at, b':') {
                return at + 1..self.find(at + 1, range.end, b'=').unwrap_or(range.end);
            }
            if self.is(at, b'=') {
                return at + 1..range.end;
            }
            at = self.next(at);
        }
        range.end..range.end
    }

    /// What stands in the braces of a class, an interface, an enum or a type.
    pub fn members(&self, range: Range<usize>) -> Vec<Member> {
        let mut out = Vec::new();
        let mut start = range.start;
        while start < range.end {
            let mut at = start;
            while at < range.end {
                let token = &self.tokens[at];
                if matches!(token.kind, Kind::Mark(b';' | b',')) {
                    at += 1;
                    break;
                }
                let goes_on = matches!(token.kind, Kind::Arrow | Kind::Mark(b'|' | b'&' | b'?' | b':' | b'=' | b'.')) || OPEN[..5].contains(&self.word(at));
                if at > start && token.first && !goes_on && !self.unfinished(at) && !MODIFIERS.contains(&self.word(at - 1)) {
                    break;
                }
                at = self.next(at);
            }
            let at = at.min(range.end).max(start + 1);
            if !matches!(self.tokens[start].kind, Kind::Mark(b';' | b',')) {
                out.push(self.member(start..at));
            }
            start = at;
        }
        out
    }

    fn member(&self, all: Range<usize>) -> Member {
        let mut at = all.start;
        let mut hidden = self.tokens[at].doc.as_ref().is_some_and(|doc| self.text[doc.clone()].contains("@internal"));
        while MODIFIERS.contains(&self.word(at)) && at + 1 < all.end && !matches!(self.tokens[at + 1].kind, Kind::Mark(b'(' | b':' | b'?' | b'<' | b';' | b',' | b'=' | b'!')) {
            hidden |= matches!(self.word(at), "private" | "protected");
            at += 1;
        }
        while matches!(self.tokens[at].kind, Kind::Mark(b'+' | b'-' | b'*')) && at + 1 < all.end {
            at += 1;
        }
        hidden |= self.is(at, b'#');
        // `[Symbol.iterator]` says how to use it, `[brand]` is for the compiler.
        hidden |= self.is(at, b'[') && self.is(self.next(at) - 1, b']') && self.next(at) <= all.end && !(at..self.next(at)).any(|at| self.is(at, b':') || matches!(self.word(at), "in" | "iterator" | "asyncIterator" | "dispose" | "asyncDispose"));
        let (name, next) = match self.tokens[at].kind {
            Kind::Word | Kind::Text => (self.unquoted(at), at + 1),
            Kind::Mark(b'[') => {
                let next = self.next(at).min(all.end);
                (self.text[self.tokens[at].at.start..self.tokens[next - 1].at.end].to_owned(), next)
            }
            _ => (String::new(), at),
        };
        let last = if matches!(self.tokens[all.end - 1].kind, Kind::Mark(b';' | b',')) { all.end - 1 } else { all.end };
        Member { name, rest: next.min(last)..last, all, hidden }
    }

    /// The line a token stands on.
    pub fn line(&self, at: usize) -> usize {
        self.text[..self.tokens[at].at.start].matches('\n').count() + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(scope: &Scope) -> Vec<(Sort, &str)> {
        scope.items.iter().map(|item| (item.sort, item.name.as_str())).collect()
    }

    fn members(code: &Code, name: &str) -> Vec<String> {
        let item = code.scope.items.iter().find(|item| item.name == name).unwrap();
        code.members(item.body.clone()).into_iter().map(|member| if member.hidden { format!("-{}", member.name) } else { member.name }).collect()
    }

    fn whole<'a>(code: &'a Code, item: &Item) -> &'a str {
        &code.text[code.tokens[item.all.start].at.start..code.tokens[item.all.end - 1].at.end]
    }

    #[test]
    fn texts_and_comments_hide_their_brackets() {
        let code = Code::read(
            "export type Open = `:${string}{${`a}${Inner<\"}\">}`}{`;\n/** `export type Ghost = {` */\nexport type Url = 'http://x.dev/{' | \"/* no */\" | '\\'}';\n// export type Gone = {\nexport type Next<T> = Map<string, Array<Record<T, () => void>>>;\n/* } */ export type Last = 1\nexport type Asi =\n  | 'a'\n  | 'b'\nexport declare const it: (a: 1) => { b: 2 }\nexport interface End { a: 1 }"
                .into(),
        );
        assert_eq!(names(&code.scope), [(Sort::Type, "Open"), (Sort::Type, "Url"), (Sort::Type, "Next"), (Sort::Type, "Last"), (Sort::Type, "Asi"), (Sort::Variable, "it"), (Sort::Interface, "End")]);
        assert_eq!(whole(&code, &code.scope.items[4]), "export type Asi =\n  | 'a'\n  | 'b'");
        assert!(code.tokens[code.scope.items[1].all.start].doc.is_some() && code.tokens[code.scope.items[2].all.start].doc.is_none());
        assert!(code.scope.items.iter().all(|item| item.exported) && !code.scope.explicit);
    }

    #[test]
    fn members_are_told_apart() {
        let code = Code::read(
            "export declare class Box<T extends { a: 1 } = { a: 1 }> extends Base<{ b: 2 }> implements Other {\n  #secret;\n  private own: Map<string, { a: 1; b: 2 }>;\n  /** @internal */\n  _raw: string;\n  static readonly kinds: readonly ['a', 'b'];\n  get size(): number;\n  set size(value: number);\n  get(key: string, or?: T): T;\n  get<K extends keyof T>(key: K): T[K];\n  static?: boolean;\n  'quoted-name'?: `${string}, ${number};`;\n  [Symbol.iterator](): Iterator<T, void>;\n  readonly [brand]: T;\n  readonly [key: string]: unknown;\n  constructor(a: { x: 1; y: 2 }, ...rest: Array<[a: 1, b: 2]>);\n}\nexport interface Bare {\n  (call: string): void\n  new (made: string): Bare\n  one: 1\n  two:\n    | 'a'\n    | 'b'\n  three(): Array<\n    string\n  >\n  type: string\n}\nexport declare enum Level { Low = 1, High = \"a,b\", 'Very High' }\nexport type Shape = { a: Map<1, 2>, b: 2 };\n"
                .into(),
        );
        assert_eq!(members(&code, "Box"), ["-", "-own", "-_raw", "kinds", "size", "size", "get", "get", "static", "quoted-name", "[Symbol.iterator]", "-[brand]", "[key: string]", "constructor"]);
        assert_eq!(members(&code, "Bare"), ["", "new", "one", "two", "three", "type"]);
        assert_eq!(members(&code, "Level"), ["Low", "High", "Very High"]);
        let shape = code.scope.items.iter().find(|item| item.name == "Shape").unwrap();
        let open = shape.body.start;
        assert_eq!(code.members(open + 1..code.tokens[open].pair).len(), 2);
    }

    #[test]
    fn overloads_and_merged_declarations_stay_apart() {
        let code = Code::read(
            "declare function at(a: string): { b: 1 };\ndeclare function at(a: number): void;\ninterface at { c: 1 }\ndeclare namespace at { type Deep = 1; const x: 1, y: Map<1, 2>; namespace Inner { interface Leaf {} } }\ndeclare namespace A.B.C { type D = 1 }\ndeclare abstract class Made { run(): void }\ndeclare const enum Color { Red }\nexport { at as start, type Made, at as default };\n"
                .into(),
        );
        assert_eq!(names(&code.scope), [(Sort::Function, "at"), (Sort::Function, "at"), (Sort::Interface, "at"), (Sort::Namespace, "at"), (Sort::Namespace, "A"), (Sort::Class, "Made"), (Sort::Enum, "Color")]);
        let inner = code.scope.items[3].inner.as_ref().unwrap();
        assert_eq!(names(inner), [(Sort::Type, "Deep"), (Sort::Variable, "x"), (Sort::Variable, "y"), (Sort::Namespace, "Inner")]);
        let deep = code.scope.items[4].inner.as_ref().unwrap().items[0].inner.as_ref().unwrap();
        assert_eq!((deep.items[0].name.as_str(), deep.items[0].inner.as_ref().unwrap().items[0].name.as_str()), ("C", "D"));
        let link = |name: &str, what: &str| Link { name: name.into(), what: What::Name(what.into()), from: None };
        assert_eq!(code.scope.exports, [link("start", "at"), link("Made", "Made"), link("default", "at")]);
        assert!(code.scope.explicit);
    }

    #[test]
    fn what_comes_from_elsewhere_is_known() {
        let code = Code::read(
            "import main, { a as b, type C } from \"one\";\nimport type { type } from './two';\nimport * as three from 'three'\nimport four = require(\"four\");\nimport five = three.Deep.Five;\nimport 'side';\nexport * from './six';\nexport * as seven from \"seven\";\nexport type { D as E } from 'eight';\nexport import nine = three.Nine;\nexport default main;\nexport = main;\ndeclare module \"ten\" { export function hidden(): void; }\ndeclare module '*.css';\ndeclare global { interface Window { ten: 1 } }\n"
                .into(),
        );
        let scope = &code.scope;
        let found: Vec<String> = scope.imports.iter().map(|link| format!("{} {:?} {}", link.name, link.what, link.from.as_deref().unwrap_or("-"))).collect();
        assert_eq!(found, ["main Name(\"default\") one", "b Name(\"a\") one", "C Name(\"C\") one", "type Name(\"type\") ./two", "three Whole three", "four Whole four", "five Path([\"three\", \"Deep\", \"Five\"]) -", "nine Path([\"three\", \"Nine\"]) -"]);
        assert_eq!(scope.stars, ["./six"]);
        assert_eq!(scope.exports.iter().map(|link| link.name.as_str()).collect::<Vec<_>>(), ["seven", "E", "nine", "default"]);
        assert_eq!(scope.assigned.as_deref(), Some("main"));
        assert_eq!(names(scope), [(Sort::Module, "ten"), (Sort::Module, "global")]);
    }

    #[test]
    fn broken_code_ends_somewhere() {
        for text in ["export type A = {", "export declare class", "export {", "import", "export", "}}}", "export type `", "export const a: <", "interface A { a: ( }", "declare module", "export default", "export * as", "import a =", "enum", "export = ", "class { [", "/**", "/*", "type A = `${", "interface A { - }"] {
            let code = Code::read(text.into());
            for item in &code.scope.items {
                code.members(item.body.clone());
            }
        }
        // The sources of a workspace are no declarations, and are read all the same.
        let code = Code::read("export const card = ({ a }: Props) => { return a < 1 ? <b>{a}</b> : null }\nexport async function load(a = 1): Promise<void> { const x = /[{]/; }\nexport class Box { a = 1; run() { return 1 } stop() {} }\n".into());
        assert_eq!(names(&code.scope), [(Sort::Variable, "card"), (Sort::Function, "load"), (Sort::Class, "Box")]);
    }
}
