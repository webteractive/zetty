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
    for _ in 0..100 {
        match Command::new(link)
            .args(args)
            .env_remove("ZETTY_SERVER")
            .output()
        {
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
