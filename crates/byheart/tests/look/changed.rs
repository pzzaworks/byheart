//! What a new version of a package changes for the names that a project uses.

use std::process::Command;

use super::common::{byheart, write};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Desk {
    home: TempDir,
    repo: TempDir,
}

const OLD: &str = r#"/** Sends it. */
export declare function send(to: string, options?: Options): Job;
export declare function stop(): void;
export declare function plain(a: string): string;
export declare function later(a: string): string;
export interface Options { retries?: number; repeat?: string; other?: string }
export declare class Job { constructor(name: string); remove(): void; wait(): string; }
"#;
const NEW: &str = r#"/** Sends it. */
export declare function send(to: string, options?: Options): Promise<Job>;
export declare function plain<T>(a: string, more?: T): string;
/** @deprecated Use `plain` instead. */
export declare function later(a: string): string;
export interface Options { retries?: string; other?: number; }
export declare class Job { constructor(name: string, id: number); wait(): string; }
"#;
const CODE: &str = r#"import { send, stop, plain, later, never, Job } from "post";
stop();
send("a", { retries: 3 });
plain("a"); later("b"); never();
const job = new Job("a");
job.remove();
job.wait();
"#;

impl Desk {
    /// A project on the new version, with the old one beside it.
    fn web() -> Self {
        let desk = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        desk.file("package.json", r#"{ "dependencies": { "post": "^2.0.0" } }"#);
        desk.package("node_modules/post", "2.0.0", NEW);
        desk.package("node_modules/.pnpm/post@1.4.0/node_modules/post", "1.4.0", OLD);
        desk.file("lib/send.ts", CODE);
        desk
    }

    fn file(&self, path: &str, text: &str) {
        write(self.repo.path(), path, text);
    }

    fn package(&self, dir: &str, version: &str, types: &str) {
        self.file(&format!("{dir}/package.json"), &format!(r#"{{ "name": "post", "version": "{version}", "types": "index.d.ts" }}"#));
        self.file(&format!("{dir}/index.d.ts"), types);
    }

    fn git(&self, args: &[&str]) {
        let who = ["-c", "user.name=dev", "-c", "user.email=dev@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        assert!(Command::new("git").args(who).args(args).current_dir(self.repo.path()).env("HOME", self.home.path()).output().unwrap().status.success(), "{args:?}");
    }

    fn changed(&self, args: &[&str]) -> (i32, String) {
        let out = byheart(self.home.path(), &self.repo.path().canonicalize().unwrap(), &[&["changed"], args].concat(), "");
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
    }
}

#[track_caller]
fn has(text: &str, wanted: &[&str]) {
    for want in wanted {
        assert!(text.contains(want), "no `{want}` in:\n{text}");
    }
}

/// What stands under a title.
fn under<'a>(text: &'a str, title: &str) -> &'a str {
    text.split_once(&format!("\n{title}:\n")).unwrap_or_else(|| panic!("no {title} in:\n{text}")).1.split("\n\n").next().unwrap()
}

#[test]
fn only_what_this_project_uses_is_compared() {
    let desk = Desk::web();
    desk.file("node_modules/post/CHANGELOG.md", "# Changelog\n\n## 2.0.0\n\n### Breaking\n\n- Something about the server\n- `stop` was removed, close the process\n\n### Fixes\n\n- A colour\n\n## 1.4.0\n\n- Removed `old`\n");
    let (code, text) = desk.changed(&["post", "--from", "1.4.0"]);
    assert_eq!(code, 1, "{text}");
    has(&text, &["post 1.4.0 -> 2.0.0"]);
    let gone = under(&text, "Gone");
    has(gone, &["- stop, used in lib/send.ts:2", "- Job.remove, used in lib/send.ts:6"]);
    let changed = under(&text, "Changed");
    has(changed, &["- send, used in lib/send.ts:3", "before: function send(to: string, options?: Options): Job", "now:    function send(to: string, options?: Options): Promise<Job>", "- Job, used in lib/send.ts:5", "now:    constructor(name: string, id: number)"]);
    assert!(!changed.contains("plain"), "{text}");
    // `other` changed as well, but nobody gives it here.
    let behind = under(&text, "Changed in what they take and give, and named in this code");
    has(behind, &["- Options, behind send", "`retries`\n  before: retries?: number\n  now:    retries?: string"]);
    assert!(!behind.contains("other"), "{text}");
    has(under(&text, "Deprecated since"), &["- later, used in lib/send.ts:4: Use `plain` instead."]);
    has(&text, &["Declared as before: Job.wait, plain", "In neither version, so this code was wrong before: never, used in lib/send.ts:4", "but not seen in this code: Options (other, repeat)"]);
    has(&text, &["- 2.0.0: `stop` was removed, close the process\n- 2.0.0: Something about the server\n"]);
    assert!(!text.contains("colour") && !text.contains("`old`"), "{text}");
}

#[test]
fn the_version_before_comes_from_the_history_of_the_lock_file() {
    let desk = Desk::web();
    let lock = |version: &str| format!(r#"{{ "lockfileVersion": 3, "packages": {{ "node_modules/post": {{ "version": "{version}" }} }} }}"#);
    desk.git(&["init", "-q"]);
    for version in ["1.3.0", "1.4.0"] {
        desk.file("package-lock.json", &lock(version));
        desk.git(&["add", "package-lock.json"]);
        desk.git(&["commit", "-q", "-m", version]);
    }
    desk.file("package-lock.json", &lock("2.0.0"));
    has(&desk.changed(&["post"]).1, &["post 1.4.0 -> 2.0.0", "- stop, used in"]);
    desk.git(&["commit", "-q", "-am", "2.0.0"]);
    has(&desk.changed(&["post"]).1, &["post 1.4.0 -> 2.0.0", "- stop, used in"]);
}

#[test]
fn the_same_is_said_to_be_the_same() {
    let desk = Desk::web();
    desk.package("node_modules/post", "2.0.0", OLD);
    desk.file("lib/send.ts", "import { send } from 'post';\nsend('a');\n");
    let (code, text) = desk.changed(&["post", "--from", "1.4.0"]);
    assert_eq!(code, 0, "{text}");
    has(&text, &["Declared as before: send"]);
}

#[test]
fn what_cannot_be_compared_says_why() {
    let desk = Desk::web();
    let (code, text) = desk.changed(&["post", "--from", "1.0.0"]);
    assert_eq!(code, 2, "{text}");
    has(&text, &["npm cache add post@1.0.0"]);
    let (code, text) = desk.changed(&["other", "--from", "1.0.0"]);
    assert_eq!(code, 2, "{text}");
    let (code, text) = desk.changed(&["post"]);
    assert_eq!(code, 2, "{text}");
    has(&text, &["--from"]);
}

#[test]
fn crates_are_compared_too() {
    let desk = Desk { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
    let krate = |version: &str, code: &str| {
        let dir = format!(".cargo/registry/src/index/post-{version}");
        write(desk.home.path(), &format!("{dir}/Cargo.toml"), &format!("[package]\nname = \"post\"\nversion = \"{version}\"\nedition = \"2021\"\n"));
        write(desk.home.path(), &format!("{dir}/src/lib.rs"), code);
    };
    krate("1.0.0", "pub trait Send { fn go(&self) -> u8; fn far(&self) -> u8; }\npub fn stop() {}\npub struct Job;\nimpl Job { pub fn new(name: &str) -> Self { Job } pub fn same(&self) {} }\n");
    krate("2.0.0", "pub trait Send { fn go(&self) -> u16; fn far(&self) -> u16; }\npub struct Job;\nimpl Job { pub fn new(name: &str, last: bool) -> Self { Job } pub fn same(&self) {} }\n");
    desk.file("Cargo.toml", "[package]\nname = \"yard\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\npost = \"2\"\n");
    desk.file("Cargo.lock", "version = 4\n\n[[package]]\nname = \"post\"\nversion = \"2.0.0\"\nsource = \"registry+https://example.com/index\"\n\n[[package]]\nname = \"yard\"\nversion = \"0.1.0\"\ndependencies = [\n \"post\",\n]\n");
    desk.file("src/main.rs", "use post::{Job, Send};\nfn main() {\n    let job = Job::new(\"a\");\n    job.same();\n    post::stop();\n    other().go();\n}\n");
    let (code, text) = desk.changed(&["post", "--from", "1.0.0"]);
    assert_eq!(code, 1, "{text}");
    has(under(&text, "Gone"), &["- stop, used in src/main.rs:5"]);
    let changed = under(&text, "Changed");
    has(changed, &["- Job::new, used in src/main.rs:3", "now:    fn new(name: &str, last: bool) -> Self", "- Send, used in src/main.rs:1", "`go`"]);
    assert!(!changed.contains("`far`"), "{text}");
    has(&text, &["but not seen in this code: Send (far)"]);
}

/// What the agent hears right after it ran a command.
fn heard(desk: &Desk, session: &str, command: &str) -> String {
    let repo = desk.repo.path().canonicalize().unwrap();
    let payload = json!({ "hook_event_name": "PostToolUse", "session_id": session, "cwd": repo, "tool_name": "Bash", "tool_input": { "command": command }, "tool_response": { "stdout": "ok" } });
    let answer: Value = serde_json::from_slice(&byheart(desk.home.path(), &repo, &["nudge", "--agent", "claude"], &payload.to_string()).stdout).unwrap_or_default();
    answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn an_agent_hears_of_an_upgrade_once_and_only_if_it_matters() {
    let desk = Desk::web();
    let lock = |version: &str| format!(r#"{{ "lockfileVersion": 3, "packages": {{ "node_modules/post": {{ "version": "{version}" }} }} }}"#);
    desk.git(&["init", "-q"]);
    desk.file("package-lock.json", &lock("1.4.0"));
    desk.git(&["add", "package-lock.json"]);
    desk.git(&["commit", "-q", "-m", "one"]);
    assert_eq!(heard(&desk, "a", "npm install"), "", "nothing moved");
    desk.file("package-lock.json", &lock("2.0.0"));
    assert_eq!(heard(&desk, "a", "ls"), "");
    has(&heard(&desk, "a", "npm install post@2"), &["post 1.4.0 -> 2.0.0", "- stop, used in lib/send.ts:2"]);
    assert_eq!(heard(&desk, "a", "npm install"), "", "it was told already");
    has(&heard(&desk, "b", "npm install"), &["- stop, used in lib/send.ts:2"]);
    // Code that uses none of what changed has nothing to hear.
    desk.file("lib/send.ts", "import { plain } from 'post';\nplain('a');\n");
    assert_eq!(heard(&desk, "c", "npm install"), "");
    // The old version may be gone, and then it can still be fetched.
    desk.file("package-lock.json", &lock("3.0.0"));
    desk.git(&["commit", "-q", "-am", "three"]);
    desk.file("package-lock.json", &lock("2.0.0"));
    has(&heard(&desk, "d", "npm install"), &["`byheart changed post --from 3.0.0`"]);
}

const SITE: &str = ".venv/lib/python3.13/site-packages";
const BEFORE: &str = "class Job:\n    def __init__(self, name): ...\n    def wait(self, *, limit=1): ...\n    def stop(self): ...\n\ndef send(to: str, body: str = '', *, wait: float = 1.0) -> Job: ...\ndef plain(a: str) -> str: ...\ndef gone(): ...\ndef moved(): ...\n";

impl Desk {
    /// A Python project on the new version of a package.
    fn py() -> Self {
        let desk = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        desk.file("pyproject.toml", "[project]\nname = \"desk\"\nversion = \"0.1.0\"\ndependencies = [\"post-box\"]\n");
        desk.file(".venv/pyvenv.cfg", "home = /usr/bin\nversion = 3.13.1\n");
        let after = "from typing import Optional\n\nclass Job:\n    def __init__(self, name, *, id): ...\n    def wait(self, *, seconds=1): ...\n\ndef send(to: str, body: Optional[str] = '', *, delay: float = 1.0) -> Job: ...\ndef plain(a: str, more: int = 1) -> str: ...\n";
        for (path, text) in wheel("2.0", after) {
            desk.file(&format!("{SITE}/{path}"), &text);
        }
        desk.file(&format!("{SITE}/post/other.py"), "def moved(): ...\n");
        desk.file("app/send.py", "from post import Job, send, plain, gone, moved\n\ngone()\nsend('a', wait=2)\nplain('a')\nmoved()\njob = Job('a')\njob.wait(limit=3)\njob.stop()\n");
        desk
    }

    /// What uv keeps of a download.
    fn cached(&self) {
        wheel("1.4", BEFORE).iter().for_each(|(path, text)| {
            write(self.home.path(), &format!(".cache/uv/archive-v0/aB3/{path}"), text);
        });
    }
}

/// The files of the package `post-box`, which code calls `post`.
fn wheel(version: &str, code: &str) -> [(String, String); 3] {
    let info = format!("Post_Box-{version}.dist-info");
    [("post/__init__.py".into(), code.into()), (format!("{info}/METADATA"), format!("Metadata-Version: 2.4\nName: Post-Box\nVersion: {version}\n")), (format!("{info}/RECORD"), "post/__init__.py,,\n".into())]
}

/// A zip archive in which nothing is made smaller.
fn zip(files: &[(String, String)]) -> Vec<u8> {
    let sum = |bytes: &[u8]| !bytes.iter().fold(u32::MAX, |sum, byte| (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xEDB8_8320 & (sum & 1).wrapping_neg())));
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (path, text) in files {
        let size = u32::try_from(text.len()).unwrap().to_le_bytes();
        let about = [&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0][..], &sum(text.as_bytes()).to_le_bytes(), &size, &size, &u16::try_from(path.len()).unwrap().to_le_bytes(), &[0, 0]].concat();
        let at = u32::try_from(out.len()).unwrap().to_le_bytes();
        list.extend([b"PK\x01\x02\x14\x00", &about[..], &[0; 10], &at, path.as_bytes()].concat());
        out.extend([b"PK\x03\x04", &about[..], path.as_bytes(), text.as_bytes()].concat());
    }
    let (count, at) = (u16::try_from(files.len()).unwrap().to_le_bytes(), u32::try_from(out.len()).unwrap().to_le_bytes());
    let size = u32::try_from(list.len()).unwrap().to_le_bytes();
    [out, list, [b"PK\x05\x06\0\0\0\0", &count[..], &count, &size, &at, &[0, 0]].concat()].concat()
}

#[test]
fn python_packages_are_compared_too() {
    let desk = Desk::py();
    desk.cached();
    let (code, text) = desk.changed(&["post-box", "--from", "1.4"]);
    assert_eq!(code, 1, "{text}");
    has(&text, &["post-box 1.4 -> 2.0"]);
    has(under(&text, "Gone"), &["- gone, used in app/send.py:3", "- Job.stop, used in app/send.py:9", "- moved, used in app/send.py:6. Close: from post.other import moved"]);
    let changed = under(&text, "Changed");
    has(changed, &["- send, used in app/send.py:4\n  before: def send(to: str, body: str = '', *, wait: float = 1.0) -> Job\n  now:    def send(", "- Job, used in app/send.py:7\n  before: def __init__(self, name)\n  now:    def __init__(self, name, *, id)", "- Job.wait, used in app/send.py:8"]);
    has(&text, &["Declared as before: plain"]);
}

#[test]
fn an_older_python_package_comes_from_this_machine_or_not_at_all() {
    let desk = Desk::py();
    let (code, text) = desk.changed(&["post-box", "--from", "1.4"]);
    assert_eq!(code, 2, "{text}");
    has(&text, &["post-box 1.4 is no longer on this machine", "pip download --no-deps", "post-box==1.4"]);
    let (code, text) = desk.changed(&["post-box"]);
    assert_eq!(code, 2, "{text}");
    has(&text, &["--from"]);
    // pip keeps a wheel under a name that says nothing.
    let pip = if cfg!(target_os = "macos") { "Library/Caches/pip" } else { ".cache/pip" };
    let body = desk.home.path().join(pip).join("http-v2/a/b/abc.body");
    std::fs::create_dir_all(body.parent().unwrap()).unwrap();
    std::fs::write(&body, zip(&wheel("1.4", BEFORE))).unwrap();
    has(&desk.changed(&["py:post-box", "--from", "1.4"]).1, &["post-box 1.4 -> 2.0", "- gone, used in"]);
    std::fs::remove_file(body).unwrap();
    // Another environment of the project may have it.
    for (path, text) in wheel("1.4", BEFORE) {
        desk.file(&format!("old/.venv/lib/python3.12/site-packages/{path}"), &text);
    }
    has(&desk.changed(&["post-box", "--from", "1.4"]).1, &["post-box 1.4 -> 2.0", "- gone, used in"]);
}

#[test]
fn an_agent_hears_of_an_upgrade_of_a_python_package() {
    let desk = Desk::py();
    desk.cached();
    let lock = |version: &str| format!("version = 1\n\n[[package]]\nname = \"post-box\"\nversion = \"{version}\"\nsource = {{ registry = \"https://example.com/simple\" }}\n");
    desk.git(&["init", "-q"]);
    desk.file("uv.lock", &lock("1.4"));
    desk.git(&["add", "uv.lock"]);
    desk.git(&["commit", "-q", "-m", "one"]);
    desk.file("uv.lock", &lock("2.0"));
    has(&heard(&desk, "a", "uv add 'post-box>=2'"), &["A new major version is installed", "Post-Box 1.4 -> 2.0", "- gone, used in app/send.py:3"]);
    assert_eq!(heard(&desk, "a", "uv sync"), "", "it was told already");
    has(&desk.changed(&["post-box"]).1, &["post-box 1.4 -> 2.0"]);
}
