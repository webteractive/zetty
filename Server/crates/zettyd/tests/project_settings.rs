//! zettyd reads its projects' environment and auto-hibernate from the
//! app's project settings file (`project-settings.json`), keyed by each
//! project's root as the app keys it (Home under its sentinel). Where the
//! file has no entry, what the app sent with the project still counts:
//! that is how an app of the previous release says it.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Server, fake_harness, server_dir};
use serde_json::{Value, json};
use zetty_config::files::canonical_key;
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

struct World {
    s: Server,
    c: Conn,
    support: PathBuf,
    dir: tempfile::TempDir,
}

/// A server whose app support folder is the test's, with `env` on top.
fn world(env: &[(&str, &str)]) -> World {
    let dir = server_dir();
    let support = dir.path().join("support");
    std::fs::create_dir_all(&support).unwrap();
    let mut all = vec![(
        "ZETTY_APP_SUPPORT_DIR",
        support.to_str().unwrap().to_owned(),
    )];
    all.extend(env.iter().map(|(k, v)| (*k, (*v).to_owned())));
    let pairs: Vec<(&str, &str)> = all.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let s = Server::start_env(dir.path(), &pairs);
    let c = s.conn();
    World { s, c, support, dir }
}

impl World {
    /// A folder of the test's own to root a project at.
    fn root(&self, name: &str) -> String {
        let root = self.dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        root.to_str().unwrap().to_owned()
    }

    /// The app's settings file holding `settings` (key → entry).
    fn settings(&self, settings: Value) {
        let file = json!({"schemaVersion": 1, "settings": settings});
        std::fs::write(self.support.join("project-settings.json"), file.to_string()).unwrap();
    }

    /// A project the app hands over, with one pane: its session.
    fn import(&mut self, root: &str, extra: Value) -> String {
        let n = zetty_model::Id::random().to_string();
        let pane = zetty_model::Id::random().to_string();
        let session = format!("p-{}", &pane[..12]);
        let mut project = json!({
            "id": n, "name": "p", "root": root,
            "tabs": [{"id": zetty_model::Id::random().to_string(), "title": "t",
                      "root": {"pane": {"id": pane, "cwd": root, "session": session,
                                        "owner": "server"}}}]});
        for (k, v) in extra.as_object().unwrap() {
            project[k] = v.clone();
        }
        edit(
            &mut self.c,
            json!({"type": "import_project", "project": project}),
        );
        session
    }

    fn screen(&self, session: &str) -> String {
        let to = Msg::To {
            name: session.into(),
            msg: Box::new(Msg::Capture { vt: false }),
        };
        match self.s.conn().request(to).unwrap() {
            Msg::Captured { text } => text,
            other => panic!("{other:?}"),
        }
    }

    /// Types `echo got=$ZT_FOO` into `session` and returns what it printed.
    fn foo(&self, session: &str) -> String {
        let socket = match self
            .s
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
        h.send(&Frame::Input(b"echo got=$ZT_FOO.\r".to_vec()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = self.screen(session);
            // The answer can share a line with the prompt (`$ got=bar.`),
            // when the shell draws it after the typed line was echoed.
            let answer = text
                .lines()
                .filter(|l| !l.contains("$ZT_FOO"))
                .find_map(|l| l.find("got=").map(|at| l[at..].trim_end().to_owned()));
            if let Some(answer) = answer {
                return answer;
            }
            assert!(Instant::now() < deadline, "never printed: {text}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn hibernated(&mut self, project: &str) -> bool {
        match self.c.request(Msg::GetWorkspace).unwrap() {
            Msg::WorkspaceState { workspace } => workspace["projects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == project)
                .unwrap()["hibernated"]
                .as_bool()
                .unwrap_or(false),
            other => panic!("{other:?}"),
        }
    }
}

fn key(root: &str) -> String {
    canonical_key(root, Path::new("/"))
}

#[test]
fn a_projects_env_comes_from_the_settings_file() {
    let mut w = world(&[]);
    let root = w.root("web");
    w.settings(json!({ key(&root): {"env": {"ZT_FOO": "bar"}} }));
    let session = w.import(&root, json!({"env": {"ZT_FOO": "old"}}));
    assert_eq!(w.foo(&session), "got=bar.");
}

#[test]
fn without_an_entry_the_payload_still_counts() {
    let mut w = world(&[]);
    let root = w.root("web");
    let other = w.root("other");
    w.settings(json!({ key(&other): {"env": {"ZT_FOO": "theirs"}} }));
    let session = w.import(&root, json!({"env": {"ZT_FOO": "old"}}));
    assert_eq!(w.foo(&session), "got=old.");
}

#[test]
fn home_is_looked_up_under_its_sentinel() {
    let mut w = world(&[]);
    let root = w.root("home");
    w.settings(json!({
        "@home": {"env": {"ZT_FOO": "home"}},
        key(&root): {"env": {"ZT_FOO": "by-root"}},
    }));
    let session = w.import(&root, json!({"home": true, "env": {"ZT_FOO": "old"}}));
    assert_eq!(w.foo(&session), "got=home.");
}

/// The file is read again when it changes: a pane started right after an
/// edit gets the edited value.
#[test]
fn an_edit_to_the_settings_file_reaches_new_panes() {
    let mut w = world(&[]);
    let root = w.root("web");
    w.settings(json!({ key(&root): {"env": {"ZT_FOO": "one"}} }));
    let first = w.import(&root, json!({}));
    assert_eq!(w.foo(&first), "got=one.");
    // A new modification time even where the clock counts whole seconds
    // (the two files are the same size).
    std::thread::sleep(Duration::from_millis(1100));
    w.settings(json!({ key(&root): {"env": {"ZT_FOO": "two"}} }));
    let second = w.import(&root, json!({}));
    assert_eq!(w.foo(&second), "got=two.");
}

#[test]
fn auto_hibernate_false_in_the_file_keeps_a_project_awake() {
    let dir = server_dir();
    let shell = fake_harness(dir.path(), false);
    let config = dir.path().join("config");
    std::fs::write(&config, "hibernate-after = 2\n").unwrap();
    let mut w = world(&[
        ("SHELL", shell.as_str()),
        ("ZETTY_PROBE_SECS", "1"),
        ("ZETTY_AUTO_HIBERNATE_TICK_SECS", "1"),
        ("ZETTY_CONFIG_FILE", config.to_str().unwrap()),
    ]);
    let (ra, rb) = (w.root("a"), w.root("b"));
    w.settings(json!({ key(&ra): {"autoHibernate": false} }));
    let project = |w: &mut World, root: &str| {
        let a = edit(
            &mut w.c,
            json!({"type": "new_project", "name": "p", "root": root, "preserve": true}),
        );
        let id = a["project"].as_str().unwrap().to_owned();
        edit(
            &mut w.c,
            json!({"type": "new_tab", "project": id, "cwd": root, "owner": "server"}),
        );
        id
    };
    let (a, b) = (project(&mut w, &ra), project(&mut w, &rb));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !w.hibernated(&b) {
        assert!(Instant::now() < deadline, "b never hibernated");
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !w.hibernated(&a),
        "a was hibernated though its settings say not to"
    );
}
