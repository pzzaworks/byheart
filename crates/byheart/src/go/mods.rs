//! Where the source of a Go package is: in the module cache by the version that
//! `go.mod` asks for, in `vendor`, in a folder that it is replaced with, or in
//! the Go that is installed. It reads files only: no Go is started.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use semver::Version;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It comes with Go.
    Std,
    /// The code of the project itself, also where a folder stands for a module.
    Own,
    /// A version that others published.
    Taken,
}

/// A module that can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub path: String,
    pub version: String,
    pub dir: PathBuf,
    pub kind: Kind,
    /// Only other modules need it, as `go.mod` says.
    pub indirect: bool,
    /// What `go.mod` puts in its place.
    pub swapped: Option<String>,
}

/// Where an import leads.
pub enum Place {
    Here(PathBuf, Module),
    /// The module is there, but has no such package.
    Without(Module),
    /// `go.mod` asks for this version, which is not on this machine.
    Away(String, String),
    /// No module that `go.mod` names can have it.
    Unknown,
}

/// A module, or the path and the version of one that is not on this machine.
type Held = Result<Module, (String, String)>;

struct Want {
    version: String,
    indirect: bool,
}

struct Swap {
    old: String,
    version: Option<String>,
    new: String,
    to: Option<String>,
    /// The folder that a relative path begins in.
    base: PathBuf,
}

/// The standard library.
pub struct Std {
    pub dir: PathBuf,
    /// `1.27.5`
    pub version: String,
    /// The project asks for a newer one, which is not here.
    pub old: bool,
}

/// What code in a folder can import.
pub struct Env {
    /// The nearest `go.mod`.
    pub file: Option<PathBuf>,
    /// The modules whose code this is, with their folders.
    mains: Vec<(String, PathBuf)>,
    wanted: BTreeMap<String, Want>,
    swaps: Vec<Swap>,
    vendor: Option<PathBuf>,
    cache: Option<PathBuf>,
    std: OnceCell<Option<Std>>,
    /// The Go that the project asks for: `(1, 24)`.
    go: (u32, u32),
    sums: OnceCell<BTreeMap<String, BTreeSet<String>>>,
}

/// What `go env -w` has set.
static SET: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let file = match std::env::var("GOENV").ok().filter(|value| !value.is_empty()) {
        Some(file) => PathBuf::from(file),
        None => {
            let home = std::env::home_dir().unwrap_or_default();
            let own = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            if cfg!(target_os = "macos") { home.join("Library/Application Support/go/env") } else { own.unwrap_or_else(|| home.join(".config")).join("go/env") }
        }
    };
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines().filter_map(|line| line.trim().split_once('=')).map(|(key, value)| (key.to_owned(), value.to_owned())).collect()
});

fn setting(key: &str) -> Option<String> {
    std::env::var(key).ok().or_else(|| SET.get(key).cloned()).filter(|value| !value.is_empty())
}

/// The folder that downloaded modules are kept in.
fn cache() -> Option<PathBuf> {
    let path = setting("GOPATH").and_then(|paths| std::env::split_paths(&paths).next());
    let dir = setting("GOMODCACHE").map(PathBuf::from).or_else(|| Some(path.or_else(|| Some(std::env::home_dir()?.join("go")))?.join("pkg/mod")))?;
    dir.is_dir().then_some(dir)
}

/// The cache writes `!b` for `B`, since some file systems see no difference.
pub fn escaped(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if c.is_ascii_uppercase() {
            out.push('!');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `v1.2.3` as something that can be compared.
pub fn number(version: &str) -> Option<Version> {
    Version::parse(version.strip_prefix('v')?).ok()
}

/// `1.24.3` and `go1.24rc1` as `(1, 24)`.
fn release(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().trim_start_matches("go").split(|c: char| !c.is_ascii_digit());
    Some((parts.next()?.parse().ok()?, parts.next().and_then(|part| part.parse().ok()).unwrap_or(0)))
}

/// The statements of a `go.mod` or a `go.work`: the word that each is about,
/// the words behind it, and the remark.
fn statements(text: &str) -> Vec<(String, Vec<String>, String)> {
    let mut out = Vec::new();
    let mut group: Option<String> = None;
    for line in text.lines() {
        let (code, remark) = line.split_once("//").unwrap_or((line, ""));
        let mut words: Vec<String> = code.split_whitespace().map(|word| word.trim_matches(['"', '`']).to_owned()).collect();
        if words.is_empty() {
            continue;
        }
        match &group {
            Some(_) if words[0] == ")" => group = None,
            Some(about) => out.push((about.clone(), words, remark.trim().to_owned())),
            None if words.last().is_some_and(|word| word == "(") => group = Some(words.swap_remove(0)),
            None => out.push((words.remove(0), words, remark.trim().to_owned())),
        }
    }
    out
}

/// The versions that the text of a `go.mod` asks for.
pub fn required(text: &str) -> BTreeMap<String, String> {
    statements(text).into_iter().filter(|(about, words, _)| about == "require" && words.len() == 2).map(|(_, mut words, _)| (words.swap_remove(0), words.pop().unwrap_or_default())).collect()
}

/// Whether a folder has code of Go in it.
fn code(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| entries.filter_map(Result::ok).any(|entry| entry.file_name().to_string_lossy().ends_with(".go")))
}

/// What is left of an import behind the path of a module.
fn below<'a>(import: &'a str, module: &str) -> Option<&'a str> {
    let rest = import.strip_prefix(module)?;
    if rest.is_empty() { Some(rest) } else { rest.strip_prefix('/') }
}

/// The Go that is installed: the one that is named, the one on the PATH, or one
/// at the usual places.
fn installed() -> Option<PathBuf> {
    let whole = |dir: &PathBuf| dir.join("src/fmt").is_dir();
    if let Some(dir) = setting("GOROOT").map(PathBuf::from).filter(whole) {
        return Some(dir);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let beside = std::env::split_paths(&path).filter_map(|dir| dir.join("go").canonicalize().ok()).filter_map(|go| Some(go.parent()?.parent()?.to_path_buf())).find(whole);
    let home = std::env::home_dir().unwrap_or_default();
    // A version manager has several of them. The newest is taken.
    let several = || {
        let folders = [("sdk", ""), (".asdf/installs/golang", "go"), (".local/share/mise/installs/go", ""), (".goenv/versions", ""), (".gvm/gos", "")];
        let all = folders.iter().filter_map(|(dir, below)| Some((std::fs::read_dir(home.join(dir)).ok()?, *below))).flat_map(|(entries, below)| entries.filter_map(Result::ok).map(move |entry| if below.is_empty() { entry.path() } else { entry.path().join(below) }));
        all.filter(|dir| whole(dir)).max_by_key(|dir| version(dir).and_then(|version| release(&version)))
    };
    let usual = ["/usr/local/go", "/opt/homebrew/opt/go/libexec", "/usr/local/opt/go/libexec", "/usr/lib/go", "/usr/lib/golang", "/usr/share/go", "/snap/go/current"];
    beside.or_else(|| usual.iter().map(PathBuf::from).find(whole)).or_else(several)
}

fn version(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("VERSION")).ok()?;
    Some(text.lines().next()?.trim().strip_prefix("go")?.to_owned())
}

impl Env {
    /// What code in this folder can import.
    pub fn of(folder: &Path) -> Self {
        let mut out = Self { file: None, mains: Vec::new(), wanted: BTreeMap::new(), swaps: Vec::new(), vendor: None, cache: cache(), std: OnceCell::new(), go: (0, 0), sums: OnceCell::new() };
        let Some(dir) = folder.ancestors().find(|dir| dir.join("go.mod").is_file()) else { return out };
        out.file = Some(dir.join("go.mod"));
        let work = match setting("GOWORK") {
            Some(word) if word == "off" => None,
            Some(file) => Some(PathBuf::from(file)),
            None => dir.ancestors().map(|dir| dir.join("go.work")).find(|file| file.is_file()),
        };
        let mut top = dir.to_path_buf();
        if let Some(work) = work
            && let (Ok(text), Some(base)) = (std::fs::read_to_string(&work), work.parent())
        {
            let all = statements(&text);
            let used: Vec<PathBuf> = all.iter().filter(|(about, ..)| about == "use").filter_map(|(_, words, _)| base.join(words.first()?).canonicalize().ok()).collect();
            // A module that the workspace does not name stands for itself.
            if dir.canonicalize().is_ok_and(|dir| used.contains(&dir)) {
                out.swap(&all, base);
                used.iter().filter(|other| *other != dir).for_each(|other| out.module(other));
                top = base.to_path_buf();
            }
        }
        out.module(dir);
        out.vendor = Some(top.join("vendor")).filter(|dir| dir.join("modules.txt").is_file());
        out
    }

    /// Takes in the `go.mod` of a module whose code this is.
    fn module(&mut self, dir: &Path) {
        let text = std::fs::read_to_string(dir.join("go.mod")).unwrap_or_default();
        let all = statements(&text);
        for (about, words, remark) in &all {
            match (about.as_str(), words.as_slice()) {
                ("module", [path, ..]) => self.mains.push((path.clone(), dir.to_path_buf())),
                ("go" | "toolchain", [version, ..]) => self.go = self.go.max(release(version).unwrap_or_default()),
                ("require", [path, version]) => {
                    let indirect = remark.starts_with("indirect");
                    let known = self.wanted.entry(path.clone()).or_insert_with(|| Want { version: version.clone(), indirect });
                    // Of a workspace, the highest version is built.
                    if number(version) > number(&known.version) {
                        known.version.clone_from(version);
                    }
                    known.indirect &= indirect;
                }
                _ => {}
            }
        }
        self.swap(&all, dir);
    }

    fn swap(&mut self, all: &[(String, Vec<String>, String)], base: &Path) {
        for (_, words, _) in all.iter().filter(|(about, ..)| about == "replace") {
            let Some(at) = words.iter().position(|word| word == "=>") else { continue };
            let (Some(old), Some(new)) = (words.first(), words.get(at + 1)) else { continue };
            // What a workspace says comes first, and counts.
            if !self.swaps.iter().any(|swap| swap.old == *old && swap.version.is_none()) {
                self.swaps.push(Swap { old: old.clone(), version: words[1..at].first().cloned(), new: new.clone(), to: words.get(at + 2).cloned(), base: base.to_path_buf() });
            }
        }
    }

    /// The version of Go that the project asks for.
    pub fn asked(&self) -> (u32, u32) {
        self.go
    }

    /// The modules that the project asks for itself, with their versions.
    pub fn direct(&self) -> BTreeMap<String, String> {
        self.wanted.iter().filter(|(_, want)| !want.indirect).map(|(path, want)| (path.clone(), want.version.clone())).collect()
    }

    /// Every module that it needs.
    pub fn wanted(&self) -> impl Iterator<Item = &String> {
        self.wanted.keys()
    }

    pub fn std(&self) -> Option<&Std> {
        self.std.get_or_init(|| {
            let own = installed().and_then(|dir| Some((version(&dir)?, dir)));
            let fits = |version: &str| release(version) >= Some(self.go);
            if let Some((version, dir)) = own.as_ref().filter(|(version, _)| fits(version)) {
                return Some(Std { dir: dir.join("src"), version: version.clone(), old: false });
            }
            // Go downloads a newer one of itself into the cache of modules.
            let newer = std::fs::read_dir(self.cache.as_ref()?.join("golang.org")).into_iter().flatten().filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().starts_with("toolchain@")).map(|entry| entry.path());
            let newer = newer.filter_map(|dir| Some((version(&dir)?, dir))).filter(|(version, _)| fits(version)).min_by_key(|(version, _)| release(version));
            let old = newer.is_none();
            newer.or(own).map(|(version, dir)| Std { dir: dir.join("src"), version, old })
        }).as_ref()
    }

    /// The versions that were downloaded for this project, as `go.sum` has them.
    fn sums(&self) -> &BTreeMap<String, BTreeSet<String>> {
        self.sums.get_or_init(|| {
            let text = self.file.as_ref().and_then(|file| std::fs::read_to_string(file.with_file_name("go.sum")).ok()).unwrap_or_default();
            let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for line in text.lines() {
                let mut words = line.split_whitespace();
                let (Some(path), Some(version)) = (words.next(), words.next()) else { continue };
                // Of most versions only the `go.mod` was read.
                if !version.ends_with("/go.mod") {
                    out.entry(path.to_owned()).or_default().insert(version.to_owned());
                }
            }
            out
        })
    }

    /// The version that is built. An old `go.mod` may name a lower one than
    /// another module needs, and then only that one was downloaded.
    fn built<'v>(&'v self, path: &str, want: &'v str) -> &'v str {
        let known = self.sums().get(path).filter(|versions| !versions.contains(want));
        known.and_then(|versions| versions.iter().filter(|version| number(version) > number(want)).max_by_key(|version| number(version))).map_or(want, String::as_str)
    }

    /// Whether another module may have what this one lacks: `cloud.google.com/go`
    /// is one, and so is `cloud.google.com/go/storage`.
    pub fn nested(&self, module: &str) -> bool {
        let inside = |path: &String| below(path, module).is_some_and(|rest| !rest.is_empty() && !major(rest));
        self.wanted.keys().chain(self.sums().keys()).any(inside) || self.cache.as_ref().is_some_and(|cache| {
            // What was downloaded for another project tells it as well.
            let listed = cache.join("cache/download").join(escaped(module));
            std::fs::read_dir(listed).into_iter().flatten().filter_map(Result::ok).any(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name != "@v" && !major(&name)
            })
        })
    }

    fn kept(&self, path: &str, version: &str) -> Option<PathBuf> {
        let dir = self.cache.as_ref()?.join(format!("{}@{}", escaped(path), escaped(version)));
        dir.is_dir().then_some(dir)
    }

    /// A version of a module that is on this machine.
    pub fn at(&self, path: &str, version: &str) -> Option<Module> {
        Some(Module { path: path.to_owned(), version: version.to_owned(), dir: self.kept(path, version)?, kind: Kind::Taken, indirect: false, swapped: None })
    }

    /// A module that is asked for, or the version of it that is not here.
    fn found(&self, path: &str, want: &str, indirect: bool) -> Held {
        let swap = self.swaps.iter().find(|swap| swap.old == path && swap.version.as_ref().is_none_or(|version| version == want));
        let Some(swap) = swap else {
            let away = || (path.to_owned(), want.to_owned());
            return self.at(path, want).map(|module| Module { indirect, ..module }).ok_or_else(away);
        };
        let (new, to) = (&swap.new, swap.to.clone().unwrap_or_default());
        let local = swap.to.is_none();
        let dir = if local { Some(swap.base.join(new)).filter(|dir| dir.is_dir()) } else { self.kept(new, &to) };
        let dir = dir.ok_or_else(|| (new.clone(), to.clone()))?;
        let version = if local { want.to_owned() } else { to.clone() };
        let swapped = Some(if local { new.clone() } else { format!("{new} {to}") });
        Ok(Module { path: path.to_owned(), version, dir, kind: if local { Kind::Own } else { Kind::Taken }, indirect, swapped })
    }

    /// Whether an import leads to the code of the project itself.
    pub fn owns(&self, import: &str) -> bool {
        self.mains.iter().any(|(path, _)| below(import, path).is_some()) || self.swaps.iter().any(|swap| swap.to.is_none() && below(import, &swap.old).is_some())
    }

    /// Whether code in a folder may import a package. What lies in a folder
    /// `internal` is for the code around that folder, also in other modules.
    pub fn may(&self, folder: &Path, import: &str) -> bool {
        let padded = format!("/{import}/");
        let Some(at) = padded.rfind("/internal/") else { return true };
        // The nearest module is the one that was read last.
        let Some((own, dir)) = self.mains.last().filter(|_| at > 0) else { return false };
        let inside = folder.strip_prefix(dir).unwrap_or(Path::new("")).to_string_lossy().replace('\\', "/");
        below(format!("{own}/{inside}").trim_end_matches('/'), &padded[1..at]).is_some()
    }

    /// The modules that may have a package, the longest path first.
    fn holders(&self, import: &str) -> Vec<Held> {
        let mut out: Vec<(usize, Held)> = Vec::new();
        for (path, dir) in self.mains.iter().filter(|(path, _)| below(import, path).is_some()) {
            out.push((path.len(), Ok(Module { path: path.clone(), version: String::new(), dir: dir.clone(), kind: Kind::Own, indirect: false, swapped: None })));
        }
        for (path, want) in self.wanted.iter().filter(|(path, _)| below(import, path).is_some() && !self.mains.iter().any(|(own, _)| own == *path)) {
            out.push((path.len(), self.found(path, self.built(path, &want.version), want.indirect)));
        }
        out.sort_by_key(|(long, _)| std::cmp::Reverse(*long));
        out.into_iter().map(|(_, module)| module).collect()
    }

    /// Where an import leads, seen from the code of the project.
    pub fn place(&self, import: &str) -> Place {
        let holders = self.holders(import);
        if let Some(dir) = self.vendor.as_ref().map(|vendor| vendor.join(import)).filter(|dir| code(dir)) {
            let known = self.wanted.iter().filter(|(path, _)| below(import, path).is_some()).max_by_key(|(path, _)| path.len());
            if let (Some((path, want)), Some(vendor)) = (known, &self.vendor) {
                return Place::Here(dir, Module { path: path.clone(), version: want.version.clone(), dir: vendor.join(path), kind: Kind::Taken, indirect: want.indirect, swapped: None });
            }
        }
        for module in holders.iter().filter_map(|module| module.as_ref().ok()) {
            let dir = module.dir.join(below(import, &module.path).unwrap_or_default());
            if code(&dir) {
                return Place::Here(dir, module.clone());
            }
        }
        // One that cannot be read may have it.
        if let Some(Err((path, version))) = holders.iter().find(|module| module.is_err()) {
            return Place::Away(path.clone(), version.clone());
        }
        if let Some(Ok(module)) = holders.into_iter().next() {
            return Place::Without(module);
        }
        if let Some(std) = self.std() {
            let named = Module { path: "std".into(), version: std.version.clone(), dir: std.dir.clone(), kind: Kind::Std, indirect: false, swapped: None };
            // What the library itself takes from elsewhere lies in a folder of its own.
            for dir in [std.dir.join(import), std.dir.join("vendor").join(import)] {
                if !import.starts_with("vendor/") && code(&dir) {
                    return Place::Here(dir, named);
                }
            }
            if !dotted(import) {
                return Place::Without(named);
            }
        }
        let listed = self.sums().iter().filter(|(path, _)| below(import, path).is_some()).max_by_key(|(path, _)| path.len());
        if let Some((path, version)) = listed.and_then(|(path, versions)| Some((path, versions.iter().max_by_key(|version| number(version))?))) {
            return match self.at(path, version) {
                Some(module) => {
                    let dir = module.dir.join(below(import, path).unwrap_or_default());
                    let module = Module { indirect: true, ..module };
                    if code(&dir) { Place::Here(dir, module) } else { Place::Without(module) }
                }
                None => Place::Away(path.clone(), version.clone()),
            };
        }
        Place::Unknown
    }

    /// The same package in another major version that the project asks for:
    /// `example.com/shop/v2/cart` for `example.com/shop/cart`.
    pub fn other_major(&self, import: &str) -> Option<String> {
        let bare = |path: &str| {
            let end = path.rfind(['/', '.']).filter(|at| path[at + 1..].strip_prefix('v').is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())));
            end.map_or(path, |at| &path[..at]).to_owned()
        };
        self.wanted.keys().find_map(|path| {
            let base = bare(path);
            let rest = import.strip_prefix(&base)?;
            // What stands between is the other major version, or none.
            let rest = match rest.strip_prefix(['/', '.']) {
                Some(rest) if major(rest.split('/').next().unwrap_or(rest)) => rest.find('/').map_or("", |at| &rest[at..]),
                _ if rest.is_empty() || rest.starts_with('/') => rest,
                _ => return None,
            };
            let found = format!("{path}{rest}");
            (found != import && matches!(self.place(&found), Place::Here(..))).then_some(found)
        })
    }
}

/// Whether the first part of a path has a dot, as that of every module but
/// those of the standard library has.
pub fn dotted(import: &str) -> bool {
    import.split('/').next().is_some_and(|first| first.contains('.'))
}

/// `v2`, as it ends the path of a module.
pub fn major(part: &str) -> bool {
    part.strip_prefix('v').is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_is_read_by_its_statements() {
        let text = "module example.com/app // ours\n\ngo 1.24.1\ntoolchain go1.25rc1\n\nrequire example.com/a v1.2.0\nrequire (\n\t\"example.com/b/v2\" v2.0.1 // indirect\n\t// nothing\n)\nreplace example.com/a v1.2.0 => ../a\n";
        let all = statements(text);
        assert_eq!(all.iter().map(|(about, words, remark)| format!("{about}: {} {remark}", words.join(" ")).trim_end().to_owned()).collect::<Vec<_>>(), ["module: example.com/app ours", "go: 1.24.1", "toolchain: go1.25rc1", "require: example.com/a v1.2.0", "require: example.com/b/v2 v2.0.1 indirect", "replace: example.com/a v1.2.0 => ../a"]);
        assert_eq!(required(text).into_iter().collect::<Vec<_>>(), [("example.com/a".to_owned(), "v1.2.0".to_owned()), ("example.com/b/v2".to_owned(), "v2.0.1".to_owned())]);
        assert_eq!([release("1.24.1"), release("go1.25rc1"), release("1")], [Some((1, 24)), Some((1, 25)), Some((1, 0))]);
    }

    #[test]
    fn paths_are_written_as_the_cache_has_them() {
        assert_eq!(escaped("github.com/BurntSushi/toml"), "github.com/!burnt!sushi/toml");
        assert_eq!([below("a.b/c/d", "a.b/c"), below("a.b/cd", "a.b/c"), below("a.b/c", "a.b/c")], [Some("d"), None, Some("")]);
        assert!(number("v2.0.0+incompatible") > number("v1.9.0") && number("v1.2.3") > number("v1.2.3-0.20240101000000-abcdef012345"));
        assert!([major("v2"), !major("v"), !major("v2x"), !major("vendor"), dotted("a.b/c"), !dotted("net/http")].into_iter().all(|holds| holds));
    }
}
