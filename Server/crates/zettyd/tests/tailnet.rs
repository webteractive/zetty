//! Tailnet peers, through the loopback stand-in for Tailscale (debug builds
//! only): `<dir>/whois.json` says who each address is, and a dialler sends
//! its own address as a first line, which the stand-in's listener takes.

mod common;

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg, read_frame, write_frame};
use zettyd::client::Conn;

pub const ME: &str = "192.0.2.10";
const PORT: u16 = 47391;

fn node(id: &str, host: &str, user: i64, tags: &[&str]) -> Value {
    json!({"stable_id": id, "host_name": host, "dns_name": format!("{host}.tailnet.example"),
           "os": "linux", "user_id": user, "tags": tags, "addresses": [], "online": true})
}

/// The stand-in tailnet: who each address is.
fn tailnet(dir: &Path) {
    let whois = json!({
        ME: node("n-1", "zetty-one", 7, &[]),
        "192.0.2.11": node("n-2", "zetty-two", 7, &[]),
        "192.0.2.17": node("n-66", "zetty-theirs", 8, &[]),
        "192.0.2.18": node("n-67", "glens-macbook", 7, &[]),
        "192.0.2.19": "error",
    });
    std::fs::write(dir.join("whois.json"), whois.to_string()).unwrap();
}

/// A server on the stand-in tailnet at `ME`, and the tailnet's directory.
fn server() -> (tempfile::TempDir, Server, std::path::PathBuf) {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let s = Server::start_env(
        &dir.path().join("srv"),
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
        ],
    );
    (dir, s, net)
}

/// Connects to the server's tailnet listener as `from`.
fn dial_as(net: &Path, from: &str) -> UnixStream {
    let path = net.join(format!("{ME}-{PORT}.sock"));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut s = loop {
        match UnixStream::connect(&path) {
            Ok(s) => break s,
            Err(e) if std::time::Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("no tailnet listener at {}: {e}", path.display()),
        }
    };
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(s, "{from}").unwrap();
    s
}

fn refusal(mut s: UnixStream) -> String {
    match read_frame(&mut s) {
        Ok(Some(Frame::Control(Msg::Error {
            code: ErrorCode::Refused,
            message,
        }))) => message,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn an_admitted_peer_gets_the_workspace() {
    let (_d, _s, net) = server();
    let mut c = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10)).unwrap();
    assert!(matches!(
        c.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

#[test]
fn a_refused_peer_is_told_why_and_nothing_it_sent_is_read() {
    let (_d, s, net) = server();
    let mut peer = dial_as(&net, "192.0.2.17");
    // It talks first: a hello and an edit, before any answer.
    let hello = Msg::Hello {
        min: 1,
        max: 1,
        client: "peer".into(),
    };
    let edit = json!({"type": "new_project", "name": "theirs", "root": "/tmp", "preserve": true});
    write_frame(&mut peer, &Frame::Control(hello)).unwrap();
    write_frame(&mut peer, &Frame::Control(Msg::Edit { edit })).unwrap();
    let why = refusal(peer);
    assert!(why.contains("isn't signed in to Tailscale as you"), "{why}");
    match s.conn().request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            assert!(
                !workspace.to_string().contains("theirs"),
                "the refused edit was applied"
            )
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_machines_own_tailscale_device_is_refused() {
    let (_d, _s, net) = server();
    assert!(refusal(dial_as(&net, "192.0.2.18")).contains("isn't a Zetty"));
}

#[test]
fn a_peer_whose_whois_fails_or_is_unknown_is_refused() {
    let (_d, _s, net) = server();
    assert!(!refusal(dial_as(&net, "192.0.2.19")).is_empty());
    assert!(refusal(dial_as(&net, "192.0.2.21")).contains("Tailscale doesn't know"));
}
