//! After a command that installs, tells what new major versions change for the
//! code that is there: the moment in which nothing has failed yet.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use agent_sessions::hook::{project, root};
use regex::Regex;
use semver::Version;

use crate::exports::manifest;
use crate::claim::Language;
use crate::older::{LOCKS, git, locked, whose};
use crate::{go, look, python, rust};

/// What may change a lock file. Cargo does so whenever it builds.
static INSTALLS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:npm|pnpm|yarn|bun)\b[^|;&\n]*\s(?:i|install|add|up|update|upgrade)\b|(?:^|[;&|\n])\s*(?:yarn|bun install)\s*(?:$|[;&|\n])|\buv\s+(?:\S+\s+)*?(?:add|sync|lock|run|install)\b|\bpip3?\s+install\b|\b(?:poetry|pdm)\s+(?:add|update|install|sync|lock)\b|\bcargo\s+(?:\+\S+\s+)?(?:add|update|upgrade|build|check|clippy|test|run|fetch)\b|\bgo\s+(?:get|mod\s+(?:tidy|edit|vendor|download)|work\s+sync)\b").expect("a valid pattern"));

/// So many packages are told about at once, and in so many characters.
const PACKAGES: usize = 3;
const MOST: usize = 3000;
/// What was told is forgotten after a month.
const KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// A package that went from one version to another.
struct Move {
    folder: PathBuf,
    name: String,
    from: String,
    to: String,
}

/// Whether code that was written for one version may not fit the other.
fn breaks(from: &str, to: &str) -> bool {
    // `2.0` and `24.1.0.post1` are versions in Python.
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)\.(\d+)(?:\.(\d+))?").expect("a valid pattern"));
    let number = |text: &str| Version::parse(text.strip_prefix('v').unwrap_or(text)).ok().or_else(|| {
        let hit = NUMBER.captures(text)?;
        let part = |at: usize| hit.get(at).map_or(Some(0), |part| part.as_str().parse().ok());
        Some(Version::new(part(1)?, part(2)?, part(3)?))
    });
    let (Some(from), Some(to)) = (number(from), number(to)) else { return false };
    from.major != to.major || from.major == 0 && (from.minor != to.minor || from.minor == 0 && from.patch != to.patch)
}

/// The packages whose locked version is another than in the last commit.
fn moves(cwd: &Path) -> Vec<Move> {
    let top = project(cwd);
    let patterns: Vec<String> = LOCKS.iter().map(|lock| format!(":(glob)**/{lock}")).collect();
    let args = [&["diff", "--name-only", "--no-renames", "--relative", "HEAD", "--"], patterns.iter().map(String::as_str).collect::<Vec<_>>().as_slice()].concat();
    let mut out = Vec::new();
    for path in git(&top, &args).unwrap_or_default().lines() {
        let file = path.rsplit('/').next().unwrap_or(path);
        let folder = top.join(path).parent().unwrap_or(&top).to_path_buf();
        let (Some(old), Ok(new)) = (git(&top, &["show", &format!("HEAD:./{path}")]), std::fs::read_to_string(top.join(path))) else { continue };
        let asked: BTreeMap<String, String> = match whose(file) {
            Language::Rust => rust::versions(&folder),
            Language::Python => python::versions(&folder),
            Language::Go => go::versions(&folder),
            _ => {
                let own = manifest(&folder);
                let names = ["dependencies", "devDependencies"].into_iter().filter_map(|key| own[key].as_object()).flat_map(|list| list.keys().cloned());
                names.filter(|name| !name.starts_with("@types/")).map(|name| (name, String::new())).collect()
            }
        };
        for (name, now) in asked {
            let before = locked(file, &old, &name);
            let to = if now.is_empty() { locked(file, &new, &name).pop().unwrap_or_default() } else { now };
            // Several versions of a crate may have been there side by side.
            if let Some(from) = before.last().filter(|_| !before.contains(&to) && before.iter().all(|from| breaks(from, &to))) {
                // Other packages may have the same name.
                let name = match whose(file) {
                    Language::Python => format!("py:{name}"),
                    Language::Go => format!("go:{name}"),
                    _ => name,
                };
                out.push(Move { folder: folder.clone(), from: from.clone(), name, to });
            }
        }
    }
    out
}

/// Where it stands what a conversation was told.
fn notes(session: &str) -> Option<PathBuf> {
    let name: String = session.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(80).collect();
    (!name.is_empty()).then(|| root().join("byheart-upgrades").join(name))
}

/// Keeps the moves that this conversation has not heard of, and notes them.
fn fresh(session: &str, moves: Vec<Move>) -> std::io::Result<Vec<Move>> {
    let Some(file) = notes(session) else { return Ok(moves) };
    let known = std::fs::read_to_string(&file).unwrap_or_default();
    let line = |one: &Move| format!("{} {} {} {}", one.folder.display(), one.name, one.from, one.to);
    let moves: Vec<Move> = moves.into_iter().filter(|one| !known.lines().any(|told| told == line(one))).collect();
    if let (false, Some(dir)) = (moves.is_empty(), file.parent()) {
        std::fs::create_dir_all(dir)?;
        for old in std::fs::read_dir(dir)?.filter_map(Result::ok) {
            if old.metadata().and_then(|about| about.modified()).is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > KEPT)) {
                std::fs::remove_file(old.path())?;
            }
        }
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&file)?;
        moves.iter().try_for_each(|one| writeln!(out, "{}", line(one)))?;
    }
    Ok(moves)
}

/// What an agent is told after such a command, if anything.
pub fn told(command: &str, cwd: &Path, session: &str) -> Option<String> {
    if !INSTALLS.is_match(command) {
        return None;
    }
    let moves = fresh(session, moves(cwd)).ok()?;
    let (mut out, mut others) = (Vec::new(), Vec::new());
    for one in moves {
        let room = MOST.saturating_sub(out.iter().map(|text: &String| text.chars().count()).sum());
        // Only what this code may feel is worth a word.
        match look::upgrade(&one.folder, &one.name, Some(&one.from), room.max(800)) {
            Ok((text, true)) if out.len() < PACKAGES && room > 800 => out.push(text),
            Ok((_, false)) => {}
            _ => others.push(format!("`byheart changed {} --from {}`", one.name, one.from)),
        }
    }
    if !others.is_empty() {
        out.push(format!("Went to a new major version as well, and can be compared for the names that this project uses: {}\n", others.join(", ")));
    }
    (!out.is_empty()).then(|| format!("A new major version is installed. Its old and its new declarations were compared, so fix what is listed before you run anything.\n\n{}", out.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_installs_is_known() {
        for yes in ["npm i post@2", "npm install", "cd web && pnpm add -D post", "yarn", "yarn add post", "bun install", "npm --prefix web install post", "cargo add post", "cargo +nightly build -q", "pnpm --filter web up post", "uv add post", "uv sync", "uv pip install -U post", "uv --directory web lock --upgrade", "python -m pip install post", "poetry update post", "go get example.com/post/v2", "go mod tidy", "cd api && go get -u ./..."] {
            assert!(INSTALLS.is_match(yes), "{yes}");
        }
        for no in ["npm run build", "npm test", "git add package.json", "yarn build", "ls", "cargo fmt", "echo yarn is fine", "pip list", "uv --version", "poetry show", "go build ./...", "go mod why post"] {
            assert!(!INSTALLS.is_match(no), "{no}");
        }
    }

    #[test]
    fn only_a_major_version_may_break() {
        assert!(breaks("1.4.0", "2.0.0") && breaks("0.8.5", "0.9.0") && breaks("0.0.1", "0.0.2") && breaks("3.0.0", "2.9.0") && breaks("1.9", "2.0") && breaks("23.2", "24.1.post1"));
        assert!(!breaks("1.4.0", "1.5.0") && !breaks("0.8.5", "0.8.6") && !breaks("1.4.0", "workspace"));
    }
}
