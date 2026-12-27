//! Reads a package that is not installed: downloads it from the registry where
//! it is published, checks that it is what the registry says, and unpacks it into
//! a folder of byheart's own. The project is not touched, and nothing in the
//! package is ever run. This happens only when somebody asks for it.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::LazyLock;

use anyhow::{Context, bail, ensure};
use regex::{Captures, Regex};
use semver::{Version, VersionReq};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};

use crate::claim::package;
use crate::older::bytes;
use crate::own::above;
use crate::python::plainly;
use crate::{fence, go, look, python, rust};

mod unpack;

use unpack::{Form, LIMITS, Limits, unpack};

/// What a registry says about a package may take so many bytes.
const ABOUT: u64 = 32 << 20;

/// Where packages are published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registry {
    Npm,
    Crates,
    Python,
}

impl Registry {
    const ALL: [Self; 3] = [Self::Npm, Self::Crates, Self::Python];

    /// The word that says which one is meant.
    fn mark(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Crates => "crate",
            Self::Python => "py",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Npm => "registry.npmjs.org",
            Self::Crates => "crates.io",
            Self::Python => "pypi.org",
        }
    }

    /// The only hosts that are ever asked: the one that knows the versions, and
    /// the one that has the files.
    fn hosts(self) -> [&'static str; 2] {
        match self {
            Self::Npm => ["registry.npmjs.org", "registry.npmjs.org"],
            Self::Crates => ["index.crates.io", "static.crates.io"],
            Self::Python => ["pypi.org", "files.pythonhosted.org"],
        }
    }

    /// Whether a package can have this name. It becomes a part of an address and
    /// of a path.
    fn names(self, name: &str) -> bool {
        static NPM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:@[A-Za-z0-9~_-][A-Za-z0-9._~-]*/)?[A-Za-z0-9~_-][A-Za-z0-9._~-]*$").expect("a valid pattern"));
        static CRATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9_-]*$").expect("a valid pattern"));
        static PYTHON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$").expect("a valid pattern"));
        name.len() <= 214 && !name.contains("..") && match self { Self::Npm => &NPM, Self::Crates => &CRATE, Self::Python => &PYTHON }.is_match(name)
    }

    /// The one that a project takes its packages from, when it is only one.
    fn of(folder: &Path) -> Option<Self> {
        let has = |dir: &Path, registry: Self| match registry {
            Self::Npm => dir.join("package.json").is_file(),
            Self::Crates => dir.join("Cargo.toml").is_file(),
            Self::Python => ["pyproject.toml", "requirements.txt", "setup.py", "Pipfile"].iter().any(|file| dir.join(file).is_file()),
        };
        let mut found = above(folder, "a").map(|dir| Self::ALL.into_iter().filter(|one| has(&dir, *one)).collect::<Vec<_>>()).find(|found| !found.is_empty())?;
        found.pop().filter(|_| found.is_empty())
    }
}

fn is_version(text: &str) -> bool {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.+!_-]{0,99}$").expect("a valid pattern"));
    VERSION.is_match(text) && !text.contains("..")
}

/// `crate:tokio::sync@1.40.0`
#[derive(Debug, PartialEq, Eq)]
struct Wish {
    registry: Registry,
    name: String,
    /// The name with what was asked for inside of it: `tokio::sync`.
    path: String,
    version: Option<String>,
}

fn wish(folder: &Path, asked: &str) -> anyhow::Result<Wish> {
    let marked = Registry::ALL.into_iter().find_map(|one| Some((one, asked.strip_prefix(one.mark())?.strip_prefix(':')?)));
    let rest = marked.map_or(asked, |(_, rest)| rest);
    // The first `@` may be that of a scope.
    let (path, version) = match rest.rfind('@').filter(|at| *at > 0) {
        Some(at) => (&rest[..at], Some(rest[at + 1..].to_owned())),
        None => (rest, None),
    };
    let path = path.trim_end_matches('/');
    let said = || if path.starts_with('@') { Some(Registry::Npm) } else if path.contains("::") { Some(Registry::Crates) } else { Registry::of(folder) };
    let Some(registry) = marked.map(|(one, _)| one).or_else(said) else {
        bail!("say which registry has {path}: byheart look npm:{rest} --fetch, or crate:{rest}, or py:{rest}");
    };
    let name = match registry {
        Registry::Npm => package(path).unwrap_or_default(),
        Registry::Crates => path.split("::").next().unwrap_or_default(),
        Registry::Python => path,
    };
    ensure!(registry.names(name) && !path.contains(".."), "`{path}` cannot be the name of a package on {}", registry.title());
    ensure!(version.as_deref().is_none_or(is_version), "`{}` cannot be a version", version.unwrap_or_default());
    Ok(Wish { registry, name: name.to_owned(), path: path.to_owned(), version })
}

/// A package that was downloaded to be read, for the answers about it.
pub struct Fetched {
    /// The folder of the project that asks, which does not have it.
    pub folder: PathBuf,
    /// What to say first: that it is not installed, and where it comes from.
    pub note: String,
    /// `npm:` or what stands for another registry, with the name behind it.
    named: String,
    version: String,
}

/// What comes after an answer about it, where others say to write the code.
pub const ENOUGH: &str = "\n// Read from a copy of the published package. Code here can use it once the project has installed this version. What stands above is as the package declares it, so there is no need to open the copy to confirm this.\n";

/// The text of an answer. One about a copy has to say how to find that again.
pub fn retold(text: String, copy: Option<&Fetched>, called: &str) -> String {
    match copy {
        Some(copy) => copy.told(&text, called),
        None => text,
    }
}

/// Says that a name may still be there: a copy comes without the packages that
/// it hands on. None when there are no such packages.
pub fn elsewhere(lost: &BTreeSet<String>, mark: &str) -> Option<String> {
    let first = lost.first()?;
    let more = lost.len().saturating_sub(6);
    Some(format!(". It may come from a package that is handed on whole and is not here: {}{}. To see one: byheart look {mark}:{first} --fetch", lost.iter().take(6).map(String::as_str).collect::<Vec<_>>().join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }))
}

impl Fetched {
    /// Turns each command for more into one that finds the copy again. `called`
    /// is what code calls the package.
    fn told(&self, text: &str, called: &str) -> String {
        static AGAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"byheart look (?:npm:|crate:|py:)?([\w@/.:~+-]*\w)").expect("a valid pattern"));
        let name = self.named.split_once(':').map_or(self.named.as_str(), |(_, name)| name);
        let inside = |path: &str| [name, called].iter().find_map(|own| path.strip_prefix(own).filter(|rest| rest.is_empty() || rest.starts_with(['/', ':', '.'])).map(str::to_owned));
        AGAIN.replace_all(text, |hit: &Captures| inside(&hit[1]).map_or_else(|| hit[0].to_owned(), |rest| format!("byheart look {}{rest}@{} --fetch", self.named, self.version))).into_owned()
    }
}

/// What a registry offers for one version.
#[derive(Debug)]
struct Release {
    version: String,
    url: String,
    form: Form,
    hash: Hash,
}

#[derive(Debug, PartialEq, Eq)]
enum Hash {
    Sha256(Vec<u8>),
    Sha512(Vec<u8>),
}

impl Hash {
    fn fits(&self, archive: &[u8]) -> bool {
        match self {
            Self::Sha256(want) => Sha256::digest(archive).as_slice() == want.as_slice(),
            Self::Sha512(want) => Sha512::digest(archive).as_slice() == want.as_slice(),
        }
    }

    fn hex(text: &str) -> Option<Self> {
        let bytes: Option<Vec<u8>> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect();
        bytes.filter(|bytes| bytes.len() == 32).map(Self::Sha256)
    }

    /// `sha512-...`, as npm writes it.
    fn sri(text: &str) -> Option<Self> {
        text.split_whitespace().find_map(|one| bytes(one.strip_prefix("sha512-")?)).filter(|bytes| bytes.len() == 64).map(Self::Sha512)
    }
}

/// Gets what an address has, up to so many bytes. None is there when the
/// registry does not know it.
type Get<'a> = &'a dyn Fn(&str, u64) -> anyhow::Result<Option<Vec<u8>>>;

struct Client<'a> {
    registry: Registry,
    get: Get<'a>,
    /// The folder with all copies.
    cache: PathBuf,
    limits: Limits,
}

impl Client<'_> {
    /// Asks one of the hosts of this registry, and no other one.
    fn ask(&self, url: &str, most: u64) -> anyhow::Result<Option<Vec<u8>>> {
        ensure!(is_official(self.registry, url), "{} names an address that is not its own, which is not opened: {url:?}", self.registry.title());
        (self.get)(url, most)
    }

    fn json(&self, url: &str) -> anyhow::Result<Option<Value>> {
        let Some(text) = self.ask(url, ABOUT)? else { return Ok(None) };
        Ok(Some(serde_json::from_slice(&text).with_context(|| format!("{} gave an answer that cannot be read", self.registry.title()))?))
    }

    /// The release of a version, or the newest one.
    fn release(&self, name: &str, version: Option<&str>) -> anyhow::Result<Option<Release>> {
        let [about, _] = self.registry.hosts();
        match self.registry {
            Registry::Npm => {
                let Some(found) = self.json(&format!("https://{about}/{}/{}", name.replace('/', "%2F"), encoded(version.unwrap_or("latest"))))? else { return Ok(None) };
                let dist = &found["dist"];
                let hash = dist["integrity"].as_str().and_then(Hash::sri).with_context(|| format!("the registry has no sha512 for this version of {name}, so it cannot be checked"))?;
                let url = dist["tarball"].as_str().unwrap_or_default().replacen("http://", "https://", 1);
                Ok(Some(Release { version: found["version"].as_str().unwrap_or_default().to_owned(), url, form: Form::Tar, hash }))
            }
            Registry::Crates => {
                // Code writes `_` where the name of the crate may have `-`.
                let ways = BTreeSet::from([name.to_owned(), name.replace('_', "-"), name.replace('-', "_")]);
                let mut found = None;
                for name in std::iter::once(name).chain(ways.iter().map(String::as_str).filter(|way| *way != name)) {
                    found = self.ask(&format!("https://{about}/{}", shelf(name)), ABOUT)?;
                    if found.is_some() {
                        break;
                    }
                }
                let Some(text) = found else { return Ok(None) };
                let text = String::from_utf8(text).context("the index of crates.io cannot be read")?;
                let all: Vec<Value> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
                let Some(found) = newest(&all, version) else { return Ok(None) };
                let (name, version) = (found["name"].as_str().unwrap_or(name), found["vers"].as_str().unwrap_or_default());
                ensure!(self.registry.names(name), "the index of crates.io has a name that is not safe");
                let hash = found["cksum"].as_str().and_then(Hash::hex).context("the index of crates.io has no checksum for it, so it cannot be checked")?;
                Ok(Some(Release { version: version.to_owned(), url: format!("https://{}/crates/{name}/{name}-{}.crate", self.registry.hosts()[1], encoded(version)), form: Form::Tar, hash }))
            }
            Registry::Python => {
                let of = version.map(|version| format!("/{}", encoded(version))).unwrap_or_default();
                let Some(found) = self.json(&format!("https://{about}/pypi/{}{of}/json", plainly(name)))? else { return Ok(None) };
                let files = found["urls"].as_array().map(Vec::as_slice).unwrap_or_default();
                let file = self.file(files).with_context(|| format!("{name} has no file on pypi.org that is small enough and of a kind that is read here"))?;
                let hash = file["digests"]["sha256"].as_str().and_then(Hash::hex).context("pypi.org has no sha256 for it, so it cannot be checked")?;
                Ok(Some(Release { version: found["info"]["version"].as_str().unwrap_or_default().to_owned(), url: file["url"].as_str().unwrap_or_default().to_owned(), form: form(file).unwrap_or(Form::Tar), hash }))
            }
        }
    }

    /// Of the files of a release the one that says the most in the fewest bytes:
    /// a wheel for every system, then the smallest for one, then the source.
    fn file<'v>(&self, files: &'v [Value]) -> Option<&'v Value> {
        let size = |file: &Value| file["size"].as_u64().unwrap_or(0);
        let rank = |file: &Value| match form(file) {
            Some(Form::Zip { folder: false }) => u8::from(!file["filename"].as_str().unwrap_or_default().ends_with("-none-any.whl")),
            _ => 2,
        };
        files.iter().filter(|file| form(file).is_some() && size(file) <= self.limits.packed).min_by_key(|file| (rank(file), size(file)))
    }

    /// The folder with a copy of a package, which is downloaded if it is not there
    /// yet, and the version of that. None when the registry does not have it.
    fn copy(&self, name: &str, version: Option<&str>) -> anyhow::Result<Option<(PathBuf, String)>> {
        let place = |version: &str| self.cache.join(self.registry.mark()).join(format!("{}@{version}", if self.registry == Registry::Python { plainly(name) } else { name.replace('/', "+") }));
        if let Some(version) = version.filter(|version| place(version).is_dir()) {
            return Ok(Some((place(version), version.to_owned())));
        }
        let Some(release) = self.release(name, version)? else { return Ok(None) };
        ensure!(is_version(&release.version), "{} gave a version that is not safe: {:?}", self.registry.title(), release.version);
        let to = place(&release.version);
        if !to.is_dir() {
            let what = format!("{name} {}", release.version);
            let archive = self.ask(&release.url, self.limits.packed)?.with_context(|| format!("the file of {what} is gone from {}", self.registry.title()))?;
            ensure!(release.hash.fits(&archive), "the file of {what} is not the one that {} has a checksum for, so it was thrown away", self.registry.title());
            self.keep(name, &release, &archive, &to).with_context(|| format!("{what} was not kept"))?;
        }
        Ok(Some((to, release.version)))
    }

    /// Unpacks an archive beside its place, and moves it there when all is well.
    fn keep(&self, name: &str, release: &Release, archive: &[u8], to: &Path) -> anyhow::Result<()> {
        let shelf = to.parent().context("a copy has a folder")?;
        std::fs::create_dir_all(shelf)?;
        let place = tempfile::Builder::new().prefix(".new-").tempdir_in(shelf)?;
        let own = match self.registry {
            Registry::Npm => place.path().join("node_modules").join(name),
            Registry::Crates | Registry::Python => place.path().to_path_buf(),
        };
        std::fs::create_dir_all(&own)?;
        unpack(archive, release.form, &own, self.limits).with_context(|| format!("{} was refused", release.url.rsplit('/').next().unwrap_or_default()))?;
        if self.registry == Registry::Python && release.form != (Form::Zip { folder: false }) {
            python::settle(&own, name, &release.version)?;
        }
        let new = place.keep();
        // Another one may have been faster with the same.
        if std::fs::rename(&new, to).is_err() {
            std::fs::remove_dir_all(&new)?;
            ensure!(to.is_dir(), "{} cannot be written", to.display());
        }
        Ok(())
    }
}

/// Whether an address is on one of the hosts of a registry, and nothing but that.
fn is_official(registry: Registry, url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|rest| rest.split_once('/')) else { return false };
    registry.hosts().contains(&host) && !path.contains("..") && path.chars().all(|c| c.is_ascii_alphanumeric() || "/@%._~+-".contains(c))
}

/// A name or a version as a part of an address.
fn encoded(text: &str) -> String {
    text.replace('+', "%2B").replace('!', "%21")
}

/// Where the index of crates.io has a crate: `to/ki/tokio`.
fn shelf(name: &str) -> String {
    let name = name.to_lowercase();
    match name.len() {
        1 | 2 => format!("{}/{name}", name.len()),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

/// The version that was asked for, or the newest that fits: `1` and `1.40` stand
/// for all that begin so. One that was taken back has to be asked for by name.
fn newest<'a>(all: &'a [Value], version: Option<&str>) -> Option<&'a Value> {
    let number = |one: &Value| Version::parse(one["vers"].as_str()?).ok();
    if let Some(found) = version.and_then(|version| all.iter().find(|one| one["vers"] == version)) {
        return Some(found);
    }
    let range = version.map(|version| VersionReq::parse(&format!("~{version}")));
    let fits = |version: &Version| match &range {
        Some(range) => range.as_ref().is_ok_and(|range| range.matches(version)),
        None => version.pre.is_empty(),
    };
    let known = all.iter().filter(|one| one["yanked"] != true).filter_map(|one| Some((number(one)?, one)));
    known.filter(|(version, _)| fits(version)).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, one)| one)
}

/// How a file on pypi.org is packed, if it can be read.
fn form(file: &Value) -> Option<Form> {
    let name = file["filename"].as_str()?;
    match file["packagetype"].as_str()? {
        "bdist_wheel" if name.ends_with(".whl") => Some(Form::Zip { folder: false }),
        "sdist" if name.ends_with(".tar.gz") => Some(Form::Tar),
        "sdist" if name.ends_with(".zip") => Some(Form::Zip { folder: true }),
        _ => None,
    }
}

/// Opens an address with curl, which every system has. Only `https` is spoken,
/// and nothing that leads elsewhere is followed.
fn curl(url: &str, most: u64) -> anyhow::Result<Option<Vec<u8>>> {
    let size = most.to_string();
    let agent = concat!("byheart/", env!("CARGO_PKG_VERSION"));
    let fixed = ["-q", "-s", "--globoff", "--proto", "=https", "--tlsv1.2", "--max-redirs", "0", "--connect-timeout", "10", "--max-time", "50", "-A", agent, "-w", "%{http_code}"];
    let mut run = Command::new("curl").args(fixed).args(["--max-filesize", &size, "--url", url]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("curl is needed to download it")?;
    let mut out = Vec::new();
    // The status comes behind the last byte, in three digits.
    let read = run.stdout.take().context("curl has an output")?.take(most + 4).read_to_end(&mut out);
    let large = out.len() as u64 > most + 3;
    if large {
        run.kill()?;
    }
    let done = run.wait()?;
    read?;
    let host = url.split('/').nth(2).unwrap_or_default();
    ensure!(!large && done.code() != Some(63), "{host} has a file of more than {} MB, which is too large to look at", most >> 20);
    ensure!(done.code() != Some(28), "{host} took too long");
    ensure!(done.success(), "{host} could not be reached safely (curl ended with {})", done.code().unwrap_or(-1));
    let status = out.split_off(out.len().saturating_sub(3));
    match status.as_slice() {
        b"200" => Ok(Some(out)),
        b"404" | b"410" => Ok(None),
        [b'3', ..] => bail!("{host} leads to another address, which is not followed"),
        other => bail!("{host} answered {}", String::from_utf8_lossy(other)),
    }
}

/// The folder where copies are kept. It can be deleted at any time.
fn cache() -> anyhow::Result<PathBuf> {
    let from = |key: &str| std::env::var_os(key).map(PathBuf::from).filter(|dir| dir.is_absolute());
    let home = || std::env::home_dir().filter(|home| home.is_absolute());
    let system = if cfg!(windows) { from("LOCALAPPDATA") } else { home().map(|home| home.join(if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })) };
    Ok(from("XDG_CACHE_HOME").or(system).context("there is no home folder to keep it in")?.join("byheart"))
}

/// The version of a package that the project has, and whether it is installed.
fn installed(folder: &Path, wish: &Wish) -> Option<(String, bool)> {
    match wish.registry {
        Registry::Npm => look::version(folder, &wish.name).map(|version| (version, true)),
        Registry::Crates => rust::version(folder, &wish.name),
        Registry::Python => python::version(folder, &wish.path).map(|version| (version, true)),
    }
}

/// The command with `--fetch`. What the project has installed is read from there,
/// without the network.
pub fn look(folder: &Path, asked: &str, wanted: &[String]) -> anyhow::Result<ExitCode> {
    // Go keeps what it downloads where it can be read, so that is its own work.
    // The answer says how when it is not there.
    if asked.starts_with("go:") || go::is_path(asked) {
        return look::look(folder, asked, wanted);
    }
    let wish = wish(folder, asked)?;
    let own = installed(folder, &wish);
    let mark = wish.registry.mark();
    if let Some((version, true)) = &own
        && wish.version.as_ref().is_none_or(|asked| asked == version)
    {
        return look::look(folder, &format!("{mark}:{}", wish.path), wanted);
    }
    // Where the project is locked to a version that is not here, that is the one.
    let version = wish.version.as_deref().or(own.as_ref().map(|(version, _)| version.as_str()));
    let client = Client { registry: wish.registry, get: &curl, cache: cache()?, limits: LIMITS };
    let mut found = client.copy(&wish.name, version)?.map(|found| (wish.name.clone(), found));
    // `rich.console` is a module of `rich`, unless a package has that name.
    if found.is_none() && wish.registry == Registry::Python
        && let Some((first, _)) = wish.name.split_once('.')
    {
        found = client.copy(first, version)?.map(|found| (first.to_owned(), found));
    }
    let title = wish.registry.title();
    let Some((name, (dir, version))) = found else { 
        let whole = version.is_none_or(|version| version.matches('.').count() > 1);
        bail!("{title} has no {}{}{}", wish.name, version.map(|version| format!(" {version}")).unwrap_or_default(), if whole { "" } else { ". Ask for a whole version, as in 1.2.3, or for none to get the newest" })
    };
    let note = match own {
        Some((own, true)) => format!("NOT the version of this project, which has {own} installed: this is a copy of {version} from {title}, only to be read\n"),
        Some((own, false)) if own == version => format!("NOT installed here: the project is locked to this version but has not downloaded it. This is a copy from {title}, only to be read\n"),
        Some((own, false)) => format!("NOT the version of this project, which is locked to {own}: this is a copy of {version} from {title}, only to be read\n"),
        None => format!("NOT installed in this project: this is a copy from {title}, only to be read\n"),
    };
    let copy = Fetched { folder: folder.to_path_buf(), note, named: format!("{mark}:{name}"), version };
    // Nobody here chose to install it, so it does not get to name files of this machine.
    let _fence = fence::around(&dir)?;
    match wish.registry {
        Registry::Npm => look::fetched(&dir, &name, &wish.path, wanted, copy),
        Registry::Crates => rust::fetched(&dir, &wish.path, copy).map(|reader| reader.look(wanted, "")),
        Registry::Python => python::fetched(&dir, &wish.path, copy).map(|reader| reader.look(wanted, "")),
    }
}

/// How to see a package that is not installed, for the answer that says so. The
/// name may be one that no registry can have.
pub fn hint(folder: &Path, asked: &str) -> String {
    let bare = Registry::ALL.into_iter().find_map(|one| asked.strip_prefix(one.mark())?.strip_prefix(':')).unwrap_or(asked);
    match wish(folder, asked) {
        Ok(wish) => format!(". To read it from {} without installing it: byheart look {}:{bare} --fetch", wish.registry.title(), wish.registry.mark()),
        Err(_) if wish(folder, &format!("npm:{asked}")).is_ok() => format!(". To read it from its registry without installing it: byheart look npm:{asked} --fetch, or crate:{asked}, or py:{asked}"),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use serde_json::json;
    use tempfile::TempDir;

    use super::unpack::made::{self, Entry, file};
    use super::*;

    const TARBALL: &str = "https://registry.npmjs.org/@example-org/shop/-/shop-2.1.0.tgz";
    const ABOUT_SHOP: &str = "https://registry.npmjs.org/@example-org%2Fshop/2.1.0";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn sri(bytes: &[u8]) -> String {
        const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let digit = |three: &[u8], at: usize| {
            let all = three.iter().chain(&[0, 0]).take(3).fold(0usize, |all, byte| (all << 8) | usize::from(*byte));
            if at > three.len() { '=' } else { char::from(DIGITS[(all >> (18 - 6 * at)) & 63]) }
        };
        format!("sha512-{}", Sha512::digest(bytes).chunks(3).flat_map(|three| (0..4).map(move |at| digit(three, at))).collect::<String>())
    }

    /// A registry that is not there: what each address has, and what was asked.
    #[derive(Default)]
    struct Shelves {
        has: BTreeMap<String, Vec<u8>>,
        asked: RefCell<Vec<String>>,
    }

    impl Shelves {
        fn with(mut self, url: &str, bytes: impl Into<Vec<u8>>) -> Self {
            self.has.insert(url.to_owned(), bytes.into());
            self
        }

        /// One npm package that is all right, but for what a test makes of it.
        fn shop(tarball: &str, archive: &[u8], said: &str) -> Self {
            let about = json!({ "name": "@example-org/shop", "version": "2.1.0", "dist": { "tarball": tarball, "integrity": said } }).to_string();
            Self::default().with(ABOUT_SHOP, about.clone()).with("https://registry.npmjs.org/@example-org%2Fshop/latest", about).with(tarball, archive)
        }

        fn copy(&self, registry: Registry, cache: &TempDir, name: &str, version: Option<&str>) -> Result<Option<(PathBuf, String)>, String> {
            let get = |url: &str, _: u64| -> anyhow::Result<Option<Vec<u8>>> {
                self.asked.borrow_mut().push(url.to_owned());
                Ok(self.has.get(url).cloned())
            };
            let limits = Limits { packed: 10_000, unpacked: 20_000, files: 20 };
            let done = Client { registry, get: &get, cache: cache.path().to_path_buf(), limits }.copy(name, version).map_err(|why| format!("{why:#}"));
            if done.is_err() {
                let left = ignore::WalkBuilder::new(cache.path()).standard_filters(false).build().filter_map(Result::ok).filter(|entry| entry.path().is_file()).count();
                assert_eq!(left, 0, "something was left behind");
            }
            done
        }
    }

    fn tarball() -> Vec<u8> {
        made::tar(&[file("package/package.json", r#"{ "name": "@example-org/shop", "version": "2.1.0" }"#), file("package/index.d.ts", "export declare const one: 1;\n")])
    }

    #[test]
    fn a_package_is_downloaded_once_and_kept() {
        let (cache, archive) = (tempfile::tempdir().unwrap(), tarball());
        let shelves = Shelves::shop(TARBALL, &archive, &sri(&archive));
        let (dir, version) = shelves.copy(Registry::Npm, &cache, "@example-org/shop", None).unwrap().unwrap();
        assert_eq!((version.as_str(), dir.strip_prefix(cache.path()).unwrap()), ("2.1.0", Path::new("npm/@example-org+shop@2.1.0")));
        assert!(dir.join("node_modules/@example-org/shop/index.d.ts").is_file());
        assert_eq!(*shelves.asked.borrow(), ["https://registry.npmjs.org/@example-org%2Fshop/latest", TARBALL]);
        // A version that is already here needs no network at all.
        assert_eq!(Shelves::default().copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap().unwrap().0, dir);
        assert_eq!(Shelves::default().copy(Registry::Npm, &cache, "@example-org/shop", Some("2.2.0")), Ok(None));
    }

    #[test]
    fn a_file_with_another_checksum_is_thrown_away() {
        let (cache, archive) = (tempfile::tempdir().unwrap(), tarball());
        let why = Shelves::shop(TARBALL, &archive, &sri(b"other")).copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap_err();
        assert!(why.contains("is not the one that registry.npmjs.org has a checksum for"), "{why}");
        for said in ["", "sha1-2jmj7l5rSw0yVb/vlWAYkK/YBwk=", "sha512-AAAA"] {
            let why = Shelves::shop(TARBALL, &archive, said).copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap_err();
            assert!(why.contains("has no sha512"), "{why}");
        }
    }

    #[test]
    fn only_the_hosts_of_the_registry_are_asked() {
        let (cache, archive) = (tempfile::tempdir().unwrap(), tarball());
        for url in ["https://example.com/shop.tgz", "https://registry.npmjs.org.example.com/shop.tgz", "https://registry.npmjs.org@example.com/shop.tgz", "https://registry.npmjs.org:8443/shop.tgz", "https://static.crates.io/shop.tgz", "file:///etc/passwd", "https://registry.npmjs.org/../shop.tgz", "https://registry.npmjs.org/shop.tgz?to=1", "--output=x", ""] {
            let shelves = Shelves::shop(url, &archive, &sri(&archive));
            let why = shelves.copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap_err();
            assert!(why.contains("an address that is not its own"), "{url}: {why}");
            assert_eq!(*shelves.asked.borrow(), [ABOUT_SHOP], "{url} was opened");
        }
        // The oldest packages were listed before there was only https.
        let shelves = Shelves::shop(TARBALL, &archive, &sri(&archive)).with(ABOUT_SHOP, json!({ "version": "2.1.0", "dist": { "tarball": TARBALL.replace("https", "http"), "integrity": sri(&archive) } }).to_string());
        assert!(shelves.copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap().is_some());
    }

    #[test]
    fn an_archive_that_is_not_safe_leaves_nothing_behind() {
        let link = Entry { name: "package/link", text: "", kind: b'2', mode: 0 };
        let large = "x".repeat(30_000);
        for (entry, want) in [(link, "link"), (file("package/../../../out", "bad"), "outside of its folder"), (file("/tmp/byheart-out", "bad"), "outside of its folder"), (file("package/large", &large), "too large")] {
            let (cache, archive) = (tempfile::tempdir().unwrap(), made::tar(&[file("package/index.js", "one"), entry]));
            let why = Shelves::shop(TARBALL, &archive, &sri(&archive)).copy(Registry::Npm, &cache, "@example-org/shop", Some("2.1.0")).unwrap_err();
            assert!(why.contains("shop-2.1.0.tgz was refused") && why.contains(want), "{why}");
        }
    }

    #[test]
    fn a_version_that_would_leave_the_folder_is_refused() {
        let (cache, archive) = (tempfile::tempdir().unwrap(), tarball());
        let shelves = Shelves::shop(TARBALL, &archive, &sri(&archive)).with("https://registry.npmjs.org/shop/latest", json!({ "version": "../../out", "dist": { "tarball": TARBALL, "integrity": sri(&archive) } }).to_string());
        assert!(shelves.copy(Registry::Npm, &cache, "shop", None).unwrap_err().contains("a version that is not safe"));
    }

    #[test]
    fn crates_come_from_the_index_with_their_checksum() {
        let (cache, archive) = (tempfile::tempdir().unwrap(), made::tar(&[file("parcel-core-1.4.0/Cargo.toml", "[package]\n")]));
        let line = |version: &str, yanked: bool| json!({ "name": "parcel-core", "vers": version, "cksum": hex(&Sha256::digest(&archive)), "yanked": yanked }).to_string();
        let index = [line("1.4.0", false), line("1.10.0", true), line("2.0.0-rc.1", false), line("0.9.0", false)].join("\n");
        let shelves = Shelves::default().with("https://index.crates.io/pa/rc/parcel-core", index).with("https://static.crates.io/crates/parcel-core/parcel-core-1.4.0.crate", archive.clone());
        for asked in [None, Some("1"), Some("1.4"), Some("1.4.0")] {
            let (dir, version) = shelves.copy(Registry::Crates, &cache, "parcel_core", asked).unwrap().unwrap();
            assert_eq!(version, "1.4.0");
            assert!(dir.join("Cargo.toml").is_file());
        }
        assert_eq!(shelves.copy(Registry::Crates, &cache, "parcel-core", Some("3")), Ok(None));
        assert_eq!([shelf("a"), shelf("ab"), shelf("abc"), shelf("Abcd")], ["1/a", "2/ab", "3/a/abc", "ab/cd/abcd"]);
    }

    #[test]
    fn python_packages_come_as_wheels_or_as_their_source() {
        let wheel = made::zip(&[file("tiny/__init__.py", "x = 1\n"), file("tiny-2.0.dist-info/METADATA", "Name: tiny\n")]);
        let source = made::tar(&[file("tiny-2.0/PKG-INFO", "Name: tiny\nVersion: 2.0\n"), file("tiny-2.0/setup.py", "raise SystemExit\n"), file("tiny-2.0/src/tiny/__init__.py", "x = 1\n"), file("tiny-2.0/tests/__init__.py", "")]);
        let host = "https://files.pythonhosted.org/packages";
        let one = |kind: &str, name: &str, bytes: &[u8]| json!({ "packagetype": kind, "filename": name, "url": format!("{host}/{name}"), "size": bytes.len(), "digests": { "sha256": hex(&Sha256::digest(bytes)) } });
        let about = |files: &[Value]| json!({ "info": { "version": "2.0" }, "urls": files }).to_string();
        let large = json!({ "packagetype": "bdist_wheel", "filename": "tiny-2.0-py3-none-any.whl", "url": "", "size": 99_999, "digests": {} });
        let fits = one("bdist_wheel", "tiny-2.0-cp313-cp313-macosx.whl", &wheel);
        let shelves = |files: &[Value]| Shelves::default().with("https://pypi.org/pypi/my-tiny/2.0/json", about(files)).with(&format!("{host}/tiny-2.0-cp313-cp313-macosx.whl"), wheel.clone()).with(&format!("{host}/tiny-2.0.tar.gz"), source.clone());
        let cache = tempfile::tempdir().unwrap();
        let (dir, _) = shelves(&[large.clone(), one("sdist", "tiny-2.0.tar.gz", &source), fits]).copy(Registry::Python, &cache, "My_Tiny", Some("2.0")).unwrap().unwrap();
        assert!(dir.ends_with("py/my-tiny@2.0") && dir.join("tiny/__init__.py").is_file());
        let cache = tempfile::tempdir().unwrap();
        let (dir, _) = shelves(&[large.clone(), one("sdist", "tiny-2.0.tar.gz", &source)]).copy(Registry::Python, &cache, "My_Tiny", Some("2.0")).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("src/My_Tiny-2.0.dist-info/RECORD")).unwrap(), "tiny/__init__.py,,\n");
        let cache = tempfile::tempdir().unwrap();
        assert!(shelves(&[large]).copy(Registry::Python, &cache, "My_Tiny", Some("2.0")).unwrap_err().contains("small enough"));
    }

    #[test]
    fn what_is_asked_for_is_understood_before_it_becomes_an_address() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("app")).unwrap();
        std::fs::write(project.path().join("package.json"), "{}").unwrap();
        std::fs::write(project.path().join("app/Cargo.toml"), "").unwrap();
        let ask = |folder: &str, asked: &str| wish(&project.path().join(folder), asked).map(|wish| (wish.registry, wish.name, wish.path, wish.version.unwrap_or_default())).map_err(|why| why.to_string());
        let want = |registry: Registry, name: &str, path: &str, version: &str| Ok((registry, name.to_owned(), path.to_owned(), version.to_owned()));
        assert_eq!(ask("", "msw/node@2.1.0"), want(Registry::Npm, "msw", "msw/node", "2.1.0"));
        assert_eq!(ask("app", "@example-org/shop"), want(Registry::Npm, "@example-org/shop", "@example-org/shop", ""));
        assert_eq!(ask("app", "parcel@1"), want(Registry::Crates, "parcel", "parcel", "1"));
        assert_eq!(ask("", "tokio::sync@1.40.0"), want(Registry::Crates, "tokio", "tokio::sync", "1.40.0"));
        assert_eq!(ask("", "py:rich.console@14.0.0"), want(Registry::Python, "rich.console", "rich.console", "14.0.0"));
        for bad in ["npm:..", "npm:../x", "npm:a/../b?c", "npm:@a", "crate:a.b", "crate:a/b", "crate:-x", "py:a/b", "py:.a", "py:a..b", "npm:a@", "npm:a@../1", "npm:a@1/2", "npm:a@1 2", "crate:a@1?x", "npm:a%2F..", "npm:"] {
            assert!(ask("", bad).is_err(), "{bad}: {:?}", ask("", bad));
        }
        // Two kinds of packages in one folder leave it open which one is meant.
        std::fs::write(project.path().join("Cargo.toml"), "").unwrap();
        assert!(ask("", "parcel").unwrap_err().contains("byheart look npm:parcel --fetch, or crate:parcel, or py:parcel"));
    }

    #[test]
    fn commands_in_an_answer_lead_back_to_the_copy() {
        let copy = Fetched { folder: PathBuf::new(), note: String::new(), named: "py:pillow".into(), version: "11.0.0".into() };
        assert_eq!(copy.told("`byheart look PIL.Image <names>`, byheart look PIL, byheart look PILOT x, byheart look npm:other", "PIL"), "`byheart look py:pillow.Image@11.0.0 --fetch <names>`, byheart look py:pillow@11.0.0 --fetch, byheart look PILOT x, byheart look npm:other");
    }
}
