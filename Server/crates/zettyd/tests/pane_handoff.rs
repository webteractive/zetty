//! The pane handoff on a server pane: the agent writes a brief, quits, and
//! a fresh session starts on it, with no app attached.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{Server, private_dirs, server_dir};
use serde_json::{Value, json};
use zetty_proto::{AgentJobKind, ErrorCode, Frame, JobPhase, Msg};
use zettyd::client::Conn;

const FAKE_CLAUDE: &str = include_str!("fixtures/fake-claude.pl");

struct World {
    s: Server,
    c: Conn,
    root: PathBuf,
    env: Vec<(String, String)>,
    _dir: tempfile::TempDir,
    home: PathBuf,
    pane: String,
    session: String,
}

fn edit(c: &mut Conn, e: Value) -> Value {
    match c.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn type_into(c: &mut Conn, session: &str, text: &str) {
    let socket = match c
        .request(Msg::Resolve {
            name: session.into(),
        })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(std::path::Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
}

fn screen(c: &mut Conn, session: &str) -> String {
    let to = Msg::To {
        name: session.into(),
        msg: Box::new(Msg::Capture { vt: false }),
    };
    match c.request(to).unwrap() {
        Msg::Captured { text } => text,
        other => panic!("{other:?}"),
    }
}

/// A server pane running the fake Claude in `mode`, its conversation
/// reported.
fn world(mode: &str) -> World {
    world_with(mode, false)
}

/// `world`, and with `app_home` the app's home apart from `HOME`
/// (`ZETTY_APP_HOME`, a test copy's), at `<root>/apphome`.
fn world_with(mode: &str, app_home: bool) -> World {
    let dir = server_dir();
    let root = dir.path().to_owned();
    let home = private_dirs(&root, "home");
    let bin = private_dirs(&root, "fakebin");
    let claude = bin.join("claude");
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    let shell = bin.join("shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nPATH='{}':$PATH\nexport PATH\nexec /bin/sh -i\n",
            bin.display()
        ),
    )
    .unwrap();
    for f in [&claude, &shell] {
        std::fs::set_permissions(f, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let env = vec![
        ("SHELL".to_owned(), shell.display().to_string()),
        ("HOME".to_owned(), home.display().to_string()),
        ("ZETTY_PROBE_SECS".to_owned(), "1".to_owned()),
    ];
    let mut env = env;
    if app_home {
        let app = private_dirs(&root, "apphome");
        env.push(("ZETTY_APP_HOME".to_owned(), app.display().to_string()));
    }
    let pairs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let s = Server::start_env(&root.join("server"), &pairs);
    let mut c = s.conn();
    let a = edit(
        &mut c,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        &mut c,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let p = &a["created"][0];
    let pane = p["id"].as_str().unwrap().to_owned();
    let session = p["session"].as_str().unwrap().to_owned();
    type_into(
        &mut c,
        &session,
        &format!("FAKE_MODE={mode} FAKE_SESSION=conv-1 claude\r"),
    );
    wait_for("the fake claude's box", 10, || {
        screen(&mut c, &session).contains('❯')
    });
    report(&mut c, &pane, "idle");
    World {
        s,
        c,
        root,
        env,
        _dir: dir,
        home,
        pane,
        session,
    }
}

fn report(c: &mut Conn, pane: &str, state: &str) {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let report = json!({"pane": pane, "harness": "claude", "state": state, "at": at,
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
}

fn handoff(c: &mut Conn, pane: &str, to: Option<&str>, asking: bool, brief_only: bool) -> Msg {
    c.request(Msg::Handoff {
        pane: pane.into(),
        to: to.map(str::to_owned),
        asking,
        force: false,
        cancel: false,
        brief_only,
    })
    .unwrap()
}

impl World {
    fn brief(&self) -> PathBuf {
        self.home
            .join(".zetty/transfers")
            .join(format!("{}.md", self.pane))
    }

    fn starts(&self) -> Vec<String> {
        std::fs::read_to_string(self.home.join("claude-starts.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The agent's turn writing the brief, as its hooks tell it.
    fn turn(&mut self) {
        let pane = self.pane.clone();
        report(&mut self.c, &pane, "running");
        std::thread::sleep(Duration::from_millis(200));
        report(&mut self.c, &pane, "idle");
    }
}

#[test]
fn a_handoff_starts_a_fresh_claude_on_the_brief() {
    let mut w = world("compacts");
    let mut sub = w.s.conn();
    assert!(matches!(
        sub.request(Msg::Subscribe).unwrap(),
        Msg::WorkspaceChanged { .. }
    ));
    let pane = w.pane.clone();
    match handoff(&mut w.c, &pane, None, false, false) {
        Msg::HandoffStarted => {}
        other => panic!("{other:?}"),
    }
    let brief = w.brief();
    wait_for("the brief", 10, || brief.exists());
    w.turn();
    wait_for("a fresh Claude on the brief", 20, || {
        w.starts()
            .iter()
            .any(|s| s.contains(&brief.display().to_string()))
    });
    assert_eq!(w.starts().len(), 2, "{:?}", w.starts());
    // Its job's end is pushed.
    sub.set_timeout(Some(Duration::from_millis(200))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut finished = None;
    while Instant::now() < deadline && finished.is_none() {
        if let Ok(Some(Frame::Control(Msg::AgentJob {
            job, phase, finish, ..
        }))) = sub.recv()
            && job == AgentJobKind::Handoff
            && phase == JobPhase::Finished
        {
            finished = Some(finish);
        }
    }
    assert_eq!(finished, Some(Some("back".to_owned())));
}

#[test]
fn handoff_self_returns_the_prompt() {
    let mut w = world("compacts");
    let pane = w.pane.clone();
    match handoff(&mut w.c, &pane, None, true, false) {
        Msg::HandoffAsked { prompt } => {
            assert!(prompt.starts_with("Write a handoff brief to "), "{prompt}");
            assert!(
                prompt.contains(&w.brief().display().to_string()),
                "{prompt}"
            );
        }
        other => panic!("{other:?}"),
    }
    // Nothing was typed into the asking agent.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!w.brief().exists());
    match handoff(&mut w.c, &pane, None, false, false) {
        Msg::Error { message, .. } => {
            assert!(message.contains("already being handed off"), "{message}")
        }
        other => panic!("{other:?}"),
    }
    match w
        .c
        .request(Msg::Handoff {
            pane: pane.clone(),
            to: None,
            asking: false,
            force: false,
            cancel: true,
            brief_only: false,
        })
        .unwrap()
    {
        Msg::HandoffCancelled => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn handoff_to_an_unknown_account_names_the_choices() {
    let mut w = world("compacts");
    let pane = w.pane.clone();
    match handoff(&mut w.c, &pane, Some("nobody"), false, false) {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::NotFound);
            assert!(
                message.contains("nobody") && message.contains("codex"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(!w.brief().exists());
}

/// An app's `agent-accounts.json` under `home`, with one login, `id`.
fn app_accounts(home: &std::path::Path, id: &str) {
    let dir = home.join("Library/Application Support/zetty");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("agent-accounts.json"),
        format!(
            r#"{{"accounts":[{{"agentID":"claude","directory":"~/.zetty/accounts/{id}","id":"{id}","name":"{id}"}}]}}"#
        ),
    )
    .unwrap();
}

// A test copy's zettyd runs under launchd with the account's HOME; the
// logins a pane can hand off to are its own app's (ZETTY_APP_HOME), never
// the real app's.
#[test]
fn the_logins_are_the_app_homes_not_homes() {
    let mut w = world_with("compacts", true);
    app_accounts(&w.root.join("apphome"), "copys-login");
    app_accounts(&w.home, "real-login");
    let pane = w.pane.clone();
    match handoff(&mut w.c, &pane, Some("nobody"), false, false) {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::NotFound);
            assert!(message.contains("copys-login"), "{message}");
            assert!(!message.contains("real-login"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn brief_only_leaves_a_shell_and_the_brief() {
    let mut w = world("compacts");
    let pane = w.pane.clone();
    match handoff(&mut w.c, &pane, None, false, true) {
        Msg::HandoffStarted => {}
        other => panic!("{other:?}"),
    }
    let brief = w.brief();
    wait_for("the brief", 10, || brief.exists());
    w.turn();
    let session = w.session.clone();
    wait_for("the shell back in front", 20, || {
        match w
            .c
            .request(Msg::To {
                name: session.clone(),
                msg: Box::new(Msg::Info),
            })
            .unwrap()
        {
            Msg::InfoReply(i) => i.foreground_pgid == Some(i.child_pid),
            _ => false,
        }
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.starts().len(), 1, "nothing was started: {:?}", w.starts());
    assert!(brief.exists(), "the brief is kept for another machine");
}

// A restart of zettyd drops a handoff still waiting on its brief: nothing
// is resumed, the agent keeps running, and a new handoff can start.
#[test]
fn a_handoff_waiting_on_its_brief_is_dropped_cleanly_on_restart() {
    let mut w = world("nobrief");
    let pane = w.pane.clone();
    assert!(matches!(
        handoff(&mut w.c, &pane, None, false, false),
        Msg::HandoffStarted
    ));
    std::thread::sleep(Duration::from_millis(500));
    w.s.kill();
    let pairs: Vec<(&str, &str)> = w
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    // The old handle is kept: dropping it ends the holders in its folder.
    let _old = std::mem::replace(&mut w.s, Server::start_env(&w.root.join("server"), &pairs));
    w.c = w.s.conn();
    let session = w.session.clone();
    wait_for("the pane's session to be found again", 10, || {
        let to = Msg::To {
            name: session.clone(),
            msg: Box::new(Msg::Capture { vt: false }),
        };
        matches!(w.c.request(to), Ok(Msg::Captured { .. }))
    });
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(w.starts().len(), 1, "{:?}", w.starts());
    let session = w.session.clone();
    assert!(
        screen(&mut w.c, &session).contains('❯'),
        "the agent kept running"
    );
    report(&mut w.c, &pane, "idle");
    assert!(matches!(
        handoff(&mut w.c, &pane, None, false, false),
        Msg::HandoffStarted
    ));
}
