//! The header is the contract: a C program built against it and the
//! static library links and runs against a real server.

mod common;

use std::path::Path;
use std::process::Command;

use common::*;

/// What a Rust staticlib needs from the system (`rustc --print
/// native-static-libs`).
const NATIVE: &[&str] = if cfg!(target_os = "macos") {
    &["-liconv", "-lSystem", "-lc", "-lm"]
} else {
    &[
        "-lgcc_s",
        "-lutil",
        "-lrt",
        "-lpthread",
        "-lm",
        "-ldl",
        "-lc",
    ]
};

#[test]
fn the_header_compiles_links_and_runs() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "zetty-client"])
            .status()
            .unwrap()
            .success()
    );
    let lib = sibling("libzetty_client.a");
    assert!(lib.exists(), "no {}", lib.display());
    let out = private_dir("zcc");
    let exe = out.path().join("smoke");
    let cc = Command::new("cc")
        .args([
            "-Wall",
            "-Wextra",
            "-Werror",
            "-std=c11",
            "-D_DEFAULT_SOURCE",
        ])
        .arg("-I")
        .arg(crate_dir.join("include"))
        .arg(crate_dir.join("tests/c/smoke.c"))
        .arg(&lib)
        .args(NATIVE)
        .arg("-lpthread")
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        cc.status.success(),
        "cc failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let s = Server::start();
    let run = Command::new(&exe).arg(s.socket()).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && stdout.starts_with("ok {"),
        "smoke: {stdout}{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
