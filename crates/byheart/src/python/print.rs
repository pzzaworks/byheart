//! Puts Python declarations in lines, with what each part of them is for.

use super::docs::Doc;
use super::read::{Def, Item, Node, Param, Role, Value};
use crate::answer::{Line, wide};

/// A signature that is longer gets a line for each parameter.
const LONG: usize = 150;

/// `name: type = default`
fn param(one: &Param, short: bool) -> String {
    let kind = one.kind.as_ref().map(|kind| format!(": {}", wide(&kind.text, if short { 120 } else { 400 }))).unwrap_or_default();
    let default = one.default.as_ref().map(|value| if kind.is_empty() { format!("={}", wide(value, 80)) } else { format!(" = {}", wide(value, 120)) }).unwrap_or_default();
    format!("{}{}{kind}{default}", one.stars, one.name)
}

/// The parameters as they stand between the brackets, with `/` and `*`.
fn params(def: &Def, short: bool) -> Vec<(String, Option<&Param>)> {
    let mut out: Vec<(String, Option<&Param>)> = Vec::new();
    for (at, one) in def.params.iter().enumerate() {
        if at == def.keyword && !def.params[..at].iter().any(|one| one.stars == "*") {
            out.push(("*".into(), None));
        }
        out.push((param(one, short), Some(one)));
        if at + 1 == def.positional {
            out.push(("/".into(), None));
        }
    }
    out
}

fn begins(def: &Def) -> String {
    format!("{}def {}{}(", if def.waits { "async " } else { "" }, def.name, def.generics)
}

fn ends(def: &Def) -> String {
    format!("){}", def.returns.as_ref().map(|kind| format!(" -> {}", kind.text)).unwrap_or_default())
}

/// How a method is reached, when it is not simply called on an object.
fn marks(def: &Def) -> String {
    let role = match def.role {
        Role::OfClass => "@classmethod ",
        Role::Static => "@staticmethod ",
        Role::Property | Role::Plain => "",
    };
    format!("{role}{}", def.marks.iter().filter(|mark| !mark.contains("property")).map(|mark| format!("{} ", wide(mark, 80))).collect::<String>())
}

/// A function on one line. A property is told as the value that it is.
pub fn short(def: &Def, doc: &Doc) -> Line {
    let text = if def.role == Role::Property {
        format!("{}{}", def.name, def.returns.as_ref().map(|kind| format!(": {}", kind.text)).unwrap_or_default())
    } else {
        format!("{}{}{}{}", marks(def), begins(def), params(def, true).into_iter().map(|(text, _)| text).collect::<Vec<_>>().join(", "), ends(def))
    };
    let note = if def.role == Role::Property { Some(if def.settable { "a property, which can be set" } else { "a property" }.to_owned()) } else { None };
    Line { text, doc: doc.about.clone(), note, name: def.name.clone() }
}

/// What is said about a parameter, and whether it is out of date.
fn told(one: &Param, doc: &Doc) -> (String, Option<String>) {
    let known = doc.params.iter().find(|(name, ..)| *name == one.name);
    let mut words = if one.doc.is_empty() { known.map(|(.., words)| words.clone()).unwrap_or_default() } else { one.doc.clone() };
    let mut note = None;
    if let Some(rest) = words.strip_prefix("DEPRECATED:") {
        let (old, rest) = rest.split_once("\n\n").unwrap_or((rest, ""));
        note = Some(format!("deprecated: {}", old.trim()));
        words = rest.to_owned();
    }
    // Without a type in the code, the one of the words is all there is.
    if let Some((_, kind, _)) = known.filter(|(_, kind, _)| one.kind.is_none() && !kind.is_empty()) {
        words = if words.is_empty() { format!("({kind})") } else { format!("({kind}) {words}") };
    }
    (words, note)
}

/// A function with a line for each parameter that needs one.
pub fn long(def: &Def, doc: &Doc, indent: &str) -> Vec<Line> {
    let one = short(def, doc);
    let said = def.params.iter().any(|one| { let (words, note) = told(one, doc); !words.is_empty() || note.is_some() });
    if def.role == Role::Property || !said && one.text.chars().count() <= LONG {
        return vec![Line { text: format!("{indent}{}", one.text), doc: String::new(), ..one }];
    }
    let mut out = vec![Line { name: def.name.clone(), ..Line::plain(format!("{indent}{}{}", marks(def), begins(def))) }];
    for (text, of) in params(def, false) {
        let text = format!("{indent}  {text},");
        out.push(match of {
            Some(one) => {
                let (doc, note) = told(one, doc);
                Line { text, doc, note, name: one.name.clone() }
            }
            None => Line::plain(text),
        });
    }
    out.push(Line::plain(format!("{indent}{}", ends(def))));
    out
}

/// A value: `limit: int = 3`.
pub fn value(name: &str, value: &Value) -> String {
    if value.alias && value.text.as_ref().is_some_and(|text| text.starts_with("type ")) {
        return value.text.clone().unwrap_or_default();
    }
    let kind = value.kind.as_ref().filter(|_| !value.alias).map(|kind| format!(": {}", kind.text)).unwrap_or_default();
    let text = value.text.as_ref().filter(|text| *text != "...").map(|text| format!(" = {}", wide(text, 160))).unwrap_or_default();
    format!("{name}{kind}{text}")
}

/// A field of a class, with what is said about it there or in the class.
pub fn field(item: &Item, doc: &Doc, indent: &str) -> Line {
    let text = match &item.node {
        Node::Value(own) => value(&item.name, own),
        Node::Alias(path) => format!("{} = {path}", item.name),
        _ => item.name.clone(),
    };
    let said = doc.params.iter().find(|(name, ..)| *name == item.name);
    let mut words = if item.doc.is_empty() { said.map(|(_, _, words)| words.clone()).unwrap_or_default() } else { item.doc.clone() };
    if words.is_empty() && let Node::Value(own) = &item.node {
        words = described(own.text.as_deref().unwrap_or_default()).unwrap_or_default();
    }
    let mut note = None;
    if let Some(rest) = words.strip_prefix("DEPRECATED:") {
        let (old, rest) = rest.split_once("\n\n").unwrap_or((rest, ""));
        note = Some(format!("deprecated: {}", old.trim()));
        words = rest.to_owned();
    }
    Line { text: format!("{indent}{text}"), doc: super::docs::plain(&words), note, name: item.name.clone() }
}

/// `Field(description="...")`
fn described(text: &str) -> Option<String> {
    let rest = text.split_once("description=")?.1;
    let mark = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    rest[1..].split(mark).next().map(str::to_owned)
}

/// `field(default=3)`, `Field(...)`, `attr.ib()`: what is needed has no default.
pub fn needed(text: &str) -> bool {
    text == "..." || (text.contains("ield(") || text.contains("ib(")) && !text.contains("default") && !text.contains("factory") && (text.contains("(...") || text.contains("()") || text.contains("(description") || text.contains("(validator") || text.contains("(alias"))
}

/// How a class is called to make one, from its fields.
pub fn made(name: &str, fields: &[&Item]) -> String {
    let one = |item: &&Item| {
        let Node::Value(value) = &item.node else { return item.name.clone() };
        let text = value.text.as_deref().unwrap_or("...");
        if needed(text) { item.name.clone() } else { format!("{}=...", item.name) }
    };
    format!("{name}({})", fields.iter().map(one).collect::<Vec<_>>().join(", "))
}
