//! The app links this library: it carries the protocol's blocking client
//! and nothing of the server (no tokio, and no `tailnet` bridge a feature
//! shared across one cargo build could bring in with zettyd).

use std::process::Command;

#[test]
fn the_library_depends_on_nothing_of_the_server() {
    let out = Command::new(env!("CARGO"))
        .args([
            "tree",
            "-q",
            "--offline",
            "--locked",
            "-p",
            "zetty-client",
            "-e",
            "normal",
            "--prefix",
            "none",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let tree = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for server_only in ["zettyd ", "tokio ", "security-framework "] {
        assert!(
            !tree.lines().any(|l| l.starts_with(server_only)),
            "zetty-client depends on {server_only}:\n{tree}"
        );
    }
}
