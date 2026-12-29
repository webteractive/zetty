//! A zetty-rs inside an app bundle hands the app's verbs to the app.

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

/// `<tmp>/Z.app` with a copy of zetty-rs in Helpers and, if `app`, a
/// stand-in `MacOS/zetty` that prints its arguments and exits 7; returns
/// the `zetty` link to it.
fn bundle(tmp: &Path, app: bool) -> std::path::PathBuf {
    let helpers = tmp.join("Z.app/Contents/Helpers");
    let macos = tmp.join("Z.app/Contents/MacOS");
    std::fs::create_dir_all(&helpers).unwrap();
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::copy(common::CLI, helpers.join("zetty-rs")).unwrap();
    if app {
        let script = macos.join("zetty");
        std::fs::write(&script, "#!/bin/sh\necho \"app: $*\"\nexit 7\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(tmp.join("bin")).unwrap();
    let link = tmp.join("bin/zetty");
    symlink(helpers.join("zetty-rs"), &link).unwrap();
    link
}

/// Runs the link, retrying while Linux says the file is busy: a copy or
/// script just written here can still be open for writing in a child that
/// another test thread forked meanwhile, until that child execs (ETXTBSY).
fn run(link: &Path, args: &[&str]) -> std::process::Output {
    run_env(link, args, &[])
}

fn run_env(link: &Path, args: &[&str], env: &[(&str, &Path)]) -> std::process::Output {
    for _ in 0..100 {
        let mut c = Command::new(link);
        c.args(args)
            .env_remove("ZETTY_SERVER")
            .env_remove("ZETTY_PANE");
        for (k, v) in env {
            c.env(k, v);
        }
        match c.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            other => return other.unwrap(),
        }
    }
    panic!("{} stayed busy", link.display())
}

#[test]
fn a_bundled_zetty_rs_hands_app_verbs_to_the_app() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let out = run(&link, &["zmx", "list", "--json"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "app: zmx list --json\n"
    );
    assert_eq!(out.status.code(), Some(7));
}

#[test]
fn its_own_verbs_stay_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let out = run(&link, &["session", "--help"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Raw sessions"), "{text}");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn a_missing_app_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), false);
    let out = run(&link, &["status"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("Z.app/Contents/MacOS/zetty"), "{err}");
}

/// `zetty --help` is the app's help, then the verbs only zetty-rs runs,
/// which the app's command does not know of.
#[test]
fn top_level_help_also_lists_its_own_verbs() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    for flag in ["--help", "-h"] {
        let out = run(&link, &[flag]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.starts_with(&format!("app: {flag}\n")), "{text}");
        for verb in [
            "session",
            "servers",
            "permissions",
            "hooks",
            "import-project",
        ] {
            assert!(text.contains(&format!("  {verb} ")), "{verb}: {text}");
        }
        assert!(
            !text.contains("  hook "),
            "the hidden verb is listed: {text}"
        );
        assert_eq!(out.status.code(), Some(7), "the app's own exit code");
    }
    // A verb's help is the verb's alone.
    let out = run(&link, &["status", "--help"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "app: status --help\n");
}

/// Whether the call ran in zetty-rs, not the stand-in app (which prints
/// `app: …` and exits 7).
fn stayed(out: &std::process::Output) -> bool {
    !String::from_utf8_lossy(&out.stdout).starts_with("app:") && out.status.code() != Some(7)
}

#[test]
fn a_server_pane_restart_stays_with_zetty_rs() {
    let s = common::plain();
    let pane = common::project(&s, "api");
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let dir = s.dir.path();
    let out = run_env(
        &link,
        &["restart-agent", "--pane", &pane[..8]],
        &[("ZETTY_SERVER_DIR", dir)],
    );
    assert!(stayed(&out), "{out:?}");
}

#[test]
fn a_zmx_pane_handoff_goes_to_the_app() {
    let s = common::plain();
    common::project(&s, "api");
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    // A pane zettyd does not hold: one in zmx or the app.
    let out = run_env(
        &link,
        &["handoff", "--pane", "deadbeef"],
        &[("ZETTY_SERVER_DIR", s.dir.path())],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "app: handoff --pane deadbeef\n"
    );
    assert_eq!(out.status.code(), Some(7));
}

#[test]
fn hibernate_of_a_server_project_stays_with_zetty_rs() {
    let s = common::plain();
    common::project(&s, "api");
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let out = run_env(
        &link,
        &["hibernate", "api", "--force", "--no-handoff"],
        &[("ZETTY_SERVER_DIR", s.dir.path())],
    );
    assert!(stayed(&out), "{out:?}");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn an_unreachable_server_hands_the_verb_to_the_app() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let none = tempfile::tempdir().unwrap();
    let out = run_env(
        &link,
        &["restart-agent", "--pane", "abcd1234"],
        &[("ZETTY_SERVER_DIR", none.path())],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "app: restart-agent --pane abcd1234\n"
    );
    assert_eq!(out.status.code(), Some(7));
}

/// `config` goes to the app only while its control socket answers; with
/// no app running, zetty-rs edits the file itself.
#[test]
fn config_stays_with_zetty_rs_when_the_app_is_not_running() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let none = tempfile::tempdir().unwrap();
    let out = run_env(
        &link,
        &["config", "list", "--all"],
        &[
            ("HOME", &home),
            ("ZETTY_SERVER_DIR", none.path()),
            ("ZETTY_CONFIG_FILE", &home.join("config")),
            ("ZETTY_APP_SUPPORT_DIR", &home.join("support")),
        ],
    );
    assert!(stayed(&out), "{out:?}");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn config_goes_to_the_app_when_its_socket_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let link = bundle(tmp.path(), true);
    let home = tmp.path().join("home");
    std::fs::create_dir_all(home.join(".zetty")).unwrap();
    let _app = std::os::unix::net::UnixListener::bind(home.join(".zetty/zetty.sock")).unwrap();
    let none = tempfile::tempdir().unwrap();
    let out = run_env(
        &link,
        &["config", "list"],
        &[("HOME", &home), ("ZETTY_SERVER_DIR", none.path())],
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "app: config list\n");
}
