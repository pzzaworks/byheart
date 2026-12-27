//! The same for crates: what the locked version declares, in one answer.

use std::path::{Path, PathBuf};

use serde_json::Value;
use tempfile::TempDir;

use super::common::{byheart, write};

/// A project whose crates came from a registry, without any network.
pub struct Yard {
    home: TempDir,
    repo: TempDir,
}

impl Yard {
    /// `asked` are the dependencies of the project, as its manifest has them.
    pub fn new(asked: &str) -> Self {
        let yard = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        yard.file("Cargo.toml", &format!("[package]\nname = \"yard\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n{asked}"));
        yard.file("src/main.rs", "fn main() {}\n");
        yard.file(".git/HEAD", "");
        yard
    }

    pub fn file(&self, path: &str, text: &str) -> PathBuf {
        write(self.repo.path(), path, text)
    }

    /// Downloads a crate: `manifest` is what follows its name and version.
    pub fn has(&self, name: &str, version: &str, manifest: &str, files: &[(&str, &str)]) -> &Self {
        let dir = format!(".cargo/registry/src/index/{name}-{version}");
        write(self.home.path(), &format!("{dir}/Cargo.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n{manifest}"));
        for (path, text) in files {
            write(self.home.path(), &format!("{dir}/{path}"), text);
        }
        self
    }

    /// Each is `name version needed needed`.
    pub fn lock(&self, crates: &[&str]) -> &Self {
        let text: String = crates
            .iter()
            .map(|one| {
                let mut parts = one.split_whitespace();
                let (name, version) = (parts.next().unwrap(), parts.next().unwrap());
                let source = if name == "yard" { "" } else { "source = \"registry+https://example.com/index\"\n" };
                let needs: String = parts.map(|need| format!(" \"{}\",\n", need.replace('@', " "))).collect();
                format!("[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n{source}dependencies = [\n{needs}]\n\n")
            })
            .collect();
        self.file("Cargo.lock", &format!("version = 4\n\n{text}"));
        self
    }

    pub fn look_in(&self, folder: &str, args: &[&str]) -> (i32, String, String) {
        let out = byheart(self.home.path(), &self.repo.path().join(folder), &[&["look"], args].concat(), "");
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// The answer to a question that has one.
    pub fn look(&self, args: &[&str]) -> String {
        let (code, out, err) = self.look_in("src", args);
        assert_eq!(code, 0, "{out}{err}");
        out
    }
}

#[track_caller]
fn has(text: &str, wanted: &[&str]) {
    for want in wanted {
        assert!(text.contains(want), "no `{want}` in:\n{text}");
    }
}

#[track_caller]
fn lacks(text: &str, unwanted: &[&str]) {
    for one in unwanted {
        assert!(!text.contains(one), "`{one}` in:\n{text}");
    }
}

/// A crate that hands on what another one has, with a bit of everything.
pub fn parcel() -> Yard {
    let yard = Yard::new("[dependencies]\nparcel = { version = \"2\", features = [\"derive\"] }\n");
    yard.lock(&["yard 0.1.0 parcel", "parcel 2.1.0 parcel-core parcel-derive", "parcel-core 2.1.0", "parcel-derive 2.1.0"]);
    let manifest = "[features]\ndefault = [\"std\"]\nstd = [\"parcel-core/std\"]\nderive = [\"dep:parcel-derive\"]\nslow = []\n\n[dependencies]\nparcel-core = { version = \"2\", default-features = false }\nparcel-derive = { version = \"2\", optional = true }\n";
    let whole = r#"//! Packs things and sends them.
//!
//! ## Packing a Crate
//!
//! A [`Crate`] is packed once.
//!
//! ```
//! # fn hidden() {}
//! let one = parcel::Crate::new(3);
//! ```
pub use parcel_core::*;
#[cfg(feature = "derive")]
#[doc(hidden)]
pub use parcel_derive::{self, Packed};
"#;
    yard.has("parcel", "2.1.0", manifest, &[("src/lib.rs", whole), ("README.md", "# Parcel\n\nIt packs.\n\n## Sending\n\nUse `send` with a [`Crate`].\n")]);
    let core = r#"mod inner;
pub mod error;
#[macro_use]
mod macros;
pub use inner::{Crate, CrateBuilder, Label, Packed, send, Size as Measure};
pub use inner::deep::*;
#[doc(hidden)]
pub use inner::Secret;
#[cfg(feature = "std")]
pub mod disk;
gate_slow! {
    pub mod slow;
}
/// The most that fits.
pub const MOST: usize = 40;
/// What comes back.
pub type Done<T, E = error::SendError> = Result<T, E>;
"#;
    let inner = r#"//! The parts.
use crate::error::SendError;
pub mod deep;

/// A box with things in it. It is closed when it is full.
///
/// # Examples
///
/// ```
/// use parcel::Crate;
/// # let hidden = 1;
/// let mut one = Crate::new(3);
/// one.put("glass");
/// ```
#[derive(Debug, Clone, Default)]
pub struct Crate<T = String> where T: Clone {
    /// How many fit in.
    pub size: usize,
    #[deprecated(since = "2.0.0", note = "use `size`")]
    pub width: usize,
    things: Vec<T>,
}

impl<T: Clone> Crate<T> {
    /// Puts one more in. It fails when the crate is full.
    pub fn put(&mut self, thing: T) -> Result<(), SendError> { let _ = thing; Ok(()) }
    fn count(&self) -> usize { self.things.len() }
}

impl Crate {
    /// An empty crate of a size.
    pub fn new(size: usize) -> Self { Self { size, width: 0, things: Vec::new() } }
    pub fn builder() -> CrateBuilder { CrateBuilder::default() }
    /// Puts many in.
    #[deprecated(note = "use `put`")]
    pub fn fill(&mut self) {}
}

impl From<usize> for Crate { fn from(size: usize) -> Self { Self::new(size) } }

/// Sets up a crate.
#[derive(Default)]
pub struct CrateBuilder { size: usize }

impl CrateBuilder {
    /// How many fit in, 8 at first.
    pub fn size(mut self, size: usize) -> Self { self.size = size; self }
    pub fn build(self) -> Result<Crate, SendError> { Ok(Crate::new(self.size)) }
}

/// What is written on it.
#[non_exhaustive]
#[derive(Default)]
pub enum Label {
    /// Nothing at all.
    #[default]
    None,
    Text(String),
    Code { digits: u8 },
}

pub struct Size(pub u8);
pub struct Secret;

/// Something that can be packed.
pub trait Packed: Sized {
    /// What it is packed in.
    type Cover;
    const KIND: u8 = 0;
    /// Checks it first.
    fn check(&self) -> bool { true }
    /// Puts it into its cover.
    fn pack(self) -> Self::Cover;
}

impl Packed for Label { type Cover = String; fn pack(self) -> String { String::new() } }
impl<T: Packed> Packed for Vec<T> { type Cover = Vec<T::Cover>; fn pack(self) -> Self::Cover { Vec::new() } }

/// Sends a crate away.
pub async fn send<T: Clone>(parcel: &Crate<T>, label: Label) -> Result<usize, SendError>
where
    T: Send,
{
    // Nothing is sent in here.
    let count = parcel.count();
    let _ = label;
    Ok(count)
}
"#;
    let macros = r#"macro_rules! gate_slow {
    ($($item:item)*) => { $( #[cfg(feature = "slow")] $item )* };
}
/// Packs a list.
#[macro_export]
macro_rules! pack {
    (@inner $x:expr) => { $x };
    ($($thing:expr),* $(,)?) => { () };
    ($thing:expr; $count:expr) => { () };
}
"#;
    let error = "/// Why it was not sent.\n#[derive(Debug)]\npub enum SendError {\n    /// There is no room.\n    Full,\n    Lost(String),\n}\nimpl std::fmt::Display for SendError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(\"x\") } }\nimpl std::error::Error for SendError {}\n";
    yard.has("parcel-core", "2.1.0", "[features]\nstd = []\nslow = []\n", &[("src/lib.rs", core), ("src/inner/mod.rs", inner), ("src/inner/deep.rs", "/// It lies deep.\npub fn deepest() {}\n"), ("src/macros.rs", macros), ("src/error.rs", error), ("src/disk.rs", "pub fn store() {}\n"), ("src/slow.rs", "pub fn wait() {}\n")]);
    let derive = "/// Makes a type `Packed`.\n#[proc_macro_derive(Packed, attributes(packed))]\npub fn packed(input: proc_macro::TokenStream) -> proc_macro::TokenStream { if input.to_string() == \"x\" { read(\"y\") } else { input } }\nfn read(name: &str) -> proc_macro::TokenStream { match name {\n    \"cover\" => todo(),\n    \"skip\" => todo(),\n    _ => todo(),\n} }\n";
    yard.has("parcel-derive", "2.1.0", "[lib]\nproc-macro = true\n", &[("src/lib.rs", derive)]);
    yard
}

#[test]
fn a_type_is_told_with_all_that_it_takes_to_use_it() {
    let yard = parcel();
    let out = yard.look(&["parcel", "Crate"]);
    assert!(out.starts_with("parcel 2.1.0  (features on: derive, std; guides: parcel-2.1.0/README.md)\n"), "{out}");
    has(
        &out,
        &[
            "\n## Crate  use parcel::Crate\nparcel-core-2.1.0/src/inner/mod.rs:16\n",
            "// A box with things in it. It is closed when it is full\npub struct Crate<T = String> where T: Clone {\n",
            "  pub size: usize, // How many fit in\n",
            "  pub width: usize, // deprecated: use `size`\n",
            "private fields, so it cannot be written as a literal",
            // How it is made, then what it can do, then what is old.
            "// made with: Crate::new(size); Crate::builder(); Crate::default(); from usize\n",
            "// comes from: CrateBuilder::build(self) -> Result<Crate, SendError>\n",
            "// has: Debug, Clone\n",
            "impl Crate {\n  fn new(size: usize) -> Self; // An empty crate of a size\n",
            "  fn put(&mut self, thing: T) -> Result<(), SendError>; // Puts one more in. It fails when the crate is full\n",
            "// deprecated: fill (use `put`)\n",
            // What stands behind it.
            "\n## types used above\n",
            "// parcel::CrateBuilder  parcel-core-2.1.0/src/inner/mod.rs:43\n",
            "  fn size(self, size: usize) -> Self; // How many fit in, 8 at first\n",
            "// parcel::error::SendError  parcel-core-2.1.0/src/error.rs:3\n",
            "// Crate\nuse parcel::Crate;\nlet mut one = Crate::new(3);\none.put(\"glass\");\n",
            "parcel-2.1.0/src/lib.rs:3  ## Packing a Crate (11 lines)\nA [`Crate`] is packed once.\n",
        ],
    );
    lacks(&out, &["things:", "count", "hidden", "fn fill"]);
}

#[test]
fn paths_are_the_ones_that_code_can_use() {
    let yard = parcel();
    let out = yard.look(&["parcel", "Measure", "deepest", "error::SendError", "store"]);
    has(&out, &["## Measure  use parcel::Measure\n", "pub struct Size(pub u8);", "## deepest  use parcel::deepest\n", "## error::SendError  use parcel::error::SendError\n", "## store  use parcel::disk::store\n"]);
    // It says so when a name is only there for the crate itself.
    has(&yard.look(&["parcel", "Secret"]), &["use parcel::Secret: hidden in its documentation, so not meant to be used"]);
    let list = yard.look(&["parcel"]);
    has(&list, &["// Packs things and sends them", "Features that are off: slow\n", "\nparcel (15)\n", "  types: Crate, CrateBuilder, Done, Label, Measure\n", "  traits: Packed\n", "  functions: deepest, send\n", "  constants: MOST\n", "  macros: pack\n", "  derives: Packed\n", "  modules: disk, error, slow*\n", "\nparcel::error (1)\n  types: SendError\n", "\nparcel::slow (1)\n  functions: wait*\n", "* needs a feature or a system that is not on here\n", "byheart look parcel <names>"]);
    lacks(&list, &["Secret", "Size", "inner"]);
}

#[test]
fn a_function_comes_with_its_types_and_how_it_is_written() {
    let yard = parcel();
    let out = yard.look(&["parcel", "send"]);
    has(
        &out,
        &[
            "\npub async fn send<T: Clone>(parcel: &Crate<T>, label: Label) -> Result<usize, SendError> where T: Send;\n",
            "// parcel::Label  parcel-core-2.1.0/src/inner/mod.rs:",
            "pub enum Label {\n  None, // Nothing at all; the default\n  Text(String),\n  Code { digits: u8 },\n}\n// #[non_exhaustive]: a match needs a `_` arm\n",
            "// parcel::Crate  parcel-core-2.1.0/",
            "  Full, // There is no room\n",
            "\n## how it is written\n// parcel-core-2.1.0/src/inner/mod.rs:",
            "    let count = parcel.count();\n",
            "parcel-2.1.0/README.md:5  ## Sending (3 lines)\nUse `send` with a [`Crate`].\n",
        ],
    );
    lacks(&out, &["Nothing is sent in here"]);
}

#[test]
fn a_trait_begins_with_what_has_to_be_written() {
    let yard = parcel();
    let out = yard.look(&["parcel", "Packed"]);
    has(
        &out,
        &[
            "\n## Packed  use parcel::Packed\n",
            "// had by: Label, Vec<T>\n",
            "pub trait Packed: Sized {\n  type Cover; // What it is packed in\n  fn pack(self) -> Self::Cover; // Puts it into its cover\n  // comes with it:\n  const KIND: u8 = 0;\n  fn check(&self) -> bool; // Checks it first\n}\n",
            // The macro is hidden, but who sees the trait can derive it.
            "#[derive(Packed)] // reads the attributes #[packed(...)]\n",
            "// needs feature `derive`: on here\n",
            "cover, skip",
        ],
    );
}

#[test]
fn members_macros_and_constants_can_be_asked_for() {
    let yard = parcel();
    let out = yard.look(&["parcel", "Crate::put,CrateBuilder.size", "Packed::check", "Label::Text", "error", "pack!", "MOST", "Done", "deep"]);
    has(
        &out,
        &[
            "\n## Crate::put  use parcel::Crate\nparcel-core-2.1.0/src/inner/mod.rs:26\n// in impl<T: Clone> Crate<T>\n",
            "// Puts one more in. It fails when the crate is full\nfn put(&mut self, thing: T) -> Result<(), SendError>;\n",
            "\n## CrateBuilder::size  use parcel::CrateBuilder\n",
            "// in the trait Packed, which has to be in scope: use parcel::Packed\n",
            "// a case of the enum Label\nLabel::Text(String)\n",
            "\n## error  use parcel::error\n",
            "types: SendError\n",
            "\n## pack  use parcel::pack, or write parcel::pack!(...)\n",
            "pack!($($thing:expr),* $(,)?)\npack!($thing:expr; $count:expr)\n",
            "\npub const MOST: usize = 40;\n",
            "\npub type Done<T, E = error::SendError> = Result<T, E>;\n",
        ],
    );
    lacks(&out, &["@inner"]);
    // A member that no one asked for by its type is found, too.
    has(&yard.look(&["parcel", "put"]), &["## put: nothing of parcel by itself, but a member of\n", "// of parcel::Crate\n"]);
    // The name of the crate, or a module, may stand in front.
    has(&yard.look(&["parcel::error", "SendError"]), &["## error::SendError  use parcel::error::SendError\n"]);
    has(&yard.look(&["parcel::Crate"]), &["## Crate  use parcel::Crate\n"]);
    has(&yard.look(&["parcel", "parcel::Crate::new"]), &["## Crate::new  use parcel::Crate\n"]);
}

#[test]
fn a_wrong_name_gets_the_closest_ones() {
    let yard = parcel();
    let (code, out, _) = yard.look_in("", &["parcel", "Labels", "Crate::putt", "Crate::count"]);
    assert_eq!(code, 0, "one of them is there: {out}");
    has(&out, &["## Labels: not in parcel. Close: parcel::Label\n", "## Crate::putt: no such member. Close: put", "## Crate::count  use parcel::Crate: private, so only to read\n"]);
    assert_eq!(yard.look_in("", &["parcel", "Unheard"]).0, 1);
    let (code, _, err) = yard.look_in("", &["parsel"]);
    assert_eq!(code, 2);
    has(&err, &["parsel is not installed in ", "Close: parcel"]);
}

#[test]
fn a_feature_that_is_off_is_told_with_its_cure() {
    let yard = parcel();
    // The gate stands around a module, in a macro of the crate behind.
    let out = yard.look(&["parcel", "slow::wait", "store"]);
    has(&out, &["// NOT USABLE YET: needs feature `slow` of parcel-core, which is off here", "// needs feature `std` of parcel-core: on here\n"]);

    let manifest = "[features]\ndefault = [\"basic\"]\nbasic = []\nnet = [\"basic\", \"dep:wire\"]\nwire = [\"dep:wire\"]\nfull = [\"net\"]\n\n[dependencies]\nwire = { version = \"1\", optional = true }\n";
    let code = "#[cfg(feature = \"basic\")]\npub fn plain() {}\n#[cfg(feature = \"net\")]\npub mod net {\n    pub fn dial() {}\n    #[cfg(all(feature = \"full\", unix))]\n    pub fn all() {}\n}\n#[cfg(any(feature = \"net\", feature = \"basic\"))]\npub struct Either;\nimpl Either {\n    #[cfg(feature = \"net\")]\n    pub fn far(&self) {}\n    pub fn near(&self) {}\n}\n#[cfg(windows)]\npub fn pane() {}\n#[cfg(not(windows))]\npub fn hull() {}\n";
    // What the manifest of the project says decides.
    let of = |asked: &str, other: &str, names: &[&str]| {
        let yard = Yard::new(&format!("[dependencies]\n{asked}\n"));
        yard.lock(&["yard 0.1.0 port other", "port 1.0.0 wire", "wire 1.0.0", "other 1.0.0 port"]);
        yard.has("port", "1.0.0", manifest, &[("src/lib.rs", code)]).has("other", "1.0.0", &format!("[dependencies]\n{other}\n"), &[("src/lib.rs", "")]);
        yard.look(&[&["port"], names].concat())
    };
    let plain = "port = \"1\"";
    let out = of(plain, "", &["plain", "dial", "Either", "far", "pane", "hull"]);
    has(&out, &["// needs feature `basic`: on here\n", "// NOT USABLE YET: needs feature `net`, which is off here. Turn it on with: cargo add port --features net\n", "// needs feature `net` or feature `basic`: on here\n"]);
    if cfg!(not(windows)) {
        has(&out, &["// NOT on this machine: only with cfg(windows)\n", "// only with not cfg(windows), which holds on this machine\n"]);
    }
    has(&of(plain, "", &["Either"]), &["// far: NOT USABLE YET: needs feature `net`, which is off here. Turn it on with: cargo add port --features net\n", "  fn near(&self);\n"]);
    // The same for a member that was asked for alone.
    has(&of(plain, "", &["Either::far"]), &["## Either::far", "\n// NOT USABLE YET: needs feature `net`, which is off here. Turn it on with: cargo add port --features net\n", "\nfn far(&self);"]);
    has(&of("port = { version = \"1\", features = [\"full\"] }", "", &["dial"]), &["// needs feature `net`: on here\n"]);
    let bare = "port = { version = \"1\", default-features = false }";
    has(&of(bare, "", &["plain"]), &["features on: none", "// NOT USABLE YET: needs feature `basic`, which is off here. Turn it on with: cargo add port --features basic\n"]);
    // Cargo builds one crate for all, but one should not count on that.
    has(&of("port = \"1\"\nother = \"1\"", "port = { version = \"1\", features = [\"net\"] }", &["dial"]), &["// needs feature `net`: on here only because another crate turns it on"]);
    has(&of(plain, "", &["net"]), &["NOT USABLE YET: needs feature `net`"]);
    has(&of(plain, "", &["full"]), &["## full: a feature, off here. Turn it on with: cargo add port --features full\n// it turns on: net\n"]);
}

#[test]
fn the_version_is_the_one_that_the_nearest_manifest_asks_for() {
    let yard = Yard::new("[workspace]\nmembers = [\"tools\"]\n\n[dependencies]\nrope = \"2\"\nmiddle = \"1\"\n");
    yard.file("tools/Cargo.toml", "[package]\nname = \"tools\"\nversion = \"0.1.0\"\n\n[dependencies]\nold-rope = { package = \"rope\", version = \"1\" }\n");
    yard.file("tools/src/lib.rs", "");
    yard.lock(&["yard 0.1.0 rope@2.5.0 middle", "tools 0.1.0 rope@1.4.0", "rope 1.4.0", "rope 2.5.0", "middle 1.0.0 rope@1.4.0 thread", "thread 0.3.0", "gone 1.0.0"]);
    yard.has("rope", "1.4.0", "", &[("src/lib.rs", "pub struct Old;\n")]).has("rope", "2.5.0", "", &[("src/lib.rs", "pub struct New;\n")]).has("rope", "2.9.0", "", &[("src/lib.rs", "pub struct Newest;\n")]);
    yard.has("middle", "1.0.0", "", &[("src/lib.rs", "")]).has("thread", "0.3.0", "", &[("src/lib.rs", "pub struct Thread;\n")]);
    let first = |folder: &str, name: &str| yard.look_in(folder, &[name]).1;
    has(&first("", "rope"), &["rope 2.5.0\n", "Also locked, for other crates: 1.4.0\n", "types: New\n"]);
    // The renamed one works under both names.
    for name in ["old-rope", "old_rope", "rope"] {
        has(&first("tools", name), &["rope 1.4.0\n", "In code it is called `old_rope`\n", "\nold_rope (1)\n  types: Old\n"]);
    }
    has(&first("", "thread"), &["thread 0.3.0\n", "No Cargo.toml here asks for it, it only comes along with another crate. To use it: cargo add thread@0.3.0\n"]);
    let (code, out, err) = yard.look_in("", &["gone"]);
    assert_eq!((code, out.as_str()), (2, ""));
    has(&err, &["gone 1.0.0 is locked but not downloaded, so there is nothing to read. `cargo fetch` gets it"]);
}

#[test]
fn an_asked_version_that_is_not_downloaded_is_not_replaced() {
    let yard = Yard::new("[dependencies]\nrope = \"2\"\nmiddle = \"1\"\n");
    yard.lock(&["yard 0.1.0 rope@2.5.0 middle", "middle 1.0.0 rope@1.4.0", "rope 1.4.0", "rope 2.5.0"]);
    yard.has("rope", "1.4.0", "", &[("src/lib.rs", "pub struct Old;\n")]);
    let (code, _, err) = yard.look_in("", &["rope"]);
    assert_eq!(code, 2, "{err}");
    has(&err, &["rope 2.5.0 is locked but not downloaded"]);
}

#[test]
fn crates_of_the_project_and_of_git_are_read_where_they_are() {
    let yard = Yard::new("[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.dependencies]\nshared-parts = { path = \"crates/parts\", features = [\"loud\"] }\n\n[dependencies]\nshared-parts.workspace = true\nfar-tool = { git = \"https://example.com/example-org/far.git\" }\n");
    yard.file("crates/parts/Cargo.toml", "[package]\nname = \"shared-parts\"\nversion = \"0.2.0\"\n\n[features]\nloud = []\n\n[lib]\nname = \"parts\"\npath = \"lib/parts.rs\"\n");
    yard.file("crates/parts/lib/parts.rs", "/// Turns.\npub struct Gear { pub teeth: u32 }\n#[cfg(feature = \"loud\")]\npub fn ring() {}\n");
    yard.file("crates/spare/Cargo.toml", "[package]\nname = \"spare\"\nversion = \"0.1.0\"\n");
    yard.file("crates/spare/src/lib.rs", "pub struct Wheel;\n");
    let commit = "0123456789abcdef0123456789abcdef01234567";
    yard.file("Cargo.lock", &format!("[[package]]\nname = \"yard\"\nversion = \"0.1.0\"\ndependencies = [\n \"far-tool\",\n \"shared-parts\",\n]\n\n[[package]]\nname = \"shared-parts\"\nversion = \"0.2.0\"\n\n[[package]]\nname = \"spare\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"far-tool\"\nversion = \"3.0.0\"\nsource = \"git+https://example.com/example-org/far.git#{commit}\"\n"));
    write(yard.home.path(), ".cargo/git/checkouts/far-00ff00ff00ff00ff/0123456/tool/Cargo.toml", "[package]\nname = \"far-tool\"\nversion = \"3.0.0\"\n");
    write(yard.home.path(), ".cargo/git/checkouts/far-00ff00ff00ff00ff/0123456/tool/src/lib.rs", "pub fn reach() {}\n");
    let out = yard.look(&["shared-parts", "Gear", "ring"]);
    has(&out, &["shared-parts 0.2.0  (features on: loud)\n", "In code it is called `parts`\n", "## Gear  use parts::Gear\ncrates/parts/lib/parts.rs:2\n", "  pub teeth: u32,\n", "// needs feature `loud`: on here\n"]);
    has(&yard.look(&["parts", "Gear"]), &["use parts::Gear\n"]);
    has(&yard.look(&["far_tool", "reach"]), &["far-tool 3.0.0\n", "## reach  use far_tool::reach\ntool/src/lib.rs:1\n"]);
    has(&yard.look(&["spare", "Wheel"]), &["No Cargo.toml here asks for it. To use it: cargo add spare --path crates/spare\n", "## Wheel  use spare::Wheel\n"]);
    let (_, own, _) = yard.look_in("crates/parts", &["shared-parts"]);
    has(&own, &["It is the crate you are in: from its own files the paths begin with `crate`\n"]);
}

#[test]
fn what_cannot_be_read_is_left_out_and_told() {
    let yard = Yard::new("[dependencies]\nodd = \"1\"\n");
    yard.lock(&["yard 0.1.0 odd", "odd 1.0.0"]);
    let code = "mod broken;\nmod round { pub use super::*; pub use super::other::*; }\npub mod other { pub use super::round::*; pub struct Fine; pub use crate::Lost; }\npub use round::*;\ninclude!(concat!(env!(\"OUT_DIR\"), \"/more.rs\"));\nunknown! { pub struct Inside => u8; }\nmacro_rules! again { ($x:tt) => { again!($x); } }\nagain!(a);\npub use std::fmt::Debug as Shown;\n";
    yard.has("odd", "1.0.0", "", &[("src/lib.rs", code), ("src/broken.rs", "pub fn (")]);
    let out = yard.look(&["odd", "Fine", "Shown", "Inside"]);
    has(&out, &["Its build script writes a part of it, which is not in here\n", "Could not be parsed: odd-1.0.0/src/broken.rs\n", "pub struct Fine;\n", "// of the standard library\npub use std::fmt::Debug;\n", "// declared inside the macro `unknown!`, which adds to it\n"]);
    // A crate with only a program has nothing to use.
    yard.has("odd", "1.0.0", "[[bin]]\nname = \"odd\"\npath = \"src/main.rs\"\n", &[]);
    std::fs::remove_file(yard.home.path().join(".cargo/registry/src/index/odd-1.0.0/src/lib.rs")).unwrap();
    let (code, _, err) = yard.look_in("", &["odd"]);
    assert_eq!(code, 2);
    has(&err, &["odd 1.0.0 has no library to use, only programs"]);
}

#[test]
fn an_answer_fits_into_one_result() {
    let yard = Yard::new("[dependencies]\nwide = \"1\"\n");
    yard.lock(&["yard 0.1.0 wide", "wide 1.0.0"]);
    let words = "It says a lot about what it does and why one would want to. ".repeat(6);
    let mut code = String::new();
    for at in 0..60 {
        code.push_str(&format!("/// Options {at}. {words}\n#[derive(Default)]\npub struct Part{at}Options {{\n"));
        (0..30).for_each(|field| code.push_str(&format!("    /// Field {field}. {words}\n    pub field_{field}: Option<Part{}Options>,\n", (at + 1) % 60)));
        code.push_str(&format!("}}\n/// Runs {at}. {words}\npub fn run_{at}(options: Part{at}Options) -> Part{}Options {{ options.field_1.unwrap() }}\n", (at + 1) % 60));
    }
    for module in 0..300 {
        code.push_str(&format!("pub mod module_{module} {{ {} }}\n", (0..40).map(|name| format!("pub struct SomewhatLongName{name};")).collect::<String>()));
    }
    yard.has("wide", "1.0.0", "", &[("src/lib.rs", &code)]);
    let names: Vec<String> = (0..12).map(|at| format!("run_{at}")).collect();
    let asked: Vec<&str> = ["wide"].into_iter().chain(names.iter().map(String::as_str)).collect();
    for args in [asked.as_slice(), &["wide"]] {
        let out = yard.look(args);
        assert!(out.chars().count() < 28_000, "{} characters", out.chars().count());
        has(&out, &["eft out"]);
        lacks(&out[out.len() / 2..], &["\u{0}"]);
    }
    let out = yard.look(&asked);
    names.iter().for_each(|name| has(&out, &[&format!("## {name}  use wide::{name}\n"), &format!("pub fn {name}(options: ")]));
}

#[test]
fn a_name_that_both_worlds_have_can_be_chosen() {
    let yard = Yard::new("[dependencies]\nbasket = \"1\"\nleaf = \"1\"\n");
    yard.lock(&["yard 0.1.0 basket leaf", "basket 1.0.0", "leaf 1.0.0", "twig 1.0.0"]);
    yard.has("basket", "1.0.0", "", &[("src/lib.rs", "pub struct Woven;\n")]).has("leaf", "1.0.0", "", &[("src/lib.rs", "pub struct Green;\n")]).has("twig", "1.0.0", "", &[("src/lib.rs", "pub struct Thin;\n")]);
    yard.file("package.json", r#"{ "dependencies": { "basket": "3.0.0", "flower": "1.0.0", "twig": "1.0.0" } }"#);
    for name in ["basket", "flower", "leaf", "twig"] {
        yard.file(&format!("node_modules/{name}/package.json"), &format!(r#"{{ "name": "{name}", "version": "3.0.0", "types": "index.d.ts" }}"#));
        yard.file(&format!("node_modules/{name}/index.d.ts"), "export declare const plastic: number;\n");
    }
    let (code, _, err) = yard.look_in("", &["basket", "Woven"]);
    assert_eq!(code, 2);
    has(&err, &["basket is an npm package and a crate here. Ask for one of them: byheart look npm:basket, or byheart look crate:basket"]);
    has(&yard.look(&["crate:basket", "Woven"]), &["use basket::Woven\n"]);
    has(&yard.look(&["npm:basket", "plastic"]), &["basket 3.0.0", "plastic"]);
    has(&yard.look(&["flower", "plastic"]), &["flower 3.0.0"]);
    // Where only one is asked for, that one is meant.
    has(&yard.look(&["leaf", "Green"]), &["use leaf::Green\n", "There is an npm package of this name here, too: byheart look npm:leaf\n"]);
    has(&yard.look(&["twig", "plastic"]), &["twig 3.0.0", "There is a crate of this name here, too: byheart look crate:twig\n"]);

    let told = |folder: &Path| {
        let out = byheart(yard.home.path(), folder, &["nudge", "--agent", "claude"], &serde_json::json!({ "cwd": folder, "hook_event_name": "SessionStart" }).to_string());
        serde_json::from_slice::<Value>(&out.stdout).map(|out| out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()).unwrap_or_default()
    };
    let both = told(yard.repo.path());
    has(&both, &["Installed here: basket 3.0.0, flower 3.0.0, twig 3.0.0.", "Crates here: basket 1.0.0, leaf 1.0.0.", "look <package> <names>", "look <crate> <names>", "It takes the place of searching node_modules and ~/.cargo"]);
    std::fs::remove_dir_all(yard.repo.path().join("node_modules")).unwrap();
    let crates = told(yard.repo.path());
    has(&crates, &["Crates here: basket 1.0.0, leaf 1.0.0.", "reading the source of crates."]);
    lacks(&crates, &["npm"]);
}

#[test]
fn what_stands_in_the_call_of_a_macro_is_told_and_never_denied() {
    let yard = Yard::new("calls");
    yard.file("Cargo.toml", "[package]\nname = \"yard\"\nversion = \"0.1.0\"\n\n[dependencies]\ncrane = \"1\"\n");
    yard.lock(&["yard 0.1.0 crane", "crane 1.0.0"]);
    let code = r#"
        /// Lifts things.
        pub struct Crane { arm: Arm }
        struct Arm;
        impl Crane {
            foreign::delegate! {
                to self.arm {
                    /// Lifts one thing.
                    pub fn lift(&mut self, weight: u32) -> Result<(), Broken>;
                    /// Lets go of it.
                    pub fn release(&mut self) = drop_it;
                    pub fn turn<T: Into<f32>>(&mut self, by: T) => { fn inside() {} self.arm.turn(by.into()) }
                    #[cfg(feature = "radio")]
                    pub fn call(&self) -> bool;
                    fn secret(&self);
                }
            }
        }
        impl Crane {
            cfg_if::cfg_if! {
                if #[cfg(feature = "radio")] { pub fn tune(&self) {} } else { pub fn wave(&self) {} }
            }
        }
        /// It broke.
        pub enum Broken { Rope }

        /// All its macros can be read.
        pub struct Hook;
        macro_rules! methods {
            ($($name:ident -> $ty:ty;)*) => { $( methods!(@one $name, $ty); )* };
            (@one $name:ident, $ty:ty) => {
                /// Written in two rounds.
                pub fn $name(&self) -> $ty { Default::default() }
            };
        }
        impl Hook { methods! { size -> u8; weight -> u32; } }

        /// Watches.
        pub trait Watch {
            fn see(&self);
            foreign::more! { fn hear(&self) -> bool; fn both(&self) { self.see() } }
        }

        foreign::declare! {
            kind = heavy;
            /// Holds a crane.
            pub struct Base { pub width: u32 } on ground;
            /// Makes one.
            pub fn build(width: u32) -> Base = make;
            impl Base { pub fn level(&self) -> u8 = level_of; }
            names: Tower;
        }

        /// Made by a derive.
        #[derive(Clone, foreign::Builder)]
        pub struct Load { pub weight: u32 }

        #[foreign::exported]
        impl Load { pub fn plain(&self) {} }
    "#;
    yard.has("crane", "1.0.0", "[features]\nradio = []\n", &[("src/lib.rs", code)]);

    let out = yard.look(&["crane", "Crane", "Hook", "Watch", "Base", "build"]);
    has(&out, &[
        "  fn lift(&mut self, weight: u32) -> Result<(), Broken>; // Lifts one thing\n",
        "  fn release(&mut self); // Lets go of it\n",
        "  fn turn<T: Into<f32>>(&mut self, by: T);\n",
        "// call, tune: NOT USABLE YET: needs feature `radio`",
        "  fn wave(&self);\n",
        "// `foreign::delegate!` may write more of it, which is not read in full here\n",
        "  fn size(&self) -> u8; // Written in two rounds\n",
        "  fn weight(&self) -> u32; // Written in two rounds\n",
        "  fn hear(&self) -> bool;",
        "  fn both(&self);",
        "pub struct Base {\n  pub width: u32,\n}",
        "  fn level(&self) -> u8;\n",
        "// Makes one\npub fn build(width: u32) -> Base;\n",
    ]);
    lacks(&out, &["secret", "inside", "drop_it", "`methods!`"]);

    // The members alone, where they stand.
    let out = yard.look(&["crane", "Crane.lift", "Hook::weight", "Base::level"]);
    has(&out, &["## Crane::lift  use crane::Crane\ncrane-1.0.0/src/lib.rs:9\n", "## Hook::weight  use crane::Hook\n", "## Base::level  use crane::Base\n"]);

    // Only what was read in full can be denied.
    let out = yard.look(&["crane", "Hook", "Crane::sway", "Crane::lifts", "Hook::sway", "Base::sway", "Load::builder", "Tower"]);
    has(&out, &[
        "## Crane::sway: not seen in Crane, but it may be there: `foreign::delegate!` can write it",
        "## Crane::lifts: not seen in Crane, but it may be there: `foreign::delegate!` can write it, which is not read in full here. Search for it in the source before you decide. Close: lift. This is lift",
        "## Hook::sway: no such member",
        "## Base::sway: not seen in Base, but it may be there: `foreign::declare!` can write it",
        "## Load::builder: not seen in Load, but it may be there: `#[foreign::exported]` or `#[derive(Builder)]` can write it",
        "## Tower: not seen in crane, but it may be there: it stands in a call of `foreign::declare!`",
    ]);
}

#[test]
fn what_a_trait_of_the_standard_library_gives_is_never_denied() {
    let yard = Yard::new("[dependencies]\ncrane = \"1\"\n");
    yard.lock(&["yard 0.1.0 crane", "crane 1.0.0"]);
    let code = r#"
        /// Goes through the hooks.
        #[derive(Clone)]
        pub struct Hooks { left: u32 }
        impl Hooks { pub fn left(&self) -> u32 { self.left } }
        impl Iterator for Hooks { type Item = u32; fn next(&mut self) -> Option<u32> { None } }

        /// Bytes on a hook.
        pub struct Load(Vec<u8>);
        impl std::ops::Deref for Load { type Target = [u8]; fn deref(&self) -> &[u8] { &self.0 } }

        /// Only a number.
        #[derive(Debug)]
        pub struct Weight(pub u32);
        impl std::fmt::Display for Weight { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{}", self.0) } }
    "#;
    yard.has("crane", "1.0.0", "", &[("src/lib.rs", code)]);

    let out = yard.look(&["crane", "Hooks::map", "Hooks::clone", "Load::first", "Weight::to_string", "Weight::clone", "Weight::into"]);
    has(&out, &[
        "## Hooks::map: not declared here. Hooks also has what comes with Iterator, which is not listed",
        "## Hooks::clone: it has this from the trait Clone. The type: use crane::Hooks",
        "## Load::first: not declared here. Load also has what comes with Deref<Target = [u8]>, which is not listed",
        "## Weight::to_string: it has this from the trait Display. The type: use crane::Weight",
        "## Weight::clone: no such member",
        "## Weight::into: it has this from the trait Into.",
    ]);
}

#[test]
fn a_macro_that_is_declared_for_two_cases_drops_nothing() {
    let yard = Yard::new("[dependencies]\ndice = \"1\"\n");
    let two = "#[cfg(not(far_away))]\n#[macro_use]\nmod on { macro_rules! when_far { ($($t:tt)*) => { $($t)* }; } }\n#[cfg(far_away)]\n#[macro_use]\nmod off { macro_rules! when_far { ($($t:tt)*) => {}; } }\n";
    yard.has("dice", "1.0.0", "", &[("src/lib.rs", &format!("{two}when_far! {{\n/// Six sides.\npub struct Dice;\n}}\n"))]);
    yard.lock(&["dice 1.0.0", "yard 0.1.0 dice"]);
    has(&yard.look(&["dice", "Dice"]), &["use dice::Dice", "// Six sides"]);
}

#[test]
fn a_long_chain_of_macro_calls_is_followed() {
    let yard = Yard::new("[dependencies]\ndice = \"1\"\n");
    let sides: String = (0..60).map(|side| format!("S{side},\n")).collect();
    let rules = "macro_rules! sides {\n    (@take { $v:vis $name:ident [$($done:tt)*] }) => { $v enum $name { $($done)* } };\n    (@take { $v:vis $name:ident [$($done:tt)*] } $one:ident, $($more:tt)*) => { sides! { @take { $v $name [$($done)* $one,] } $($more)* } };\n    ($v:vis enum $name:ident { $($all:tt)* }) => { sides! { @take { $v $name [] } $($all)* } };\n}\n";
    yard.has("dice", "1.0.0", "", &[("src/lib.rs", &format!("{rules}sides! {{ pub enum Side {{\n{sides}}} }}\n"))]);
    yard.lock(&["dice 1.0.0", "yard 0.1.0 dice"]);
    has(&yard.look(&["dice", "Side"]), &["use dice::Side", "pub enum Side {", "S59"]);
}
