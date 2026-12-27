//! Adopting the app's Tailscale sign-in: zettyd signs out the device it
//! had, saves the app's, names the device and exits, for launchd or systemd
//! to start it on the adopted sign-in. The sign-in never comes back out.
//! (Debug builds on the stand-in tailnet keep it in a file, never the
//! Keychain.)

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Server, server_dir};
use serde_json::json;
use zetty_proto::{ErrorCode, Msg};

const ME: &str = "192.0.2.10";
const BLOB: &[u8] = b"{\"node-key\":\"secret-test-state\"}";

struct Setup {
    _dir: tempfile::TempDir,
    srv: PathBuf,
    state: PathBuf,
    net: PathBuf,
}

fn setup() -> Setup {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    let node = |host: &str| {
        json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "macOS",
               "user_id": 7, "tags": [], "addresses": [], "online": true})
    };
    std::fs::write(
        net.join("whois.json"),
        json!({ME: node("zetty-one")}).to_string(),
    )
    .unwrap();
    let state = common::private_dirs(dir.path(), "state");
    Setup {
        srv: dir.path().join("srv"),
        state,
        net,
        _dir: dir,
    }
}

fn start(s: &Setup) -> Server {
    let net = s.net.display().to_string();
    let state = s.state.display().to_string();
    Server::start_env(
        &s.srv,
        &[
            ("ZETTY_TEST_TAILNET", net.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            ("ZETTY_STATE_DIR", state.as_str()),
        ],
    )
}

fn adopt(server: &Server, blob: &[u8], name: &str) -> (Msg, String) {
    let mut c = server.conn();
    let state: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    let reply = c
        .request(Msg::AdoptTailnet {
            state,
            name: name.into(),
        })
        .unwrap();
    let raw = serde_json::to_string(&reply).unwrap();
    (reply, raw)
}

fn exits_within(server: &mut Server, limit: Duration) -> Option<i32> {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = server.child.try_wait() {
            return Some(status.code().unwrap_or(-1));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn saved(state: &Path) -> Vec<u8> {
    std::fs::read(state.join("tailnet-state")).unwrap_or_default()
}

#[test]
fn an_adopted_state_is_saved_and_named() {
    let s = setup();
    let mut server = start(&s);
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(matches!(reply, Msg::Adopted { .. }), "{reply:?}");
    assert_eq!(saved(&s.state), BLOB);
    assert_eq!(
        std::fs::read_to_string(s.state.join("tailnet-name")).unwrap(),
        "zetty-desk"
    );
    assert_eq!(exits_within(&mut server, Duration::from_secs(3)), Some(0));
}

#[test]
fn the_old_node_is_signed_out_once_the_new_one_is_saved() {
    let s = setup();
    let mut server = start(&s);
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(matches!(reply, Msg::Adopted { .. }), "{reply:?}");
    let logouts = std::fs::read_to_string(s.net.join("logouts")).unwrap_or_default();
    assert_eq!(logouts.lines().count(), 1, "{logouts:?}");
    let _ = exits_within(&mut server, Duration::from_secs(3));
}

#[test]
fn adopt_never_answers_with_the_state() {
    let s = setup();
    let mut server = start(&s);
    let (_, raw) = adopt(&server, BLOB, "zetty-desk");
    assert!(!raw.contains("secret-test-state"), "{raw}");
    assert!(!raw.contains("\"state\""), "{raw}");
    let _ = exits_within(&mut server, Duration::from_secs(3));
}

/// The app tries again when it could not see zettyd come back (and keeps
/// its item): the same sign-in again changes nothing, and above all never
/// signs out the device it already is.
#[test]
fn a_repeated_adopt_changes_nothing() {
    let s = setup();
    let mut first = start(&s);
    assert!(matches!(
        adopt(&first, BLOB, "zetty-desk").0,
        Msg::Adopted {
            restarting: true,
            ..
        }
    ));
    assert_eq!(exits_within(&mut first, Duration::from_secs(3)), Some(0));
    let mut second = start(&s);
    // The app is told no restart comes, so it doesn't wait for one.
    assert!(matches!(
        adopt(&second, BLOB, "zetty-desk").0,
        Msg::Adopted {
            restarting: false,
            ..
        }
    ));
    assert_eq!(saved(&s.state), BLOB);
    assert_eq!(
        exits_within(&mut second, Duration::from_secs(1)),
        None,
        "restarted for nothing"
    );
    let logouts = std::fs::read_to_string(s.net.join("logouts")).unwrap_or_default();
    assert_eq!(logouts.lines().count(), 1, "signed out the adopted device");
}

/// Another sign-in after one was adopted is adopted in its turn.
#[test]
fn a_different_sign_in_is_adopted_again() {
    let s = setup();
    let mut first = start(&s);
    assert!(matches!(
        adopt(&first, BLOB, "zetty-desk").0,
        Msg::Adopted { .. }
    ));
    assert_eq!(exits_within(&mut first, Duration::from_secs(3)), Some(0));
    let mut second = start(&s);
    assert!(matches!(
        adopt(&second, b"other", "zetty-desk").0,
        Msg::Adopted { .. }
    ));
    assert_eq!(saved(&s.state), b"other");
    assert_eq!(exits_within(&mut second, Duration::from_secs(3)), Some(0));
}

#[test]
fn a_failed_save_answers_an_error_and_keeps_running() {
    let s = setup();
    let mut server = start(&s);
    // A directory where the state file goes: the save cannot write it.
    std::fs::create_dir_all(s.state.join("tailnet-state")).unwrap();
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(matches!(reply, Msg::Error { .. }), "{reply:?}");
    // Nothing was given up: the old device is still signed in.
    assert!(
        !s.net.join("logouts").exists(),
        "signed out before the save"
    );
    assert_eq!(exits_within(&mut server, Duration::from_secs(1)), None);
    assert!(matches!(
        server.conn().request(Msg::GetStatus).unwrap(),
        Msg::Status { .. }
    ));
}

/// The name is written before the sign-in: a name that can't be saved
/// gives nothing up, the sign-in included.
#[test]
fn a_name_that_cannot_be_saved_saves_nothing() {
    let s = setup();
    let mut server = start(&s);
    std::fs::create_dir_all(s.state.join("tailnet-name")).unwrap();
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(matches!(reply, Msg::Error { .. }), "{reply:?}");
    assert!(saved(&s.state).is_empty(), "the sign-in was saved anyway");
    assert!(!s.net.join("logouts").exists());
    assert_eq!(exits_within(&mut server, Duration::from_secs(1)), None);
}

/// Once the sign-in is saved the move is done, even if its fingerprint
/// can't be kept: resuming the old device would leave the saved sign-in
/// and the running device apart, and a retry would then sign out the
/// adopted one.
#[test]
fn a_fingerprint_that_cannot_be_kept_still_finishes_the_move() {
    let s = setup();
    let mut server = start(&s);
    std::fs::create_dir_all(s.state.join("tailnet-adopted")).unwrap();
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(
        matches!(
            reply,
            Msg::Adopted {
                restarting: true,
                ..
            }
        ),
        "{reply:?}"
    );
    assert_eq!(saved(&s.state), BLOB);
    assert_eq!(exits_within(&mut server, Duration::from_secs(3)), Some(0));
}

#[test]
fn a_name_that_is_not_zettys_is_refused() {
    let s = setup();
    let mut server = start(&s);
    let (reply, _) = adopt(&server, BLOB, "desk");
    assert!(
        matches!(
            reply,
            Msg::Error {
                code: ErrorCode::BadName,
                ..
            }
        ),
        "{reply:?}"
    );
    assert!(saved(&s.state).is_empty());
    assert_eq!(exits_within(&mut server, Duration::from_secs(1)), None);
}

#[test]
fn adopt_is_local_only() {
    use std::io::Write;
    let s = setup();
    let _server = start(&s);
    let path = s.net.join(format!("{ME}-47392.sock"));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match std::os::unix::net::UnixStream::connect(&path) {
            Ok(st) => break st,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("{e}"),
        }
    };
    // The stand-in says the dialler is this node itself, which admit
    // refuses; any peer that got this far would still be refused.
    writeln!(stream, "{ME}").unwrap();
    let mut c = zettyd::client::Conn::over(stream, "peer", Duration::from_secs(10));
    if let Ok(c) = c.as_mut() {
        let reply = c
            .request(Msg::AdoptTailnet {
                state: "00".into(),
                name: "zetty-desk".into(),
            })
            .unwrap_or(Msg::Error {
                code: ErrorCode::Refused,
                message: String::new(),
            });
        assert!(
            matches!(
                reply,
                Msg::Error {
                    code: ErrorCode::Refused,
                    ..
                }
            ),
            "{reply:?}"
        );
    }
    assert!(saved(&s.state).is_empty());
}

#[test]
fn the_app_port_comes_back_after_a_restart() {
    let s = setup();
    let mut first = start(&s);
    assert!(matches!(
        adopt(&first, BLOB, "zetty-desk").0,
        Msg::Adopted { .. }
    ));
    assert_eq!(exits_within(&mut first, Duration::from_secs(3)), Some(0));
    for port in [47391, 47392] {
        let _ = std::fs::remove_file(s.net.join(format!("{ME}-{port}.sock")));
    }
    let _second = start(&s);
    let deadline = Instant::now() + Duration::from_secs(10);
    for port in [47391, 47392] {
        let sock = s.net.join(format!("{ME}-{port}.sock"));
        while !sock.exists() {
            assert!(
                Instant::now() < deadline,
                "no listener on {port} after the restart"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let names = std::fs::read_to_string(s.net.join("starts")).unwrap();
    assert_eq!(names.lines().last(), Some("start zetty-desk"));
    let _ = std::fs::metadata(&s.state).map(|m| m.permissions().mode());
}

/// A sign-out that fails (offline) leaves a device in the tailnet that
/// nothing can use any more: the answer says so, for the app to tell its
/// user to remove it. (The stand-in cannot sign out.)
#[test]
fn an_old_device_that_was_not_signed_out_is_reported() {
    let s = setup();
    let mut server = start(&s);
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(
        matches!(
            reply,
            Msg::Adopted {
                restarting: true,
                old_device_left: true
            }
        ),
        "{reply:?}"
    );
    let _ = exits_within(&mut server, Duration::from_secs(3));
}

#[test]
fn an_old_device_that_was_signed_out_is_not_reported() {
    let s = setup();
    std::fs::write(s.net.join("can-sign-out"), "").unwrap();
    let mut server = start(&s);
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(
        matches!(
            reply,
            Msg::Adopted {
                restarting: true,
                old_device_left: false
            }
        ),
        "{reply:?}"
    );
    let _ = exits_within(&mut server, Duration::from_secs(3));
}

/// A device still starting (a Keychain prompt) can't be signed out yet:
/// the sign-in isn't taken, nothing is given up, and the app tries again.
#[test]
fn a_device_still_starting_is_not_replaced() {
    let s = setup();
    let net = s.net.display().to_string();
    let state = s.state.display().to_string();
    let mut server = Server::start_env(
        &s.srv,
        &[
            ("ZETTY_TEST_TAILNET", net.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ME),
            ("ZETTY_STATE_DIR", state.as_str()),
            ("ZETTY_TEST_TAILNET_START_SECS", "8"),
        ],
    );
    let (reply, _) = adopt(&server, BLOB, "zetty-desk");
    assert!(matches!(reply, Msg::Error { .. }), "{reply:?}");
    assert!(saved(&s.state).is_empty(), "the sign-in was saved anyway");
    assert_eq!(exits_within(&mut server, Duration::from_secs(1)), None);
}
