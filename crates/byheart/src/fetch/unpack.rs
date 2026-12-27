//! Takes the files out of an archive that anybody may have made. Nothing in it
//! decides where a file goes: one path that leads out of the folder, or a link
//! of any kind, and the whole archive is refused.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail, ensure};
use flate2::Crc;
use flate2::read::{DeflateDecoder, MultiGzDecoder};

/// What an archive may take, all together.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The bytes to download.
    pub packed: u64,
    /// The bytes of its files.
    pub unpacked: u64,
    pub files: usize,
}

pub const LIMITS: Limits = Limits { packed: 64 << 20, unpacked: 512 << 20, files: 60_000 };

/// How a registry packs a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// One folder with everything, in a `.tar.gz`, whatever its ending is.
    Tar,
    /// A wheel, or a source package in a `.zip`. Only the second has the one folder.
    Zip { folder: bool },
}

/// Unpacks an archive into a folder of its own, without the one folder that is
/// around everything.
pub fn unpack(archive: &[u8], form: Form, into: &Path, limits: Limits) -> anyhow::Result<()> {
    let folder = form != Form::Zip { folder: false };
    let mut place = Place { into, folder, left: limits.unpacked, files: limits.files };
    match form {
        Form::Tar => tar(archive, &mut place, limits),
        Form::Zip { .. } => zip(archive, &mut place),
    }
}

/// Where the files go, and how much of it is still allowed.
struct Place<'a> {
    into: &'a Path,
    /// Leaves out the first part of each path.
    folder: bool,
    left: u64,
    files: usize,
}

impl Place<'_> {
    /// The path that a name stands for, or none for the outer folder itself.
    fn path(&self, name: &str) -> anyhow::Result<Option<PathBuf>> {
        // On Windows `\` parts a path and `C:` begins one.
        ensure!(!name.is_empty() && !name.contains(['\\', ':']) && !name.contains(char::is_control), "it has a file with a name that is not safe: {name:?}");
        let mut out = PathBuf::new();
        for part in Path::new(name).components() {
            match part {
                Component::Normal(part) => out.push(part),
                Component::CurDir => {}
                _ => bail!("it has a file that would go outside of its folder: {name:?}"),
            }
        }
        let inside: PathBuf = out.components().skip(usize::from(self.folder)).collect();
        Ok((!inside.as_os_str().is_empty()).then(|| self.into.join(inside)))
    }

    /// Writes one file, which never becomes a program.
    fn write(&mut self, name: &str, size: u64, from: &mut dyn Read) -> anyhow::Result<()> {
        self.files = self.files.checked_sub(1).context("it has too many files")?;
        self.left = self.left.checked_sub(size).context("it is too large when it is unpacked")?;
        let Some(path) = self.path(name)? else { bail!("it has a file with a name that is not safe: {name:?}") };
        std::fs::create_dir_all(path.parent().context("a file has a folder")?)?;
        let mut file = File::create(&path).with_context(|| format!("{name:?} could not be written"))?;
        let written = std::io::copy(&mut from.take(size), &mut file).context("it is damaged")?;
        ensure!(written == size, "it ends too early");
        Ok(())
    }
}

const BLOCK: usize = 512;
/// The longest path that is written down before a file.
const LONG: u64 = 64 * 1024;

fn tar(archive: &[u8], place: &mut Place, limits: Limits) -> anyhow::Result<()> {
    // The names and the gaps between the files count, too.
    let most = limits.unpacked + (limits.files as u64 + 2) * 4 * BLOCK as u64;
    let mut from = MultiGzDecoder::new(archive).take(most);
    // What stands before a file about its path and its size.
    let (mut path, mut size): (Option<String>, Option<u64>) = (None, None);
    let mut any = false;
    loop {
        let mut head = [0u8; BLOCK];
        from.read_exact(&mut head).context("it ends too early, or is too large when it is unpacked")?;
        if head.iter().all(|byte| *byte == 0) {
            ensure!(any, "it is empty");
            return Ok(());
        }
        any = true;
        ensure!(number(&head[148..156])? == sum(&head), "it is damaged");
        let long = |bytes: u64| -> anyhow::Result<usize> { ensure!(bytes <= LONG, "it has a path that is too long"); Ok(usize::try_from(bytes)?) };
        let own = number(&head[124..136])?;
        match head[156] {
            b'0' | 0 | b'7' => {
                let name = path.take().map_or_else(|| name(&head), Ok)?;
                let size = size.take().unwrap_or(own);
                // A name with `/` at its end is a folder in the oldest form.
                if name.ends_with('/') && size == 0 {
                    place.path(&name)?;
                } else {
                    place.write(&name, size, &mut from)?;
                }
                pad(&mut from, size)?;
            }
            b'5' => {
                place.path(&path.take().map_or_else(|| name(&head), Ok)?)?;
                size = None;
            }
            b'x' => {
                let about = text(&mut from, long(own)?)?;
                for (key, value) in records(&about)? {
                    match key {
                        "path" => path = Some(value.to_owned()),
                        "size" => size = Some(value.parse().context("it is damaged")?),
                        _ => {}
                    }
                }
                pad(&mut from, own)?;
            }
            b'L' => {
                path = Some(text(&mut from, long(own)?)?.trim_end_matches('\0').to_owned());
                pad(&mut from, own)?;
            }
            // About all of the archive, such as the commit that it was made from.
            b'g' => {
                text(&mut from, long(own)?)?;
                pad(&mut from, own)?;
            }
            b'1' | b'2' | b'K' => bail!("it has a link in it: {:?}", name(&head).unwrap_or_default()),
            other => bail!("it has something in it that is no file: {:?}", char::from(other)),
        }
    }
}

/// The digits of a number in the head of a file.
fn number(field: &[u8]) -> anyhow::Result<u64> {
    let digits = std::str::from_utf8(field).context("it is damaged")?.trim_matches(['\0', ' ']);
    if digits.is_empty() { Ok(0) } else { u64::from_str_radix(digits, 8).context("it is damaged") }
}

/// What the bytes of a head come to, with spaces for the sum itself.
fn sum(head: &[u8; BLOCK]) -> u64 {
    head.iter().enumerate().map(|(at, byte)| if (148..156).contains(&at) { 32 } else { u64::from(*byte) }).sum()
}

fn name(head: &[u8; BLOCK]) -> anyhow::Result<String> {
    let field = |from: usize, to: usize| head[from..to].split(|byte| *byte == 0).next().map(|bytes| std::str::from_utf8(bytes).context("it has a name that is not text")).unwrap_or(Ok(""));
    let before = if &head[257..262] == b"ustar" && head[263..265] == *b"00" { field(345, 500)? } else { "" };
    Ok(if before.is_empty() { field(0, 100)?.to_owned() } else { format!("{before}/{}", field(0, 100)?) })
}

fn text(from: &mut dyn Read, size: usize) -> anyhow::Result<String> {
    let mut out = vec![0; size];
    from.read_exact(&mut out).context("it ends too early")?;
    String::from_utf8(out).context("it has a name that is not text")
}

/// `30 path=package/index.js`, each with its own length in front.
fn records(mut text: &str) -> anyhow::Result<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    while !text.is_empty() {
        let (length, _) = text.split_once(' ').context("it is damaged")?;
        let end: usize = length.parse().context("it is damaged")?;
        let record = text.get(length.len() + 1..end).and_then(|record| record.strip_suffix('\n')).context("it is damaged")?;
        out.push(record.split_once('=').context("it is damaged")?);
        text = &text[end..];
    }
    Ok(out)
}

/// A file ends where the next block begins.
fn pad(from: &mut dyn Read, size: u64) -> anyhow::Result<()> {
    let gap = usize::try_from(size.next_multiple_of(BLOCK as u64) - size)?;
    from.read_exact(&mut [0; BLOCK][..gap]).context("it ends too early")
}

fn short(bytes: &[u8], at: usize) -> anyhow::Result<usize> {
    let two = bytes.get(at..at.saturating_add(2)).context("it is damaged")?;
    Ok(usize::from(u16::from_le_bytes([two[0], two[1]])))
}

fn wide(bytes: &[u8], at: usize) -> anyhow::Result<u32> {
    let four = bytes.get(at..at.saturating_add(4)).context("it is damaged")?;
    Ok(u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
}

fn zip(archive: &[u8], place: &mut Place) -> anyhow::Result<()> {
    const END: usize = 22;
    let last = archive.len().checked_sub(END).context("it is damaged")?;
    let from = last.saturating_sub(usize::from(u16::MAX));
    let end = (from..=last).rev().find(|at| archive[*at..].starts_with(b"PK\x05\x06")).context("it is no zip file")?;
    let (count, mut at) = (short(archive, end + 10)?, wide(archive, end + 16)?);
    ensure!(count < usize::from(u16::MAX) && at != u32::MAX, "it is a zip file of the large kind, which is not read");
    for _ in 0..count {
        let head = archive.get(usize::try_from(at)?..end).filter(|head| head.starts_with(b"PK\x01\x02")).context("it is damaged")?;
        let (flags, method) = (short(head, 8)?, short(head, 10)?);
        let (crc, packed, size) = (wide(head, 16)?, wide(head, 20)?, wide(head, 24)?);
        let (named, extra, comment) = (short(head, 28)?, short(head, 30)?, short(head, 32)?);
        let name = std::str::from_utf8(head.get(46..46 + named).context("it is damaged")?).context("it has a name that is not text")?;
        // What kind of file it is on Unix, if it was packed there.
        let kind = (wide(head, 38)? >> 16) & 0o17_0000;
        ensure!(kind != 0o12_0000, "it has a link in it: {name:?}");
        ensure!(matches!(kind, 0 | 0o10_0000 | 0o04_0000), "it has something in it that is no file: {name:?}");
        ensure!(flags & 1 == 0, "it is locked with a password");
        if name.ends_with('/') {
            place.path(name)?;
        } else {
            let mut body = Checked { from: body(archive, usize::try_from(wide(head, 42)?)?, usize::try_from(packed)?, method)?, crc: Crc::new() };
            place.write(name, u64::from(size), &mut body)?;
            ensure!(body.read(&mut [0])? == 0 && body.crc.sum() == crc, "it is damaged: {name:?}");
        }
        at += u32::try_from(46 + named + extra + comment)?;
    }
    ensure!(count > 0, "it is empty");
    Ok(())
}

/// The bytes of one file in a zip file.
fn body(archive: &[u8], at: usize, packed: usize, method: usize) -> anyhow::Result<Box<dyn Read + '_>> {
    let head = archive.get(at..).filter(|head| head.starts_with(b"PK\x03\x04")).context("it is damaged")?;
    let from = 30 + short(head, 26)? + short(head, 28)?;
    let bytes = head.get(from..from.saturating_add(packed)).context("it is damaged")?;
    match method {
        0 => Ok(Box::new(bytes)),
        8 => Ok(Box::new(DeflateDecoder::new(bytes))),
        _ => bail!("it is packed in a way that is not read here"),
    }
}

/// Keeps the sum of what was read.
struct Checked<'a> {
    from: Box<dyn Read + 'a>,
    crc: Crc,
}

impl Read for Checked<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let read = self.from.read(into)?;
        self.crc.update(&into[..read]);
        Ok(read)
    }
}

/// Archives for tests, also such as nobody should make.
#[cfg(test)]
pub mod made {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    pub struct Entry<'a> {
        pub name: &'a str,
        pub text: &'a str,
        /// The type in a tar file.
        pub kind: u8,
        /// The mode in a zip file.
        pub mode: u32,
    }

    pub fn file<'a>(name: &'a str, text: &'a str) -> Entry<'a> {
        Entry { name, text, kind: b'0', mode: 0o10_0644 }
    }

    fn block(name: &str, kind: u8, size: usize) -> [u8; BLOCK] {
        let mut head = [0u8; BLOCK];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[100..108].copy_from_slice(b"0000644\0");
        head[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        head[156] = kind;
        head[257..265].copy_from_slice(b"ustar\x0000");
        let sum = sum(&head);
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        head
    }

    pub fn tar(entries: &[Entry]) -> Vec<u8> {
        let mut out = Vec::new();
        for entry in entries {
            out.extend(block(entry.name, entry.kind, entry.text.len()));
            out.extend(entry.text.as_bytes());
            out.resize(out.len().next_multiple_of(BLOCK), 0);
        }
        out.extend([0; 2 * BLOCK]);
        gzip(&out)
    }

    pub fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(bytes).unwrap();
        packed.finish().unwrap()
    }

    pub fn zip(entries: &[Entry]) -> Vec<u8> {
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for entry in entries {
            let mut crc = Crc::new();
            crc.update(entry.text.as_bytes());
            let mut packed = flate2::write::DeflateEncoder::new(Vec::new(), Compression::fast());
            packed.write_all(entry.text.as_bytes()).unwrap();
            let packed = packed.finish().unwrap();
            let long = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
            let named = u16::try_from(entry.name.len()).unwrap().to_le_bytes();
            let sizes = [crc.sum().to_le_bytes(), long(packed.len()), long(entry.text.len())].concat();
            let at = long(out.len());
            out.extend([b"PK\x03\x04\x14\0\0\0\x08\0\0\0\0\0".as_slice(), &sizes, &named, &[0, 0], entry.name.as_bytes(), &packed].concat());
            list.extend([b"PK\x01\x02\x14\x03\x14\0\0\0\x08\0\0\0\0\0".as_slice(), &sizes, &named, &[0; 8], &(entry.mode << 16).to_le_bytes(), &at, entry.name.as_bytes()].concat());
        }
        let count = u16::try_from(entries.len()).unwrap().to_le_bytes();
        let (size, at) = (u32::try_from(list.len()).unwrap().to_le_bytes(), u32::try_from(out.len()).unwrap().to_le_bytes());
        out.extend(list);
        out.extend([b"PK\x05\x06\0\0\0\0".as_slice(), &count, &count, &size, &at, &[0, 0]].concat());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::made::{Entry, file, gzip};
    use super::*;

    const SMALL: Limits = Limits { packed: 10_000, unpacked: 2_000, files: 3 };

    /// Unpacks into a folder that has another one around it, to see whether
    /// anything got out.
    fn both(entries: &[Entry]) -> [Result<Vec<String>, String>; 2] {
        [(made::tar(entries), Form::Tar), (made::zip(entries), Form::Zip { folder: true })].map(|(archive, form)| {
            let around = tempfile::tempdir().unwrap();
            let into = around.path().join("a/b");
            std::fs::create_dir_all(&into).unwrap();
            let done = unpack(&archive, form, &into, SMALL);
            assert_eq!(std::fs::read_dir(around.path()).unwrap().count() + std::fs::read_dir(around.path().join("a")).unwrap().count(), 2, "something got out");
            let mut found: Vec<String> = ignore::WalkBuilder::new(&into).standard_filters(false).build().filter_map(Result::ok).filter(|entry| entry.path().is_file()).map(|entry| entry.path().strip_prefix(&into).unwrap().display().to_string()).collect();
            found.sort();
            done.map(|()| found).map_err(|why| why.to_string())
        })
    }

    #[test]
    fn files_go_into_the_folder_without_the_outer_one() {
        let found = both(&[file("package/index.js", "one"), file("./package/lib/a.js", ""), file("package/lib/b.js", "two")]);
        assert_eq!(found, [(); 2].map(|()| Ok(vec!["index.js".into(), "lib/a.js".into(), "lib/b.js".into()])));
        let place = tempfile::tempdir().unwrap();
        unpack(&made::zip(&[file("tiny/__init__.py", "x = 1\n")]), Form::Zip { folder: false }, place.path(), SMALL).unwrap();
        assert_eq!(std::fs::read_to_string(place.path().join("tiny/__init__.py")).unwrap(), "x = 1\n");
    }

    #[test]
    fn a_path_that_leads_out_refuses_the_whole_archive() {
        for name in ["../out.js", "package/../../out.js", "package/lib/../../../out.js", "/tmp/byheart-out.js", "package\\..\\..\\out.js", "C:/out.js", "package/a\nb", "package"] {
            for found in both(&[file("package/index.js", "one"), file(name, "bad")]) {
                assert!(found.as_ref().is_err_and(|why| why.contains("outside of its folder") || why.contains("not safe")), "{name:?}: {found:?}");
            }
        }
    }

    #[test]
    fn a_link_refuses_the_whole_archive() {
        for (kind, mode) in [(b'1', 0o12_0777), (b'2', 0o12_0777), (b'K', 0o12_0777)] {
            for found in both(&[Entry { name: "package/link", text: "", kind, mode }]) {
                assert!(found.as_ref().is_err_and(|why| why.contains("it has a link in it")), "{found:?}");
            }
        }
        // Devices and pipes are no files either.
        for found in both(&[Entry { name: "package/pipe", text: "", kind: b'6', mode: 0o01_0644 }]) {
            assert!(found.as_ref().is_err_and(|why| why.contains("no file")), "{found:?}");
        }
    }

    #[test]
    fn what_is_too_large_is_refused_whatever_it_says_of_itself() {
        let long = "x".repeat(1_500);
        for found in both(&[file("package/a", &long), file("package/b", &long)]) {
            assert!(found.as_ref().is_err_and(|why| why.contains("too large")), "{found:?}");
        }
        for found in both(&["package/a", "package/b", "package/c", "package/d"].map(|name| file(name, ""))) {
            assert!(found.as_ref().is_err_and(|why| why.contains("too many files")), "{found:?}");
        }
        // A zip file that says less than it has.
        let mut archive = made::zip(&[file("package/a", &long)]);
        let list = archive.windows(4).position(|four| four == b"PK\x01\x02").unwrap();
        archive[list + 24..list + 28].copy_from_slice(&10u32.to_le_bytes());
        let place = tempfile::tempdir().unwrap();
        assert!(unpack(&archive, Form::Zip { folder: true }, place.path(), SMALL).unwrap_err().to_string().contains("damaged"));
        // A stream that never comes to an end.
        let place = tempfile::tempdir().unwrap();
        let archive = gzip(&made_head("package/a", 0o7777_7777));
        assert!(unpack(&archive, Form::Tar, place.path(), SMALL).unwrap_err().to_string().contains("too large"));
    }

    /// A file that says how large it is and then has nothing.
    fn made_head(name: &str, size: u64) -> Vec<u8> {
        let mut head = [0u8; BLOCK];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        head[156] = b'0';
        let all = sum(&head);
        head[148..156].copy_from_slice(format!("{all:06o}\0 ").as_bytes());
        head.to_vec()
    }

    #[test]
    fn long_paths_are_read_and_checked_like_others() {
        let long = format!("package/{}/a.js", "deep/".repeat(40));
        let about = |path: &str| {
            let record = format!(" path={path}\n");
            let mut size = record.len() + 1;
            while format!("{size}").len() + record.len() != size {
                size += 1;
            }
            format!("{size}{record}")
        };
        for (kind, text) in [(b'x', about(&long)), (b'L', format!("{long}\0"))] {
            let place = tempfile::tempdir().unwrap();
            unpack(&made::tar(&[Entry { name: "about", text: &text, kind, mode: 0 }, file("package/short", "one")]), Form::Tar, place.path(), SMALL).unwrap();
            assert!(place.path().join(long.trim_start_matches("package/").replace("//", "/")).is_file());
        }
        for (kind, text) in [(b'x', about("package/../../out")), (b'L', "/out\0".to_owned())] {
            let place = tempfile::tempdir().unwrap();
            let why = unpack(&made::tar(&[Entry { name: "about", text: &text, kind, mode: 0 }, file("package/short", "one")]), Form::Tar, place.path(), SMALL).unwrap_err().to_string();
            assert!(why.contains("outside of its folder"), "{why}");
        }
    }

    #[test]
    fn what_is_damaged_is_refused() {
        let whole = made::tar(&[file("package/index.js", "one")]);
        let place = tempfile::tempdir().unwrap();
        for archive in [&b""[..], b"nothing", &whole[..whole.len() / 2], &gzip(&[1; BLOCK]), &gzip(&[0; BLOCK])] {
            assert!(unpack(archive, Form::Tar, place.path(), SMALL).is_err());
            assert!(unpack(archive, Form::Zip { folder: true }, place.path(), SMALL).is_err());
        }
    }
}
