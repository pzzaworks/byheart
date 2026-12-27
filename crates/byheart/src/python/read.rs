//! Reads one Python file: what it declares, imports and hands on, and what in
//! it may make more names only when it runs. A line that cannot be parsed costs
//! that line and not the file.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Decorator, Expr, ExprCall, Operator, PySourceType, Stmt, StmtClassDef, StmtFunctionDef, UnaryOp};
use ruff_text_size::Ranged;

use super::docs;

/// A file with all that it says.
pub struct Module {
    pub file: PathBuf,
    pub text: String,
    /// Where each line begins.
    lines: Vec<usize>,
    pub doc: String,
    pub scope: Scope,
    pub all: Option<All>,
    /// Tables from a name to where it comes from, as lazy imports keep them.
    pub tables: Vec<(String, Vec<String>)>,
    /// What a name goes through that is not declared.
    pub getter: Option<Getter>,
    /// The classes that something outside of them adds to, and what does. An
    /// empty name stands for any of this file.
    pub added: Vec<(String, String)>,
    /// Lines that could not be parsed.
    pub broken: Vec<usize>,
    pub stub: bool,
    /// It is the `__init__` of a folder.
    pub package: bool,
}

/// The names in `__all__`.
#[derive(Default)]
pub struct All {
    pub names: Vec<String>,
    /// Modules whose own `__all__` is a part of it.
    pub of: Vec<String>,
    /// It is put together in a way that is not read here.
    pub open: bool,
}

/// A `__getattr__`.
#[derive(Clone)]
pub enum Getter {
    /// It ends in an AttributeError for all that it does not name itself.
    Closed,
    Open,
    /// Another function makes it.
    Made(String),
}

#[derive(Default)]
pub struct Scope {
    pub items: Vec<Item>,
    /// What may add names to it at run time.
    pub gaps: Vec<String>,
}

pub struct Item {
    pub name: String,
    pub line: usize,
    pub end: usize,
    pub doc: String,
    pub node: Node,
    /// It is only there for a type checker.
    pub typing: bool,
    /// The condition that does not hold here.
    pub off: Option<String>,
    arm: usize,
    /// It was handed through something else after it was declared.
    pub handed: bool,
}

pub enum Node {
    /// More than one when it has overloads.
    Function(Vec<Def>),
    Class(Class),
    /// `from module import name`, or the module itself.
    Import { module: String, name: Option<String> },
    /// `read = _read`
    Alias(String),
    Value(Value),
}

/// A type as it is written, and the names in it.
#[derive(Clone, Default)]
pub struct Type {
    pub text: String,
    pub names: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Param {
    pub name: String,
    pub stars: &'static str,
    pub kind: Option<Type>,
    pub default: Option<String>,
    pub doc: String,
}

#[derive(Clone, Default)]
pub struct Def {
    pub name: String,
    pub line: usize,
    pub end: usize,
    /// Where its code begins, behind what it says about itself.
    pub body: Option<usize>,
    pub doc: String,
    pub generics: String,
    pub params: Vec<Param>,
    /// So many of them can only be given by position.
    pub positional: usize,
    /// From this one on they are only given by name.
    pub keyword: usize,
    pub returns: Option<Type>,
    pub waits: bool,
    pub overload: bool,
    /// How it is reached: as a method, or in another way.
    pub role: Role,
    pub settable: bool,
    /// The decorators that are to be told.
    pub marks: Vec<String>,
    /// The names of all of them. What is no name is empty.
    pub wraps: Vec<String>,
    /// What says that it is out of date.
    pub old: Option<String>,
    /// The same, but only for some uses.
    pub partly: Vec<String>,
    /// Modules that it imports when it is called.
    pub imports: Vec<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Role {
    #[default]
    Plain,
    Property,
    OfClass,
    Static,
}

pub struct Class {
    pub generics: String,
    pub bases: Vec<Base>,
    /// `metaclass=Meta`, `total=False`
    pub keywords: Vec<(String, String)>,
    pub marks: Vec<String>,
    pub wraps: Vec<String>,
    pub old: Option<String>,
    pub scope: Scope,
    /// What its methods set on `self`.
    pub sets: Vec<Item>,
    /// What it declares and its methods set again.
    pub again: Vec<String>,
}

#[derive(Clone)]
pub struct Base {
    pub text: String,
    /// `typing.Generic` of `typing.Generic[T]`. A call has none.
    pub name: Option<String>,
}

#[derive(Default)]
pub struct Value {
    pub kind: Option<Type>,
    pub text: Option<String>,
    /// What is called to make it.
    pub call: Option<String>,
    /// The fields of `namedtuple("Point", "x y")` and its like.
    pub fields: Vec<Param>,
    /// It was declared as another name for a type.
    pub alias: bool,
}

/// What holds for all statements of a block.
#[derive(Clone, Default)]
struct When {
    typing: bool,
    off: Option<String>,
    arm: usize,
}

struct Reader<'a> {
    text: &'a str,
    lines: Vec<usize>,
    python: (u32, u32),
    arms: usize,
    all: Option<All>,
    tables: Vec<(String, Vec<String>)>,
    getter: Option<Getter>,
    added: Vec<(String, String)>,
    /// What is set on a class from outside.
    given: Vec<(String, Item)>,
}

/// Reads a file for a version of Python.
pub fn read(file: &Path, python: (u32, u32)) -> Option<Module> {
    let text = String::from_utf8_lossy(&crate::fence::bytes(file).ok()?).into_owned();
    let stub = file.extension().is_some_and(|end| end == "pyi");
    let parsed = ruff_python_parser::parse_unchecked_source(&text, if stub { PySourceType::Stub } else { PySourceType::Python });
    let lines: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let mut reader = Reader { text: &text, lines, python, arms: 0, all: None, tables: Vec::new(), getter: None, added: Vec::new(), given: Vec::new() };
    let mut scope = Scope::default();
    let body = &parsed.syntax().body;
    reader.block(body, &When::default(), &mut scope, None);
    for (owner, item) in std::mem::take(&mut reader.given) {
        if let Some(Node::Class(class)) = scope.items.iter_mut().find(|known| known.name == owner).map(|known| &mut known.node) {
            class.scope.add(item);
        }
    }
    let doc = docstring(body);
    let mut broken: Vec<usize> = parsed.errors().iter().map(|error| reader.line(error.location.start().to_usize())).collect();
    broken.dedup();
    let Reader { lines, all, tables, getter, added, .. } = reader;
    let package = file.file_stem().is_some_and(|stem| stem == "__init__");
    Some(Module { file: file.to_path_buf(), lines, doc, scope, all, tables, getter, added, broken, stub, package, text: text.clone() })
}

impl Module {
    /// The source from one line to another.
    pub fn source(&self, from: usize, to: usize) -> &str {
        let start = self.lines.get(from.saturating_sub(1)).copied().unwrap_or(self.text.len());
        let end = self.lines.get(to).copied().unwrap_or(self.text.len());
        self.text.get(start..end).unwrap_or_default()
    }
}

impl Item {
    /// Whether it stands in no branch.
    pub fn plain(&self) -> bool {
        self.arm == 0
    }
}

impl Scope {
    /// What a name stands for, the likeliest first.
    pub fn named(&self, name: &str) -> Vec<&Item> {
        let mut out: Vec<&Item> = self.items.iter().filter(|item| item.name == name).collect();
        out.sort_by_key(|item| (item.off.is_some(), match &item.node {
            Node::Value(value) if value.text.as_deref().is_some_and(|text| text == "None") && value.kind.is_none() => 3,
            Node::Value(value) if value.kind.is_none() => 2,
            _ => 0,
        }));
        out
    }

    fn add(&mut self, item: Item) {
        let word = |text: &str| crate::origin::holds(text, &item.name);
        if let Some(known) = self.items.iter_mut().rev().find(|known| known.name == item.name) {
            // `run = traced(run)` is the same function.
            if let Node::Value(value) = &item.node
                && !matches!(known.node, Node::Value(_))
                && value.text.as_deref().is_some_and(word)
            {
                known.handed = true;
                return;
            }
            if known.arm == item.arm {
                match (&mut known.node, item.node) {
                    (Node::Function(defs), Node::Function(more)) if defs.last().is_some_and(|def| def.overload) => {
                        defs.extend(more);
                        known.end = item.end;
                        if known.doc.is_empty() {
                            known.doc = item.doc;
                        }
                    }
                    // `x: int` and then `x = 3`
                    (Node::Value(old), Node::Value(new)) if new.kind.is_none() && old.kind.is_some() => old.text = new.text.or(old.text.take()),
                    (_, node) => *known = Item { node, ..item },
                }
                return;
            }
        }
        self.items.push(item);
    }
}

/// The text of the string that a block begins with.
fn docstring(body: &[Stmt]) -> String {
    match body.first() {
        Some(Stmt::Expr(first)) => literal(&first.value).map(|text| docs::clean(&text)).unwrap_or_default(),
        _ => String::new(),
    }
}

fn literal(expr: &Expr) -> Option<String> {
    if let Expr::StringLiteral(text) = expr { Some(text.value.to_str().to_owned()) } else { None }
}

/// `a.b.c`, also of `a.b.c[T]`.
pub fn dotted(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(name) => Some(name.id.to_string()),
        Expr::Attribute(part) => Some(format!("{}.{}", dotted(&part.value)?, part.attr)),
        Expr::Subscript(part) => dotted(&part.value),
        _ => None,
    }
}

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The names in an expression, those in a type that is written as text too.
struct Names(Vec<String>);

impl<'a> Visitor<'a> for Names {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(_) | Expr::Attribute(_) => match dotted(expr) {
                Some(name) => self.0.push(name),
                None => walk_expr(self, expr),
            },
            Expr::StringLiteral(text) => if let Ok(inner) = ruff_python_parser::parse_expression(text.value.to_str()) {
                let mut names = Self(Vec::new());
                names.visit_expr(inner.expr());
                self.0.extend(names.0);
            },
            Expr::Subscript(part) if dotted(&part.value).is_some_and(|name| last(&name) == "Literal") => {}
            _ => walk_expr(self, expr),
        }
    }
}

fn names(expr: &Expr) -> Vec<String> {
    let mut out = Names(Vec::new());
    out.visit_expr(expr);
    let mut seen = std::collections::HashSet::new();
    out.0.retain(|name| seen.insert(name.clone()));
    out.0
}

/// What a function does that says more about it, or about its class.
struct Body<'r, 'a> {
    reader: &'r Reader<'a>,
    /// What it calls its object.
    own: Option<String>,
    of_class: bool,
    /// How deep in conditions it is.
    deep: usize,
    sets: Vec<Item>,
    gaps: Vec<String>,
    old: Option<String>,
    partly: Vec<String>,
    imports: Vec<String>,
    kinds: Vec<(String, Type)>,
}

impl Body<'_, '_> {
    fn set(&mut self, name: &str, expr: &Expr, value: Value) {
        if !self.sets.iter().any(|known| known.name == name) {
            let doc = self.reader.beside(expr.range().start().to_usize());
            let line = self.reader.line(expr.range().start().to_usize());
            self.sets.push(Item { name: name.to_owned(), line, end: line, doc, node: Node::Value(value), typing: false, off: None, arm: 0, handed: false });
        }
    }

    /// The name of `self.name`.
    fn own(&self, expr: &Expr) -> Option<String> {
        let Expr::Attribute(part) = expr else { return None };
        let Expr::Name(object) = &*part.value else { return None };
        self.own.as_ref().filter(|own| object.id.as_str() == own.as_str()).map(|_| part.attr.to_string())
    }
}

impl<'a> Visitor<'a> for Body<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => for target in &assign.targets {
                let parts: Vec<&Expr> = match target {
                    Expr::Tuple(list) => list.elts.iter().collect(),
                    one => vec![one],
                };
                for part in &parts {
                    if let Some(name) = self.own(part) {
                        if name == "__dict__" {
                            self.gaps.push("a method that fills its `__dict__`".into());
                        } else if parts.len() == 1 {
                            // What was given keeps its type.
                            let mut value = self.reader.value(&assign.value, None);
                            if let Expr::Name(from) = &*assign.value {
                                value.kind = self.kinds.iter().find(|(name, _)| name == from.id.as_str()).map(|(_, kind)| kind.clone());
                            }
                            self.set(&name, part, value);
                        } else {
                            self.set(&name, part, Value::default());
                        }
                    }
                }
            },
            Stmt::AnnAssign(assign) => if let Some(name) = self.own(&assign.target) {
                let mut value = assign.value.as_ref().map(|value| self.reader.value(value, None)).unwrap_or_default();
                value.kind = Some(self.reader.kind(&assign.annotation).0);
                self.set(&name, &assign.target, value);
            },
            Stmt::Import(import) => self.imports.extend(import.names.iter().map(|name| name.name.to_string())),
            Stmt::ImportFrom(import) if import.level == 0 => self.imports.extend(import.module.iter().map(ToString::to_string)),
            // What is written inside is not run with it.
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
            _ => {}
        }
        let deeper = matches!(stmt, Stmt::If(_) | Stmt::For(_) | Stmt::While(_) | Stmt::Try(_) | Stmt::Match(_));
        self.deep += usize::from(deeper);
        walk_stmt(self, stmt);
        self.deep -= usize::from(deeper);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            let name = dotted(&call.func).unwrap_or_default();
            let first = call.arguments.args.first().and_then(dotted);
            let ours = first.is_some() && first == self.own;
            match last(&name) {
                "setattr" | "__setattr__" if ours => match call.arguments.args.get(1).and_then(literal) {
                    Some(name) => self.set(&name, expr, Value::default()),
                    None => self.gaps.push(format!("a method that calls `{}` with names of its own", last(&name))),
                },
                "update" if self.own.as_ref().is_some_and(|own| name == format!("{own}.__dict__.update") || name == format!("vars({own}).update")) => self.gaps.push("a method that fills its `__dict__`".into()),
                last if last.starts_with("warn") => {
                    let rest = &self.reader.text[call.range().start().to_usize()..call.range().end().to_usize()];
                    if rest.contains("Deprecat") || name.to_lowercase().contains("deprecat") {
                        let said = call.arguments.args.first().map(|first| self.reader.said(first)).unwrap_or_default();
                        if self.deep == 0 && self.old.is_none() {
                            self.old = Some(said);
                        } else {
                            self.partly.push(said);
                        }
                    }
                }
                _ => {}
            }
        }
        walk_expr(self, expr);
    }
}

/// Whether a function hands the name that it is asked for on to something else.
struct Handed<'n> {
    name: &'n str,
    open: bool,
    raises: bool,
}

impl<'a> Visitor<'a> for Handed<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::Raise(raise) = stmt {
            self.raises |= raise.exc.as_ref().is_some_and(|what| match &**what {
                Expr::Call(call) => dotted(&call.func),
                what => dotted(what),
            }.is_some_and(|name| last(&name) == "AttributeError"));
            return;
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            let called = dotted(&call.func).unwrap_or_default();
            let harmless = matches!(last(&called), "warn" | "get" | "startswith" | "endswith" | "format" | "warn_deprecated" | "isinstance" | "AttributeError");
            let given = call.arguments.args.iter().chain(call.arguments.keywords.iter().map(|word| &word.value)).any(|given| names(given).iter().any(|name| name == self.name) || matches!(given, Expr::FString(_)));
            self.open |= given && !harmless;
        }
        // `table[name]` fails for what it does not have, `globals()[name]` too.
        walk_expr(self, expr);
    }
}

fn getter(def: &StmtFunctionDef, own: bool) -> Getter {
    let params: Vec<&str> = def.parameters.iter_non_variadic_params().map(|param| param.name().as_str()).collect();
    let Some(name) = params.get(usize::from(own)) else { return Getter::Open };
    let mut handed = Handed { name, open: false, raises: false };
    def.body.iter().for_each(|stmt| handed.visit_stmt(stmt));
    if handed.raises && !handed.open { Getter::Closed } else { Getter::Open }
}

/// What a condition says before anything runs.
enum Test {
    /// It holds only for a type checker, or only without one.
    Typing(bool),
    Known(bool),
    Main,
    Open,
}

impl Reader<'_> {
    fn line(&self, at: usize) -> usize {
        self.lines.partition_point(|start| *start <= at)
    }

    fn slice(&self, of: impl Ranged) -> &str {
        &self.text[of.range().start().to_usize()..of.range().end().to_usize()]
    }

    /// An expression on one line.
    fn flat(&self, of: impl Ranged) -> String {
        flat(self.slice(of))
    }

    /// What a message says, also one that is put together.
    fn said(&self, expr: &Expr) -> String {
        match expr {
            Expr::FString(_) => {
                let text = self.flat(expr);
                static QUOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["'] [rRfF]{0,2}["']"#).expect("a valid pattern"));
                QUOTES.replace_all(text.trim_start_matches(['f', 'F', 'r', 'R', '"', '\'']).trim_end_matches(['"', '\'']), "").into_owned()
            }
            _ => literal(expr).map_or_else(|| self.flat(expr), |text| text.split_whitespace().collect::<Vec<_>>().join(" ")),
        }
    }

    /// `#: words` above a line or at its end.
    fn beside(&self, at: usize) -> String {
        let line = self.line(at);
        let own = |line: usize| line.checked_sub(1).and_then(|line| Some(&self.text[*self.lines.get(line)?..self.lines.get(line + 1).copied().unwrap_or(self.text.len())])).unwrap_or_default().trim();
        if let Some((_, said)) = own(line).split_once(" #: ") {
            return said.to_owned();
        }
        let mut out: Vec<&str> = Vec::new();
        for above in (1..line).rev() {
            let Some(said) = own(above).strip_prefix("#:") else { break };
            out.insert(0, said.trim());
        }
        out.join("\n")
    }

    /// A type, and what `Annotated` says about it: words, and that it is old.
    fn kind(&self, expr: &Expr) -> (Type, String) {
        if let Expr::StringLiteral(text) = expr {
            let text = text.value.to_str();
            return (Type { text: flat(text), names: names(expr) }, String::new());
        }
        if let Expr::Subscript(part) = expr
            && dotted(&part.value).is_some_and(|name| last(&name) == "Annotated")
            && let Expr::Tuple(list) = &*part.slice
            && let Some((first, rest)) = list.elts.split_first()
        {
            let mut said: Vec<String> = Vec::new();
            let mut kept: Vec<String> = Vec::new();
            for more in rest {
                let call = if let Expr::Call(call) = more { Some(call) } else { None };
                match call.and_then(|call| Some((dotted(&call.func)?, call))) {
                    Some((name, call)) if matches!(last(&name), "Doc" | "doc") => said.extend(call.arguments.args.first().map(|text| docs::clean(&self.words(text)))),
                    Some((name, call)) if last(&name) == "deprecated" => said.push(format!("DEPRECATED: {}", call.arguments.args.first().map(|text| self.said(text)).unwrap_or_default())),
                    _ => kept.push(self.flat(more)),
                }
            }
            let (inner, _) = self.kind(first);
            let text = if kept.is_empty() { inner.text } else { format!("Annotated[{}, {}]", inner.text, kept.join(", ")) };
            // A mark that something is old comes before all else.
            said.sort_by_key(|said| !said.starts_with("DEPRECATED"));
            return (Type { text, names: names(first) }, said.join("\n\n"));
        }
        (Type { text: self.flat(expr), names: names(expr) }, String::new())
    }

    /// A text with its lines.
    fn words(&self, expr: &Expr) -> String {
        literal(expr).unwrap_or_else(|| self.said(expr))
    }

    fn value(&self, expr: &Expr, kind: Option<Type>) -> Value {
        let text = self.flat(expr);
        let mut out = Value { kind, text: Some(text.chars().take(400).collect()), ..Value::default() };
        if let Expr::Call(call) = expr {
            out.call = dotted(&call.func);
            out.fields = self.fields(call);
        }
        if let Expr::Await(wait) = expr
            && let Expr::Call(call) = &*wait.value
        {
            out.call = dotted(&call.func);
        }
        out
    }

    /// The fields that a call names: `namedtuple("A", "x y")`, `TypedDict("A",
    /// {"x": int})`, `NamedTuple("A", [("x", int)])`, `Enum("A", "X Y")`.
    fn fields(&self, call: &ExprCall) -> Vec<Param> {
        let name = dotted(&call.func).unwrap_or_default();
        if !matches!(last(&name), "namedtuple" | "NamedTuple" | "TypedDict" | "Enum" | "IntEnum" | "StrEnum" | "Flag" | "IntFlag" | "make_dataclass") {
            return Vec::new();
        }
        let plain = |name: String| Param { name, ..Param::default() };
        let one = |expr: &Expr| match expr {
            Expr::Tuple(list) => list.elts.first().and_then(literal).map(|name| Param { name, kind: list.elts.get(1).map(|kind| self.kind(kind).0), ..Param::default() }),
            text => literal(text).map(plain),
        };
        match call.arguments.args.get(1) {
            Some(Expr::StringLiteral(text)) => text.value.to_str().replace(',', " ").split_whitespace().map(|name| plain(name.to_owned())).collect(),
            Some(Expr::List(list)) => list.elts.iter().filter_map(one).collect(),
            Some(Expr::Tuple(list)) => list.elts.iter().filter_map(one).collect(),
            Some(Expr::Dict(list)) => list.items.iter().filter_map(|item| Some(Param { name: literal(item.key.as_ref()?)?, kind: Some(self.kind(&item.value).0), ..Param::default() })).collect(),
            _ => Vec::new(),
        }
    }

    fn test(&self, expr: &Expr) -> Test {
        match expr {
            Expr::Name(_) | Expr::Attribute(_) if dotted(expr).is_some_and(|name| last(&name) == "TYPE_CHECKING") => Test::Typing(true),
            Expr::BooleanLiteral(value) => Test::Known(value.value),
            Expr::UnaryOp(not) if not.op == UnaryOp::Not => match self.test(&not.operand) {
                Test::Typing(on) => Test::Typing(!on),
                Test::Known(on) => Test::Known(!on),
                _ => Test::Open,
            },
            Expr::BoolOp(both) => {
                let and = both.op == ruff_python_ast::BoolOp::And;
                let parts: Vec<Test> = both.values.iter().map(|part| self.test(part)).collect();
                if parts.iter().any(|part| matches!(part, Test::Known(on) if *on != and)) { return Test::Known(!and) }
                if parts.iter().all(|part| matches!(part, Test::Known(_))) { return Test::Known(and) }
                if and && parts.iter().any(|part| matches!(part, Test::Main)) { return Test::Main }
                // `TYPE_CHECKING or x` may hold when it runs.
                if and && parts.iter().any(|part| matches!(part, Test::Typing(true))) { Test::Typing(true) } else { Test::Open }
            }
            Expr::Compare(compare) => {
                let (Some(sign), Some(right)) = (compare.ops.first(), compare.operands.get(1)) else { return Test::Open };
                let first = &compare.operands[0];
                let (sign, left) = (sign.as_str(), dotted(first).unwrap_or_default());
                if left == "__name__" {
                    return match sign {
                        "==" => Test::Main,
                        "!=" => Test::Known(true),
                        _ => Test::Open,
                    };
                }
                if left.ends_with("version_info") {
                    let numbers = |expr: &Expr| -> Option<Vec<u32>> {
                        match expr {
                            Expr::Tuple(list) => list.elts.iter().take(2).map(|part| self.slice(part).parse().ok()).collect(),
                            one => Some(vec![self.slice(one).parse().ok()?]),
                        }
                    };
                    let Some(wanted) = numbers(right) else { return Test::Open };
                    let here = [self.python.0, self.python.1];
                    let order = here[..wanted.len()].cmp(&wanted[..]);
                    // `>= (3, 12, 1)` cannot be told from here when it is close.
                    return match sign {
                        ">=" => Test::Known(order.is_ge()),
                        // (3, 14, 1) is more than (3, 14).
                        ">" => Test::Known(order.is_ge() && !(wanted.len() == 1 && order.is_eq() && matches!(first, Expr::Subscript(_)))),
                        "<" => Test::Known(order.is_lt()),
                        "<=" => Test::Known(order.is_lt()),
                        "==" => Test::Known(order.is_eq()),
                        "!=" => Test::Known(order.is_ne()),
                        _ => Test::Open,
                    };
                }
                if left == "sys.platform" || left == "os.name" {
                    let here = if left == "os.name" { if cfg!(windows) { "nt" } else { "posix" } } else if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
                    return match (sign, literal(right)) {
                        ("==", Some(system)) => Test::Known(system == here),
                        ("!=", Some(system)) => Test::Known(system != here),
                        _ => Test::Open,
                    };
                }
                Test::Open
            }
            Expr::Call(call) if dotted(&call.func).is_some_and(|name| name == "sys.platform.startswith") => match call.arguments.args.first().and_then(literal) {
                Some(system) => Test::Known((if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" }).starts_with(&system)),
                None => Test::Open,
            },
            _ => Test::Open,
        }
    }

    fn arm(&mut self, when: &When) -> When {
        self.arms += 1;
        When { arm: self.arms, ..when.clone() }
    }

    /// The statements of a file or of a class. `class` is where its methods
    /// tell what they set.
    fn block(&mut self, body: &[Stmt], when: &When, scope: &mut Scope, mut class: Option<&mut Vec<Item>>) {
        for (at, stmt) in body.iter().enumerate() {
            let start = stmt.range().start().to_usize();
            let (line, end) = (self.line(start), self.line(stmt.range().end().to_usize()));
            let item = |name: &str, doc: String, node: Node| Item { name: name.to_owned(), line, end, doc, node, typing: when.typing, off: when.off.clone(), arm: when.arm, handed: false };
            // A string below a value says what it is.
            let below = |reader: &Self| match body.get(at + 1) {
                Some(Stmt::Expr(next)) => literal(&next.value).map(|text| docs::clean(&text)),
                _ => None,
            }.unwrap_or_else(|| reader.beside(start));
            match stmt {
                Stmt::FunctionDef(def) => {
                    let name = def.name.as_str();
                    if name == "__getattr__" || name == "__getattribute__" && class.is_some() {
                        // For a type checker alone, it says that anything goes.
                        let found = getter(def, class.is_some());
                        match class {
                            None => {
                                self.getter = Some(found);
                                self.imported(&def.body, when, scope);
                            }
                            Some(_) if !matches!(found, Getter::Closed) => scope.gaps.push(format!("its `{name}`")),
                            Some(_) => {}
                        }
                    }
                    let marked = def.decorator_list.iter().filter_map(|mark| dotted(&mark.expression)).find_map(|mark| mark.strip_prefix(&format!("{name}.")).map(str::to_owned));
                    if let (Some(mark), Some(_)) = (marked, &class) {
                        if let Some(Node::Function(defs)) = scope.items.iter_mut().rev().find(|known| known.name == name).map(|known| &mut known.node)
                            && mark == "setter"
                        {
                            defs.iter_mut().for_each(|def| def.settable = true);
                        }
                        continue;
                    }
                    let found = self.function(def, class.as_deref_mut(), &mut scope.gaps);
                    scope.add(item(name, found.doc.clone(), Node::Function(vec![found])));
                }
                Stmt::ClassDef(def) => {
                    let found = self.class(def);
                    scope.add(item(def.name.as_str(), docstring(&def.body), Node::Class(found)));
                }
                Stmt::Import(import) => for name in &import.names {
                    let whole = name.name.as_str();
                    let (own, module) = name.asname.as_ref().map_or_else(|| { let first = whole.split('.').next().unwrap_or(whole); (first, first) }, |own| (own.as_str(), whole));
                    scope.add(item(own, String::new(), Node::Import { module: module.to_owned(), name: None }));
                },
                Stmt::ImportFrom(import) => {
                    let module = format!("{}{}", ".".repeat(import.level as usize), import.module.as_ref().map(ToString::to_string).unwrap_or_default());
                    for name in &import.names {
                        let own = name.asname.as_ref().unwrap_or(&name.name).as_str();
                        // The names of `*` stand under this one.
                        let entry = item(own, String::new(), Node::Import { module: module.clone(), name: Some(name.name.to_string()) });
                        if own == "*" { scope.items.push(entry) } else { scope.add(entry) }
                    }
                }
                Stmt::Assign(assign) => {
                    self.risky(stmt, scope, class.is_some());
                    for target in &assign.targets {
                        self.assign(target, &assign.value, &below(self), scope, class.is_some(), &item);
                    }
                }
                Stmt::AnnAssign(assign) => match dotted(&assign.target) {
                    Some(name) if name == "__all__" => self.all = assign.value.as_ref().map(|value| self.listed(value)),
                    Some(name) if !name.contains('.') => {
                        let (kind, said) = self.kind(&assign.annotation);
                        let doc = if said.is_empty() { below(self) } else { said };
                        let alias = last(&kind.text) == "TypeAlias";
                        let mut value = assign.value.as_ref().map(|value| self.value(value, None)).unwrap_or_default();
                        if alias {
                            value.kind = assign.value.as_ref().map(|value| self.kind(value).0);
                            value.alias = true;
                        } else {
                            value.kind = Some(kind);
                        }
                        if let (None, Some(value)) = (&class, &assign.value) {
                            self.table(&name, value);
                        }
                        scope.add(item(&name, doc, Node::Value(value)));
                    }
                    _ => {}
                },
                Stmt::TypeAlias(alias) => if let Some(name) = dotted(&alias.name) {
                    let kind = self.kind(&alias.value).0;
                    let text = format!("type {}{} = {}", name, alias.type_params.as_ref().map(|list| self.flat(&**list)).unwrap_or_default(), kind.text);
                    scope.add(item(&name, below(self), Node::Value(Value { kind: Some(kind), text: Some(text), alias: true, ..Value::default() })));
                },
                Stmt::AugAssign(more) if class.is_none() && more.op == Operator::Add && dotted(&more.target).is_some_and(|name| name == "__all__") => {
                    let list = self.listed(&more.value);
                    self.more(list);
                }
                Stmt::Delete(gone) if when.arm == 0 => for target in &gone.targets {
                    // `del table[3]` leaves the table there.
                    if let Expr::Name(name) = target {
                        scope.items.retain(|item| item.name != name.id.as_str());
                    }
                },
                Stmt::Expr(expr) => {
                    self.risky(stmt, scope, class.is_some());
                    if let Expr::Call(call) = &*expr.value {
                        self.called(call, scope);
                    }
                }
                Stmt::If(choice) => {
                    let mut left = Vec::new();
                    let arms = std::iter::once((Some(&*choice.test), &choice.body)).chain(choice.elif_else_clauses.iter().map(|arm| (arm.test.as_ref(), &arm.body)));
                    let mut settled = false;
                    for (test, body) in arms {
                        let mut inner = self.arm(when);
                        let said = test.map_or_else(|| format!("not ({})", left.join(" or ")), |test| self.flat(test));
                        let mut off = settled;
                        match test.map(|test| self.test(test)) {
                            Some(Test::Main) => continue,
                            Some(Test::Typing(true)) => inner.typing = true,
                            // What comes behind it is for a type checker.
                            Some(Test::Typing(false)) => {}
                            Some(Test::Known(true)) => settled = true,
                            Some(Test::Known(false)) => off = true,
                            None if choice.elif_else_clauses.len() == 1 && matches!(self.test(&choice.test), Test::Typing(false)) => inner.typing = true,
                            _ => {}
                        }
                        if off {
                            inner.off = Some(said.clone());
                        } else if settled && left.is_empty() {
                            // It surely runs, so it is no branch.
                            inner.arm = when.arm;
                        }
                        left.push(said);
                        self.block(body, &inner, scope, class.as_deref_mut());
                    }
                }
                Stmt::Try(attempt) => {
                    let inner = self.arm(when);
                    self.block(&attempt.body, &inner, scope, class.as_deref_mut());
                    self.block(&attempt.orelse, &inner, scope, class.as_deref_mut());
                    for handler in &attempt.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                        let inner = self.arm(when);
                        self.block(&handler.body, &inner, scope, class.as_deref_mut());
                    }
                    self.block(&attempt.finalbody, when, scope, class.as_deref_mut());
                }
                Stmt::With(with) => self.block(&with.body, when, scope, class.as_deref_mut()),
                Stmt::For(each) => {
                    let inner = self.arm(when);
                    for name in names(&each.target).into_iter().filter(|name| !name.contains('.')) {
                        scope.add(Item { arm: inner.arm, ..item(&name, String::new(), Node::Value(Value::default())) });
                    }
                    self.block(&each.body, &inner, scope, class.as_deref_mut());
                }
                Stmt::While(each) => {
                    let inner = self.arm(when);
                    self.block(&each.body, &inner, scope, class.as_deref_mut());
                }
                Stmt::Match(choice) => for case in &choice.cases {
                    let inner = self.arm(when);
                    self.block(&case.body, &inner, scope, class.as_deref_mut());
                },
                _ => {}
            }
        }
    }

    /// The imports inside a `__getattr__` are what it hands out.
    fn imported(&mut self, body: &[Stmt], when: &When, scope: &mut Scope) {
        for stmt in body {
            match stmt {
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    let mut inner = Scope::default();
                    self.block(std::slice::from_ref(stmt), &self.arm_of(when), &mut inner, None);
                    // Of what it uses itself, such as `warnings`, nothing is handed out.
                    let own = |item: &Item| matches!(&item.node, Node::Import { module, .. } if module.starts_with('.'));
                    scope.items.extend(inner.items.into_iter().filter(own));
                }
                Stmt::If(choice) => {
                    self.imported(&choice.body, when, scope);
                    choice.elif_else_clauses.iter().for_each(|arm| self.imported(&arm.body, when, scope));
                }
                Stmt::Try(attempt) => self.imported(&attempt.body, when, scope),
                _ => {}
            }
        }
    }

    fn arm_of(&self, when: &When) -> When {
        When { arm: usize::MAX, ..when.clone() }
    }

    fn assign(&mut self, target: &Expr, value: &Expr, doc: &str, scope: &mut Scope, class: bool, item: &dyn Fn(&str, String, Node) -> Item) {
        if let (Expr::Tuple(targets), Expr::Tuple(values)) = (target, value)
            && targets.elts.len() == values.elts.len()
        {
            targets.elts.iter().zip(&values.elts).for_each(|(target, value)| self.assign(target, value, "", scope, class, item));
            return;
        }
        if let Expr::Tuple(targets) = target {
            // `__getattr__, __dir__, __all__ = lazy.attach(__name__, ...)`
            let all: Vec<String> = targets.elts.iter().filter_map(dotted).collect();
            if !class && all.iter().any(|name| name == "__getattr__") {
                self.attached(value);
                return;
            }
            all.iter().filter(|name| !name.contains('.')).for_each(|name| scope.add(item(name, String::new(), Node::Value(Value::default()))));
            return;
        }
        let Some(name) = dotted(target).filter(|_| !matches!(target, Expr::Subscript(_))) else { return };
        if let Some((owner, member)) = name.rsplit_once('.') {
            // `Client.read = _read`, below the class.
            if !member.starts_with("__") && !class {
                let node = dotted(value).map_or_else(|| Node::Value(self.value(value, None)), Node::Alias);
                self.given.push((owner.to_owned(), item(member, String::new(), node)));
            }
            return;
        }
        if !class {
            match name.as_str() {
                "__all__" => {
                    self.all = Some(self.listed(value));
                    return;
                }
                "__getattr__" => {
                    let made = if let Expr::Call(call) = value { dotted(&call.func) } else { dotted(value) };
                    self.getter = Some(made.map_or(Getter::Open, Getter::Made));
                    return;
                }
                _ => self.table(&name, value),
            }
        } else if name == "__slots__" {
            for slot in strings(value) {
                scope.add(item(&slot, String::new(), Node::Value(Value::default())));
            }
            return;
        }
        let node = match dotted(value) {
            Some(other) if other != name && !matches!(value, Expr::Subscript(_)) => Node::Alias(other),
            _ => Node::Value(self.value(value, None)),
        };
        scope.add(item(&name, doc.to_owned(), node));
    }

    /// Code that may make names while it runs.
    fn risky(&mut self, stmt: &Stmt, scope: &mut Scope, class: bool) {
        static MAKES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:globals|locals|vars)\(\)\s*(?:\[[^\]]*\]\s*=[^=]|\.(?:update|setdefault)\(|\)|,)|=\s*globals\(\)\s*$|\bexec\(|\bsys\.modules\[__name__\]\s*=").expect("a valid pattern"));
        let text = self.slice(stmt);
        if !(text.contains("()") || text.contains("exec(") || text.contains("sys.modules")) {
            return;
        }
        if let Some(hit) = MAKES.find(text) {
            let line = self.line(stmt.range().start().to_usize() + hit.start());
            let what = ["globals()", "locals()", "vars()", "exec", "sys.modules"].into_iter().find(|word| hit.as_str().contains(word)).unwrap_or("globals()");
            scope.gaps.push(format!("code with `{what}` in line {line}{}", if class { " of its class" } else { "" }));
        }
    }

    /// A call that a file makes when it is loaded.
    fn called(&mut self, call: &ExprCall, scope: &mut Scope) {
        let name = dotted(&call.func).unwrap_or_default();
        let args = &call.arguments.args;
        let line = self.line(call.range().start().to_usize());
        match name.as_str() {
            "__all__.extend" | "__all__.append" => if let Some(first) = args.first() {
                let list = if name.ends_with("append") { All { names: strings(first), open: literal(first).is_none(), ..All::default() } } else { self.listed(first) };
                self.more(list);
            },
            "setattr" => {
                let owner = args.first().and_then(dotted);
                match (args.get(1).and_then(literal), owner) {
                    // `setattr(thing, "__module__", ...)` adds nothing.
                    (Some(name), _) if name.starts_with("__") => {}
                    (Some(name), Some(owner)) => self.given.push((owner, Item { name, line, end: line, doc: String::new(), node: Node::Value(Value::default()), typing: false, off: None, arm: 0, handed: false })),
                    (_, owner) => {
                        let why = format!("`setattr` in line {line}");
                        let class = owner.clone().filter(|owner| scope.items.iter().any(|item| item.name == *owner && matches!(item.node, Node::Class(_))));
                        if class.is_none() && self.slice(&call.arguments).contains("modul") {
                            scope.gaps.push(why.clone());
                        }
                        self.added.push((class.unwrap_or_default(), why));
                    }
                }
            }
            // `patch(Client)`, when `patch` sets things on what it gets.
            _ if !name.is_empty() => {
                let sets = scope.items.iter().any(|item| item.name == name && matches!(item.node, Node::Function(_)) && self.text[self.lines[item.line - 1]..].lines().take(item.end + 1 - item.line).any(|line| line.contains("setattr(")));
                if sets {
                    let given: Vec<String> = args.iter().filter_map(dotted).collect();
                    self.added.extend(given.into_iter().map(|owner| (owner, format!("`{name}` in line {line}"))));
                }
            }
            _ => {}
        }
    }

    fn more(&mut self, list: All) {
        let all = self.all.get_or_insert_default();
        all.names.extend(list.names);
        all.of.extend(list.of);
        all.open |= list.open;
    }

    /// The names in a list, and the lists that are a part of it.
    fn listed(&self, expr: &Expr) -> All {
        let mut out = All::default();
        match expr {
            Expr::List(_) | Expr::Tuple(_) | Expr::Set(_) => {
                let parts = match expr {
                    Expr::List(list) => &list.elts[..],
                    Expr::Tuple(list) => &list.elts[..],
                    Expr::Set(list) => &list.elts[..],
                    _ => &[],
                };
                for part in parts {
                    match part {
                        Expr::StringLiteral(name) => out.names.push(name.value.to_str().to_owned()),
                        Expr::Starred(inner) => {
                            let inner = self.listed(&inner.value);
                            out.names.extend(inner.names);
                            out.of.extend(inner.of);
                            out.open |= inner.open;
                        }
                        _ => out.open = true,
                    }
                }
            }
            Expr::BinOp(both) if both.op == Operator::Add => for side in [&both.left, &both.right] {
                let side = self.listed(side);
                out.names.extend(side.names);
                out.of.extend(side.of);
                out.open |= side.open;
            },
            Expr::Attribute(_) => match dotted(expr).and_then(|name| name.strip_suffix(".__all__").map(str::to_owned)) {
                Some(module) => out.of.push(module),
                None => out.open = true,
            },
            // `list(a.__all__)`, `a.__all__.copy()`, `sorted(...)`
            Expr::Call(call) => match (&*call.func, call.arguments.args.first()) {
                (Expr::Attribute(part), None) if part.attr.as_str() == "copy" => return self.listed(&part.value),
                (Expr::Name(name), Some(first)) if ["list", "tuple", "sorted", "set"].contains(&name.id.as_str()) => return self.listed(first),
                _ => out.open = true,
            },
            _ => out.open = true,
        }
        out
    }

    /// A table with names in it: `{"Name": ".module"}`, or the other way round.
    fn table(&mut self, _name: &str, value: &Expr) {
        let Expr::Dict(table) = value else { return };
        for item in &table.items {
            if let Some(key) = item.key.as_ref().and_then(literal) {
                self.tables.push((key, strings(&item.value)));
            }
        }
    }

    /// `lazy.attach(__name__, submodules={...}, submod_attrs={"module": ["name"]})`
    fn attached(&mut self, value: &Expr) {
        self.getter = Some(Getter::Open);
        let Expr::Call(call) = value else { return };
        if !dotted(&call.func).is_some_and(|name| last(&name) == "attach") {
            return;
        }
        let mut closed = false;
        let mut names = Vec::new();
        for given in call.arguments.args.iter().chain(call.arguments.keywords.iter().map(|word| &word.value)) {
            match given {
                Expr::Dict(table) => for item in &table.items {
                    if let Some(key) = item.key.as_ref().and_then(literal) {
                        let own = strings(&item.value);
                        names.extend(own.iter().cloned());
                        self.tables.push((key, own));
                        closed = true;
                    }
                },
                Expr::Set(_) | Expr::List(_) => {
                    names.extend(strings(given));
                    closed = true;
                }
                _ => {}
            }
        }
        if closed {
            self.getter = Some(Getter::Closed);
            self.all = Some(All { names, ..All::default() });
        }
    }

    fn marks(&self, list: &[Decorator], class: bool) -> (Vec<String>, Option<String>) {
        let (mut marks, mut old) = (Vec::new(), None);
        for mark in list {
            let expr = &mark.expression;
            let call = if let Expr::Call(call) = expr { Some(call) } else { None };
            let name = dotted(call.map_or(expr, |call| &call.func)).unwrap_or_default();
            let word = last(&name).to_lowercase();
            if word.contains("deprecat") && !word.contains("param") && !word.contains("arg") && !word.contains("kwarg") {
                // What it says stands in one of its texts, seldom in the first.
                let texts: Vec<String> = call.into_iter().flat_map(|call| call.arguments.args.iter().chain(call.arguments.keywords.iter().map(|word| &word.value))).filter(|given| matches!(given, Expr::StringLiteral(_) | Expr::FString(_))).map(|given| self.said(given)).collect();
                let said = texts.iter().find(|text| text.contains(' ')).cloned().unwrap_or_else(|| call.map(|call| self.flat(&call.arguments)).unwrap_or_default());
                old = Some(said);
                continue;
            }
            let own = matches!(last(&name), "overload" | "property" | "classmethod" | "staticmethod" | "override" | "wraps" | "no_type_check" | "set_module" | "setmodule" | "array_function_dispatch" | "_api_status" | "finalize_array_function_like" | "set_array_function_like_doc" | "xp_capabilities") || class && matches!(last(&name), "final" | "total_ordering");
            if !own {
                marks.push(format!("@{}", self.flat(expr)));
            }
        }
        (marks, old)
    }

    fn function(&mut self, def: &StmtFunctionDef, class: Option<&mut Vec<Item>>, gaps: &mut Vec<String>) -> Def {
        let start = def.name.range().start().to_usize();
        let doc = docstring(&def.body);
        let mut out = Def { name: def.name.to_string(), line: self.line(start), end: self.line(def.range().end().to_usize()), doc, waits: def.is_async, body: def.body.iter().find(|stmt| !matches!(stmt, Stmt::Expr(one) if matches!(&*one.value, Expr::StringLiteral(_) | Expr::EllipsisLiteral(_)))).map(|stmt| self.line(stmt.range().start().to_usize())), generics: def.type_params.as_ref().map(|list| self.flat(&**list)).unwrap_or_default(), ..Def::default() };
        let list = &def.parameters;
        let one = |param: &ruff_python_ast::Parameter, stars: &'static str, default: Option<&Expr>| {
            let (kind, doc) = param.annotation().map(|kind| self.kind(kind)).map_or((None, String::new()), |(kind, doc)| (Some(kind), doc));
            Param { name: param.name.to_string(), stars, kind, default: default.map(|value| self.flat(value).chars().take(300).collect()), doc }
        };
        for param in list.posonlyargs.iter().chain(&list.args) {
            out.params.push(one(&param.parameter, "", param.default()));
        }
        out.positional = list.posonlyargs.len();
        out.params.extend(list.vararg.iter().map(|param| one(param, "*", None)));
        out.keyword = if list.kwonlyargs.is_empty() { usize::MAX } else { out.params.len() };
        out.params.extend(list.kwonlyargs.iter().map(|param| one(&param.parameter, "", param.default())));
        out.params.extend(list.kwarg.iter().map(|param| one(param, "**", None)));
        out.returns = def.returns.as_ref().map(|kind| self.kind(kind).0);
        for name in def.decorator_list.iter().filter_map(|mark| dotted(if let Expr::Call(call) = &mark.expression { &call.func } else { &mark.expression })) {
            match last(&name) {
                "overload" => out.overload = true,
                "classmethod" | "abstractclassmethod" => out.role = Role::OfClass,
                "staticmethod" | "abstractstaticmethod" => out.role = Role::Static,
                word if class.is_some() && (word.ends_with("property") || word.ends_with("attribute") || word == "reify") => out.role = Role::Property,
                _ => {}
            }
        }
        out.wraps = wraps(&def.decorator_list);
        (out.marks, out.old) = self.marks(&def.decorator_list, false);
        out.marks.retain(|mark| !matches!(last(mark.trim_start_matches('@')), "abstractclassmethod" | "abstractstaticmethod") && !(out.role == Role::Property && last(mark.trim_start_matches('@')) == "cached_property"));
        // Only a method has an object.
        let own = class.as_ref().and_then(|_| out.params.first()).filter(|_| out.role != Role::Static).map(|param| param.name.clone());
        let of_class = out.role == Role::OfClass || matches!(def.name.as_str(), "__new__" | "__init_subclass__" | "__class_getitem__");
        let kinds = out.params.iter().filter_map(|param| Some((param.name.clone(), param.kind.clone()?))).collect();
        let mut body = Body { reader: self, own, of_class, deep: 0, sets: Vec::new(), gaps: Vec::new(), old: None, partly: Vec::new(), imports: Vec::new(), kinds };
        def.body.iter().for_each(|stmt| body.visit_stmt(stmt));
        let Body { sets, gaps: more, old, partly, imports, of_class, .. } = body;
        out.old = out.old.or(old);
        (out.partly, out.imports) = (partly, imports);
        if let Some(known) = class {
            // `cls.x = 1` in a factory is of the class, too.
            for set in sets.into_iter().filter(|set| !of_class || !set.name.starts_with("__")) {
                match known.iter_mut().find(|other| other.name == set.name) {
                    // `__init__` says the most about it.
                    Some(other) => if matches!((&other.node, &set.node), (Node::Value(old), Node::Value(new)) if old.kind.is_none() && new.kind.is_some()) { *other = set },
                    None => known.push(set),
                }
            }
            more.into_iter().for_each(|gap| if !gaps.contains(&gap) { gaps.push(gap) });
        }
        out
    }

    fn class(&mut self, def: &StmtClassDef) -> Class {
        let mut out = Class { generics: def.type_params.as_ref().map(|list| self.flat(&**list)).unwrap_or_default(), bases: Vec::new(), keywords: Vec::new(), marks: Vec::new(), wraps: wraps(&def.decorator_list), old: None, scope: Scope::default(), sets: Vec::new(), again: Vec::new() };
        if let Some(given) = &def.arguments {
            // `*bases` cannot be followed.
            out.bases.extend(given.args.iter().map(|base| Base { text: self.flat(base), name: dotted(base) }));
            out.keywords.extend(given.keywords.iter().map(|word| (word.arg.as_ref().map(ToString::to_string).unwrap_or_else(|| "**".into()), self.flat(&word.value))));
        }
        (out.marks, out.old) = self.marks(&def.decorator_list, true);
        let (all, getter) = (self.all.take(), self.getter.take());
        let (mut scope, mut sets) = (Scope::default(), Vec::new());
        self.block(&def.body, &When::default(), &mut scope, Some(&mut sets));
        (self.all, self.getter) = (all, getter);
        // What is declared needs no second mention.
        let declared = |set: &Item| scope.items.iter().any(|item| item.name == set.name);
        out.again = sets.iter().filter(|set| declared(set)).map(|set| set.name.clone()).collect();
        sets.retain(|set| !declared(set));
        (out.scope, out.sets) = (scope, sets);
        out
    }
}

/// What decorators are called: `functools.cache`, also of a call.
fn wraps(list: &[Decorator]) -> Vec<String> {
    list.iter().map(|mark| dotted(if let Expr::Call(call) = &mark.expression { &call.func } else { &mark.expression }).unwrap_or_default()).collect()
}

/// All texts in an expression.
fn strings(expr: &Expr) -> Vec<String> {
    struct Strings(Vec<String>);
    impl<'a> Visitor<'a> for Strings {
        fn visit_expr(&mut self, expr: &'a Expr) {
            match literal(expr) {
                Some(text) => self.0.push(text),
                None => walk_expr(self, expr),
            }
        }
    }
    let mut out = Strings(Vec::new());
    out.visit_expr(expr);
    out.0
}

/// A piece of source on one line, without its comments. Texts stay as they are.
pub fn flat(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '#' {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if c == '"' || c == '\'' {
            let mark = if rest.starts_with(&c.to_string().repeat(3)) { &rest[..3] } else { &rest[..1] };
            let mut end = mark.len();
            while end < rest.len() && !rest[end..].starts_with(mark) {
                end += if rest[end..].starts_with('\\') { 1 + rest[end + 1..].chars().next().map_or(0, char::len_utf8) } else { rest[end..].chars().next().map_or(1, char::len_utf8) };
            }
            let end = (end + mark.len()).min(rest.len());
            out.push_str(&if rest[..end].contains('\n') { rest[..end].split_whitespace().collect::<Vec<_>>().join(" ") } else { rest[..end].to_owned() });
            rest = &rest[end..];
        } else if c.is_whitespace() || c == '\\' && rest[1..].starts_with(['\n', '\r']) {
            if !out.ends_with([' ', '(', '[', '{']) {
                out.push(' ');
            }
            rest = rest[1..].trim_start();
        } else {
            if matches!(c, ')' | ']' | '}') {
                out.truncate(out.trim_end().len());
                // `(a,)` is a tuple; `[a, b,]` needs no comma.
                if out.ends_with(',') && (c != ')' || out.matches(',').count() > 1) {
                    out.pop();
                }
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out.trim().to_owned()
}

/// How the `__getattr__` that a function makes treats what it does not know.
pub fn made(source: &str) -> Getter {
    let parsed = ruff_python_parser::parse_unchecked_source(source, PySourceType::Python);
    struct Inner(Option<Getter>);
    impl<'a> Visitor<'a> for Inner {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(def) if def.name.as_str() == "__getattr__" => self.0 = Some(getter(def, false)),
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut inner = Inner(None);
    parsed.syntax().body.iter().for_each(|stmt| inner.visit_stmt(stmt));
    inner.0.unwrap_or(Getter::Open)
}
