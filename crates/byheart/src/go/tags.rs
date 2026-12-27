//! Which files of a package the compiler takes: by the end of their names and
//! by the `//go:build` line at their head.

use std::sync::LazyLock;

const SYSTEMS: &[&str] = &["aix", "android", "darwin", "dragonfly", "freebsd", "hurd", "illumos", "ios", "js", "linux", "nacl", "netbsd", "openbsd", "plan9", "solaris", "wasip1", "windows", "zos"];
const MACHINES: &[&str] = &["386", "amd64", "amd64p32", "arm", "arm64", "arm64be", "armbe", "loong64", "mips", "mips64", "mips64le", "mips64p32", "mips64p32le", "mipsle", "ppc", "ppc64", "ppc64le", "riscv", "riscv64", "s390", "s390x", "sparc", "sparc64", "wasm"];
/// Those that the Go of today has no code for.
const GONE: &[&str] = &["hurd", "nacl", "zos"];
/// Those that are not Unix.
const OTHERS: &[&str] = &["js", "nacl", "plan9", "wasip1", "windows", "zos"];

/// The system and the machine that code is built for here.
static TARGET: LazyLock<(String, String)> = LazyLock::new(|| {
    let set = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let system = match std::env::consts::OS { "macos" => "darwin", other => other };
    let machine = match std::env::consts::ARCH { "x86_64" => "amd64", "x86" => "386", "aarch64" => "arm64", "powerpc64" => "ppc64", "loongarch64" => "loong64", other => other };
    (set("GOOS").unwrap_or_else(|| system.to_owned()), set("GOARCH").unwrap_or_else(|| machine.to_owned()))
});

/// What a file asks for, and whether that is so here. `minor` is that of the Go
/// 1.x that builds it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Needs {
    /// As it is told: `linux`, or `integration && !race`.
    pub text: String,
    pub met: bool,
    /// It is no part of the package on any system: `//go:build ignore`.
    pub never: bool,
    /// Some usual system builds it without a tag that has to be given.
    pub anywhere: bool,
}

fn holds(tag: &str, system: &str, machine: &str, minor: u32) -> bool {
    let unix = !OTHERS.contains(&system);
    tag == system || tag == machine || matches!(tag, "gc" | "cgo") || tag == "unix" && unix || tag == "linux" && system == "android" || tag == "darwin" && system == "ios" || tag == "solaris" && system == "illumos" || tag.strip_prefix("go1.").and_then(|rest| rest.parse::<u32>().ok()).is_some_and(|wanted| wanted <= minor)
}

/// Works out `a && (b || !c)`.
struct Line<'t> {
    words: Vec<&'t str>,
    at: usize,
}

impl Line<'_> {
    fn eat(&mut self, word: &str) -> bool {
        let is = self.words.get(self.at) == Some(&word);
        self.at += usize::from(is);
        is
    }

    fn any(&mut self, met: &dyn Fn(&str) -> bool) -> bool {
        let mut out = self.all(met);
        while self.eat("||") {
            out |= self.all(met);
        }
        out
    }

    fn all(&mut self, met: &dyn Fn(&str) -> bool) -> bool {
        let mut out = self.one(met);
        while self.eat("&&") {
            out &= self.one(met);
        }
        out
    }

    fn one(&mut self, met: &dyn Fn(&str) -> bool) -> bool {
        if self.eat("!") {
            return !self.one(met);
        }
        if self.eat("(") {
            let out = self.any(met);
            self.eat(")");
            return out;
        }
        self.at += 1;
        self.words.get(self.at - 1).is_some_and(|word| met(word))
    }
}

fn split(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let end = match first {
            '&' | '|' => rest.len().min(2),
            '(' | ')' | '!' => 1,
            _ => rest.find(|c: char| c.is_whitespace() || "()!&|".contains(c)).unwrap_or(rest.len()),
        };
        let end = if rest.is_char_boundary(end) { end } else { rest.len() };
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    out
}

/// What the name of a file asks for: `poll_linux_arm64.go`.
fn named(file: &str) -> Vec<&str> {
    let stem = file.strip_suffix(".go").unwrap_or(file);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    let parts: Vec<&str> = stem.split('_').skip(1).collect();
    match parts.as_slice() {
        [.., system, machine] if SYSTEMS.contains(system) && MACHINES.contains(machine) => vec![system, machine],
        [.., one] if SYSTEMS.contains(one) || MACHINES.contains(one) => vec![one],
        _ => Vec::new(),
    }
}

pub fn needs(file: &str, text: &str, minor: u32) -> Needs {
    let (system, machine) = (TARGET.0.as_str(), TARGET.1.as_str());
    let met = |tag: &str| holds(tag, system, machine, minor);
    let name = named(file);
    let mut out = Needs { text: name.join(" && "), met: name.iter().all(|tag| met(tag)), never: false, anywhere: true };
    let rule = rule(text);
    let fits = |system: &str, machine: &str| {
        let holds = |tag: &str| holds(tag, system, machine, minor);
        name.iter().all(|tag| holds(tag)) && rule.as_ref().is_none_or(|rule| Line { words: split(rule), at: 0 }.any(&holds))
    };
    out.anywhere = SYSTEMS.iter().filter(|system| !GONE.contains(system)).any(|system| MACHINES.iter().any(|machine| fits(system, machine)));
    let Some(rule) = rule else { return out };
    out.never = rule == "ignore";
    out.met &= Line { words: split(&rule), at: 0 }.any(&met);
    // `x_linux.go` often says `//go:build linux` as well.
    out.text = if name.iter().all(|tag| split(&rule).contains(tag)) { rule } else { format!("{} && {rule}", out.text) };
    out
}

/// The rule at the head of a file, above its `package` clause.
fn rule(text: &str) -> Option<String> {
    let mut block = false;
    // Before Go 1.17 it was `// +build linux,amd64 darwin`, on one line or more.
    let mut old: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if block {
            block = !line.contains("*/");
        } else if let Some(rule) = line.strip_prefix("//go:build ") {
            return Some(rule.split("//").next().unwrap_or(rule).trim().to_owned());
        } else if let Some(rule) = line.strip_prefix("// +build ").or_else(|| line.strip_prefix("//+build ")) {
            old.push(rule.split_whitespace().map(|part| part.replace(',', " && ")).collect::<Vec<_>>().join(" || "));
        } else if line.starts_with("/*") {
            block = !line.contains("*/");
        } else if !line.is_empty() && !line.starts_with("//") {
            break;
        }
    }
    if old.len() > 1 { Some(old.iter().map(|rule| format!("({rule})")).collect::<Vec<_>>().join(" && ")) } else { old.pop() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_worked_out() {
        let met = |rule: &str| Line { words: split(rule), at: 0 }.any(&|tag| holds(tag, "linux", "amd64", 22));
        for yes in ["linux", "unix && !windows", "(darwin || linux) && amd64", "go1.18", "!go1.23", "gc", "windows || !race"] {
            assert!(met(yes), "{yes}");
        }
        for no in ["windows", "linux && arm64", "!(linux || darwin)", "ignore", "go1.23", "integration"] {
            assert!(!met(no), "{no}");
        }
    }

    #[test]
    fn a_name_and_a_head_say_what_a_file_needs() {
        assert_eq!([named("poll_linux_arm64.go"), named("poll_windows_test.go"), named("linux.go"), named("a_b.go")], [vec!["linux", "arm64"], vec!["windows"], vec![], vec![]]);
        let own = needs("a.go", "// Copyright\n\n//go:build ignore\n\npackage main\n", 20);
        assert_eq!((own.met, own.never, own.anywhere, own.text.as_str()), (false, true, false, "ignore"));
        assert_eq!(needs("a.go", "package a\n//go:build ignore\n", 20), Needs { text: String::new(), met: true, never: false, anywhere: true });
        assert_eq!(needs("a.go", "// +build linux,cgo darwin\n// +build !race\n\npackage a\n", 20).text, "(linux && cgo || darwin) && (!race)");
        assert_eq!(needs("a_plan9.go", "//go:build x\npackage a", 20).text, "plan9 && x");
    }
}
