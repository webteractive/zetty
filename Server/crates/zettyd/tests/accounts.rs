mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Result<Value, (ErrorCode, String)> {
    match conn.request(Msg::Edit { edit: e }).unwrap() {
        Msg::Edited { applied, .. } => Ok(applied),
        Msg::Error { code, message } => Err((code, message)),
        other => panic!("{other:?}"),
    }
}

fn project(conn: &mut Conn) -> String {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    )
    .unwrap();
    a["project"].as_str().unwrap().to_owned()
}

/// A new tab, under an account or not: (pane id, session).
fn tab(conn: &mut Conn, project: &str, account: Option<&str>) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server", "account": account}),
    )
    .unwrap();
    let p = &a["created"][0];
    (
        p["id"].as_str().unwrap().to_owned(),
        p["session"].as_str().unwrap().to_owned(),
    )
}

fn add_account(conn: &mut Conn, harness: &str, name: &str, dir: &str) -> Result<String, ErrorCode> {
    let msg = Msg::AddAccount {
        harness: harness.into(),
        name: name.into(),
        config_dir: dir.into(),
    };
    match conn.request(msg).unwrap() {
        Msg::Accounts { accounts } => Ok(accounts
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()),
        Msg::Error { code, .. } => Err(code),
        other => panic!("{other:?}"),
    }
}

fn accounts(conn: &mut Conn) -> Value {
    match conn.request(Msg::GetAccounts).unwrap() {
        Msg::Accounts { accounts } => accounts,
        other => panic!("{other:?}"),
    }
}

fn screen_shows(s: &Server, session: &str, typed: &str, expect: &str) {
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
    h.send(&Frame::Input(typed.as_bytes().to_vec())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut c = s.conn();
    loop {
        let to = Msg::To {
            name: session.into(),
            msg: Box::new(Msg::Capture { vt: false }),
        };
        if let Msg::Captured { text } = c.request(to).unwrap()
            && text.contains(expect)
        {
            return;
        }
        assert!(Instant::now() < deadline, "never saw {expect:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_panes_account_sets_its_config_dir() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let work = dir.path().join("claude-work");
    let id = add_account(&mut c, "claude", "work", work.to_str().unwrap()).unwrap();
    let p = project(&mut c);
    let (_, session) = tab(&mut c, &p, Some(&id));
    screen_shows(
        &s,
        &session,
        "echo \"cfg=$CLAUDE_CONFIG_DIR.\"\r",
        &format!("cfg={}.", work.display()),
    );

    // Set on a pane later, it takes effect at the pane's next start.
    let (pane, session) = tab(&mut c, &p, None);
    edit(
        &mut c,
        json!({"type": "set_account", "pane": pane, "account": id}),
    )
    .unwrap();
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": p, "hibernated": true}),
    )
    .unwrap();
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": p, "hibernated": false}),
    )
    .unwrap();
    screen_shows(
        &s,
        &session,
        "echo \"cfg=$CLAUDE_CONFIG_DIR.\"\r",
        &format!("cfg={}.", work.display()),
    );
}

#[test]
fn accounts_survive_a_restart() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    add_account(&mut s.conn(), "codex", "personal", "/tmp/codex-personal").unwrap();
    s.kill();
    let s = Server::start(dir.path());
    let all = accounts(&mut s.conn());
    assert_eq!(all[0]["name"], "personal");
    assert_eq!(all[0]["harness"], "codex");
    assert_eq!(all[0]["config_dir"], "/tmp/codex-personal");
}

#[test]
fn the_accounts_backup_survives_the_save_after_a_fallback() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    add_account(&mut s.conn(), "codex", "one", "/tmp/codex-one").unwrap();
    add_account(&mut s.conn(), "codex", "two", "/tmp/codex-two").unwrap();
    s.kill();
    let file = dir.path().join("state").join("accounts.json");
    std::fs::write(&file, b"[ torn").unwrap();
    let s = Server::start(dir.path());
    assert_eq!(accounts(&mut s.conn())[0]["name"], "one");
    add_account(&mut s.conn(), "codex", "three", "/tmp/codex-three").unwrap();
    let bak = std::fs::read(dir.path().join("state").join("accounts.json.bak")).unwrap();
    let bak: Value = serde_json::from_slice(&bak)
        .unwrap_or_else(|e| panic!("the backup is {:?}: {e}", String::from_utf8_lossy(&bak)));
    assert_eq!(bak[0]["name"], "one");
}

#[test]
fn an_account_in_use_cannot_be_removed() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let id = add_account(&mut c, "claude", "work", "/tmp/cw").unwrap();
    let p = project(&mut c);
    let (pane, _) = tab(&mut c, &p, Some(&id));
    match c.request(Msg::RemoveAccount { id: id.clone() }).unwrap() {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Exists),
        other => panic!("removed while in use: {other:?}"),
    }
    edit(&mut c, json!({"type": "close_pane", "pane": pane})).unwrap();
    match c.request(Msg::RemoveAccount { id }).unwrap() {
        Msg::Accounts { accounts } => assert_eq!(accounts, json!([])),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_unknown_account_is_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(&mut c);
    let (pane, _) = tab(&mut c, &p, None);
    let e = edit(
        &mut c,
        json!({"type": "set_account", "pane": pane, "account": "nope"}),
    );
    assert_eq!(e.unwrap_err().0, ErrorCode::NotFound);
    let e = edit(
        &mut c,
        json!({"type": "new_tab", "project": p, "cwd": "/tmp", "owner": "server", "account": "nope"}),
    );
    assert_eq!(e.unwrap_err().0, ErrorCode::NotFound);
}

#[test]
fn bad_accounts_are_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    assert_eq!(
        add_account(&mut c, "claude", "rel", "relative/dir"),
        Err(ErrorCode::Unsupported)
    );
    assert_eq!(
        add_account(&mut c, "aider", "x", "/tmp/x"),
        Err(ErrorCode::Unsupported)
    );
    assert_eq!(
        add_account(&mut c, "claude", "", "/tmp/x"),
        Err(ErrorCode::Unsupported)
    );
    assert_eq!(
        add_account(&mut c, "claude", "nl", "/tmp/a\nb"),
        Err(ErrorCode::Unsupported)
    );
    add_account(&mut c, "claude", "one", "/tmp/same").unwrap();
    assert_eq!(
        add_account(&mut c, "claude", "two", "/tmp/same"),
        Err(ErrorCode::Exists)
    );
}

#[test]
fn a_pane_without_an_account_does_not_inherit_the_servers_login() {
    // A zettyd started from an account's pane carries that login's folder;
    // a pane with no account must run under the default login, not that one.
    let dir = server_dir();
    let s = Server::start_env(
        dir.path(),
        &[
            ("CLAUDE_CONFIG_DIR", "/tmp/servers-claude"),
            ("CODEX_HOME", "/tmp/servers-codex"),
        ],
    );
    let mut c = s.conn();
    let p = project(&mut c);
    let (_, session) = tab(&mut c, &p, None);
    screen_shows(
        &s,
        &session,
        "echo \"cfg=${CLAUDE_CONFIG_DIR-unset}/${CODEX_HOME-unset}.\"\r",
        "cfg=unset/unset.",
    );
}
