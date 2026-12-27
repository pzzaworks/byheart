//! The main agent and its subagents: who is told what, and when.

mod common;

use std::path::{Path, PathBuf};

use common::{byheart, log, log_of, write, wrote};
use serde_json::{Value, json};

struct Job {
    home: tempfile::TempDir,
    _repo: tempfile::TempDir,
    repo: PathBuf,
    main: PathBuf,
}

/// A project with one package, and a home for the logs of one conversation.
fn job() -> Job {
    let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = folder.path().canonicalize().unwrap();
    write(&repo, "node_modules/tiny/package.json", r#"{ "name": "tiny", "version": "1.0.0" }"#);
    write(&repo, "node_modules/tiny/index.d.ts", "export declare const start: () => void;\nexport declare const stop: () => void;\n");
    let main = log_of(home.path(), &repo, "one");
    Job { home, _repo: folder, repo, main }
}

impl Job {
    fn helper(&self, id: &str, minute: usize, calls: &[Value]) -> PathBuf {
        let file = self.main.with_extension("").join(format!("subagents/agent-{id}.jsonl"));
        log(&file, &self.repo, minute, &json!({ "sessionId": "one", "isSidechain": true, "agentId": id }), calls);
        file
    }

    fn main(&self, minute: usize, calls: &[Value]) {
        log(&self.main, &self.repo, minute, &json!({ "sessionId": "one" }), calls);
    }

    fn run(&self, args: &[&str], input: &str) -> (String, Option<i32>) {
        let out = byheart(self.home.path(), &self.repo, args, input);
        (String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr), out.status.code())
    }

    /// What the gate says when the main agent stops.
    fn stop(&self, more: &Value) -> String {
        let mut payload = json!({ "hook_event_name": "Stop", "cwd": self.repo, "transcript_path": self.main, "stop_hook_active": false });
        payload.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.run(&["gate"], &payload.to_string()).0
    }

    /// What it says when a subagent does.
    fn end(&self, helper: &Path) -> String {
        let payload = json!({ "hook_event_name": "SubagentStop", "cwd": self.repo, "transcript_path": self.main, "agent_transcript_path": helper, "agent_id": "a", "agent_type": "", "stop_hook_active": false });
        self.run(&["gate"], &payload.to_string()).0
    }
}

#[test]
fn a_subagent_corrects_what_it_wrote() {
    let job = job();
    let file = write(&job.repo, "a.ts", "import { launch } from 'tiny';\n");
    let first = wrote(&file);
    let helper = job.helper("a", 1, std::slice::from_ref(&first));
    job.main(0, &[]);
    let said = job.end(&helper);
    assert!(said.contains("block") && said.contains("symbol launch (tiny) in a.ts") && !said.contains("subagent"), "{said}");

    // It left the mistake, so the main agent hears of it, and once.
    let said = job.stop(&json!({}));
    assert!(said.contains("not exported by tiny, written by a subagent"), "{said}");
    assert_eq!(job.stop(&json!({})), "");

    // It corrected it: nobody hears of it any more.
    write(&job.repo, "a.ts", "import { start } from 'tiny';\n");
    job.helper("a", 1, &[first, wrote(&file)]);
    assert_eq!(job.end(&helper), "");
    assert_eq!(job.stop(&json!({})), "");
}

#[test]
fn what_is_corrected_in_the_file_is_no_matter_who_did_it() {
    let job = job();
    let file = write(&job.repo, "a.ts", "import { launch } from 'tiny';\n");
    job.helper("a", 1, &[wrote(&file)]);
    write(&job.repo, "a.ts", "import { start } from 'tiny';\n");
    job.main(2, &[wrote(&file)]);
    assert_eq!(job.stop(&json!({})), "");
}

#[test]
fn a_subagent_that_is_still_at_work_is_left_alone() {
    let job = job();
    let file = write(&job.repo, "a.ts", "import { launch } from 'tiny';\n");
    let helper = job.helper("a", 1, &[wrote(&file)]);
    let whole = std::fs::read_to_string(&helper).unwrap();
    std::fs::write(&helper, whole.rsplit_once('\n').unwrap().0).unwrap();
    job.main(0, &[]);
    let working = json!({ "background_tasks": [{ "id": "a", "type": "subagent", "status": "running" }] });
    assert_eq!(job.stop(&working), "");
    // Nobody works any more: it was ended in the middle.
    assert!(job.stop(&json!({})).contains("launch"));
}

#[test]
fn an_agent_that_wrote_nothing_or_left_no_log_is_let_go() {
    let job = job();
    job.main(0, &[]);
    let helper = job.helper("a", 1, &[json!(["Read", { "file_path": job.repo.join("a.ts") }, "import { launch } from 'tiny';"])]);
    assert_eq!(job.end(&helper), "");
    assert_eq!(job.end(&job.repo.join("agent-none.jsonl")), "");
    let without = json!({ "hook_event_name": "SubagentStop", "cwd": job.repo, "transcript_path": job.main }).to_string();
    assert_eq!(job.run(&["gate"], &without), (String::new(), Some(0)));
    let gone = json!({ "hook_event_name": "Stop", "cwd": job.repo, "transcript_path": job.repo.join("none.jsonl") }).to_string();
    assert_eq!(job.run(&["gate"], &gone), (String::new(), Some(0)), "a session may keep no log");
}

#[test]
fn the_audit_covers_the_whole_job() {
    let job = job();
    let (main, helper) = (write(&job.repo, "a.ts", "import { start } from 'tiny';\nimport { launch } from 'tiny';\n"), write(&job.repo, "b.ts", "import { stop } from 'tiny';\nimport { launch } from 'tiny';\n"));
    // The main agent has read what its subagent has not.
    let types = json!(["Bash", { "command": "cat node_modules/tiny/index.d.ts" }, "export declare const start: () => void;\nexport declare const stop: () => void;\n"]);
    job.main(0, &[types, wrote(&main)]);
    job.helper("a", 5, &[wrote(&helper)]);
    let audit: Value = serde_json::from_str(&job.run(&["audit", "--json"], "").0).unwrap();
    let of = |text: &str, file: &str| {
        let findings = audit[0]["findings"].as_array().unwrap();
        findings.iter().find(|finding| finding["class"] == "symbol" && finding["text"] == text && finding["file"] == file).unwrap_or_else(|| panic!("no {text} in {audit}")).clone()
    };
    assert_eq!((audit.as_array().unwrap().len(), &audit[0]["session"], &audit[0]["subagents"]), (1, &json!("one"), &json!(1)));
    assert_eq!((&of("start", "a.ts")["origin"], &of("start", "a.ts")["subagent"]), (&json!("read"), &Value::Null));
    assert_eq!((&of("stop", "b.ts")["origin"], &of("stop", "b.ts")["subagent"]), (&json!("heart"), &json!("agent-a")));

    let (said, _) = job.run(&["audit"], "");
    assert!(said.contains("1 subagent wrote a part of it") && said.contains("symbol launch (tiny)  a.ts  not exported by tiny\n") && said.contains("symbol launch (tiny)  b.ts  not exported by tiny, written by a subagent\n"), "{said}");
    let (said, code) = job.run(&["check"], "");
    assert_eq!((said.as_str(), code), (format!("a.ts: symbol launch (tiny): not exported by tiny\nb.ts: symbol launch (tiny): not exported by tiny, written by a subagent\n{NO_COMPILER}").as_str(), Some(1)));
    // By its own id, a subagent stands alone.
    let (said, _) = job.run(&["check", "--session", "agent-a"], "");
    assert_eq!(said, format!("b.ts: symbol launch (tiny): not exported by tiny, written by a subagent\n{NO_COMPILER}"));
}

#[test]
fn one_mistake_is_told_once() {
    let job = job();
    let file = write(&job.repo, "a.ts", "import { launch } from 'tiny';\n");
    job.helper("a", 1, &[wrote(&file)]);
    // The main agent reads what its subagent wrote, and writes it again.
    job.main(2, &[json!(["Read", { "file_path": file }, "     1\timport { launch } from 'tiny';"]), wrote(&file)]);
    assert_eq!(job.run(&["check"], ""), (format!("a.ts: symbol launch (tiny): not exported by tiny\n{NO_COMPILER}"), Some(1)));
    assert_eq!(job.stop(&json!({})).matches("launch").count(), 1);
}

#[test]
fn a_session_may_begin_inside_a_workspace() {
    let job = job();
    write(&job.repo, ".git/HEAD", "ref: refs/heads/main\n");
    let web = job.repo.join("packages/web");
    let file = write(&web, "a.ts", "import { launch } from 'tiny';\n");
    let main = log_of(job.home.path(), &web, "two");
    log(&main, &web, 0, &json!({ "sessionId": "two" }), &[wrote(&file)]);
    let out = byheart(job.home.path(), &web, &["check"], "");
    assert_eq!((String::from_utf8_lossy(&out.stdout).as_ref(), out.status.code()), ("a.ts: symbol launch (tiny): not exported by tiny\n", Some(1)), "the packages lie at the root");
    let payload = json!({ "hook_event_name": "Stop", "cwd": web, "transcript_path": main, "stop_hook_active": false });
    assert!(job.run(&["gate"], &payload.to_string()).0.contains("launch"));
}

#[test]
fn the_exit_code_tells_a_finding_from_a_failure() {
    let job = job();
    let begins = |(said, code): (String, Option<i32>), text: &str, wanted: i32| assert!(said.starts_with(text) && code == Some(wanted), "{code:?} {said}");
    begins(job.run(&["check"], ""), "nothing was checked: no readable session wrote code to ", 2);
    begins(job.run(&["audit"], ""), "Error: no readable session wrote code to ", 1);
    begins(job.run(&["check", "--repo", "nowhere"], ""), "the check failed: nowhere is not a folder", 2);
    let file = write(&job.repo, "a.ts", "import { start } from 'tiny';\n");
    job.main(0, &[wrote(&file)]);
    assert_eq!(job.run(&["check"], ""), (NO_COMPILER.to_owned(), Some(0)));
    std::fs::rename(job.repo.join("node_modules"), job.repo.join("gone")).unwrap();
    let missing = "nothing was checked: no package or import could be looked up. Are the packages installed?\n";
    begins(job.run(&["check"], ""), missing, 2);
    // It is no different when the agent had seen the names before.
    for code in ["import { start } from 'tiny';\n", "import tiny from 'tiny';\n"] {
        let file = write(&job.repo, "a.ts", code);
        job.main(0, &[json!(["Bash", { "command": "cat old.ts" }, code]), wrote(&file)]);
        begins(job.run(&["check"], ""), missing, 2);
    }
    std::fs::rename(job.repo.join("gone"), job.repo.join("node_modules")).unwrap();
    assert_eq!(job.run(&["check"], ""), (NO_COMPILER.to_owned(), Some(0)), "a package that was read about counts as looked up");
    begins(job.run(&["check", "--session", "deadbeef"], ""), "nothing was checked: no session here begins with deadbeef\n", 2);
    begins(job.run(&["audit", "--session", "deadbeef"], ""), "Error: no session here begins with deadbeef\n", 1);
    // Code that names nothing cannot be wrong about it.
    let file = write(&job.repo, "a.ts", "export const add = (a: number, b: number) => a + b;\n");
    job.main(0, &[wrote(&file)]);
    begins(job.run(&["check"], ""), "nothing to check: the code that was written names no package and no import\n", 0);
    begins(job.run(&["audit"], ""), "Error: the code that was written names no package and no import\n", 1);
    let file = write(&job.repo, "a.md", "import { launch } from 'tiny';\n");
    job.main(0, &[wrote(&file)]);
    begins(job.run(&["check", "--session", "one"], ""), "nothing was checked: session one wrote no code to ", 2);
}

#[test]
fn a_line_written_by_a_shell_command_is_traced_too() {
    let job = job();
    let line = "import { launch } from 'tiny';";
    let code = "import { start } from 'tiny';\nstart();\n";
    write(&job.repo, "a.ts", &format!("{line}\n{code}"));
    let sed = json!(["Bash", { "command": format!("sed -i '' \"1i\\\\\n{line}\n\" a.ts") }, ""]);
    let missing = |said: &str| said.contains("symbol launch (tiny)");
    let nudge = |call: &Value| job.run(&["nudge", "--agent", "claude"], &json!({ "hook_event_name": "PostToolUse", "cwd": job.repo, "transcript_path": job.main, "tool_use_id": "t9", "tool_name": "Bash", "tool_input": call[1], "tool_response": { "stdout": "" } }).to_string()).0;

    job.main(0, std::slice::from_ref(&sed));
    assert!(missing(&job.run(&["check"], "").0));
    assert!(missing(&job.stop(&json!({}))));
    assert!(missing(&nudge(&sed)));
    // The rest of the file is somebody else's.
    assert!(!job.run(&["audit"], "").0.contains("start"));

    // A command that failed may have written nothing.
    let result = |error: bool| std::fs::read_to_string(&job.main).unwrap().replace("\"tool_use_id\":\"t0\"", &format!("\"tool_use_id\":\"t0\",\"is_error\":{error}"));
    let (failed, passed) = (result(true), result(false));
    std::fs::write(&job.main, failed).unwrap();
    assert_eq!(job.run(&["check"], "").1, Some(2));
    std::fs::write(&job.main, passed).unwrap();
    assert_eq!(job.run(&["check"], "").1, Some(1));

    // The line was in the file before, as the log shows.
    let read = json!(["Bash", { "command": "head -3 a.ts" }, format!("{line}\n{code}")]);
    job.main(0, &[read, sed.clone()]);
    assert_eq!(job.run(&["check"], "").1, Some(2));
    assert_eq!(nudge(&sed), "");
    // Without a log nobody can say.
    std::fs::remove_file(&job.main).unwrap();
    assert_eq!(nudge(&sed), "");
}

/// A command that only adds what is missing says nothing about who wrote it.
#[test]
fn a_line_that_was_there_before_is_nobodys_mistake() {
    let job = job();
    let line = "import { launch } from 'tiny';";
    let file = write(&job.repo, "a.ts", &format!("import a from './a';\n{line}\nlaunch('v2');\n"));
    let commands = [
        format!("grep -q \"{line}\" a.ts || sed -i '' \"1i\\\\\n{line}\n\" a.ts"),
        format!("sed -i '' \"s|^other line$|{line}|\" a.ts"),
        format!("node -e \"let s=fs.readFileSync('a.ts','utf8');if(!s.includes('launch'))s=\\\"{line}\\\\n\\\"+s;fs.writeFileSync('a.ts',s)\""),
        format!("node - <<'EOF'\nlet s = fs.readFileSync('a.ts', 'utf8');\nif (!/from 'tiny'/.test(s)) s = \"{line}\\n\" + s;\nfs.writeFileSync('a.ts', s.replace('v1', 'v2'));\nEOF"),
        format!("python3 - <<'EOF'\ns = open('a.ts').read()\nif 'tiny' not in s:\n    s = \"{line}\\n\" + s\nopen('a.ts', 'w').write(s)\nEOF"),
        // These only read it.
        format!("node -e \"const s = \\\"{line}\\\"; fs.writeFileSync('log.txt', s + fs.readFileSync('a.ts'))\""),
        format!("node - <<'EOF'\nconst line = \"{line}\";\nif (fs.readFileSync('a.ts', 'utf8').startsWith(line)) fs.writeFileSync('found.txt', 'a.ts');\nEOF"),
    ];
    let nudge = |command: &str| job.run(&["nudge", "--agent", "claude"], &json!({ "hook_event_name": "PostToolUse", "cwd": job.repo, "transcript_path": job.main, "tool_use_id": "t9", "tool_name": "Bash", "tool_input": { "command": command }, "tool_response": { "stdout": "" } }).to_string()).0;
    let view = |text: &str| json!(["Read", { "file_path": file }, text]);
    let before = "     1\timport a from './a';\n     2\tlaunch('v2');\n";
    for command in &commands {
        let run = json!(["Bash", { "command": command }, ""]);
        // Nothing shows what the file held, or not the place where the line is.
        for calls in [vec![], vec![view("     3\tlaunch('v2');\n")]] {
            job.main(0, &[calls, vec![run.clone()]].concat());
            assert_eq!((nudge(command), job.stop(&json!({}))), (String::new(), String::new()), "{command}");
        }
    }
    // The log shows the file without the line, so the command has added it.
    for command in &commands[..5] {
        let run = json!(["Bash", { "command": command }, ""]);
        job.main(0, &[view(before), run.clone()]);
        assert!(nudge(command).contains("launch") && job.run(&["check"], "").1 == Some(1), "{command}");
        job.main(0, &[json!(["Bash", { "command": "cat a.ts" }, "import a from './a';\nlaunch('v2');\n"]), run.clone()]);
        assert!(nudge(command).contains("launch"), "{command}");
    }
    // Since then the files have changed in another way.
    let command = &commands[2];
    for between in ["git checkout main", "cd web && git -C .. pull --rebase origin main", "git stash pop", "cd web; cp old.ts a.ts", "patch -p1 < theirs.diff"] {
        job.main(0, &[view(before), json!(["Bash", { "command": between }, ""]), json!(["Bash", { "command": command }, ""])]);
        assert_eq!((nudge(command), job.run(&["check"], "").1), (String::new(), Some(2)), "{between}");
    }
    job.main(0, &[view(before), json!(["Bash", { "command": "git status && git diff" }, ""]), json!(["Bash", { "command": command }, ""])]);
    assert_eq!(job.run(&["check"], "").1, Some(1));
    // Or the user has had the word, and time to edit.
    job.main(0, &[view(before), json!(["Bash", { "command": command }, ""])]);
    let log = std::fs::read_to_string(&job.main).unwrap();
    let mut lines: Vec<&str> = log.lines().collect();
    let asked = lines[0].to_owned();
    lines.insert(3, &asked);
    std::fs::write(&job.main, lines.join("\n")).unwrap();
    assert_eq!(job.run(&["check"], "").1, Some(2));
}

#[test]
fn a_line_that_an_edit_only_repeats_is_not_its_own() {
    let job = job();
    let line = "import { launch } from 'tiny';";
    let file = write(&job.repo, "a.ts", &format!("{line}\nconst a = 2;\n"));
    let nudge = |old: &str| job.run(&["nudge", "--agent", "claude"], &json!({ "hook_event_name": "PostToolUse", "cwd": job.repo, "tool_name": "Edit", "tool_input": { "file_path": file, "old_string": old, "new_string": format!("{line}\nconst a = 2;") }, "tool_response": {} }).to_string()).0;
    assert_eq!(nudge(&format!("{line}\nconst a = 1;")), "");
    assert!(nudge("const a = 1;").contains("launch"));
}

/// The hook of a subagent looks at what that subagent has seen.
#[test]
fn a_subagent_is_judged_by_its_own_log() {
    let job = job();
    let line = "import { launch } from 'tiny';";
    let file = write(&job.repo, "a.ts", &format!("{line}\n"));
    let command = json!({ "command": format!("sed -i '' \"1i\\\\\n{line}\n\" a.ts") });
    let nudge = || job.run(&["nudge", "--agent", "claude"], &json!({ "hook_event_name": "PostToolUse", "cwd": job.repo, "transcript_path": job.main, "agent_id": "a", "tool_use_id": "t1", "tool_name": "Bash", "tool_input": command, "tool_response": { "stdout": "" } }).to_string()).0;
    let (saw, other) = (json!(["Read", { "file_path": file }, line]), json!(["Bash", { "command": "ls" }, "a.ts"]));
    job.main(0, std::slice::from_ref(&saw));
    job.helper("a", 1, &[other.clone(), json!(["Bash", command, ""])]);
    assert!(nudge().contains("launch"), "only the main agent has seen the line");
    job.main(0, &[other]);
    job.helper("a", 1, &[saw, json!(["Bash", command, ""])]);
    assert_eq!(nudge(), "");
}

#[test]
fn a_subagent_that_went_on_is_read_again() {
    let job = job();
    job.main(0, &[]);
    let good = write(&job.repo, "a.ts", "import { start } from 'tiny';\n");
    let helper = job.helper("a", 1, &[wrote(&good)]);
    assert_eq!(job.stop(&json!({})), "");
    // It was sent on, and its log has grown.
    let before = std::fs::read_to_string(&helper).unwrap();
    let bad = write(&job.repo, "b.ts", "import { launch } from 'tiny';\n");
    job.helper("a", 2, &[wrote(&bad)]);
    std::fs::write(&helper, before + "\n" + &std::fs::read_to_string(&helper).unwrap()).unwrap();
    assert!(job.stop(&json!({})).contains("launch"));
}

#[test]
fn one_stop_reads_only_so_much() {
    let job = job();
    job.main(0, &[]);
    let (first, last) = (write(&job.repo, "a.ts", "import { launch } from 'tiny';\n"), write(&job.repo, "b.ts", "import { lunch } from 'tiny';\n"));
    let old = job.helper("a", 1, &[wrote(&first)]);
    std::fs::File::options().append(true).open(&old).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
    job.helper("b", 2, &[json!(["Bash", { "command": "cat big" }, "x".repeat(33 << 20)]), wrote(&last)]);
    let said = job.stop(&json!({}));
    assert!(said.contains("lunch") && !said.contains("launch"), "the newest first: {said}");
    let said = job.stop(&json!({}));
    assert!(said.contains("launch") && !said.contains("lunch"), "and the rest at the next stop: {said}");
}

#[test]
fn a_subagent_may_work_in_a_folder_of_the_project() {
    let job = job();
    job.main(0, &[]);
    let file = write(&job.repo, "a.ts", "import { launch } from 'tiny';\n");
    let helper = job.main.with_extension("").join("subagents/agent-a.jsonl");
    std::fs::create_dir(job.repo.join("web")).unwrap();
    log(&helper, &job.repo.join("web"), 1, &json!({ "sessionId": "one", "isSidechain": true, "agentId": "a" }), &[wrote(&file)]);
    assert!(job.end(&helper).contains("launch"), "what it wrote beside that folder is part of the project too");
}

#[test]
fn a_file_is_found_in_the_repository_that_was_asked_for() {
    let job = job();
    let file = write(&job.repo, "src/a.ts", "import { start } from 'tiny';\nimport { launch } from 'tiny';\nimport { own } from './own';\n");
    let other = write(&job.repo, "src/b.ts", "import { stop } from 'tiny';\nimport { launch } from 'tiny';\n");
    let types = json!(["Bash", { "command": format!("cd {} && cat node_modules/tiny/index.d.ts", job.repo.display()) }, "// tiny 1.0.0\nexport declare const start: () => void;"]);
    job.main(0, &[types, wrote(&other), wrote(&file)]);
    let elsewhere = tempfile::tempdir().unwrap();
    let out = byheart(job.home.path(), elsewhere.path(), &["blame", "--repo", &job.repo.to_string_lossy(), "src/a.ts"], "");
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let marks: Vec<&str> = said.lines().map(|line| line.split(" | ").next().unwrap().trim()).collect();
    assert_eq!(marks, ["$ cat node_modules/tiny/index.", "heart, not exported by tiny", ""], "{said}");
    // This folder may have a file of that name too.
    write(elsewhere.path(), "src/a.ts", "export const other = 1;\n");
    let again = byheart(job.home.path(), elsewhere.path(), &["blame", "--repo", &job.repo.to_string_lossy(), "src/a.ts"], "");
    assert_eq!(again.stdout, out.stdout);
    write(elsewhere.path(), "src/c.ts", "");
    let out = byheart(job.home.path(), elsewhere.path(), &["blame", "--repo", &job.repo.to_string_lossy(), "src/c.ts"], "");
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("src/c.ts is outside {}", job.repo.display())));
}

/// What `check` says of calls in a project without TypeScript.
const NO_COMPILER: &str = "calls were not checked: TypeScript was not found\n";

/// Puts a compiler into the project that says `said`.
#[cfg(unix)]
fn compiler(repo: &Path, said: &str) {
    use std::os::unix::fs::PermissionsExt;
    let tsc = write(repo, "node_modules/.bin/tsc", &format!("#!/bin/sh\ncat <<'EOF'\n{said}\nEOF\nexit 2\n"));
    std::fs::set_permissions(tsc, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn the_compiler_has_the_last_word_on_an_import() {
    let job = job();
    // Our own reading finds no `later`, which something else adds, and cannot
    // tell what `odd` exports.
    write(&job.repo, "node_modules/odd/index.d.ts", "declare const all: Record<string, number>;\nexport = all;\n");
    let file = write(&job.repo, "a.ts", "import { later } from 'tiny';\nimport {\n  one,\n  two,\n} from 'odd';\n");
    job.main(0, &[wrote(&file)]);
    let types = "node_modules/tiny/index.d.ts\n  Imported via 'tiny' from file 'a.ts' with packageId 'tiny/index.d.ts@1.0.0'\nnode_modules/odd/index.d.ts\n  Imported via \"odd\" from file 'a.ts'\na.ts\n  Root file specified for compilation";
    compiler(&job.repo, &format!("a.ts(4,3): error TS2305: Module '\"odd\"' has no exported member 'two'.\n{types}"));
    assert_eq!(job.run(&["check"], ""), ("a.ts: symbol two (odd): not exported by odd\n".to_owned(), Some(1)));
    // It gave up before it came to the imports.
    compiler(&job.repo, "a.ts(9,1): error TS1005: ';' expected.");
    assert_eq!(job.run(&["check"], ""), ("a.ts: symbol later (tiny): not exported by tiny\ncalls were not checked: TypeScript stopped at a.ts:9: ';' expected\n".to_owned(), Some(1)));
    compiler(&job.repo, "error TS6053: File '@acme/base.json' not found.");
    assert!(job.run(&["check"], "").0.ends_with("\ncalls were not checked: TypeScript stopped: File '@acme/base.json' not found\n"));
    // It has no word on an import that is gone.
    let first = wrote(&file);
    write(&job.repo, "a.ts", "import { start } from 'tiny';\n");
    job.main(0, &[first, wrote(&file)]);
    compiler(&job.repo, "b.ts(1,1): error TS2304: Cannot find name 'x'.");
    let (said, _) = job.run(&["audit"], "");
    assert!(said.contains("fixed since (1)\n    symbol later (tiny)"), "{said}");
    // Nobody can be asked about deprecated names here, and the audit says so.
    let (said, _) = job.run(&["audit"], "");
    assert!(said.contains("\n  deprecated names were not checked: the library of TypeScript was not found\n"), "{said}");
    write(&job.repo, "node_modules/typescript/package.json", r#"{ "name": "typescript", "version": "9.0.0", "exports": { "./later": "./later.js" } }"#);
    let (said, _) = job.run(&["audit", "--markdown"], "");
    assert!(said.contains("\nDeprecated names were not checked: TypeScript 9.0.0 has no interface for them that byheart knows.\n"), "{said}");
}

#[cfg(unix)]
#[test]
fn the_compiler_accepts_only_what_it_has_seen() {
    let job = job();
    let check = |code: &str, said: &str| {
        let file = write(&job.repo, "a.ts", code);
        job.main(0, &[wrote(&file)]);
        compiler(&job.repo, said);
        job.run(&["check"], "")
    };
    let missing = ("a.ts: symbol launch (tiny): not exported by tiny\n".to_owned(), Some(1));
    let types = "node_modules/tiny/index.d.ts\n  Imported via 'tiny' from file 'a.ts'\na.ts\n  Root file specified for compilation";
    let other = "b.ts(1,1): error TS2304: Cannot find name 'x'.";
    let import = "import { launch } from 'tiny';\nlaunch();\n";
    for other in [other, "b.ts(1,1): error TS7006: Parameter 'x' implicitly has an 'any' type.", "a.ts(1,10): error TS1484: 'launch' is a type and must be imported using a type-only import."] {
        assert_eq!(check(import, &format!("{other}\n{types}")), (String::new(), Some(0)), "it has read the types and has nothing against the name");
    }
    // It complains with another number.
    let load = "const {\n  launch,\n} = await import('tiny');\nlaunch();\n";
    assert_eq!(check(load, &format!("a.ts(2,3): error TS2339: Property 'launch' does not exist on type 'typeof import(\"tiny\")'.\n{types}")), missing);
    // It never found the module, or nothing but code without types.
    assert_eq!(check(import, "a.ts(1,24): error TS2307: Cannot find module 'tiny' or its corresponding type declarations.\na.ts\n  Root file specified for compilation"), missing);
    assert_eq!(check(import, &format!("{other}\na.ts\n  Root file specified for compilation")), missing);
    assert_eq!(check(import, &format!("{other}\n{}", types.replace("index.d.ts", "index.js"))), missing);
    // It was told to keep quiet.
    assert_eq!(check(&format!("// @ts-ignore\n{import}"), &format!("{other}\n{types}")), missing);
    // The name is right in one import and wrong in the other.
    assert_eq!(check(&format!("import {{ launch }} from 'tiny';\n{load}"), &format!("a.ts(3,3): error TS2339: Property 'launch' does not exist.\n{types}")), missing);
}

#[test]
fn a_page_is_not_read_by_the_compiler_and_the_audit_says_so() {
    let job = job();
    let files = ["a.vue", "b.svelte"].map(|name| wrote(&write(&job.repo, name, "<script>\nimport { start } from 'tiny';\n</script>\n")));
    job.main(0, &files);
    let why = "TypeScript does not read .svelte files; TypeScript does not read .vue files";
    let (said, _) = job.run(&["audit"], "");
    assert!(said.contains(&format!("\n  calls were not checked: {why}\n  deprecated names were not checked: {why}\n")), "{said}");
    let audit: Value = serde_json::from_str(&job.run(&["audit", "--json"], "").0).unwrap();
    assert_eq!((&audit[0]["calls_unchecked"], &audit[0]["dated_unchecked"]), (&json!(why), &json!(why)));
    assert_eq!(job.run(&["check"], ""), (format!("calls were not checked: {why}\n"), Some(0)));
}
