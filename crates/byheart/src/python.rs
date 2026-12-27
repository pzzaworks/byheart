//! `byheart look` for a Python package: what the installed version declares, by
//! the paths that code can import. It reads files and runs nothing.

mod builtins;
pub mod calls;
mod docs;
mod marker;
mod older;
pub mod paths;
mod print;
mod read;
mod site;
mod tasks;
mod world;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;

use anyhow::Context;
use regex::Regex;

use crate::answer::{BODY, Block, LINES, Line, MOST, Part, Piece, TAIL, USED_LINES, close, fit, optional, said, wide};
use crate::changed::{Said, Told, Version};
use crate::fetch::{self, Fetched, retold};
use crate::guides::{self, Document};
use crate::parts;
use crate::search;
use crate::show::{Measure, SENTENCE};
use crate::claim::{Language, comes_with_python};
use crate::usage::Usage;
use docs::Doc;
use read::{Def, Item, Node, Role};
pub use older::Kept;
pub use site::plainly;
use site::{Asked, Dist, Env};
use world::{Reach, Spot, Target, World, hidden, mentions};

const ENOUGH: &str = "\n// Read just now from the files of the installed version. This is enough to write the code, so write it. Open the source for one question that is still open, not to confirm this.\n";
/// The lines of an example that is still quickly read.
const EXAMPLE: usize = 40;
/// So many methods of a used type are given with their signatures.
const FEW: usize = 12;
/// More files than this that hold a name are not told apart by reading them.
const FILES: usize = 60;

/// What there is under the name of a package.
pub enum Found {
    Here(Box<Reader>),
    /// The project asks for it, but it is not installed.
    Away(String),
    /// These are the names of the packages that are there.
    No(BTreeSet<String>),
}

/// A package that can be asked about.
pub struct Reader {
    world: World,
    /// The packages that bring it. The first one is meant.
    dists: Vec<usize>,
    /// The modules that it brings, the main one first.
    tops: Vec<String>,
    /// What was asked for behind its name: `rich.console`.
    inside: Vec<String>,
    asked: Vec<Asked>,
    /// The folder that its files are told from.
    base: PathBuf,
    folder: PathBuf,
    /// The modules that the project takes each name from.
    taken: BTreeMap<String, BTreeSet<String>>,
    /// What it declares, for a search by what that does.
    shelf: OnceCell<tasks::Shelf>,
    /// It is not installed, and this is only a copy to be read.
    copy: Option<Fetched>,
}

/// A declaration, and what else is to be said about it.
#[derive(Default)]
struct Shown {
    before: Vec<String>,
    block: Block,
    spot: Option<Spot>,
    /// The types it names, by how much they matter.
    types: Vec<(usize, Spot)>,
    /// Those of other packages.
    foreign: Vec<String>,
    examples: Vec<String>,
    code: Option<String>,
}

struct Hit {
    head: String,
    shown: Vec<Shown>,
    missing: bool,
}

/// How a class is used, by what it is built on.
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Plain,
    /// Its fields are what it is made with.
    Data,
    Typed,
    Tuple,
    Enum,
    Protocol,
}

/// What an environment has under a name.
struct Choice {
    dists: Vec<usize>,
    tops: Vec<String>,
    inside: Vec<String>,
}

fn within(env: &Env, asked: &str) -> Option<Choice> {
    let parts: Vec<&str> = asked.split('.').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() || !asked.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return None;
    }
    let at = |dist: &Dist| env.dists().iter().position(|other| std::ptr::eq(other, dist));
    for end in (1..=parts.len()).rev() {
        let inside: Vec<String> = parts[end..].iter().map(|part| (*part).to_owned()).collect();
        // What only has types stands for the package that it describes.
        if let Some(dist) = env.dist(&parts[..end].join(".")).filter(|dist| dist.tops(env).iter().any(|top| env.has(top.split('.').next().unwrap_or(top)) || env.has_stubs(top.split('.').next().unwrap_or(top)))) {
            return Some(Choice { dists: at(dist).into_iter().collect(), tops: dist.tops(env).to_vec(), inside });
        }
    }
    let first = parts[0];
    // The modules of Python itself are no package.
    let own = env.paths.iter().map(|dir| dir.join(first)).any(|path| site::there(&path)) || env.places(first).len() > env.paths.len() + usize::from(env.library.is_some());
    if !own && !env.has_stubs(first) {
        return None;
    }
    let owners = env.owners(&parts.join("."));
    // `google.cloud.storage` belongs to one of those that share `google`.
    let mut tops: Vec<String> = owners.iter().take(1).flat_map(|dist| dist.tops(env)).filter(|top| top.split('.').next() == Some(first)).cloned().collect();
    let whole = parts.join(".");
    tops.retain(|top| whole == *top || whole.starts_with(&format!("{top}.")));
    if tops.is_empty() {
        tops.push(first.to_owned());
    }
    let deep = tops[0].split('.').count();
    let inside = parts[deep..].iter().map(|part| (*part).to_owned()).collect();
    let shared = tops[0] == first && !tops[0].contains('.');
    let dists = owners.iter().take(if shared { usize::MAX } else { 1 }).filter_map(|dist| at(dist)).collect();
    // Of `attr` and `attrs`, both belong to what was asked for.
    if let Some(owner) = owners.first() {
        let more: Vec<String> = owner.tops(env).iter().filter(|top| !tops.contains(top)).cloned().collect();
        tops.extend(more);
    }
    Some(Choice { dists, tops, inside })
}

/// Looks for a package, as seen from a folder, by the name one installs or the
/// one that code imports. A path such as `rich.console` has the package in front.
pub fn open(folder: &Path, asked: &str) -> Found {
    let mut known = BTreeSet::new();
    let wanted = site::asked(folder);
    let mut any = false;
    for env in site::environments(folder) {
        any = true;
        if let Some(choice) = within(&env, asked) {
            return Found::Here(Box::new(Reader::new(folder, env, choice, wanted)));
        }
        for dist in env.dists() {
            known.insert(dist.title());
            known.extend(dist.tops(&env).iter().filter(|top| !hidden(top)).cloned());
        }
    }
    let name = plainly(asked.split('.').next().unwrap_or(asked));
    if wanted.iter().any(|one| one.name == name || one.name == plainly(asked)) {
        return Found::Away(if any { format!("{asked} is asked for here, but not installed in the environment of this folder") } else { format!("{asked} is asked for here, but there is no environment to read it from: no .venv in or above this folder, and VIRTUAL_ENV is not set") });
    }
    Found::No(known)
}

/// A module that comes with Python, such as `asyncio`.
pub fn itself(folder: &Path, asked: &str) -> anyhow::Result<Option<Box<Reader>>> {
    let known = comes_with_python(asked.split('.').next().unwrap_or(asked));
    let Some(env) = site::itself(folder) else {
        anyhow::ensure!(!known, "{asked} comes with Python, and there is none to read it from: the environment of this folder does not lead to one, and there is no such python3 on the PATH");
        return Ok(None);
    };
    let (major, minor) = env.version;
    let choice = within(&env, asked);
    anyhow::ensure!(choice.is_some() || !known, "{asked} comes with Python, but Python {major}.{minor} has no source of it to read: it is compiled, or not a part of this version or system");
    Ok(choice.map(|choice| Box::new(Reader::new(folder, env, choice, Vec::new()))))
}

/// Whether a project is one of Python, or at least none of another language.
pub fn fits(folder: &Path) -> bool {
    !site::environments(folder).is_empty() || !folder.ancestors().any(|dir| dir.join("package.json").is_file() || dir.join("Cargo.toml").is_file())
}

/// An older version of a package. What is kept has to outlive its reader.
type Older = (Reader, Option<Kept>);

/// A package as the project has it, and an older version of it, which is missing
/// where this machine no longer has one.
pub fn both(folder: &Path, asked: &str, version: &str) -> Option<(Reader, Option<Older>)> {
    let envs = site::environments(folder);
    let first = envs.iter().position(|env| within(env, asked).is_some())?;
    let read = |env: Env| within(&env, asked).map(|choice| Reader::new(folder, env, choice, Vec::new()));
    let name = envs[first].dists().get(*within(&envs[first], asked)?.dists.first()?)?.title();
    let other = envs.iter().position(|env| env.dist(&name).is_some_and(|dist| dist.version == version));
    let kept = if other.is_none() { older::kept(&name, version) } else { None };
    let beside = kept.as_ref().map(|kept| envs[first].beside(&kept.site));
    let mut envs: Vec<Option<Env>> = envs.into_iter().map(Some).collect();
    let older = beside.or_else(|| envs[other.filter(|at| *at != first)?].take()).and_then(read);
    let mut new = read(envs[first].take()?)?;
    let taken = new.usage().taken();
    new.taken.clone_from(&taken);
    Some((new, older.map(|old| (Reader { taken, ..old }, kept))))
}

/// Whose turn it is when others have a package of the same name.
pub enum Turn {
    /// This one, with what to say of the others.
    Ours(Box<Reader>, String),
    Theirs(String),
}

/// Of several with one name, the one that the project asks for itself is meant.
/// The others say whether they are here, and then whether they are asked for.
pub fn choose(folder: &Path, path: &str, npm: Option<bool>, krate: impl Fn() -> Option<bool>) -> anyhow::Result<Turn> {
    let Some(own) = asks(folder, path) else { return Ok(Turn::Theirs(String::new())) };
    let others: Vec<(&str, &str, bool)> = [("an npm package", "npm", npm), ("a crate", "crate", krate())].into_iter().filter_map(|(what, mark, own)| Some((what, mark, own?))).collect();
    let theirs = others.iter().filter(|(.., own)| *own).count();
    if others.is_empty() || own && theirs == 0 {
        let note = others.iter().map(|(what, mark, _)| format!("There is {what} of this name here, too: byheart look {mark}:{path}\n")).collect();
        return Ok(match open(folder, path) {
            Found::Here(reader) => Turn::Ours(reader, note),
            _ => Turn::Theirs(String::new()),
        });
    }
    if !own && theirs == 1 {
        return Ok(Turn::Theirs(format!("There is a Python package of this name here, too: byheart look py:{path}\n")));
    }
    let what: Vec<&str> = others.iter().map(|(what, ..)| *what).collect();
    let how: Vec<String> = others.iter().map(|(_, mark, _)| format!("byheart look {mark}:{path}")).collect();
    anyhow::bail!("{path} is a Python package and {} here. Ask for one of them: byheart look py:{path}, or {}", what.join(" and "), how.join(", or "))
}

/// The names of the packages that are here, when this one is not.
pub fn names(folder: &Path, asked: &str) -> anyhow::Result<BTreeSet<String>> {
    match open(folder, asked) {
        Found::No(known) => Ok(known),
        Found::Away(why) => anyhow::bail!(why),
        Found::Here(_) => Ok(BTreeSet::new()),
    }
}

/// Makes a source package look as if it was installed.
pub use site::settle;

/// A copy of a package that is not installed.
pub fn fetched(dir: &Path, asked: &str, copy: Fetched) -> anyhow::Result<Reader> {
    let env = Env::alone(dir);
    // What a class has from one of Python itself is read there.
    env.library.iter().for_each(|library| crate::fence::also(library));
    let choice = within(&env, asked).with_context(|| format!("{asked} has no modules that can be read: {}", dir.display()))?;
    let reader = Reader::new(&copy.folder, env, choice, Vec::new());
    Ok(Reader { copy: Some(copy), ..reader })
}

/// Whether a package is here, and then whether the project asks for it itself.
pub fn asks(folder: &Path, asked: &str) -> Option<bool> {
    let wanted = site::asked(folder);
    site::environments(folder).iter().find_map(|env| within(env, asked).map(|choice| choice.dists.iter().any(|at| wanted.iter().any(|one| one.name == plainly(&env.dists()[*at].name)))))
}

/// The version of a package that is installed here.
pub fn version(folder: &Path, asked: &str) -> Option<String> {
    site::environments(folder).iter().find_map(|env| within(env, asked).and_then(|choice| Some(env.dists().get(*choice.dists.first()?)?.version.clone())))
}

/// The version of a package in the environment of each of these folders.
pub fn parts(dirs: &[PathBuf], name: &str) -> Vec<parts::Part> {
    dirs.iter().filter_map(|dir| Some((dir.clone(), site::within(dir).find_map(|env| Some(env.dist(name)?.version.clone()))?))).collect()
}

/// The packages that the project of a folder asks for, with their versions.
pub fn versions(folder: &Path) -> BTreeMap<String, String> {
    let wanted = site::asked(folder);
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let envs = site::environments(folder);
    wanted.iter().filter_map(|one| envs.iter().find_map(|env| env.dist(&one.name))).map(|dist| (dist.title(), dist.version.clone())).collect()
}

impl Version for Reader {
    fn number(&self) -> String {
        self.dist().map(|dist| dist.version.clone()).unwrap_or_default()
    }

    fn dir(&self) -> PathBuf {
        self.world.unit(&self.tops[0]).and_then(|unit| unit.dirs.first().cloned()).unwrap_or_else(|| self.base.clone())
    }

    fn told(&mut self, want: &str) -> Told {
        let (first, name) = (want.split('.').next().unwrap_or(want), last(want));
        // It may still be there, but not where this code takes it from.
        if let Some(modules) = self.taken.get(first)
            && !modules.is_empty()
            && modules.iter().all(|module| matches!(paths::end(&self.world, module, first), paths::End::Closed(_)))
        {
            let now = self.search(first).into_iter().find(|spot| self.path(spot).is_some()).map(|spot| self.import(&spot));
            return Told::Gone(now.map_or_else(|| close(&self.world.public(&self.tops[0]), first), |line| vec![line]));
        }
        let hit = self.find(want);
        let within = want.rsplit_once('.').and_then(|(owner, _)| self.quick(owner));
        if hit.missing || !want.contains('.') && hit.shown.iter().filter_map(|one| one.spot.as_ref()).any(|spot| spot.path.len() > 1) {
            // This is said of all that was not read in full.
            if hit.missing && hit.head.contains("may be there") {
                return Told::Unsure;
            }
            return Told::Gone(close(&within.map_or_else(|| self.world.public(&self.tops[0]), |class| self.member_names(&class)), name));
        }
        if hit.head.contains("NOT USABLE YET") {
            return Told::Unsure;
        }
        let outdated = hit.shown.iter().flat_map(|one| &one.before).find_map(|line| line.trim_start_matches("// ").strip_prefix("deprecated").map(|rest| format!("deprecated{rest}")));
        let own: Option<Vec<Vec<Vec<String>>>> = hit.shown.iter().filter_map(|one| one.spot.as_ref()).map(|spot| self.forms(spot)).collect();
        own.map_or(Told::Unsure, |own| Told::Said(Said { own: own.concat(), outdated, ..Said::default() }))
    }
}

/// Some names in a row, not too many.
fn listing(names: &[String]) -> String {
    let more = names.len().saturating_sub(3);
    format!("{}{}", names.iter().take(3).cloned().collect::<Vec<_>>().join(", or "), if more > 0 { format!(", or {more} others") } else { String::new() })
}

fn last(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// Names that no one asks for by themselves.
fn special(name: &str) -> bool {
    name.starts_with('_')
}

impl Reader {
    fn new(folder: &Path, env: Env, choice: Choice, asked: Vec<Asked>) -> Self {
        let world = World::new(env, choice.tops.clone());
        let place = world.unit(&choice.tops[0]).and_then(|unit| unit.sides.first().map(|side| side.file.clone()).or_else(|| unit.compiled.clone()).or_else(|| unit.dirs.first().cloned()));
        // An editable install is told from its own folder.
        let base = world.env.paths.iter().filter(|dir| place.as_ref().is_some_and(|place| place.starts_with(dir))).max_by_key(|dir| dir.components().count()).cloned().or_else(|| place.as_ref().and_then(|place| place.parent()?.parent().map(Path::to_path_buf))).unwrap_or_else(|| world.env.sites[0].clone());
        Self { world, dists: choice.dists, tops: choice.tops, inside: choice.inside, asked, base, folder: folder.to_path_buf(), taken: BTreeMap::new(), shelf: OnceCell::new(), copy: None }
    }

    pub fn usage(&self) -> Usage {
        Usage::of(&self.folder, Language::Python, &self.tops[0])
    }

    fn dist(&self) -> Option<&Dist> {
        self.dists.first().map(|at| &self.world.env.dists()[*at])
    }

    fn name(&self) -> String {
        self.dist().map_or_else(|| self.tops[0].clone(), |dist| dist.title())
    }

    /// What to say of other versions that other parts of the repository have.
    pub fn parts(&self, folder: &Path, asked: &str) -> String {
        self.dist().map(|dist| parts::note(folder, Language::Python, &dist.name, &dist.version, asked)).unwrap_or_default()
    }

    /// The command. What it finds goes to standard output.
    pub fn look(self, wanted: &[String], note: &str) -> ExitCode {
        let mut names = search::asked(wanted, plain);
        let mut module = None;
        if !self.inside.is_empty() {
            let inside = self.inside.join(".");
            module = Some(format!("{}.{inside}", self.tops[0])).filter(|path| self.world.unit(path).is_some());
            // `rich.console.Console` is a name, and before other names a place.
            if module.is_none() && names.is_empty() {
                names.push(inside);
            } else if !names.is_empty() {
                names.iter_mut().for_each(|name| if !self.rooted(name) && !search::worded(name) { *name = format!("{inside}.{name}") });
            }
        }
        let head = self.head() + note;
        let (text, found) = if names.is_empty() { (self.overview(&head, module), true) } else { self.answer(&head, &names) };
        print!("{}", retold(text, self.copy.as_ref(), &self.tops[0]));
        // Nothing comes after this, and to take it all apart takes time.
        std::mem::forget(self);
        if found { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    /// Whether a name begins with a module of the package: `httpx.Client`.
    fn rooted(&self, name: &str) -> bool {
        self.tops.iter().any(|top| name == top || name.starts_with(&format!("{top}.")))
    }

    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.base).unwrap_or(path).display().to_string()
    }

    fn head(&self) -> String {
        let env = &self.world.env;
        let mut about: Vec<String> = Vec::new();
        let first = self.tops[0].split('.').next().unwrap_or_default();
        let stubs: Vec<String> = env.dists().iter().filter(|dist| dist.stubs() && dist.tops(env).iter().any(|top| top == first) && self.dist().is_none_or(|own| own.name != dist.name)).map(|dist| format!("types: {} {}", dist.title(), dist.version)).collect();
        about.extend(stubs);
        let guides: Vec<String> = self.guides().iter().map(|path| self.shown(path)).collect();
        if !guides.is_empty() {
            about.push(format!("guides: {}", guides.join(", ")));
        }
        let about = if about.is_empty() { String::new() } else { format!("  ({})", about.join("; ")) };
        let version = self.dist().map(|dist| dist.version.clone()).filter(|version| !version.is_empty()).unwrap_or_else(|| if env.is_python() { format!("of Python {}.{}", env.version.0, env.version.1) } else { "without a version".into() });
        let mut out = format!("{} {version}{about}\n", self.name());
        out.extend(self.copy.as_ref().map(|copy| copy.note.as_str()));
        out.push_str(&format!("Files are seen from {}\n", self.base.display()));
        if plainly(&self.name()) != plainly(&self.tops[0]) || self.name().to_lowercase() != self.tops[0].to_lowercase() && self.name().replace(['-', '.'], "_").to_lowercase() != self.tops[0].to_lowercase() {
            out.push_str(&format!("In code it is called `{}`\n", self.tops[0]));
        }
        if self.world.unit(&self.tops[0]).is_some_and(|unit| self.world.bare(&unit)) {
            out.push_str(&format!("`{first}` itself is not installed, only its stubs are\n"));
        }
        if self.dists.len() > 1 {
            let more: Vec<String> = self.dists[1..].iter().map(|at| &env.dists()[*at]).filter(|dist| !dist.stubs()).map(|dist| format!("{} {}", dist.title(), dist.version)).collect();
            if !more.is_empty() {
                out.push_str(&format!("Other packages bring a part of `{first}`, too: {}\n", wide(&more.join(", "), 300)));
            }
        }
        if let Some(status) = self.status() {
            out.push_str(&format!("{status}\n"));
        }
        out
    }

    /// Says so when the project does not ask for it itself.
    fn status(&self) -> Option<String> {
        let dist = self.dist().filter(|_| !self.asked.is_empty())?;
        let name = plainly(&dist.name);
        if dist.source().is_some_and(|source| self.folder.starts_with(source)) || dist.stubs() {
            return None;
        }
        let own: Vec<&Asked> = self.asked.iter().filter(|one| one.name == name).collect();
        if own.is_empty() {
            return Some(format!("The project does not ask for it, it only comes along with another package. To use it: {}", self.adds(&dist.title())));
        }
        let groups: Vec<&str> = own.iter().filter_map(|one| one.group.as_deref()).collect();
        (groups.len() == own.len()).then(|| format!("It is only asked for in {}", groups.join(", ")))
    }

    /// The command that adds a package to this project.
    fn adds(&self, what: &str) -> String {
        let has = |file: &str| self.folder.ancestors().take(6).any(|dir| dir.join(file).is_file());
        let what = if what.contains('[') { format!("\"{what}\"") } else { what.to_owned() };
        // An environment that uv made has no pip in it.
        let uv = self.world.env.sites[0].ancestors().take(5).find_map(|dir| crate::fence::text(dir.join("pyvenv.cfg")).ok()).is_some_and(|text| text.lines().any(|line| line.starts_with("uv =")));
        if has("uv.lock") || uv && has("pyproject.toml") && !has("poetry.lock") {
            format!("uv add {what}")
        } else if has("poetry.lock") {
            format!("poetry add {what}")
        } else if uv {
            format!("uv pip install {what}")
        } else {
            format!("pip install {what}")
        }
    }

    /// The files that explain the package, for those who read them all.
    fn guides(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for unit in self.tops.iter().filter(|top| !hidden(top)).filter_map(|top| self.world.unit(top)) {
            for dir in &unit.dirs {
                out.extend(["AGENTS.md", ".agents/skills", "docs"].iter().map(|place| dir.join(place)).filter(|path| path.exists()));
            }
        }
        out.extend(self.dist().map(Dist::about).filter(|path| path.is_file()));
        out
    }

    /// Walks from a module along a path, as far as that goes.
    fn walk(&self, from: Reach, parts: &[&str]) -> (Reach, usize) {
        let mut at = from;
        for (depth, part) in parts.iter().enumerate() {
            match self.world.step(&at, part) {
                Some(next) => at = next,
                None => return (at, depth),
            }
        }
        (at, parts.len())
    }

    fn module(name: &str) -> Reach {
        Reach { target: Target::Module(name.to_owned()), typing: false, off: None }
    }

    /// What a name may mean, the best first, each with how far it was followed.
    fn find(&self, want: &str) -> Hit {
        let parts: Vec<&str> = want.split('.').collect();
        let mut best: Option<(Reach, usize)> = None;
        // A whole path, and then the same inside of each module that it brings.
        let whole = self.tops.iter().filter(|top| self.rooted(want) && (want == top.as_str() || want.starts_with(&format!("{top}.")))).max_by_key(|top| top.len());
        if let Some(top) = whole {
            let rest = &parts[top.split('.').count()..];
            let (found, deep) = self.walk(Self::module(top), rest);
            if deep == rest.len() {
                return self.hit(want, &found);
            }
            best = Some((found, deep)).filter(|(_, deep)| *deep > 0);
            if best.is_none() && rest.len() == 1 {
                return self.elsewhere(want, rest);
            }
        }
        let rest: &[&str] = whole.map_or(&parts, |top| &parts[top.split('.').count()..]);
        for top in &self.tops {
            let (found, deep) = self.walk(Self::module(top), rest);
            // A private twin says nothing that the public one does not.
            if deep == rest.len() && !(hidden(top) && self.tops.iter().any(|top| !hidden(top)) && matches!(&found.target, Target::Item(spot) if self.path(spot).is_none())) {
                return self.hit(want, &found);
            }
            if deep > best.as_ref().map_or(0, |(_, deep)| *deep) {
                best = Some((found, deep));
            }
        }
        // A module and what is in it may have the same name: `isoparser.isoparser`.
        for (top, rest) in self.tops.iter().map(|top| (top, if self.rooted(want) { parts.get(top.split('.').count()..).unwrap_or_default() } else { rest })) {
            for deep in (1..rest.len()).rev() {
                let module = format!("{top}.{}", rest[..deep].join("."));
                if self.world.unit(&module).is_none() {
                    continue;
                }
                let (found, more) = self.walk(Self::module(&module), &rest[deep..]);
                if deep + more == rest.len() {
                    return self.hit(want, &found);
                }
            }
        }
        // It stands somewhere below, under this name or as the member of one.
        let found = self.search(rest[0]);
        let mut other: Vec<(Reach, usize)> = found.iter().map(|spot| self.walk(Reach { target: Target::Item(spot.clone()), typing: false, off: None }, &rest[1..])).collect();
        other.extend(self.modules(rest[0]).iter().map(|module| self.walk(Self::module(module), &rest[1..])));
        if let Some((found, _)) = other.iter().find(|(_, deep)| *deep == rest.len() - 1) {
            let mut hit = self.hit(want, found);
            // A lazy package says what became of a name that it had once.
            if self.world.unit(&self.tops[0]).is_some_and(|unit| unit.sides.iter().any(|side| side.getter.is_some()))
                && let Some(told) = self.spots(rest[0])
            {
                hit.shown.push(told);
            }
            return hit;
        }
        best = best.or_else(|| other.into_iter().max_by_key(|(_, deep)| *deep).map(|(found, deep)| (found, deep + 1)));
        // `np.array` is how everyone writes `numpy.array`.
        if best.is_none() && rest.len() > 1 && rest[0].len() <= 3 && whole.is_none() {
            return self.find(&rest[1..].join("."));
        }
        // `if TYPE_CHECKING: A = B, else: class A`: what runs may have more.
        if let Some((Reach { target: Target::Item(spot), .. }, deep)) = &best
            && let Some(name) = deep.checked_sub(1).and_then(|at| rest.get(at))
        {
            let modules = self.tops.iter().map(|top| [&[top.as_str()], &rest[..*deep - 1]].concat().join(".")).chain([spot.unit.name.clone()]).chain(self.taken(name));
            for class in modules.flat_map(|module| self.world.branches(&module, name)).filter(|class| class != spot) {
                let (found, more) = self.walk(Reach { target: Target::Item(class), typing: false, off: None }, &rest[*deep..]);
                if deep + more == rest.len() {
                    return self.hit(want, &found);
                }
            }
        }
        match best {
            Some((found, deep)) => self.lacks(want, &found, &rest[deep..]),
            None => self.elsewhere(want, rest),
        }
    }

    /// The modules of the package with this name.
    fn modules(&self, name: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for source in self.world.sources().iter().filter(|source| last(&source.unit) == name) {
            if !out.contains(&source.unit) {
                out.push(source.unit.clone());
            }
        }
        out.sort_by_key(|unit| (hidden(unit), tests(unit), unit.matches('.').count(), unit.len()));
        out
    }

    /// What is declared somewhere in the package under a name.
    fn search(&self, name: &str) -> Vec<Spot> {
        static NAMED: &str = r"(?m)^[ \t]*(?:(?:async[ \t]+)?def|class|type)[ \t]+{}\b|^[ \t]*{}[ \t]*(?::|=)|\bimport\b[^\n]*\b{}\b|^[ \t]*(?:\w+[ \t]+as[ \t]+)?{}[ \t]*,?[ \t]*$|\bas[ \t]+{}\b";
        let Ok(pattern) = Regex::new(&NAMED.replace("{}", &regex::escape(name))) else { return Vec::new() };
        let mut files: Vec<&world::Source> = self.world.sources().iter().filter(|source| source.text.contains(name) && pattern.is_match(&source.text)).collect();
        files.sort_by_key(|source| (hidden(&source.unit), tests(&source.unit), source.unit.matches('.').count(), source.unit.len()));
        let mut out: Vec<Spot> = Vec::new();
        for source in files.into_iter().take(FILES) {
            if let Some(Reach { target: Target::Item(spot), .. }) = self.world.reach(&source.unit, name)
                && self.ours(&spot)
                && !out.iter().any(|known| self.same(known, &spot))
            {
                out.push(spot);
            }
        }
        out.sort_by_cached_key(|spot| self.path(spot).map_or((1, 0, tests(&spot.unit.name)), |path| (0, path.matches('.').count(), tests(&path))));
        out
    }

    /// Whether something is of this package, or handed on by it.
    fn ours(&self, spot: &Spot) -> bool {
        !spot.unit.native
    }

    fn same(&self, one: &Spot, other: &Spot) -> bool {
        one == other || one.item().name == other.item().name && (self.world.twin(one).is_some_and(|twin| twin == *other) || self.world.twin(other).is_some_and(|twin| twin == *one))
    }

    /// The shortest module that hands something on to others.
    fn path(&self, spot: &Spot) -> Option<String> {
        let top = Spot { path: spot.path[..1].to_vec(), ..spot.clone() };
        let name = top.item().name.clone();
        let inner = spot.called();
        let inner = inner.strip_prefix(&name).unwrap_or_default();
        self.place(&top, &name).map(|(module, name)| format!("{module}.{name}{inner}"))
    }

    fn place(&self, spot: &Spot, name: &str) -> Option<(String, String)> {
        let gives = |module: &str, called: &str, strict: bool| {
            // Where there is a list of what is meant for others, it counts.
            if strict && self.world.listed(module).is_some_and(|(names, open)| !open && !names.contains(called)) || called.starts_with('_') {
                return false;
            }
            self.world.reach(module, called).is_some_and(|reach| matches!(&reach.target, Target::Item(found) if self.same(found, spot)))
        };
        let mut near: Vec<String> = self.tops.iter().filter(|top| !hidden(top)).cloned().collect();
        let unit = &spot.unit.name;
        near.extend(unit.match_indices('.').map(|(at, _)| unit[..at].to_owned()).chain([unit.clone()]).filter(|module| !hidden(module) && !self.tops.contains(module)));
        let own = |module: &String| self.tops.iter().any(|top| module == top || module.starts_with(&format!("{top}.")));
        let first = |strict: bool, near: &[String]| near.iter().find(|module| gives(module, name, strict)).cloned();
        if let Some(module) = first(true, &near) {
            return Some((module, name.to_owned()));
        }
        // Another module of the package may import it, for others to use.
        let taken: Vec<String> = {
            let mut out: Vec<String> = Vec::new();
            for source in self.world.sources().iter().filter(|source| !hidden(&source.unit) && !tests(&source.unit) && !near.contains(&source.unit) && source.path.file_stem().is_some_and(|stem| stem == "__init__") && mentions(&source.text, name)) {
                if !out.contains(&source.unit) {
                    out.push(source.unit.clone());
                }
            }
            out.sort_by_key(|unit| (unit.matches('.').count(), unit.len()));
            out
        };
        if let Some(module) = first(true, &taken) {
            return Some((module, name.to_owned()));
        }
        // `from ._x import inner as outer`
        for module in near.iter().filter(|module| own(module)) {
            let Some(unit) = self.world.unit(module) else { continue };
            for item in unit.sides.iter().flat_map(|side| &side.scope.items) {
                let renamed = match &item.node {
                    Node::Import { name: Some(from), .. } => from == name && item.name != name && item.name != "*",
                    Node::Alias(from) => last(from) == name && item.name != name,
                    _ => false,
                };
                if renamed && gives(module, &item.name, true) {
                    return Some((module.clone(), item.name.clone()));
                }
            }
        }
        first(false, &near).map(|module| (module, name.to_owned()))
    }

    /// The import line for something, and the name behind it.
    fn import(&self, spot: &Spot) -> String {
        match self.path(spot) {
            Some(path) => {
                let deep = spot.path.len();
                let parts: Vec<&str> = path.split('.').collect();
                let at = parts.len() - deep;
                format!("from {} import {}", parts[..at].join("."), parts[at])
            }
            None => {
                let (module, called) = (&spot.unit.name, spot.called());
                let name = called.split('.').next().unwrap_or_default();
                let private = if hidden(module) || name.starts_with('_') { ": private, so not meant to be used" } else { "" };
                format!("from {module} import {name}{private}")
            }
        }
    }

    /// The path that someone asked for, when it is one that works.
    fn hit(&self, want: &str, found: &Reach) -> Hit {
        match &found.target {
            Target::Module(module) => Hit { head: format!("## {want}  import {module}"), shown: vec![self.package(module)], missing: false },
            Target::Outside(path) => {
                let first = path.split('.').next().unwrap_or(path);
                let mut before = vec![];
                let head = if self.world.unit(first).is_some() {
                    before.push(format!("// declared in `{}`, which has no source or stub to read", path.rsplit_once('.').map_or(path.as_str(), |(module, _)| module)));
                    format!("## {want}  from {} import {}", self.tops[0], last(want))
                } else {
                    before.push(format!("// it comes from `{path}`, and `{first}` is not installed{}", self.extra(first).map(|cure| format!(". {cure}")).unwrap_or_default()));
                    format!("## {want}: NOT USABLE YET")
                };
                Hit { head, shown: vec![Shown { before, ..Shown::default() }], missing: false }
            }
            Target::Item(spot) => {
                // `kind = OrderedDict` in a class is reached through that class.
                if spot.path.len() == 1
                    && let Some(owner) = want.rsplit_once('.').and_then(|(before, _)| self.quick(before)).filter(|owner| self.ours(owner) && self.world.member(owner, last(want)).is_some_and(|found| found == *spot))
                {
                    let mut shown = self.declare(spot, false);
                    shown.before.push(format!("// it is `{}.{}`", spot.unit.name, spot.called()));
                    return Hit { head: format!("## {want}  {}", self.import(&owner)), shown: vec![shown], missing: false };
                }
                if spot.path.len() == 1 && !self.ours(spot) {
                    let name = last(want);
                    let asked = want.rsplit_once('.').and_then(|(before, _)| self.modules(last(before)).into_iter().find(|module| module.ends_with(before)));
                    let modules: Vec<String> = asked.into_iter().chain(self.taken(name)).collect();
                    if let Some(hit) = self.borrowed(want, &modules, name) {
                        return hit;
                    }
                }
                let owner = spot.owner().filter(|_| spot.path.len() > 1);
                let mut head = if let Some(owner) = &owner {
                    // Of `AsyncClient.build_request`, the class that was asked for counts.
                    match self.begins(want, spot) {
                        Some(line) => format!("## {want}  {line}"),
                        None => {
                            let asked = want.rsplit_once('.').and_then(|(before, _)| self.quick(before)).filter(|asked| self.ours(asked) && self.world.member(asked, last(want)).is_some_and(|found| found == *spot));
                            format!("## {want}  {}", self.import(asked.as_ref().unwrap_or(owner)))
                        }
                    }
                } else {
                    // A longer path that was asked for and works stays, unless a shorter one is meant for others.
                    let line = self.import(spot);
                    let called = line.rsplit(' ').next().unwrap_or_default();
                    let renamed = !line.contains(": private") && called != last(want) && spot.path.len() == 1 && self.rooted(want) && want.matches('.').count() == 1;
                    if renamed { format!("## {want}  from {} import {}", self.tops[0], last(want)) } else { format!("## {want}  {line}") }
                };
                if found.typing {
                    head.push_str(", only below `if TYPE_CHECKING:`, since it is not there when the code runs");
                }
                let mut shown = self.declare(spot, false);
                if let Some(off) = &found.off {
                    shown.before.insert(1.min(shown.before.len()), format!("// NOT here: only if {off}"));
                }
                if let Some(owner) = &owner {
                    let asked = want.rsplit_once('.').and_then(|(before, _)| self.quick(before));
                    if asked.is_some_and(|asked| !self.same(&asked, owner)) {
                        let at = 1.min(shown.before.len());
                        shown.before.insert(at, format!("// it has this from {}", owner.called()));
                    }
                }
                let others = self.others(want, spot);
                if !others.is_empty() {
                    shown.before.insert(0, wide(&format!("// other things of this name: {}", others.join(", ")), 300));
                }
                Hit { head, shown: vec![shown], missing: false }
            }
        }
    }

    /// The import of the first part of a path, when the package itself has it.
    fn begins(&self, want: &str, spot: &Spot) -> Option<String> {
        let top = self.tops.iter().filter(|top| !hidden(top)).find(|top| self.rooted(want) && want.starts_with(&format!("{top}."))).or_else(|| self.tops.first())?;
        let rest: Vec<&str> = want.strip_prefix(&format!("{top}.")).unwrap_or(want).split('.').collect();
        let first = rest[0];
        // Another one of this name may be the one that was found.
        if !matches!(self.walk(Self::module(top), &rest), (Reach { target: Target::Item(found), .. }, deep) if deep == rest.len() && found == *spot) {
            return None;
        }
        let found = self.world.reach(top, first)?;
        matches!(&found.target, Target::Item(_)).then(|| format!("from {top} import {first}"))
    }

    /// What a warning says, also when that has a name.
    fn message(&self, at: &Spot, said: &str) -> String {
        if said.is_empty() || !said.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            return said.trim_end_matches('.').to_owned();
        }
        let known = self.world.named(at, said).and_then(|spot| if let Node::Value(value) = &spot.item().node { value.text.clone() } else { None });
        known.map_or_else(String::new, |text| text.trim_matches(['(', ')', '"', '\'']).trim_end_matches('.').to_owned())
    }

    /// The class that a path leads to, or that of its value.
    fn quick(&self, path: &str) -> Option<Spot> {
        let parts: Vec<&str> = path.split('.').collect();
        let from = |top: &String| {
            let rest = if self.rooted(path) { parts.get(top.split('.').count()..)? } else { &parts[..] };
            let (found, deep) = self.walk(Self::module(top), rest);
            if deep < rest.len() { return None }
            if let Target::Item(spot) = found.target { self.world.held(&spot) } else { None }
        };
        self.tops.iter().find_map(from).or_else(|| self.search(parts[0]).into_iter().find_map(|spot| {
            let (found, deep) = self.walk(Reach { target: Target::Item(spot), typing: false, off: None }, &parts[1..]);
            if let (Target::Item(spot), true) = (found.target, deep == parts.len() - 1) { self.world.held(&spot) } else { None }
        }))
    }

    /// Other public things that are called the same.
    fn others(&self, want: &str, spot: &Spot) -> Vec<String> {
        if want.contains('.') || spot.path.len() > 1 {
            return Vec::new();
        }
        let mut out: Vec<String> = self.search(want).iter().filter(|other| !self.same(other, spot) && !matches!(other.item().node, Node::Value(_))).filter_map(|other| self.path(other)).filter(|path| !tests(path)).collect();
        out.dedup();
        out.truncate(6);
        out
    }

    /// A path went some way and then no further.
    fn lacks(&self, want: &str, found: &Reach, rest: &[&str]) -> Hit {
        let name = rest[0];
        match &found.target {
            Target::Item(spot) => {
                let Some(class) = self.world.held(spot) else {
                    let called = spot.called();
                    let what = match &spot.item().node {
                        Node::Function(_) => format!("{called} is a function, and what it gives has no type that is read here"),
                        _ => format!("{called} is a value whose type is not told"),
                    };
                    let mut shown = self.declare(spot, false);
                    shown.before.push(format!("// {}", self.import(spot)));
                    return Hit { head: format!("## {want}: not seen, but it may be there: {what}. This is {called}"), shown: vec![shown], missing: true };
                };
                self.memberless(want, &class, name)
            }
            Target::Module(module) => self.nameless(want, module, name),
            Target::Outside(_) => self.hit(want, found),
        }
    }

    /// The public members of a class, with those that it has from its bases.
    fn member_names(&self, class: &Spot) -> BTreeSet<String> {
        let line = self.world.line(class);
        let mut out = BTreeSet::new();
        for owner in line.owners.iter().filter(|owner| !owner.unit.native || line.owners.len() < 3 || owner.unit.name.starts_with("concurrent")) {
            for spot in std::iter::once(owner.clone()).chain(self.world.twin(owner)) {
                if let Some(own) = spot.class() {
                    out.extend(own.scope.items.iter().chain(&own.sets).map(|item| item.name.clone()).filter(|name| !special(name)));
                }
            }
            if let Node::Value(value) = &owner.item().node {
                out.extend(value.fields.iter().map(|field| field.name.clone()));
            }
        }
        out.extend(line.builtins.iter().filter_map(|base| builtins::members(base)).flatten().map(str::to_owned));
        out
    }

    /// A class that does not have what was asked for.
    fn memberless(&self, want: &str, class: &Spot, name: &str) -> Hit {
        let line = self.world.line(class);
        let from = self.import(class);
        let called = class.called();
        let given = line.builtins.iter().find(|base| builtins::members(base).is_some_and(|names| names.contains(&name)));
        if let Some(base) = given {
            return Hit { head: format!("## {want}: it has this from `{base}`, a part of Python. The class: {from}"), shown: Vec::new(), missing: false };
        }
        if builtins::object(name) {
            return Hit { head: format!("## {want}: {called} does not declare it itself, so it is that of every object. The class: {from}"), shown: Vec::new(), missing: false };
        }
        let names = self.member_names(class);
        let near = close(&names, name);
        let same = near.first().filter(|near| near.to_lowercase() == name.to_lowercase() || near.replace('_', "") == name.replace('_', "")).cloned();
        let show = |name: &str| self.world.member(class, name).map(|spot| self.declare(&spot, false)).into_iter().collect::<Vec<_>>();
        if let Some(name) = same {
            return Hit { head: format!("## {want}: it is `{name}`, {from}"), shown: show(&name), missing: false };
        }
        // What was not read in full cannot be denied.
        let gaps = self.world.class_gaps(class, name);
        let what = if gaps.is_empty() { "no such member".to_owned() } else { format!("not seen in {called}, but it may be there: {} can add it. Search for it in the source before you decide", listing(&gaps)) };
        let all = if names.is_empty() { String::new() } else { format!(". There are: {}", names.iter().take(120).cloned().collect::<Vec<_>>().join(", ")) };
        let first = near.first().map(|name| show(name)).unwrap_or_default();
        let head = if near.is_empty() { format!("## {want}: {what}{all}") } else { format!("## {want}: {what}. Close: {}. This is {}", near.join(", "), near[0]) };
        Hit { head, shown: first, missing: true }
    }

    /// A module that does not have what was asked for.
    fn nameless(&self, want: &str, module: &str, name: &str) -> Hit {
        let gaps = self.world.gaps(module, name);
        let mut shown = Vec::new();
        // It may be in another module of the package.
        let found = self.search(name);
        let public: Vec<&Spot> = found.iter().filter(|spot| self.path(spot).is_some()).collect();
        if let Some(spot) = public.first() {
            let mut one = self.declare(spot, false);
            one.before.push(format!("// not in `{module}`"));
            return Hit { head: format!("## {want}: not there, but {}", self.import(spot)), shown: vec![one], missing: false };
        }
        if let Some(hit) = self.listed(want, &[module.to_owned()], name) {
            return hit;
        }
        let known: BTreeSet<String> = self.world.public(module);
        let near = close(&known, name);
        let what = if gaps.is_empty() { format!("not in {module}") } else { format!("not seen in {module}, but it may be there: {} can make it. Search for it in the source before you decide", listing(&gaps)) };
        if let Some(spot) = found.first() {
            shown.push(self.declare(spot, false));
        }
        shown.extend(self.spots(name));
        let near = if near.is_empty() { String::new() } else { format!(". Close: {}", near.join(", ")) };
        Hit { head: format!("## {want}: {what}{near}"), shown, missing: true }
    }

    /// The modules that have a name in them, those for others first.
    fn taken(&self, name: &str) -> Vec<String> {
        let mut out: Vec<String> = self.tops.iter().chain(self.world.sources().iter().filter(|source| !tests(&source.unit) && mentions(&source.text, name)).map(|source| &source.unit)).cloned().collect();
        out.sort_by_key(|unit| (hidden(unit), unit.matches('.').count(), unit.len()));
        out
    }

    /// What code can import from here, though it comes from somewhere else.
    fn borrowed(&self, want: &str, modules: &[String], name: &str) -> Option<Hit> {
        let (module, path, spot) = modules.iter().find_map(|module| match self.world.reach(module, name)?.target {
            Target::Outside(path) => Some((module, path, None)),
            Target::Item(spot) if !self.ours(&spot) => Some((module, format!("{}.{}", spot.unit.name, spot.called()), Some(spot))),
            _ => None,
        })?;
        let mut shown = spot.map(|spot| self.declare(&spot, false)).unwrap_or_default();
        shown.before.push(format!("// `{module}` has it from `{path}`, which is not a part of {}", self.name()));
        Some(Hit { head: format!("## {want}  from {module} import {name}"), shown: vec![shown], missing: false })
    }

    /// A name that a module lists for others, but makes only when it runs.
    fn listed(&self, want: &str, modules: &[String], name: &str) -> Option<Hit> {
        let module = modules.iter().find(|module| self.world.listed(module).is_some_and(|(names, _)| names.contains(name)))?;
        let mut shown = Shown { before: vec![format!("// `{module}` lists it in `__all__`, but makes it only when it runs, so there is no declaration to show")], ..Shown::default() };
        shown.before.extend(self.spots(name).map(|spots| spots.before).unwrap_or_default());
        Some(Hit { head: format!("## {want}  from {module} import {name}"), shown: vec![shown], missing: false })
    }

    /// The lines of the package that have a name in a text or a table. That is
    /// where a lazy module says what became of it.
    fn spots(&self, name: &str) -> Option<Shown> {
        let pattern = Regex::new(&format!(r#"["'](?:[\w.]+:)?{}["']"#, regex::escape(name))).ok()?;
        let mut before: Vec<String> = Vec::new();
        for source in self.world.sources().iter().filter(|source| !tests(&source.unit) && source.text.contains(name)) {
            for hit in pattern.find_iter(&source.text) {
                let line = source.text[..hit.start()].matches('\n').count() + 1;
                let start = source.text[..hit.start()].rfind('\n').map_or(0, |at| at + 1);
                let text: Vec<&str> = source.text[start..].lines().take(3).map(str::trim).filter(|line| !line.is_empty()).collect();
                if before.len() < 4 {
                    before.push(wide(&format!("{}:{line}  {}", self.shown(&source.path), text.join(" ")), 300));
                }
            }
        }
        if before.is_empty() {
            return None;
        }
        before.insert(0, "// where the package names it:".into());
        Some(Shown { before, ..Shown::default() })
    }

    /// Classes that have a member of this name.
    fn holders(&self, name: &str) -> Vec<Shown> {
        let Ok(pattern) = Regex::new(&format!(r"(?m)^[ \t]+(?:async[ \t]+)?(?:def[ \t]+{0}\b|{0}[ \t]*(?::|=[^=]))|\bself\.{0}[ \t]*[:=][^=]", regex::escape(name))) else { return Vec::new() };
        let mut spots: Vec<(Spot, String)> = Vec::new();
        let mut files: Vec<&world::Source> = self.world.sources().iter().filter(|source| !tests(&source.unit) && source.text.contains(name) && pattern.is_match(&source.text)).collect();
        files.sort_by_key(|source| (hidden(&source.unit), source.unit.len()));
        for source in files.into_iter().take(FILES) {
            let Some(unit) = self.world.unit(&source.unit) else { continue };
            for (side, module) in unit.sides.iter().enumerate() {
                for (at, item) in module.scope.items.iter().enumerate() {
                    let Node::Class(class) = &item.node else { continue };
                    if class.scope.items.iter().chain(&class.sets).any(|item| item.name == name) {
                        let spot = Spot { unit: unit.clone(), side, path: vec![at] };
                        if let Some(path) = self.path(&spot).filter(|path| !spots.iter().any(|(_, known)| known == path)) {
                            spots.push((spot, path));
                        }
                    }
                }
            }
        }
        spots.sort_by_key(|(_, path)| (path.matches('.').count(), path.len()));
        spots.iter().take(4).filter_map(|(class, _)| {
            let mut shown = self.declare(&self.world.member(class, name)?, false);
            let at = 1.min(shown.before.len());
            shown.before.insert(at, format!("// of {}: {}", class.called(), self.import(class)));
            Some(shown)
        }).collect()
    }

    /// A name that no module has at the place where it was looked for.
    fn elsewhere(&self, want: &str, rest: &[&str]) -> Hit {
        let name = rest[0];
        let package = self.name();
        if rest.len() == 1 && !self.rooted(want) {
            let held = self.holders(name);
            if !held.is_empty() {
                return Hit { head: format!("## {want}: nothing of {package} by itself, but a member of"), shown: held, missing: false };
            }
        }
        let extra = self.dist().and_then(|dist| dist.facts().extras.iter().find(|extra| plainly(extra) == plainly(name)).cloned());
        if let Some(extra) = extra.filter(|_| rest.len() == 1) {
            let off = self.dist().map(|dist| dist.off(&self.world.env)).unwrap_or_default().into_iter().find(|(name, _)| *name == extra);
            let how = off.map_or_else(|| "what it needs is installed".to_owned(), |(_, missing)| format!("off here, since {} is not installed. Turn it on with: {}", missing.join(", "), self.adds(&format!("{package}[{extra}]"))));
            return Hit { head: format!("## {want}: an extra, {how}"), shown: Vec::new(), missing: false };
        }
        let taken = self.taken(name);
        if rest.len() == 1 {
            if let Some(hit) = self.listed(want, &taken, name) {
                return hit;
            }
            if let Some(hit) = self.borrowed(want, &taken, name) {
                return hit;
            }
        }
        // Every module counts here, since it may be in any of them.
        let mut gaps = Vec::new();
        for unit in self.risky(name) {
            for gap in self.world.gaps(&unit, name) {
                if !gaps.contains(&gap) {
                    gaps.push(gap);
                }
            }
        }
        for path in self.world.compiled_with(name) {
            gaps.push(format!("the compiled `{}`", self.shown(&path)));
        }
        let mut names: BTreeSet<String> = self.tops.iter().filter(|top| !hidden(top)).flat_map(|top| self.world.public(top)).collect();
        let near = close(&names, name);
        let near = if near.is_empty() {
            static DECLARED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(?:class|def|async def)[ \t]+(\w+)").expect("a valid pattern"));
            names = self.world.sources().iter().filter(|source| !hidden(&source.unit) && !tests(&source.unit)).flat_map(|source| DECLARED.captures_iter(&source.text).map(|hit| hit[1].to_owned()).filter(|name| !special(name)).collect::<Vec<_>>()).collect();
            close(&names, name)
        } else { near };
        let near: Vec<String> = near.iter().map(|name| self.quick(name).and_then(|spot| self.path(&spot)).unwrap_or_else(|| name.clone())).collect();
        let near = if near.is_empty() { String::new() } else { format!(". Close: {}", near.join(", ")) };
        let shown: Vec<Shown> = self.spots(name).into_iter().collect();
        let what = if gaps.is_empty() { format!("not in {package}") } else { format!("not seen in {package}, but it may be there: {} can make it. Search for it in the source before you decide", listing(&gaps)) };
        Hit { head: format!("## {want}: {what}{near}"), shown, missing: true }
    }

    /// The modules that may have names which do not stand in them.
    fn risky(&self, name: &str) -> Vec<String> {
        const WORDS: [&str; 6] = ["__getattr__", "globals()", "locals()", "vars()", "sys.modules[", "exec("];
        let mut out: Vec<String> = self.tops.clone();
        for source in self.world.sources().iter().filter(|source| !tests(&source.unit)) {
            // Of a `__getattr__` in a class, only that class has something.
            let makes = WORDS.iter().any(|word| source.text.contains(word) && (*word != "__getattr__" || source.text.starts_with("def __getattr__") || source.text.contains("\ndef __getattr__") || source.text.contains("\n__getattr__")));
            if (makes || !hidden(&source.unit) && mentions(&source.text, name)) && !out.contains(&source.unit) {
                out.push(source.unit.clone());
            }
        }
        out
    }

    /// The extra that brings a module which is not installed.
    fn extra(&self, module: &str) -> Option<String> {
        let dist = self.dist()?;
        let (extra, _) = dist.off(&self.world.env).into_iter().find(|(_, missing)| missing.iter().any(|name| plainly(name) == plainly(module) || plainly(name).trim_start_matches("python-") == plainly(module)))?;
        Some(format!("It comes with the extra `{extra}`: {}", self.adds(&format!("{}[{extra}]", dist.title()))))
    }

    /// What a declaration needs that is not installed.
    fn missing(&self, spot: &Spot) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let Some(code) = spot.unit.code() else { return out };
        let mut add = |module: &str, whole: bool| {
            let first = module.split('.').next().unwrap_or(module);
            if module.starts_with('.') || first.is_empty() || self.world.env.has(first) || self.world.env.has_stubs(first) {
                return;
            }
            let extra = self.extra(first);
            // Without an extra it may be a module for another system.
            let Some(extra) = extra else { return };
            let line = if whole { format!("// NOT USABLE YET: needs `{first}`, which is not installed. {extra}") } else { format!("// some of it needs `{first}`, which is not installed. {extra}") };
            if !out.contains(&line) {
                out.push(line);
            }
        };
        for item in code.scope.items.iter().filter(|item| !item.typing && item.off.is_none()) {
            if let Node::Import { module, .. } = &item.node {
                add(module, code.scope.named(&item.name).len() == 1 && item.plain());
            }
        }
        let own = self.world.twin(spot).filter(|_| spot.module().stub).unwrap_or_else(|| spot.clone());
        let mut defs: Vec<&Def> = own.defs().iter().collect();
        if let Some(class) = own.class() {
            defs.extend(class.scope.items.iter().filter_map(|item| if let Node::Function(defs) = &item.node { Some(defs) } else { None }).flatten());
        }
        defs.iter().flat_map(|def| &def.imports).for_each(|module| add(module, false));
        out.truncate(4);
        out
    }

    /// What the docstring says, that of the code when the stub has none.
    fn doc(&self, spot: &Spot) -> Doc {
        let text = &spot.item().doc;
        if text.is_empty()
            && let Some(twin) = self.world.twin(spot)
        {
            return docs::read(&twin.item().doc);
        }
        docs::read(text)
    }

    fn sort(&self, spot: &Spot) -> Sort {
        let line = self.world.line(spot);
        let named = |name: &str| line.owners.iter().any(|owner| owner.item().name == name) || line.gaps.iter().any(|gap| gap.contains(&format!("{name}`")));
        let marked = |word: &str| line.marks.iter().any(|mark| mark == word);
        let data = |owner: &Spot| owner.class().is_some_and(|class| class.marks.iter().any(|mark| {
            let name = last(mark.trim_start_matches('@').split('(').next().unwrap_or_default());
            matches!(name, "dataclass" | "define" | "frozen" | "mutable" | "attrs" | "attributes" | "s" | "dataclasses")
        }));
        if marked("TypedDict") { Sort::Typed }
        else if marked("NamedTuple") { Sort::Tuple }
        else if named("Enum") { Sort::Enum }
        else if line.owners.iter().any(data) || spot.item().name != "BaseModel" && named("BaseModel") || named("Struct") && spot.item().name != "Struct" { Sort::Data }
        else if spot.class().is_some_and(|class| class.bases.iter().any(|base| base.name.as_deref().is_some_and(|name| last(name) == "Protocol"))) { Sort::Protocol }
        else { Sort::Plain }
    }

    /// The types that a declaration names, each with whether it is handed in.
    fn types(&self, at: &Spot, names: &[String], given: bool, shown: &mut Shown) {
        for name in names.iter().filter(|name| !matches!(name.as_str(), "None" | "Self" | "Any" | "str" | "int" | "bool" | "float" | "bytes" | "object")) {
            let Some(found) = self.world.named(at, name).filter(|found| !found.unit.native && found != at) else { continue };
            // `T = TypeVar("T")` is no type of its own.
            let plain = match &found.item().node {
                Node::Class(_) => true,
                Node::Value(value) => value.alias || value.text.as_deref().is_some_and(|text| text.contains('[') || text.contains('|')) && value.call.is_none() || !value.fields.is_empty(),
                _ => false,
            };
            if !plain || found.owner().is_some() && found.class().is_none() {
                continue;
            }
            let first = |name: &str| name.split('.').next().unwrap_or(name).to_owned();
            if self.tops.iter().any(|top| first(top) == first(&found.unit.name)) || self.path(&found).is_some_and(|path| self.rooted(&path)) {
                shown.types.push((self.rank(&found, given), found));
            } else {
                let line = format!("{} (of {})", found.item().name, first(&found.unit.name));
                if !shown.foreign.contains(&line) {
                    shown.foreign.push(line);
                }
            }
        }
    }

    /// Options and choices say what one can do; the rest is only used.
    fn rank(&self, spot: &Spot, given: bool) -> usize {
        let choice = match &spot.item().node {
            Node::Class(_) => matches!(self.sort(spot), Sort::Typed | Sort::Enum | Sort::Data) || optional(&spot.item().name),
            _ => true,
        };
        if given && choice { 0 } else { 1 }
    }

    /// A declaration with all that goes with it, or in short when it only
    /// stands behind another one.
    fn declare(&self, spot: &Spot, brief: bool) -> Shown {
        let item = spot.item();
        let doc = self.doc(spot);
        let mut out = Shown { spot: Some(spot.clone()), examples: doc.examples.clone(), ..Shown::default() };
        let line = match &item.node {
            Node::Function(defs) => defs[0].line,
            _ => item.line,
        };
        let mut place = format!("{}:{line}", self.shown(&spot.module().file));
        // The code says how it works, the stub only what it takes.
        let twin = self.world.twin(spot).filter(|_| spot.module().stub);
        if let Some(twin) = &twin {
            place.push_str(&format!("  code: {}:{}", self.shown(&twin.module().file), twin.defs().first().map_or(twin.item().line, |def| def.line)));
        }
        if brief {
            let path = self.path(spot).unwrap_or_else(|| format!("{} (not public)", spot.called()));
            out.before.push(format!("// {path}  {place}"));
        } else {
            out.before.push(place);
        }
        let whole = twin.as_ref().unwrap_or(spot);
        let old = spot.defs().iter().chain(whole.defs()).find_map(|def| def.old.clone()).or_else(|| spot.class().and_then(|class| class.old.clone())).or_else(|| whole.class().and_then(|class| class.old.clone())).or(doc.old.clone());
        if let Some(old) = old {
            let said = self.message(whole, &old);
            out.before.push(wide(&if said.is_empty() { "// deprecated".to_owned() } else { format!("// deprecated: {said}") }, 400));
        }
        if !brief {
            let partly: Vec<String> = whole.defs().iter().flat_map(|def| &def.partly).map(|said| self.message(whole, said)).filter(|said| !said.is_empty()).take(2).collect();
            partly.iter().for_each(|said| out.before.push(wide(&format!("// it warns in some cases: {said}"), 300)));
            out.before.extend(self.missing(spot));
        }
        let mut lines: Vec<Line> = Vec::new();
        match &item.node {
            Node::Function(defs) => {
                let many = defs.iter().any(|def| def.overload) && defs.len() > 1;
                // The one with the code only repeats what the overloads say.
                let told: Vec<&Def> = defs.iter().filter(|def| !many || def.overload).collect();
                let most = if brief { 2 } else { 8 };
                for def in told.iter().take(most) {
                    if many && told.len() > 1 {
                        lines.push(print::short(def, &Doc::default()));
                    } else {
                        lines.extend(print::long(def, &doc, ""));
                    }
                }
                if told.len() > most {
                    lines.push(Line::plain(format!("// ... {} more overloads", told.len() - most)));
                }
                // Overloads share what is said about each parameter.
                if many && !brief {
                    let mut seen = HashSet::new();
                    for (name, _, words) in doc.params.iter().filter(|(name, _, words)| !words.is_empty() && seen.insert(name.clone())) {
                        lines.push(Line { doc: words.clone(), ..Line::plain(format!("//   {name}")) });
                    }
                }
                for def in &told {
                    def.params.iter().filter_map(|param| param.kind.as_ref()).for_each(|kind| self.types(spot, &kind.names, true, &mut out));
                    def.returns.iter().for_each(|kind| self.types(spot, &kind.names, false, &mut out));
                }
                if told.iter().any(|def| def.marks.iter().any(|mark| mark.contains("contextmanager"))) {
                    let waits = told[0].waits;
                    out.before.push(format!("// used as: {}with {}(...) as value:", if waits { "async " } else { "" }, item.name));
                }
                if told[0].returns.is_none() && !doc.returns.is_empty() && !brief {
                    lines.push(Line { doc: doc.returns.clone(), ..Line::plain("// it gives:") });
                }
                if !brief {
                    out.code = self.code(whole);
                }
            }
            Node::Class(_) => self.class(spot, &doc, brief, &mut lines, &mut out),
            Node::Value(value) => {
                lines.push(Line { name: item.name.clone(), ..Line::plain(wide(&print::value(&item.name, value), 1200)) });
                lines.extend(value.fields.iter().map(|field| Line { name: field.name.clone(), ..Line::plain(format!("  {}{}", field.name, field.kind.as_ref().map(|kind| format!(": {}", kind.text)).unwrap_or_default())) }));
                if let Some(kind) = &value.kind {
                    self.types(spot, &kind.names, true, &mut out);
                } else if let Some(text) = value.text.as_ref().filter(|_| value.call.is_none()) {
                    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_][\w.]*").expect("a valid pattern"));
                    let names: Vec<String> = NAME.find_iter(text).map(|name| name.as_str().to_owned()).collect();
                    self.types(spot, &names, true, &mut out);
                }
                if let Some(class) = self.world.held(spot).filter(|class| !class.unit.native && value.kind.is_none()) {
                    out.types.push((0, class));
                }
            }
            Node::Alias(path) => lines.push(Line::plain(format!("{} = {path}", item.name))),
            Node::Import { module, name } => lines.push(Line::plain(name.as_ref().map_or_else(|| format!("import {module}"), |name| format!("from {module} import {name}")))),
        }
        let name = if spot.path.len() > 1 { spot.called() } else { item.name.clone() };
        out.block = Block { rest: format!("ask for what it has by name, as in `byheart look {} {name}.<name>`", self.tops[0]), name, doc: doc.about, lines };
        out
    }

    /// What a caller has to know of a declaration: how it is called, and of a
    /// class how one is made. Each form stands for itself. None when that is
    /// said where it cannot be read.
    fn forms(&self, spot: &Spot) -> Option<Vec<Vec<String>>> {
        let calls = |spot: &Spot| {
            let many = spot.defs().iter().any(|def| def.overload);
            spot.defs().iter().filter(|def| !many || def.overload).map(|def| print::short(def, &Doc::default()).text).collect::<Vec<String>>()
        };
        Some(match &spot.item().node {
            Node::Function(_) => calls(spot).into_iter().map(|line| vec![line]).collect(),
            Node::Class(_) => {

                let way = ["__init__", "__new__"].iter().filter_map(|way| self.world.member(spot, way)).find(|way| !way.unit.native && !way.defs().is_empty());
                let sort = self.sort(spot);
                let own = way.as_ref().and_then(Spot::owner).is_some_and(|owner| owner == *spot);
                let mut out = vec![format!("class {}{}:", spot.item().name, if sort == Sort::Typed { "(TypedDict)" } else { "" })];
                if matches!(sort, Sort::Data | Sort::Tuple | Sort::Typed) && !own {
                    let mut lines = Vec::new();
                    self.class(spot, &Doc::default(), true, &mut lines, &mut Shown::default());
                    let fields = lines.iter().filter(|line| !line.name.is_empty()).map(|line| line.text.trim()).take_while(|text| !text.contains("def "));
                    if sort == Sort::Typed {
                        out.extend(fields.map(|field| format!("  {field}")));
                    } else {
                        let given = fields.map(|field| match field.split_once(" = ") {
                            Some((field, text)) if print::needed(text) => field.to_owned(),
                            Some((field, _)) => format!("{field} = ..."),
                            None => field.to_owned(),
                        });
                        out.push(format!("  def __init__(self, *, {}) -> None", given.collect::<Vec<_>>().join(", ")));
                    }
                } else if let Some(way) = way {
                    out.extend(calls(&way).into_iter().map(|line| format!("  {}", line.replacen("def __new__(", "def __init__(", 1))));
                } else if !self.world.class_gaps(spot, "__init__").is_empty() {
                    return None;
                }
                vec![out]
            }
            Node::Value(value) => vec![vec![value.kind.as_ref().map_or_else(|| spot.item().name.clone(), |kind| format!("{}: {}", spot.item().name, kind.text))]],
            Node::Alias(_) | Node::Import { .. } => Vec::new(),
        })
    }

    /// The source of a short function, without its docstring and comments.
    fn code(&self, spot: &Spot) -> Option<String> {
        let def = spot.defs().iter().find(|def| !def.overload)?;
        let module = spot.module();
        let from = def.body.filter(|_| !module.stub)?;
        let lines: Vec<&str> = module.source(from, def.end).lines().filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')).collect();
        let deep = lines.first()?.len() - lines.first()?.trim_start().len();
        let lines: Vec<&str> = lines.iter().map(|line| line.get(deep..).unwrap_or(line.trim_start()).trim_end()).collect();
        // The signature stands above already.
        let body: String = lines.iter().map(|line| format!("    {line}\n")).collect();
        (lines.len() <= BODY && lines.iter().all(|line| line.chars().count() <= 300)).then(|| format!("// {}:{from}\n{}def {}(...):\n{body}", self.shown(&module.file), if def.waits { "async " } else { "" }, def.name))
    }

    /// The class itself: how one is made, what it has, and what comes from its bases.
    fn class(&self, spot: &Spot, doc: &Doc, brief: bool, lines: &mut Vec<Line>, out: &mut Shown) {
        let world = &self.world;
        let Some(class) = spot.class() else { return };
        let (name, sort, line) = (&spot.item().name, self.sort(spot), world.line(spot));
        let mut given: Vec<String> = class.bases.iter().map(|base| base.text.clone()).collect();
        given.extend(class.keywords.iter().map(|(key, value)| format!("{key}={value}")));
        class.marks.iter().for_each(|mark| lines.push(Line::plain(wide(mark, 300))));
        lines.push(Line::plain(format!("class {name}{}{}:", class.generics, if given.is_empty() { String::new() } else { format!("({})", given.join(", ")) })));
        // What code sees of a class, once in the stub and once in the file itself.
        let visible = |item: &&Item| !special(&item.name);
        let fielded = |owner: &Spot| -> Vec<usize> {
            let Some(class) = owner.class() else { return Vec::new() };
            class.scope.items.iter().enumerate().filter(|(_, item)| !special(&item.name) && matches!(&item.node, Node::Value(value) if !value.kind.as_ref().is_some_and(|kind| kind.text.starts_with("ClassVar") || kind.text.contains(".ClassVar")) && (value.kind.is_some() || value.text.as_deref().is_some_and(|text| text.contains("ib(") || text.contains("field(") || text.contains("Field("))))).map(|(at, _)| at).collect()
        };
        if matches!(sort, Sort::Data | Sort::Typed | Sort::Tuple) {
            let mut fields: Vec<(&Spot, &Item)> = Vec::new();
            for owner in line.owners.iter().rev().filter(|owner| !owner.unit.native) {
                for at in fielded(owner) {
                    if let Some(class) = owner.class() {
                        let item = &class.scope.items[at];
                        fields.retain(|(_, known)| known.name != item.name);
                        fields.push((owner, item));
                    }
                }
            }
            let mut told: Option<&Spot> = None;
            for (owner, item) in &fields {
                if told.is_none_or(|known| known != *owner) && (*owner != spot || told.is_some()) {
                    lines.push(Line::plain(if *owner == spot { "  # its own:".to_owned() } else { format!("  # from {}:", owner.item().name) }));
                }
                told = Some(owner);
                lines.push(print::field(item, doc, "  "));
                if let Node::Value(value) = &item.node && let Some(kind) = &value.kind {
                    self.types(owner, &kind.names, true, out);
                }
            }
            for owner in line.owners.iter() {
                if let Node::Value(value) = &owner.item().node {
                    lines.extend(value.fields.iter().map(|field| Line { name: field.name.clone(), ..Line::plain(format!("  {}", field.name)) }));
                }
            }
            let own_way = class.scope.items.iter().any(|item| item.name == "__init__" && matches!(item.node, Node::Function(_)));
            if !brief && !own_way && !fields.is_empty() && fields.len() <= 12 && sort != Sort::Typed {
                let list: Vec<&Item> = fields.iter().map(|(_, item)| *item).filter(|item| !matches!(&item.node, Node::Value(value) if value.text.as_deref().is_some_and(|text| text.replace(' ', "").contains("init=False")))).collect();
                out.before.push(wide(&format!("// made with: {}", print::made(name, &list)), 400));
            }
        }
        let shown_fields = matches!(sort, Sort::Data | Sort::Typed | Sort::Tuple);
        // How it is made, whichever of its bases says so.
        let ways: Vec<Spot> = ["__init__", "__new__"].iter().filter_map(|way| world.member(spot, way)).filter(|way| !way.unit.native && !way.defs().is_empty()).collect();
        let way = ways.iter().find(|way| way.owner().is_some_and(|owner| owner == *spot)).or(ways.first());
        if let Some(way) = way.filter(|way| !shown_fields || way.owner().is_some_and(|owner| owner == *spot)) {
            let owner = way.owner().unwrap_or_else(|| spot.clone());
            let mut own = self.doc(way);
            if own.params.is_empty() {
                own.params.clone_from(&doc.params);
            }
            if own.params.is_empty() && owner != *spot {
                own.params = self.doc(&owner).params;
            }
            if owner != *spot {
                lines.push(Line::plain(format!("  # from {}:", owner.item().name)));
            }
            let defs = way.defs();
            let many = defs.iter().filter(|def| def.overload).count() > 1;
            for def in defs.iter().filter(|def| !many || def.overload).take(4) {
                lines.extend(print::long(def, &own, "  "));
                def.params.iter().filter_map(|param| param.kind.as_ref()).for_each(|kind| self.types(way, &kind.names, true, out));
            }
        }
        if sort == Sort::Enum {
            for item in class.scope.items.iter().filter(visible).filter(|item| matches!(item.node, Node::Value(_) | Node::Alias(_))) {
                lines.push(print::field(item, doc, "  "));
            }
        } else if !shown_fields {
            for item in class.scope.items.iter().filter(visible).filter(|item| matches!(&item.node, Node::Value(value) if value.kind.is_some() || value.text.is_some())) {
                lines.push(print::field(item, doc, "  "));
                if let Node::Value(value) = &item.node && let Some(kind) = &value.kind {
                    self.types(spot, &kind.names, false, out);
                }
            }
        }
        // What the methods set, with a type where one is known.
        let sets = |spot: &Spot| spot.class().map(|class| class.sets.iter().filter(|item| !special(&item.name)).map(|item| (item.name.clone(), if let Node::Value(value) = &item.node { value.kind.as_ref().map(|kind| kind.text.clone()) } else { None })).collect::<Vec<_>>()).unwrap_or_default();
        let set: Vec<(String, Option<String>)> = sets(spot);
        if !set.is_empty() {
            let text: Vec<String> = set.iter().map(|(name, kind)| kind.as_ref().map_or_else(|| name.clone(), |kind| format!("{name}: {}", wide(kind, 60)))).collect();
            lines.push(Line::plain(wide(&format!("  # it also has: {}", text.join(", ")), if brief { 300 } else { 1200 })));
        }
        let mut old: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let methods: Vec<&Item> = class.scope.items.iter().filter(|item| (visible(item) || item.name == "__call__") && matches!(item.node, Node::Function(_) | Node::Alias(_) | Node::Class(_))).collect();
        let few = methods.len() <= FEW || optional(name) || sort == Sort::Protocol;
        for item in methods {
            let at = class.scope.items.iter().position(|other| std::ptr::eq(other, item)).unwrap_or_default();
            let own = Spot { path: [spot.path.as_slice(), &[at]].concat(), ..spot.clone() };
            match &item.node {
                Node::Function(defs) => {
                    let code = world.twin(&own);
                    let stale = defs.iter().find_map(|def| def.old.clone()).or_else(|| code.as_ref().and_then(|code| code.defs().iter().find_map(|def| def.old.clone())));
                    if let Some(said) = stale {
                        old.push(format!("{} ({})", item.name, wide(&said, 120)));
                        continue;
                    }
                    if brief && !few {
                        names.push(item.name.clone());
                        continue;
                    }
                    let many = defs.iter().filter(|def| def.overload).count() > 1;
                    let own_doc = self.doc(&own);
                    let told: Vec<&Def> = defs.iter().filter(|def| !many || def.overload).collect();
                    for def in told.iter().take(2) {
                        let mut line = print::short(def, &own_doc);
                        line.text.insert_str(0, "  ");
                        if brief && !optional(name) {
                            line.doc.clear();
                        }
                        lines.push(line);
                    }
                    if told.len() > 2 {
                        lines.push(Line::plain(format!("  # ... {} more overloads of {}", told.len() - 2, item.name)));
                    }
                    for def in &told {
                        let matters = |rank: usize| if brief { rank + 1 } else { rank };
                        let mut inner = Shown::default();
                        def.params.iter().filter_map(|param| param.kind.as_ref()).for_each(|kind| self.types(&own, &kind.names, true, &mut inner));
                        def.returns.iter().for_each(|kind| self.types(&own, &kind.names, false, &mut inner));
                        out.types.extend(inner.types.into_iter().filter(|(_, found)| found != spot).map(|(rank, found)| (matters(rank).max(1), found)));
                        inner.foreign.into_iter().for_each(|line| if !out.foreign.contains(&line) { out.foreign.push(line) });
                    }
                }
                Node::Alias(path) => lines.push(Line { name: item.name.clone(), ..Line::plain(format!("  {} = {path}", item.name)) }),
                Node::Class(_) => lines.push(Line { name: item.name.clone(), doc: item.doc.clone(), ..Line::plain(format!("  class {}: ...", item.name)) }),
                _ => {}
            }
        }
        if !names.is_empty() {
            lines.push(Line::plain(wide(&format!("  # methods: {}", names.join(", ")), 500)));
        }
        if !old.is_empty() && !brief {
            lines.push(Line::plain(wide(&format!("  # deprecated: {}", old.join(", ")), 900)));
        }
        // What the bases bring, by name.
        let mut known: BTreeSet<String> = class.scope.items.iter().chain(&class.sets).map(|item| item.name.clone()).collect();
        let kept = if brief { 300 } else { 900 };
        for owner in line.owners.iter().skip(1) {
            let Some(own) = owner.class() else { continue };
            let more: Vec<String> = own.scope.items.iter().chain(&own.sets).filter(visible).map(|item| item.name.clone()).filter(|name| known.insert(name.clone())).collect();
            let fields: BTreeSet<String> = if shown_fields { fielded(owner).into_iter().map(|at| own.scope.items[at].name.clone()).collect() } else { BTreeSet::new() };
            let more: Vec<String> = more.into_iter().filter(|name| !fields.contains(name)).collect();
            if !more.is_empty() && !(owner.unit.native && (sort == Sort::Enum || brief)) {
                lines.push(Line::plain(wide(&format!("  # from {}: {}", owner.item().name, more.join(", ")), kept)));
            }
        }
        let own = |base: &&String| !matches!(base.as_str(), "Exception" | "BaseException" | "object");
        let bases: Vec<String> = line.builtins.iter().filter(own).map(|base| format!("`{base}`")).collect();
        if !bases.is_empty() && !brief {
            lines.push(Line::plain(format!("  # and what {} of Python has", bases.join(" and "))));
        }
        if !brief {
            let gaps = world.class_gaps(spot, "");
            // The names in a compiled file are only looked at one by one.
            let gaps: Vec<String> = gaps.into_iter().filter(|gap| !gap.starts_with("the compiled ")).collect();
            if !gaps.is_empty() {
                lines.push(Line::plain(wide(&format!("  # there may be more: {} can add to it", listing(&gaps)), 400)));
            }
            let uses = self.uses(spot);
            if !uses.is_empty() {
                out.before.push(format!("// works with: {}", uses.join(", ")));
            }
        }
        if !matches!(sort, Sort::Enum) || !brief {
            let (comes, goes) = self.flows(spot);
            if !comes.is_empty() && sort != Sort::Enum {
                out.before.push(format!("// comes from: {}", comes.join("; ")));
            }
            if !goes.is_empty() {
                out.before.push(format!("// goes into: {}", goes.join("; ")));
            }
        }
    }

    /// The parts of the language that an object of a class can be used with.
    fn uses(&self, spot: &Spot) -> Vec<&'static str> {
        const USES: [(&str, &str); 8] = [("__enter__", "`with`"), ("__aenter__", "`async with`"), ("__iter__", "`for`"), ("__aiter__", "`async for`"), ("__getitem__", "`[...]`"), ("__len__", "`len()`"), ("__contains__", "`in`"), ("__await__", "`await`")];
        USES.iter().filter(|(name, _)| self.world.member(spot, name).is_some_and(|found| !found.unit.native)).map(|(_, word)| *word).collect()
    }

    /// What gives a class, and what takes it, in the modules that were read.
    fn flows(&self, spot: &Spot) -> (Vec<String>, Vec<String>) {
        let name = &spot.item().name;
        let (mut comes, mut goes): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let is = |at: &Spot, names: &[String]| names.iter().filter(|other| last(other) == name).any(|other| self.world.named(at, other).is_some_and(|found| self.same(&found, spot)));
        for unit in self.world.read().iter().filter(|unit| !unit.native && self.tops.iter().any(|top| unit.name == *top || unit.name.starts_with(&format!("{top}.")))) {
            for (side, module) in unit.sides.iter().enumerate().filter(|(side, _)| *side == 0) {
                for (at, item) in module.scope.items.iter().enumerate().filter(|(_, item)| !special(&item.name)) {
                    let place = Spot { unit: unit.clone(), side, path: vec![at] };
                    let look = |def: &Def, comes: &mut Vec<String>, goes: &mut Vec<String>, called: &dyn Fn() -> Option<String>| {
                        if def.returns.as_ref().is_some_and(|kind| is(&place, &kind.names)) && comes.len() < 5 && let Some(called) = called() {
                            let line = if def.role == Role::Property { called } else { format!("{called}(...)") };
                            if !comes.contains(&line) { comes.push(line) }
                        }
                        for param in def.params.iter().filter(|param| param.kind.as_ref().is_some_and(|kind| is(&place, &kind.names))) {
                            if goes.len() < 5 && let Some(called) = called() {
                                let line = format!("{}({}=)", called.trim_end_matches(".__init__"), param.name);
                                if !goes.contains(&line) { goes.push(line) }
                            }
                        }
                    };
                    match &item.node {
                        Node::Function(defs) => defs.iter().for_each(|def| look(def, &mut comes, &mut goes, &|| self.path(&place).map(|_| item.name.clone()))),
                        Node::Class(class) if place != *spot => for inner in class.scope.items.iter().filter(|inner| !special(&inner.name) || inner.name == "__init__") {
                            match &inner.node {
                                Node::Function(defs) => defs.iter().for_each(|def| look(def, &mut comes, &mut goes, &|| self.path(&place).map(|_| format!("{}.{}", item.name, inner.name)))),
                                Node::Value(value) if value.kind.as_ref().is_some_and(|kind| is(&place, &kind.names)) && goes.len() < 5 && self.path(&place).is_some() => goes.push(format!("{}.{}", item.name, inner.name)),
                                _ => {}
                            }
                        },
                        _ => {}
                    }
                }
            }
        }
        (comes, goes)
    }

    /// What a module has for others.
    fn package(&self, name: &str) -> Shown {
        let Some(unit) = self.world.unit(name) else { return Shown::default() };
        let mut before: Vec<String> = unit.sides.first().map(|side| self.shown(&side.file)).or_else(|| unit.compiled.as_ref().map(|path| self.shown(path))).into_iter().collect();
        before.push(format!("// a module: ask for what it has with byheart look {name} <names>"));
        if unit.sides.is_empty() && unit.compiled.is_some() {
            before.push("// it is compiled and has no stubs, so its names cannot be told".into());
        }
        let doc = docs::read(&unit.code().or(unit.sides.first()).map(|side| side.doc.clone()).unwrap_or_default());
        let mut lines: Vec<Line> = Vec::new();
        for called in self.world.public(name) {
            if let Some(Reach { target: Target::Item(spot), .. }) = self.world.reach(name, &called)
                && let Some(def) = spot.defs().first()
            {
                lines.push(print::short(def, &self.doc(&spot)));
            }
        }
        lines.extend(self.names(name, usize::MAX, &mut HashSet::new()).lines().filter(|line| !line.starts_with("  functions: ")).map(|line| Line::plain(line.trim_start())));
        Shown { before, examples: doc.examples, block: Block { name: last(name).to_owned(), doc: doc.about, lines, rest: format!("byheart look {name}") }, ..Shown::default() }
    }

    /// The names of a module by what they are. What was told is not told again.
    fn names(&self, module: &str, most: usize, told: &mut HashSet<(String, usize, Vec<usize>)>) -> String {
        let mut kinds: BTreeMap<usize, (&str, Vec<String>)> = BTreeMap::new();
        for name in self.world.public(module).into_iter().filter(|name| !name.starts_with("__") || name == "__version__") {
            let reach = self.world.reach(module, &name);
            let (order, title) = match reach.as_ref().map(|reach| &reach.target) {
                Some(Target::Item(spot)) => {
                    if !told.insert((spot.unit.name.clone(), spot.side, spot.path.clone())) {
                        continue;
                    }
                    match &spot.item().node {
                        Node::Class(_) if self.failure(spot) => (1, "exceptions"),
                        Node::Class(_) => (0, "classes"),
                        Node::Function(_) => (2, "functions"),
                        Node::Value(value) if value.alias || value.kind.is_none() && value.call.is_none() && value.text.as_deref().is_some_and(|text| text.contains('[') && !text.starts_with(['[', '{', '(', '"', '\''])) => (4, "type aliases"),
                        _ => (3, "values"),
                    }
                }
                Some(Target::Module(_)) => (6, "modules"),
                Some(Target::Outside(_)) => (5, "from where nothing can be read"),
                None => (5, "listed, but not declared as usual"),
            };
            let mark = if reach.is_some_and(|reach| reach.typing) { "*" } else { "" };
            kinds.entry(order).or_insert((title, Vec::new())).1.push(format!("{name}{mark}"));
        }
        let mut out = String::new();
        for (title, names) in kinds.into_values() {
            let more = if names.len() > most { format!(", ... {} more", names.len() - most) } else { String::new() };
            out.push_str(&format!("  {title}: {}{more}\n", names[..names.len().min(most)].join(", ")));
        }
        out
    }

    fn failure(&self, spot: &Spot) -> bool {
        let line = self.world.line(spot);
        line.builtins.iter().any(|base| base.ends_with("Error") || base.ends_with("Exception") || base.ends_with("Warning") || base.ends_with("Group"))
    }

    /// What the package, or one of its modules, has for others.
    fn overview(&self, head: &str, module: Option<String>) -> String {
        let mut head = head.to_owned() + &self.usage().names().unwrap_or_default();
        let all = module.is_none();
        let first = module.unwrap_or_else(|| self.tops[0].clone());
        let about = self.world.unit(&first).and_then(|unit| said(&docs::read(&unit.code().or(unit.sides.first())?.doc).about, 600)).or_else(|| self.dist().map(|dist| dist.facts().summary.clone()).filter(|text| all && !text.is_empty()));
        if let Some(about) = about {
            head.push_str(&format!("// {about}\n"));
        }
        let off: Vec<String> = self.dist().filter(|_| all).map(|dist| dist.off(&self.world.env)).unwrap_or_default().into_iter().map(|(extra, missing)| format!("{extra} (needs {})", missing.join(", "))).collect();
        if !off.is_empty() {
            head.push_str(&format!("Extras that are off: {}\n", wide(&off.join(", "), 600)));
        }
        let mut modules: Vec<String> = vec![first.clone()];
        if all {
            modules.extend(self.tops[1..].iter().filter(|top| !hidden(top) && !tests(top)).cloned());
        }
        let mut at = 0;
        while at < modules.len() && modules.len() < 600 {
            if let Some(unit) = self.world.unit(&modules[at]) {
                let below: Vec<String> = self.world.below(&unit).into_iter().filter(|name| !hidden(name) && !tests(name) && !modules.contains(name)).collect();
                modules.extend(below);
            }
            at += 1;
        }
        let end = |text: &str| format!("{}\nSignatures, methods and what is deprecated: byheart look {first} <names>\n", if text.contains('*') { "\n* only for a type checker, not there when the code runs" } else { "" });
        for most in [(usize::MAX, usize::MAX), (usize::MAX, 60), (usize::MAX, 25), (usize::MAX, 10), (usize::MAX, 0), (300, 0), (100, 0), (40, 0)] {
            let mut out = head.clone();
            let mut told = HashSet::new();
            for (place, module) in modules.iter().enumerate() {
                let most = if place == 0 { most.0 } else { most.1 };
                let names = self.names(module, most.max(1), &mut told);
                let count: usize = names.lines().map(|line| line.matches(", ").count() + 1).sum();
                if most == 0 {
                    out.push_str(&format!("\n{module}"));
                } else if !names.is_empty() {
                    out.push_str(&format!("\n{module}{}\n{names}", if place == 0 && most == usize::MAX { format!(" ({count})") } else { String::new() }));
                } else if self.world.unit(module).is_some_and(|unit| unit.sides.is_empty() && unit.compiled.is_some()) {
                    out.push_str(&format!("\n{module}: compiled, and without stubs\n"));
                }
            }
            let end = end(&out);
            if out.chars().count() + end.chars().count() < MOST - TAIL {
                let left = if most.1 == usize::MAX { String::new() } else { format!("Left out: the rest of the names of some modules. All of them: byheart look {}\n", modules.get(1).unwrap_or(&first)) };
                return out + &end + &left;
            }
        }
        let short: String = modules.iter().map(|path| format!("{path}\n")).collect::<String>().chars().take(MOST - TAIL - head.chars().count().min(MOST - TAIL)).collect();
        format!("{head}\n{short}\n// Left out: the rest of the modules. One of them: byheart look {}\n", modules.last().unwrap_or(&first))
    }

    /// Everything about the asked names, and whether there was any of it.
    fn answer(&self, head: &str, names: &[String]) -> (String, bool) {
        let mut pieces: Vec<Piece<Block>> = Vec::new();
        let mut any = false;
        let mut told: Vec<Spot> = Vec::new();
        let mut types: Vec<(usize, Spot)> = Vec::new();
        let mut foreign: Vec<String> = Vec::new();
        let (mut samples, mut bodies): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut files: BTreeSet<String> = BTreeSet::new();
        for want in names {
            if search::worded(want) {
                let (head, found) = self.task(want);
                any |= found;
                pieces.push(Piece { name: want.clone(), head, parts: Vec::new(), asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
                continue;
            }
            let mut hit = self.find(want);
            if let Some(line) = Some(&hit).filter(|hit| hit.missing).and_then(|hit| self.alike(want, &hit.head)) {
                hit.head.push_str(&format!("\n{line}"));
            }
            any |= !hit.missing;
            let mut parts = Vec::new();
            for shown in hit.shown {
                if let Some(spot) = &shown.spot {
                    files.insert(spot.unit.name.clone());
                    if told.contains(spot) {
                        parts.push(Part { before: vec!["The same as above".into()], found: Block::default() });
                        continue;
                    }
                    told.push(spot.clone());
                }
                types.extend(shown.types);
                shown.foreign.into_iter().for_each(|line| if !foreign.contains(&line) { foreign.push(line) });
                if let Some(best) = best(&shown.examples, last(want)) {
                    let sample = format!("// {want}\n{best}\n");
                    if !samples.iter().any(|known| known.ends_with(&format!("\n{best}\n"))) {
                        samples.push(sample);
                    }
                }
                shown.code.into_iter().for_each(|code| if !bodies.contains(&code) { bodies.push(code) });
                parts.push(Part { before: shown.before, found: shown.block });
            }
            pieces.push(Piece { name: want.clone(), head: format!("\n{}\n", hit.head), parts, asked: true, rank: 0, measure: Measure { docs: SENTENCE, lines: LINES[0], wide: 1200 }, named: false });
        }
        let behind = self.behind(types, &told);
        let mut title = "\n## types used above\n".to_owned();
        if !foreign.is_empty() {
            title.push_str(&wide(&format!("// of other packages, which can be asked about, too: {}", foreign.join(", ")), 400));
            title.push('\n');
            if behind.is_empty() {
                pieces.push(Piece { name: String::new(), head: std::mem::take(&mut title), parts: vec![Part { before: Vec::new(), found: Block::default() }], asked: false, rank: 0, measure: Measure { docs: SENTENCE, lines: USED_LINES, wide: 400 }, named: false });
            }
        }
        for (rank, spot) in behind {
            let shown = self.declare(&spot, true);
            pieces.push(Piece { name: shown.block.name.clone(), head: std::mem::take(&mut title), parts: vec![Part { before: shown.before, found: shown.block }], asked: false, rank, measure: Measure { docs: SENTENCE, lines: USED_LINES, wide: 400 }, named: false });
        }
        let names: Vec<String> = names.iter().filter(|name| !search::worded(name)).cloned().collect();
        let guides = guides::sections(&self.documents(&files), &names, |path| self.shown(path));
        (fit(head, &self.tops[0], pieces, &guides, &[("how this project uses it", self.usage().shown(&names)), ("examples from its docs", samples), ("how it is written", bodies)], match &self.copy { _ if names.is_empty() => "", Some(_) => fetch::ENOUGH, None => ENOUGH }), any)
    }

    /// The types behind the asked ones, each once and those that matter first,
    /// with what the options among them take.
    fn behind(&self, types: Vec<(usize, Spot)>, told: &[Spot]) -> Vec<(usize, Spot)> {
        let mut out: Vec<(usize, Spot)> = Vec::new();
        let add = |out: &mut Vec<(usize, Spot)>, rank: usize, spot: Spot| {
            if told.contains(&spot) {
                return;
            }
            match out.iter_mut().find(|(_, known)| *known == spot) {
                Some(known) => known.0 = known.0.min(rank),
                None => out.push((rank, spot)),
            }
        };
        types.into_iter().for_each(|(rank, spot)| add(&mut out, rank, spot));
        out.sort_by_key(|(rank, _)| *rank);
        for (rank, spot) in out.clone().into_iter().filter(|(rank, _)| *rank < 1).take(12) {
            let mut inner = Shown::default();
            match &spot.item().node {
                Node::Class(class) if self.sort(&spot) != Sort::Plain => class.scope.items.iter().filter_map(|item| if let Node::Value(value) = &item.node { value.kind.as_ref() } else { None }).for_each(|kind| self.types(&spot, &kind.names, true, &mut inner)),
                Node::Value(value) => value.kind.iter().for_each(|kind| self.types(&spot, &kind.names, true, &mut inner)),
                _ => {}
            }
            inner.types.into_iter().for_each(|(at, found)| add(&mut out, if rank == 0 && at == 0 { 1 } else { 2 }, found));
        }
        out.sort_by_key(|(rank, _)| *rank);
        // More of them would not be shown anyway.
        out.truncate(30);
        out
    }

    /// What the package says about itself: its guides, its README, and the
    /// words at the head of its modules.
    fn documents(&self, used: &BTreeSet<String>) -> Vec<Document> {
        let mut out: Vec<Document> = Vec::new();
        for unit in self.tops.iter().filter(|top| !hidden(top)).filter_map(|top| self.world.unit(top)) {
            for dir in &unit.dirs {
                out.extend(guides::documents(dir));
                let walk = ignore::WalkBuilder::new(dir.join(".agents")).standard_filters(false).build().filter_map(Result::ok).map(|entry| entry.into_path());
                let mut own: Vec<PathBuf> = walk.filter(|path| path.extension().is_some_and(|end| end == "md")).collect();
                own.sort();
                out.extend(own.into_iter().filter_map(|path| Some(Document { text: crate::fence::text(&path).ok()?, path, prose: true })));
            }
        }
        for unit in self.tops.iter().chain(used).filter_map(|name| self.world.unit(name)) {
            let Some(code) = unit.code().filter(|code| !code.doc.is_empty()) else { continue };
            // The lines keep their numbers.
            let end = code.text.find(['"', '\'']).and_then(|start| Some(start + 3 + code.text.get(start + 3..)?.find(&code.text[start..start + 3])?)).unwrap_or(0);
            out.push(Document { path: code.file.clone(), text: titled(&code.text[..end].replace("\"\"\"", "")), prose: true });
        }
        if let Some(path) = self.dist().map(Dist::about) {
            let text = crate::fence::text(&path).unwrap_or_default();
            let body = text.find("\n\n").map_or(text.len(), |at| at + 1);
            let text = format!("{}{}", "\n".repeat(text[..body].matches('\n').count()), titled(&text[body..]));
            out.push(Document { path, text, prose: true });
        }
        out
    }
}

/// `Client.post()`, `@app.get` and `from x import y` as they are looked up.
fn plain(name: &str) -> String {
    let name = name.trim().trim_start_matches('@').replace("::", ".");
    let name = name.strip_prefix("from ").and_then(|rest| rest.split_once(" import ")).map_or(name.clone(), |(module, name)| format!("{module}.{name}"));
    name.split(['(', '[']).next().unwrap_or_default().trim_matches(['.', ' ', ')', ':']).to_owned()
}

/// Whether a module is a test of the package.
fn tests(path: &str) -> bool {
    path.split('.').any(|part| matches!(part, "tests" | "test" | "_tests" | "conftest") || part.starts_with("test_"))
}

/// A text in reStructuredText with its titles as Markdown has them.
fn titled(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let ruler = |line: &str| line.len() >= 3 && ["=", "-", "~", "^", "*", "\""].iter().any(|mark| line.replace(mark, "").is_empty());
    let mut out: Vec<String> = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let next = lines.get(at + 1).map_or("", |line| line.trim_end());
        if ruler(line.trim_end()) && at > 0 && !lines[at - 1].trim().is_empty() {
            out.push(String::new());
        } else if !line.trim().is_empty() && !line.starts_with([' ', '#', '|']) && ruler(next) && next.len() + 1 >= line.trim_end().chars().count() {
            out.push(format!("{} {}", if next.starts_with('=') { "#" } else { "##" }, line.trim_end()));
        } else {
            out.push((*line).to_owned());
        }
    }
    out.join("\n")
}

/// The example that says most about a name, and is still short.
fn best(examples: &[String], name: &str) -> Option<String> {
    let count = |text: &str| text.lines().count();
    let score = |text: &String| (usize::from(!text.contains(name)), usize::from(count(text) > EXAMPLE), usize::from(count(text) < 3));
    let found = examples.iter().min_by_key(|text| score(text))?;
    if count(found) <= EXAMPLE {
        return Some(found.clone());
    }
    let lines: Vec<&str> = found.lines().take(EXAMPLE).collect();
    Some(format!("{}\n// ... {} more lines", lines.join("\n"), count(found) - EXAMPLE))
}
