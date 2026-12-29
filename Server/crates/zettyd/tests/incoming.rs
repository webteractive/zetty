//! Other Macs' port (47391) on the server's device: each admitted caller is
//! handed to the attached Zetty app, which takes it over a local
//! connection; with no app, or a caller not admitted, the caller is told why
//! in Other Macs' own framing (a length, then JSON).

mod common;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg, write_frame};
use zettyd::client::Conn;

const ME: &str = "192.0.2.10";
const APP_PORT: u16 = 47391;
const T: Duration = Duration::from_secs(10);

fn node(id: &str, host: &str, user: i64) -> Value {
    json!({"stable_id": id, "host_name": host, "dns_name": format!("{host}.tailnet.example"),
           "os": "macOS", "user_id": user, "tags": [], "addresses": [], "online": true})
}

fn server(extra: &[(&str, &str)]) -> (tempfile::TempDir, Server, PathBuf) {
    let dir = server_dir();
    let net = common::private_dirs(dir.path(), "net");
    let whois = json!({
        ME: node("n-1", "zetty-one", 7),
        "192.0.2.11": node("n-2", "zetty-two", 7),
        "192.0.2.17": node("n-66", "zetty-theirs", 8),
    });
    std::fs::write(net.join("whois.json"), whois.to_string()).unwrap();
    let net_str = net.display().to_string();
    let mut env = vec![
        ("ZETTY_TEST_TAILNET", net_str.as_str()),
        ("ZETTY_TEST_TAILNET_ME", ME),
    ];
    env.extend_from_slice(extra);
    let s = Server::start_env(&dir.path().join("srv"), &env);
    (dir, s, net)
}

/// Connects to Other Macs' port as `from`, as the stand-in tailnet does.
fn call_as(net: &Path, from: &str) -> UnixStream {
    let path = net.join(format!("{ME}-{APP_PORT}.sock"));
    let deadline = std::time::Instant::now() + T;
    let mut s = loop {
        match UnixStream::connect(&path) {
            Ok(s) => break s,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("no app-port listener at {}: {e}", path.display()),
        }
    };
    s.set_read_timeout(Some(T)).unwrap();
    writeln!(s, "{from}").unwrap();
    s
}

/// One Other Macs frame: a 4-byte big-endian length, then JSON.
fn other_macs_frame(s: &mut UnixStream) -> Value {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).expect("a frame's length");
    let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
    s.read_exact(&mut body).expect("a frame's body");
    serde_json::from_slice(&body).expect("JSON")
}

/// Whether the far end has closed. Linux reports a close that left some of
/// what this end wrote unread as a reset, where macOS reads to the end.
fn closed(s: &mut UnixStream) -> bool {
    let mut rest = Vec::new();
    match s.read_to_end(&mut rest) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
    }
}

fn app(s: &Server) -> Conn {
    let mut c = s.conn();
    match c.request(Msg::AttachApp).unwrap() {
        Msg::AppAttached => c,
        other => panic!("{other:?}"),
    }
}

/// The next caller pushed to the app: its id and frame.
fn next_incoming(app: &mut Conn) -> (u64, String, Value) {
    app.set_timeout(Some(T)).unwrap();
    loop {
        match app.recv().unwrap() {
            Some(Frame::Control(Msg::AppIncoming { id, address, peer })) => {
                return (id, address, peer);
            }
            Some(_) => {}
            None => panic!("the app's connection closed"),
        }
    }
}

/// A local connection that took caller `id`, as raw bytes from then on.
fn take(s: &Server, id: u64) -> UnixStream {
    let mut c = s.conn();
    match c.request(Msg::TakeIncoming { id }).unwrap() {
        Msg::Taken => {}
        other => panic!("not taken: {other:?}"),
    }
    let stream = c.into_stream();
    stream.set_read_timeout(Some(T)).unwrap();
    stream
}

#[test]
fn an_app_port_caller_reaches_the_attached_app() {
    let (_d, s, net) = server(&[]);
    let mut app = app(&s);
    let mut caller = call_as(&net, "192.0.2.11");
    let (id, address, peer) = next_incoming(&mut app);
    assert!(address.starts_with("192.0.2.11"), "{address}");
    assert_eq!(peer["host_name"], "zetty-two");
    let mut taken = take(&s, id);
    taken.write_all(b"hello from the app").unwrap();
    let mut got = [0u8; 18];
    caller.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hello from the app");
    caller.write_all(b"and back").unwrap();
    let mut back = [0u8; 8];
    taken.read_exact(&mut back).unwrap();
    assert_eq!(&back, b"and back");
}

#[test]
fn with_no_app_the_caller_is_refused_at_once() {
    let (_d, _s, net) = server(&[]);
    let mut caller = call_as(&net, "192.0.2.11");
    caller
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let frame = other_macs_frame(&mut caller);
    assert_eq!(
        frame,
        json!({"type": "refused", "reason": "Zetty isn't open on zetty-one"})
    );
    assert!(closed(&mut caller));
}

#[test]
fn an_unadmitted_caller_is_refused_before_the_app_hears_of_it() {
    let (_d, s, net) = server(&[]);
    let mut app = app(&s);
    let mut caller = call_as(&net, "192.0.2.17");
    let frame = other_macs_frame(&mut caller);
    assert_eq!(frame["type"], "refused");
    assert!(
        frame["reason"].as_str().unwrap().contains("zetty-theirs"),
        "{frame}"
    );
    app.set_timeout(Some(Duration::from_millis(500))).unwrap();
    assert!(
        !matches!(
            app.recv(),
            Ok(Some(Frame::Control(Msg::AppIncoming { .. })))
        ),
        "the app heard of a refused caller"
    );
}

#[test]
fn waiting_callers_are_refused_when_the_app_leaves() {
    let (_d, s, net) = server(&[]);
    let mut app = app(&s);
    let mut caller = call_as(&net, "192.0.2.11");
    let _ = next_incoming(&mut app);
    drop(app);
    caller
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let frame = other_macs_frame(&mut caller);
    assert_eq!(frame["type"], "refused");
    assert!(closed(&mut caller));
}

#[test]
fn an_untaken_caller_is_dropped_after_the_window() {
    let (_d, s, net) = server(&[("ZETTY_TEST_TAKE_SECS", "1")]);
    let mut app = app(&s);
    let mut caller = call_as(&net, "192.0.2.11");
    let (id, _, _) = next_incoming(&mut app);
    caller
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let frame = other_macs_frame(&mut caller);
    assert_eq!(frame["type"], "refused");
    assert!(closed(&mut caller));
    // Too late to take it now.
    let mut c = s.conn();
    assert!(matches!(
        c.request(Msg::TakeIncoming { id }).unwrap(),
        Msg::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
}

/// A server-protocol client on the app port is refused and closed, in
/// Other Macs framing: an old `zetty-rs` reads that as an unknown frame
/// kind, never a served session. (It only gets here when pointed at the
/// new device by hand: it looks for `-server` names.)
#[test]
fn a_server_hello_on_the_app_port_is_refused_and_closed() {
    let (_d, _s, net) = server(&[]);
    let mut caller = call_as(&net, "192.0.2.11");
    let mut hello = Vec::new();
    write_frame(
        &mut hello,
        &Frame::Control(Msg::Hello {
            client: "old zetty-rs".into(),
            min: 1,
            max: 1,
        }),
    )
    .unwrap();
    caller.write_all(&hello).unwrap();
    let frame = other_macs_frame(&mut caller);
    assert_eq!(frame["type"], "refused");
    assert!(closed(&mut caller));
}

#[test]
fn take_incoming_is_local_only() {
    let (_d, _s, net) = server(&[]);
    // A tailnet peer of the server protocol asks to take a caller.
    let path = net.join(format!("{ME}-47392.sock"));
    let deadline = std::time::Instant::now() + T;
    let stream = loop {
        match UnixStream::connect(&path) {
            Ok(s) => break s,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("{e}"),
        }
    };
    let mut stream = stream;
    writeln!(stream, "192.0.2.11").unwrap();
    let mut c = Conn::over(stream, "peer", T).unwrap();
    assert!(matches!(
        c.request(Msg::TakeIncoming { id: 1 }).unwrap(),
        Msg::Error {
            code: ErrorCode::Refused,
            ..
        }
    ));
}

/// With `zetty-serve` off, an Other Macs caller hears this Mac isn't
/// sharing, and the app is never told of it.
#[test]
fn a_caller_is_refused_while_sharing_is_off() {
    let (_d, s, net) = server(&[]);
    let _app = app(&s);
    match s
        .conn()
        .request(Msg::SetServing {
            server: true,
            app: false,
        })
        .unwrap()
    {
        Msg::Serving { .. } => {}
        other => panic!("{other:?}"),
    }
    let mut caller = call_as(&net, "192.0.2.11");
    let frame = other_macs_frame(&mut caller);
    assert_eq!(frame["type"], "refused", "{frame}");
    assert!(
        frame["reason"]
            .as_str()
            .unwrap()
            .contains("isn't sharing its projects"),
        "{frame}"
    );
}
