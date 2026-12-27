//! Declarations of Go in lines, as short as they can be read, and what their
//! doc comments say as Markdown.

use super::read::{Field, Func, Item, Node, Shape, Type};
use super::scan::exported;
use crate::answer::{Line, wide};

/// A doc comment as Markdown: what is set in stands between fences there. What
/// it says of its end is told apart.
pub fn prose(doc: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code = false;
    for part in doc.split("\n\n").filter(|part| !part.starts_with("Deprecated:")) {
        for line in part.lines().chain([""]) {
            let item = line.trim_start();
            let list = item.starts_with("- ") || item.starts_with("* ") || item.starts_with("• ") || item.split_once(['.', ')']).is_some_and(|(number, rest)| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) && rest.starts_with(' '));
            let set = line.starts_with([' ', '\t']) && !item.is_empty() && !(list && !code);
            if set != code && !(code && item.is_empty()) {
                out.push("```".into());
                code = set;
            }
            out.push(if code { line.to_owned() } else { item.replacen("• ", "- ", 1) });
        }
    }
    if code {
        out.push("```".into());
    }
    out.join("\n").trim_end().to_owned()
}

/// What a doc comment says to use instead. Its paragraph begins with `Deprecated:`.
pub fn old(doc: &str) -> Option<String> {
    let part = doc.split("\n\n").find_map(|part| part.trim_start().strip_prefix("Deprecated:"))?;
    Some(part.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches('.').to_owned())
}

/// The line that declares a function or a method.
pub fn func(item: &Item, func: &Func) -> String {
    let of = func.of.as_ref().map(|of| format!("{} ", of.text)).unwrap_or_default();
    format!("func {of}{}{}{}", item.name, func.generics, func.sign.text)
}

/// The same without the word in front, for a list: `Client.Do(req *Request) error`.
pub fn call(item: &Item, func: &Func) -> String {
    let of = func.of.as_ref().map(|of| format!("{}.", of.name)).unwrap_or_default();
    format!("{of}{}{}{}", item.name, func.generics, func.sign.text)
}

/// A field, or what an interface asks for.
pub fn field(field: &Field) -> String {
    if field.embedded {
        return field.kind.text.clone();
    }
    if matches!(&field.kind.shape, Shape::Func(sign) if field.kind.text == sign.text) {
        return format!("{}{}", field.name, field.kind.text);
    }
    let tag = if field.tag.is_empty() || field.tag.len() > 60 { String::new() } else { format!(" `{}`", field.tag) };
    format!("{} {}{tag}", field.name, kind(&field.kind))
}

/// A type on one line. The fields of a struct that has no name are kept.
pub fn kind(kind: &Type) -> String {
    wide(&kind.text, 300)
}

pub fn value(item: &Item) -> String {
    let (word, value) = match &item.node {
        Node::Const(value) => ("const", value),
        Node::Var(value) => ("var", value),
        _ => return item.name.clone(),
    };
    let kind = value.kind.as_ref().map(|kind| format!(" {}", kind.text)).unwrap_or_default();
    let text = if value.text.is_empty() { String::new() } else { format!(" = {}", wide(&value.text, 160)) };
    format!("{word} {}{kind}{text}", item.name)
}

/// The head of a type and what stands between its braces, for others to use.
pub fn declared(item: &Item) -> Vec<Line> {
    let Node::Type(own) = &item.node else { return Vec::new() };
    let head = format!("type {}{} {}", item.name, own.generics, if own.alias { "= " } else { "" });
    let (word, fields) = match &own.kind.shape {
        Shape::Struct(fields) => ("struct", fields),
        Shape::Interface(fields) => ("interface", fields),
        _ => return vec![Line { name: item.name.clone(), ..Line::plain(format!("{head}{}", kind(&own.kind))) }],
    };
    // `[]struct{ ... }` has the shape of what is in it no more.
    if fields.is_empty() {
        return vec![Line { name: item.name.clone(), ..Line::plain(format!("{head}{word}{{}}")) }];
    }
    let mut out = vec![Line::plain(format!("{head}{word} {{"))];
    let mut hidden = 0;
    for one in fields {
        if !one.embedded && !exported(&one.name) {
            hidden += 1;
            continue;
        }
        let note = old(&one.doc).map(|said| if said.is_empty() { "deprecated".to_owned() } else { format!("deprecated: {}", wide(&said, 200)) });
        out.push(Line { name: one.name.clone(), doc: if note.is_some() { String::new() } else { prose(&one.doc) }, note, ..Line::plain(format!("  {}", field(one))) });
    }
    if hidden > 0 {
        let what = if word == "struct" { format!("  // and {hidden} fields of its own that others cannot use") } else { "  // it asks for methods that only its own package can have, so nobody else can implement it".to_owned() };
        out.push(Line::plain(if hidden == 1 { what.replace("1 fields", "1 field") } else { what }));
    }
    out.push(Line::plain("}"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answer::said;

    #[test]
    fn a_doc_comment_is_read_as_markdown() {
        let doc = "Get sends it, e.g.\n\n\tresp, err := Get(url)\n\tresp.Body.Close()\n\nIt fails when:\n  - the server is gone\n  - the time is up\n\nDeprecated: Use [Do]\ninstead.";
        assert_eq!(said(&prose(doc), 600).unwrap(), "Get sends it, e.g. It fails when: the server is gone; the time is up");
        assert_eq!(old(doc).unwrap(), "Use [Do] instead");
        assert_eq!((old("Not Deprecated: x"), prose("")), (None, String::new()));
    }
}
