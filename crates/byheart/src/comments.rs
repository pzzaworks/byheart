//! Code without its comments, with everything else where it was, and which
//! parts of it are text.

use std::ops::Range;

use crate::claim::Language;

/// Code with spaces in place of its comments.
pub struct Plain {
    pub code: String,
    /// Its strings, templates and regular expressions, in order.
    texts: Vec<Range<usize>>,
}

impl Plain {
    /// Where its texts are, each with the marks around it.
    pub fn texts(&self) -> impl Iterator<Item = Range<usize>> {
        self.texts.iter().cloned()
    }

    /// Whether this place lies inside a text. The mark that opens one does not.
    pub fn quotes(&self, at: usize) -> bool {
        let before = self.texts.partition_point(|text| text.start < at);
        before > 0 && at < self.texts[before - 1].end
    }
}

/// How a file mixes tags into its code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tags {
    None,
    /// An element may stand where a value may: JSX.
    Values,
    /// The file is a page, with its code in `<script>`: Vue, Svelte, Astro.
    Page,
}

impl Tags {
    pub fn of(path: &str) -> Self {
        match path.rsplit('.').next() {
            Some("tsx" | "jsx" | "js" | "mjs" | "cjs") => Self::Values,
            Some("vue" | "svelte" | "astro") => Self::Page,
            _ => Self::None,
        }
    }
}

/// What a place in a script lies in, besides the code itself.
enum Around {
    /// `${...}` in a template, with the braces that are open in it.
    Hole(usize),
    /// `{...}` in a tag or between two.
    Value(usize),
    /// Between the tags of an element.
    Element,
    /// In a tag, which may be the one that opens the code of a page.
    Tag { script: bool },
    /// The code of a page, up to this mark.
    Script(&'static [u8]),
}

/// Puts spaces in place of comments. A comment mark inside a string, a
/// template or a regular expression is none.
pub fn blank(code: &str, language: Language) -> String {
    read(code, language, Tags::None).code
}

pub fn read(code: &str, language: Language, tags: Tags) -> Plain {
    let bytes = code.as_bytes();
    let mut out = bytes.to_vec();
    let mut texts = Vec::new();
    let mut around: Vec<Around> = Vec::new();
    if tags == Tags::Page {
        around.push(Around::Element);
        if code.starts_with("---") {
            around.push(Around::Script(b"\n---"));
        }
    }
    let line_end = |at: usize| bytes[at..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |end| at + end);
    let slashes = matches!(language, Language::Script | Language::Rust | Language::Go);
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if matches!(around.last(), Some(Around::Script(mark)) if rest.starts_with(mark)) {
            around.pop();
        }
        let comment = slashes && (rest.starts_with(b"//") || rest.starts_with(b"/*"));
        let markup = match around.last() {
            Some(Around::Element) => true,
            Some(Around::Tag { .. }) => tags == Tags::Page || !comment,
            _ => false,
        };
        if markup {
            let (end, text) = tagged(bytes, at, &mut around, tags == Tags::Page);
            if text {
                // Its first character is text already.
                texts.push(at.saturating_sub(1)..end);
            }
            at = end;
            continue;
        }
        let end = match rest[0] {
            _ if comment => if rest[1] == b'/' { line_end(at) } else { after(bytes, (at + 2).min(bytes.len()), b"*/") },
            b'#' if language == Language::Python => line_end(at),
            // A text in the code is mostly its documentation, examples included.
            b'"' | b'\'' if language == Language::Python && (rest.starts_with(b"\"\"\"") || rest.starts_with(b"'''")) => after(bytes, at + 3, &rest[..3]),
            byte => {
                let resumes = byte == b'}' && matches!(around.last(), Some(Around::Hole(0)));
                let end = if language == Language::Script && (byte == b'`' || resumes) {
                    if resumes {
                        around.pop();
                    }
                    let (end, hole) = template(bytes, at + 1);
                    if hole {
                        around.push(Around::Hole(0));
                    }
                    end
                } else if byte == b'<' && tags == Tags::Values && element(&out, at) {
                    around.push(Around::Tag { script: false });
                    at + 1
                } else {
                    match (byte, around.last_mut()) {
                        (b'}', Some(Around::Value(0))) => drop(around.pop()),
                        (b'{', Some(Around::Hole(open) | Around::Value(open))) => *open += 1,
                        (b'}', Some(Around::Hole(open) | Around::Value(open))) => *open -= 1,
                        _ => {}
                    }
                    skip(&out, at, language)
                };
                if end > at + 1 {
                    texts.push(at..end);
                }
                at = end;
                continue;
            }
        };
        out[at..end].iter_mut().filter(|byte| **byte != b'\n').for_each(|byte| *byte = b' ');
        at = end;
    }
    // Comments begin and end between characters.
    Plain { code: String::from_utf8_lossy(&out).into_owned(), texts }
}

/// The place behind the next `mark`, or the end.
fn after(bytes: &[u8], at: usize, mark: &[u8]) -> usize {
    bytes[at..].windows(mark.len()).position(|part| part == mark).map_or(bytes.len(), |end| at + end + mark.len())
}

/// The next step through a tag, or through what stands between two: where it
/// ends, and whether it was text.
fn tagged(bytes: &[u8], at: usize, around: &mut Vec<Around>, page: bool) -> (usize, bool) {
    let rest = &bytes[at..];
    let next = rest.get(1).copied().unwrap_or_default();
    if let Some(Around::Tag { script }) = around.last() {
        let script = *script;
        return match rest[0] {
            mark @ (b'"' | b'\'') => (after(bytes, at + 1, &[mark]), true),
            b'/' if next == b'>' => {
                around.pop();
                (at + 2, false)
            }
            b'>' => {
                around.pop();
                if script {
                    around.push(Around::Script(b"</script"));
                } else if !page {
                    around.push(Around::Element);
                }
                (at + 1, false)
            }
            b'{' => {
                around.push(Around::Value(0));
                (at + 1, false)
            }
            b'<' => (types(bytes, at), false),
            _ => (at + 1, false),
        };
    }
    match rest[0] {
        // `{/if}` ends a block of Svelte.
        b'{' if page && next == b'/' => (after(bytes, at, b"}"), false),
        b'{' => {
            around.push(Around::Value(0));
            (at + 1, false)
        }
        b'<' if rest.starts_with(b"<!--") => (after(bytes, at, b"-->"), true),
        b'<' if next == b'/' => {
            // Not every tag of a page has an end, so nothing is counted there.
            if !page {
                around.pop();
            }
            (after(bytes, at, b">"), false)
        }
        b'<' if page && rest.starts_with(b"<style") => (after(bytes, at, b"</style"), true),
        b'<' if next == b'>' || next.is_ascii_alphabetic() => {
            around.push(Around::Tag { script: page && rest.starts_with(b"<script") });
            (at + 1, false)
        }
        _ => (rest.iter().skip(1).position(|byte| matches!(byte, b'{' | b'<')).map_or(bytes.len(), |end| at + 1 + end), true),
    }
}

/// The end of the types a component is given: `<List<Item> ...>`.
fn types(bytes: &[u8], at: usize) -> usize {
    let (mut open, mut end) = (0_usize, at);
    while let Some(byte) = bytes.get(end) {
        match byte {
            b'<' => open += 1,
            b'>' if bytes[end - 1] == b'=' => {}
            b'>' if open == 1 => return end + 1,
            b'>' => open -= 1,
            _ => {}
        }
        end += 1;
    }
    end
}

/// Whether the `<` at `at` opens an element, and not the types of a function
/// as in `<T,>(item: T) => item`.
fn element(bytes: &[u8], at: usize) -> bool {
    let word = |from: usize| bytes[from..].iter().take_while(|byte| byte.is_ascii_alphanumeric() || b"_$.:-".contains(byte)).count();
    let end = at + 1 + word(at + 1);
    let (name, rest) = (&bytes[at + 1..end], bytes[end..].trim_ascii_start());
    let Some(next) = rest.first().filter(|_| value_begins(bytes, at)) else { return false };
    match next {
        b'>' => after(bytes, end, &[b"</", name].concat()) < bytes.len(),
        b'/' | b'{' | b'<' => !name.is_empty(),
        _ => !name.is_empty() && name != b"const" && next.is_ascii_alphabetic() && !rest.starts_with(b"extends "),
    }
}

/// Whether a value may begin here: behind an operator or an opening mark, but
/// not behind another value.
fn value_begins(bytes: &[u8], at: usize) -> bool {
    const WORDS: [&[u8]; 7] = [b"return", b"case", b"typeof", b"await", b"yield", b"void", b"default"];
    let before = bytes[..at].trim_ascii_end();
    let word = before.iter().rev().take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')).count();
    before.last().is_none_or(|byte| b"(,=:[!&|?{};".contains(byte)) || before.ends_with(b"=>") || WORDS.contains(&&before[before.len() - word..])
}

/// The end of the template text that starts at `from`, and whether a `${` ends it.
fn template(bytes: &[u8], from: usize) -> (usize, bool) {
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'`' => return (at + 1, false),
            b'$' if bytes.get(at + 1) == Some(&b'{') => return (at + 2, true),
            _ => {}
        }
        at += 1;
    }
    (bytes.len(), false)
}

/// The end of the string that opens at `at`, or the next byte.
pub fn skip(bytes: &[u8], at: usize, language: Language) -> usize {
    let close = |from: usize, mark: u8, lines: bool| {
        let mut at = from;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 1,
                // An apostrophe in a text, or a mark in an expression, closes nowhere.
                b'\n' if !lines => return from,
                byte if byte == mark => return at + 1,
                _ => {}
            }
            at += 1;
        }
        if lines { bytes.len() } else { from }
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
        (b'`', Language::Script) => close(at + 1, b'`', true),
        // Between these marks of Go nothing has a meaning of its own.
        (b'`', Language::Go) => after(bytes, at + 1, b"`"),
        // A slash divides behind a value, and opens an expression elsewhere.
        (b'/', Language::Script) if value_begins(bytes, at) => expression(bytes, at),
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
    fn a_text_is_told_from_the_code_around_it() {
        let code = "a('b', `c ${d({ e: `f ${g} h` }) /* i */} j // k`, /[/l]/.m, n / o / p); // q";
        let plain = read(code, Language::Script, Tags::None);
        let quoted: String = code.char_indices().filter(|(at, c)| c.is_ascii_lowercase() && plain.quotes(*at)).map(|(_, c)| c).collect();
        assert_eq!(quoted, "bcfhjkl");
        assert!(!plain.code.contains(['i', 'q']) && plain.code.contains("// k"), "{}", plain.code);
        assert!(!plain.quotes(code.find('`').unwrap()), "the mark that opens a text is code");
    }

    /// Which of the words that stand in capitals are code.
    fn code_in(path: &str, code: &str) -> Vec<String> {
        let plain = read(code, Language::Script, Tags::of(path));
        let words = code.split(|c: char| !c.is_ascii_uppercase()).filter(|word| word.len() > 1);
        words.filter(|word| !plain.quotes(word.as_ptr() as usize - code.as_ptr() as usize)).map(str::to_owned).collect()
    }

    #[test]
    fn what_stands_between_tags_is_text() {
        // An apostrophe opens nothing there, and the slash of `/>` neither.
        assert_eq!(code_in("a.tsx", "return ( // why\n  <p>Here's</p><pre>{`\nSAMPLE\n`}</pre>);\nREAL"), ["REAL"]);
        assert_eq!(code_in("a.tsx", "const a = <><i src={b} /> <i src={`/c.png`} /><pre>{`SAMPLE`}</pre></>;\nREAL"), ["REAL"]);
        assert_eq!(code_in("a.jsx", "f(<A b='it\"s' c={{ d: () => HOLE }} {...e}>SAMPLE it's {x ? <b>TEXT `</b> : INNER} http://a.b</A>, REAL)"), ["HOLE", "INNER", "REAL"]);
        assert_eq!(code_in("a.tsx", "const a = <List<Map<K, () => V>> b=\"SAMPLE\" />;\nconst c = <A.B // it's\n  d />;\nREAL"), ["REAL"]);
        // None of these is a tag.
        for code in ["const f = <T,>(a: T) => a; REAL", "const f = <T extends A>(a: T) => a; REAL", "type F = <T>(a: T) => T; REAL", "if (a <b || c> d) REAL", "for (;i <n;) REAL"] {
            assert_eq!(code_in("a.tsx", code), ["REAL"], "{code}");
        }
        assert_eq!(code_in("a.ts", "if (a) /'/.test(`\nSAMPLE\n`); REAL"), ["REAL"], "a mark that closes nowhere opens nothing");
        assert_eq!(code_in("a.ts", "const a = <A>b; const c = <A>'SAMPLE'; REAL </A>"), ["REAL"]);
    }

    #[test]
    fn a_page_has_its_code_in_a_script() {
        let vue = "<template>\n  <p :a=\"b\">Don't use ` or <br> {{ it ? HOLE : `SAMPLE` }}</p>\n</template>\n<style>\na::before { content: '{`' }\n</style>\n<script setup lang=\"ts\" generic=\"T extends A<B>\">\nREAL\nconst a = `SAMPLE`;\n</script>\n<!-- it's { SAMPLE -->\n<p>SAMPLE</p>\n";
        assert_eq!(code_in("a.vue", vue), ["HOLE", "REAL"]);
        let svelte = "<script>\n  REAL\n</script>\n{#if a < b}<p>It's SAMPLE</p>{/if}<i a={HOLE} />{@html `SAMPLE`}\n";
        assert_eq!(code_in("a.svelte", svelte), ["REAL", "HOLE"]);
        let astro = "---\nREAL\nconst a = 'SAMPLE';\n---\n<p>It's {HOLE} SAMPLE</p><script>LAST</script>\n";
        assert_eq!(code_in("a.astro", astro), ["REAL", "HOLE", "LAST"]);
    }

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
