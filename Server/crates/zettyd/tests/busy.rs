//! `Busy`: what runs in front of each pane, read fresh for the request.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

/// A project with one tab: (pane id, session name).
fn pane(conn: &mut Conn) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let p = &a["created"][0];
    (
        p["id"].as_str().unwrap().to_owned(),
        p["session"].as_str().unwrap().to_owned(),
    )
}

fn busy(conn: &mut Conn, panes: &[&str]) -> Vec<(String, String)> {
    match conn
        .request(Msg::Busy {
            panes: panes.iter().map(|p| p.to_string()).collect(),
        })
        .unwrap()
    {
        Msg::BusyPanes { busy } => busy
            .iter()
            .map(|b| {
                (
                    b["pane"].as_str().unwrap().to_owned(),
                    b["command"].as_str().unwrap().to_owned(),
                )
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn type_into(s: &Server, session: &str, text: &str) {
    let socket = match s
        .conn()
        .request(Msg::Resolve {
            name: session.into(),
        })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
}

fn plain(dir: &Path) -> Server {
    Server::start_env(dir, &[("SHELL", "/bin/sh")])
}

#[test]
fn a_program_in_front_is_busy_and_a_shell_is_not() {
    let dir = server_dir();
    let s = plain(dir.path());
    let mut c = s.conn();
    let (id, session) = pane(&mut c);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !busy(&mut c, &[&id]).is_empty() {
        assert!(Instant::now() < deadline, "a bare shell reads as busy");
        std::thread::sleep(Duration::from_millis(100));
    }
    type_into(&s, &session, "sleep 30\r");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let b = busy(&mut c, &[&id]);
        if b == vec![(id[..8].to_owned(), "sleep".to_owned())] {
            break;
        }
        assert!(Instant::now() < deadline, "{b:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn an_unknown_front_counts_as_busy() {
    let dir = server_dir();
    let s = plain(dir.path());
    let mut c = s.conn();
    let (id, session) = pane(&mut c);
    let holder = match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => {
            sessions
                .into_iter()
                .find(|i| i.name == session)
                .unwrap()
                .holder_pid
        }
        other => panic!("{other:?}"),
    };
    // A holder that cannot answer cannot say the pane is idle.
    unsafe { libc::kill(holder, libc::SIGSTOP) };
    let b = busy(&mut c, &[&id]);
    unsafe { libc::kill(holder, libc::SIGCONT) };
    assert_eq!(b, vec![(id[..8].to_owned(), "unknown".to_owned())]);
}

#[test]
fn a_hibernated_or_unknown_pane_is_not_busy() {
    let dir = server_dir();
    let s = plain(dir.path());
    let mut c = s.conn();
    let (id, _) = pane(&mut c);
    let project = match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            workspace["projects"][0]["id"].as_str().unwrap().to_owned()
        }
        other => panic!("{other:?}"),
    };
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    assert!(busy(&mut c, &[&id, "0123456789abcdef0123456789abcdef"]).is_empty());
}
