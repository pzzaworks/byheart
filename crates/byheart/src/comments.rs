//! Code without its comments, with everything else where it was.

use crate::claim::Language;

/// Puts spaces in place of comments. A comment mark inside a string, a
/// template or a regular expression is none.
pub fn blank(code: &str, language: Language) -> String {
    let bytes = code.as_bytes();
    let mut out = bytes.to_vec();
    let line_end = |at: usize| bytes[at..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |end| at + end);
    let after = |at: usize, mark: &[u8]| bytes[at..].windows(mark.len()).position(|part| part == mark).map_or(bytes.len(), |end| at + end + mark.len());
    let slashes = matches!(language, Language::Script | Language::Rust | Language::Go);
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let end = match rest[0] {
            b'/' if slashes && rest.starts_with(b"//") => line_end(at),
            b'/' if slashes && rest.starts_with(b"/*") => after((at + 2).min(bytes.len()), b"*/"),
            b'#' if language == Language::Python => line_end(at),
            // A text in the code is mostly its documentation, examples included.
            b'"' | b'\'' if language == Language::Python && (rest.starts_with(b"\"\"\"") || rest.starts_with(b"'''")) => after(at + 3, &rest[..3]),
            _ => {
                at = skip(bytes, at, language);
                continue;
            }
        };
        out[at..end].iter_mut().filter(|byte| **byte != b'\n').for_each(|byte| *byte = b' ');
        at = end;
    }
    // Comments begin and end between characters.
    String::from_utf8_lossy(&out).into_owned()
}

/// The end of the string that opens at `at`, or the next byte.
pub fn skip(bytes: &[u8], at: usize, language: Language) -> usize {
    let close = |from: usize, mark: u8, lines: bool| {
        let mut at = from;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 1,
                b'\n' if !lines => return at,
                byte if byte == mark => return at + 1,
                _ => {}
            }
            at += 1;
        }
        bytes.len()
    };
    match (bytes[at], language) {
        (b'"', Language::Rust) => close(at + 1, b'"', true),
        (b'r', Language::Rust) if at == 0 || !bytes[at - 1].is_ascii_alphanumeric() => {
            let hashes = bytes[at + 1..].iter().take_while(|byte| **byte == b'#').count();
            if bytes.get(at + 1 + hashes) != Some(&b'"') {
                return at + 1;
            }
            let mark = [b"\"".as_slice(), &vec![b'#'; hashes]].concat();
            let from = at + 2 + hashes;
            bytes[from..].windows(mark.len()).position(|part| part == mark).map_or(bytes.len(), |end| from + end + mark.len())
        }
        // `'a'` and `'\n'`, but not the lifetime `'a`.
        (b'\'', Language::Rust | Language::Go) => match bytes.get(at + 1) {
            Some(b'\\') => close(at + 1, b'\'', false),
            _ => bytes[at + 1..].iter().take(5).skip(1).position(|byte| *byte == b'\'').map_or(at + 1, |end| at + end + 3),
        },
        (b'"' | b'\'', _) => close(at + 1, bytes[at], false),
        (b'`', Language::Script | Language::Go) => close(at + 1, b'`', true),
        (b'/', Language::Script) => {
            // A slash divides behind a value, and opens an expression elsewhere.
            let before = bytes[..at].iter().rev().find(|byte| !byte.is_ascii_whitespace());
            if before.is_none_or(|byte| b"(,=:[!&|?{};".contains(byte)) { expression(bytes, at) } else { at + 1 }
        }
        _ => at + 1,
    }
}

/// The end of the regular expression that opens at `at`, or the next byte when
/// the line ends first.
fn expression(bytes: &[u8], at: usize) -> usize {
    let (mut end, mut class) = (at + 1, false);
    while let Some(byte) = bytes.get(end) {
        match byte {
            b'\n' => break,
            b'\\' => end += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return end + 1,
            _ => {}
        }
        end += 1;
    }
    at + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_comments_go() {
        let script = "import {\n  a, // why\n  b, /* and\n this */ c\n} from 'x';\nconst u = 'https://a.b'; const r = /[/'\"]\\/*/; // end\nconst t = `// ${a}`; const d = a / b; // last";
        let left = blank(script, Language::Script);
        assert_eq!(left.len(), script.len());
        assert!(["why", "and", "this", "end", "last"].iter().all(|word| !left.contains(word)), "{left}");
        assert!(["https://a.b", "/[/'\"]\\/*/;", "`// ${a}`", "a / b;", " c\n"].iter().all(|part| left.contains(part)), "{left}");
        let rust = "fn f<'a>(x: &'a str) { let q = '\"'; let r = r#\"a \"// no\"#; } // yes\n/// doc é\nlet s = \"two\n// lines\";";
        let left = blank(rust, Language::Rust);
        assert!(left.contains("// no") && left.contains("// lines") && !left.contains("yes") && !left.contains("doc"), "{left}");
        assert_eq!(left.len(), rust.len());
        let python = "x = '#a'  # b\n\"\"\"Use:\nimport c\n\"\"\"\ny = 1";
        let left = blank(python, Language::Python);
        assert!(left.contains("'#a'") && !left.contains("# b") && !left.contains("import c") && left.ends_with("y = 1"), "{left}");
    }
}
