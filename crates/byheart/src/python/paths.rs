//! Whether an import in Python code leads somewhere in the installed packages.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::calls::closest;

use super::site;
use super::world::{Target, World, hidden, mentions};

/// Where `from a.b import name` ends.
pub enum End {
    Open,
    /// This is what does not exist.
    Closed(String),
    /// It may be made while the program runs, or nothing can be read.
    Unsure,
}

/// Parts of Python that some systems leave out, or install by themselves.
const APART: [&str; 7] = ["distutils", "ensurepip", "idlelib", "lib2to3", "test", "tkinter", "turtledemo"];

/// Whether a module of Python makes names that do not stand in it.
fn makes(text: &str) -> bool {
    static WAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\._convert_?\(|@(?:\w+\.)?global_enum\b|\b(?:vars|locals)\(\)(?:\[|\.update)|\bexec\([^,\n]*\)|\bsetattr\((?:\w+\.)?mod|\bmodules\[__name__\](?:\.__dict__| *=)").expect("a valid pattern"));
    // It may only look for a name there.
    WAY.is_match(text) || text.matches("globals()").count() > text.matches("in globals()").count()
}

/// Where a name that is taken from a module leads.
pub fn end(world: &World, module: &str, name: &str) -> End {
    let first = module.split('.').next().unwrap_or(module);
    let Some(top) = world.unit(first) else { return End::Unsure };
    // Python gives every module names such as `__doc__` by itself.
    if name.starts_with("__") || top.native && APART.contains(&first) {
        return End::Unsure;
    }
    // One that is built from another language does not show its names.
    let closed = |module: &str| world.unit(module).is_none_or(|unit| unit.compiled.is_some() || unit.native && unit.sides.iter().any(|side| makes(&side.text)));
    let mut at = first.to_owned();
    for part in module.split('.').skip(1).chain([name]) {
        let last = at == module;
        if last || world.unit(&format!("{at}.{part}")).is_none() {
            return match world.reach(&at, part) {
                // An attribute is no module, but a program can make it one.
                Some(_) if !last => End::Unsure,
                Some(reach) if reach.off.is_some() || matches!(reach.target, Target::Outside(_)) => End::Unsure,
                Some(_) => End::Open,
                None if !world.gaps(&at, part).is_empty() || closed(&at) || world.listed(&at).is_some_and(|(names, open)| open || names.contains(part)) => End::Unsure,
                None if last => End::Closed(format!("{module} has no `{part}`")),
                None => End::Closed(format!("there is no module `{at}.{part}`")),
            };
        }
        at = format!("{at}.{part}");
    }
    End::Unsure
}

/// The packages that code in a folder can import.
pub struct Paths {
    world: World,
}

/// `first` is the first part of the path, as code writes it.
pub fn paths(folder: &Path, first: &str) -> Option<Paths> {
    let env = site::environments(folder).into_iter().find(|env| env.has(first))?;
    Some(Paths { world: World::new(env, vec![first.to_owned()]) })
}

impl Paths {
    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn end(&self, module: &str, name: &str) -> End {
        end(&self.world, module, name)
    }

    /// Where the name really is, or what it may be called.
    pub fn hint(&self, module: &str, name: &str) -> Option<String> {
        let units: BTreeSet<&str> = self.world.sources().iter().filter(|source| !hidden(&source.unit) && source.unit != module && mentions(&source.text, name)).map(|source| source.unit.as_str()).collect();
        let mut found: Vec<&str> = units.into_iter().filter(|unit| self.world.public(unit).contains(name)).collect();
        found.sort_by_key(|unit| (unit.split('.').count(), unit.len()));
        if let Some(unit) = found.first() {
            return Some(format!("It is in `{unit}`"));
        }
        let close = closest(&self.world.public(module), name);
        (!close.is_empty()).then(|| format!("{module} has {}", close.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ")))
    }
}
