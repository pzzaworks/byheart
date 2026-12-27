//! An older version of a package, where this machine still has one: in another
//! environment of the project, or in what uv and pip keep of their downloads.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use ignore::WalkBuilder;
use regex::bytes::Regex;
use tempfile::TempDir;

use super::site::plainly;

/// A folder with a package in it, as in `site-packages`.
pub struct Kept {
    pub site: PathBuf,
    /// It was unpacked for this, and goes when this does.
    _unpacked: Option<TempDir>,
}

/// The list of files at the end of a wheel begins no further from there, as far
/// as the description of the package is concerned, which comes last.
const TAIL: u64 = 256 * 1024;

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path())
}

/// Whether the name of a `*.dist-info` is that of this version.
fn is(stem: &str, name: &str, version: &str) -> bool {
    stem.split_once('-').is_some_and(|(own, number)| plainly(own) == plainly(name) && number == version)
}

pub fn kept(name: &str, version: &str) -> Option<Kept> {
    let home = std::env::home_dir()?;
    let from = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from);
    let cache = from("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"));
    let uv = from("UV_CACHE_DIR").unwrap_or_else(|| if cfg!(windows) { home.join("AppData/Local/uv/cache") } else { cache.join("uv") });
    // What uv has downloaded lies there unpacked.
    let archives = entries(&uv).filter(|dir| dir.file_name().is_some_and(|name| name.to_string_lossy().starts_with("archive-")));
    let has = |dir: &PathBuf| entries(dir).any(|path| path.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_suffix(".dist-info")).is_some_and(|stem| is(stem, name, version)));
    if let Some(site) = archives.flat_map(|dir| entries(&dir)).find(has) {
        return Some(Kept { site, _unpacked: None });
    }
    let pip = from("PIP_CACHE_DIR").unwrap_or_else(|| if cfg!(windows) { home.join("AppData/Local/pip/Cache") } else if cfg!(target_os = "macos") { home.join("Library/Caches/pip") } else { cache.join("pip") });
    let files = ["http-v2", "wheels"].into_iter().map(|part| pip.join(part)).filter(|dir| dir.is_dir()).flat_map(|dir| WalkBuilder::new(dir).standard_filters(false).build()).filter_map(Result::ok).map(|entry| entry.into_path());
    let wheel = files.filter(|path| path.extension().is_some_and(|end| end == "body" || end == "whl")).find(|path| holds(path, name, version))?;
    let place = tempfile::tempdir().ok()?;
    let run = |command: &mut Command| command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|done| done.success());
    // The `tar` of Linux cannot read a wheel, and some systems have no `unzip`.
    let done = run(Command::new("unzip").args(["-qq", "-o"]).arg(&wheel).arg("-d").arg(place.path())) || run(Command::new("tar").arg("-xf").arg(&wheel).arg("-C").arg(place.path()));
    (done && has(&place.path().to_path_buf())).then(|| Kept { site: place.path().to_path_buf(), _unpacked: Some(place) })
}

/// Whether a file is a wheel of this version. pip keeps them without a name.
fn holds(path: &Path, name: &str, version: &str) -> bool {
    static INFO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z0-9][\w.]*-[\w.+!]+)\.dist-info/METADATA").expect("a valid pattern"));
    let read = || -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let mut begins = [0; 4];
        file.read_exact(&mut begins)?;
        if &begins != b"PK\x03\x04" {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(file.metadata()?.len().saturating_sub(TAIL)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok(INFO.captures_iter(&tail).any(|hit| std::str::from_utf8(&hit[1]).is_ok_and(|stem| is(stem, name, version))))
    };
    read().unwrap_or(false)
}
