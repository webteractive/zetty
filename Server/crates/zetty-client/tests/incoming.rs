//! Other Macs callers through the C ABI: the app link hears of each one,
//! and `zc_take_incoming` gives the app the caller as a raw descriptor.

mod common;

use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::ptr::null_mut;
use std::time::Duration;

use common::{Server, cstr, take};
use zetty_client::*;

fn server() -> (tempfile::TempDir, Server) {
    let net = tempfile::Builder::new()
        .prefix("zn")
        .tempdir_in("/tmp")
        .unwrap();
    let node = |host: &str| {
        serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "macOS",
                           "user_id": 7, "tags": [], "addresses": [], "online": true})
    };
    let whois =
        serde_json::json!({"192.0.2.10": node("zetty-one"), "192.0.2.11": node("zetty-two")});
    std::fs::write(net.path().join("whois.json"), whois.to_string()).unwrap();
    let n = net.path().display().to_string();
    let s = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", &n),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
    ]);
    while !net.path().join("192.0.2.10-47391.sock").exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    (net, s)
}

fn call_from_two(net: &tempfile::TempDir) -> UnixStream {
    let mut s = UnixStream::connect(net.path().join("192.0.2.10-47391.sock")).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(s, "192.0.2.11").unwrap();
    s
}

fn open_link(s: &Server) -> *mut ZcAppLink {
    let mut error = null_mut();
    let link = unsafe {
        zc_app_link_open(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            &mut error,
        )
    };
    assert!(!link.is_null(), "{}", take(error));
    link
}

fn next(link: *mut ZcAppLink) -> serde_json::Value {
    let mut error = null_mut();
    let frame = unsafe { zc_app_link_next(link, &mut error) };
    assert!(!frame.is_null(), "{}", take(error));
    serde_json::from_str(&take(frame)).unwrap()
}

#[test]
fn zc_app_link_next_returns_an_incoming_caller() {
    let (net, s) = server();
    let link = open_link(&s);
    let _caller = call_from_two(&net);
    let incoming = next(link);
    assert_eq!(incoming["type"], "app_incoming", "{incoming}");
    assert_eq!(incoming["peer"]["host_name"], "zetty-two");
    assert!(incoming["id"].as_u64().is_some());
    unsafe { zc_app_link_close(link) };
}

#[test]
fn zc_take_incoming_gives_a_raw_descriptor() {
    let (net, s) = server();
    let link = open_link(&s);
    let mut caller = call_from_two(&net);
    let id = next(link)["id"].as_u64().unwrap();
    let mut error = null_mut();
    let fd = unsafe {
        zc_take_incoming(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            id,
            &mut error,
        )
    };
    assert!(fd >= 0, "{}", take(error));
    // SAFETY: a descriptor the call handed over.
    let mut taken = unsafe { UnixStream::from_raw_fd(fd) };
    taken.write_all(b"hi").unwrap();
    let mut got = [0u8; 2];
    caller.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hi");
    // A second take finds nothing.
    let again = unsafe {
        zc_take_incoming(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            id,
            &mut error,
        )
    };
    assert_eq!(again, -1);
    assert!(take(error).contains("no Other Macs caller"));
    unsafe { zc_app_link_close(link) };
}

/// Dialing another Mac's app: zettyd reaches the peer's Other Macs port
/// (47391) and hands this caller the raw connection, which then speaks
/// the app's protocol.
#[test]
fn zc_dial_app_reaches_the_peers_app_port() {
    use std::io::BufRead;
    let (net, s) = server();
    let peer_app =
        std::os::unix::net::UnixListener::bind(net.path().join("192.0.2.11-47391.sock")).unwrap();
    let mut error = null_mut();
    let fd = unsafe {
        zc_dial_app(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            cstr("zetty-two").as_ptr(),
            5000,
            &mut error,
        )
    };
    assert!(fd >= 0, "{}", take(error));
    let mut ours = unsafe { UnixStream::from_raw_fd(fd) };
    let (theirs, _) = peer_app.accept().unwrap();
    theirs
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut theirs = std::io::BufReader::new(theirs);
    let mut from = String::new();
    theirs.read_line(&mut from).unwrap();
    assert_eq!(from.trim(), "192.0.2.10", "the dialler is this machine");
    theirs.get_mut().write_all(b"hello").unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut got = [0u8; 5];
    ours.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hello");
}

/// A peer this server does not know is refused with why.
#[test]
fn zc_dial_app_names_an_unknown_peer() {
    let (_net, s) = server();
    let mut error = null_mut();
    let fd = unsafe {
        zc_dial_app(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("test-app").as_ptr(),
            cstr("zetty-nowhere").as_ptr(),
            2000,
            &mut error,
        )
    };
    assert_eq!(fd, -1);
    assert!(take(error).contains("zetty-nowhere"));
}
