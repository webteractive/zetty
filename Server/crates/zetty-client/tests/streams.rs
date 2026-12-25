//! Workspace pushes and pane sessions through the C ABI.

mod common;

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::*;
use zetty_client::*;

/// Every event a stream delivered, in order.
#[derive(Default)]
struct Seen {
    events: Mutex<Vec<(u8, Vec<u8>)>>,
    more: Condvar,
    /// Slows each callback down, to catch a close racing one.
    delay: Mutex<Duration>,
    /// When set, the first output closes this stream from the callback.
    close_on_output: AtomicPtr<ZcStream>,
    /// Set once that close returned inside the callback.
    closed_inside: AtomicBool,
}

unsafe extern "C" fn on_event(ctx: *mut c_void, kind: u8, bytes: *const u8, len: usize) {
    let seen = unsafe { &*(ctx as *const Seen) };
    let data = if len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
    };
    std::thread::sleep(*seen.delay.lock().unwrap());
    seen.events.lock().unwrap().push((kind, data));
    seen.more.notify_all();
    if kind == 1 {
        let s = seen.close_on_output.swap(null_mut(), Ordering::SeqCst);
        if !s.is_null() {
            unsafe { zc_stream_close(s) };
            seen.closed_inside.store(true, Ordering::SeqCst);
        }
    }
}

impl Seen {
    fn ctx(self: &Arc<Self>) -> *mut c_void {
        Arc::as_ptr(self) as *mut c_void
    }

    fn count(&self) -> usize {
        self.events.lock().unwrap().len()
    }

    /// Waits until `f` holds over the events.
    fn until(&self, what: &str, f: impl Fn(&[(u8, Vec<u8>)]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = self.events.lock().unwrap();
        while !f(&events) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {what}: {}",
                self.dump(&events)
            );
            events = self.more.wait_timeout(events, left).unwrap().0;
        }
    }

    fn output(events: &[(u8, Vec<u8>)]) -> String {
        events
            .iter()
            .filter(|(k, _)| *k == 1)
            .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
            .collect()
    }

    fn dump(&self, events: &[(u8, Vec<u8>)]) -> String {
        events
            .iter()
            .map(|(k, b)| format!("{k}:{}", String::from_utf8_lossy(b)))
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

fn control(events: &[(u8, Vec<u8>)], ty: &str) -> bool {
    events.iter().any(|(k, b)| {
        *k == 0 && serde_json::from_slice::<serde_json::Value>(b).is_ok_and(|v| v["type"] == ty)
    })
}

fn ends(events: &[(u8, Vec<u8>)]) -> usize {
    events.iter().filter(|(k, _)| *k == 2).count()
}

fn session(s: &Server, name: &str, command: &[&str]) {
    let c = connect(&s.socket()).unwrap();
    let msg = serde_json::json!({
        "type": "create", "name": name, "cwd": "/tmp", "command": command,
        "env": [["PS1", "$ "]], "cols": 80, "rows": 24,
    });
    let reply = request(c, &msg.to_string()).unwrap();
    assert_eq!(reply["type"], "created", "{reply}");
    unsafe { zc_close(c) };
}

fn attach(s: &Server, name: &str, seen: &Arc<Seen>) -> Result<*mut ZcStream, String> {
    attach_at(s, name, seen, (80, 24), true)
}

fn attach_at(
    s: &Server,
    name: &str,
    seen: &Arc<Seen>,
    (cols, rows): (u16, u16),
    shown: bool,
) -> Result<*mut ZcStream, String> {
    let mut err = null_mut();
    let path = cstr(&s.socket().display().to_string());
    let st = unsafe {
        zc_attach(
            path.as_ptr(),
            cstr("test").as_ptr(),
            cstr(name).as_ptr(),
            cols,
            rows,
            shown,
            Some(on_event),
            seen.ctx(),
            &mut err,
        )
    };
    if st.is_null() { Err(take(err)) } else { Ok(st) }
}

fn subscribe(s: &Server, seen: &Arc<Seen>) -> *mut ZcStream {
    let mut err = null_mut();
    let path = cstr(&s.socket().display().to_string());
    let st = unsafe {
        zc_subscribe(
            path.as_ptr(),
            cstr("test").as_ptr(),
            Some(on_event),
            seen.ctx(),
            &mut err,
        )
    };
    assert!(!st.is_null(), "{}", take(err));
    st
}

fn type_in(st: *mut ZcStream, text: &str) {
    assert!(unsafe { zc_stream_input(st, text.as_ptr(), text.len()) });
}

#[test]
fn subscribe_pushes_changes() {
    let s = Server::start();
    let seen = Arc::new(Seen::default());
    let st = subscribe(&s, &seen);
    seen.until("the current workspace", |e| control(e, "workspace_changed"));
    let c = connect(&s.socket()).unwrap();
    request(
        c,
        r#"{"type":"edit","edit":{"type":"new_project","name":"pushed","root":"/tmp","preserve":true}}"#,
    )
    .unwrap();
    seen.until("the new project", |e| {
        e.iter()
            .any(|(k, b)| *k == 0 && String::from_utf8_lossy(b).contains("pushed"))
    });
    unsafe {
        zc_stream_close(st);
        zc_close(c);
    }
}

#[test]
fn a_subscription_refuses_input_and_resizes() {
    let s = Server::start();
    let seen = Arc::new(Seen::default());
    let st = subscribe(&s, &seen);
    seen.until("the current workspace", |e| control(e, "workspace_changed"));
    // Nothing on a subscription takes input: nothing is sent to the server.
    assert!(!unsafe { zc_stream_input(st, b"x".as_ptr(), 1) });
    assert!(!unsafe { zc_stream_resize(st, 100, 30) });
    // The subscription goes on.
    let c = connect(&s.socket()).unwrap();
    request(
        c,
        r#"{"type":"edit","edit":{"type":"new_project","name":"still","root":"/tmp","preserve":true}}"#,
    )
    .unwrap();
    seen.until("the new project", |e| {
        e.iter()
            .any(|(k, b)| *k == 0 && String::from_utf8_lossy(b).contains("still"))
    });
    assert_eq!(ends(&seen.events.lock().unwrap()), 0);
    unsafe {
        zc_stream_close(st);
        zc_close(c);
    }
}

#[test]
fn attach_streams_output_and_takes_input() {
    let s = Server::start();
    session(&s, "t-io", &["/bin/sh"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-io", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    type_in(st, "echo hel''lo-there\r");
    seen.until("the echo", |e| Seen::output(e).contains("hello-there"));
    unsafe { zc_stream_close(st) };
}

#[test]
fn resize_reaches_the_session() {
    let s = Server::start();
    session(&s, "t-size", &["/bin/sh"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-size", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    assert!(unsafe { zc_stream_resize(st, 132, 50) });
    std::thread::sleep(Duration::from_millis(200));
    type_in(st, "stty size\r");
    seen.until("the new size", |e| Seen::output(e).contains("50 132"));
    unsafe { zc_stream_close(st) };
}

#[test]
fn a_hidden_view_sizes_the_session_once_it_is_shown() {
    let s = Server::start();
    session(&s, "t-shown", &["/bin/sh"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-shown", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    let other = Arc::new(Seen::default());
    let hidden = attach_at(&s, "t-shown", &other, (60, 20), false).unwrap();
    other.until("attached, sharing the size", |e| {
        e.iter().any(|(k, b)| {
            *k == 0
                && serde_json::from_slice::<serde_json::Value>(b)
                    .is_ok_and(|v| v["type"] == "attached" && v["shared"] == true)
        })
    });
    type_in(st, "stty size\r");
    seen.until("its own size", |e| Seen::output(e).contains("24 80"));
    assert!(unsafe { zc_stream_visibility(hidden, true) });
    // The resize lands a moment after: ask until it shows, as a busy
    // machine may answer the first `stty` before it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !Seen::output(&seen.events.lock().unwrap()).contains("20 60") {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the smaller size"
        );
        type_in(st, "stty size\r");
        std::thread::sleep(Duration::from_millis(300));
    }
    unsafe { zc_stream_close(hidden) };
    unsafe { zc_stream_close(st) };
}

#[test]
fn a_session_that_ends_says_so_once() {
    let s = Server::start();
    session(&s, "t-end", &["/bin/sh"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-end", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    type_in(st, "exit 3\r");
    seen.until("the end", |e| ends(e) == 1);
    std::thread::sleep(Duration::from_millis(300));
    let events = seen.events.lock().unwrap().clone();
    assert!(control(&events, "exited"), "{}", seen.dump(&events));
    assert_eq!(ends(&events), 1);
    assert_eq!(events.last().unwrap().0, 2, "the end is the last event");
    // Input after the end fails cleanly.
    assert!(!unsafe { zc_stream_input(st, b"x".as_ptr(), 1) });
    unsafe { zc_stream_close(st) };
}

#[test]
fn close_from_another_thread_stops_callbacks() {
    let s = Server::start();
    session(&s, "t-flood", &["/bin/sh", "-c", "yes flood"]);
    let seen = Arc::new(Seen::default());
    *seen.delay.lock().unwrap() = Duration::from_millis(20);
    let st = attach(&s, "t-flood", &seen).unwrap();
    seen.until("output", |e| e.iter().filter(|(k, _)| *k == 1).count() > 3);
    unsafe { zc_stream_close(st) };
    let after = seen.count();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(seen.count(), after, "a callback ran after close returned");
    assert_eq!(
        ends(&seen.events.lock().unwrap()),
        0,
        "a close is not an end"
    );
}

#[test]
fn close_inside_the_callback_returns() {
    let s = Server::start();
    session(&s, "t-self", &["/bin/sh", "-c", "yes self"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-self", &seen).unwrap();
    seen.close_on_output.store(st, Ordering::SeqCst);
    seen.until("output", |e| e.iter().any(|(k, _)| *k == 1));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen.closed_inside.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < deadline,
            "close inside the callback never returned"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    let n = seen.count();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(seen.count(), n, "callbacks went on after closing from one");
}

#[test]
fn streams_from_two_servers_stay_apart() {
    let (a, b) = (Server::start(), Server::start());
    session(&a, "t-two", &["/bin/sh"]);
    session(&b, "t-two", &["/bin/sh"]);
    let (seen_a, seen_b) = (Arc::new(Seen::default()), Arc::new(Seen::default()));
    let st_a = attach(&a, "t-two", &seen_a).unwrap();
    let st_b = attach(&b, "t-two", &seen_b).unwrap();
    seen_a.until("attached", |e| control(e, "attached"));
    seen_b.until("attached", |e| control(e, "attached"));
    type_in(st_a, "echo from-''a\r");
    type_in(st_b, "echo from-''b\r");
    seen_a.until("a's echo", |e| Seen::output(e).contains("from-a"));
    seen_b.until("b's echo", |e| Seen::output(e).contains("from-b"));
    // Closing one leaves the other going.
    unsafe { zc_stream_close(st_a) };
    type_in(st_b, "echo still-''b\r");
    seen_b.until("b after a closed", |e| Seen::output(e).contains("still-b"));
    assert!(!Seen::output(&seen_a.events.lock().unwrap()).contains("from-b"));
    assert!(!Seen::output(&seen_b.events.lock().unwrap()).contains("from-a"));
    unsafe { zc_stream_close(st_b) };
}

#[test]
fn the_server_going_away_ends_a_subscription() {
    let mut s = Server::start();
    let seen = Arc::new(Seen::default());
    let st = subscribe(&s, &seen);
    seen.until("the current workspace", |e| control(e, "workspace_changed"));
    s.child.kill().unwrap();
    seen.until("the end", |e| ends(e) == 1);
    let events = seen.events.lock().unwrap().clone();
    assert!(!events.last().unwrap().1.is_empty(), "the end says why");
    unsafe { zc_stream_close(st) };
}

#[test]
fn a_big_burst_arrives_whole() {
    let s = Server::start();
    session(&s, "t-big", &["/bin/sh"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-big", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    type_in(st, "seq 1 100000; echo do''ne\r");
    seen.until("the burst", |e| Seen::output(e).contains("done"));
    let out = Seen::output(&seen.events.lock().unwrap()).replace('\r', "");
    let numbers: Vec<u32> = out.lines().filter_map(|l| l.parse().ok()).collect();
    assert_eq!(numbers.len(), 100_000);
    assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1), "out of order");
    unsafe { zc_stream_close(st) };
}

#[test]
fn attaching_a_missing_session_is_an_error() {
    let s = Server::start();
    let seen = Arc::new(Seen::default());
    let e = attach(&s, "no-such", &seen).unwrap_err();
    assert!(e.contains("no-such"), "{e}");
    assert_eq!(seen.count(), 0);
}

#[test]
fn null_streams_are_refused() {
    unsafe {
        assert!(!zc_stream_input(null_mut(), b"x".as_ptr(), 1));
        assert!(!zc_stream_resize(null_mut(), 1, 1));
        zc_stream_close(null_mut());
        let mut err = null_mut();
        let st = zc_subscribe(
            std::ptr::null(),
            cstr("t").as_ptr(),
            Some(on_event),
            null_mut(),
            &mut err,
        );
        assert!(st.is_null());
        assert!(take(err).contains("socket"));
        let st = zc_subscribe(
            cstr("/nope").as_ptr(),
            cstr("t").as_ptr(),
            None,
            null_mut(),
            &mut err,
        );
        assert!(st.is_null());
        assert!(take(err).contains("callback"));
    }
}

fn send(s: &Server, name: &str, text: &str, timeout_ms: u32) -> Result<(), String> {
    let mut err = null_mut();
    let (path, client, name) = (
        cstr(&s.socket().display().to_string()),
        cstr("t"),
        cstr(name),
    );
    let ok = unsafe {
        zc_send(
            path.as_ptr(),
            client.as_ptr(),
            name.as_ptr(),
            text.as_ptr(),
            text.len(),
            timeout_ms,
            &mut err,
        )
    };
    if ok { Ok(()) } else { Err(take(err)) }
}

fn capture(s: &Server, name: &str) -> String {
    let c = connect(&s.socket()).unwrap();
    let msg =
        serde_json::json!({"type": "to", "name": name, "msg": {"type": "capture", "vt": false}});
    let reply = request(c, &msg.to_string()).unwrap();
    unsafe { zc_close(c) };
    reply["text"].as_str().unwrap_or_default().to_owned()
}

/// Typing without attaching: the text arrives and the session keeps its size.
#[test]
fn send_types_without_resizing() {
    let s = Server::start();
    session(&s, "t-send", &["/bin/sh"]);
    send(&s, "t-send", "printf 'sent-%d\\n' $((6*7)); stty size\r", 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut screen = String::new();
    while Instant::now() < deadline {
        screen = capture(&s, "t-send");
        if screen.contains("sent-42") && screen.contains("24 80") {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("no sent-42 at 24 80 in {screen:?}");
}

/// Typing goes straight to the session's holder, so it keeps working while
/// zettyd itself is down (a restart), and a name never leaves `holders/`.
#[test]
fn send_reaches_a_session_while_the_server_is_down() {
    let mut s = Server::start();
    session(&s, "t-down", &["/bin/sh"]);
    s.child.kill().unwrap();
    s.child.wait().unwrap();
    let file = s.dir.path().join("down.txt");
    send(
        &s,
        "t-down",
        &format!("echo typed > '{}'\r", file.display()),
        0,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !std::fs::read_to_string(&file).is_ok_and(|t| t.contains("typed")) {
        assert!(Instant::now() < deadline, "the text never arrived");
        std::thread::sleep(Duration::from_millis(50));
    }
    let why = send(&s, "../t-down", "x", 0).unwrap_err();
    assert!(why.contains("not a session name"), "{why}");
}

/// Ending a session needs no zettyd either: a pane closed while the server
/// is off or restarting still ends its program.
#[test]
fn kill_reaches_a_holder_while_the_server_is_down() {
    let mut s = Server::start();
    session(&s, "t-kill", &["/bin/sh"]);
    let sock = s.dir.path().join("holders/t-kill.sock");
    assert!(sock.exists());
    s.child.kill().unwrap();
    s.child.wait().unwrap();
    let mut err = null_mut();
    let (path, client, name) = (
        cstr(&s.socket().display().to_string()),
        cstr("t"),
        cstr("t-kill"),
    );
    let ok = unsafe { zc_kill(path.as_ptr(), client.as_ptr(), name.as_ptr(), 0, &mut err) };
    assert!(ok, "{}", take(err));
    let deadline = Instant::now() + Duration::from_secs(5);
    while sock.exists() {
        assert!(Instant::now() < deadline, "the holder outlived its kill");
        std::thread::sleep(Duration::from_millis(50));
    }
    let gone = cstr("t-nobody");
    assert!(!unsafe { zc_kill(path.as_ptr(), client.as_ptr(), gone.as_ptr(), 0, &mut err) });
    assert!(take(err).contains("no such session"));
}

#[test]
fn send_to_a_missing_session_is_an_error() {
    let s = Server::start();
    let why = send(&s, "t-nobody", "x", 0).unwrap_err();
    assert!(why.contains("t-nobody"), "{why}");
}

#[test]
fn an_input_cut_short_ends_the_stream() {
    // The program never reads (a raw terminal holds what it is sent
    // rather than drop it): past the holder's queue and the socket's
    // buffers a write times out partway through a frame, and anything
    // sent after it would start inside that frame.
    let s = Server::start();
    session(&s, "t-cut", &["/bin/sh", "-c", "stty raw -echo; sleep 120"]);
    let seen = Arc::new(Seen::default());
    let st = attach(&s, "t-cut", &seen).unwrap();
    seen.until("attached", |e| control(e, "attached"));
    let chunk = vec![b'x'; 1 << 20];
    let refused = (0..64).any(|_| !unsafe { zc_stream_input(st, chunk.as_ptr(), chunk.len()) });
    assert!(refused, "64 MiB went in without a write failing");
    // The stream ends, so the pane reattaches, and takes nothing more.
    seen.until("the end", |e| ends(e) == 1);
    assert!(!unsafe { zc_stream_resize(st, 100, 30) });
    assert!(!unsafe { zc_stream_input(st, b"a".as_ptr(), 1) });
    unsafe { zc_stream_close(st) };
}
