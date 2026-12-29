//! The app link through the C ABI: the app's side of `AttachApp`.

mod common;

use std::ptr::null_mut;
use std::time::{Duration, Instant};

use common::*;
use zetty_client::*;

fn open(s: &Server) -> Result<*mut ZcAppLink, String> {
    let mut error = null_mut();
    let link = unsafe {
        zc_app_link_open(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            &mut error,
        )
    };
    if link.is_null() {
        Err(take(error))
    } else {
        Ok(link)
    }
}

fn next(link: *mut ZcAppLink) -> Result<serde_json::Value, String> {
    let mut error = null_mut();
    let call = unsafe { zc_app_link_next(link, &mut error) };
    if call.is_null() {
        return Err(take(error));
    }
    Ok(serde_json::from_str(&take(call)).unwrap())
}

#[test]
fn a_call_reaches_the_link_and_its_reply_the_caller() {
    let s = Server::start();
    let link = open(&s).unwrap();
    let socket = s.socket();
    let caller = std::thread::spawn(move || {
        let c = connect(&socket).unwrap();
        let reply = request(
            c,
            r#"{"type":"app_request","verb":"focus","args":{"argv":["--pane","ab"]}}"#,
        );
        unsafe { zc_close(c) };
        reply.unwrap()
    });
    let call = next(link).unwrap();
    assert_eq!(call["type"], "app_call", "{call}");
    assert_eq!(call["verb"], "focus");
    assert_eq!(call["args"]["argv"][1], "ab");
    assert_eq!(call["origin"], "local");
    let id = call["id"].as_u64().unwrap();
    assert!(unsafe {
        zc_app_link_reply(link, id, cstr("focused\n").as_ptr(), std::ptr::null(), 0)
    });
    let answer = caller.join().unwrap();
    assert_eq!(answer["type"], "app_done", "{answer}");
    assert_eq!(answer["output"], "focused\n");
    unsafe { zc_app_link_close(link) };
}

#[test]
fn an_error_reply_reaches_the_caller() {
    let s = Server::start();
    let link = open(&s).unwrap();
    let socket = s.socket();
    let caller = std::thread::spawn(move || {
        let c = connect(&socket).unwrap();
        let reply = request(
            c,
            r#"{"type":"app_request","verb":"view","args":{"argv":[]}}"#,
        );
        unsafe { zc_close(c) };
        reply.unwrap()
    });
    let id = next(link).unwrap()["id"].as_u64().unwrap();
    assert!(unsafe {
        zc_app_link_reply(
            link,
            id,
            cstr("").as_ptr(),
            cstr("no such file").as_ptr(),
            1,
        )
    });
    let answer = caller.join().unwrap();
    assert_eq!(answer["type"], "error", "{answer}");
    assert_eq!(answer["code"], "internal", "{answer}");
    assert!(
        answer["message"].as_str().unwrap().contains("no such file"),
        "{answer}"
    );
    // The app's usage error (exit 2) is the caller's.
    let socket = s.socket();
    let caller = std::thread::spawn(move || {
        let c = connect(&socket).unwrap();
        let reply = request(
            c,
            r#"{"type":"app_request","verb":"tiles","args":{"argv":["--nope"]}}"#,
        );
        unsafe { zc_close(c) };
        reply.unwrap()
    });
    let id = next(link).unwrap()["id"].as_u64().unwrap();
    assert!(unsafe {
        zc_app_link_reply(
            link,
            id,
            cstr("").as_ptr(),
            cstr("unknown flag").as_ptr(),
            2,
        )
    });
    let answer = caller.join().unwrap();
    assert_eq!(answer["code"], "usage", "{answer}");
    unsafe { zc_app_link_close(link) };
}

#[test]
fn a_second_link_is_refused() {
    let s = Server::start();
    let first = open(&s).unwrap();
    let e = open(&s).unwrap_err();
    assert!(e.contains("attached"), "{e}");
    unsafe { zc_app_link_close(first) };
}

#[test]
fn interrupt_ends_a_blocked_next() {
    let s = Server::start();
    let link = open(&s).unwrap() as usize;
    let waiter = std::thread::spawn(move || next(link as *mut ZcAppLink));
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    assert!(unsafe { zc_app_link_interrupt(link as *mut ZcAppLink) });
    assert!(waiter.join().unwrap().is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    unsafe { zc_app_link_close(link as *mut ZcAppLink) };
}

#[test]
fn next_ends_when_the_server_goes() {
    let s = Server::start();
    let link = open(&s).unwrap() as usize;
    let waiter = std::thread::spawn(move || next(link as *mut ZcAppLink));
    std::thread::sleep(Duration::from_millis(300));
    drop(s);
    assert!(waiter.join().unwrap().is_err());
    unsafe { zc_app_link_close(link as *mut ZcAppLink) };
}

/// A server that attached the app and then stopped reading (wedged): a
/// reply gives up within the link's write timeout instead of holding the
/// app's call thread for good.
#[test]
fn a_reply_to_a_server_that_stopped_reading_gives_up() {
    use std::os::unix::net::UnixListener;
    use zetty_proto::{Frame, Msg, PROTOCOL, read_frame, write_frame};
    let dir = private_dir("zal");
    let path = dir.path().join("zettyd.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let held = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let _ = read_frame(&mut conn);
        let welcome = Msg::Welcome {
            version: PROTOCOL,
            server: "fake".into(),
        };
        write_frame(&mut conn, &Frame::Control(welcome)).unwrap();
        let _ = read_frame(&mut conn);
        write_frame(&mut conn, &Frame::Control(Msg::AppAttached)).unwrap();
        std::thread::sleep(Duration::from_secs(20));
        drop(conn);
    });
    let mut error = null_mut();
    let link = unsafe {
        zc_app_link_open(
            cstr(&path.display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            &mut error,
        )
    };
    assert!(!link.is_null(), "{}", take(error));
    let big = cstr(&"x".repeat(4 << 20));
    let start = Instant::now();
    let sent = unsafe { zc_app_link_reply(link, 1, big.as_ptr(), std::ptr::null(), 0) };
    assert!(!sent);
    assert!(
        start.elapsed() < Duration::from_secs(9),
        "{:?}",
        start.elapsed()
    );
    unsafe { zc_app_link_close(link) };
    drop(held);
}

fn projects(c: *mut ZcConn) -> Vec<String> {
    let ws = request(c, r#"{"type":"get_workspace"}"#).unwrap();
    ws["workspace"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect()
}

// The app's link is the app's presence (spec 2026-12-29, scratch lifetime):
// a scratch pane made for its token lives while the link is open and ends
// once the link is gone.
#[test]
fn a_link_opened_with_a_token_keeps_that_tokens_scratch_alive() {
    let s = Server::start_env(&[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut error = null_mut();
    let link = unsafe {
        zc_app_link_open_owner(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            cstr("app-token").as_ptr(),
            &mut error,
        )
    };
    assert!(!link.is_null(), "{}", take(error));
    let c = connect(&s.socket()).unwrap();
    let made = request(c, r#"{"type":"scratch","owner":"app-token"}"#).unwrap();
    let project = made["project"].as_str().unwrap().to_owned();
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        projects(c).contains(&project),
        "ended while the link was open"
    );
    unsafe { zc_app_link_close(link) };
    let deadline = Instant::now() + Duration::from_secs(10);
    while projects(c).contains(&project) {
        assert!(Instant::now() < deadline, "the scratch outlived the link");
        std::thread::sleep(Duration::from_millis(200));
    }
    unsafe { zc_close(c) };
}
