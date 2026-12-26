//! What the end to end tests share: a home of their own, and logs in it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

/// Runs byheart in `folder` with `home` as its only environment.
pub fn byheart(home: &Path, folder: &Path, args: &[&str], input: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_byheart"));
    command.env_clear().env("HOME", home).current_dir(folder).args(args);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // A command that does not read its input may have ended already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

pub fn write(root: &Path, path: &str, text: &str) -> PathBuf {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

/// A call that wrote this file as it stands.
pub fn wrote(file: &Path) -> Value {
    json!(["Write", { "file_path": file, "content": std::fs::read_to_string(file).unwrap() }, "ok"])
}

/// Where Claude Code keeps the log of a conversation that began in `folder`.
pub fn log_of(home: &Path, folder: &Path, id: &str) -> PathBuf {
    let slug: String = folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    home.join(".claude/projects").join(slug).join(format!("{id}.jsonl"))
}

/// Writes a log of tool calls, each `[tool, input, answer]`, and what was said last.
pub fn log(file: &Path, folder: &Path, minute: usize, about: &Value, calls: &[Value]) {
    let mut lines = Vec::new();
    let mut line = |kind: &str, content: Value| {
        let mut record = json!({ "type": kind, "cwd": folder, "timestamp": format!("2026-01-01T10:{minute:02}:{:02}.000Z", lines.len()), "message": { "role": kind, "content": content } });
        record.as_object_mut().unwrap().extend(about.as_object().unwrap().clone());
        lines.push(record.to_string());
    };
    line("user", json!("do the task"));
    for (at, call) in calls.iter().enumerate() {
        line("assistant", json!([{ "type": "tool_use", "id": format!("t{at}"), "name": call[0], "input": call[1] }]));
        line("user", json!([{ "type": "tool_result", "tool_use_id": format!("t{at}"), "content": call[2] }]));
    }
    line("assistant", json!([{ "type": "text", "text": "Done." }]));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, lines.join("\n")).unwrap();
}
