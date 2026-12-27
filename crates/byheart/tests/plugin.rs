//! Holds the plugin for Claude Code and Codex to what `byheart init` sets up.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const TOOL: &str = env!("CARGO_PKG_NAME");

fn top() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))).unwrap()
}

/// Every event with what it runs, without the path of the program and the guard around it.
fn calls(hooks: &Value, agent: &str) -> Vec<(String, String)> {
    let guard = format!("if command -v {TOOL} >/dev/null; then {}_PLUGIN={agent} ", TOOL.to_uppercase());
    let groups = hooks["hooks"].as_object().unwrap().iter().flat_map(|(event, groups)| groups.as_array().unwrap().iter().map(move |group| (event, group)));
    let hooks = groups.flat_map(|(event, group)| group["hooks"].as_array().unwrap().iter().map(move |hook| (event, hook["command"].as_str().unwrap())));
    let mut out: Vec<(String, String)> = hooks
        .filter(|(_, command)| !command.contains("|| echo"))
        .map(|(event, command)| {
            let command = command.strip_prefix(&guard).map_or(command, |rest| rest.strip_suffix("; fi").unwrap());
            (event.clone(), command.split_once(&format!("{TOOL} ")).unwrap().1.to_owned())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_plugin_runs_what_init_sets_up() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("bin")).unwrap();
    for agent in ["claude", "codex"] {
        std::fs::write(home.path().join("bin").join(agent), "").unwrap();
    }
    let done = Command::new(env!("CARGO_BIN_EXE_byheart")).arg("init").env_clear().env("HOME", home.path()).env("PATH", home.path().join("bin")).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    for (agent, made, shipped) in [("claude", ".claude/settings.json", "hooks.json"), ("codex", ".codex/hooks.json", "codex.json")] {
        assert_eq!(calls(&read(&top().join("plugin/hooks").join(shipped)), agent), calls(&read(&home.path().join(made)), agent), "{agent}");
    }
}

#[test]
fn every_manifest_names_this_version() {
    for file in ["plugin/.claude-plugin/plugin.json", "plugin/.codex-plugin/plugin.json"] {
        let manifest = read(&top().join(file));
        assert_eq!((&manifest["name"], &manifest["version"]), (&json!(TOOL), &json!(env!("CARGO_PKG_VERSION"))), "{file}");
    }
    assert_eq!(read(&top().join(".claude-plugin/marketplace.json"))["plugins"][0]["source"], "./plugin");
    assert_eq!(read(&top().join(".agents/plugins/marketplace.json"))["plugins"][0]["source"]["path"], "./plugin");
}

/// Runs the hook as the shell of an agent does, with the program on the path or without it.
fn hook(home: &Path, command: &str, path: &str) -> String {
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let payload = json!({ "hook_event_name": "SessionStart", "source": "startup", "session_id": "a", "cwd": home });
    // Without the program nobody reads it.
    let _ = std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.to_string().as_bytes());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn it_says_when_the_program_is_missing_and_leaves_the_work_to_init() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("node_modules/tiny")).unwrap();
    std::fs::write(home.path().join("package.json"), r#"{ "dependencies": { "tiny": "1.0.0" } }"#).unwrap();
    std::fs::write(home.path().join("node_modules/tiny/package.json"), r#"{ "name": "tiny", "version": "1.0.0", "types": "a.d.ts" }"#).unwrap();
    std::fs::write(home.path().join("node_modules/tiny/a.d.ts"), "export declare const a: 1;").unwrap();
    let hooks = read(&top().join("plugin/hooks/hooks.json"));
    let commands: Vec<&str> = hooks["hooks"]["SessionStart"].as_array().unwrap().iter().map(|group| group["hooks"][0]["command"].as_str().unwrap()).collect();
    let bin = Path::new(env!("CARGO_BIN_EXE_byheart")).parent().unwrap().to_str().unwrap();
    let said = |path: &str| commands.iter().map(|command| hook(home.path(), command, path)).collect::<String>();
    assert!(said("/usr/bin:/bin").starts_with("The Byheart plugin is on, but the program it runs is not installed."));
    let with = format!("{bin}:/usr/bin:/bin");
    assert!(said(&with).contains("byheart look"), "{}", said(&with));
    let done = Command::new(env!("CARGO_BIN_EXE_byheart")).args(["init", "--agent", "claude"]).env_clear().env("HOME", home.path()).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(said(&with), "", "the hooks of init answer");
}

/// The public directories take no hooks from us, so there the skill stands alone.
#[test]
fn the_version_for_the_directories_is_a_skill_alone() {
    let at = |file: &str| top().join("directory").join(file);
    assert!(!at("hooks").exists());
    for file in [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"] {
        let manifest = read(&at(file));
        assert_eq!((&manifest["name"], &manifest["version"]), (&json!(TOOL), &json!(env!("CARGO_PKG_VERSION"))), "{file}");
        assert!(manifest.get("hooks").is_none(), "{file}");
    }
    assert!(std::fs::read_to_string(at("skills/byheart/SKILL.md")).unwrap().contains("byheart look <package>"));
}
