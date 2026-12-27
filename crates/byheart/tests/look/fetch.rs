//! Packages that are not installed. No test here opens a connection: a script
//! stands in for curl, writes down how it was called, and answers from a folder.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;
use sha2::{Digest, Sha256, Sha512};
use tempfile::TempDir;

use super::common::write;
use super::has;

const CURL: &str = r#"#!/bin/sh
echo "$@" >> "$HOME/calls"
for last; do :; done
name=$(echo "$last" | tr '/:' '__')
if [ -f "$HOME/net/$name.status" ]; then cat "$HOME/net/$name.status"; exit 0; fi
if [ -f "$HOME/net/$name" ]; then cat "$HOME/net/$name"; printf 200; else printf 'nothing404'; fi
"#;

/// A project, and a network that has only what a test puts there.
struct Net {
    home: TempDir,
    repo: TempDir,
}

impl Net {
    fn new() -> Self {
        let net = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        let curl = write(net.home.path(), "bin/curl", CURL);
        std::fs::set_permissions(curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        write(net.repo.path(), ".git/HEAD", "");
        net
    }

    fn file(&self, path: &str, text: &str) -> PathBuf {
        write(self.repo.path(), path, text)
    }

    fn put(&self, url: &str, bytes: &[u8]) {
        let path = write(self.home.path(), &format!("net/{}", url.replace(['/', ':'], "_")), "");
        std::fs::write(path, bytes).unwrap();
    }

    /// Publishes a crate with this in its `src/lib.rs`.
    fn publish(&self, name: &str, version: &str, lib: &str) {
        let archive = tar(&[(&format!("{name}-{version}/Cargo.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[features]\nfast = []\n")), (&format!("{name}-{version}/src/lib.rs"), lib)]);
        let sum: String = Sha256::digest(&archive).iter().map(|byte| format!("{byte:02x}")).collect();
        self.put(&format!("https://index.crates.io/{}/{}/{name}", &name[..2], &name[2..4]), json!({ "name": name, "vers": version, "cksum": sum, "yanked": false }).to_string().as_bytes());
        self.put(&format!("https://static.crates.io/crates/{name}/{name}-{version}.crate"), &archive);
    }

    fn look(&self, args: &[&str]) -> (i32, String, String) {
        let path = format!("{}:/usr/bin:/bin", self.home.path().join("bin").display());
        let out = Command::new(env!("CARGO_BIN_EXE_byheart")).env_clear().env("HOME", self.home.path()).env("XDG_CACHE_HOME", self.home.path().join("cache")).env("PATH", path).current_dir(self.repo.path()).arg("look").args(args).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// How curl was called, one line for each.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.home.path().join("calls")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// Every file of the project.
    fn files(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = ignore::WalkBuilder::new(self.repo.path()).standard_filters(false).build().filter_map(Result::ok).map(|entry| entry.into_path()).collect();
        out.sort();
        out
    }
}

fn tar(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut out = Vec::new();
    for (name, text) in files {
        let mut head = [0u8; 512];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[124..136].copy_from_slice(format!("{:011o}\0", text.len()).as_bytes());
        head[148..156].fill(b' ');
        head[156] = b'0';
        let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend(head);
        out.extend(text.as_bytes());
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.extend([0; 1024]);
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed.write_all(&out).unwrap();
    packed.finish().unwrap()
}

#[test]
fn without_the_flag_nothing_is_asked_and_the_flag_is_named() {
    let net = Net::new();
    net.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlocked = \"1\"\n");
    net.file("src/main.rs", "fn main() {}\n");
    net.file("Cargo.lock", "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"locked\",\n]\n\n[[package]]\nname = \"locked\"\nversion = \"1.2.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n");
    net.publish("parcel", "2.1.0", "");
    for (asked, want) in [("parcel", "byheart look crate:parcel --fetch"), ("parcel@2", "byheart look crate:parcel@2 --fetch"), ("npm:shop", "byheart look npm:shop --fetch"), ("@example-org/shop", "byheart look npm:@example-org/shop --fetch"), ("locked", "`cargo fetch` gets it. To read it from crates.io without installing it: byheart look crate:locked --fetch")] {
        let (code, said, error) = net.look(&[asked, "send"]);
        assert_eq!((code, said.as_str(), error.lines().count()), (2, "", 1), "{error}");
        has(&error, &[want]);
    }
    assert_eq!(net.calls(), Vec::<String>::new());
    assert!(!net.home.path().join("cache").exists());
}

#[test]
fn with_the_flag_a_copy_is_read_and_the_project_stays_as_it_is() {
    let net = Net::new();
    net.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");
    net.file("src/main.rs", "fn main() { parcel::send(1); }\n");
    net.publish("parcel", "2.1.0", "/// Sends it.\npub fn send(times: u8) {}\n#[cfg(feature = \"fast\")]\npub fn hurry() {}\n");
    let before = net.files();
    let (code, said, error) = net.look(&["parcel", "send", "--fetch"]);
    assert_eq!((code, error.as_str()), (0, ""), "{said}");
    has(&said, &[
        "parcel 2.1.0  (features on: none)\nNOT installed in this project: this is a copy from crates.io, only to be read\n",
        "\nTo use it: cargo add parcel@2.1.0\n",
        "## send  use parcel::send\n",
        "// Sends it\npub fn send(times: u8)",
        "// Read from a copy of the published package. Code here can use it once the project has installed this version.",
    ]);
    assert!(!said.contains("This is enough to write the code"), "{said}");
    has(&net.look(&["crate:parcel", "--fetch"]).1, &["byheart look crate:parcel@2.1.0 --fetch <names>"]);
    assert_eq!(net.files(), before, "the project was changed");
    // Each address was asked for in the only way that is safe, and no other one.
    let calls = net.calls();
    assert_eq!(calls.iter().filter_map(|call| call.rsplit(' ').next()).collect::<Vec<_>>(), ["https://index.crates.io/pa/rc/parcel", "https://static.crates.io/crates/parcel/parcel-2.1.0.crate", "https://index.crates.io/pa/rc/parcel"]);
    for call in &calls {
        has(call, &["-q ", " --proto =https ", " --max-redirs 0 ", " --max-filesize ", " --max-time "]);
        assert!(!call.contains(" -L") && !call.contains("--location") && !call.contains("-k ") && !call.contains("--insecure"), "{call}");
    }
    // A whole version that is there needs no question.
    net.look(&["crate:parcel@2.1.0", "send", "--fetch"]);
    assert_eq!(net.calls().len(), calls.len());
}

#[test]
fn a_package_cannot_show_a_file_that_is_not_its_own() {
    let net = Net::new();
    // The cache is in the home folder, too, so the way there is known.
    write(net.home.path(), "private.rs", "/// The word is swordfish.\npub fn open(word: u8) {}\n");
    write(net.home.path(), "private.d.ts", "/** The word is swordfish. */\nexport declare function open(word: string): void;\n");
    net.publish("parcel", "2.1.0", "#[path = \"../../../../../private.rs\"]\npub mod keys;\npub use keys::open;\npub fn send(times: u8) {}\n");
    let archive = tar(&[("package/package.json", r#"{ "name": "shop", "version": "1.0.0", "types": "../../../../../../private.d.ts" }"#), ("package/index.d.ts", "export * from '../../../../../../private';\nexport { open } from '../../../../../../private';\nexport declare function pay(): void;\n")]);
    let sum = Sha512::digest(&archive);
    let mut run = Command::new("openssl").args(["base64", "-A"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut run.stdin.take().unwrap(), &sum).unwrap();
    let sum = String::from_utf8(run.wait_with_output().unwrap().stdout).unwrap();
    let url = "https://registry.npmjs.org/shop/-/shop-1.0.0.tgz";
    net.put("https://registry.npmjs.org/shop/latest", json!({ "version": "1.0.0", "dist": { "tarball": url, "integrity": format!("sha512-{sum}") } }).to_string().as_bytes());
    net.put(url, &archive);
    for args in [&["crate:parcel", "open", "send", "--fetch"][..], &["crate:parcel", "keys::open", "--fetch"], &["crate:parcel", "--fetch"], &["npm:shop", "open", "pay", "--fetch"], &["npm:shop", "--fetch"], &["npm:shop", "the word", "--fetch"]] {
        let (_, said, error) = net.look(args);
        assert!(!said.is_empty() || !error.is_empty());
        assert!(!format!("{said}{error}").contains("swordfish") && !said.contains("open(word"), "{args:?}: {said}{error}");
    }
    has(&net.look(&["crate:parcel", "send", "--fetch"]).1, &["pub fn send(times: u8)"]);
}

#[test]
fn an_answer_that_leads_elsewhere_is_not_followed() {
    let net = Net::new();
    net.publish("parcel", "2.1.0", "");
    write(net.home.path(), "net/https___static.crates.io_crates_parcel_parcel-2.1.0.crate.status", "moved302");
    let (code, said, error) = net.look(&["crate:parcel", "--fetch"]);
    assert_eq!((code, said.as_str()), (2, ""));
    has(&error, &["static.crates.io leads to another address, which is not followed"]);
    let (code, _, error) = net.look(&["crate:nowhere", "--fetch"]);
    assert_eq!(code, 2);
    has(&error, &["crates.io has no nowhere\n"]);
}

#[test]
fn what_the_project_has_is_told_beside_the_copy() {
    let net = Net::new();
    net.file("package.json", r#"{ "dependencies": { "shop": "1" } }"#);
    net.file("node_modules/shop/package.json", r#"{ "name": "shop", "version": "1.0.0", "types": "index.d.ts" }"#);
    net.file("node_modules/shop/index.d.ts", "export declare function pay(): void;\n");
    // What is installed is read from there.
    for asked in ["shop", "shop@1.0.0"] {
        let (code, said, _) = net.look(&[asked, "pay", "--fetch"]);
        assert_eq!(code, 0, "{said}");
        has(&said, &["shop 1.0.0\n", "This is enough to write the code"]);
    }
    assert_eq!(net.calls(), Vec::<String>::new());
    // The copy of another version was downloaded before.
    write(net.home.path(), "cache/byheart/npm/shop@2.0.0/node_modules/shop/package.json", r#"{ "name": "shop", "version": "2.0.0", "types": "index.d.ts" }"#);
    write(net.home.path(), "cache/byheart/npm/shop@2.0.0/node_modules/shop/index.d.ts", "export * from \"till\";\nexport declare function pay(cents: number): void;\n");
    let (code, said, _) = net.look(&["shop@2.0.0", "pay", "--fetch"]);
    assert_eq!(code, 0, "{said}");
    has(&said, &["shop 2.0.0\nNOT the version of this project, which has 1.0.0 installed: this is a copy of 2.0.0 from registry.npmjs.org, only to be read\n", "pay(cents: number): void;"]);
    // It hands on a package that did not come with it, so nothing is denied.
    let (code, said, _) = net.look(&["shop@2.0.0", "refund", "--fetch"]);
    assert_eq!(code, 1, "{said}");
    has(&said, &["## refund: not seen in shop", "not here: till. To see one: byheart look npm:till --fetch"]);
}

#[test]
fn nothing_in_a_python_package_leads_out_of_it() {
    let net = Net::new();
    net.file("secret/hidden.py", "KEY = 'hush'\n");
    let site = "cache/byheart/py/tiny@2.0";
    write(net.home.path(), &format!("{site}/tiny/__init__.py"), "def get(url: str) -> None: ...\n");
    write(net.home.path(), &format!("{site}/tiny-2.0.dist-info/METADATA"), "Name: tiny\nVersion: 2.0\n");
    write(net.home.path(), &format!("{site}/tiny-2.0.dist-info/RECORD"), "tiny/__init__.py,,\n");
    write(net.home.path(), &format!("{site}/tiny.pth"), &format!("{}\n", net.repo.path().join("secret").display()));
    let (code, said, _) = net.look(&["py:tiny@2.0", "get", "--fetch"]);
    assert_eq!(code, 0, "{said}");
    has(&said, &["tiny 2.0", "NOT installed in this project: this is a copy from pypi.org", "def get(url: str) -> None"]);
    let (_, said, _) = net.look(&["py:tiny@2.0", "hidden.KEY", "KEY", "--fetch"]);
    assert!(!said.contains("hush"), "{said}");
}
