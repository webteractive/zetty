//! `hibernate-after` for the projects zettyd holds: a pass every
//! `ZETTY_AUTO_HIBERNATE_TICK_SECS` (1 s here) puts away a project nobody
//! has used for the set time, unless a pane holds work or it is on screen.

mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::{Server, fake_harness, server_dir};
use serde_json::{Value, json};
use zetty_proto::Msg;
use zettyd::client::Conn;

fn edit(c: &mut Conn, e: Value) -> Value {
    match c.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

struct World {
    s: Server,
    c: Conn,
    _dir: tempfile::TempDir,
}

/// A server checking every second, `hibernate-after` 2 s.
fn world() -> World {
    let dir = server_dir();
    let shell = fake_harness(dir.path(), false);
    let s = Server::start_env(
        dir.path(),
        &[
            ("SHELL", shell.as_str()),
            ("ZETTY_PROBE_SECS", "1"),
            ("ZETTY_AUTO_HIBERNATE_TICK_SECS", "1"),
        ],
    );
    let mut c = s.conn();
    let values = BTreeMap::from([("hibernate-after".to_owned(), "2".to_owned())]);
    assert!(matches!(
        c.request(Msg::SetSettings { values }).unwrap(),
        Msg::Edited { .. }
    ));
    World { s, c, _dir: dir }
}

impl World {
    /// A project with one server pane: its id and the pane's.
    fn project(&mut self, name: &str) -> (String, String) {
        let a = edit(
            &mut self.c,
            json!({"type": "new_project", "name": name, "root": "/tmp", "preserve": true}),
        );
        let project = a["project"].as_str().unwrap().to_owned();
        let pane = self.tab(&project);
        (project, pane)
    }

    fn tab(&mut self, project: &str) -> String {
        let a = edit(
            &mut self.c,
            json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
        );
        a["created"][0]["id"].as_str().unwrap().to_owned()
    }

    fn session(&mut self, pane: &str) -> String {
        match self.c.request(Msg::GetWorkspace).unwrap() {
            Msg::WorkspaceState { workspace } => {
                let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
                ws.panes()
                    .find(|(_, _, p)| p.id.to_string() == pane)
                    .unwrap()
                    .2
                    .session
                    .clone()
            }
            other => panic!("{other:?}"),
        }
    }

    fn type_into(&mut self, pane: &str, text: &str) {
        let name = self.session(pane);
        let socket = match self.c.request(Msg::Resolve { name }).unwrap() {
            Msg::Resolved { socket } => socket,
            other => panic!("{other:?}"),
        };
        let mut h = Conn::connect(std::path::Path::new(&socket), "test").unwrap();
        h.send(&zetty_proto::Frame::Input(text.as_bytes().to_vec()))
            .unwrap();
    }

    fn wait_screen(&mut self, pane: &str, what: &str) {
        let name = self.session(pane);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let to = Msg::To {
                name: name.clone(),
                msg: Box::new(Msg::Capture { vt: false }),
            };
            if let Msg::Captured { text } = self.c.request(to).unwrap()
                && text.contains(what)
            {
                return;
            }
            assert!(Instant::now() < deadline, "never saw {what:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn hibernated(&mut self, project: &str) -> bool {
        match self.c.request(Msg::GetWorkspace).unwrap() {
            Msg::WorkspaceState { workspace } => {
                let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
                ws.projects
                    .iter()
                    .find(|p| p.id.to_string() == project)
                    .unwrap()
                    .hibernated
            }
            other => panic!("{other:?}"),
        }
    }

    fn wait_hibernated(&mut self, project: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.hibernated(project) {
            assert!(Instant::now() < deadline, "{project} never hibernated");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// `project` stays awake while `other` is put away, and a few passes
    /// after.
    fn stays_awake_while(&mut self, project: &str, other: &str) {
        self.wait_hibernated(other);
        std::thread::sleep(Duration::from_secs(4));
        assert!(!self.hibernated(project), "{project} was hibernated");
    }
}

#[test]
fn an_idle_project_is_hibernated_after_the_setting() {
    let mut w = world();
    let (a, _) = w.project("a");
    let (b, _) = w.project("b");
    w.wait_hibernated(&a);
    w.wait_hibernated(&b);
}

#[test]
fn an_on_screen_project_is_never_auto_hibernated() {
    let mut w = world();
    let (a, _) = w.project("a");
    let (b, _) = w.project("b");
    // The app's view, kept open: what it shows stays on screen.
    let mut view = w.s.conn();
    assert!(matches!(
        view.request(Msg::AppUse {
            on_screen: vec![a.clone()],
            used: vec![],
        })
        .unwrap(),
        Msg::Reported
    ));
    w.stays_awake_while(&a, &b);
    drop(view);
}

#[test]
fn a_project_with_a_running_agent_stays_awake() {
    let mut w = world();
    let (a, pane) = w.project("a");
    let (b, _) = w.project("b");
    // The agent is in front, as a running one is: the probe keeps its
    // status. (Typing it counts as use, but long before the passes that
    // put b away and would have put a away too.)
    w.type_into(&pane, "claude\r");
    w.wait_screen(&pane, "fake-claude args=");
    let report = json!({"pane": pane, "harness": "claude", "state": "running",
                        "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        w.c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
    w.stays_awake_while(&a, &b);
}

#[test]
fn home_is_never_auto_hibernated() {
    let mut w = world();
    let home = zetty_model::Id::random().to_string();
    edit(
        &mut w.c,
        json!({"type": "import_project", "project": {"id": home, "name": "Home", "root": "/tmp", "home": true}}),
    );
    w.tab(&home);
    let (b, _) = w.project("b");
    w.stays_awake_while(&home, &b);
}

/// Once the app has handed hibernation over, its Home stands beside
/// zettyd's projects even when Home is not one of them: a lone Server
/// Project is timed like any other (final review, Important 5).
#[test]
fn a_lone_project_is_hibernated_once_the_app_has_handed_over() {
    let mut w = world();
    assert!(!matches!(
        w.c.request(Msg::OwnHibernation).unwrap(),
        Msg::Error { .. }
    ));
    let (a, _) = w.project("a");
    w.wait_hibernated(&a);
}

/// With no app, a project alone is never put away.
#[test]
fn a_lone_project_stays_awake_with_no_app() {
    let mut w = world();
    let (a, _) = w.project("a");
    std::thread::sleep(Duration::from_secs(5));
    assert!(!w.hibernated(&a));
}
