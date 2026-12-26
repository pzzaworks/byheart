//! Runs the built program on a recorded session, from the audit to the gate.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn byheart(home: &Path, folder: &Path, args: &[&str], input: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_byheart"));
    command.env_clear().env("HOME", home).current_dir(folder).args(args);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // A command that does not read its input may have ended already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn a_name_from_the_wrong_path_is_found_and_sent_back_once() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    let package = repo.join("node_modules/tiny");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(repo.join("package.json"), r#"{ "dependencies": { "tiny": "1.0.0" } }"#).unwrap();
    std::fs::write(package.join("package.json"), r#"{ "name": "tiny", "version": "1.0.0", "type": "module", "exports": { ".": "./index.js", "./extra": "./extra.js" } }"#).unwrap();
    std::fs::write(package.join("index.d.ts"), "export declare const start: (then: () => void) => void;\n").unwrap();
    std::fs::write(package.join("extra.d.ts"), "export declare const stop: () => void;\n").unwrap();

    let code = "import { start } from \"tiny\";\nimport { finish } from \"tiny/extra\";\nstart(finish);\n";
    std::fs::write(repo.join("a.mjs"), code).unwrap();
    let slug: String = repo.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let folder = home.path().join(".claude/projects").join(slug);
    std::fs::create_dir_all(&folder).unwrap();
    let transcript = folder.join("one.jsonl");
    // The last record comes from a folder below: the agent went there.
    let lines = [
        json!({ "type": "user", "cwd": repo, "message": { "role": "user", "content": "Write a.mjs" } }),
        json!({ "type": "assistant", "cwd": repo, "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": repo.join("a.mjs"), "content": code } }] } }),
        json!({ "type": "user", "cwd": package, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "w", "content": "done" }] } }),
    ];
    std::fs::write(&transcript, lines.map(|line| line.to_string()).join("\n")).unwrap();

    let audit = byheart(home.path(), &repo, &["audit", "--json"], "");
    let audit: Value = serde_json::from_slice(&audit.stdout).unwrap();
    assert!(audit[0]["findings"].as_array().unwrap().iter().all(|finding| finding["origin"] == "heart"), "{audit}");

    let page = byheart(home.path(), &repo, &["audit", "--markdown"], "");
    let page = String::from_utf8_lossy(&page.stdout).into_owned();
    assert!(page.contains("| `symbol finish (tiny/extra)` | `a.mjs` | not exported by tiny/extra |"), "{page}");

    let check = byheart(home.path(), &repo, &["check"], "");
    let said = String::from_utf8_lossy(&check.stdout).into_owned();
    assert_eq!(check.status.code(), Some(1));
    assert!(said.lines().count() == 1 && said.contains("finish"), "{said}");

    let payload = |again: bool| json!({ "cwd": package, "transcript_path": transcript, "stop_hook_active": again }).to_string();
    let gate = byheart(home.path(), &package, &["gate"], &payload(false));
    let answer: Value = serde_json::from_slice(&gate.stdout).expect("the gate answers from a folder below the project too");
    assert_eq!(answer["decision"], "block");
    assert!(answer["reason"].as_str().unwrap().contains("finish"));

    // The same mistake, named the moment it is written.
    let wrote = |text: &str| json!({ "hook_event_name": "PostToolUse", "cwd": repo, "tool_name": "Write", "tool_input": { "file_path": repo.join("a.mjs"), "content": text }, "tool_response": {} }).to_string();
    let nudge = |agent: &str, text: &str| byheart(home.path(), &repo, &["nudge", "--agent", agent], &wrote(text));
    let answer: Value = serde_json::from_slice(&nudge("claude", code).stdout).unwrap();
    let said = answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(said.contains("finish") && !said.contains("start"), "{said}");
    assert!(nudge("claude", "import { start } from 'tiny';\nimport { x } from 'not-yet-installed';").stdout.is_empty());
    let moved = "import { stop } from 'tiny';\n";
    std::fs::write(repo.join("a.mjs"), moved).unwrap();
    assert!(String::from_utf8_lossy(&nudge("opencode", moved).stdout).contains("exported by `tiny/extra`"));
    let kin = repo.join("node_modules/@tiny/node");
    std::fs::create_dir_all(&kin).unwrap();
    std::fs::write(kin.join("package.json"), r#"{ "exports": { "./info": { "types": "./info.d.ts" } } }"#).unwrap();
    std::fs::write(kin.join("info.d.ts"), "declare const info: 1;\nexport { info };\n").unwrap();
    let moved = "import { info } from 'tiny';\n";
    std::fs::write(repo.join("a.mjs"), moved).unwrap();
    assert!(String::from_utf8_lossy(&nudge("opencode", moved).stdout).contains("exported by `@tiny/node/info`"));
    std::fs::write(repo.join("a.mjs"), code).unwrap();
    assert!(nudge("claude", "not json").status.success());
    assert!(byheart(home.path(), &package, &["gate"], &payload(true)).stdout.is_empty(), "never twice");
    assert!(byheart(home.path(), &package, &["gate"], &payload(false)).stdout.is_empty(), "nor after the next answer, for the same code");
    std::fs::write(repo.join("a.mjs"), format!("{code}\n")).unwrap();
    assert!(!byheart(home.path(), &package, &["gate"], &payload(false)).stdout.is_empty(), "the code has changed");

    std::fs::write(repo.join("a.mjs"), code.replace("finish", "stop")).unwrap();
    assert!(byheart(home.path(), &repo, &["check"], "").status.success(), "a mended mistake is no longer wrong");
    assert!(byheart(home.path(), &repo, &["gate"], &payload(false)).stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn a_call_the_package_does_not_take_is_sent_back() {
    use std::os::unix::fs::PermissionsExt;
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    let (package, bin) = (repo.join("node_modules/tiny"), repo.join("node_modules/.bin"));
    std::fs::create_dir_all(&package).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(package.join("index.d.ts"), "export declare function start(options: Options): void;\nexport interface Options { port: number }\n").unwrap();
    // Says what the real compiler says about this file, and about a line that is not the agent's.
    let says = "a.mjs(2,9): error TS2353: Object literal may only specify known properties, and 'prot' does not exist in type 'Options'.\na.mjs(3,9): error TS2353: Object literal may only specify known properties, and 'pot' does not exist in type 'Options'.";
    std::fs::write(bin.join("tsc"), format!("#!/bin/sh\ncat <<'EOF'\n{says}\nEOF\nexit 2\n")).unwrap();
    std::fs::set_permissions(bin.join("tsc"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let code = "import { start } from 'tiny';\nstart({ prot: 1 });\n";
    std::fs::write(repo.join("a.mjs"), format!("{code}start({{ pot: 1 }});\n")).unwrap();
    let transcript = home.path().join("one.jsonl");
    let write = json!({ "type": "assistant", "cwd": repo, "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": repo.join("a.mjs"), "content": code } }] } });
    std::fs::write(&transcript, write.to_string()).unwrap();
    let payload = json!({ "cwd": repo, "transcript_path": transcript }).to_string();
    let answer: Value = serde_json::from_slice(&byheart(home.path(), &repo, &["gate"], &payload).stdout).unwrap();
    let reason = answer["reason"].as_str().unwrap();
    assert!(reason.contains("Options in a.mjs:2") && reason.contains("'prot'") && !reason.contains("'pot'"), "{reason}");
}

/// Addresses are opened when asked for, by a `curl` that knows three answers.
#[cfg(unix)]
#[test]
fn an_address_from_memory_is_opened_only_when_asked() {
    use std::os::unix::fs::PermissionsExt;

    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = repo.path().canonicalize().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let asked = home.path().join("asked");
    let script = format!(
        "#!/bin/sh\nfor url; do :; done\necho \"$url\" >> '{}'\ncase \"$url\" in\n*gone) printf 'no\\n404\\t%s\\ttext/html' \"$url\";;\n*login) printf 'no\\n403\\t%s\\ttext/html' \"$url\";;\n*) printf '<title>The tiny guide</title>\\n200\\t%s\\ttext/html' \"$url\";;\nesac\n",
        asked.display()
    );
    std::fs::write(bin.join("curl"), script).unwrap();
    std::fs::set_permissions(bin.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();

    let code = "export const links = [\n  \"https://tiny.dev/guide\",\n  \"https://tiny.dev/gone\",\n  \"https://tiny.dev/login\",\n  \"https://tiny.dev/find?key=1\",\n];\n";
    std::fs::write(repo.join("links.mjs"), code).unwrap();
    let slug: String = repo.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let folder = home.path().join(".claude/projects").join(slug);
    std::fs::create_dir_all(&folder).unwrap();
    let lines = [
        json!({ "type": "user", "cwd": repo, "message": { "role": "user", "content": "Write links.mjs" } }),
        json!({ "type": "assistant", "cwd": repo, "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": repo.join("links.mjs"), "content": code } }] } }),
        json!({ "type": "user", "cwd": repo, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "w", "content": "done" }] } }),
    ];
    std::fs::write(folder.join("one.jsonl"), lines.map(|line| line.to_string()).join("\n")).unwrap();

    let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_byheart")).env_clear().env("HOME", home.path()).env("PATH", format!("{}:/usr/bin:/bin", bin.display())).current_dir(&repo).args(args).output().unwrap();
    assert!(run(&["check"]).status.success());
    assert!(!asked.exists(), "nothing is opened without --links");

    let check = run(&["check", "--links"]);
    let said = String::from_utf8_lossy(&check.stdout).into_owned();
    assert_eq!(check.status.code(), Some(1));
    assert!(said.lines().count() == 1 && said.contains("https://tiny.dev/gone") && said.contains("answers 404"), "{said}");
    let mut opened: Vec<String> = std::fs::read_to_string(&asked).unwrap().lines().filter(|line| line.starts_with("https")).map(str::to_owned).collect();
    opened.sort();
    assert_eq!(opened, ["https://tiny.dev/", "https://tiny.dev/gone", "https://tiny.dev/guide", "https://tiny.dev/login"], "what holds a key is left alone, and the root tells whether there are pages");

    let audit = run(&["audit", "--links"]);
    let said = String::from_utf8_lossy(&audit.stdout).into_owned();
    assert!(said.contains("The tiny guide"), "{said}");
}
