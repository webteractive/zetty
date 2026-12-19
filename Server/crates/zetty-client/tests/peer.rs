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
            &mut error,
        )
    };
    assert!(conn.is_null());
    let why = take(error);
    assert!(why.contains("zetty-nowhere"), "{why}");
}
