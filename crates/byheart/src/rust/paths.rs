//! The paths that code writes, followed through a crate as the compiler would.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use super::facts;
use super::names::Target;
use super::tree::{At, Seen, World};
use crate::cargo::{Answer, projects};
use crate::exports::near;

/// Where a path that somebody wrote ends.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// Code outside can use it. These features have to be on, and are not.
    Open(Vec<String>),
    /// The name at this place is not there, or not for others.
    Closed { at: usize, private: bool },
    /// Something on the way was not read in full.
    Unsure,
}

/// A crate that paths are followed through.
pub struct Paths {
    pub(super) world: World,
    pub(super) root: usize,
}

/// The crate that code in this folder finds under a name, if it is one that was
/// downloaded: the project's own may be half written. One that only other crates
/// ask for has no name here: a macro that says it means what its caller has.
pub fn paths(folder: &Path, name: &str) -> Option<Paths> {
    let project = projects(folder, 0).next()?;
    let Answer::Here(choice) = project.find(name) else { return None };
    if project.asker(&choice).is_none() || project.elsewhere(&choice) {
        return None;
    }
    let world = World::new(project, choice);
    let package = world.choice.package.clone();
    if package.dir.starts_with(&world.project.root) {
        return None;
    }
    let root = world.open(&package)?;
    Some(Paths { world, root })
}

impl Paths {
    pub fn name(&self) -> String {
        format!("{} {}", self.world.choice.package.name, self.world.choice.package.version)
    }

    pub fn dir(&self) -> PathBuf {
        self.world.choice.package.dir.clone()
    }

    pub fn end(&self, path: &[String]) -> End {
        match self.world.end(self.root, path) {
            End::Open(features) if !features.is_empty() && !self.world.project.whole(&self.world.choice) || features.iter().any(|name| self.world.project.may_turn_on(&self.world.choice, name)) => End::Unsure,
            end => end,
        }
    }

    /// Where a name is that was not found at its path, or what it may be called.
    pub fn hint(&self, called: &str, path: &[String], at: usize) -> Option<String> {
        let wanted = path.last()?;
        let quoted = |list: &[String]| list.iter().take(3).map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ");
        let routes = self.world.routes(self.root, called, false);
        let open = |gates: &[_]| self.world.open_to(gates) != Some(false);
        let mut found: Vec<String> = routes.iter().filter(|route| !route.reach.hidden && open(&route.reach.gates) && route.path.last() == Some(wanted)).map(|route| route.path.join("::")).collect();
        found.sort_by_key(|path| path.matches("::").count());
        found.dedup();
        if !found.is_empty() {
            return Some(format!("It is at {}", quoted(&found[..found.len().min(2)])));
        }
        let before = [&[called.to_owned()], &path[..at]].concat();
        let beside: BTreeSet<String> = routes.iter().filter(|route| !route.reach.hidden && route.path.len() == before.len() + 1 && route.path.starts_with(&before)).filter_map(|route| route.path.last().cloned()).collect();
        let close = near(&beside, &path[at]);
        (!close.is_empty()).then(|| format!("{} has {}", before.join("::"), quoted(&close)))
    }
}

impl World {
    /// Follows a path from the root of a crate, without the name of the crate.
    pub fn end(&self, root: usize, path: &[String]) -> End {
        let mut now: Vec<(Target, Vec<_>)> = vec![(Target::Module((root, 0)), Vec::new())];
        let mut hidden = false;
        for (at, part) in path.iter().enumerate() {
            let mut next = Vec::new();
            let mut private = false;
            // Behind a feature that is off, there may be another one of that name.
            hidden = now.iter().any(|(target, _)| matches!(target, Target::Module(inner) if self.partly(*inner, part, &mut HashSet::new())));
            for (target, gates) in &now {
                let Target::Module(inner) = target else {
                    // A variant, or something that a `use` cannot go into.
                    let Target::Entry(..) = target else { return End::Unsure };
                    let found = self.variant(target, part);
                    if found.is_empty() {
                        return End::Unsure;
                    }
                    next.extend(found.into_iter().map(|reach| (reach.target, gates.clone())));
                    continue;
                };
                let found = self.lookup(*inner, part, Seen::All, &mut Vec::new());
                if found.is_empty() {
                    if self.partly(*inner, part, &mut HashSet::new()) {
                        return End::Unsure;
                    }
                    private |= !self.lookup(*inner, part, Seen::Here, &mut Vec::new()).is_empty();
                }
                next.extend(found.into_iter().map(|reach| (reach.target, [gates.as_slice(), &reach.gates].concat())));
            }
            if next.is_empty() {
                return End::Closed { at, private };
            }
            now = next;
        }
        // One way that is open is enough.
        if now.iter().any(|(_, gates)| self.open_to(gates) != Some(false)) {
            return End::Open(Vec::new());
        }
        let mut features = Vec::new();
        now[0].1.iter().filter(|(at, gate)| self.opens(*at, gate) == Some(false)).for_each(|(_, gate)| gate.features(&mut features));
        features.dedup();
        if features.is_empty() || hidden { End::Unsure } else { End::Open(features.into_iter().map(str::to_owned).collect()) }
    }

    /// Whether a module may have a name that was not seen: from a build script,
    /// a file that cannot be parsed, a macro, or a crate that is not here.
    fn partly(&self, at: At, name: &str, seen: &mut HashSet<At>) -> bool {
        if !seen.insert(at) {
            return false;
        }
        let krate = self.get(at.0);
        krate.generated.contains(&at.1) && krate.package.may_write(name)
            || !krate.unread.is_empty()
            || krate.closed.iter().any(|call| facts::stands(&call.mac.tokens, name))
            || self.globs(at).iter().any(|(_, reach)| match &reach.target {
                Target::Module(inner) => self.partly(*inner, name, seen),
                Target::Outside(_) => true,
                _ => false,
            })
    }
}
