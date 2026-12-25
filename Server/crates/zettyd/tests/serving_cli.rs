//! `zettyd serving`: the app writes what this machine serves before the
//! service starts, so zettyd never listens on a default nobody chose.

use std::process::Command;

const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

fn serving(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(ZETTYD)
        .arg("serving")
        .args(args)
        .env("ZETTY_SERVER_DIR", dir)
        .env_remove("ZETTY_STATE_DIR")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn kept(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("state/serving.json")).unwrap()).unwrap()
}

#[test]
fn the_choice_is_written_where_zettyd_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let (code, err) = serving(dir.path(), &["--server", "off", "--app", "on"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        kept(dir.path()),
        serde_json::json!({"server": false, "app": true})
    );
    let (code, err) = serving(dir.path(), &["--server", "on", "--app", "off"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        kept(dir.path()),
        serde_json::json!({"server": true, "app": false})
    );
}

#[test]
fn both_choices_are_needed() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["--server", "on"][..],
        &["--app", "off"],
        &["--server", "yes", "--app", "on"],
        &[],
    ] {
        let (code, _) = serving(dir.path(), args);
        assert_eq!(code, 2, "{args:?}");
    }
    assert!(!dir.path().join("state/serving.json").exists());
}
