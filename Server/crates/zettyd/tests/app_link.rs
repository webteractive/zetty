//! The app link: a local connection attaches as the Zetty app, and the
//! window verbs any client asks for reach it as `AppCall`s.

mod common;

use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use common::{Server, server_dir};
use serde_json::json;
use zetty_proto::{ErrorCode, Frame, Msg, write_frame};
use zettyd::client::Conn;

/// A connection attached as the app.
fn app(s: &Server) -> Conn {
    let mut c = s.conn();
    match c.request(Msg::AttachApp).unwrap() {
        Msg::AppAttached => c,
        other => panic!("{other:?}"),
    }
}

/// The next call pushed to the app.
fn next_call(app: &mut Conn) -> (u64, String, serde_json::Value, String) {
    app.set_timeout(Some(Duration::from_secs(10))).unwrap();
    loop {
        match app.recv().unwrap() {
            Some(Frame::Control(Msg::AppCall {
                id,
                verb,
                args,
                origin,
            })) => return (id, verb, args, origin),
            Some(_) => {}
            None => panic!("the app's connection closed"),
        }
    }
}

fn reply(app: &mut Conn, id: u64, output: &str, error: Option<&str>) {
    app.send(&Frame::Control(Msg::AppReply {
        id,
        output: output.into(),
        error: error.map(str::to_owned),
        status: None,
    }))
    .unwrap();
}

/// Asks for `verb` on its own thread; the answer comes back on join.
fn ask(s: &Server, verb: &str) -> std::thread::JoinHandle<Msg> {
    let mut c = s.conn();
    let verb = verb.to_owned();
    std::thread::spawn(move || {
        c.request(Msg::AppRequest {
            verb,
            args: json!({"argv": ["README.md"]}),
        })
        .unwrap()
    })
}

#[test]
fn a_request_reaches_the_attached_app_and_its_answer_comes_back() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let asked = ask(&s, "view");
    let (id, verb, args, origin) = next_call(&mut a);
    assert_eq!(verb, "view");
    assert_eq!(args, json!({"argv": ["README.md"]}));
    assert_eq!(origin, "local");
    reply(&mut a, id, "shown README.md\n", None);
    match asked.join().unwrap() {
        Msg::AppDone { output, .. } => assert_eq!(output, "shown README.md\n"),
        other => panic!("{other:?}"),
    }
    // Two at once: each answer goes to its own caller.
    let one = ask(&s, "focus");
    let two = ask(&s, "tiles");
    let first = next_call(&mut a);
    let second = next_call(&mut a);
    for (id, verb, ..) in [&second, &first] {
        reply(&mut a, *id, &format!("did {verb}"), None);
    }
    let answers: Vec<String> = [one, two]
        .into_iter()
        .map(|h| match h.join().unwrap() {
            Msg::AppDone { output, .. } => output,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(answers, ["did focus", "did tiles"]);
}

#[test]
fn an_app_error_is_the_callers_error() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let asked = ask(&s, "edit");
    let (id, ..) = next_call(&mut a);
    reply(&mut a, id, "", Some("no editor is set"));
    match asked.join().unwrap() {
        Msg::Error { message, .. } => assert_eq!(message, "no editor is set"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn no_app_is_still_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    match ask(&s, "view").join().unwrap() {
        Msg::Error {
            code: ErrorCode::Unsupported,
            message,
        } => assert!(message.contains("no Zetty app is attached"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_second_app_is_refused_until_the_first_goes() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let first = app(&s);
    match s.conn().request(Msg::AttachApp).unwrap() {
        Msg::Error { message, .. } => assert!(message.contains("attached"), "{message}"),
        other => panic!("{other:?}"),
    }
    drop(first);
    let mut second = app_again(&s);
    let asked = ask(&s, "view");
    let (id, ..) = next_call(&mut second);
    reply(&mut second, id, "ok", None);
    assert!(matches!(asked.join().unwrap(), Msg::AppDone { .. }));
}

/// Attaches as the app once the one before has gone (its end is noticed a
/// moment after its connection closes).
fn app_again(s: &Server) -> Conn {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut c = s.conn();
        match c.request(Msg::AttachApp).unwrap() {
            Msg::AppAttached => return c,
            _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn an_app_going_away_fails_its_calls() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let asked = ask(&s, "focus");
    let _ = next_call(&mut a);
    let started = Instant::now();
    drop(a);
    match asked.join().unwrap() {
        Msg::Error { message, .. } => assert!(message.contains("went away"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_relay_cannot_attach_an_app() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut raw = UnixStream::connect(s.socket()).unwrap();
    write_frame(&mut raw, &Frame::Control(Msg::Relayed)).unwrap();
    let mut c = Conn::over(raw, "test", Duration::from_secs(5)).unwrap();
    match c.request(Msg::AttachApp).unwrap() {
        Msg::Error { message, .. } => {
            assert!(message.contains("only this machine's"), "{message}")
        }
        other => panic!("{other:?}"),
    }
    // A request over the relay reaches the app, and says where it came from.
    let mut a = app(&s);
    let asked = std::thread::spawn(move || {
        c.request(Msg::AppRequest {
            verb: "view".into(),
            args: json!({"argv": []}),
        })
        .unwrap()
    });
    let (id, _, _, origin) = next_call(&mut a);
    assert_eq!(origin, "relayed");
    reply(&mut a, id, "", None);
    assert!(matches!(asked.join().unwrap(), Msg::AppDone { .. }));
}

#[test]
fn a_reply_from_elsewhere_is_ignored() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let asked = ask(&s, "view");
    let (id, ..) = next_call(&mut a);
    // Another connection answers the app's call, and an unknown id.
    let mut other = s.conn();
    other
        .send(&Frame::Control(Msg::AppReply {
            id,
            output: "forged".into(),
            error: None,
            status: None,
        }))
        .unwrap();
    reply(&mut a, id + 1000, "stray", None);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!asked.is_finished(), "answered by someone else");
    reply(&mut a, id, "real", None);
    match asked.join().unwrap() {
        Msg::AppDone { output, .. } => assert_eq!(output, "real"),
        other => panic!("{other:?}"),
    }
    // The server still answers both connections.
    assert!(matches!(
        other.request(Msg::GetStatus).unwrap(),
        Msg::Status { .. }
    ));
}

#[test]
fn the_link_takes_no_other_requests() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    match a.request(Msg::GetStatus).unwrap() {
        Msg::Error { message, .. } => assert!(message.contains("link"), "{message}"),
        other => panic!("{other:?}"),
    }
    match a
        .request(Msg::Join {
            name: "p-000000000000".into(),
        })
        .unwrap()
    {
        Msg::Error { message, .. } => assert!(message.contains("link"), "{message}"),
        other => panic!("{other:?}"),
    }
    // Still the app, still answering.
    let asked = ask(&s, "view");
    let (id, ..) = next_call(&mut a);
    reply(&mut a, id, "ok", None);
    assert!(matches!(asked.join().unwrap(), Msg::AppDone { .. }));
}

/// `quit` runs before the app answers it (a refusal of busy panes must reach
/// the caller), and once it runs the app may be gone before its reply is
/// out: its connection ending while a `quit` is pending is that quit done.
#[test]
fn the_app_going_while_it_quits_is_the_quit_done() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let asked = ask(&s, "quit");
    let (_, verb, _, _) = next_call(&mut a);
    assert_eq!(verb, "quit");
    drop(a);
    match asked.join().unwrap() {
        Msg::AppDone { output, .. } => assert_eq!(output, ""),
        other => panic!("{other:?}"),
    }
}

/// A subscribed connection waiting on a window verb still gets the
/// workspace's changes, not only once the app has answered.
#[test]
fn a_caller_waiting_on_the_app_still_gets_workspace_changes() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut a = app(&s);
    let mut sub = s.conn();
    match sub.request(Msg::Subscribe).unwrap() {
        Msg::WorkspaceChanged { .. } => {}
        other => panic!("{other:?}"),
    }
    sub.send(&Frame::Control(Msg::AppRequest {
        verb: "view".into(),
        args: json!({"argv": []}),
    }))
    .unwrap();
    let (id, ..) = next_call(&mut a);
    match s
        .conn()
        .request(Msg::Edit {
            edit: json!({"type": "new_project", "name": "x", "root": "/tmp", "preserve": true}),
        })
        .unwrap()
    {
        Msg::Edited { .. } => {}
        other => panic!("{other:?}"),
    }
    sub.set_timeout(Some(Duration::from_secs(5))).unwrap();
    loop {
        match sub.recv() {
            Ok(Some(Frame::Control(Msg::WorkspaceChanged { .. }))) => break,
            Ok(Some(Frame::Control(Msg::AppDone { .. }))) => panic!("answered first"),
            Ok(Some(_)) => {}
            other => panic!("no change while waiting on the app: {other:?}"),
        }
    }
    reply(&mut a, id, "ok", None);
    loop {
        match sub.recv() {
            Ok(Some(Frame::Control(Msg::AppDone { output, .. }))) => {
                assert_eq!(output, "ok");
                break;
            }
            Ok(Some(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// A call the app leaves unanswered fails after the server's wait (60 s,
/// shortened here), and the app's late reply goes nowhere.
#[test]
fn a_call_the_app_never_answers_times_out() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_APP_CALL_MS", "500")]);
    let mut a = app(&s);
    let started = Instant::now();
    let asked = ask(&s, "view");
    let (id, ..) = next_call(&mut a);
    match asked.join().unwrap() {
        Msg::Error {
            code: ErrorCode::Internal,
            message,
        } => assert!(message.contains("did not answer within"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(10));
    // Too late: dropped, and the link still carries the next call.
    reply(&mut a, id, "late", None);
    let asked = ask(&s, "focus");
    let (id, verb, ..) = next_call(&mut a);
    assert_eq!(verb, "focus");
    reply(&mut a, id, "on time", None);
    match asked.join().unwrap() {
        Msg::AppDone { output, .. } => assert_eq!(output, "on time"),
        other => panic!("{other:?}"),
    }
}
