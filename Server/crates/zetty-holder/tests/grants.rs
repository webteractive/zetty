//! The holder's macOS grants: the status it reports and the modes that
//! report it. Nothing here asks for a grant (no prompt is ever shown).

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use zetty_holder::grants::{Grant, Status, full_disk_status_from};

#[test]
fn full_disk_status_from_path() {
    let dir = tempfile::tempdir().unwrap();
    let open = dir.path().join("open.db");
    std::fs::write(&open, b"x").unwrap();
    assert_eq!(full_disk_status_from(&open), Status::Granted);
    let shut = dir.path().join("shut.db");
    std::fs::write(&shut, b"x").unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root opens a 0o000 file all the same (a Linux CI container).
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(full_disk_status_from(&shut), Status::Missing);
    }
    assert_eq!(
        full_disk_status_from(&dir.path().join("none.db")),
        Status::Unknown
    );
}

#[test]
fn kinds_round_trip() {
    for g in Grant::ALL {
        assert_eq!(Grant::parse(g.key()), Some(g));
    }
    assert_eq!(Grant::parse("bogus"), None);
    let keys: Vec<_> = Grant::ALL.iter().map(|g| g.key()).collect();
    assert_eq!(keys, ["full_disk", "accessibility", "screen_recording"]);
}

#[test]
fn permissions_mode_reports_three_grants() {
    let out = Command::new(env!("CARGO_BIN_EXE_zetty-holder"))
        .arg("--permissions")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["supported"], cfg!(target_os = "macos"));
    let grants = report["grants"].as_array().unwrap();
    let kinds: Vec<_> = grants.iter().map(|g| g["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["full_disk", "accessibility", "screen_recording"]);
    for g in grants {
        let s = g["status"].as_str().unwrap();
        assert!(["granted", "missing", "unknown"].contains(&s), "{s}");
    }
}

#[test]
fn an_unknown_request_kind_exits_1() {
    let out = Command::new(env!("CARGO_BIN_EXE_zetty-holder"))
        .args(["--request", "bogus"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"error\""));
}

/// A session's own command may carry these words: only the holder's
/// arguments (before `--`) pick a mode.
#[test]
fn a_commands_own_flag_is_not_a_mode() {
    let out = Command::new(env!("CARGO_BIN_EXE_zetty-holder"))
        .args(["--", "/bin/echo", "--permissions"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("is required"));
}

/// A flag's value is not a mode either: a session named `--permissions`
/// is a session's name, not a request for the report.
#[test]
fn a_flags_value_is_not_a_mode() {
    for args in [
        ["--name", "--permissions", "--", "/bin/echo"],
        ["--name", "--request", "--", "/bin/echo"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_zetty-holder"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("is required"),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
