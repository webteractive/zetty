//! `--help` answers with the usage on stdout, whichever verb it follows.

use std::process::Command;

const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(ZETTYD)
        .args(args)
        // A help flag must answer before anything touches a server or a home.
        .env("ZETTY_SERVER_DIR", "/nonexistent/zetty-help-test")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn every_verb_answers_help_with_the_usage() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["help"],
        &["update", "--help"],
        &["update", "--check", "-h"],
        &["serve", "--help"],
        &["service", "install", "--help"],
        &["service", "--help"],
        &["setup", "--help"],
        &["tailnet", "--help"],
    ] {
        let (code, stdout, stderr) = run(args);
        assert_eq!(code, 0, "{args:?} exit, stderr: {stderr}");
        assert!(
            stdout.starts_with("usage: zettyd"),
            "{args:?} printed {stdout:?}"
        );
        assert!(
            stdout.contains("zettyd update [--from <tarball>] [--check]"),
            "{args:?}"
        );
        assert!(!stderr.contains("unknown argument"), "{args:?}: {stderr}");
    }
}

#[test]
fn an_unknown_argument_still_fails() {
    let (code, _, stderr) = run(&["update", "--bogus"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("unknown argument \"--bogus\""), "{stderr}");
}
