//! Requests through the C ABI.

mod common;

use std::ptr::null_mut;

use common::*;
use zetty_client::*;

#[test]
fn a_request_is_answered() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    let reply = request(c, r#"{"type":"get_workspace"}"#).unwrap();
    assert_eq!(reply["type"], "workspace_state", "{reply}");
    assert!(reply["workspace"]["projects"].is_array());
    unsafe { zc_close(c) };
}

#[test]
fn an_error_reply_is_a_reply() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    let reply = request(c, r#"{"type":"resolve","name":"nope"}"#).unwrap();
    assert_eq!(reply["type"], "error", "{reply}");
    unsafe { zc_close(c) };
}

#[test]
fn a_missing_server_says_why() {
    let dir = private_dir("zcl");
    let e = connect(&dir.path().join("zettyd.sock")).unwrap_err();
    assert!(e.contains("zettyd.sock"), "{e}");
}

#[test]
fn bad_json_is_an_error_not_a_crash() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    let e = request(c, "{not json").unwrap_err();
    assert!(e.contains("not a message"), "{e}");
    // The connection still works.
    assert!(request(c, r#"{"type":"list"}"#).is_ok());
    unsafe { zc_close(c) };
}

#[test]
fn an_unknown_type_is_refused_before_it_is_sent() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    // Serde reads any unknown type as `Msg::Unknown`, which the server
    // would answer as from a newer client: the caller made a typo instead.
    let e = request(c, r#"{"type":"bogus"}"#).unwrap_err();
    assert!(e.contains("not a message") && e.contains("bogus"), "{e}");
    // Nothing was sent, so the connection still works.
    assert!(request(c, r#"{"type":"list"}"#).is_ok());
    unsafe { zc_close(c) };
}

#[test]
fn null_arguments_are_errors() {
    let mut err = null_mut();
    let c = unsafe { zc_connect(std::ptr::null(), cstr("t").as_ptr(), &mut err) };
    assert!(c.is_null());
    assert!(take(err).contains("socket"));
    // No error slot: still NULL, nothing written.
    assert!(unsafe { zc_connect(std::ptr::null(), std::ptr::null(), null_mut()) }.is_null());
    let r = unsafe { zc_request(null_mut(), cstr("{}").as_ptr(), &mut err) };
    assert!(r.is_null());
    assert!(take(err).contains("connection"));
    unsafe {
        zc_close(null_mut());
        zc_string_free(null_mut());
    }
}

#[test]
fn invalid_utf8_is_an_error() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    let bad = [0xffu8, 0xfe, 0];
    let mut err = null_mut();
    let r = unsafe { zc_request(c, bad.as_ptr().cast(), &mut err) };
    assert!(r.is_null());
    assert!(take(err).contains("UTF-8"));
    unsafe { zc_close(c) };
}

#[test]
fn two_servers_at_once() {
    let (a, b) = (Server::start(), Server::start());
    let (ca, cb) = (connect(&a.socket()).unwrap(), connect(&b.socket()).unwrap());
    request(
        ca,
        r#"{"type":"edit","edit":{"type":"new_project","name":"only-a","root":"/tmp","preserve":true}}"#,
    )
    .unwrap();
    let ws = |c| {
        request(c, r#"{"type":"get_workspace"}"#).unwrap()["workspace"]["projects"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!((ws(ca), ws(cb)), (1, 0));
    unsafe {
        zc_close(ca);
        zc_close(cb);
    }
}

#[test]
fn the_protocol_is_named() {
    let v: serde_json::Value = serde_json::from_str(&take(zc_protocol())).unwrap();
    assert!(v["min"].as_u64().unwrap() <= v["max"].as_u64().unwrap());
    assert!(v["version"].is_string());
}

#[test]
fn a_timeout_can_be_set_or_lifted() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    assert!(unsafe { zc_set_timeout(c, 0) });
    assert!(request(c, r#"{"type":"list"}"#).is_ok());
    assert!(unsafe { zc_set_timeout(c, 2_000) });
    assert!(request(c, r#"{"type":"list"}"#).is_ok());
    assert!(!unsafe { zc_set_timeout(null_mut(), 1) });
    unsafe { zc_close(c) };
}

/// A server that welcomes one client, reads its request and answers with
/// `replies`, then stays silent until the test ends (or hangs up when
/// `hang_up`).
fn scripted(
    replies: Vec<zetty_proto::Msg>,
    hang_up: bool,
) -> (std::path::PathBuf, tempfile::TempDir) {
    use zetty_proto::{Frame, Msg, read_frame, write_frame};
    let dir = private_dir("zcn");
    let path = dir.path().join("fake.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        assert!(matches!(
            read_frame(&mut s),
            Ok(Some(Frame::Control(Msg::Hello { .. })))
        ));
        write_frame(
            &mut s,
            &Frame::Control(Msg::Welcome {
                version: zetty_proto::PROTOCOL,
                server: "fake".into(),
            }),
        )
        .unwrap();
        let _ = read_frame(&mut s);
        for r in replies {
            write_frame(&mut s, &Frame::Control(r)).unwrap();
        }
        if !hang_up {
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });
    (path, dir)
}

fn next(c: *mut ZcConn) -> Result<serde_json::Value, String> {
    let mut err = null_mut();
    let r = unsafe { zc_next(c, &mut err) };
    if r.is_null() {
        Err(take(err))
    } else {
        Ok(serde_json::from_str(&take(r)).unwrap())
    }
}

/// A request answered in several messages (a move's progress, then its
/// end) is read on with `zc_next`.
#[test]
fn next_reads_the_messages_after_a_reply() {
    use zetty_proto::Msg;
    let (path, _dir) = scripted(
        vec![
            Msg::MoveProgress {
                sent: 1,
                total: 2,
                files: 1,
            },
            Msg::MoveSent {
                path: "/there".into(),
                summary: serde_json::json!({"mode": "full"}),
            },
        ],
        true,
    );
    let c = connect(&path).unwrap();
    let first = request(c, r#"{"type":"get_move","id":"m1"}"#).unwrap();
    assert_eq!(first["type"], "move_progress", "{first}");
    let second = next(c).unwrap();
    assert_eq!(second["type"], "move_sent", "{second}");
    assert_eq!(second["path"], "/there");
    let e = next(c).unwrap_err();
    assert!(e.contains("connection"), "{e}");
    unsafe { zc_close(c) };
}

/// Silence past the timeout is an error, never a wait for ever.
#[test]
fn next_times_out_on_silence() {
    use zetty_proto::Msg;
    let (path, _dir) = scripted(
        vec![Msg::MoveProgress {
            sent: 1,
            total: 2,
            files: 1,
        }],
        false,
    );
    let c = connect(&path).unwrap();
    request(c, r#"{"type":"get_move","id":"m1"}"#).unwrap();
    assert!(unsafe { zc_set_timeout(c, 300) });
    let started = std::time::Instant::now();
    let e = next(c).unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    unsafe { zc_close(c) };
}
