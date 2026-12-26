//! Where a claim came from: something the agent read, something it was told,
//! or nothing at all, which leaves the model's memory.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, Event, EventKind, Session, actions};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::claim::{Claim, Class, claims, language, placed};
use crate::own::owns;
use crate::typed::{View, always, typed, views};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Traced {
    #[serde(flatten)]
    pub claim: Claim,
    /// The first file it was written to, from the repository root.
    pub file: String,
    /// The other files it was written to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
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

// The way to a folder, before the command that says something.
static ON_THE_WAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*(?:cd\s+(?:"[^"]*"|'[^']*'|\$\([^)]*\)|(?:\\.|[^\s;&])+)\s*(?:&&|;|\n)\s*)+"#).expect("a valid pattern"));

// What brings in the work of others, or another state of the files.
static MOVES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bgit\b[^\n;|&]*\s(?:am|apply|checkout|cherry-pick|merge|pull|rebase|reset|restore|revert|stash|switch)\b|(?:^|[\n;|&(])\s*(?:cp|mv|patch|rsync)\s").expect("a valid pattern"));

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
        Some(Action::Shell { command }) => {
            let rest = ON_THE_WAY.find(&command).map_or("", |way| &command[way.end()..]);
            line(&format!("$ {}", if rest.is_empty() { command.trim_start() } else { rest }))
        }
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
    // `import { type Plugin } from 'x'` and `import type React from 'x'` name
    // something from elsewhere.
    let imported = |hit: &regex::Captures, end: usize| {
        let next = code[end..].trim_start();
        hit[0].starts_with("type") && (next.starts_with([',', '}']) || next.starts_with("as ") || next.starts_with("from "))
    };
    DECLARED.captures_iter(code).filter_map(move |hit| (1..=3).find_map(|at| hit.get(at)).filter(|name| !imported(&hit, name.end()))).map(|name| name.as_str())
}

/// What a call wrote, as far as its words and the log before it tell. One that
/// failed put nothing in a file, but a script may write first and fail later.
pub fn writes(session: &Session, at: usize, cwd: &Path) -> Vec<Action> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return Vec::new() };
    let mut done = actions(name, input);
    let failed = session.result_of(at).map(|(_, error)| error);
    let command = done.iter().find_map(|action| if let Action::Shell { command } = action { Some(command) } else { None });
    let Some(command) = command else { return if failed == Some(true) { Vec::new() } else { done } };
    let Some((path, lines)) = typed(command, cwd).filter(|_| failed == Some(false)) else { return done };
    let file = cwd.join(&path);
    let first = &command[ON_THE_WAY.find(command).map_or(0, |way| way.end())..];
    let new = |line: &&str| !shown(session, at, line) && (always(first, line) || added(session, at, &file, line));
    let added: String = lines.lines().filter(new).flat_map(|line| [line, "\n"]).collect();
    if !added.is_empty() {
        done.push(Action::Write { path, added, removed: String::new() });
    }
    done
}

/// Whether the session has seen `file` without this line, which stands there
/// now. What it saw before the user's last word, or before it moved the files to
/// another state, no longer counts.
fn added(session: &Session, at: usize, file: &Path, line: &str) -> bool {
    let code = std::fs::read_to_string(file).unwrap_or_default();
    let moves = |action: &Action| matches!(action, Action::Shell { command } if MOVES.is_match(command));
    let turns = |event: &Event| match &event.kind {
        EventKind::User(_) => true,
        EventKind::Call { name, input, .. } => actions(name, input).iter().any(moves),
        _ => false,
    };
    let recent = session.events[..=at].iter().rposition(turns).map_or(0, |last| last + 1);
    (recent..at).any(|at| view(session, at, file).is_some_and(|view| view.lacks(line, &code)))
}

/// What a call showed of `file`, or put there as a whole.
fn view(session: &Session, at: usize, file: &Path) -> Option<View> {
    let EventKind::Call { name, input, .. } = &session.events[at].kind else { return None };
    let (text, _) = session.result_of(at).filter(|(_, error)| !error)?;
    let cwd = session.cwd_at(at).map_or(Path::new(""), PathBuf::as_path);
    let same = |path: &str| cwd.join(path) == file || cwd.join(path).canonicalize().is_ok_and(|path| file.canonicalize().is_ok_and(|file| path == file));
    match actions(name, input).as_slice() {
        [Action::Read { path }] if same(path) => Some(View::new(text, false)),
        [Action::Write { path, added, .. }] if input["content"].is_string() && same(path) => Some(View::new(added, true)),
        [Action::Shell { command }] => views(command).filter(|(path, _)| same(path)).map(|(_, top)| View::new(text, top)),
        _ => None,
    }
}

/// Whether the session has shown a line before this event. It was somewhere
/// already then, and a command that names it may only move or look for it.
fn shown(session: &Session, at: usize, line: &str) -> bool {
    session.events[..at].iter().any(|event| match &event.kind {
        EventKind::User(text) | EventKind::Notice(text) | EventKind::Result { text, error: false, .. } => text.contains(line),
        _ => false,
    })
}

/// The last call that ran a program or a test without an error.
pub fn last_run(session: &Session) -> Option<usize> {
    let ran = |action: &Action| matches!(action, Action::Shell { command } if RUNS.is_match(command));
    (0..session.events.len()).rev().find(|at| match &session.events[*at].kind {
        EventKind::Call { name, input, .. } => actions(name, input).iter().any(ran) && session.result_of(*at).is_some_and(|(_, error)| !error),
        _ => false,
    })
}

/// Every claim a session wrote into `repo`, with the origin of its first use.
/// `own` knows the names the repository's code declares.
pub fn trace(session: &Session, repo: &Path, told: &[String], own: impl Fn(&str) -> bool) -> Vec<Traced> {
    // What the context held so far: text, where it came from, and whether a
    // compaction has passed since.
    struct Seen<'a> {
        at: usize,
        text: &'a str,
        source: Option<String>,
        faded: bool,
    }
    let mut seen: Vec<Seen> = told.iter().map(|text| Seen { at: 0, text, source: None, faded: false }).collect();
    let mut calls: BTreeMap<&str, String> = BTreeMap::new();
    let mut mine: HashSet<String> = HashSet::new();
    let mut known: BTreeMap<Claim, usize> = BTreeMap::new();
    let mut out: Vec<(usize, Traced)> = Vec::new();
    let mut current: HashMap<String, Vec<(Claim, String)>> = HashMap::new();
    let mut owned: HashMap<(PathBuf, String), bool> = HashMap::new();
    let last_run = last_run(session);
    for (at, event) in session.events.iter().enumerate() {
        match &event.kind {
            EventKind::User(text) => seen.push(Seen { at, text, source: None, faded: false }),
            // A subagent's report or a hook's answer was read, not told.
            EventKind::Notice(text) => seen.push(Seen { at, text, source: Some("a notice".into()), faded: false }),
            EventKind::Result { call, text, .. } => {
                seen.push(Seen { at, text, source: Some(calls.get(call.as_str()).cloned().unwrap_or_default()), faded: false });
            }
            EventKind::Compaction { kept } => seen.iter_mut().filter(|item| item.source.is_some() && item.at + kept < at).for_each(|item| item.faded = true),
            EventKind::Agent(_) => {}
            EventKind::Call { id, name, input } => {
                calls.insert(id, source(name, input, repo));
                let cwd = session.cwd_at(at).map_or(repo, PathBuf::as_path);
                for action in writes(session, at, cwd) {
                    let Action::Write { path, added, removed } = action else { continue };
                    let Some(file) = relative(repo, cwd, &path) else { continue };
                    mine.extend(declared(&added).map(str::to_owned));
                    let before = claims(&file, &removed);
                    let mut new = claims(&file, &added);
                    // An edit inside a long import shows a name without its package.
                    let now = current.entry(file.clone()).or_insert_with(|| imported(repo, &file));
                    let has = |text: &str, line: &str| text.lines().any(|own| own.trim() == line);
                    let inside: Vec<Claim> = now.iter().filter(|(claim, line)| has(&added, line) && !has(&removed, line) && !new.iter().any(|other| other.text == claim.text)).map(|(claim, _)| claim.clone()).collect();
                    new.extend(inside);
                    for claim in new {
                        // An edit that repeats a line did not claim it anew.
                        let ours = claim.class == Class::Method && (mine.contains(&claim.text) || own(&claim.text));
                        if before.contains(&claim) || ours {
                            continue;
                        }
                        if let Some(first) = known.get(&claim) {
                            let first = &mut out[*first].1;
                            if first.file != file && !first.also.contains(&file) {
                                first.also.push(file.clone());
                            }
                            continue;
                        }
                        // An import that leads into the project says nothing about the world.
                        let path = match claim.class {
                            Class::Package | Class::Entry => Some(&claim.text),
                            Class::Symbol => claim.of.as_ref(),
                            _ => None,
                        };
                        let ours = path.is_some_and(|path| {
                            let folder = Path::new(&file).parent().unwrap_or(Path::new("")).to_path_buf();
                            *owned.entry((folder, path.clone())).or_insert_with(|| language(&file).is_some_and(|language| owns(repo, language, path, &file)))
                        });
                        if ours {
                            continue;
                        }
                        // The newest sighting wins, a sighting still in view first.
                        let hit = seen.iter().rev().filter(|item| if item.source.is_some() { supports(item.text, &claim) } else { says(item.text, &claim) }).min_by_key(|item| item.faded);
                        let origin = match hit {
                            Some(Seen { source: Some(source), faded, .. }) => Origin::Read { source: source.clone(), faded: *faded },
                            Some(_) => Origin::Told,
                            None => Origin::Heart,
                        };
                        known.insert(claim.clone(), out.len());
                        out.push((at, Traced { claim, file: file.clone(), also: Vec::new(), origin, ran: false }));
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

/// The names a file imports now, each with its line.
fn imported(repo: &Path, file: &str) -> Vec<(Claim, String)> {
    let code = std::fs::read_to_string(repo.join(file)).unwrap_or_default();
    let lines: Vec<&str> = code.lines().map(str::trim).collect();
    placed(file, &code).into_iter().filter(|(claim, _)| claim.class == Class::Symbol).filter_map(|(claim, line)| Some((claim, (*lines.get(line - 1)?).to_owned()))).collect()
}

/// Everything a session wrote, by file.
pub fn written(session: &Session, repo: &Path) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (at, event) in session.events.iter().enumerate() {
        if !matches!(event.kind, EventKind::Call { .. }) {
            continue;
        }
        let cwd = session.cwd_at(at).map_or(repo, PathBuf::as_path);
        for action in writes(session, at, cwd) {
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
        trace(session, Path::new("/r"), &[], |_| false).into_iter().map(|item| (item.claim.text, item.origin)).collect()
    }

    #[test]
    fn an_imported_type_is_not_declared_here() {
        let code = "import { z, type Infer, type Input as In } from 'zod';\nimport type React from 'react';\nimport {\n  type Last\n} from 'x';\ntype Mine = 1;\nexport type Box<T> = T;\n";
        assert_eq!(declared(code).collect::<Vec<_>>(), ["Mine", "Box"]);
        assert_eq!(declared("type Walker struct {\n}\ntrait A {\n    type Item;\n}\n").collect::<Vec<_>>(), ["Walker", "A", "Item"]);
        let found = origins(&session(vec![write("/r/a.ts", "import { z, type Infer } from 'zod';")]));
        assert_eq!(found["Infer"], Origin::Heart);
    }

    #[test]
    fn a_source_is_named_by_its_command_not_its_folder() {
        let named = |command: &str| source("Bash", &json!({ "command": command }), Path::new("/r"));
        assert_eq!(named("cd /r/some/long/folder && cat node_modules/x/index.d.ts | head"), "$ cat node_modules/x/index.d.ts | head");
        assert_eq!(named("cd \"/a b\" && cd c\\ d; cd $(git rev-parse --show-toplevel)\n\nrg x"), "$ rg x");
        assert_eq!(named("cd /r/web"), "$ cd web");
        assert_eq!(named("cdk synth && ls"), "$ cdk synth && ls");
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
        let ran = |kinds: Vec<EventKind>| trace(&session(kinds), Path::new("/r"), &[], |_| false).into_iter().map(|item| (item.claim.text, item.ran)).collect::<BTreeMap<_, _>>();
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
        let after = |kept: usize| {
            let [call, result] = read("1", "docs.md", "ky");
            origins(&session(vec![call, result, EventKind::Compaction { kept }, write("a.ts", "import ky from 'ky'")]))["ky"].clone()
        };
        assert_eq!(after(0), Origin::Read { source: "docs.md".into(), faded: true });
        assert_eq!(after(1), Origin::Read { source: "docs.md".into(), faded: false }, "the compaction kept it word for word");
    }

    #[test]
    fn own_methods_are_not_claims() {
        let found = origins(&session(vec![write("a.ts", "store.hydrateAll();\nconst x = client.fetchEverything();"), write("b.ts", "class S {\n  hydrateAll() {\n  }\n}")]));
        assert_eq!(found.keys().collect::<Vec<_>>(), ["fetchEverything"]);
    }

    #[test]
    fn a_claim_keeps_every_file_and_no_name_hides_an_import() {
        let import = "import { run } from 'ky/run';";
        let found = trace(&session(vec![write("/r/a.ts", import), write("/r/b.ts", import), write("/r/a.ts", import), write("/r/c.ts", "export function run() {}")]), Path::new("/r"), &[], |name| name == "run");
        let run = found.iter().find(|item| item.claim.text == "run").expect("an import is a claim whatever the project declares");
        assert_eq!((run.file.as_str(), run.also.as_slice()), ("a.ts", ["b.ts".to_owned()].as_slice()));
    }

    #[test]
    fn a_name_added_inside_a_long_import_is_a_claim() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.ts"), "import {\n  old,\n  fresh,\n} from 'ky';\n").unwrap();
        let edit = EventKind::Call { id: "e".into(), name: "Edit".into(), input: json!({ "file_path": repo.path().join("a.ts"), "old_string": "  old,\n", "new_string": "  old,\n  fresh,\n" }) };
        let found = trace(&session(vec![edit]), repo.path(), &[], |_| false);
        assert_eq!(found.iter().map(|item| (item.claim.text.as_str(), item.claim.of.as_deref())).collect::<Vec<_>>(), [("fresh", Some("ky"))]);
    }

    #[test]
    fn an_import_from_the_project_is_no_claim() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("tsconfig.json"), r#"{ "compilerOptions": { "paths": { "@lib/*": ["./lib/*"] } } }"#).unwrap();
        let file = repo.path().join("a.ts");
        let found = trace(&session(vec![write(file.to_str().unwrap(), "import { a } from '@lib/a';\nimport { b } from 'b';")]), repo.path(), &[], |_| false);
        assert_eq!(found.iter().map(|item| item.claim.text.as_str()).collect::<Vec<_>>(), ["b", "b"]);
    }

    #[test]
    fn whole_words_only() {
        assert!(holds("a zod b", "zod") && holds("\"zod\"", "zod"));
        assert!(!holds("zodiac", "zod") && !holds("azod", "zod"));
    }
}
