//! Repositories whose parts have different versions of one package.

use serde_json::json;
use tempfile::TempDir;

use super::common::{byheart, write};
use super::has;
use super::crates::Yard;

/// A repository with an npm package in each of these folders: `folder version`,
/// where `-` leaves the version to what lies above.
fn repo(parts: &[(&str, &str)]) -> (TempDir, TempDir) {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(repo.path(), ".git/HEAD", "");
    for (dir, version) in parts {
        write(repo.path(), &format!("{dir}/package.json"), &json!({ "dependencies": { "queue": "*" } }).to_string());
        if *version != "-" {
            write(repo.path(), &format!("{dir}/node_modules/queue/package.json"), &json!({ "name": "queue", "version": version, "types": "index.d.ts" }).to_string());
            write(repo.path(), &format!("{dir}/node_modules/queue/index.d.ts"), "export declare function add(name: string): void;\n");
        }
    }
    (home, repo)
}

fn look(home: &TempDir, repo: &TempDir, folder: &str, args: &[&str]) -> String {
    let done = byheart(home.path(), &repo.path().join(folder), &[&["look"], args].concat(), "");
    assert_eq!(done.status.code(), Some(0), "{}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap()
}

#[test]
fn another_version_in_another_part_is_told() {
    let (home, repo) = repo(&[("apps/web", "5.2.0"), ("apps/api", "4.9.1"), ("packages/jobs", "-"), (".", "5.2.0")]);
    let said = look(&home, &repo, "apps/web", &["queue", "add"]);
    has(&said, &["queue 5.2.0\nRead 5.2.0 of apps/web, but apps/api has 4.9.1: byheart look queue --repo ../api\n"]);
    // The advice leads to the other one, and from there back.
    let said = look(&home, &repo, "apps/web", &["queue", "add", "--repo", "../api"]);
    has(&said, &["queue 4.9.1\nRead 4.9.1 of apps/api, but apps/web and 2 more have 5.2.0: byheart look queue --repo .\n"]);
    has(&look(&home, &repo, "packages/jobs", &["npm:queue"]), &["Read 5.2.0 of packages/jobs, but apps/api has 4.9.1: byheart look npm:queue --repo ../../apps/api\n"]);
    has(&look(&home, &repo, ".", &["queue"]), &["Read 5.2.0 of the root, but apps/api has 4.9.1: byheart look queue --repo apps/api\n"]);
}

#[test]
fn parts_with_the_same_version_are_not_worth_a_word() {
    let (home, repo) = repo(&[("apps/web", "5.2.0"), ("apps/api", "5.2.0")]);
    // What Git ignores, and what does not ask for it, is no part.
    write(repo.path(), ".gitignore", "/old\n");
    write(repo.path(), "old/package.json", r#"{ "dependencies": { "queue": "1" } }"#);
    write(repo.path(), "old/node_modules/queue/package.json", r#"{ "version": "1.0.0" }"#);
    write(repo.path(), "tools/package.json", r#"{ "dependencies": {} }"#);
    write(repo.path(), "tools/node_modules/queue/package.json", r#"{ "version": "2.0.0" }"#);
    let said = look(&home, &repo, "apps/web", &["queue"]);
    assert!(!said.contains("Read 5.2.0") && !said.contains("--repo"), "{said}");
}

#[test]
fn crates_of_one_repository_may_be_locked_to_several_versions() {
    let yard = Yard::new("[workspace]\nmembers = [\"tool\"]\n\n[dependencies]\nparcel = \"2\"\n");
    yard.file("tool/Cargo.toml", "[package]\nname = \"tool\"\nversion = \"0.1.0\"\n\n[dependencies]\nparcel = \"1\"\n");
    yard.lock(&["yard 0.1.0 parcel@2.1.0", "tool 0.1.0 parcel@1.0.0", "parcel 1.0.0", "parcel 2.1.0"]);
    yard.file("app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[workspace]\n\n[dependencies]\nbox = { package = \"parcel\", version = \"3\" }\n");
    yard.file("app/Cargo.lock", "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"parcel\",\n]\n\n[[package]]\nname = \"parcel\"\nversion = \"3.0.0\"\nsource = \"registry+https://example.com/index\"\n");
    for version in ["1.0.0", "2.1.0", "3.0.0"] {
        yard.has("parcel", version, "", &[("src/lib.rs", "pub fn send() {}\n")]);
    }
    let said = yard.look(&["parcel", "send"]);
    has(&said, &["\nRead 2.1.0 of the root, but tool has 1.0.0: byheart look parcel --repo ../tool; app has 3.0.0: byheart look parcel --repo ../app\n"]);
    let (_, said, _) = yard.look_in("app", &["crate:parcel"]);
    has(&said, &["parcel 3.0.0", "\nRead 3.0.0 of app, but tool has 1.0.0: byheart look crate:parcel --repo ../tool; the root has 2.1.0: byheart look crate:parcel --repo ..\n"]);
}

#[test]
fn environments_of_one_repository_may_differ() {
    let (home, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(repo.path(), ".git/HEAD", "");
    for (dir, version) in [("api", "2.0.0"), ("jobs", "1.4.0"), ("web", "2.0.0")] {
        let site = format!("{dir}/.venv/lib/python3.13/site-packages");
        write(repo.path(), &format!("{dir}/pyproject.toml"), "[project]\nname = \"part\"\ndependencies = [\"tiny\"]\n");
        write(repo.path(), &format!("{dir}/.venv/pyvenv.cfg"), "version = 3.13.1\n");
        write(repo.path(), &format!("{site}/tiny-{version}.dist-info/METADATA"), &format!("Metadata-Version: 2.4\nName: tiny\nVersion: {version}\n"));
        write(repo.path(), &format!("{site}/tiny-{version}.dist-info/RECORD"), "tiny/__init__.py,,\n");
        write(repo.path(), &format!("{site}/tiny/__init__.py"), "def get(url: str) -> None: ...\n");
    }
    has(&look(&home, &repo, "api", &["tiny", "get"]), &["\nRead 2.0.0 of api, but jobs has 1.4.0: byheart look tiny --repo ../jobs\n"]);
    has(&look(&home, &repo, "jobs", &["tiny", "get"]), &["\nRead 1.4.0 of jobs, but api and 1 more have 2.0.0: byheart look tiny --repo ../api\n"]);
}
