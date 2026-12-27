//! Takes Go code apart into its words and marks, with the semicolons that the
//! compiler puts at the ends of lines. Comments stand beside them.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    Number,
    /// `"..."` or a raw text.
    Text,
    Rune,
    /// A mark of one sign that means something to a declaration.
    Mark(u8),
    /// `:=`
    Define,
    /// `...`
    Dots,
    /// `<-`
    Arrow,
    /// Any other operator.
    Sign,
    /// A semicolon, written or not, and the end of the file.
    End,
}

#[derive(Debug, Clone, Copy)]
pub struct Token {
    pub kind: Kind,
    pub from: usize,
    pub to: usize,
    pub line: usize,
    /// So many comments began before it.
    pub notes: usize,
}

/// A comment, with the lines on which it begins and ends.
#[derive(Debug, Clone, Copy)]
pub struct Note {
    pub from: usize,
    pub to: usize,
    pub line: usize,
    pub last: usize,
}

pub struct Scan<'t> {
    pub text: &'t str,
    pub tokens: Vec<Token>,
    pub notes: Vec<Note>,
}

/// Whether the compiler ends a statement when a line ends behind this word.
fn ends(word: &str) -> bool {
    !keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
}

pub fn keyword(word: &str) -> bool {
    matches!(word, "break" | "case" | "chan" | "const" | "continue" | "default" | "defer" | "else" | "fallthrough" | "for" | "func" | "go" | "goto" | "if" | "import" | "interface" | "map" | "package" | "range" | "return" | "select" | "struct" | "switch" | "type" | "var")
}

/// Whether others can use a name.
pub fn exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

impl<'t> Scan<'t> {
    pub fn of(text: &'t str) -> Self {
        let bytes = text.as_bytes();
        let mut out = Self { text, tokens: Vec::with_capacity(bytes.len() / 5), notes: Vec::new() };
        let (mut at, mut line) = (if text.starts_with('\u{feff}') { 3 } else { 0 }, 1);
        while let Some(byte) = bytes.get(at).copied() {
            let next = bytes.get(at + 1).copied().unwrap_or_default();
            match byte {
                b'\n' => {
                    out.close(at, line);
                    line += 1;
                    at += 1;
                }
                b' ' | b'\t' | b'\r' => at += 1,
                b'/' if next == b'/' => {
                    let end = bytes[at..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |end| at + end);
                    out.notes.push(Note { from: at, to: end, line, last: line });
                    at = end;
                }
                b'/' if next == b'*' => {
                    let end = text[at + 2..].find("*/").map_or(bytes.len(), |end| at + end + 4);
                    let lines = bytes[at..end].iter().filter(|byte| **byte == b'\n').count();
                    // One that goes over lines ends a statement as they do.
                    if lines > 0 {
                        out.close(at, line);
                    }
                    out.notes.push(Note { from: at, to: end, line, last: line + lines });
                    line += lines;
                    at = end;
                }
                _ => {
                    let (kind, end) = token(text, at);
                    out.tokens.push(Token { kind, from: at, to: end, line, notes: out.notes.len() });
                    if byte == b'`' {
                        line += bytes[at..end].iter().filter(|byte| **byte == b'\n').count();
                    }
                    at = end;
                }
            }
        }
        out.close(bytes.len(), line);
        out.tokens.push(Token { kind: Kind::End, from: bytes.len(), to: bytes.len(), line, notes: out.notes.len() });
        out
    }

    /// Ends the statement at the end of a line, where that is one.
    fn close(&mut self, at: usize, line: usize) {
        let Some(last) = self.tokens.last() else { return };
        let word = &self.text[last.from..last.to];
        let closes = match last.kind {
            Kind::Word => ends(word),
            Kind::Number | Kind::Text | Kind::Rune => true,
            Kind::Mark(mark) => matches!(mark, b')' | b']' | b'}'),
            Kind::Sign => word == "++" || word == "--",
            _ => false,
        };
        if closes {
            self.tokens.push(Token { kind: Kind::End, from: at, to: at, line, notes: self.notes.len() });
        }
    }

    pub fn word(&self, at: usize) -> &'t str {
        self.tokens.get(at).map_or("", |token| &self.text[token.from..token.to])
    }

    pub fn kind(&self, at: usize) -> Kind {
        self.tokens.get(at).map_or(Kind::End, |token| token.kind)
    }

    pub fn is(&self, at: usize, mark: u8) -> bool {
        self.kind(at) == Kind::Mark(mark)
    }

    /// Whether this keyword stands here.
    pub fn says(&self, at: usize, word: &str) -> bool {
        self.kind(at) == Kind::Word && self.word(at) == word
    }

    /// Where the bracket that opens here is closed. None when it is not.
    pub fn closing(&self, at: usize) -> Option<usize> {
        let mut open = 0usize;
        for (place, token) in self.tokens.iter().enumerate().skip(at) {
            match token.kind {
                Kind::Mark(b'(' | b'[' | b'{') => open += 1,
                Kind::Mark(b')' | b']' | b'}') => {
                    open = open.checked_sub(1)?;
                    if open == 0 {
                        return Some(place);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Code on one line, without its comments.
    pub fn flat(&self, range: Range<usize>) -> String {
        let mut out = String::new();
        for at in range.clone() {
            let token = self.tokens[at];
            let opened = out.ends_with(['(', '[']) || out.is_empty();
            let closes = matches!(token.kind, Kind::Mark(b')' | b']'));
            if token.kind == Kind::End {
                // `{` and `}` say enough by themselves.
                if at + 1 < range.end && !self.is(at + 1, b'}') {
                    out.push(';');
                }
                continue;
            }
            if closes && out.ends_with(',') {
                out.pop();
            }
            if at > range.start && self.tokens[at - 1].to < token.from && !opened && !closes || out.ends_with(';') {
                out.push(' ');
            }
            out.push_str(self.word(at));
        }
        out
    }
}

/// The kind of what begins here, and where it ends.
fn token(text: &str, at: usize) -> (Kind, usize) {
    let bytes = text.as_bytes();
    let rest = &bytes[at..];
    let first = text[at..].chars().next().unwrap_or(' ');
    if first == '_' || first.is_alphabetic() {
        let end = text[at..].find(|c: char| !(c == '_' || c.is_alphanumeric())).map_or(bytes.len(), |end| at + end);
        return (Kind::Word, end);
    }
    if first.is_ascii_digit() || first == '.' && rest.get(1).is_some_and(u8::is_ascii_digit) {
        let mut end = at + 1;
        while let Some(byte) = bytes.get(end) {
            let signed = matches!(byte, b'+' | b'-') && matches!(bytes[end - 1], b'e' | b'E' | b'p' | b'P') && !(rest.starts_with(b"0x") && matches!(bytes[end - 1], b'e' | b'E'));
            if !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.') || signed) {
                break;
            }
            end += 1;
        }
        return (Kind::Number, end);
    }
    let quoted = |mark: u8| {
        let mut end = at + 1;
        while let Some(byte) = bytes.get(end) {
            match byte {
                b'\\' => end += 1,
                b'\n' => return end,
                byte if *byte == mark => return end + 1,
                _ => {}
            }
            end += 1;
        }
        bytes.len()
    };
    match first {
        '"' => return (Kind::Text, quoted(b'"')),
        '\'' => return (Kind::Rune, quoted(b'\'')),
        // Nothing is escaped in a raw text.
        '`' => return (Kind::Text, bytes[at + 1..].iter().position(|byte| *byte == b'`').map_or(bytes.len(), |end| at + end + 2)),
        ';' => return (Kind::End, at + 1),
        _ => {}
    }
    if rest.starts_with(b"...") {
        return (Kind::Dots, at + 3);
    }
    for sign in ["<<=", ">>=", "&^=", "&&", "||", "<<", ">>", "&^", "++", "--", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="] {
        if rest.starts_with(sign.as_bytes()) {
            return (Kind::Sign, at + sign.len());
        }
    }
    if rest.starts_with(b":=") {
        return (Kind::Define, at + 2);
    }
    if rest.starts_with(b"<-") {
        return (Kind::Arrow, at + 2);
    }
    match rest[0] {
        mark @ (b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b'.' | b':' | b'=' | b'*' | b'&' | b'~' | b'|') => (Kind::Mark(mark), at + 1),
        _ => (Kind::Sign, at + first.len_utf8()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(code: &str) -> Vec<&str> {
        let scan = Scan::of(code);
        (0..scan.tokens.len() - 1).map(|at| if scan.kind(at) == Kind::End { ";" } else { scan.word(at) }).collect()
    }

    #[test]
    fn code_falls_into_words_and_marks() {
        assert_eq!(words("x := a.B(1.5e+3, 'a', '\\'')\n"), ["x", ":=", "a", ".", "B", "(", "1.5e+3", ",", "'a'", ",", "'\\''", ")", ";"]);
        assert_eq!(words("return\nf(xs...)"), ["return", ";", "f", "(", "xs", "...", ")", ";"]);
        assert_eq!(words("a := `\\` + \"`\\\"\" // `\nb<-c"), ["a", ":=", "`\\`", "+", "\"`\\\"\"", ";", "b", "<-", "c", ";"]);
        assert_eq!(words("if a &&\n b { /* one\n two */ }"), ["if", "a", "&&", "b", "{", "}", ";"]);
        assert_eq!(words("0x1e+2"), ["0x1e", "+", "2", ";"]);
        assert_eq!(words("größe++"), ["größe", "++", ";"]);
    }

    #[test]
    fn a_line_is_known_behind_texts_and_comments() {
        let scan = Scan::of("a := `\n\n`\n/*\n*/\n// one\nb");
        let last = scan.tokens.iter().rfind(|token| token.kind == Kind::Word).unwrap();
        assert_eq!((last.line, last.notes), (7, 2));
    }

    #[test]
    fn code_can_be_put_on_one_line() {
        let scan = Scan::of("func(\n\ta int, // one\n\tb ...string,\n) struct {\n\tA int\n\tB int\n}");
        assert_eq!(scan.flat(0..scan.tokens.len() - 2), "func(a int, b ...string) struct { A int; B int }");
    }
}
