//! clone, update-clone, merge-clone, push-clone and removing a clone.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::*;
use serde_json::Value;

const GIT_ENV: [(&str, &str); 6] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_AUTHOR_NAME", "Zetty Test"),
    ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
    ("GIT_COMMITTER_NAME", "Zetty Test"),
    ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(GIT_ENV)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(dir: &Path, file: &str) {
    fs::write(dir.join(file), format!("{file}\n")).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-qm", file]);
}

fn fails(o: std::process::Output) -> String {
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn clone_verbs_drive_a_clone() {
    let work = private_dir("zk");
    let (source, clones) = (work.path().join("src"), work.path().join("clones"));
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    commit(&source, "a.txt");
    let mut env = GIT_ENV.to_vec();
    env.extend([
        ("SHELL", "/bin/sh"),
        ("ZETTY_CLONES_DIR", clones.to_str().unwrap()),
    ]);
    let s = Server::start_env(&env);
    ok(s.run(&["add-project", source.to_str().unwrap(), "--name", "api"]));

    let pane = ok(s.run(&["clone", "--project", "api", "--name", "fix"]));
    assert_eq!(pane.trim().len(), 8, "{pane}");
    let dir = clones.join("api-fix");
    assert_eq!(git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]), "fix");
    let status: Value = serde_json::from_str(&ok(s.run(&["status", "--json"]))).unwrap();
    let c = status["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "api/fix")
        .unwrap();
    assert_eq!(c["cloneOf"], source.to_str().unwrap());

    // The full project name, or the clone's own when only one clone has it.
    assert!(ok(s.run(&["update-clone", "api/fix"])).contains("already up to date"));
    commit(&dir, "b.txt");
    let out = ok(s.run(&["merge-clone", "fix"]));
    assert!(out.starts_with("Merged api/fix into its source"), "{out}");
    assert!(source.join("b.txt").exists());
    let e = fails(s.run(&["push-clone", "fix"]));
    assert!(e.contains("push failed"), "{e}");
    let e = fails(s.run(&["update-clone", "api"]));
    assert!(e.contains("api is not a clone"), "{e}");

    commit(&dir, "c.txt");
    let e = fails(s.run(&["remove-project", "api/fix"]));
    assert!(e.contains("pass --fetch"), "{e}");
    assert!(dir.exists());
    let e = fails(s.run(&["remove-project", "api", "--discard"]));
    assert!(
        e.contains("--fetch and --discard are only for clones"),
        "{e}"
    );
    ok(s.run(&["remove-project", "api/fix", "--fetch"]));
    assert!(!dir.exists());
    assert_eq!(git(&source, &["show", "fix:c.txt"]), "c.txt");

    ok(s.run(&["clone", "--project", "api"]));
    let e = fails(s.run(&["clone", "--project", "api", "--name", "fork-1"]));
    assert!(e.contains("already in use"), "{e}");
    ok(s.run(&["remove-project", "api/fork-1"]));
    assert!(!clones.join("api-fork-1").exists());
}
