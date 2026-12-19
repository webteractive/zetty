//! `zc_connect_peer`: another server on the tailnet, through this one.

mod common;

use std::ptr;

use common::{Server, connect, cstr, request, take};
use zetty_client::*;

/// Two servers on the stand-in tailnet (debug builds only).
fn pair() -> (tempfile::TempDir, Server, Server) {
    let net = tempfile::Builder::new()
        .prefix("zn")
        .tempdir_in("/tmp")
        .unwrap();
    let node = |host: &str| {
        serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "linux",
                           "user_id": 7, "tags": [], "addresses": [], "online": true})
    };
    let whois =
        serde_json::json!({"192.0.2.10": node("zetty-one"), "192.0.2.11": node("zetty-two")});
    std::fs::write(net.path().join("whois.json"), whois.to_string()).unwrap();
    let n = net.path().display().to_string();
    let one = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
    ]);
    let two = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.11"),
    ]);
    while !net.path().join("192.0.2.11-47391.sock").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (net, one, two)
}

#[test]
fn a_peer_is_reached_through_this_server() {
    let (_net, one, two) = pair();
    // Something only the second server has: a project of its own.
    let direct = connect(&two.socket()).unwrap();
    let edit = r#"{"type":"edit","edit":{"type":"new_project","name":"only-two","root":"/tmp","preserve":true}}"#;
    assert_eq!(request(direct, edit).unwrap()["type"], "edited");
    unsafe { zc_close(direct) };
    let mut error = ptr::null_mut();

    let conn = unsafe {
        zc_connect_peer(
            cstr(&one.socket().display().to_string()).as_ptr(),
            cstr("t").as_ptr(),
            cstr("zetty-two").as_ptr(),
            0,
            ptr::null_mut(),
            &mut error,
        )
    };
    assert!(!conn.is_null(), "{}", take(error));
    let ws = request(conn, r#"{"type":"get_workspace"}"#)
        .unwrap()
        .to_string();
    assert!(ws.contains("only-two"), "{ws}");
    unsafe { zc_close(conn) };
}

#[test]
fn an_unknown_peer_is_an_error_naming_it() {
    let (_net, one, _two) = pair();
    let mut error = ptr::null_mut();
    let conn = unsafe {
        zc_connect_peer(
            cstr(&one.socket().display().to_string()).as_ptr(),
            cstr("t").as_ptr(),
            cstr("zetty-nowhere").as_ptr(),
            0,
            ptr::null_mut(),
            &mut error,
        )
    };
    assert!(conn.is_null());
    let why = take(error);
    assert!(why.contains("zetty-nowhere"), "{why}");
}

/// A peer that refuses every hello, claiming protocol `min..=max`, where
/// the stand-in tailnet dials `addr`.
fn refusing_peer(net: &std::path::Path, addr: &str, min: u16, max: u16) {
    use zetty_proto::{Frame, Msg, read_frame, write_frame};
    let listener =
        std::os::unix::net::UnixListener::bind(net.join(format!("{addr}-47391.sock"))).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { return };
            // The stand-in tailnet's dialler first sends its address, a line.
            let mut byte = [0u8; 1];
            while std::io::Read::read(&mut s, &mut byte).is_ok_and(|n| n == 1) && byte[0] != b'\n' {
            }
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
}

fn net_with(names: &[(&str, &str)]) -> tempfile::TempDir {
    let net = tempfile::Builder::new()
        .prefix("zn")
        .tempdir_in("/tmp")
        .unwrap();
    let whois: serde_json::Map<String, serde_json::Value> = names
        .iter()
        .map(|(addr, host)| {
            (
                (*addr).to_owned(),
                serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "",
                    "os": "linux", "user_id": 7, "tags": [], "addresses": [], "online": true}),
            )
        })
        .collect();
    std::fs::write(
        net.path().join("whois.json"),
        serde_json::Value::Object(whois).to_string(),
    )
    .unwrap();
    net
}

/// The app shows such a peer as needing an update, so the library hands
/// back the newest version it speaks along with the advice.
#[test]
fn a_peer_on_another_protocol_says_which_it_speaks() {
    let net = net_with(&[("192.0.2.10", "zetty-one"), ("192.0.2.11", "zetty-two")]);
    refusing_peer(net.path(), "192.0.2.11", 50, 51);
    let n = net.path().display().to_string();
    let one = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
    ]);
    let mut theirs: u16 = 0;
    let mut error = ptr::null_mut();
    let conn = unsafe {
        zc_connect_peer(
            cstr(one.socket().to_str().unwrap()).as_ptr(),
            cstr("t").as_ptr(),
            cstr("zetty-two").as_ptr(),
            0,
            &mut theirs,
            &mut error,
        )
    };
    assert!(conn.is_null());
    let why = take(error);
    assert_eq!(theirs, 51, "{why}");
    assert!(why.contains("newer"), "{why}");
}

/// Dialling waits as long as the server's own dial may take, whatever
/// shorter bound the caller sets for its requests.
#[test]
fn a_slow_dial_outlasts_a_short_request_timeout() {
    let net = net_with(&[("192.0.2.10", "zetty-one"), ("192.0.2.11", "zetty-two")]);
    let n = net.path().display().to_string();
    let one = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
        ("ZETTY_TEST_TAILNET_DIAL_SECS", "4"),
    ]);
    let _two = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.11"),
    ]);
    while !net.path().join("192.0.2.11-47391.sock").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut theirs: u16 = 0;
    let mut error = ptr::null_mut();
    let conn = unsafe {
        zc_connect_peer(
            cstr(one.socket().to_str().unwrap()).as_ptr(),
            cstr("t").as_ptr(),
            cstr("zetty-two").as_ptr(),
            2000,
            &mut theirs,
            &mut error,
        )
    };
    assert!(!conn.is_null(), "{}", take(error));
    unsafe { zc_close(conn) };
}
