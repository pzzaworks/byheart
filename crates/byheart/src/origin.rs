//! Where a claim came from: something the agent read, something it was told,
//! or nothing at all, which leaves the model's memory.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions};
use regex::Regex;
use serde::Serialize;

use crate::claim::{Claim, Class, claims};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "origin", rename_all = "lowercase")]
pub enum Origin {
    /// In a tool's answer before the code was written.
    Read {
        source: String,
        /// Only before the context was compacted: read, but no longer in view.
        faded: bool,
    },
    /// In a message or an instruction file.
    Told,
    /// Nowhere in the context.
    Heart,
}

#[derive(Debug, Clone, Serialize)]
pub struct Traced {
    #[serde(flatten)]
    pub claim: Claim,
    /// The first file it was written to, from the repository root.
    pub file: String,
    #[serde(flatten)]
    pub origin: Origin,
    /// Whether a program or a test ran without an error after it was written.
    pub ran: bool,
}

// A test, a build, a script or a request, whatever starts it.
static RUNS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(?:^|[;&|(]|\b(?:npx|exec|run|env|time|timeout \d+)\s)\s*(?:\w+=\S*\s+)*(?:(?:npm|pnpm|yarn|bun|deno)\s+(?:run\s+)?(?:test|start|dev|build|check|typecheck)|(?:node|tsx|ts-node|bun|deno|python3?|uv run|ruby|php)\s+[^-\s]|(?:node|bun|deno)\s+--?(?:test|e)|cargo\s+(?:test|run|build|check|clippy|nextest)|go\s+(?:test|run|build|vet)|tsc\b|vitest\b|jest\b|pytest\b|playwright\b|mocha\b|make\b|curl\s)",
    )
    .expect("a valid pattern")
});

fn word_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

/// Whether `text` holds `needle` as a whole word.
pub fn holds(text: &str, needle: &str) -> bool {
    let bytes = text.as_bytes();
    !needle.is_empty()
        && text.match_indices(needle).any(|(at, _)| {
            let end = at + needle.len();
            let before = at == 0 || !word_char(bytes[at - 1]) || !word_char(needle.as_bytes()[0]);
            let after = end == bytes.len() || !word_char(bytes[end]) || !word_char(bytes[end - 1]);
            before && after
        })
}

/// Whether a text supports a claim. A version needs its package beside it.
fn supports(text: &str, claim: &Claim) -> bool {
    match claim.class {
        Class::Version => {
            let version = claim.text.trim_start_matches(['^', '~', '>', '=', '<', 'v']);
            let name = claim.of.as_deref().unwrap_or_default();
            text.contains(name) && holds(text, version)
        }
        // Rust writes `tokio_util` for the package `tokio-util`.
        Class::Package => holds(text, &claim.text) || holds(text, &claim.text.replace('_', "-")),
        Class::Flag => text.contains(&claim.text),
        _ => holds(text, &claim.text),
    }
}

/// Whether prose names an export. "eq and ne" says nothing about `and`, but
/// `and()` or `.and` in the same sentence would.
fn says(text: &str, claim: &Claim) -> bool {
    let plain = matches!(claim.class, Class::Symbol | Class::Method) && claim.text.bytes().all(|byte| byte.is_ascii_lowercase());
    if !plain {
        return supports(text, claim);
    }
    text.match_indices(claim.text.as_str()).any(|(at, name)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        let whole = |side: Option<char>| !side.is_some_and(|side| side.is_alphanumeric() || side == '_' || side == '$');
        whole(before) && whole(after) && (matches!(before, Some('.' | '`')) || matches!(after, Some('(' | '`')))
    })
}

/// A short name for what a tool call looked at.
fn source(name: &str, input: &serde_json::Value, repo: &Path) -> String {
    let line = |text: &str| -> String {
        let text = text.replace(&format!("{}/", repo.display()), "");
        let first = text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().to_owned();
        if first.chars().count() > 72 { format!("{}...", first.chars().take(69).collect::<String>()) } else { first }
    };
    match actions(name, input).into_iter().next_back() {
        Some(Action::Read { path } | Action::Write { path, .. }) => line(&path),
        Some(Action::Fetch { url }) => line(&url),
        Some(Action::Search { pattern, .. }) => line(&format!("search {pattern}")),
        Some(Action::Shell { command }) => line(&format!("$ {command}")),
        None => name.to_owned(),
    }
}

/// `path` as seen from the repository root, when it lies inside it.
pub fn relative(repo: &Path, cwd: &Path, path: &str) -> Option<String> {
    // `$DIR/a.ts` names a folder only the shell knew.
    if path.contains('$') {
        return None;
    }
    let absolute = if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else {
        cwd.join(path)
    };
    let mut clean = PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            part => clean.push(part),
        }
    }
    Some(clean.strip_prefix(repo).ok()?.to_string_lossy().into_owned())
}

/// The instruction files an agent is given before the first message.
pub fn instructions(repo: &Path) -> Vec<String> {
    ["CLAUDE.md", "AGENTS.md", "GEMINI.md", ".cursorrules", ".github/copilot-instructions.md"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(repo.join(name)).ok())
        .collect()
}

static DECLARED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)\b(?:fn|function\*?|def|func(?:\s*\([^)]*\))?|class|struct|enum|trait|interface|type|const|let|var|macro_rules!)\s+([A-Za-z_$][\w$]*)|^\s*(?:(?:public|private|protected|static|async|get|set|readonly|override)\s+)*([A-Za-z_$][\w$]*)\s*(?:<[^>\n]*>)?\([^)\n]*\)\s*(?::\s*[^{;\n]+)?\{|([A-Za-z_$][\w$]*)\s*[:=]\s*(?:async\s*)?(?:\([^)\n]*\)|[\w$]+)\s*(?::\s*[^=\n]+)?=>",
    )
    .expect("a valid pattern")
});

/// Names a piece of code defines itself.
pub fn declared(code: &str) -> impl Iterator<Item = &str> {
    DECLARED.captures_iter(code).filter_map(|hit| (1..=3).find_map(|at| hit.get(at))).map(|name| name.as_str())
}

/// Every claim a session wrote into `repo`, with the origin of its first use.
pub fn trace(session: &Session, repo: &Path, told: &[String], own: &HashSet<String>) -> Vec<Traced> {
    // What the context held so far: text, where it came from, and whether a
    // compaction has passed since.
    struct Seen<'a> {
        text: &'a str,
        source: Option<String>,
        faded: bool,
    }
    let mut seen: Vec<Seen> = told.iter().map(|text| Seen { text, source: None, faded: false }).collect();
    let mut calls: BTreeMap<&str, String> = BTreeMap::new();
    let mut mine: HashSet<String> = HashSet::new();
    let mut known: BTreeSet<Claim> = BTreeSet::new();
    let mut out: Vec<(usize, Traced)> = Vec::new();
    let mut last_run = None;
    for (at, event) in session.events.iter().enumerate() {
        match &event.kind {
            EventKind::User(text) => seen.push(Seen { text, source: None, faded: false }),
            EventKind::Result { call, text, .. } => {
                seen.push(Seen { text, source: Some(calls.get(call.as_str()).cloned().unwrap_or_default()), faded: false });
            }
            EventKind::Compaction => seen.iter_mut().filter(|item| item.source.is_some()).for_each(|item| item.faded = true),
            EventKind::Agent(_) => {}
            EventKind::Call { id, name, input } => {
                calls.insert(id, source(name, input, repo));
                let cwd = session.cwd_at(at).map_or(repo, PathBuf::as_path);
                let done = actions(name, input);
                // A refused or failed write put nothing in the file. A script
                // may write first and fail later, so its writes still count.
                let script = done.iter().any(|action| matches!(action, Action::Shell { .. }));
                if !script && session.result_of(at).is_some_and(|(_, error)| error) {
                    continue;
                }
                for action in done {
                    let (path, added, removed) = match action {
                        Action::Write { path, added, removed } => (path, added, removed),
                        Action::Shell { command } => {
                            if RUNS.is_match(&command) && session.result_of(at).is_some_and(|(_, error)| !error) {
                                last_run = Some(at);
                            }
                            continue;
                        }
                        _ => continue,
                    };
                    let Some(file) = relative(repo, cwd, &path) else { continue };
                    mine.extend(declared(&added).map(str::to_owned));
                    let before = claims(&file, &removed);
                    for claim in claims(&file, &added) {
                        // An edit that repeats a line did not claim it anew.
                        let ours = matches!(claim.class, Class::Method | Class::Symbol) && (mine.contains(&claim.text) || own.contains(&claim.text));
                        if before.contains(&claim) || ours || !known.insert(claim.clone()) {
                            continue;
                        }
                        // The newest sighting wins, a sighting still in view first.
                        let hit = seen.iter().rev().filter(|item| if item.source.is_some() { supports(item.text, &claim) } else { says(item.text, &claim) }).min_by_key(|item| item.faded);
                        let origin = match hit {
                            Some(Seen { source: Some(source), faded, .. }) => Origin::Read { source: source.clone(), faded: *faded },
                            Some(_) => Origin::Told,
                            None => Origin::Heart,
                        };
                        out.push((at, Traced { claim, file: file.clone(), origin, ran: false }));
                    }
                }
            }
        }
    }
    // A name may be used in one file before the agent defines it in the next.
    out.retain(|(_, item)| !matches!(item.claim.class, Class::Method) || !mine.contains(&item.claim.text));
    // A script may write a file and run it in one go.
    out.into_iter().map(|(at, item)| Traced { ran: last_run.is_some_and(|run| run >= at), ..item }).collect()
}

/// Everything a session wrote, by file.
pub fn written(session: &Session, repo: &Path) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (at, event) in session.events.iter().enumerate() {
        let EventKind::Call { name, input, .. } = &event.kind else { continue };
        let cwd = session.cwd_at(at).map_or(repo, PathBuf::as_path);
        for action in actions(name, input) {
            let Action::Write { path, added, .. } = action else { continue };
            if let Some(file) = relative(repo, cwd, &path) {
                let all = out.entry(file).or_default();
                all.push_str(&added);
                all.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_sessions::Event;
    use serde_json::json;

    fn session(kinds: Vec<EventKind>) -> Session {
        let events = kinds.into_iter().map(|kind| Event { cwd: Some("/r".into()), at: None, kind }).collect();
        Session { agent: "x".into(), id: "s".into(), cwd: Some("/r".into()), sidechain: false, conversation: None, events }
    }

    fn read(id: &str, path: &str, text: &str) -> [EventKind; 2] {
        [
            EventKind::Call { id: id.into(), name: "Read".into(), input: json!({ "file_path": path }) },
            EventKind::Result { call: id.into(), text: text.into(), error: false },
        ]
    }

    fn write(path: &str, content: &str) -> EventKind {
        EventKind::Call { id: "w".into(), name: "Write".into(), input: json!({ "file_path": path, "content": content }) }
    }

    fn origins(session: &Session) -> BTreeMap<String, Origin> {
        trace(session, Path::new("/r"), &[], &HashSet::new()).into_iter().map(|item| (item.claim.text, item.origin)).collect()
    }

    #[test]
    fn read_told_and_by_heart() {
        let [call, result] = read("1", "/r/package.json", r#""dependencies": { "zod": "4.0.0" }"#);
        let found = origins(&session(vec![
            EventKind::User("use hono please".into()),
            call,
            result,
            write("/r/a.ts", "import { z } from 'zod';\nimport { Hono } from 'hono';\nimport ky from 'ky';"),
        ]));
        assert_eq!(found["zod"], Origin::Read { source: "package.json".into(), faded: false });
        assert_eq!(found["hono"], Origin::Told);
        assert_eq!(found["ky"], Origin::Heart);
        assert_eq!(found["Hono"], Origin::Heart, "naming a package does not name its exports");
    }

    #[test]
    fn what_ran_after_the_write_is_told_from_what_did_not() {
        let run = |id: &str, command: &str, error| {
            [EventKind::Call { id: id.into(), name: "Bash".into(), input: json!({ "command": command }) }, EventKind::Result { call: id.into(), text: String::new(), error }]
        };
        let ran = |kinds: Vec<EventKind>| trace(&session(kinds), Path::new("/r"), &[], &HashSet::new()).into_iter().map(|item| (item.claim.text, item.ran)).collect::<BTreeMap<_, _>>();
        let [test, passed] = run("1", "cd web && pnpm test", false);
        let found = ran(vec![write("/r/a.ts", "import ky from 'ky';"), test, passed, write("/r/b.ts", "import got from 'got';")]);
        assert_eq!((found["ky"], found["got"]), (true, false));
        for (command, error) in [("pnpm test", true), ("git status", false), ("npm install node", false)] {
            let [call, result] = run("1", command, error);
            assert!(!ran(vec![write("/r/a.ts", "import ky from 'ky';"), call, result])["ky"], "{command}");
        }
    }

    #[test]
    fn everyday_words_in_a_prompt_are_not_exports() {
        let found = origins(&session(vec![
            EventKind::User("Validate it and store the text with `eq` or ne().".into()),
            write("/r/a.ts", "import { and, text, eq, ne } from 'drizzle-orm';"),
        ]));
        assert_eq!([&found["and"], &found["text"]], [&Origin::Heart; 2]);
        assert_eq!([&found["eq"], &found["ne"]], [&Origin::Told; 2]);
    }

    #[test]
    fn reading_after_writing_does_not_count() {
        let [call, result] = read("1", "a.ts", "import ky from 'ky'");
        assert_eq!(origins(&session(vec![write("a.ts", "import ky from 'ky'"), call, result]))["ky"], Origin::Heart);
    }

    #[test]
    fn a_write_that_failed_claims_nothing() {
        let answer = |error| EventKind::Result { call: "w".into(), text: String::new(), error };
        assert!(origins(&session(vec![write("a.ts", "import ky from 'ky'"), answer(true)])).is_empty());
        assert_eq!(origins(&session(vec![write("a.ts", "import ky from 'ky'"), answer(false)])).len(), 1);
        let script = json!({ "command": "cat > a.ts <<'EOF'\nimport ky from 'ky'\nEOF\nnode a.ts" });
        let run = EventKind::Call { id: "w".into(), name: "Bash".into(), input: script };
        assert!(origins(&session(vec![run, answer(true)])).contains_key("ky"), "the script failed after it wrote");
    }

    #[test]
    fn compaction_fades_what_was_read() {
        let [call, result] = read("1", "docs.md", "ky");
        let found = origins(&session(vec![call, result, EventKind::Compaction, write("a.ts", "import ky from 'ky'")]));
        assert_eq!(found["ky"], Origin::Read { source: "docs.md".into(), faded: true });
    }

    #[test]
    fn own_methods_are_not_claims() {
        let found = origins(&session(vec![write("a.ts", "store.hydrateAll();\nconst x = client.fetchEverything();"), write("b.ts", "class S {\n  hydrateAll() {\n  }\n}")]));
        assert_eq!(found.keys().collect::<Vec<_>>(), ["fetchEverything"]);
    }

    #[test]
    fn whole_words_only() {
        assert!(holds("a zod b", "zod") && holds("\"zod\"", "zod"));
        assert!(!holds("zodiac", "zod") && !holds("azod", "zod"));
    }
}
