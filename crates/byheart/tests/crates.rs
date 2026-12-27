//! Rust claims, checked against the lock file above each file.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{byheart, log, log_of, write, wrote};
use serde_json::{Value, json};

/// The verdict on every package and name in the newest report.
fn verdicts(home: &Path, repo: &Path) -> BTreeMap<String, String> {
    let audit = byheart(home, repo, &["audit", "--json"], "");
    let audit: Value = serde_json::from_slice(&audit.stdout).unwrap();
    let text = |finding: &Value, key: &str| finding[key].as_str().unwrap_or_default().to_owned();
    audit[0]["findings"].as_array().unwrap().iter().map(|finding| (text(finding, "text"), text(&finding["check"], "verdict"))).collect()
}

#[test]
fn a_lock_file_below_the_repository_counts() {
    let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, parent) = (home.path(), folder.path().canonicalize().unwrap());
    write(home, ".cargo/registry/src/index/shell-kit-1.2.0/src/lib.rs", "pub struct Builder;\n");
    write(home, ".cargo/registry/src/index/shell-kit-1.2.0/Cargo.toml", "[package]\nname = \"shell-kit\"\n\n[lib]\nname = \"shell_kit\"\n");
    let repo = parent.join("app");
    write(&repo, "src-app/Cargo.lock", "[[package]]\nname = \"shell-kit\"\nversion = \"1.2.0\"\nsource = \"registry\"\n");
    let manifest = write(&repo, "src-app/Cargo.toml", "[package]\nname = \"app\"\n\n[dependencies]\nshell-kit = \"1\"\n");
    let code = write(&repo, "src-app/src/run.rs", "use shell_kit::{Builder, Bilder};\nuse shel_kit::Other;\n");
    let calls = [wrote(&manifest), wrote(&code)];
    let wanted = [("1", "holds"), ("Bilder", "missing"), ("Builder", "holds"), ("Other", "open"), ("shel_kit", "missing"), ("shell_kit", "holds")];
    // The session may also have begun in the folder above all projects.
    for began in [&repo, &parent] {
        log(&log_of(home, began, "one"), began, 0, &json!({}), &calls);
        assert_eq!(verdicts(home, began), wanted.map(|(name, verdict)| (name.to_owned(), verdict.to_owned())).into(), "{}", began.display());
    }
}

#[test]
fn a_library_may_have_another_name_than_its_crate() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    let locked = ["sound-rs", "tone", "far-rs", "app"].map(|name| format!("[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\n"));
    write(&repo, "Cargo.lock", &locked.concat());
    for (name, library) in [("sound-rs", "sound"), ("tone", "tone")] {
        write(home, &format!(".cargo/registry/src/index/{name}-0.1.0/Cargo.toml"), &format!("[package]\nname = \"{name}\"\n\n[lib]\nname = \"{library}\"\npath = \"src/lib.rs\"\n\n[[test]]\nname = \"x\"\n"));
        write(home, &format!(".cargo/registry/src/index/{name}-0.1.0/src/lib.rs"), "pub struct Unit;\n");
    }
    let manifest = "[package]\nname = \"app\"\n\n[dependencies]\nsound-rs = \"0.1\"\npitch = { version = \"0.1\", package = \"tone\" }\n";
    write(&repo, "Cargo.toml", manifest);
    let code = write(&repo, "src/main.rs", "use sound::Unit;\nuse pitch::Unity;\nuse noise::Thing;\n");
    log(&log_of(home, &repo, "one"), &repo, 0, &json!({}), &[wrote(&code)]);
    let found = verdicts(home, &repo);
    let of = |name: &str| found[name].as_str();
    assert_eq!([of("sound"), of("Unit"), of("pitch"), of("Unity"), of("noise")], ["holds", "holds", "holds", "missing", "missing"], "{found:?}");
    // A dependency that is not on this machine may be the one that brings it.
    write(&repo, "Cargo.toml", &format!("{manifest}far-rs = \"0.1\"\n"));
    assert_eq!(verdicts(home, &repo)["noise"], "open");
    // The same name in the other forms a manifest has, and what comes with the
    // compiler.
    let code = write(&repo, "src/main.rs", "use proc_macro::TokenStream;\nuse pitch::Unit;\n");
    log(&log_of(home, &repo, "one"), &repo, 0, &json!({}), &[wrote(&code)]);
    for form in ["[dependencies.pitch]\nversion = \"0.1\"\npackage = \"tone\"\n", "[dependencies]\npitch = { version = '0.1', package = 'tone' }\n"] {
        write(&repo, "Cargo.toml", &format!("[package]\nname = \"app\"\n\n{form}"));
        assert_eq!(verdicts(home, &repo), [("pitch", "holds"), ("Unit", "holds")].map(|(name, verdict)| (name.to_owned(), verdict.to_owned())).into(), "{form}");
    }
}

/// What the agent hears right after it wrote a file.
fn warned(home: &Path, repo: &Path, code: &str) -> String {
    let file = write(repo, "src/main.rs", code);
    let payload = json!({ "hook_event_name": "PostToolUse", "session_id": "one", "cwd": repo, "tool_name": "Write", "tool_input": { "file_path": file, "content": code }, "tool_response": {} });
    let out = byheart(home, repo, &["nudge", "--agent", "claude"], &payload.to_string()).stdout;
    let answer: Value = serde_json::from_slice(&out).unwrap_or_default();
    answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()
}

/// A crate with a module, a private one, a feature and what it cannot show.
fn yard(home: &Path, repo: &Path, more: &str) {
    write(repo, "Cargo.toml", "[package]\nname = \"yard\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\ndice = \"2\"\n");
    write(repo, "Cargo.lock", "version = 4\n\n[[package]]\nname = \"dice\"\nversion = \"2.0.0\"\nsource = \"registry+https://example.com/index\"\n\n[[package]]\nname = \"yard\"\nversion = \"0.1.0\"\ndependencies = [\n \"dice\",\n]\n");
    let dir = ".cargo/registry/src/index/dice-2.0.0";
    write(home, &format!("{dir}/Cargo.toml"), "[package]\nname = \"dice\"\nversion = \"2.0.0\"\nedition = \"2021\"\n\n[features]\nnet = []\n");
    write(home, &format!("{dir}/src/lib.rs"), &format!("mod inner {{ pub struct Hidden; pub struct Open; }}\npub use inner::Open;\npub mod seq {{ pub trait Pick {{}} pub enum Side {{ Left, Right }} }}\n#[cfg(feature = \"net\")]\npub mod net {{ pub struct Socket; }}\npub fn roll() -> u8 {{ 4 }}\n{more}"));
    write(home, &format!("{dir}/CHANGELOG.md"), "# Changes\n\n- Renamed `throw_all` to `roll`\n");
}

#[test]
fn a_wrong_path_into_a_crate_is_told_at_once() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    yard(home, &repo, "");
    let right = "mod own;\nuse dice::{self, Open, seq::{Pick as P, Side::{self, Left}}};\nuse dice::seq::*;\nuse own::Nothing;\nfn main() { dice::roll(); dice::seq::Side::Right; own::go(); dice::Open::new(); }\n";
    assert_eq!(warned(home, &repo, right), "");
    let wrong = "use dice::{Pick, seq::Dise};\nuse dice::inner::Hidden;\nuse dice::net::Socket;\nfn main() { dice::throw_all(); dice::rol(); }\n";
    let said = warned(home, &repo, wrong);
    for want in [
        "dice 2.0.0 has no `dice::Pick`. It is at `dice::seq::Pick`",
        "dice 2.0.0 has no `dice::seq::Dise`",
        "`dice::inner` is private in dice 2.0.0",
        "needs the feature `net` of dice 2.0.0, which is not on in Cargo.toml",
        "dice 2.0.0 has no `dice::throw_all`. Its changelog says: Renamed `throw_all` to `roll`",
        "dice 2.0.0 has no `dice::rol`. dice has `roll`",
    ] {
        assert!(said.contains(want), "no `{want}` in:\n{said}");
    }
    assert_eq!(said.lines().count(), 7, "{said}");
    let many = warned(home, &repo, "use dice::inner::{A, B, C, D, E, F};\n");
    assert!(many.ends_with("`dice::inner` is private in dice 2.0.0: so it is for `E`, `F` too") && many.lines().count() == 6, "{many}");
    // Code that is only there with the feature may need it.
    assert_eq!(warned(home, &repo, "#[cfg(feature = \"net\")]\nuse dice::net::Socket;\n"), "");
}

#[test]
fn a_call_that_a_type_of_a_crate_does_not_have_is_told_at_once() {
    const MORE: &str = "pub struct Cup { size: u8 }\nimpl Cup {\n    pub fn new() -> Self { Self { size: 6 } }\n    pub fn open(name: &str) -> Result<Self, u8> { Err(0) }\n    pub async fn wait() -> Cup { Self::new() }\n    pub fn sides() -> u8 { 6 }\n    pub fn throw(&self) -> u8 { self.size }\n    fn inside(&self) {}\n}\nimpl seq::Pick for Cup {}\n#[derive(Clone)]\npub struct Smart;\nimpl std::ops::Deref for Smart { type Target = Cup; fn deref(&self) -> &Cup { todo!() } }\n#[magic]\npub struct Magic;\npub trait Shake { fn shake(&self); }\nimpl<T> Shake for T { fn shake(&self) {} }\npub trait Extra { fn extra(&self) {} }\n";
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    yard(home, &repo, MORE);
    let told = |code: &str| warned(home, &repo, code);
    let wrong = "use dice::{Cup, seq::Side};\nfn a() { let cup = Cup::new(); cup.thorw(); cup.throw(); Cup::news(); }\nfn b(cup: &Cup) { cup.roll_all(); }\nasync fn c() -> Result<(), u8> { let one = Cup::open(\"a\")?; one.trow(); let two = Cup::wait().await; two.thro(); let three: Cup = make(); three.throws(); Ok(()) }\nfn d() { dice::Cup::side(); Side::Middle(1); }\nfn dice() {}\n";
    let said = told(wrong);
    for want in [
        "These calls do not fit the installed packages:",
        "- cup.thorw in src/main.rs:2: `dice::Cup` of dice 2.0.0 has no `thorw`. Close: `throw`",
        "- Cup::news in src/main.rs:2: `dice::Cup` of dice 2.0.0 has no `news`. Close: `new`",
        "- cup.roll_all in src/main.rs:3: `dice::Cup` of dice 2.0.0 has no `roll_all`. It has `new`, `open`, `sides`, `throw`, `wait`",
        "- one.trow in src/main.rs:4:",
        "- two.thro in src/main.rs:4:",
        "- three.throws in src/main.rs:4:",
        "- dice::Cup::side in src/main.rs:5:",
        "- Side::Middle in src/main.rs:5: `dice::seq::Side` of dice 2.0.0 has no `Middle`. It has `Left`, `Right`",
    ] {
        assert!(said.contains(want), "no `{want}` in:\n{said}");
    }
    assert_eq!(said.lines().count(), 9, "{said}");
    for right in [
        // What the type has, or gets from what is always there.
        "use dice::Cup;\nfn a() { let cup = Cup::new(); cup.throw(); cup.clone(); cup.shake(); cup.inside(); cup.into(); Cup::from(1); }\n",
        // Not sure which type it is.
        "use dice::Cup;\nfn a() { let cup = Cup::new(); let cup = cup.throw(); cup.pow_of(2); }\n",
        "use dice::Cup;\nfn a() { let six = Cup::sides(); six.pow_of(2); let cup = Cup::open(\"a\"); cup.map_it(2); let two = Cup::wait(); two.pin_it(); }\n",
        "use dice::Cup;\nfn a() { let cup = Cup::new(); [1].iter().map(|cup| cup.pow_of(2)); }\n",
        "use dice::Cup;\nfn a() { let cup = Cup::new(); swap! { let cup = 1; } cup.pow_of(2); }\n",
        "use dice::Cup;\nfn a<Cup: Own>() { Cup::made(); }\n",
        // `Deref`, and a macro that may write more.
        "use dice::{Smart, Magic};\nfn a(one: Smart, two: Magic) { one.anything(); two.anything(); }\n",
        // A trait in scope.
        "use dice::Cup;\ntrait Own { fn own(&self); }\nimpl Own for Cup { fn own(&self) {} }\nfn a(cup: Cup) { cup.own(); }\n",
        "use dice::{Cup, Extra};\nfn a(cup: Cup) { cup.extra(); }\n",
        "use dice::Cup;\nuse other::*;\nfn a(cup: Cup) { cup.anything(); }\n",
        "use dice::Cup;\nuse other::Thing;\nfn a(cup: Cup) { cup.anything(); }\n",
        "use dice::Cup;\ninclude!(\"made.rs\");\nfn a(cup: Cup) { cup.anything(); }\n",
        // Another build has other code.
        "use dice::Cup;\n#[cfg(feature = \"next\")]\nfn a(cup: Cup) { cup.anything(); }\n",
    ] {
        assert_eq!(told(right), "", "{right}");
    }
    for more in ["include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n", "make! { impl Cup { anything } }\n"] {
        yard(home, &repo, &format!("{MORE}{more}"));
        assert_eq!(told("use dice::Cup;\nfn a(cup: Cup) { cup.anything(); }\n"), "", "{more}");
    }
}

#[test]
fn what_a_crate_does_not_show_is_not_called_wrong() {
    for more in ["include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n", "make! { Pick }\n", "pub use far_away::*;\n"] {
        let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
        yard(home, &repo, more);
        assert_eq!(warned(home, &repo, "use dice::Pick;\nfn main() {}\n"), "", "{more}");
    }
}

#[test]
fn a_feature_is_only_called_off_when_that_is_known() {
    let code = "use dice::net::Socket;\nfn main() {}\n";
    let yards = |manifest: &str, locked: &str| {
        let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
        yard(home, &repo, "");
        let add = |file: &str, more: &str| write(&repo, file, &(std::fs::read_to_string(repo.join(file)).unwrap() + more));
        add("Cargo.toml", manifest);
        add("Cargo.lock", locked);
        warned(home, &repo, code)
    };
    assert!(yards("", "").contains("needs the feature `net`"));
    assert_eq!(yards("\n[features]\nonline = [\"dice/net\"]\n", ""), "", "a feature of the project may turn it on");
    assert_eq!(yards("", "\n[[package]]\nname = \"far\"\nversion = \"1.0.0\"\nsource = \"registry+https://example.com/index\"\ndependencies = [\n \"dice\",\n]\n"), "", "a crate that is not here may turn it on");
}

#[test]
fn code_for_another_system_is_left_alone() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    yard(home, &repo, "");
    let code = "use dice::Nothing;\nfn main() {}\n";
    assert!(warned(home, &repo, code).contains("has no `dice::Nothing`"));
    write(&repo, "Cargo.toml", "[package]\nname = \"yard\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[target.'cfg(target_os = \"plan9\")'.dependencies]\ndice = \"2\"\n");
    assert_eq!(warned(home, &repo, code), "");
}

#[test]
fn what_a_build_script_writes_is_known_from_the_script() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    yard(home, &repo, "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n");
    write(home, ".cargo/registry/src/index/dice-2.0.0/build.rs", "fn main() { std::fs::write(out(), \"pub struct Made;\").unwrap(); }\n");
    let said = warned(home, &repo, "use dice::{Made, Mode};\nfn main() {}\n");
    assert!(said.contains("has no `dice::Mode`") && !said.contains("`dice::Made`"), "{said}");
}

#[test]
fn a_crate_that_only_another_one_asks_for_has_no_name_here() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, repo) = (home.path(), repo.path().canonicalize().unwrap());
    yard(home, &repo, "");
    write(home, ".cargo/registry/src/index/felt-1.0.0/Cargo.toml", "[package]\nname = \"felt\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
    write(home, ".cargo/registry/src/index/felt-1.0.0/src/lib.rs", "pub struct Green;\n");
    let source = "source = \"registry+https://example.com/index\"";
    write(&repo, "Cargo.lock", &format!("version = 4\n\n[[package]]\nname = \"dice\"\nversion = \"2.0.0\"\n{source}\ndependencies = [\n \"felt\",\n]\n\n[[package]]\nname = \"felt\"\nversion = \"1.0.0\"\n{source}\n\n[[package]]\nname = \"yard\"\nversion = \"0.1.0\"\ndependencies = [\n \"dice\",\n]\n"));
    // Whoever calls the macro has another `felt`.
    assert_eq!(warned(home, &repo, "macro_rules! lay { () => { felt::Red::new() } }\n"), "");
}
