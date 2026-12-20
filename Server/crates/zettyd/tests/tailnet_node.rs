//! The real Tailscale node, with the `tailnet` feature on.
#![cfg(feature = "tailnet")]

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Server, server_dir};

fn zettyd(srv: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_zettyd"))
        .args(args)
        .env("ZETTY_SERVER_DIR", srv)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (
        out.status.code().unwrap_or(-1),
        text(&out.stdout),
        text(&out.stderr),
    )
}

/// The server's network sockets, as lsof lists them.
fn sockets(pid: u32) -> String {
    let out = Command::new("lsof")
        .args(["-a", "-n", "-P", "-i", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_server_with_no_tailnet_state_starts_no_node() {
    let d = server_dir();
    let s = Server::start(d.path());
    let (code, out, err) = zettyd(d.path(), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("signed out"), "{out}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(sockets(s.pid()), "", "the server opened network sockets");
    assert!(
        !d.path().join("state/tailscale").exists(),
        "tsnet made its directory"
    );
}

/// Needs ZETTY_E2E_TAILSCALE_AUTH_KEY_FILE: a 0600 file holding a reusable,
/// ephemeral auth key. Run by hand: cargo test --features tailnet -- --ignored
#[test]
#[ignore]
fn an_ephemeral_node_signs_in_and_says_who_it_is() {
    let key = std::env::var("ZETTY_E2E_TAILSCALE_AUTH_KEY_FILE").expect("no auth key file");
    let d = server_dir();
    let _s = Server::start_env(
        d.path(),
        &[
            ("ZETTY_TAILSCALE_AUTH_KEY_FILE", key.as_str()),
            ("ZETTY_TAILNET_NAME", "zetty-e2e-one"),
        ],
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (_, out, _) = zettyd(d.path(), &["tailnet", "status"]);
        if out.contains("zetty-e2e-one") && out.contains("100.") {
            break;
        }
        assert!(Instant::now() < deadline, "never running: {out}");
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Two ephemeral nodes on the real tailnet: one dials the other through its
/// server. Needs ZETTY_E2E_TAILSCALE_AUTH_KEY_FILE (an untagged key, so both
/// are the key owner's devices). Run by hand, as above.
#[test]
#[ignore]
fn two_ephemeral_nodes_reach_each_other() {
    use zetty_proto::Msg;
    use zettyd::client::Conn;
    let key = std::env::var("ZETTY_E2E_TAILSCALE_AUTH_KEY_FILE").expect("no auth key file");
    let (a, b) = (server_dir(), server_dir());
    let start = |d: &Path, name: &str| {
        Server::start_env(
            d,
            &[
                ("ZETTY_TAILSCALE_AUTH_KEY_FILE", key.as_str()),
                ("ZETTY_TAILNET_NAME", name),
            ],
        )
    };
    let (_sa, _sb) = (
        start(a.path(), "zetty-e2e-a"),
        start(b.path(), "zetty-e2e-b"),
    );
    let deadline = Instant::now() + Duration::from_secs(90);
    let conn = loop {
        let mut c = Conn::connect_within(
            &a.path().join("zettyd.sock"),
            "e2e",
            Duration::from_secs(20),
        )
        .unwrap();
        match c
            .request(Msg::Dial {
                peer: "zetty-e2e-b".into(),
            })
            .unwrap()
        {
            Msg::Dialed => break c,
            other => {
                assert!(Instant::now() < deadline, "never dialled: {other:?}");
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    };
    conn.set_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut b_over_tailnet =
        Conn::over(conn.into_stream(), "e2e", Duration::from_secs(20)).unwrap();
    assert!(matches!(
        b_over_tailnet.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

/// A corrupt saved sign-in starts no node; `tailnet status` says why, and
/// signing out forgets it. Linux only: macOS keeps it in the Keychain.
#[cfg(target_os = "linux")]
#[test]
fn a_corrupt_saved_sign_in_is_reported_and_forgotten_on_sign_out() {
    let d = server_dir();
    let state = common::private_dirs(d.path(), "state");
    let saved = state.join("tailnet-state");
    std::fs::write(&saved, b"not json").unwrap();
    std::fs::set_permissions(&saved, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let _s = Server::start(d.path());
    let (code, out, err) = zettyd(d.path(), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("unreadable") && out.contains("sign out"),
        "{out}"
    );
    let (code, _, err) = zettyd(d.path(), &["tailnet", "logout"]);
    assert_eq!(code, 0, "{err}");
    assert!(!saved.exists(), "the corrupt sign-in is still saved");
    let (_, out, _) = zettyd(d.path(), &["tailnet", "status"]);
    assert_eq!(out.trim(), "signed out of Tailscale");
}
