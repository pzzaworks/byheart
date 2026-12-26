//! Import lines that a shell command put into a file: with `sed -i`, or with a
//! script it runs. What the command does is not worked out. A line counts only
//! when it stands in the command as text to insert, and in the one file that
//! the command names. Whether it stood there before is for the log to say: most
//! commands do nothing when they find it, or nothing that they look for.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use agent_sessions::shell;
use regex::{Captures, Regex};

use crate::claim::{Class, Language, claims, language, placed};
use crate::comments::{Tags, read};

static MAYBE: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:g?sed|perl|ruby|node|bun|deno|tsx|python3?)\b"));
/// `node - <<EOF`: a script that the shell hands over.
static HANDED: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(node|bun|deno|tsx|python3?)\b[^\n;|&<>]*<<"));
static IN_PLACE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:-[A-LN-Za-ln-z0-9]*i|--in-place)"));
static SAVES: LazyLock<Regex> = LazyLock::new(|| regex(r"writeFile|writeTextFile|appendFile|outputFile|createWriteStream|write_text|\.write\("));
/// The lines that a command shows with `sed -n 1,20p`.
static RANGE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(\d+),(?:\d+|\$)p$"));
/// A line number that a tool puts before each line.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(\d+)(?:\t|→|: |\s*\| ?)"));
static LOADS: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:import|export|require)\b"));
/// `i\` and `a` in sed, which take the text that follows.
static INSERT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|[\s\d;{/$'])[aic]\\?\s*$"));
/// The start of a pattern: `s/`, `m|`.
static PATTERN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|[^\w$])(?:s|m|y|qr|tr)$"));
/// A function that adds the text it is given first.
static ADDS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|\W)(?:push|unshift|concat|write|append)?\($"));
/// A comparison with the text before it.
static COMPARED: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:[=!]=|(?:not\s+)?in\b)"));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Something that edits files, and the words it was given.
struct Editor<'a> {
    /// The text that holds the edit, and its language when that is a script.
    text: &'a str,
    script: Option<Language>,
    names: BTreeSet<String>,
    cd: Option<&'a str>,
}

impl Editor<'_> {
    fn inserts(&self, line: &str) -> bool {
        match self.script {
            Some(language) => told_to_write(self.text, language, line),
            None => told_to_put(&unescaped(self.text), line),
        }
    }
}

/// The file a command wrote import lines to, as the command names it from
/// `cwd`, and these lines.
pub fn typed(command: &str, cwd: &Path) -> Option<(String, String)> {
    if !MAYBE.is_match(command) {
        return None;
    }
    let command = HANDED.replace_all(command, |hit: &Captures| format!("cat > {} <<", if hit[1].starts_with("python") { "-.py" } else { "-.mjs" }));
    let (commands, files) = shell::parse(&command);
    let handed = files.iter().filter(|file| file.path.starts_with("-.")).map(|file| (file.path.as_str(), file.body.as_str(), Vec::new(), file.cd.as_deref()));
    let given = commands.iter().filter_map(|command| {
        let (first, words) = command.words.split_first()?;
        let after = words.iter().position(|word| matches!(word.as_str(), "-e" | "--eval" | "-c")).map(|at| at + 1);
        let runs = match first.rsplit('/').next()? {
            "node" | "bun" | "deno" | "tsx" => "-.mjs",
            "python" | "python3" => "-.py",
            _ => return None,
        };
        // The script stands in the command, or in a file that it writes first.
        let text = after.and_then(|at| words.get(at)).or_else(|| files.iter().find(|file| words.contains(&file.path)).map(|file| &file.body))?;
        Some((runs, text.as_str(), words.to_vec(), command.cd.as_deref()))
    });
    let scripts = handed.chain(given).filter(|(_, text, ..)| SAVES.is_match(text)).filter_map(|(name, text, words, cd)| {
        let language = language(name)?;
        let plain = read(text, language, Tags::None);
        let names = plain.texts().map(|text| plain.code[text].trim_matches(['"', '\'', '`']).to_owned()).chain(words).collect();
        Some(Editor { text, script: Some(language), names, cd })
    });
    let editors = commands.iter().filter(|command| matches!(command.words[0].rsplit('/').next(), Some("sed" | "gsed" | "perl" | "ruby")) && command.words.iter().any(|word| IN_PLACE.is_match(word)));
    let edits = editors.flat_map(|command| command.words.iter().skip(1).map(|text| Editor { text, script: None, names: command.words.iter().cloned().collect(), cd: command.cd.as_deref() }));
    let mut found: Vec<(String, String)> = Vec::new();
    for editor in edits.chain(scripts) {
        for name in editor.names.iter().filter(|name| language(name).is_some_and(|language| language != Language::Config)) {
            let path = shell::join(editor.cd, name);
            let Ok(code) = std::fs::read_to_string(cwd.join(&path)) else { continue };
            found.extend(imports(name, &code).into_iter().filter(|line| editor.inserts(line)).map(|line| (path.clone(), line)));
        }
    }
    let path = found.first()?.0.clone();
    // The line of one file may have been in the other one all along.
    found.iter().all(|(other, _)| *other == path).then(|| (path, found.into_iter().map(|(_, line)| line).collect::<Vec<_>>().join("\n")))
}

/// Whether `command`, which begins with an edit, puts this line at the top of a
/// file whatever that holds: `sed -i '1i line' file`.
pub fn always(command: &str, line: &str) -> bool {
    let (commands, _) = shell::parse(command);
    let Some(first) = commands.first().filter(|_| command.trim_start().starts_with(['s', 'g'])) else { return false };
    let edits = matches!(first.words[0].as_str(), "sed" | "gsed") && first.words.iter().any(|word| IN_PLACE.is_match(word));
    let put = |word: &String| {
        let text = word.trim_start().strip_prefix("1i").map(unescaped).unwrap_or_default();
        text.trim_start_matches('\\').lines().any(|own| own.trim_end_matches('\\').trim() == line)
    };
    edits && first.words.iter().any(put)
}

/// A part of a file as it once was, without a gap.
pub struct View {
    lines: Vec<String>,
    /// Whether it begins where the file does.
    top: bool,
}

impl View {
    /// Takes what a tool showed. Some put a number before each line, and words
    /// of their own around them.
    pub fn new(text: &str, top: bool) -> Self {
        let numbered: Vec<(&str, &str)> = text.lines().filter_map(|line| NUMBER.captures(line).map(|hit| (hit.get(1).map_or("", |number| number.as_str()), &line[hit[0].len()..]))).collect();
        let kept = |lines: &mut dyn Iterator<Item = &str>| lines.map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect();
        let number = |at: usize| numbered.get(at).and_then(|(number, _)| number.parse::<usize>().ok());
        let counts = (1..numbered.len()).all(|at| number(at) == number(at - 1).map(|before| before + 1));
        match numbered.first().filter(|_| counts) {
            Some((first, _)) => Self { top: *first == "1", lines: kept(&mut numbered.iter().map(|(_, line)| *line)) },
            None => Self { top, lines: kept(&mut text.lines()) },
        }
    }

    /// Whether this line, which stands in `code` now, was not there then: the
    /// lines around it stood side by side, or with another import between them.
    pub fn lacks(&self, line: &str, code: &str) -> bool {
        if self.lines.iter().any(|own| own == line) {
            return false;
        }
        let now: Vec<&str> = code.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        let known = |line: &&&str| self.lines.iter().any(|own| own == **line);
        let loads = |at: usize| self.lines.get(at).is_some_and(|line| LOADS.is_match(line));
        now.iter().enumerate().filter(|(_, own)| **own == line).any(|(at, _)| {
            let Some(after) = now[at + 1..].iter().find(known) else { return false };
            let follows = |at: usize| self.lines.get(at).is_some_and(|own| own == after) || (loads(at) && self.lines.get(at + 1).is_some_and(|own| own == after));
            match now[..at].iter().rev().find(known) {
                Some(before) => self.lines.iter().enumerate().any(|(at, own)| own == before && follows(at + 1)),
                None => self.top && follows(0),
            }
        })
    }
}

/// The one file that a command does nothing but show, and whether from its top.
pub fn views(command: &str) -> Option<(String, bool)> {
    let (commands, files) = shell::parse(command);
    if !files.is_empty() {
        return None;
    }
    let (mut shown, mut top) = (None, true);
    for command in &commands {
        let range = command.words.iter().find_map(|word| RANGE.captures(word));
        let from_top = match command.words[0].as_str() {
            "cat" | "head" | "nl" => true,
            "tail" => false,
            "sed" if command.words.get(1).is_some_and(|word| word == "-n") => &range.as_ref()?[1] == "1",
            "echo" | "pwd" => continue,
            _ => return None,
        };
        top &= from_top;
        let mut names = command.words[1..].iter().filter(|word| !word.starts_with('-') && !word.bytes().all(|byte| byte.is_ascii_digit()) && !RANGE.is_match(word) && !word.contains('>'));
        match (names.next(), names.next(), &shown) {
            (Some(name), None, None) => shown = Some(shell::join(command.cd.as_deref(), name)),
            (None, ..) if command.piped => {}
            _ => return None,
        }
    }
    Some((shown?, top))
}

/// The lines of a file that are a whole import each.
fn imports(name: &str, code: &str) -> Vec<String> {
    let lines: Vec<&str> = code.lines().map(str::trim).collect();
    let mut at: Vec<usize> = placed(name, code).into_iter().filter(|(claim, _)| matches!(claim.class, Class::Package | Class::Symbol | Class::Entry)).map(|(_, line)| line - 1).collect();
    at.sort_unstable();
    at.dedup();
    at.into_iter().filter_map(|at| lines.get(at)).filter(|line| claims(name, line).iter().any(|claim| claim.class == Class::Package)).map(ToString::to_string).collect()
}

/// `\n` as a line end, and every other escaped mark as itself.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some('n')) => {
                out.push('\n');
                chars.next();
            }
            ('\\', Some(next)) if !next.is_alphanumeric() && *next != '\n' => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

/// Whether sed or perl was given this line to put in, and nowhere to look for.
fn told_to_put(text: &str, line: &str) -> bool {
    let mut some = false;
    for (at, _) in text.match_indices(line) {
        let (before, after) = (&text[..at], &text[at + line.len()..]);
        let Some(mark) = before.chars().next_back() else { return false };
        let ends = |end: &str| end.is_empty() || end.starts_with('\n');
        let fits = if mark == '\n' {
            ends(after) || after.starts_with(['/', '|', '#', '@', '!', '~', ',', '}'])
        } else if mark.is_whitespace() || mark == '\\' {
            INSERT.is_match(before) && ends(after)
        } else {
            // `s/old/new/`: behind the second mark, with only flags after the third.
            let pattern = &before[..before.len() - mark.len_utf8()];
            let rest = after.strip_prefix(mark).map(|rest| rest.trim_start_matches(['g', 'I', 'e']));
            "/|#@!~,}".contains(mark) && !PATTERN.is_match(pattern) && (after.starts_with('\n') || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with([';', '\n', ' '])))
        };
        if !fits {
            return false;
        }
        some = true;
    }
    some
}

/// Whether a script holds this line as a text of its own that it adds, and
/// never one that it looks for.
fn told_to_write(script: &str, language: Language, line: &str) -> bool {
    let plain = read(script, language, Tags::None);
    let mut some = false;
    for text in plain.texts().filter(|text| text.len() > line.len()) {
        let (before, after) = (plain.code[..text.start].trim_end(), &plain.code[text.end..]);
        let inside = unescaped(plain.code[text].trim_matches(['"', '\'', '`']));
        if !inside.lines().any(|own| own.trim() == line) {
            continue;
        }
        let adds = match before.chars().next_back() {
            Some('(') => ADDS.is_match(before),
            Some('=') => !before.ends_with("=="),
            Some(',' | '+' | '?') => true,
            _ => before.ends_with("return"),
        };
        if !adds || COMPARED.is_match(after) {
            return false;
        }
        some = true;
    }
    some
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `command` is said to have written, with `a.ts` as it stands now.
    fn of(code: &str, command: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("web")).unwrap();
        std::fs::write(dir.path().join("web/a.ts"), code).unwrap();
        std::fs::write(dir.path().join("web/b.ts"), "import { b } from 'b';\n").unwrap();
        typed(command, dir.path()).map(|(path, lines)| {
            assert_eq!(path, "web/a.ts");
            lines
        })
    }

    #[test]
    fn a_line_that_was_put_in_counts() {
        let line = "import { z } from 'zod';";
        let code = format!("{line}\nimport {{ one }} from 'one';\n");
        for command in [
            r#"sed -i '' "1i\\
import { z } from 'zod';
" web/a.ts"#,
            r#"cd web && sed -i "1i import { z } from 'zod';" a.ts"#,
            r#"sed -i -e "s|^import .* 'zod';$|import { z } from 'zod';|" web/a.ts && echo ok"#,
            r#"sed -i "s/import { y } from 'zod';/import { z } from 'zod';/" web/a.ts"#,
            r#"perl -0pi -e "s/^/import { z } from 'zod';\n/" web/a.ts"#,
            r#"node -e "const fs = require('fs'); const s = fs.readFileSync('web/a.ts', 'utf8'); fs.writeFileSync('web/a.ts', \"import { z } from 'zod';\n\" + s)""#,
            "node - <<'EOF'\nimport fs from 'node:fs';\nconst old = fs.readFileSync('web/a.ts', 'utf8');\nfs.writeFileSync('web/a.ts', old.replace(\"import { y } from 'zod';\", \"import { z } from 'zod';\"));\nEOF",
            "cat > fix.mjs <<'EOF'\nimport fs from 'node:fs';\nfs.writeFileSync('web/a.ts', `import { z } from 'zod';\n${rest}`);\nEOF\nnode fix.mjs",
            "python3 - <<'EOF'\np = 'web/a.ts'\ns = open(p).read()\nopen(p, 'w').write(\"import { z } from 'zod';\\n\" + s)\nEOF",
        ] {
            assert_eq!(of(&code, command).as_deref(), Some(line), "{command}");
        }
    }

    #[test]
    fn only_an_insertion_at_the_top_always_writes() {
        let line = "import { z } from 'zod';";
        for command in [r#"sed -i "1i import { z } from 'zod';" a.ts"#, "gsed -i -e \"1i\\\\\nimport { z } from 'zod';\n\" a.ts && echo ok", "sed -i '' \"1i\\\\\nimport y from 'y';\\\\\nimport { z } from 'zod';\n\" a.ts"] {
            assert!(always(command, line), "{command}");
        }
        for command in [r#"grep -q zod a.ts || sed -i "1i import { z } from 'zod';" a.ts"#, r#"sed -i "/^x/i import { z } from 'zod';" a.ts"#, r#"sed -i "s/^y$/import { z } from 'zod';/" a.ts"#, r#"sed -n "1i import { z } from 'zod';" a.ts"#, r#"sed -i "1i import { z } from 'zod'; // x" a.ts"#] {
            assert!(!always(command, line), "{command}");
        }
    }

    #[test]
    fn a_view_tells_what_was_not_there() {
        let line = "import { z } from 'zod';";
        let code = format!("import a from 'a';\n{line}\n\nimport b from 'b';\nrun();\n");
        let lacks = |text: &str, top: bool, code: &str| View::new(text, top).lacks(line, code);
        assert!(lacks("import a from 'a';\n\nimport b from 'b';\n", true, &code));
        assert!(lacks("<file>\n     4\timport a from 'a';\n     5\timport y from 'y';\n     6\timport b from 'b';\n</file>", false, &code), "it took the place of another import");
        assert!(lacks("import b from 'b';\nrun();\n", true, &code), "the file began with that");
        for text in ["import a from 'a';\n", "import a from 'a';\n[2 lines truncated]\nimport b from 'b';\n", "import a from 'a';\nimport { z } from 'zod';\nimport b from 'b';\n"] {
            assert!(!lacks(text, true, &code), "{text}");
        }
        // At the top of the file there is nothing above to compare with.
        let code = format!("{line}\nrun();\n");
        assert!(lacks("run();\n", true, &code) && lacks("1: run();\n", false, &code) && lacks("import y from 'y';\nrun();", true, &code));
        assert!(!lacks("run();\n", false, &code) && !lacks("8→run();\n", true, &code) && !lacks("stop();\n", true, &code));
    }

    #[test]
    fn a_command_may_only_show_a_file() {
        for (command, wanted) in [
            ("cd web && cat -n a.ts | head -40", Some(("web/a.ts", true))),
            ("head -n 20 a.ts", Some(("a.ts", true))),
            ("sed -n '1,40p' a.ts; echo done", Some(("a.ts", true))),
            ("sed -n '5,$p' a.ts", Some(("a.ts", false))),
            ("cat a.ts | tail -5", Some(("a.ts", false))),
            // The lines that these show may have had others between them.
            ("sed -n '1,5p;20,30p' a.ts", None),
            ("sed -n '/import/p' a.ts", None),
            ("cat a.ts | grep import", None),
            ("head -3 a.ts; tail -5 a.ts", None),
            ("cat a.ts b.ts", None),
            ("git show HEAD:a.ts", None),
            ("ls", None),
        ] {
            assert_eq!(views(command), wanted.map(|(path, top)| (path.to_owned(), top)), "{command}");
        }
    }

    #[test]
    fn a_line_that_may_be_somebody_elses_does_not() {
        let code = "import { z } from 'zod';\nimport yaml from 'yaml';\n";
        for command in [
            // Looked for, not put in.
            r#"sed -i "/import { z } from 'zod';/d" web/a.ts"#,
            r#"sed -i "/import { z } from 'zod';/a import { q } from 'q';" web/a.ts"#,
            r#"sed -i "s/import { z } from 'zod';/import { y } from 'zod';/" web/a.ts"#,
            r#"perl -pi -e "s|import { z } from 'zod';||" web/a.ts"#,
            r#"node -e "const fs = require('fs'); fs.writeFileSync('web/a.ts', s.replace(\"import { z } from 'zod';\", ''))""#,
            r#"node -e "const fs = require('fs'); if (!s.includes(\"import { z } from 'zod';\")) fs.writeFileSync('web/a.ts', \"import { z } from 'zod';\" + s)""#,
            // An import of the script itself.
            "node --input-type=module - <<'EOF'\nimport yaml from 'yaml';\nimport fs from 'node:fs';\nfs.writeFileSync('web/a.ts', yaml.stringify(1));\nEOF",
            // Another line, though it begins the same.
            r#"sed -i "1i import { z } from 'zod'; // schema" web/a.ts"#,
            // Nothing is written, or no file is named.
            r#"sed -n "1i import { z } from 'zod';" web/a.ts"#,
            r#"sed -i "1i import { z } from 'zod';" web/*.ts"#,
            r#"grep "import { z } from 'zod';" web/a.ts"#,
            r#"node -e "console.log(\"import { z } from 'zod';\", 'web/a.ts')""#,
            // Compared with.
            "node - <<'EOF'\nconst had = (\"import { z } from 'zod';\" == s);\nfs.writeFileSync('web/a.ts', s);\nEOF",
            "python3 - <<'EOF'\nok = (\"import { z } from 'zod';\" in s)\nopen('web/a.ts', 'w').write(s)\nEOF",
        ] {
            assert_eq!(of(code, command), None, "{command}");
        }
        let both = r#"sed -i "1i import { b } from 'b';" web/a.ts web/b.ts"#;
        assert_eq!(of("import { b } from 'b';\n", both), None, "one of the two may have had it before");
    }
}
