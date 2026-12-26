//! TypeScript 7 answers through an interface that changed between 7.0 and 7.1.

mod common;

use common::{byheart, log, log_of, write, wrote};
use serde_json::{Value, json};

/// Answers as the interface does: one deprecated name behind an emoji, which
/// counts as two.
const ANSWERS: &str = r#"
const snapshot = (project) => {
  if (!project.endsWith("tsconfig.json")) throw new Error("no project");
  return { getProjects: () => [{
    program: { getSuggestionDiagnostics: (file) => {
      const text = require("node:fs").readFileSync(file, "utf8");
      const pos = text.indexOf("old");
      return [{ code: 6133, pos: 0, end: 1 }, { code: 6385, pos, end: pos + 3, relatedInformation: [{ fileName: "/x/node_modules/tiny/index.d.ts" }] }];
    } },
    checker: { getSymbolAtPosition: () => ({ getJsDocTags: () => [{ name: "deprecated", text: "Use `fresh` instead." }] }) },
  }] };
};
"#;

#[cfg(unix)]
#[test]
fn both_forms_of_the_interface_are_asked() {
    // The interface runs in node, wherever this machine has it. A release is built in a box without one.
    let Some(node) = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|dir| dir.join("node")).find(|node| node.is_file()) else {
        eprintln!("not tested: there is no node on this machine");
        return;
    };
    let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = folder.path().canonicalize().unwrap();
    write(&repo, "node_modules/tiny/index.d.ts", "/** @deprecated Use `fresh` instead. */\nexport declare const old: () => void;\n");
    let code = write(&repo, "a.ts", "// 😀\nimport { old } from 'tiny';\nold();\n");
    log(&log_of(home.path(), &repo, "one"), &repo, 0, &json!({}), &[wrote(&code)]);
    std::fs::create_dir_all(repo.join("node_modules/.bin")).unwrap();
    write(&repo, "node_modules/typescript/bin/tsc", "");
    std::os::unix::fs::symlink("../typescript/bin/tsc", repo.join("node_modules/.bin/tsc")).unwrap();
    let forms = [
        ("7.0.2", "./unstable/sync", "updateSnapshot({ openProject }) { return snapshot(openProject); }"),
        ("7.1.2", "./sync", "createSnapshot({ openProjects: [project] }) { return snapshot(project); }"),
    ];
    for (version, path, form) in forms {
        write(&repo, "node_modules/typescript/package.json", &json!({ "name": "typescript", "version": version, "exports": { path: "./api.js" } }).to_string());
        write(&repo, "node_modules/typescript/api.js", &format!("{ANSWERS}\nexports.API = class {{ {form} close() {{}} }};\n"));
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_byheart"));
        let said = command.env_clear().env("HOME", home.path()).env("PATH", node.parent().unwrap()).current_dir(&repo).args(["audit", "--json"]).output().unwrap();
        let audit: Value = serde_json::from_slice(&said.stdout).unwrap();
        assert_eq!(audit[0]["dated"], json!([{ "file": "a.ts", "line": 2, "name": "old", "of": "tiny", "note": "Use `fresh` instead." }]), "{version}: {audit}");
        assert_eq!(audit[0]["dated_unchecked"], Value::Null);
        // Without node the audit says that it did not look.
        let said = byheart(home.path(), &repo, &["audit"], "");
        assert!(String::from_utf8_lossy(&said.stdout).contains("  deprecated names were not checked: node could not be started\n"));
    }
}
