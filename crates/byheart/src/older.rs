//! The version of a package from before an upgrade: which one it was, and
//! where this machine still has it. Nothing is loaded from the network.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use agent_sessions::hook::project;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::cargo::Lock;
use crate::claim::Language;
use crate::exports::{manifest, plain};
use crate::go::required;
use crate::python::plainly;

/// The files that say which version was chosen.
pub const LOCKS: [&str; 11] = ["package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock", "Cargo.lock", "uv.lock", "poetry.lock", "pdm.lock", "requirements.txt", "go.mod"];
/// So many changes of a lock file are looked at.
const COMMITS: &str = "40";

/// Whose packages a lock file is about.
pub fn whose(lock: &str) -> Language {
    match lock {
        "Cargo.lock" => Language::Rust,
        "go.mod" => Language::Go,
        "uv.lock" | "poetry.lock" | "pdm.lock" | "requirements.txt" => Language::Python,
        _ => Language::Script,
    }
}

/// The versions of a package that the text of a lock file has.
pub fn locked(file: &str, text: &str, name: &str) -> Vec<String> {
    let all = |pattern: String| -> Vec<String> {
        let pattern = Regex::new(&pattern).expect("a valid pattern");
        pattern.captures_iter(text).map(|hit| hit[1].to_owned()).collect()
    };
    // One package may be written in several ways in Python.
    let python = |pattern: &str| -> Vec<String> {
        let pattern = Regex::new(pattern).expect("a valid pattern");
        pattern.captures_iter(text).filter(|hit| plainly(&hit[1]) == plainly(name)).map(|hit| hit[2].to_owned()).collect()
    };
    let quoted = regex::escape(name);
    match file {
        "uv.lock" | "poetry.lock" | "pdm.lock" => python(r#"(?m)^\[\[package\]\]\s*\nname = "([^"\n]+)"\s*\nversion = "([^"\n]+)""#),
        "requirements.txt" => python(r"(?m)^\s*([A-Za-z0-9][\w.-]*)\s*(?:\[[^\]\n]*\])?\s*===?\s*(\d[\w.+!]*)"),
        "Cargo.lock" => Lock::parse(text).find(name).map(|(_, versions)| versions.clone()).unwrap_or_default(),
        "go.mod" => required(text).remove(name).into_iter().collect(),
        "pnpm-lock.yaml" => all(format!(r"(?m)^\s+'?{quoted}'?:\s*\n\s+specifier:[^\n]*\n\s+version: '?(\d[^\s('_]*)")),
        "yarn.lock" => all(format!(r#"(?m)^"?{quoted}@[^\n]*:\s*\n\s+version:? "?(\d[^\s"]*)"#)),
        "bun.lock" => all(format!(r#"(?m)^\s*"{quoted}": \["{quoted}@(\d[^"]*)""#)),
        _ => {
            let lock: Value = serde_json::from_str(text).unwrap_or_default();
            // One at the top is what the project itself gets.
            let packages = lock["packages"].as_object().into_iter().flatten();
            let end = format!("node_modules/{name}");
            let mut found: Vec<(usize, String)> = packages.filter(|(path, _)| path.ends_with(&end)).filter_map(|(path, about)| Some((path.matches("node_modules/").count(), about["version"].as_str()?.to_owned()))).collect();
            found.extend(lock["dependencies"][name]["version"].as_str().map(|version| (1, version.to_owned())));
            found.sort_by_key(|(depth, _)| *depth);
            found.into_iter().map(|(_, version)| version).take(1).collect()
        }
    }
}

pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let run = Command::new("git").arg("-C").arg(dir).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    run.status.success().then(|| String::from_utf8_lossy(&run.stdout).into_owned())
}

/// The version that the project had before this one, as its history has it.
pub fn before(folder: &Path, name: &str, now: &str, language: Language) -> Option<String> {
    let root = project(folder);
    for dir in folder.ancestors().take_while(|dir| dir.starts_with(&root)) {
        for lock in LOCKS.iter().filter(|lock| whose(lock) == language && dir.join(lock).is_file()) {
            let path = format!("./{lock}");
            for commit in git(dir, &["log", "-n", COMMITS, "--format=%h", "--", &path])?.lines() {
                let Some(text) = git(dir, &["show", &format!("{commit}:{path}")]) else { continue };
                if let Some(version) = locked(lock, &text, name).into_iter().rev().find(|version| version != now) {
                    return Some(version);
                }
            }
        }
    }
    None
}

/// An older version that can be read, beside a `node_modules` of its own.
pub struct Kept {
    pub top: PathBuf,
    /// It was unpacked for this, and goes when this does.
    _unpacked: Option<TempDir>,
}

/// Finds an older version of an npm package: where pnpm leaves it for a while,
/// or in what bun, yarn and npm keep of their downloads.
pub fn kept(top: &Path, name: &str, version: &str) -> Option<Kept> {
    let is = |dir: &Path| manifest(dir)["version"] == version;
    let flat = name.replace('/', "+");
    for dir in top.ancestors().map(|dir| dir.join("node_modules/.pnpm")).filter(|dir| dir.is_dir()) {
        let begins = format!("{flat}@{version}");
        let found = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|entry| entry.path()).find(|path| {
            let own = path.file_name().unwrap_or_default().to_string_lossy();
            own.strip_prefix(&begins).is_some_and(|rest| rest.is_empty() || rest.starts_with(['_', '('])) && is(&path.join("node_modules").join(name))
        });
        if let Some(top) = found {
            return Some(Kept { top, _unpacked: None });
        }
    }
    let home = std::env::home_dir()?;
    let from = |key: &str, other: &str| std::env::var_os(key).map_or_else(|| home.join(other), PathBuf::from);
    let bun = [from("BUN_INSTALL_CACHE_DIR", ".bun/install/cache").join(format!("{name}@{version}@@@1"))];
    let yarn = ["Library/Caches/Yarn/v6", ".cache/yarn/v6"].map(|place| from("YARN_CACHE_FOLDER", place));
    let begins = format!("npm-{}-{version}-", name.replace('/', "-"));
    let yarn = yarn.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().starts_with(&begins)).map(|entry| entry.path().join("node_modules").join(name));
    if let Some(dir) = bun.into_iter().chain(yarn).find(|dir| is(dir)) {
        let place = tempfile::tempdir().ok()?;
        let to = place.path().join("node_modules").join(name);
        std::fs::create_dir_all(to.parent()?).ok()?;
        link(&dir, &to)?;
        beside(top, name, place.path());
        return Some(Kept { top: place.path().to_path_buf(), _unpacked: Some(place) });
    }
    let archive = download(&from("npm_config_cache", if cfg!(windows) { "AppData/Local/npm-cache" } else { ".npm" }).join("_cacache"), name, version)?;
    let place = tempfile::tempdir().ok()?;
    let to = place.path().join("node_modules").join(name);
    std::fs::create_dir_all(&to).ok()?;
    let run = Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(&to).args(["--strip-components", "1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok()?;
    if !run.success() || !is(&to) {
        return None;
    }
    beside(top, name, place.path());
    Some(Kept { top: place.path().to_path_buf(), _unpacked: Some(place) })
}

/// Lets the older version find the packages it needs where the project has
/// them. Their versions may be newer, but most of their types are the same.
fn beside(top: &Path, name: &str, place: &Path) {
    let own = manifest(&place.join("node_modules").join(name));
    let needs = ["dependencies", "peerDependencies"].iter().filter_map(|key| own[key].as_object()).flat_map(|map| map.keys());
    for need in needs.filter(|need| plain(need) && *need != name) {
        let to = place.join("node_modules").join(need);
        let inside = top.join("node_modules").join(name).canonicalize().unwrap_or_default();
        let found = inside.ancestors().map(|dir| dir.join("node_modules").join(need)).chain([top.join("node_modules").join(need)]).find(|dir| dir.is_dir());
        if let Some(found) = found
            && to.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        {
            // Without it only the types of that package stay unknown.
            let _ = link(&found, &to);
        }
    }
}

fn link(from: &Path, to: &Path) -> Option<()> {
    #[cfg(unix)]
    let done = std::os::unix::fs::symlink(from, to);
    #[cfg(windows)]
    let done = std::os::windows::fs::symlink_dir(from, to);
    done.ok()
}

/// The archive of a version among what npm has downloaded before.
fn download(cache: &Path, name: &str, version: &str) -> Option<PathBuf> {
    let file = name.rsplit('/').next()?;
    let key = format!("make-fetch-happen:request-cache:https://registry.npmjs.org/{name}/-/{file}-{version}.tgz");
    let hash = hex(&Sha256::digest(&key));
    let index = std::fs::read_to_string(cache.join("index-v5").join(&hash[..2]).join(&hash[2..4]).join(&hash[4..])).ok()?;
    // Each line is a sum and an entry. The last one counts.
    let entry = index.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line.split_once('\t')?.1).ok()).find(|entry| entry["key"] == key.as_str())?;
    let (kind, sum) = entry["integrity"].as_str()?.split_whitespace().next()?.split_once('-')?;
    let hash = hex(&bytes(sum)?);
    let path = cache.join("content-v2").join(kind).join(hash.get(..2)?).join(hash.get(2..4)?).join(hash.get(4..)?);
    path.is_file().then_some(path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What Base64 stands for.
pub fn bytes(text: &str) -> Option<Vec<u8>> {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for byte in text.trim_end_matches('=').bytes() {
        held = (held << 6) | u32::try_from(DIGITS.iter().position(|digit| *digit == byte)?).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((held >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_lock_file_tells_its_version() {
        let npm = r#"{ "packages": { "": {}, "node_modules/a/node_modules/post": { "version": "1.0.0" }, "node_modules/post": { "version": "2.0.0" } } }"#;
        assert_eq!(locked("package-lock.json", npm, "post"), ["2.0.0"]);
        assert_eq!(locked("package-lock.json", r#"{ "dependencies": { "post": { "version": "1.2.3" } } }"#, "post"), ["1.2.3"]);
        let pnpm = "importers:\n  .:\n    dependencies:\n      '@in/post':\n        specifier: ^3.0.0\n        version: 3.1.0(react@19.0.0)\n      post:\n        specifier: ^2\n        version: 2.1.0\n";
        assert_eq!((locked("pnpm-lock.yaml", pnpm, "post"), locked("pnpm-lock.yaml", pnpm, "@in/post")), (vec!["2.1.0".to_owned()], vec!["3.1.0".to_owned()]));
        assert_eq!(locked("yarn.lock", "\npost@^2.0.0:\n  version \"2.2.0\"\n  resolved \"x\"\n", "post"), ["2.2.0"]);
        assert_eq!(locked("yarn.lock", "\n\"post@npm:^2.0.0\":\n  version: 2.3.0\n", "post"), ["2.3.0"]);
        assert_eq!(locked("bun.lock", "    \"post\": [\"post@2.4.0\", \"\", {}],\n", "post"), ["2.4.0"]);
        assert_eq!(locked("uv.lock", "[[package]]\nname = \"post-box\"\nversion = \"0.1.0\"\nsource = {}\n\n[[package]]\nname = \"post\"\nversion = \"0.2\"\n", "Post_Box"), ["0.1.0"]);
        assert_eq!(locked("requirements.txt", "# post==1\npost-box==2.0\n  Post[fast] == 1.5.0 ; python_version > '3'\npost>=1\n", "post"), ["1.5.0"]);
        assert_eq!(locked("Cargo.lock", "[[package]]\nname = \"post-box\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"post-box\"\nversion = \"0.2.0\"\n", "post_box"), ["0.1.0", "0.2.0"]);
    }

    #[test]
    fn a_download_of_npm_is_found_by_its_sums() {
        let cache = tempfile::tempdir().unwrap();
        let key = "make-fetch-happen:request-cache:https://registry.npmjs.org/@in/post/-/post-1.0.0.tgz";
        let hash = hex(&Sha256::digest(key));
        let index = cache.path().join("index-v5").join(&hash[..2]).join(&hash[2..4]);
        std::fs::create_dir_all(&index).unwrap();
        std::fs::write(index.join(&hash[4..]), format!("\nsum\t{{\"key\":\"{key}\",\"integrity\":\"sha512-AQID/w==\"}}")).unwrap();
        assert_eq!(download(cache.path(), "@in/post", "1.0.0"), None, "the index alone is not enough");
        let content = cache.path().join("content-v2/sha512/01/02");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join("03ff"), "").unwrap();
        assert_eq!(download(cache.path(), "@in/post", "1.0.0"), Some(content.join("03ff")));
        assert_eq!(download(cache.path(), "@in/post", "1.0.1"), None);
    }
}
