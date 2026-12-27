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
const PORT: u16 = 47392;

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
        "192.0.2.20": "slow",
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
fn a_refused_hello_gives_the_servers_reason() {
    let (_d, _s, net) = server();
    let err = Conn::over(dial_as(&net, "192.0.2.17"), "peer", Duration::from_secs(10))
        .err()
        .expect("a refused peer was welcomed");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
    let why = err.to_string();
    assert!(why.contains("isn't signed in to Tailscale as you"), "{why}");
    assert!(!why.contains("welcome"), "{why}");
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

fn zettyd(srv: &Path, args: &[&str]) -> (i32, String, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_zettyd"))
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

#[test]
fn tailnet_status_names_this_node() {
    let (d, _s, _net) = server();
    let (code, out, err) = zettyd(&d.path().join("srv"), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("zetty-one") && out.contains(ME), "{out}");
}

#[test]
fn tailnet_status_without_a_node_says_signed_out() {
    let d = server_dir();
    let _s = Server::start(d.path());
    let (code, out, err) = zettyd(d.path(), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("signed out"), "{out}");
}

#[test]
fn tailnet_status_without_a_server_says_so() {
    let d = server_dir();
    let (code, _, err) = zettyd(d.path(), &["tailnet", "status"]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("zettyd is not running"), "{err}");
}

#[cfg(not(feature = "tailnet"))]
#[test]
fn login_without_tailscale_built_in_says_so() {
    let d = server_dir();
    let _s = Server::start(d.path());
    let (code, _, err) = zettyd(d.path(), &["tailnet", "login"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("built without Tailscale"), "{err}");
}

#[test]
fn peers_waiting_for_whois_are_capped() {
    let (_d, s, net) = server();
    // More than the cap, all waiting on a slow WhoIs.
    let mut waiting: Vec<UnixStream> = (0..70).map(|_| dial_as(&net, "192.0.2.20")).collect();
    // The one past the cap is closed at once, unread and unanswered.
    let last = waiting.last_mut().unwrap();
    last.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut buf = [0u8; 1];
    let started = std::time::Instant::now();
    let n = std::io::Read::read(last, &mut buf).expect("still open after 2 s");
    assert_eq!(n, 0, "it was answered");
    assert!(started.elapsed() < Duration::from_secs(2));
    // This machine's own clients are still served at once.
    let started = std::time::Instant::now();
    assert!(matches!(
        s.conn().request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A server on the stand-in tailnet that was never signed in: its node
/// starts only for `tailnet login`, after `extra` (more stand-in settings).
fn signed_out_server(extra: &[(&str, &str)]) -> (tempfile::TempDir, Server, std::path::PathBuf) {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let mut env = vec![
        ("ZETTY_TEST_TAILNET", net_str.as_str()),
        ("ZETTY_TEST_TAILNET_ME", ME),
        ("ZETTY_TEST_TAILNET_SIGNED_OUT", "1"),
    ];
    env.extend_from_slice(extra);
    let s = Server::start_env(&dir.path().join("srv"), &env);
    (dir, s, net)
}

/// How many times the stand-in's node was started.
fn starts(net: &Path) -> usize {
    std::fs::read_to_string(net.join("starts"))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

#[test]
fn two_logins_at_once_start_one_node() {
    let (d, _s, net) = signed_out_server(&[("ZETTY_TEST_TAILNET_START_SECS", "2")]);
    assert_eq!(starts(&net), 0, "a node started before any sign-in");
    let srv = d.path().join("srv");
    let logins: Vec<_> = (0..2)
        .map(|_| {
            let srv = srv.clone();
            std::thread::spawn(move || zettyd(&srv, &["tailnet", "login"]))
        })
        .collect();
    for login in logins {
        login.join().unwrap();
    }
    assert_eq!(starts(&net), 1, "two sign-ins started two nodes");
}

#[test]
fn a_slow_node_start_does_not_hold_up_local_clients() {
    // A Keychain prompt on an ad-hoc rebuild holds the start this long.
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let started = std::time::Instant::now();
    let s = Server::start_env(
        &dir.path().join("srv"),
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            ("ZETTY_TEST_TAILNET_START_SECS", "20"),
        ],
    );
    assert!(matches!(
        s.conn().request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let (code, out, err) = zettyd(&dir.path().join("srv"), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("starting"), "{out}");
}

#[test]
fn a_node_that_failed_to_start_says_why_in_its_status() {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let _s = Server::start_env(
        &dir.path().join("srv"),
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            (
                "ZETTY_TEST_TAILNET_START_ERROR",
                "the saved sign-in is unreadable",
            ),
        ],
    );
    let (code, out, err) = zettyd(&dir.path().join("srv"), &["tailnet", "status"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("signed out") && out.contains("the saved sign-in is unreadable"),
        "{out}"
    );
}

#[test]
fn signing_out_after_a_failed_start_forgets_it() {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let srv = dir.path().join("srv");
    let _s = Server::start_env(
        &srv,
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            (
                "ZETTY_TEST_TAILNET_START_ERROR",
                "the saved sign-in is unreadable",
            ),
        ],
    );
    let (code, out, err) = zettyd(&srv, &["tailnet", "logout"]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("unreadable"), "{out}");
    let (_, out, _) = zettyd(&srv, &["tailnet", "status"]);
    assert_eq!(out.trim(), "signed out of Tailscale");
}

/// Signing out while the node is still starting (a Keychain prompt holds
/// it) waits for the start and signs that node out: it never says signed
/// out while the node comes up signed in. (The test node cannot sign out,
/// so here the sign-out says so.)
#[test]
fn a_sign_out_during_a_slow_start_signs_that_node_out() {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let srv = dir.path().join("srv");
    let _s = Server::start_env(
        &srv,
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            ("ZETTY_TEST_TAILNET_START_SECS", "7"),
        ],
    );
    let (code, out, err) = zettyd(&srv, &["tailnet", "logout"]);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        let (_, status, _) = zettyd(&srv, &["tailnet", "status"]);
        if !status.contains("starting") || std::time::Instant::now() > deadline {
            break status;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let running = !status.contains("signed out");
    assert!(
        !(code == 0 && running),
        "the sign-out said {out:?} {err:?}, then the status {status:?}"
    );
}

/// A locked login Keychain (a server started over SSH, or before the
/// first unlock) is not an unreadable sign-in: the node waits for it, says
/// so, and starts once it is unlocked, with nothing deleted and no restart.
#[test]
fn a_locked_keychain_starts_the_node_once_unlocked() {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    tailnet(&net);
    let net_str = net.display().to_string();
    let locked = dir.path().join("locked");
    std::fs::write(&locked, b"").unwrap();
    let locked_str = locked.display().to_string();
    let srv = dir.path().join("srv");
    let _s = Server::start_env(
        &srv,
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            ("ZETTY_TEST_TAILNET_LOCKED", locked_str.as_str()),
        ],
    );
    let (_, out, _) = zettyd(&srv, &["tailnet", "status"]);
    assert!(out.contains("Keychain"), "{out}");
    std::fs::remove_file(&locked).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (_, out, _) = zettyd(&srv, &["tailnet", "status"]);
        if out.contains("on Tailscale as zetty-one") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "still not started once unlocked: {out}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The names the stand-in's node was started with, oldest first.
fn start_names(net: &Path) -> Vec<String> {
    std::fs::read_to_string(net.join("starts"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.strip_prefix("start ").unwrap_or("").to_owned())
        .collect()
}

/// Waits for the node's first start to be recorded.
fn wait_started(net: &Path, at_least: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while starts(net) < at_least {
        assert!(
            std::time::Instant::now() < deadline,
            "the node never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_device_is_named_without_the_server_suffix() {
    let (_d, _s, net) = server();
    wait_started(&net, 1);
    let name = start_names(&net).pop().unwrap();
    assert!(name.starts_with("zetty-"), "{name}");
    assert!(!name.ends_with("-server"), "{name}");
}

#[test]
fn a_name_the_app_gave_is_used_after_a_restart() {
    let (dir, s, net) = server();
    wait_started(&net, 1);
    let mut c = s.conn();
    match c
        .request(Msg::RenameTailnet {
            name: "zetty-desk".into(),
        })
        .unwrap()
    {
        Msg::Tailnet { .. } => {}
        other => panic!("not renamed: {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(net.join(format!("{ME}.name"))).unwrap(),
        "zetty-desk"
    );
    drop(c);
    drop(s);
    let net_str = net.display().to_string();
    let _again = Server::start_env(
        &dir.path().join("srv"),
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
        ],
    );
    wait_started(&net, 2);
    assert_eq!(start_names(&net).pop().unwrap(), "zetty-desk");
}

#[test]
fn a_name_that_is_not_zettys_is_refused() {
    let (_d, s, _net) = server();
    let mut c = s.conn();
    assert!(matches!(
        c.request(Msg::RenameTailnet {
            name: "desk".into()
        })
        .unwrap(),
        Msg::Error {
            code: ErrorCode::BadName,
            ..
        }
    ));
}

#[test]
fn rename_is_local_only() {
    let (_d, _s, net) = server();
    let mut c = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10)).unwrap();
    assert!(matches!(
        c.request(Msg::RenameTailnet {
            name: "zetty-hijack".into()
        })
        .unwrap(),
        Msg::Error {
            code: ErrorCode::Refused,
            ..
        }
    ));
}

#[test]
fn the_full_status_carries_every_peer() {
    let (_d, s, net) = server();
    wait_started(&net, 1);
    let mut c = s.conn();
    let status = match c.request(Msg::GetTailnetStatus).unwrap() {
        Msg::TailnetStatus { status } => status,
        other => panic!("{other:?}"),
    };
    assert_eq!(status["backend"], "Running");
    assert_eq!(status["me"]["host_name"], "zetty-one");
    let two = status["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["host_name"] == "zetty-two")
        .expect("zetty-two listed");
    assert_eq!(two["user_id"], 7);
    assert_eq!(two["addresses"][0], "192.0.2.11");
}

fn set_serving(s: &Server, server: bool, app: bool) {
    match s.conn().request(Msg::SetServing { server, app }).unwrap() {
        Msg::Serving {
            server: got,
            app: got_app,
        } => assert_eq!((got, got_app), (server, app)),
        other => panic!("{other:?}"),
    }
}

/// With `zetty-server` off on this machine (only Other Macs on), its peers
/// are not served the server protocol: told so, nothing they sent read.
#[test]
fn a_peer_is_refused_while_the_server_is_not_served() {
    let (_d, s, net) = server();
    set_serving(&s, false, true);
    let err = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10))
        .err()
        .expect("served with the server off");
    assert!(err.to_string().contains("isn't serving"), "{err}");
}

/// Turning the server off ends the peers' connections it was serving.
#[test]
fn turning_the_server_off_ends_its_peers() {
    let (_d, s, net) = server();
    let mut c = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10)).unwrap();
    assert!(matches!(
        c.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
    set_serving(&s, false, true);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !matches!(c.request(Msg::GetWorkspace), Ok(Msg::WorkspaceState { .. })),
        "still served after the server was turned off"
    );
}

/// The choice is kept for the server's next start, the app closed or not.
#[test]
fn the_serving_choice_outlives_a_restart() {
    let (dir, s, net) = server();
    set_serving(&s, false, false);
    drop(s);
    let net_str = net.display().to_string();
    let _again = Server::start_env(
        &dir.path().join("srv"),
        &[
            ("ZETTY_TEST_TAILNET", net_str.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
        ],
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !net.join(format!("{ME}-47392.sock")).exists() {
        assert!(std::time::Instant::now() < deadline, "no listener");
        std::thread::sleep(Duration::from_millis(20));
    }
    let err = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10))
        .err()
        .expect("served after a restart with the server off");
    assert!(err.to_string().contains("isn't serving"), "{err}");
}

/// The app writes the choice with `zettyd serving` before it removes the
/// service: a zettyd still running (its removal failed) is told too, so it
/// never goes on serving what the app turned off.
#[test]
fn the_serving_command_tells_a_running_server() {
    let (dir, _s, net) = server();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_zettyd"))
        .args(["serving", "--server", "off", "--app", "off"])
        .env("ZETTY_SERVER_DIR", dir.path().join("srv"))
        .env_remove("ZETTY_STATE_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10))
        .err()
        .expect("still served after `zettyd serving` turned it off");
    assert!(err.to_string().contains("isn't serving"), "{err}");
}

#[test]
fn set_serving_is_local_only() {
    let (_d, _s, net) = server();
    let mut c = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10)).unwrap();
    assert!(matches!(
        c.request(Msg::SetServing {
            server: true,
            app: true
        })
        .unwrap(),
        Msg::Error {
            code: ErrorCode::Refused,
            ..
        }
    ));
}

/// The device carries this Mac's Other Macs and its server: only this
/// machine signs it in or out, or reads its whole view of the tailnet.
#[test]
fn signing_in_out_and_the_full_status_are_local_only() {
    let (_d, _s, net) = server();
    let mut c = Conn::over(dial_as(&net, "192.0.2.11"), "peer", Duration::from_secs(10)).unwrap();
    for msg in [Msg::TailnetLogin, Msg::TailnetLogout, Msg::GetTailnetStatus] {
        let reply = c.request(msg.clone()).unwrap();
        assert!(
            matches!(
                reply,
                Msg::Error {
                    code: ErrorCode::Refused,
                    ..
                }
            ),
            "{msg:?} answered a peer: {reply:?}"
        );
    }
}
