//! A server speaking another protocol version: the CLI says which machine
//! to update, and exits 1.

mod common;

use std::os::unix::net::UnixListener;

use common::*;
use zetty_proto::{Frame, Msg, read_frame, write_frame};

/// A fake zettyd that refuses every hello, claiming `min..=max`.
fn refusing(min: u16, max: u16) -> tempfile::TempDir {
    let dir = private_dir("zv");
    let listener = UnixListener::bind(dir.path().join("zettyd.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { return };
            if let Ok(Some(Frame::Control(Msg::Hello { .. }))) = read_frame(&mut s) {
                let refuse = Msg::Refuse {
                    reason: "no common version".into(),
                    min,
                    max,
                };
                let _ = write_frame(&mut s, &Frame::Control(refuse));
            }
        }
    });
    dir
}

fn status_against(dir: &std::path::Path) -> (Option<i32>, String) {
    let o = std::process::Command::new(CLI)
        .env("ZETTY_SERVER_DIR", dir)
        .arg("status")
        .output()
        .unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn an_older_server_is_named() {
    let dir = refusing(0, 0);
    let (code, err) = status_against(dir.path());
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("older than this zetty-rs") && err.contains("update zettyd on this machine"),
        "{err}"
    );
}

#[test]
fn a_newer_server_asks_to_update_here() {
    let dir = refusing(50, 51);
    let (code, err) = status_against(dir.path());
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("newer than this zetty-rs") && err.contains("update zetty-rs on this machine"),
        "{err}"
    );
}
