//! A connection that fails part-way: a request that times out, and one
//! interrupted from another thread. The server here is a fake that says
//! hello, then answers each request late, naming it.

mod common;

use std::os::unix::net::UnixListener;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use common::*;
use zetty_client::*;
use zetty_proto::{ErrorCode, Frame, Msg, PROTOCOL, read_frame, write_frame};

/// Answers every request after `late`, with an error naming the request's
/// type, so a reply that reaches the wrong request is plain to see.
fn slow_server(late: Duration) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = private_dir("zcf");
    let path = dir.path().join("zettyd.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { return };
            std::thread::spawn(move || {
                let _ = read_frame(&mut conn);
                let welcome = Msg::Welcome {
                    version: PROTOCOL,
                    server: "fake".into(),
                };
                let _ = write_frame(&mut conn, &Frame::Control(welcome));
                while let Ok(Some(Frame::Control(m))) = read_frame(&mut conn) {
                    std::thread::sleep(late);
                    let name = serde_json::to_value(&m).unwrap()["type"].clone();
                    let reply = Msg::Error {
                        code: ErrorCode::Internal,
                        message: format!("answer to {}", name.as_str().unwrap()),
                    };
                    if write_frame(&mut conn, &Frame::Control(reply)).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (dir, path)
}

#[test]
fn a_timed_out_request_ends_the_connection() {
    let (_d, path) = slow_server(Duration::from_millis(400));
    let c = connect(&path).unwrap();
    assert!(unsafe { zc_set_timeout(c, 100) });
    let e = request(c, r#"{"type":"list"}"#).unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    // The late answer to `list` must never reach the next request.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!unsafe { zc_set_timeout(c, 2_000) }, "a dead connection");
    let e = request(c, r#"{"type":"get_workspace"}"#).unwrap_err();
    assert!(e.contains("reconnect"), "{e}");
    unsafe { zc_close(c) };
}

#[test]
fn an_interrupt_unblocks_a_request() {
    let (_d, path) = slow_server(Duration::from_secs(30));
    let c = connect(&path).unwrap();
    assert!(unsafe { zc_set_timeout(c, 0) });
    let handle = c as usize;
    let asking = std::thread::spawn(move || request(handle as *mut ZcConn, r#"{"type":"list"}"#));
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    unsafe { zc_conn_interrupt(c) };
    let e = asking.join().unwrap().unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(2), "{e}");
    assert!(
        request(c, r#"{"type":"list"}"#)
            .unwrap_err()
            .contains("reconnect")
    );
    assert!(!unsafe { zc_conn_interrupt(null_mut()) });
    unsafe { zc_close(c) };
}

#[test]
fn an_interrupt_unblocks_a_stalled_input() {
    let s = Server::start();
    let c = connect(&s.socket()).unwrap();
    // A session that never reads its input: the holder's backlog fills,
    // then the socket, and a write blocks.
    let msg = r#"{"type":"create","name":"t-stall","cwd":"/tmp","command":["/bin/sh","-c","exec sleep 100"],"env":[],"cols":80,"rows":24}"#;
    assert_eq!(request(c, msg).unwrap()["type"], "created");
    unsafe { zc_close(c) };
    let mut err = null_mut();
    let path = cstr(&s.socket().display().to_string());
    unsafe extern "C" fn quiet(_: *mut std::ffi::c_void, _: u8, _: *const u8, _: usize) {}
    let st = unsafe {
        zc_attach(
            path.as_ptr(),
            cstr("test").as_ptr(),
            cstr("t-stall").as_ptr(),
            80,
            24,
            true,
            Some(quiet),
            null_mut(),
            &mut err,
        )
    };
    assert!(!st.is_null(), "{}", take(err));
    let handle = st as usize;
    let typing = std::thread::spawn(move || {
        let chunk = vec![b'x'; 4 << 20];
        let mut sent = 0usize;
        while unsafe { zc_stream_input(handle as *mut ZcStream, chunk.as_ptr(), chunk.len()) } {
            sent += 1;
            if sent > 64 {
                break;
            }
        }
        sent
    });
    std::thread::sleep(Duration::from_millis(1_500));
    assert!(!typing.is_finished(), "the write never stalled");
    let start = Instant::now();
    assert!(unsafe { zc_stream_interrupt(st) });
    typing.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!unsafe { zc_stream_input(st, b"x".as_ptr(), 1) });
    unsafe { zc_stream_close(st) };
}

/// A server that accepts but never says hello (stopped, wedged): the
/// connect gives up at the caller's timeout, not the library's.
#[test]
fn connect_within_gives_up_on_a_silent_server() {
    let dir = private_dir("zcs");
    let path = dir.path().join("zettyd.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let held = std::thread::spawn(move || listener.accept().map(|(c, _)| c));
    let (p, client) = (cstr(&path.display().to_string()), cstr("t"));
    let mut err = null_mut();
    let start = Instant::now();
    let c = unsafe { zc_connect_within(p.as_ptr(), client.as_ptr(), 300, null_mut(), &mut err) };
    assert!(c.is_null());
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    assert!(!take(err).is_empty());
    drop(held.join());
}

#[test]
fn connect_within_sets_the_request_timeout() {
    let (_d, path) = slow_server(Duration::from_millis(600));
    let (p, client) = (cstr(&path.display().to_string()), cstr("t"));
    let mut err = null_mut();
    let c = unsafe { zc_connect_within(p.as_ptr(), client.as_ptr(), 200, null_mut(), &mut err) };
    assert!(!c.is_null(), "{}", take(err));
    let start = Instant::now();
    let e = request(c, r#"{"type":"list"}"#).unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    assert!(
        start.elapsed() < Duration::from_millis(550),
        "{:?}",
        start.elapsed()
    );
    unsafe { zc_close(c) };
}

/// A server the app's update moved off its protocol (an older or newer
/// zettyd still running): the connect says which version it speaks, so
/// the app restarts it instead of taking it for one that is down.
#[test]
fn connect_within_says_which_protocol_a_refusing_server_speaks() {
    let dir = private_dir("zcr");
    let path = dir.path().join("zettyd.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            if let Ok(Some(Frame::Control(Msg::Hello { .. }))) = read_frame(&mut conn) {
                let refuse = Msg::Refuse {
                    reason: "no common version".into(),
                    min: PROTOCOL + 50,
                    max: PROTOCOL + 51,
                };
                let _ = write_frame(&mut conn, &Frame::Control(refuse));
            }
        }
    });
    let (p, client) = (cstr(&path.display().to_string()), cstr("t"));
    // A bound of its own, and 0 for the defaults: both say it.
    for timeout_ms in [2000, 0] {
        let (mut err, mut theirs) = (null_mut(), 0u16);
        let c = unsafe {
            zc_connect_within(
                p.as_ptr(),
                client.as_ptr(),
                timeout_ms,
                &mut theirs,
                &mut err,
            )
        };
        assert!(c.is_null());
        let why = take(err);
        assert_eq!(theirs, PROTOCOL + 51, "{timeout_ms} ms: {why}");
        assert!(why.contains("newer"), "{timeout_ms} ms: {why}");
    }
}
