//! How the project itself uses what was asked about.

use std::path::Path;

use tempfile::TempDir;

use super::common::{byheart, write};

struct Desk {
    home: TempDir,
    repo: TempDir,
}

const HEAD: &str = "## how this project uses it\n";

impl Desk {
    fn new() -> Self {
        let desk = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        desk.file(".git/HEAD", "");
        desk
    }

    /// With a package that has two classes, a function and a component.
    fn web() -> Self {
        let desk = Self::new();
        desk.file("package.json", r#"{ "dependencies": { "post": "1.0.0" } }"#);
        desk.file("node_modules/post/package.json", r#"{ "name": "post", "version": "1.0.0", "types": "index.d.ts" }"#);
        desk.file("node_modules/post/index.d.ts", "export declare class Queue { constructor(name: string, options?: object); add(name: string, data: object): Promise<Job>; close(): void; }\nexport declare class Job { remove(): void; close(): void; }\nexport declare function connect(url: string): Queue;\nexport declare function Stamp(props: { size: number }): null;\nexport declare const never: string;\n");
        desk
    }

    fn file(&self, path: &str, text: &str) {
        write(self.repo.path(), path, text);
    }

    fn look(&self, args: &[&str]) -> String {
        let folder: &Path = &self.repo.path().canonicalize().unwrap();
        String::from_utf8(byheart(self.home.path(), folder, &[&["look"], args].concat(), "").stdout).unwrap()
    }

    /// Only the part about the project.
    fn used(&self, args: &[&str]) -> String {
        let all = self.look(args);
        let Some((_, after)) = all.split_once(HEAD) else { return String::new() };
        after.split("\n## ").next().unwrap().split("\n// Read ").next().unwrap().trim().to_owned()
    }
}

#[test]
fn a_call_is_shown_whole_with_its_place() {
    let desk = Desk::web();
    desk.file("lib/queue.ts", "import { Queue } from \"post\";\n\nexport const mail = new Queue(\"mail\", {\n  // Ours is far away.\n  retries: 5,\n});\n");
    assert_eq!(desk.used(&["post", "Queue"]), "// lib/queue.ts:3\nexport const mail = new Queue(\"mail\", {\n  // Ours is far away.\n  retries: 5,\n});");
}

#[test]
fn a_member_is_found_through_the_value_that_has_it() {
    let desk = Desk::web();
    desk.file("lib/queue.ts", "import { Queue } from \"post\";\nexport const mail = new Queue(\"mail\");\n");
    desk.file("app/send.ts", "import { mail } from \"../lib/queue\";\n\nconst list = new Set<string>();\nlist.add(\"one\");\nexport async function send(to: string) {\n  const job = await mail.add(\"send\", { to });\n  job.close();\n}\n");
    desk.file("app/part.ts", "import type { Queue } from 'post';\nexport class Part {\n  constructor(private readonly mail: Queue) {}\n  run() {\n    return this.mail.add('part', {});\n  }\n}\n");
    let used = desk.used(&["post", "Queue.add"]);
    assert_eq!(used, "// app/part.ts:5\nreturn this.mail.add('part', {});\n// app/send.ts:6\nconst job = await mail.add(\"send\", { to });");
    // A job is no queue, and nobody can tell here what `close` belongs to.
    assert_eq!(desk.used(&["post", "Queue.close"]), "");
}

#[test]
fn another_name_leads_to_the_same_thing() {
    let desk = Desk::web();
    desk.file("a.ts", "import { Queue as Line, Job } from \"post\";\nconst Queue = 1;\nconst one = new Line(\"a\");\none.add(\"x\", {});\nfunction end(job: Job) {\n  job.close();\n}\n");
    desk.file("b.cjs", "const post = require(\"post\");\nconst two = post.connect(\"b\");\ntwo.add(\"y\", {});\n");
    desk.file("c.js", "import * as all from \"post\";\nnew all.Queue(\"c\").add(\"z\", {});\n");
    let used = desk.used(&["post", "Queue"]);
    assert_eq!(used, "// a.ts:3\nconst one = new Line(\"a\");\n// c.js:2\nnew all.Queue(\"c\").add(\"z\", {});");
    let used = desk.used(&["post", "Queue.add"]);
    assert_eq!(used, "// a.ts:4\none.add(\"x\", {});\n// b.cjs:3\ntwo.add(\"y\", {});\n// c.js:2\nnew all.Queue(\"c\").add(\"z\", {});");
    assert_eq!(desk.used(&["post", "Job.close"]), "// a.ts:6\njob.close();");
}

#[test]
fn what_only_looks_like_a_use_is_left_out() {
    let desk = Desk::web();
    desk.file("a.ts", "import { Queue } from \"post\";\n// new Queue(\"in a comment\")\nconst text = \"new Queue()\";\nconst map = { Queue: 1 };\n");
    desk.file("b.ts", "class Queue {}\nnew Queue();\n");
    desk.file("ignored/c.ts", "import { Queue } from \"post\";\nnew Queue(\"ignored\");\n");
    desk.file(".gitignore", "ignored\n");
    assert_eq!(desk.used(&["post", "Queue"]), "");
    assert_eq!(desk.used(&["post", "never"]), "");
}

#[test]
fn many_uses_are_counted_and_tests_come_last() {
    let desk = Desk::web();
    desk.file("a.test.ts", "import { connect } from \"post\";\nconnect(\"test\");\n");
    for name in ["b", "c", "d", "e"] {
        desk.file(&format!("{name}.ts"), &format!("import {{ connect }} from \"post\";\nconnect(\"{name}\");\nconnect(\"{name}\");\n"));
    }
    let used = desk.used(&["post", "connect"]);
    assert_eq!(used, "// connect: 9 places in 5 files\n// b.ts:2\nconnect(\"b\");\n// c.ts:2\nconnect(\"c\");\n// d.ts:2\nconnect(\"d\");");
    assert!(desk.look(&["post"]).contains("This project uses it in 5 files, such as b.ts: connect\n"));
}

#[test]
fn an_element_and_a_long_call() {
    let desk = Desk::web();
    desk.file("a.tsx", "import { Stamp, connect } from \"post\";\nexport const Page = () => (\n  <main>\n    <Stamp\n      size={2}\n    />\n  </main>\n);\nconnect(\n  [\n    1,\n    2,\n    3,\n    4,\n    5,\n    6,\n  ].join(),\n);\n");
    assert_eq!(desk.used(&["post", "Stamp"]), "// a.tsx:4\n<Stamp\n  size={2}\n/>");
    assert_eq!(desk.used(&["post", "connect"]), "// a.tsx:9\nconnect(\n  [\n    1,\n    2,\n    3,\n    4,\n    5,\n  ...");
}

#[test]
fn a_package_without_types_is_shown_by_its_use() {
    let desk = Desk::new();
    desk.file("package.json", r#"{ "dependencies": { "bare": "1.0.0" } }"#);
    desk.file("node_modules/bare/package.json", r#"{ "name": "bare", "version": "1.0.0", "main": "index.js" }"#);
    desk.file("node_modules/bare/index.js", "exports.go = function go(where, how) {};\n");
    desk.file("a.js", "import bare from \"bare\";\nbare.go(\"home\", { fast: true });\n");
    assert_eq!(desk.used(&["bare", "go"]), "// a.js:2\nbare.go(\"home\", { fast: true });");
}

#[test]
fn a_crate_is_used_by_path_by_value_and_by_attribute() {
    let desk = Desk::new();
    desk.file("Cargo.toml", "[package]\nname = \"desk\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\npost-box = \"1\"\n");
    desk.file("Cargo.lock", "[[package]]\nname = \"desk\"\nversion = \"0.1.0\"\ndependencies = [\n \"post-box\",\n]\n\n[[package]]\nname = \"post-box\"\nversion = \"1.0.0\"\nsource = \"registry+https://example.com/index\"\n");
    let dir = ".cargo/registry/src/index/post-box-1.0.0";
    write(desk.home.path(), &format!("{dir}/Cargo.toml"), "[package]\nname = \"post-box\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
    write(desk.home.path(), &format!("{dir}/src/lib.rs"), "pub struct Letter;\nimpl Letter {\n    pub fn new(to: &str) -> Self { Self }\n    pub fn line(&mut self, text: &str) -> &mut Self { self }\n    pub fn send(&self) {}\n}\npub fn weigh(letter: &Letter) -> usize { 0 }\n");
    desk.file("src/main.rs", "use post_box::{Letter, weigh as heavy};\n\nmod other;\n\nfn main() {\n    let mut letter = Letter::new(\"you\");\n    letter.line(\"one\").line(\"two\");\n    println!(\"{}\", heavy(&letter));\n    other::end(&letter);\n}\n");
    desk.file("src/other.rs", "pub fn end(letter: &post_box::Letter) {\n    letter.send();\n    std::net::UdpSocket::bind(\"x\").unwrap().send();\n}\n");
    assert_eq!(desk.used(&["post-box", "Letter::new"]), "// src/main.rs:6\nlet mut letter = Letter::new(\"you\");");
    assert_eq!(desk.used(&["post-box", "Letter::line"]), "// src/main.rs:7\nletter.line(\"one\").line(\"two\");");
    assert_eq!(desk.used(&["post-box", "Letter::send"]), "// src/other.rs:2\nletter.send();");
    assert_eq!(desk.used(&["post-box", "weigh"]), "// src/main.rs:8\nprintln!(\"{}\", heavy(&letter));");
    assert!(desk.look(&["post-box"]).contains("This project uses it in 2 files, such as src/main.rs: Letter, weigh\n"));
}
