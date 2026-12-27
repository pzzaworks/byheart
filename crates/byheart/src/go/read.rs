//! Reads what a file of Go declares: functions, types, constants and variables,
//! each with its doc comment. What stands in a function is passed over.

use std::ops::Range;

use super::scan::{Kind, Scan, keyword};

pub struct File {
    pub package: String,
    /// The comment above the `package` clause.
    pub doc: String,
    pub imports: Vec<Import>,
    pub items: Vec<Item>,
    /// Something in it could not be read, so more may be there.
    pub broken: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// The name that the file gives it, `_` and `.` too.
    pub name: Option<String>,
    pub path: String,
    pub line: usize,
}

pub struct Item {
    pub name: String,
    pub doc: String,
    pub line: usize,
    pub node: Node,
}

pub enum Node {
    Func(Func),
    Type(Declared),
    Const(Value),
    Var(Value),
}

pub struct Func {
    /// The type that it is a method of.
    pub of: Option<Receiver>,
    /// `[K comparable, V any]`
    pub generics: String,
    pub sign: Sign,
    /// Where its body stands in the file, with the braces.
    pub body: Option<Range<usize>>,
}

pub struct Receiver {
    /// The name of the type alone.
    pub name: String,
    /// `(c *Client)`
    pub text: String,
}

pub struct Declared {
    pub generics: String,
    /// `type A = B`
    pub alias: bool,
    pub kind: Type,
}

#[derive(Default)]
pub struct Value {
    pub kind: Option<Type>,
    pub text: String,
    /// What a variable without a type is made of.
    pub made: Option<Made>,
}

/// What the text of a value says of its type.
pub enum Made {
    Of(Type),
    /// What this function gives.
    By(String),
}

#[derive(Clone, Default)]
pub struct Type {
    /// On one line, as it is written.
    pub text: String,
    /// The types it names: `http.Client`, `Router`.
    pub names: Vec<String>,
    pub shape: Shape,
}

#[derive(Clone, Default)]
pub enum Shape {
    /// This name, whatever stands in brackets behind it.
    Named(String),
    Pointer(Box<Type>),
    Struct(Vec<Field>),
    Interface(Vec<Field>),
    Func(Sign),
    #[default]
    Other,
}

/// A field of a struct, or what an interface asks for.
#[derive(Clone)]
pub struct Field {
    /// For what is embedded, the name of its type.
    pub name: String,
    pub kind: Type,
    pub embedded: bool,
    /// What stands behind it for encoders: `json:"name"`.
    pub tag: String,
    pub doc: String,
    pub line: usize,
}

#[derive(Clone, Default)]
pub struct Sign {
    pub takes: Vec<Param>,
    pub gives: Vec<Param>,
    /// `(a int, b string) error`
    pub text: String,
}

#[derive(Clone)]
pub struct Param {
    pub name: String,
    pub kind: Type,
    /// `...T`
    pub rest: bool,
}

/// The end of a path without what it leads through: `Client` of `http.Client`.
pub fn last(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// Something stands where it cannot stand in Go.
pub struct Odd;

pub type Read<T> = Result<T, Odd>;

pub struct Parser<'a, 't> {
    scan: &'a Scan<'t>,
    pub at: usize,
}

pub fn file(text: &str) -> File {
    let scan = Scan::of(text);
    let mut out = File { package: String::new(), doc: String::new(), imports: Vec::new(), items: Vec::new(), broken: false };
    let mut parser = Parser { scan: &scan, at: 0 };
    if !scan.says(0, "package") {
        out.broken = true;
        return out;
    }
    out.package = scan.word(1).to_owned();
    out.doc = parser.doc(0);
    parser.at = 2;
    while parser.at + 1 < scan.tokens.len() {
        if parser.kind() == Kind::End {
            parser.at += 1;
            continue;
        }
        let from = parser.at;
        if parser.top(&mut out).is_err() {
            out.broken = true;
        }
        parser.finish(from);
    }
    out
}

impl<'a, 't> Parser<'a, 't> {
    pub fn new(scan: &'a Scan<'t>, at: usize) -> Self {
        Self { scan, at }
    }

    fn kind(&self) -> Kind {
        self.scan.kind(self.at)
    }

    fn word(&self) -> &'t str {
        self.scan.word(self.at)
    }

    fn is(&self, mark: u8) -> bool {
        self.scan.is(self.at, mark)
    }

    fn says(&self, word: &str) -> bool {
        self.scan.says(self.at, word)
    }

    fn eat(&mut self, mark: u8) -> bool {
        let is = self.is(mark);
        self.at += usize::from(is);
        is
    }

    fn need(&mut self, mark: u8) -> Read<()> {
        if self.eat(mark) { Ok(()) } else { Err(Odd) }
    }

    /// A name that is no keyword.
    fn name(&mut self) -> Read<String> {
        let word = self.word();
        if self.kind() != Kind::Word || keyword(word) {
            return Err(Odd);
        }
        self.at += 1;
        Ok(word.to_owned())
    }

    /// Goes behind the bracket that opens here.
    fn over(&mut self) -> Read<()> {
        self.at = self.scan.closing(self.at).ok_or(Odd)? + 1;
        Ok(())
    }

    fn ends(&mut self) {
        while self.kind() == Kind::End && self.at + 1 < self.scan.tokens.len() {
            self.at += 1;
        }
    }

    /// Goes to the end of the statement that began at `from`, however far it
    /// was read.
    fn finish(&mut self, from: usize) {
        let mut at = from;
        while at + 1 < self.scan.tokens.len() {
            match self.scan.kind(at) {
                Kind::End if at >= self.at => break,
                Kind::Mark(b'(' | b'[' | b'{') => at = self.scan.closing(at).unwrap_or(self.scan.tokens.len() - 2),
                _ => {}
            }
            at += 1;
        }
        self.at = at.max(from + 1);
    }

    /// The comment that ends on the line before a token, or behind the end of
    /// the line where there is none and `behind` says so.
    fn doc(&self, at: usize) -> String {
        let (Some(token), notes) = (self.scan.tokens.get(at), &self.scan.notes) else { return String::new() };
        let above = at.checked_sub(1).map_or(0, |before| self.scan.tokens[before].line);
        let mut first = token.notes;
        let mut line = token.line;
        while first > 0 && notes[first - 1].last + 1 >= line && (notes[first - 1].line > above || above == 0) {
            first -= 1;
            line = notes[first].line;
        }
        self.said(first..token.notes)
    }

    /// The comment behind what ends with this token, on the same line.
    fn beside(&self, last: usize) -> String {
        let token = self.scan.tokens[last];
        let first = token.notes;
        let line = token.line + self.scan.text[token.from..token.to].matches('\n').count();
        if self.scan.notes.get(first).is_some_and(|note| note.line == line) { self.said(first..first + 1) } else { String::new() }
    }

    /// What comments say, without their marks and without orders for tools.
    fn said(&self, range: Range<usize>) -> String {
        let mut out: Vec<&str> = Vec::new();
        for note in &self.scan.notes[range] {
            let text = &self.scan.text[note.from..note.to];
            if let Some(line) = text.strip_prefix("//") {
                let order = line.starts_with("go:") || line.starts_with("line ") || line.starts_with("export ") || line.starts_with("nolint") || line.starts_with("lint:") || line.starts_with(" +build") || line.starts_with("#nosec");
                if !order {
                    out.push(line.strip_prefix(' ').unwrap_or(line).trim_end());
                }
            } else {
                out.extend(text.trim_start_matches("/*").trim_end_matches("*/").lines().map(|line| line.strip_prefix(" * ").unwrap_or(line).trim_end()));
            }
        }
        out.join("\n").trim_matches('\n').to_owned()
    }

    /// One declaration at the top of a file.
    fn top(&mut self, out: &mut File) -> Read<()> {
        let start = self.at;
        let word = self.word();
        self.at += 1;
        match word {
            "import" => self.each(start, &mut |own, _| {
                let line = own.scan.tokens[own.at].line;
                let name = if own.kind() == Kind::Text { None } else { own.at += 1; Some(own.scan.word(own.at - 1).to_owned()) };
                if own.kind() != Kind::Text {
                    return Err(Odd);
                }
                out.imports.push(Import { name, path: own.word().trim_matches(['"', '`']).to_owned(), line });
                own.at += 1;
                Ok(())
            }),
            "func" => {
                let item = self.func(start)?;
                out.items.push(item);
                Ok(())
            }
            "type" => self.each(start, &mut |own, doc| {
                let line = own.scan.tokens[own.at].line;
                let name = own.name()?;
                let generics = own.generics()?;
                let alias = own.eat(b'=');
                let kind = own.kind_of()?;
                let doc = if doc.is_empty() { own.beside(own.at - 1) } else { doc };
                out.items.push(Item { name, doc, line, node: Node::Type(Declared { generics, alias, kind }) });
                Ok(())
            }),
            "const" | "var" => self.values(start, word == "const", &mut out.items),
            _ => Err(Odd),
        }
    }

    /// Each entry of `( ... )`, or the only one, with its doc comment.
    fn each(&mut self, start: usize, one: &mut dyn FnMut(&mut Self, String) -> Read<()>) -> Read<()> {
        if !self.is(b'(') {
            let doc = self.doc(start);
            return one(self, doc);
        }
        let end = self.scan.closing(self.at).ok_or(Odd)?;
        self.at += 1;
        // Of a group with one entry, the comment above the group may be meant.
        let (group, mut any) = (self.doc(start), false);
        let mut odd = false;
        loop {
            self.ends();
            if self.at >= end {
                break;
            }
            let from = self.at;
            let mut doc = self.doc(from);
            if doc.is_empty() && !any && !self.more(from, end) {
                doc.clone_from(&group);
            }
            any = true;
            odd |= one(self, doc).is_err();
            self.finish(from);
        }
        self.at = end + 1;
        if odd { Err(Odd) } else { Ok(()) }
    }

    /// Whether another entry comes behind the one that begins here.
    fn more(&self, from: usize, end: usize) -> bool {
        let mut other = Parser { scan: self.scan, at: from };
        other.finish(from);
        other.ends();
        other.at < end
    }

    fn func(&mut self, start: usize) -> Read<Item> {
        let line = self.scan.tokens[start].line;
        let doc = self.doc(start);
        let mut of = None;
        if self.is(b'(') {
            let from = self.at;
            let params = self.params()?;
            let name = params.first().and_then(|param| param.kind.names.first()).ok_or(Odd)?.clone();
            of = Some(Receiver { name, text: self.scan.flat(from..self.at) });
        }
        let name = self.name()?;
        let generics = self.generics()?;
        let sign = self.sign()?;
        let mut body = None;
        if self.is(b'{') {
            let from = self.scan.tokens[self.at].from;
            self.over()?;
            body = Some(from..self.scan.tokens[self.at - 1].to);
        }
        Ok(Item { name, doc, line, node: Node::Func(Func { of, generics, sign, body }) })
    }

    /// The type parameters behind a name. `[5]int` has none.
    fn generics(&mut self) -> Read<String> {
        if !self.is(b'[') || self.scan.kind(self.at + 1) != Kind::Word {
            return Ok(String::new());
        }
        let next = self.scan.kind(self.at + 2);
        let parameter = match next {
            Kind::Word | Kind::Mark(b',' | b'~' | b'[') | Kind::Arrow => true,
            // `[P *T]` has a parameter, `[N * M]` is an array.
            Kind::Mark(b'*' | b'(') => self.scan.closing(self.at).is_some_and(|end| matches!(self.scan.kind(end + 1), Kind::Mark(b'(')) || matches!(self.scan.word(end + 1), "struct" | "interface")),
            _ => false,
        };
        if !parameter {
            return Ok(String::new());
        }
        let from = self.at;
        self.over()?;
        Ok(self.scan.flat(from..self.at))
    }

    /// Goes behind a signature and says what it takes and gives.
    pub fn sign(&mut self) -> Read<Sign> {
        let from = self.at;
        let takes = self.params()?;
        let gives = if self.is(b'(') {
            self.params()?
        } else if self.types() {
            vec![Param { name: String::new(), kind: self.kind_of()?, rest: false }]
        } else {
            Vec::new()
        };
        Ok(Sign { takes, gives, text: self.scan.flat(from..self.at) })
    }

    /// Whether a type begins here.
    fn types(&self) -> bool {
        match self.kind() {
            Kind::Word => !keyword(self.word()) || matches!(self.word(), "func" | "struct" | "interface" | "map" | "chan"),
            Kind::Mark(b'*' | b'[' | b'(') | Kind::Arrow => true,
            _ => false,
        }
    }

    fn params(&mut self) -> Read<Vec<Param>> {
        self.need(b'(')?;
        // `a, b int`: names alone wait for the type that comes.
        let mut all: Vec<(Option<String>, Type, bool)> = Vec::new();
        while !self.is(b')') {
            let named = self.kind() == Kind::Word && !keyword(self.word()) && self.named();
            let name = if named { Some(self.name()?) } else { None };
            let rest = self.kind() == Kind::Dots;
            self.at += usize::from(rest);
            all.push((name, self.kind_of()?, rest));
            if !self.eat(b',') && !self.is(b')') {
                return Err(Odd);
            }
        }
        self.at += 1;
        if all.iter().all(|(name, ..)| name.is_none()) {
            return Ok(all.into_iter().map(|(_, kind, rest)| Param { name: String::new(), kind, rest }).collect());
        }
        let mut out: Vec<Param> = Vec::new();
        for (name, kind, rest) in all.into_iter().rev() {
            match name {
                Some(name) => out.push(Param { name, kind, rest }),
                None => {
                    let next = out.last().ok_or(Odd)?;
                    out.push(Param { name: kind.text, kind: next.kind.clone(), rest: next.rest });
                }
            }
        }
        out.reverse();
        Ok(out)
    }

    /// Whether the word here is a name with its type behind it, in a list of
    /// parameters or in a struct.
    fn named(&self) -> bool {
        match self.scan.kind(self.at + 1) {
            Kind::Word => !keyword(self.scan.word(self.at + 1)) || matches!(self.scan.word(self.at + 1), "func" | "struct" | "interface" | "map" | "chan"),
            Kind::Mark(b'*' | b'(') | Kind::Dots | Kind::Arrow => true,
            // `a [5]int`, but `List[int]`.
            Kind::Mark(b'[') => self.scan.is(self.at + 2, b']') || self.scan.closing(self.at + 1).is_some_and(|end| !matches!(self.scan.kind(end + 1), Kind::Mark(b',' | b')' | b'}' | b'|') | Kind::End | Kind::Text)),
            _ => false,
        }
    }

    /// The type that begins here.
    pub fn kind_of(&mut self) -> Read<Type> {
        let from = self.at;
        let mut names: Vec<String> = Vec::new();
        let shape = self.shape(&mut names)?;
        Ok(Type { text: self.scan.flat(from..self.at), names, shape })
    }

    fn inner(&mut self, names: &mut Vec<String>) -> Read<Type> {
        let kind = self.kind_of()?;
        kind.names.iter().for_each(|name| if !names.contains(name) { names.push(name.clone()) });
        Ok(kind)
    }

    fn shape(&mut self, names: &mut Vec<String>) -> Read<Shape> {
        match self.kind() {
            Kind::Mark(b'(') => {
                self.at += 1;
                let kind = self.inner(names)?;
                self.need(b')')?;
                Ok(kind.shape)
            }
            Kind::Mark(b'*') => {
                self.at += 1;
                Ok(Shape::Pointer(Box::new(self.inner(names)?)))
            }
            Kind::Mark(b'[') => {
                self.over()?;
                self.inner(names)?;
                Ok(Shape::Other)
            }
            Kind::Arrow => {
                self.at += 1;
                if !self.says("chan") {
                    return Err(Odd);
                }
                self.shape(names)
            }
            Kind::Word => match self.word() {
                "map" => {
                    self.at += 1;
                    self.need(b'[')?;
                    self.inner(names)?;
                    self.need(b']')?;
                    self.inner(names)?;
                    Ok(Shape::Other)
                }
                "chan" => {
                    self.at += 1;
                    self.at += usize::from(self.kind() == Kind::Arrow);
                    self.inner(names)?;
                    Ok(Shape::Other)
                }
                "func" => {
                    self.at += 1;
                    let sign = self.sign()?;
                    sign.takes.iter().chain(&sign.gives).flat_map(|param| &param.kind.names).for_each(|name| if !names.contains(name) { names.push(name.clone()) });
                    Ok(Shape::Func(sign))
                }
                "struct" => self.fields(names, false).map(Shape::Struct),
                "interface" => self.fields(names, true).map(Shape::Interface),
                _ => {
                    let mut name = self.name()?;
                    if self.eat(b'.') {
                        name = format!("{name}.{}", self.name()?);
                    }
                    if !names.contains(&name) {
                        names.push(name.clone());
                    }
                    if self.is(b'[') {
                        self.at += 1;
                        while !self.eat(b']') {
                            self.inner(names)?;
                            if !self.eat(b',') && !self.is(b']') {
                                return Err(Odd);
                            }
                        }
                    }
                    Ok(Shape::Named(name))
                }
            },
            _ => Err(Odd),
        }
    }

    /// What stands between the braces of a struct or an interface.
    fn fields(&mut self, names: &mut Vec<String>, asks: bool) -> Read<Vec<Field>> {
        self.at += 1;
        let end = self.scan.closing(self.at).filter(|_| self.is(b'{')).ok_or(Odd)?;
        self.at += 1;
        let mut out = Vec::new();
        loop {
            self.ends();
            if self.at >= end {
                break;
            }
            let start = self.at;
            let (doc, line) = (self.doc(start), self.scan.tokens[start].line);
            let first = out.len();
            if asks && self.kind() == Kind::Word && self.scan.is(start + 1, b'(') {
                let name = self.name()?;
                let sign = self.sign()?;
                sign.takes.iter().chain(&sign.gives).flat_map(|param| &param.kind.names).for_each(|name| if !names.contains(name) { names.push(name.clone()) });
                let kind = Type { text: sign.text.clone(), names: Vec::new(), shape: Shape::Func(sign) };
                out.push(Field { name, kind, embedded: false, tag: String::new(), doc, line });
            } else if asks {
                // `~int | ~string` says which types fit.
                let from = self.at;
                let mut parts: Vec<Type> = Vec::new();
                let mut many = false;
                loop {
                    many |= self.eat(b'~');
                    parts.push(self.inner(names)?);
                    if !self.eat(b'|') {
                        break;
                    }
                    many = true;
                }
                let kind = parts.pop().filter(|_| !many).unwrap_or_default();
                let text = self.scan.flat(from..self.at);
                let name = kind.names.first().map(|name| last(name).to_owned()).unwrap_or_default();
                out.push(Field { name, kind: Type { text, ..kind }, embedded: true, tag: String::new(), doc, line });
            } else if self.kind() == Kind::Word && !keyword(self.word()) && (self.named() || self.scan.is(start + 1, b',')) {
                let mut own = vec![(self.name()?, line)];
                while self.eat(b',') {
                    let line = self.scan.tokens[self.at].line;
                    own.push((self.name()?, line));
                }
                let kind = self.inner(names)?;
                out.extend(own.into_iter().map(|(name, line)| Field { name, kind: kind.clone(), embedded: false, tag: String::new(), doc: doc.clone(), line }));
            } else {
                let kind = self.inner(names)?;
                let name = kind.names.first().map(|name| last(name).to_owned()).ok_or(Odd)?;
                out.push(Field { name, kind, embedded: true, tag: String::new(), doc, line });
            }
            if self.kind() == Kind::Text {
                let tag = self.word();
                let tag = tag.get(1..tag.len() - 1).unwrap_or_default().to_owned();
                out[first..].iter_mut().for_each(|field| field.tag.clone_from(&tag));
                self.at += 1;
            }
            let beside = self.beside(self.at - 1);
            out[first..].iter_mut().filter(|field| field.doc.is_empty()).for_each(|field| field.doc.clone_from(&beside));
            if self.kind() != Kind::End && self.at < end {
                return Err(Odd);
            }
        }
        self.at = end + 1;
        Ok(out)
    }

    /// Constants or variables, one or a group of them.
    fn values(&mut self, start: usize, constant: bool, out: &mut Vec<Item>) -> Read<()> {
        // A constant without a value repeats the one above, with its type.
        let mut above: (Option<Type>, Vec<String>) = (None, Vec::new());
        self.each(start, &mut |own, doc| {
            let mut names = Vec::new();
            loop {
                names.push((own.scan.tokens[own.at].line, own.name()?));
                if !own.eat(b',') {
                    break;
                }
            }
            let mut kind = if own.types() { Some(own.inner(&mut Vec::new())?) } else { None };
            let (mut texts, mut made) = (Vec::new(), Vec::new());
            if own.eat(b'=') {
                loop {
                    let from = own.at;
                    own.value();
                    texts.push(own.scan.flat(from..own.at));
                    made.push(if constant { None } else { own.made(from) });
                    if !own.eat(b',') {
                        break;
                    }
                }
            } else if constant && kind.is_none() {
                (kind, texts) = (above.0.clone(), above.1.iter().map(|_| String::new()).collect());
            }
            if constant && !texts.iter().all(String::is_empty) {
                above = (kind.clone(), texts.clone());
            }
            let doc = if doc.is_empty() { own.beside(own.at - 1) } else { doc };
            made.resize_with(names.len(), || None);
            for ((at, (line, name)), made) in names.into_iter().enumerate().zip(made) {
                let value = Value { kind: kind.clone(), text: texts.get(at).cloned().unwrap_or_default(), made };
                out.push(Item { name, doc: doc.clone(), line, node: if constant { Node::Const(value) } else { Node::Var(value) } });
            }
            Ok(())
        })
    }

    /// Goes behind a value: to the next comma or the end of the statement.
    fn value(&mut self) {
        while self.kind() != Kind::End && !self.is(b',') && !self.is(b')') && !self.is(b'}') {
            if matches!(self.kind(), Kind::Mark(b'(' | b'[' | b'{')) && self.over().is_ok() {
                continue;
            }
            self.at += 1;
        }
    }

    /// What the value between `from` and here is made of.
    fn made(&self, from: usize) -> Option<Made> {
        let mut own = Parser { scan: self.scan, at: from };
        if own.says("func") {
            return own.kind_of().ok().filter(|_| own.is(b'{')).map(Made::Of);
        }
        let points = own.eat(b'&');
        if own.says("new") && own.scan.is(own.at + 1, b'(') {
            own.at += 2;
            return own.kind_of().ok().map(Made::Of);
        }
        let kind = own.kind_of().ok()?;
        if own.is(b'{') && own.over().is_ok() && own.at == self.at {
            return Some(Made::Of(if points { Type { text: format!("*{}", kind.text), names: kind.names.clone(), shape: Shape::Pointer(Box::new(kind)) } } else { kind }));
        }
        let Shape::Named(name) = kind.shape else { return None };
        (!points && own.is(b'(') && own.over().is_ok() && own.at == self.at).then_some(Made::By(name))
    }
}

impl Type {
    /// The name of the type itself, also behind a star.
    pub fn name(&self) -> Option<&str> {
        match &self.shape {
            Shape::Named(name) => Some(name),
            Shape::Pointer(kind) => kind.name(),
            _ => None,
        }
    }
}

impl Item {
    pub fn func(&self) -> Option<&Func> {
        if let Node::Func(func) = &self.node { Some(func) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(file: &File) -> Vec<String> {
        file.items.iter().map(|item| match &item.node {
            Node::Func(func) => format!("{}{}{}{}", func.of.as_ref().map(|of| format!("{}.", of.name)).unwrap_or_default(), item.name, func.generics, func.sign.text),
            Node::Type(kind) => format!("{}{} {}{}", item.name, kind.generics, if kind.alias { "= " } else { "" }, kind.kind.text),
            Node::Const(value) => format!("const {} {} {}", item.name, value.kind.as_ref().map_or("", |kind| &kind.text), value.text),
            Node::Var(value) => format!("var {} {} {}", item.name, value.kind.as_ref().map_or("", |kind| &kind.text), value.text),
        }).collect()
    }

    #[test]
    fn declarations_are_read_with_their_comments() {
        let code = "// Package shop sells.\npackage shop\n\nimport (\n\t\"fmt\"\n\tm \"example.com/money\" // money\n\t_ \"embed\"\n)\n\n// Kind is a kind.\ntype Kind int\n\n// All kinds.\nconst (\n\t// One is first.\n\tOne Kind = iota + 1\n\tTwo // the second\n\t_\n\tFour, Five = 4, 5\n)\n\n//go:noinline\n\n// Sum adds, e.g.\n//\n//\tSum(1, 2)\nfunc Sum[T ~int | ~string](first T, more ...T) (total T, err error) {\n\treturn first, fmt.Errorf(\"}\")\n}\n\nfunc (c *Cart[K, V]) Add(a, b int, f func(int) (m.Money, error)) <-chan int { return nil }\nvar ErrGone = fmt.Errorf(\"gone\")\nvar (\n\tA, B = &Cart[int, int]{}, func(a int) error { return nil }\n)\n";
        let file = file(code);
        assert!(!file.broken);
        assert_eq!((file.package.as_str(), file.doc.as_str()), ("shop", "Package shop sells."));
        assert_eq!(file.imports.iter().map(|one| (one.name.as_deref(), one.path.as_str(), one.line)).collect::<Vec<_>>(), [(None, "fmt", 5), (Some("m"), "example.com/money", 6), (Some("_"), "embed", 7)]);
        assert_eq!(kinds(&file), ["Kind int", "const One Kind iota + 1", "const Two Kind ", "const _ Kind ", "const Four  4", "const Five  5", "Sum[T ~int | ~string](first T, more ...T) (total T, err error)", "Cart.Add(a, b int, f func(int) (m.Money, error)) <-chan int", "var ErrGone  fmt.Errorf(\"gone\")", "var A  &Cart[int, int]{}", "var B  func(a int) error { return nil }"]);
        assert_eq!(file.items.iter().map(|item| item.doc.as_str()).collect::<Vec<_>>()[..7], ["Kind is a kind.", "One is first.", "the second", "", "", "", "Sum adds, e.g.\n\n\tSum(1, 2)"]);
        let Node::Func(add) = &file.items[7].node else { panic!() };
        assert_eq!(add.sign.takes.iter().map(|param| format!("{} {}", param.name, param.kind.text)).collect::<Vec<_>>(), ["a int", "b int", "f func(int) (m.Money, error)"]);
        let Node::Var(made) = &file.items[9].node else { panic!() };
        assert!(matches!(&made.made, Some(Made::Of(kind)) if kind.name() == Some("Cart") && kind.text == "*Cart[int, int]"));
    }

    #[test]
    fn structs_and_interfaces_are_read_by_their_fields() {
        let code = "package shop\n\ntype Cart struct {\n\t// Name is shown.\n\tName, Title string `json:\"name\"`\n\t*Base\n\tm.Money // its worth\n\tList[int]\n\tLine [4]int\n\tMany []*Cart\n\tDone func(*Cart) error\n\tinner struct{ a int }\n}\n\ntype Seller interface {\n\tio.Reader\n\t// Sell sells.\n\tSell(ctx context.Context, cart *Cart) error\n\tsecret()\n}\ntype Number interface{ ~int | ~float64 }\ntype Row [Size * 2]byte\ntype Pair[K comparable, V any] struct { Key K; Value V }\ntype Set[T comparable] = map[T]struct{}\n";
        let file = file(code);
        assert!(!file.broken);
        let fields = |at: usize| -> Vec<String> {
            let Node::Type(kind) = &file.items[at].node else { panic!() };
            let (Shape::Struct(fields) | Shape::Interface(fields)) = &kind.kind.shape else { panic!() };
            fields.iter().map(|field| format!("{}{} {} {}", if field.embedded { "+" } else { "" }, field.name, field.kind.text, field.doc)).collect()
        };
        assert_eq!(fields(0), ["Name string Name is shown.", "Title string Name is shown.", "+Base *Base ", "+Money m.Money its worth", "+List List[int] ", "Line [4]int ", "Many []*Cart ", "Done func(*Cart) error ", "inner struct{ a int } "]);
        assert_eq!(fields(1), ["+Reader io.Reader ", "Sell (ctx context.Context, cart *Cart) error Sell sells.", "secret () "]);
        assert_eq!(fields(2), ["+ ~int | ~float64 "]);
        assert_eq!(fields(4), ["Key K ", "Value V "]);
        assert_eq!(kinds(&file)[3..], ["Row [Size * 2]byte", "Pair[K comparable, V any] struct { Key K; Value V }", "Set[T comparable] = map[T]struct{}"]);
    }

    #[test]
    fn what_cannot_be_read_is_told_and_the_rest_stays() {
        let file = file("package shop\nfunc (a b c) {\n}\nfunc Good() {}\n");
        assert!(file.broken);
        assert_eq!(kinds(&file), ["Good()"]);
        assert!(super::file("<html>").broken);
    }
}
