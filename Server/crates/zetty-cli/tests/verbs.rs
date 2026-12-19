//! The command's shape: `zetty`'s verbs on top, raw sessions under `session`.

mod common;

use common::*;

#[test]
fn help_anywhere_never_acts() {
    let s = Server::start();
    ok(s.run(&[
        "session", "new", "--name", "k", "--", "sh", "-c", "sleep 60",
    ]));
    let help = ok(s.run(&["session", "kill", "k", "--help"]));
    assert!(help.contains("Usage"), "{help}");
    let listed = ok(s.run(&["session", "list"]));
    assert!(
        listed.contains("sleep 60"),
        "the session was killed: {listed}"
    );
}

#[test]
fn the_top_level_names_zettys_verbs() {
    let help = ok(std::process::Command::new(CLI)
        .arg("--help")
        .output()
        .unwrap());
    assert!(
        help.contains("session") && help.contains("servers"),
        "{help}"
    );
}
