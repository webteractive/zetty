//! `Busy`: what runs in front of each pane, read fresh for the request.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, fake_harness, server_dir};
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
    busy_for(conn, panes, false)
}

fn busy_for(conn: &mut Conn, panes: &[&str], hibernating: bool) -> Vec<(String, String)> {
    match conn
        .request(Msg::Busy {
            panes: panes.iter().map(|p| p.to_string()).collect(),
            hibernating,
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

fn wait_busy(c: &mut Conn, panes: &[&str], hibernating: bool, want: &[(String, String)]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let b = busy_for(c, panes, hibernating);
        if b == want {
            return;
        }
        assert!(Instant::now() < deadline, "{b:?}, wanted {want:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn report(c: &mut Conn, pane: &str, state: &str) {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let m = Msg::AgentReport {
        report: json!({"pane": pane, "harness": "claude", "state": state, "at": at,
                       "session": "conv-1", "cwd": "/tmp", "config": ""}),
    };
    assert!(matches!(c.request(m).unwrap(), Msg::Reported));
}

// B1: a hibernate ends an idle Claude without asking: its conversation is
// handed off, not lost. Anything else still asks.
#[test]
fn an_idle_claude_at_an_empty_box_is_not_busy_for_hibernate() {
    let dir = server_dir();
    let shell = fake_harness(dir.path(), false);
    let s = Server::start_env(dir.path(), &[("SHELL", shell.as_str())]);
    let mut c = s.conn();
    let (id, session) = pane(&mut c);
    type_into(&s, &session, "claude\r");
    let claude = vec![(id[..8].to_owned(), "claude".to_owned())];
    wait_busy(&mut c, &[&id], false, &claude);
    report(&mut c, &id, "idle");
    wait_busy(&mut c, &[&id], true, &[]);
    assert_eq!(
        busy_for(&mut c, &[&id], false),
        claude,
        "a plain gate still asks"
    );
    report(&mut c, &id, "running");
    assert_eq!(
        busy_for(&mut c, &[&id], true),
        claude,
        "a working Claude is busy"
    );
}

// B2: what could not be read is busy, a hibernate included.
#[test]
fn an_unreadable_pane_is_busy_as_unknown() {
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
    unsafe { libc::kill(holder, libc::SIGSTOP) };
    let b = busy_for(&mut c, &[&id], true);
    unsafe { libc::kill(holder, libc::SIGCONT) };
    assert_eq!(b, vec![(id[..8].to_owned(), "unknown".to_owned())]);
}

// D10: the answer follows the question, not the workspace.
#[test]
fn busy_panes_come_back_in_the_order_asked() {
    let dir = server_dir();
    let s = plain(dir.path());
    let mut c = s.conn();
    let (a, sa) = pane(&mut c);
    let (b, sb) = pane(&mut c);
    type_into(&s, &sa, "sleep 30\r");
    type_into(&s, &sb, "sleep 31\r");
    let want = vec![
        (b[..8].to_owned(), "sleep".to_owned()),
        (a[..8].to_owned(), "sleep".to_owned()),
    ];
    wait_busy(&mut c, &[&b, &a], false, &want);
}

/// Starts zettyd again on `s`'s folder, its panes' holders left running
/// (dropping the old `Server` would end them).
fn restart(mut s: Server, env: &[(&str, &str)]) -> Server {
    s.kill();
    let again = Server::start_env(&s.dir.clone(), env);
    std::mem::forget(s);
    again
}

// The board is kept and replayed when zettyd starts again, as the app
// replays its event log. Without it, every Claude that had gone quiet
// before an update or a `zetty migrate` was unknown to the restarted
// server, so `zetty hibernate` called each one busy until it ran a hook
// again (2026-12-30).
#[test]
fn a_restarted_server_still_knows_an_idle_claude() {
    let dir = server_dir();
    let shell = fake_harness(dir.path(), false);
    let env = [("SHELL", shell.as_str())];
    let s = Server::start_env(dir.path(), &env);
    let mut c = s.conn();
    let (id, session) = pane(&mut c);
    type_into(&s, &session, "claude\r");
    let claude = vec![(id[..8].to_owned(), "claude".to_owned())];
    wait_busy(&mut c, &[&id], false, &claude);
    report(&mut c, &id, "idle");
    wait_busy(&mut c, &[&id], true, &[]);
    drop(c);
    let s = restart(s, &env);
    let mut c = s.conn();
    wait_busy(&mut c, &[&id], true, &[]);
    report(&mut c, &id, "running");
    let s = restart(s, &env);
    let mut c = s.conn();
    assert_eq!(
        busy_for(&mut c, &[&id], true),
        claude,
        "a Claude kept as working is still busy"
    );
}

// After a reboot the panes are new sessions whose agents are being resumed:
// nothing kept from before is replayed onto them.
#[test]
fn a_server_started_after_a_reboot_replays_nothing() {
    let dir = server_dir();
    let shell = fake_harness(dir.path(), false);
    let s = Server::start_env(
        dir.path(),
        &[("SHELL", shell.as_str()), ("ZETTY_BOOT_ID", "boot-a")],
    );
    let mut c = s.conn();
    let (id, session) = pane(&mut c);
    type_into(&s, &session, "claude\r");
    let claude = vec![(id[..8].to_owned(), "claude".to_owned())];
    wait_busy(&mut c, &[&id], false, &claude);
    report(&mut c, &id, "idle");
    wait_busy(&mut c, &[&id], true, &[]);
    drop(c);
    let s = restart(s, &[("SHELL", shell.as_str()), ("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    match c.request(Msg::GetAgents).unwrap() {
        Msg::Agents { agents } => assert_eq!(agents, json!({}), "{agents}"),
        other => panic!("{other:?}"),
    }
}
