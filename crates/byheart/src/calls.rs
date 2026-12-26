//! Checks how packages are called, not only that the names exist: the project's
//! own TypeScript compares every call the agent wrote with the installed types.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::Context;
use regex::Regex;
use serde::Serialize;

use crate::claim::{Class, Language, claims, language};
use crate::dated::{Dated, dated};
use crate::origin::holds;
use crate::verify::Installed;

/// A call that does not fit the package it goes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Misfit {
    pub file: String,
    pub line: usize,
    /// What is called, or the type that was given something it does not have.
    pub name: String,
    pub why: String,
}

/// Long enough for a cold start on a large project.
const LIMIT: Duration = Duration::from_secs(40);

static ERROR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(.+?)\((\d+),(\d+)\): error TS(\d+): (.+)$").expect("a valid pattern"));
static OF_TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"in type '(?:typeof )?([A-Za-z_$][\w$]*)").expect("a valid pattern"));

/// What each error is about. Plain JavaScript has no types of its own, so
/// only errors that hold without them count there.
fn about(code: u32, typed: bool) -> Option<Subject> {
    match code {
        // Expected 1 arguments, but got 2.
        2554 | 2555 => Some(Subject::Callee),
        // No overload matches, or an argument has the wrong type.
        2345 | 2769 if typed => Some(Subject::Callee),
        // An option that the type does not have. A missing member is left out:
        // a plugin or a test setup may add it from a file that is not read here.
        2353 | 2561 => Some(Subject::Type),
        _ => None,
    }
}

enum Subject {
    Callee,
    Type,
}

/// The name before the parenthesis that holds `at`, or the name at `at`.
fn callee(code: &str, at: usize) -> Option<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let after = code[at..].trim_start_matches(word);
    let here = &code[at..code.len() - after.len()];
    if !here.is_empty() && after.trim_start().starts_with(['(', '<']) {
        return Some(here);
    }
    let mut depth = 0;
    for (open, c) in code[..at].char_indices().rev() {
        match c {
            ')' | ']' | '}' => depth += 1,
            '(' if depth == 0 => {
                let mut before = code[..open].trim_end();
                // `create<State>(`
                if before.ends_with('>') {
                    before = before[..before.rfind('<')?].trim_end();
                }
                let start = before.trim_end_matches(word).len();
                return (start < before.len()).then(|| &before[start..]);
            }
            '(' | '[' | '{' => depth -= 1,
            _ => {}
        }
        // An opening brace that nothing closed is an object among the arguments.
        depth = depth.max(0);
    }
    None
}

/// Where a line and column, counted in UTF-16 as TypeScript does, lie in the code.
fn offset(code: &str, line: usize, column: usize) -> Option<usize> {
    let start = code.split_inclusive('\n').take(line - 1).map(str::len).sum::<usize>();
    let mut units = 0;
    for (at, c) in code[start..].char_indices() {
        if units >= column - 1 {
            return Some(start + at);
        }
        units += c.len_utf16();
    }
    Some(code.len())
}

/// The compiler closest to a file, or the one on the path.
fn compiler(repo: &Path, file: &Path) -> Option<PathBuf> {
    let own = file.ancestors().skip(1).take_while(|dir| dir.starts_with(repo)).map(|dir| dir.join("node_modules/.bin/tsc")).find(|tsc| tsc.is_file());
    own.or_else(|| std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join("tsc")).find(|tsc| tsc.is_file()))
}

/// Files that one compiler reads together, as the project would.
pub struct Group {
    pub tsc: PathBuf,
    pub root: PathBuf,
    config: Option<PathBuf>,
    files: Vec<PathBuf>,
}

/// Describes a group to the compiler, in `folder`.
fn project(Group { root, config, files, .. }: &Group, folder: &Path) -> anyhow::Result<PathBuf> {
    let mut options = serde_json::json!({ "noEmit": true, "skipLibCheck": true, "allowJs": true, "checkJs": true, "incremental": false, "composite": false, "typeRoots": [root.join("node_modules/@types")] });
    if config.is_none() {
        let own = serde_json::json!({ "strict": false, "target": "esnext", "module": "esnext", "moduleResolution": "bundler", "jsx": "preserve", "allowImportingTsExtensions": true });
        options.as_object_mut().zip(own.as_object()).into_iter().for_each(|(all, own)| all.extend(own.clone()));
    }
    // Declarations at these places change the types that packages bring.
    let extra = ["", "src", "types", "src/types", "@types"].iter().filter_map(|dir| std::fs::read_dir(root.join(dir)).ok()).flatten().filter_map(Result::ok).map(|entry| entry.path());
    let files: Vec<PathBuf> = files.iter().cloned().chain(extra.filter(|path| path.to_string_lossy().ends_with(".d.ts"))).collect();
    let mut project = serde_json::json!({ "compilerOptions": options, "files": files, "include": [] });
    if let Some(config) = config {
        project["extends"] = config.to_string_lossy().into();
    }
    let file = folder.join("tsconfig.json");
    std::fs::write(&file, project.to_string())?;
    Ok(file)
}

/// What a command prints, when it ends in time.
pub fn run(mut command: Command) -> anyhow::Result<String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().with_context(|| format!("cannot start {name}"))?;
    let mut output = child.stdout.take().context("no output")?;
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        output.read_to_end(&mut said).map(|_| String::from_utf8_lossy(&said).into_owned())
    });
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > LIMIT {
            child.kill()?;
            child.wait()?;
            anyhow::bail!("{name} took too long");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(reader.join().map_err(|_| anyhow::anyhow!("the output of {name} could not be read"))??)
}

/// The calls in `files` that do not fit the installed packages, and what these
/// have deprecated. Errors about the project's own code are left to the
/// project's own checks.
pub fn misfits(repo: &Path, files: &HashSet<&str>, own: &HashSet<String>, installed: &mut Installed) -> (Vec<Misfit>, Vec<Dated>) {
    // Files are checked together with the others of the same package.
    let mut groups: BTreeMap<(PathBuf, PathBuf, Option<PathBuf>), Vec<PathBuf>> = BTreeMap::new();
    for name in files.iter().filter(|name| language(name) == Some(Language::Script) && [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts"].iter().any(|end| name.ends_with(end))) {
        let file = repo.join(name);
        let above = || file.ancestors().skip(1).take_while(|dir| dir.starts_with(repo));
        let Some(root) = above().find(|dir| dir.join("node_modules").is_dir()).filter(|_| file.is_file()) else { continue };
        let Some(tsc) = compiler(repo, &file) else { continue };
        let config = above().map(|dir| dir.join("tsconfig.json")).find(|config| config.is_file());
        groups.entry((tsc, root.to_path_buf(), config)).or_default().push(file);
    }
    let (mut out, mut old) = (Vec::new(), Vec::new());
    for ((tsc, root, config), files) in groups {
        let group = Group { tsc, root, config, files };
        // A compiler that cannot run says nothing about the code.
        let Ok(folder) = tempfile::Builder::new().prefix("byheart-").tempdir() else { continue };
        let Ok(project) = project(&group, folder.path()) else { continue };
        let mut tsc = Command::new(&group.tsc);
        tsc.args(["--pretty", "false", "-p"]).arg(&project).current_dir(&group.root);
        // Both read the same files for seconds, so they do it side by side.
        let said = std::thread::scope(|scope| {
            let errors = scope.spawn(|| run(tsc));
            old.extend(dated(repo, &group, &project));
            errors.join()
        });
        if let Ok(Ok(said)) = said {
            out.extend(read(&said, repo, &group.root, own, installed));
        }
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out.dedup_by(|a, b| (&a.file, a.line, &a.name) == (&b.file, b.line, &b.name));
    (out, old)
}

fn read(said: &str, repo: &Path, root: &Path, own: &HashSet<String>, installed: &mut Installed) -> Vec<Misfit> {
    let mut out = Vec::new();
    for hit in ERROR.captures_iter(said) {
        let path = root.join(&hit[1]);
        let Some(file) = path.canonicalize().ok().and_then(|path| Some(path.strip_prefix(repo).ok()?.to_string_lossy().into_owned())) else { continue };
        let typed = [".ts", ".tsx", ".mts"].iter().any(|end| file.ends_with(end));
        let (Ok(line), Ok(column), Ok(number)) = (hit[2].parse::<usize>(), hit[3].parse::<usize>(), hit[4].parse::<u32>()) else { continue };
        let Some(subject) = about(number, typed) else { continue };
        let Ok(code) = std::fs::read_to_string(&path) else { continue };
        let name = match subject {
            Subject::Callee => offset(&code, line, column).and_then(|at| callee(&code, at)).map(str::to_owned),
            Subject::Type => OF_TYPE.captures(&hit[5]).map(|hit| hit[1].to_owned()),
        };
        let Some(name) = name.filter(|name| !own.contains(name) && !browser(name)) else { continue };
        let imported = claims(&file, &code).into_iter().any(|claim| claim.class == Class::Symbol && claim.text == name);
        if imported || installed.has(&name, &file, &code) {
            out.push(Misfit { file, line, name, why: hit[5].trim_end_matches('.').to_owned() });
        }
    }
    out
}

/// Types every browser has. Packages repeat them, and scripts without types
/// use them loosely.
fn browser(name: &str) -> bool {
    name.starts_with("HTML") || name.ends_with("Event") || matches!(name, "Element" | "EventTarget" | "Node" | "Window" | "Document" | "Object" | "Function" | "String" | "Array" | "Promise" | "Error")
}

/// Whether the agent wrote this line, seen from everything it put into the file.
pub fn wrote(added: &str, repo: &Path, file: &str, line: usize) -> bool {
    let code = std::fs::read_to_string(repo.join(file)).unwrap_or_default();
    code.lines().nth(line - 1).map(str::trim).is_some_and(|line| !line.is_empty() && added.lines().any(|own| own.trim() == line || holds(own, line)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_called() {
        let code = "app.serve({ port: 1, deep: f(2) }, extra);\nconst s = create<State>(a, b);\n";
        let at = |what: &str| callee(code, code.find(what).unwrap());
        assert_eq!([at("extra"), at("deep"), at("serve"), at("2)"), at("b);")], [Some("serve"), Some("serve"), Some("serve"), Some("f"), Some("create")]);
        assert_eq!(callee("const a = 1;", 6), None);
    }

    #[test]
    fn columns_are_counted_as_the_compiler_does() {
        assert_eq!(offset("a\n'😀' x", 2, 6), Some("a\n'😀' ".len()));
    }

    #[test]
    fn only_calls_into_packages_count() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("node_modules/tiny")).unwrap();
        std::fs::write(root.join("node_modules/tiny/index.d.ts"), "export declare function start(a: Options): void;\nexport interface Options { port: number }\n").unwrap();
        std::fs::write(root.join("a.mjs"), "import { start } from 'tiny';\nstart({ prot: 1 });\nstart(1, 2);\nmine(1, 2);\n").unwrap();
        let said = "a.mjs(2,9): error TS2353: Object literal may only specify known properties, and 'prot' does not exist in type 'Options'.\na.mjs(3,10): error TS2554: Expected 1 arguments, but got 2.\na.mjs(4,9): error TS2554: Expected 1 arguments, but got 2.\na.mjs(3,7): error TS2345: Argument of type 'number' is not assignable.\n";
        let found = read(said, &root, &root, &HashSet::from(["mine".to_owned()]), &mut Installed::new(&root));
        assert_eq!(found.iter().map(|misfit| (misfit.line, misfit.name.as_str())).collect::<Vec<_>>(), [(2, "Options"), (3, "start")]);
        assert!(wrote("start(1, 2);", &root, "a.mjs", 3) && !wrote("start(1, 2);", &root, "a.mjs", 2));
    }
}
