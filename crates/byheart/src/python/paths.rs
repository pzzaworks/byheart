//! Whether an import in Python code leads somewhere in the installed packages.

use std::collections::BTreeSet;
use std::path::Path;

use crate::exports::near;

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

/// The packages that code in a folder can import.
pub struct Paths {
    world: World,
    first: String,
}

/// `first` is the first part of the path, as code writes it.
pub fn paths(folder: &Path, first: &str) -> Option<Paths> {
    let env = site::environments(folder).into_iter().find(|env| env.has(first))?;
    Some(Paths { world: World::new(env, vec![first.to_owned()]), first: first.to_owned() })
}

impl Paths {
    pub fn end(&self, module: &str, name: &str) -> End {
        let Some(top) = self.world.unit(&self.first) else { return End::Unsure };
        // Python gives every module names such as `__doc__` by itself.
        if top.native || name.starts_with("__") {
            return End::Unsure;
        }
        let mut at = self.first.clone();
        for part in module.split('.').skip(1).chain([name]) {
            let last = at == module;
            if last || self.world.unit(&format!("{at}.{part}")).is_none() {
                return match self.world.reach(&at, part) {
                    // An attribute is no module, but a program can make it one.
                    Some(_) if !last => End::Unsure,
                    Some(reach) if reach.off.is_some() || matches!(reach.target, Target::Outside(_)) => End::Unsure,
                    Some(_) => End::Open,
                    None if !self.world.gaps(&at, part).is_empty() || self.closed_code(&at) || self.world.listed(&at).is_some_and(|(names, open)| open || names.contains(part)) => End::Unsure,
                    None if last => End::Closed(format!("{module} has no `{part}`")),
                    None => End::Closed(format!("there is no module `{at}.{part}`")),
                };
            }
            at = format!("{at}.{part}");
        }
        End::Unsure
    }

    /// Whether a module is built from another language, so that its names are not seen.
    fn closed_code(&self, module: &str) -> bool {
        self.world.unit(module).is_none_or(|unit| unit.compiled.is_some())
    }

    /// Where the name really is, or what it may be called.
    pub fn hint(&self, module: &str, name: &str) -> Option<String> {
        let units: BTreeSet<&str> = self.world.sources().iter().filter(|source| !hidden(&source.unit) && source.unit != module && mentions(&source.text, name)).map(|source| source.unit.as_str()).collect();
        let mut found: Vec<&str> = units.into_iter().filter(|unit| self.world.public(unit).contains(name)).collect();
        found.sort_by_key(|unit| (unit.split('.').count(), unit.len()));
        if let Some(unit) = found.first() {
            return Some(format!("It is in `{unit}`"));
        }
        let close = near(&self.world.public(module), name);
        (!close.is_empty()).then(|| format!("{module} has {}", close.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ")))
    }
}
