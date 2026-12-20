//! Clones: a copy of a project's folder on its own branch, kept in step
//! with its source, merged or pushed back, and removed without losing work.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Server, private_dir, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Msg};
use zettyd::client::Conn;

/// git, with nobody's own config: no signing, hooks or default branch.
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

fn commit(dir: &Path, file: &str, text: &str) {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-qm", file]);
}

/// Fields drop in order: the server (which ends its holders, listed in
/// its dir) before the dirs.
struct Setup {
    _s: Server,
    c: Conn,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    source: PathBuf,
    clones: PathBuf,
    project: String,
}

/// A server with one project, "Web App", rooted at a git repository with
/// two commits and an ignored file.
fn setup() -> Setup {
    let (sd, work) = (server_dir(), private_dir("zc"));
    let source = work.path().join("src");
    let clones = work.path().join("clones");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    commit(&source, "a.txt", "one\n");
    // Like a .env: ignored by git, copied all the same.
    commit(&source, ".gitignore", "local.env\n");
    fs::write(source.join("local.env"), "ignored\n").unwrap();
    let mut env: Vec<(&str, &str)> = GIT_ENV.to_vec();
    let clones_s = clones.to_str().unwrap().to_owned();
    env.push(("ZETTY_CLONES_DIR", &clones_s));
    let s = Server::start_env(sd.path(), &env);
    let mut c = s.conn();
    let root = source.to_str().unwrap();
    let project = match c
        .request(Msg::Edit {
            edit: json!({"type": "new_project", "name": "Web App", "root": root, "preserve": true}),
        })
        .unwrap()
    {
        Msg::Edited { applied, .. } => applied["project"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    Setup {
        _dirs: (sd, work),
        _s: s,
        c,
        source,
        clones,
        project,
    }
}

fn clone(x: &mut Setup, name: Option<&str>) -> Msg {
    x.c.request(Msg::Clone {
        project: x.project.clone(),
        name: name.map(str::to_owned),
    })
    .unwrap()
}

/// The clone `fix`, its id and folder.
fn fix(x: &mut Setup) -> (String, PathBuf) {
    match clone(x, Some("fix")) {
        Msg::Cloned { project, path, .. } => (project, PathBuf::from(path)),
        other => panic!("{other:?}"),
    }
}

fn done(m: Msg) -> String {
    match m {
        Msg::CloneDone { message } => message,
        other => panic!("{other:?}"),
    }
}

fn refused(m: Msg) -> String {
    match m {
        Msg::Error {
            code: ErrorCode::Refused,
            message,
        } => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn workspace(c: &mut Conn) -> Value {
    match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace,
        other => panic!("{other:?}"),
    }
}

#[test]
fn clone_copies_and_branches() {
    let mut x = setup();
    let Msg::Cloned {
        project,
        pane,
        path,
        warning,
    } = clone(&mut x, Some("fix"))
    else {
        panic!()
    };
    assert_eq!(PathBuf::from(&path), x.clones.join("web-app-fix"));
    assert_eq!(warning, None);
    assert!(!pane.is_empty());
    let dir = Path::new(&path);
    assert_eq!(
        fs::read_to_string(dir.join("local.env")).unwrap(),
        "ignored\n"
    );
    assert_eq!(git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]), "fix");
    assert_eq!(
        git(&x.source, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );

    let ws = workspace(&mut x.c);
    let p = ws["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == project.as_str())
        .unwrap();
    assert_eq!(p["name"], "Web App/fix");
    assert_eq!(p["clone_source"], x.source.to_str().unwrap());
    assert_eq!(p["root"], path.as_str());
    let Msg::Status { status } = x.c.request(Msg::GetStatus).unwrap() else {
        panic!()
    };
    let s = status["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == project.as_str())
        .unwrap();
    assert_eq!(s["cloneOf"], x.source.to_str().unwrap());

    match clone(&mut x, None) {
        Msg::Cloned { path, .. } => assert!(path.ends_with("/web-app-fork-1"), "{path}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        clone(&mut x, Some("fix")),
        Msg::Error {
            code: ErrorCode::Exists,
            ..
        }
    ));
    assert!(matches!(
        clone(&mut x, Some("-x")),
        Msg::Error {
            code: ErrorCode::BadName,
            ..
        }
    ));
    let again =
        x.c.request(Msg::Clone {
            project,
            name: None,
        })
        .unwrap();
    assert!(
        matches!(&again, Msg::Error { code: ErrorCode::Unsupported, message } if message.contains("is a clone")),
        "{again:?}"
    );
}

#[test]
fn update_clone_merges_the_source() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    commit(&x.source, "b.txt", "from source\n");
    let m = done(
        x.c.request(Msg::UpdateClone {
            project: id.clone(),
        })
        .unwrap(),
    );
    assert!(m.starts_with("Updated Web App/fix from its source"), "{m}");
    assert_eq!(
        fs::read_to_string(dir.join("b.txt")).unwrap(),
        "from source\n"
    );
    let m = done(
        x.c.request(Msg::UpdateClone {
            project: id.clone(),
        })
        .unwrap(),
    );
    assert_eq!(m, "Web App/fix is already up to date with its source.");

    fs::write(dir.join("a.txt"), "dirty\n").unwrap();
    let why = refused(x.c.request(Msg::UpdateClone { project: id }).unwrap());
    assert!(why.contains("uncommitted changes"), "{why}");
    let not =
        x.c.request(Msg::UpdateClone {
            project: x.project.clone(),
        })
        .unwrap();
    assert!(
        matches!(
            not,
            Msg::Error {
                code: ErrorCode::Unsupported,
                ..
            }
        ),
        "{not:?}"
    );
}

#[test]
fn merge_clone_refuses_a_dirty_source() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    commit(&dir, "c.txt", "from clone\n");
    fs::write(x.source.join("a.txt"), "unsaved\n").unwrap();
    let why = refused(
        x.c.request(Msg::MergeClone {
            project: id.clone(),
        })
        .unwrap(),
    );
    assert!(why.contains("the source has uncommitted changes"), "{why}");
    assert!(!x.source.join("c.txt").exists());

    git(&x.source, &["checkout", "--", "a.txt"]);
    let m = done(x.c.request(Msg::MergeClone { project: id }).unwrap());
    assert!(m.starts_with("Merged Web App/fix into its source"), "{m}");
    assert_eq!(
        fs::read_to_string(x.source.join("c.txt")).unwrap(),
        "from clone\n"
    );
    assert_eq!(
        git(&x.source, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
}

#[test]
fn remove_clone_fetches_back_first() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    commit(&dir, "c.txt", "work\n");
    let remove = |fetch, discard| Msg::RemoveClone {
        project: id.clone(),
        fetch,
        discard,
    };
    let why = refused(x.c.request(remove(false, false)).unwrap());
    assert!(
        why.contains("clone has unsaved work — pass --fetch"),
        "{why}"
    );
    assert!(dir.exists());

    let m = done(x.c.request(remove(true, false)).unwrap());
    assert!(m.starts_with("Removed Web App/fix"), "{m}");
    assert!(!dir.exists());
    assert_eq!(git(&x.source, &["show", "fix:c.txt"]), "work");
    let ws = workspace(&mut x.c);
    assert!(
        ws["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != id.as_str())
    );

    // A clean clone goes without either flag.
    let (id2, dir2) = fix(&mut x);
    git(&dir2, &["switch", "-q", "main"]);
    done(
        x.c.request(Msg::RemoveClone {
            project: id2,
            fetch: false,
            discard: false,
        })
        .unwrap(),
    );
    assert!(!dir2.exists());
}

#[test]
fn a_failed_fetch_deletes_nothing() {
    let mut x = setup();
    // The source has `fix` checked out, so git will not fetch into it.
    git(&x.source, &["switch", "-q", "-c", "fix"]);
    let (id, dir) = fix_after_branch(&mut x);
    commit(&dir, "c.txt", "work\n");
    let why = refused(
        x.c.request(Msg::RemoveClone {
            project: id.clone(),
            fetch: true,
            discard: false,
        })
        .unwrap(),
    );
    assert!(
        why.starts_with("fetch-back failed — nothing was deleted"),
        "{why}"
    );
    assert!(dir.join("c.txt").exists());
    let ws = workspace(&mut x.c);
    assert!(
        ws["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == id.as_str())
    );

    // Never anything outside the clones folder, whatever a project says.
    let outside = x.source.to_str().unwrap();
    let Msg::Edited { applied, .. } = x
        .c
        .request(Msg::Edit {
            edit: json!({"type": "new_project", "name": "odd", "root": outside, "preserve": true, "clone_source": outside}),
        })
        .unwrap()
    else {
        panic!()
    };
    let odd = applied["project"].as_str().unwrap().to_owned();
    let why = refused(
        x.c.request(Msg::RemoveClone {
            project: odd,
            fetch: false,
            discard: true,
        })
        .unwrap(),
    );
    assert!(why.starts_with("refusing to delete"), "{why}");
    assert!(x.source.join("a.txt").exists());
}

/// The clone `fix` of a source already on a branch called `fix`: the
/// clone cannot make the branch again, which the copy survives.
fn fix_after_branch(x: &mut Setup) -> (String, PathBuf) {
    match clone(x, Some("fix")) {
        Msg::Cloned {
            project,
            path,
            warning,
            ..
        } => {
            assert!(warning.is_some_and(|w| w.contains("not on its own branch")));
            (project, PathBuf::from(path))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn fetch_refuses_uncommitted_work() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    commit(&dir, "c.txt", "committed\n");
    fs::write(dir.join("a.txt"), "not committed\n").unwrap();
    let why = refused(
        x.c.request(Msg::RemoveClone {
            project: id.clone(),
            fetch: true,
            discard: false,
        })
        .unwrap(),
    );
    assert!(
        why.contains("uncommitted changes") && why.contains("--discard"),
        "{why}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("a.txt")).unwrap(),
        "not committed\n"
    );
    // Once committed, --fetch lands all of it.
    git(&dir, &["commit", "-qam", "more"]);
    done(
        x.c.request(Msg::RemoveClone {
            project: id,
            fetch: true,
            discard: false,
        })
        .unwrap(),
    );
    assert_eq!(git(&x.source, &["show", "fix:a.txt"]), "not committed");
}

#[test]
fn dropping_a_setup_ends_its_holders() {
    let mut s = setup();
    let e = json!({"type": "new_tab", "project": s.project, "cwd": "/tmp", "owner": "server"});
    assert!(matches!(
        s.c.request(Msg::Edit { edit: e }).unwrap(),
        Msg::Edited { .. }
    ));
    let pids = common::holder_pids(&mut s.c);
    assert!(!pids.is_empty());
    drop(s);
    assert_eq!(
        common::still_alive(&pids),
        Vec::<i32>::new(),
        "holders outlived the test"
    );
}

#[test]
fn a_clone_whose_folder_is_gone_is_removed_without_an_error() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    fs::remove_dir_all(&dir).unwrap();
    let m = done(
        x.c.request(Msg::RemoveClone {
            project: id.clone(),
            fetch: false,
            discard: false,
        })
        .unwrap(),
    );
    assert!(m.starts_with("Removed Web App/fix"), "{m}");
    assert!(m.contains("already gone"), "{m}");
    let ws = workspace(&mut x.c);
    assert!(
        ws["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != id.as_str())
    );
    // Nor is there anything for --fetch to land.
    let (id, dir) = fix(&mut x);
    fs::remove_dir_all(&dir).unwrap();
    let m = done(
        x.c.request(Msg::RemoveClone {
            project: id,
            fetch: true,
            discard: false,
        })
        .unwrap(),
    );
    assert!(m.contains("already gone"), "{m}");
}

/// git that fails on a clone (a corrupt index here; git missing or a
/// safe.directory refusal alike) cannot say there is nothing to lose.
#[test]
fn a_clone_git_cannot_read_needs_discard() {
    let mut x = setup();
    let (id, dir) = fix(&mut x);
    fs::write(dir.join(".git/index"), "x").unwrap();
    let remove = |discard| Msg::RemoveClone {
        project: id.clone(),
        fetch: false,
        discard,
    };
    let why = refused(x.c.request(remove(false)).unwrap());
    assert!(
        why.contains("cannot tell") && why.contains("--discard"),
        "{why}"
    );
    assert!(dir.exists());
    done(x.c.request(remove(true)).unwrap());
    assert!(!dir.exists());

    // A clone that is no repository at all has no git work to lose.
    let (id, dir) = fix(&mut x);
    fs::remove_dir_all(dir.join(".git")).unwrap();
    done(
        x.c.request(Msg::RemoveClone {
            project: id,
            fetch: false,
            discard: false,
        })
        .unwrap(),
    );
    assert!(!dir.exists());
}
