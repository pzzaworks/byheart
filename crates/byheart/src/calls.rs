//! Checks how packages are called, not only that the names exist: the project's
//! own TypeScript compares every call the agent wrote with the installed types.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::Context;
use regex::Regex;
use serde::Serialize;

use crate::answer::wide;
use crate::claim::{Class, Language, claims, language, placed};
use crate::dated::{Dated, dated};
use crate::exports::near;
use crate::origin::{Traced, holds};
use crate::own::above;
use crate::verify::{Installed, Verdict};

/// A call that does not fit the package it goes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Misfit {
    pub file: String,
    pub line: usize,
    /// What is called, or the type that was given something it does not have.
    pub name: String,
    pub why: String,
    /// The subagent that wrote it, where the main agent did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

/// The same as it is seen in one file.
pub struct Unfit {
    pub line: usize,
    /// What is called, as the code writes it.
    pub name: String,
    pub why: String,
}

/// The names that are close to one, or else those that only a letter or two keep
/// from it.
pub fn closest(own: &BTreeSet<String>, name: &str) -> Vec<String> {
    let close = near(own, name);
    if close.is_empty() { own.iter().filter(|other| name.len() > 3 && apart(name, other) < 3).cloned().collect() } else { close }
}

/// The end of a remark that something is not there: what is close to it, or
/// else what it `has`.
pub fn like(own: &BTreeSet<String>, name: &str, has: &str) -> String {
    let close = closest(own, name);
    let quoted = |names: &mut dyn Iterator<Item = &String>| names.map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
    match (close.is_empty(), own.is_empty()) {
        (false, _) => format!(". Close: {}", quoted(&mut close.iter())),
        (true, false) => format!(". It {has} {}", wide(&quoted(&mut own.iter()), 240)),
        (true, true) => String::new(),
    }
}

/// How many letters have to change to make one name of the other.
fn apart(one: &str, other: &str) -> usize {
    let mut row: Vec<usize> = (0..=other.len()).collect();
    for (at, mine) in one.bytes().enumerate() {
        let mut before = std::mem::replace(&mut row[0], at + 1);
        for (to, theirs) in other.bytes().enumerate() {
            let here = (before + usize::from(mine != theirs)).min(row[to] + 1).min(row[to + 1] + 1);
            before = std::mem::replace(&mut row[to + 1], here);
        }
    }
    row[other.len()]
}

/// What a project's own compiler says about the files an agent wrote.
#[derive(Default)]
pub struct Answer {
    /// The calls that do not fit the installed packages.
    pub misfits: Vec<Misfit>,
    /// The names these have deprecated.
    pub dated: Vec<Dated>,
    /// The imported names it does not find: file, name and module.
    pub unknown: HashSet<(String, String, String)>,
    /// The ones it has seen and has nothing against.
    pub accepted: HashSet<(String, String, String)>,
    pub gaps: Gaps,
}

/// The files the compiler could not be asked about, each with the reason.
#[derive(Default)]
pub struct Gaps {
    pub calls: BTreeMap<String, String>,
    /// Those whose deprecated names nobody could tell.
    pub dated: BTreeMap<String, String>,
}

impl Gaps {
    fn add(&mut self, file: &str, why: &str) {
        self.calls.insert(file.to_owned(), why.to_owned());
        self.dated.insert(file.to_owned(), why.to_owned());
    }
}

impl Answer {
    /// The compiler's word on an imported name. It reads types as we cannot, so
    /// a name it accepts is there, and one it does not find is missing.
    pub fn settle(&self, item: &Traced, ours: Verdict) -> Verdict {
        let Some(of) = item.claim.of.as_ref().filter(|_| item.claim.class == Class::Symbol) else { return ours };
        let import = (item.file.clone(), item.claim.text.clone(), of.clone());
        if self.unknown.contains(&import) {
            return Verdict::Missing(format!("not exported by {of}"));
        }
        match ours {
            Verdict::Missing(why) if self.accepted.contains(&import) && why.starts_with("not exported by") => Verdict::Holds(of.clone()),
            ours => ours,
        }
    }
}

/// Long enough for a cold start on a large project.
const LIMIT: Duration = Duration::from_secs(40);

/// How many compilers run side by side. Each may need a gigabyte.
const AT_ONCE: usize = 4;

static ERROR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(.+?)\((\d+),(\d+)\): error TS(\d+): (.+)$").expect("a valid pattern"));
/// An error without a place, about the project as a whole.
static STOPPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^error TS\d+: (.+)$").expect("a valid pattern"));
/// Where `--explainFiles` says why it has read a file.
static IMPORTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s+Imported via ["'`]([^"'`]+)["'`] from file '(.+?)'(?: with | to |\s*$)"#).expect("a valid pattern"));
static NO_EXPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"has no exported member (?:named )?'([^']+)'").expect("a valid pattern"));
static OF_TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"in type '(.+?)'(?:\.|$)").expect("a valid pattern"));
/// A package's type, declared again to add to it.
static AGAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^All declarations of '([A-Za-z_$][\w$]*)' must have identical type parameters").expect("a valid pattern"));
/// A name in a type, or a text in it, which is no name.
static NAMES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""[^"]*"|[A-Za-z_$][\w$]*"#).expect("a valid pattern"));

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
        // A package's type that the file adds to, in the shape it once had.
        2428 if typed => Some(Subject::Again),
        // The module has no such export, with a similar name or a default beside it.
        2305 | 2614 | 2724 => Some(Subject::Import),
        _ => None,
    }
}

enum Subject {
    Callee,
    Type,
    Again,
    Import,
}

/// The names in a type, from the outside in: `Deep<Options>` is about the
/// options of a package as much as `Options` is. TypeScript's own wrappers
/// belong to nobody.
fn named(kind: &str) -> Vec<&str> {
    let wrapper = |name: &str| matches!(name, "Partial" | "Required" | "Readonly" | "Pick" | "Omit" | "Record" | "Exclude" | "Extract" | "NonNullable" | "NoInfer" | "Awaited" | "Parameters" | "ReturnType" | "InstanceType" | "Promise" | "Array" | "ReadonlyArray" | "Map" | "Set");
    NAMES.find_iter(kind).map(|hit| hit.as_str()).filter(|name| name.starts_with(char::is_uppercase) && !wrapper(name)).collect()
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
fn compiler(repo: &Path, file: &str) -> Option<PathBuf> {
    let own = above(repo, file).map(|dir| dir.join("node_modules/.bin/tsc")).find(|tsc| tsc.is_file());
    own.or_else(|| std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join("tsc")).find(|tsc| tsc.is_file()))
}

/// Files that one compiler reads together, as the project would.
pub struct Group {
    pub tsc: PathBuf,
    pub root: PathBuf,
    config: Option<PathBuf>,
    /// As seen from the repository.
    files: Vec<String>,
}

/// Describes a group to the compiler, in `folder`.
fn project(repo: &Path, Group { root, config, files, .. }: &Group, folder: &Path) -> anyhow::Result<PathBuf> {
    let mut options = serde_json::json!({ "noEmit": true, "skipLibCheck": true, "allowJs": true, "checkJs": true, "incremental": false, "composite": false, "typeRoots": [root.join("node_modules/@types")] });
    if config.is_none() {
        let own = serde_json::json!({ "strict": false, "target": "esnext", "module": "esnext", "moduleResolution": "bundler", "jsx": "preserve", "allowImportingTsExtensions": true });
        options.as_object_mut().zip(own.as_object()).into_iter().for_each(|(all, own)| all.extend(own.clone()));
    }
    // Declarations at these places change the types that packages bring. In a
    // workspace the packages may lie above the project that has them.
    let homes = BTreeSet::from_iter([Some(root.as_path()), config.as_deref().and_then(Path::parent)].into_iter().flatten());
    let places = homes.into_iter().flat_map(|home| ["", "src", "types", "src/types", "@types"].map(|dir| home.join(dir)));
    let extra = places.filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().filter_map(Result::ok).map(|entry| entry.path());
    let files: Vec<PathBuf> = files.iter().map(|file| repo.join(file)).chain(extra.filter(|path| path.to_string_lossy().ends_with(".d.ts"))).collect();
    let mut project = serde_json::json!({ "compilerOptions": options, "files": files, "include": [] });
    if let Some(config) = config {
        project["extends"] = config.to_string_lossy().into();
    }
    let file = folder.join("tsconfig.json");
    std::fs::write(&file, project.to_string())?;
    Ok(file)
}

/// What a command prints and how it ends, when it ends in time.
pub fn run(mut command: Command) -> anyhow::Result<(String, ExitStatus)> {
    let name = Path::new(command.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().with_context(|| format!("{name} could not be started"))?;
    let mut output = child.stdout.take().context("no output")?;
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        output.read_to_end(&mut said).map(|_| String::from_utf8_lossy(&said).into_owned())
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > LIMIT {
            child.kill()?;
            child.wait()?;
            anyhow::bail!("{name} took too long");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = reader.join().map_err(|_| anyhow::anyhow!("the output of {name} could not be read"))??;
    Ok((said, status))
}

/// Whether the compiler came to the meaning of the code. It ends before that
/// at an error in the syntax or the settings, with no word about the rest.
fn finished(said: &str, status: ExitStatus) -> bool {
    // Most codes below 2000 are about the syntax. These are about modules and types.
    const LATE: [u32; 23] = [1192, 1202, 1203, 1205, 1259, 1308, 1323, 1343, 1361, 1362, 1375, 1378, 1431, 1432, 1448, 1470, 1471, 1479, 1484, 1485, 1541, 1542, 1543];
    let late = |code: u32| matches!(code, 2000..5000 | 7000..8000 | 17004 | 18004 | 18046..=18050) || LATE.contains(&code);
    status.success() || ERROR.captures_iter(said).any(|hit| hit[4].parse().is_ok_and(late))
}

/// Why the compiler did not come to the meaning of the code.
fn stopped(said: &str, repo: &Path, root: &Path) -> String {
    if let Some(hit) = ERROR.captures(said) {
        let why = hit[5].trim_end_matches('.');
        return match inside(repo, root, &hit[1]) {
            Some(file) => format!("TypeScript stopped at {file}:{}: {why}", &hit[2]),
            None => format!("TypeScript stopped: {why}"),
        };
    }
    STOPPED.captures(said).map_or_else(|| "TypeScript gave no answer".to_owned(), |hit| format!("TypeScript stopped: {}", hit[1].trim_end_matches('.')))
}

/// A file as the compiler names it, seen from the repository.
fn inside(repo: &Path, root: &Path, name: &str) -> Option<String> {
    Some(root.join(name).canonicalize().ok()?.strip_prefix(repo).ok()?.to_string_lossy().into_owned())
}

/// What the compiler says about a group, and which deprecated names it finds.
type Said = (anyhow::Result<(String, ExitStatus)>, Result<Vec<Dated>, String>);

fn compile(repo: &Path, group: &Group) -> anyhow::Result<Said> {
    let folder = tempfile::Builder::new().prefix("byheart-").tempdir()?;
    let project = project(repo, group, folder.path())?;
    let mut tsc = Command::new(&group.tsc);
    tsc.args(["--pretty", "false", "--explainFiles", "-p"]).arg(&project).current_dir(&group.root);
    // Both read the same files for seconds, so they do it side by side.
    std::thread::scope(|scope| {
        let errors = scope.spawn(|| run(tsc));
        let old = dated(repo, group, &project);
        Ok((errors.join().unwrap_or_else(|_| Err(anyhow::anyhow!("tsc could not be read"))), old))
    })
}

/// Asks the compiler about `files`. Errors about the project's own code are left
/// to the project's own checks; `own` knows the names it declares.
pub fn ask(repo: &Path, files: &HashSet<&str>, own: &dyn Fn(&str) -> bool, installed: &mut Installed) -> Answer {
    let mut out = Answer::default();
    // Files are checked together with the others of the same package.
    let mut groups: BTreeMap<(PathBuf, PathBuf, Option<PathBuf>), Vec<String>> = BTreeMap::new();
    for name in files.iter().filter(|name| language(name) == Some(Language::Script) && repo.join(name).is_file()) {
        let Some(root) = above(repo, name).find(|dir| dir.join("node_modules").is_dir()) else { continue };
        if let Some(end) = ["vue", "svelte", "astro"].iter().find(|end| name.ends_with(&format!(".{end}"))) {
            out.gaps.add(name, &format!("TypeScript does not read .{end} files"));
            continue;
        }
        let Some(tsc) = compiler(repo, name) else {
            out.gaps.add(name, "TypeScript was not found");
            continue;
        };
        let config = above(repo, name).map(|dir| dir.join("tsconfig.json")).find(|config| config.is_file());
        groups.entry((tsc, root, config)).or_default().push((*name).to_owned());
    }
    let groups: Vec<Group> = groups.into_iter().map(|((tsc, root, config), files)| Group { tsc, root, config, files }).collect();
    // Each one takes seconds, most of them on one core.
    for some in groups.chunks(AT_ONCE) {
        let said: Vec<_> = std::thread::scope(|scope| {
            let all: Vec<_> = some.iter().map(|group| scope.spawn(|| compile(repo, group))).collect();
            all.into_iter().map(|one| one.join().unwrap_or_else(|_| Err(anyhow::anyhow!("TypeScript gave no answer")))).collect()
        });
        for (group, said) in some.iter().zip(said) {
            // A compiler that cannot run says nothing about the code.
            let (said, old) = said.unwrap_or_else(|error| (Err(anyhow::anyhow!("{error}")), Err(error.to_string())));
            match old {
                Ok(old) => out.dated.extend(old),
                Err(why) => out.gaps.dated.extend(group.files.iter().map(|file| (file.clone(), why.clone()))),
            }
            let gap = match said {
                Ok((said, status)) => {
                    let complaints = read(&said, repo, &group.root, own, installed, &mut out);
                    if finished(&said, status) {
                        accept(&said, repo, group, &complaints, &mut out);
                        continue;
                    }
                    stopped(&said, repo, &group.root)
                }
                Err(error) => error.to_string(),
            };
            out.gaps.calls.extend(group.files.iter().map(|file| (file.clone(), gap.clone())));
        }
    }
    out.misfits.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out.misfits.dedup_by(|a, b| (&a.file, a.line, &a.name) == (&b.file, b.line, &b.name));
    out
}

/// The modules whose types the compiler has read for an import: the file that
/// has the import, and its path. For the others it takes any name.
fn resolved(said: &str, repo: &Path, root: &Path) -> HashSet<(String, String)> {
    let mut typed = false;
    let mut out = HashSet::new();
    for line in said.lines() {
        if !line.starts_with(' ') {
            typed = [".ts", ".tsx", ".mts", ".cts"].iter().any(|end| line.trim_end().ends_with(end));
        } else if let Some(hit) = IMPORTED.captures(line).filter(|_| typed) {
            out.extend(inside(repo, root, &hit[2]).map(|file| (file, hit[1].to_owned())));
        }
    }
    out
}

/// Notes the imported names the compiler has read types for and has nothing
/// against. A file that tells it to keep quiet somewhere is left out.
fn accept(said: &str, repo: &Path, group: &Group, complaints: &HashSet<(String, usize)>, out: &mut Answer) {
    let resolved = resolved(said, repo, &group.root);
    for file in &group.files {
        let code = std::fs::read_to_string(repo.join(file)).unwrap_or_default();
        if ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"].iter().any(|mark| code.contains(mark)) {
            continue;
        }
        let names = placed(file, &code).into_iter().filter(|(claim, _)| claim.class == Class::Symbol).filter_map(|(claim, line)| Some((claim.text, claim.of?, line)));
        let (bad, good): (Vec<_>, Vec<_>) = names.partition(|(_, of, line)| complaints.contains(&(file.clone(), *line)) || !resolved.contains(&(file.clone(), of.clone())));
        // One name may be imported twice, and be wrong once.
        let good = good.into_iter().filter(|(name, of, _)| !bad.iter().any(|(other, from, _)| (other, from) == (name, of)));
        out.accepted.extend(good.map(|(name, of, _)| (file.clone(), name, of)));
    }
}

/// Takes over what the compiler says. Returns the lines it has something
/// against, whatever that is.
fn read(said: &str, repo: &Path, root: &Path, own: &dyn Fn(&str) -> bool, installed: &mut Installed, out: &mut Answer) -> HashSet<(String, usize)> {
    let mut complaints = HashSet::new();
    for hit in ERROR.captures_iter(said) {
        let path = root.join(&hit[1]);
        let Some(file) = inside(repo, root, &hit[1]) else { continue };
        let typed = [".ts", ".tsx", ".mts"].iter().any(|end| file.ends_with(end));
        let (Ok(line), Ok(column), Ok(number)) = (hit[2].parse::<usize>(), hit[3].parse::<usize>(), hit[4].parse::<u32>()) else { continue };
        if (2000..3000).contains(&number) {
            complaints.insert((file.clone(), line));
        }
        let Some(subject) = about(number, typed) else { continue };
        let Ok(code) = std::fs::read_to_string(&path) else { continue };
        let names: Vec<&str> = match subject {
            Subject::Callee => offset(&code, line, column).and_then(|at| callee(&code, at)).into_iter().collect(),
            Subject::Type => OF_TYPE.captures(&hit[5]).and_then(|hit| hit.get(1)).map(|kind| named(kind.as_str())).unwrap_or_default(),
            // Adding to a type declares its name, so it looks like the project's own.
            Subject::Again => {
                let name = AGAIN.captures(&hit[5]).map(|hit| hit[1].to_owned()).filter(|name| code.contains("declare module") && installed.has(name, &file, &code));
                out.misfits.extend(name.map(|name| Misfit { file, line, name, why: hit[5].trim_end_matches('.').to_owned(), subagent: None }));
                continue;
            }
            Subject::Import => {
                let missing = NO_EXPORT.captures(&hit[5]).map(|hit| hit[1].to_owned());
                let claim = placed(&file, &code).into_iter().find(|(claim, at)| *at == line && claim.class == Class::Symbol && Some(&claim.text) == missing.as_ref());
                out.unknown.extend(claim.and_then(|(claim, _)| Some((file, claim.text, claim.of?))));
                continue;
            }
        };
        // A type that the project had a part in is the project's own affair.
        if names.iter().any(|name| own(name) || browser(name)) {
            continue;
        }
        let known = claims(&file, &code);
        let mut imported = |name: &str| known.iter().any(|claim| claim.class == Class::Symbol && claim.text == name) || installed.has(name, &file, &code);
        if let Some(name) = names.into_iter().find(|name| imported(name)).map(str::to_owned) {
            out.misfits.push(Misfit { file, line, name, why: hit[5].trim_end_matches('.').to_owned(), subagent: None });
        }
    }
    complaints
}

/// Types every browser has. Packages repeat them, and scripts without types
/// use them loosely.
fn browser(name: &str) -> bool {
    name.starts_with("HTML") || name.ends_with("Event") || matches!(name, "Element" | "EventTarget" | "Node" | "Window" | "Document" | "Object" | "Function" | "String" | "Array" | "Promise" | "Error")
}

/// The lines that an agent put into a file, or took out of it.
pub struct Lines<'t>(HashSet<&'t str>);

impl<'t> Lines<'t> {
    pub fn of(text: &'t str) -> Self {
        Self(text.lines().map(str::trim).collect())
    }

    /// Whether this line is one of them, or stands in one.
    pub fn has(&self, line: &str) -> bool {
        let line = line.trim();
        !line.is_empty() && (self.0.contains(line) || self.0.iter().any(|own| holds(own, line)))
    }
}

/// Whether the agent wrote this line, seen from everything it put into the file.
pub fn wrote(added: &str, repo: &Path, file: &str, line: usize) -> bool {
    let code = std::fs::read_to_string(repo.join(file)).unwrap_or_default();
    code.lines().nth(line - 1).is_some_and(|line| Lines::of(added).has(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claim::Claim;
    use crate::origin::Origin;

    #[test]
    fn finds_what_is_called() {
        let code = "app.serve({ port: 1, deep: f(2) }, extra);\nconst s = create<State>(a, b);\n";
        let at = |what: &str| callee(code, code.find(what).unwrap());
        assert_eq!([at("extra"), at("deep"), at("serve"), at("2)"), at("b);")], [Some("serve"), Some("serve"), Some("serve"), Some("f"), Some("create")]);
        assert_eq!(callee("const a = 1;", 6), None);
    }

    #[test]
    fn adding_to_a_type_of_a_package_needs_its_shape() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("node_modules/tiny")).unwrap();
        std::fs::write(root.join("node_modules/tiny/index.d.ts"), "export interface Matchers<T, R> { is(a: T): R }\n").unwrap();
        std::fs::write(root.join("a.ts"), "import 'tiny';\ndeclare module 'tiny' {\n  interface Matchers<T> { mine(): T }\n}\n").unwrap();
        std::fs::write(root.join("b.ts"), "import 'tiny';\ninterface Matchers<T> { a: T }\ninterface Matchers { b: 1 }\n").unwrap();
        let mut answer = Answer::default();
        let said = "a.ts(3,13): error TS2428: All declarations of 'Matchers' must have identical type parameters.\nb.ts(2,11): error TS2428: All declarations of 'Matchers' must have identical type parameters.\n";
        read(said, &root, &root, &|name| name == "Matchers", &mut Installed::new(&root), &mut answer);
        assert_eq!(answer.misfits.iter().map(|misfit| (misfit.file.as_str(), misfit.line, misfit.name.as_str())).collect::<Vec<_>>(), [("a.ts", 3, "Matchers")]);
    }

    #[test]
    fn a_wrapped_type_still_belongs_to_its_package() {
        let of = |said: &str| OF_TYPE.captures(said).map(|hit| named(hit.get(1).unwrap().as_str()).join(" ")).unwrap_or_default();
        assert_eq!(of("'prot' does not exist in type 'Options'."), "Options");
        assert_eq!(of("'prot' does not exist in type 'Options'. Did you mean to write 'port'?"), "Options");
        assert_eq!(of("'prot' does not exist in type 'PartialDeep<Options, { arrays: false; }>'."), "PartialDeep Options");
        assert_eq!(of("'prot' does not exist in type 'Partial<Pick<Options, \"A\" | \"b\">>'"), "Options");
        assert_eq!(of("'prot' does not exist in type '{ port: number; }'."), "");
        assert_eq!(of("'prot' does not exist in type 'typeof Server'."), "Server");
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
        std::fs::write(root.join("a.mjs"), "import { start, strat, stop } from 'tiny';\nstart({ prot: 1 });\nstart(1, 2);\nmine(1, 2);\nopen({ prot: 1 });\nopen({ prot: 1 });\n").unwrap();
        let mut answer = Answer::default();
        let said = "a.mjs(1,10): error TS2724: '\"tiny\"' has no exported member named 'strat'. Did you mean 'start'?\na.mjs(1,17): error TS2305: Module '\"tiny\"' has no exported member 'stop'.\na.mjs(2,9): error TS2353: Object literal may only specify known properties, and 'prot' does not exist in type 'Options'.\na.mjs(3,10): error TS2554: Expected 1 arguments, but got 2.\na.mjs(4,9): error TS2554: Expected 1 arguments, but got 2.\na.mjs(3,7): error TS2345: Argument of type 'number' is not assignable.\na.mjs(5,8): error TS2353: Object literal may only specify known properties, and 'prot' does not exist in type 'Deep<Options, { arrays: false; }>'.\na.mjs(6,8): error TS2353: Object literal may only specify known properties, and 'prot' does not exist in type 'Deep<Options & Mine>'.\n";
        read(said, &root, &root, &|name| name == "mine" || name == "Mine", &mut Installed::new(&root), &mut answer);
        answer.accepted.insert(("a.mjs".into(), "start".into(), "tiny".into()));
        let settled = |name: &str, file: &str, ours: Verdict| {
            let traced = Traced { claim: Claim::of(Class::Symbol, name, "tiny"), file: file.into(), also: Vec::new(), origin: Origin::Heart, ran: false };
            answer.settle(&traced, ours)
        };
        let missing = || Verdict::Missing("not exported by tiny".into());
        assert_eq!(settled("strat", "a.mjs", Verdict::Open), missing());
        assert_eq!(settled("stop", "a.mjs", Verdict::Holds("tiny".into())), missing());
        assert_eq!(settled("start", "a.mjs", missing()), Verdict::Holds("tiny".into()), "it has no complaint about this one");
        assert_eq!(settled("start", "b.mjs", missing()), missing(), "and has not seen that file");
        let closed = || Verdict::Missing("tiny has no entry point tiny/x".into());
        assert_eq!(settled("start", "a.mjs", closed()), closed());
        assert_eq!(answer.misfits.iter().map(|misfit| (misfit.line, misfit.name.as_str())).collect::<Vec<_>>(), [(2, "Options"), (3, "start"), (5, "Options")]);
        assert!(wrote("start(1, 2);", &root, "a.mjs", 3) && !wrote("start(1, 2);", &root, "a.mjs", 2));
    }
}
