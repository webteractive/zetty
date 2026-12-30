//! Hibernate with handoffs, end to end: a server whose panes run a fake
//! Claude that draws its box and, asked to `/compact`, writes the marker to
//! its transcript in a temp home. Timings are the shortened test ones.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Server, private_dirs, server_dir};
use serde_json::{Value, json};
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

/// See the script's header for its modes.
const FAKE_CLAUDE: &str = include_str!("fixtures/fake-claude.pl");

const CHAT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[]}}\n";

/// Fields drop in order: the server (which ends its holders, listed in
/// its dir) before the dir.
struct World {
    s: Server,
    c: Conn,
    _dir: tempfile::TempDir,
    home: PathBuf,
    project: String,
    /// (pane, session) of each tab.
    panes: Vec<(String, String)>,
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
    let mut h = Conn::connect(Path::new(&socket), "test").unwrap();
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

/// A server with one project of `modes.len()` tabs, each running the fake
/// Claude in that mode with a conversation `conv-<n>` it has replied in.
fn world(modes: &[&str]) -> World {
    world_with(modes, None)
}

/// `world`, with `app_home` as the app's home apart from `HOME`
/// (`ZETTY_APP_HOME`, a test copy's).
fn world_with(modes: &[&str], app_home: Option<&Path>) -> World {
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
    let mut env = vec![
        ("SHELL", shell.to_str().unwrap()),
        ("HOME", home.to_str().unwrap()),
        ("ZETTY_HANDOFF_TIMING", "test"),
        ("ZETTY_PROBE_SECS", "1"),
    ];
    if let Some(app) = app_home {
        env.push(("ZETTY_APP_HOME", app.to_str().unwrap()));
    }
    let s = Server::start_env(&root.join("server"), &env);
    let mut c = s.conn();
    let a = edit(
        &mut c,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let projects = home.join(".claude/projects/-tmp");
    std::fs::create_dir_all(&projects).unwrap();
    let mut panes = Vec::new();
    for (n, mode) in modes.iter().enumerate() {
        let a = edit(
            &mut c,
            json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
        );
        let p = &a["created"][0];
        let (pane, session) = (
            p["id"].as_str().unwrap().to_owned(),
            p["session"].as_str().unwrap().to_owned(),
        );
        let conv = format!("conv-{n}-{}", &pane[..8]);
        std::fs::write(projects.join(format!("{conv}.jsonl")), CHAT).unwrap();
        type_into(
            &mut c,
            &session,
            &format!("FAKE_MODE={mode} FAKE_SESSION={conv} claude\r"),
        );
        wait_for("the fake claude's box", 10, || {
            screen(&mut c, &session).contains('❯')
        });
        let report = json!({"pane": pane, "harness": "claude", "state": "idle", "at": 1.0,
                            "session": conv, "cwd": "/tmp", "config": ""});
        assert!(matches!(
            c.request(Msg::AgentReport { report }).unwrap(),
            Msg::Reported
        ));
        panes.push((pane, session));
    }
    let mut w = World {
        _dir: dir,
        s,
        c,
        home,
        project,
        panes,
    };
    let ids: Vec<String> = w.panes.iter().map(|(p, _)| p.clone()).collect();
    wait_for("the conversations to be kept", 10, || {
        ids.iter().all(|p| w.saved_agent(p).is_some())
    });
    w
}

impl World {
    fn workspace(&mut self) -> zetty_model::Workspace {
        match self.c.request(Msg::GetWorkspace).unwrap() {
            Msg::WorkspaceState { workspace } => serde_json::from_value(workspace).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn saved_agent(&mut self, pane: &str) -> Option<zetty_model::agents::AgentInfo> {
        self.workspace()
            .panes()
            .find(|(_, _, p)| p.id.to_string() == pane)
            .and_then(|(_, _, p)| p.agent.clone())
    }

    fn hibernated(&mut self) -> bool {
        let id = self.project.clone();
        self.workspace()
            .projects
            .iter()
            .any(|p| p.id.to_string() == id && p.hibernated)
    }

    fn hibernate(&mut self, handoff: bool, own: Option<&str>) -> Msg {
        self.c
            .request(Msg::Hibernate {
                project: self.project.clone(),
                handoff,
                own: own.map(str::to_owned),
            })
            .unwrap()
    }

    /// Each pane's `handoff` word in the status snapshot, by pane.
    fn handoff_states(&mut self) -> Vec<Option<String>> {
        let status = match self.c.request(Msg::GetStatus).unwrap() {
            Msg::Status { status } => status,
            other => panic!("{other:?}"),
        };
        let panes: Vec<Value> = status["projects"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|p| p["tabs"].as_array().unwrap().clone())
            .flat_map(|t| t["panes"].as_array().unwrap().clone())
            .collect();
        self.panes
            .iter()
            .map(|(id, _)| {
                panes
                    .iter()
                    .find(|p| id.starts_with(p["id"].as_str().unwrap()))
                    .and_then(|p| p["handoff"].as_str().map(str::to_owned))
            })
            .collect()
    }

    fn records(&self) -> Vec<String> {
        let dir = self.s.dir.join("state/handoffs");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The arguments of every start of the fake claude, oldest first.
    fn starts(&self) -> Vec<String> {
        std::fs::read_to_string(self.home.join("claude-starts.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn wake(&mut self, mode: &str) -> Msg {
        self.c
            .request(Msg::Wake {
                project: self.project.clone(),
                mode: mode.into(),
            })
            .unwrap()
    }

    /// Hibernates with handoffs and waits for the put-away.
    fn hibernate_with_handoffs(&mut self) {
        assert!(matches!(
            self.hibernate(true, None),
            Msg::Hibernating { .. }
        ));
        wait_for("the project to be put away", 30, || self.hibernated());
        assert_eq!(self.records().len(), self.panes.len());
    }

    fn transcript(&self, n: usize) -> PathBuf {
        let pane = &self.panes[n].0;
        self.home.join(format!(
            ".claude/projects/-tmp/conv-{n}-{}.jsonl",
            &pane[..8]
        ))
    }

    fn markers(&self, n: usize) -> usize {
        let pane = &self.panes[n].0;
        let path = self.home.join(format!(
            ".claude/projects/-tmp/conv-{n}-{}.jsonl",
            &pane[..8]
        ));
        std::fs::read_to_string(path)
            .unwrap()
            .matches("compact_boundary")
            .count()
    }
}

#[test]
fn hibernate_compacts_every_agent_then_puts_away() {
    let mut w = world(&["compacts", "compacts"]);
    match w.hibernate(true, None) {
        Msg::Hibernating {
            compacting: 2,
            own: None,
        } => {}
        other => panic!("{other:?}"),
    }
    assert!(!w.hibernated(), "answered before the agents are done");
    wait_for("the project to be put away", 30, || w.hibernated());
    assert_eq!(w.markers(0), 1);
    assert_eq!(w.markers(1), 1);
    assert_eq!(w.records().len(), 2, "{:?}", w.records());
    assert_eq!(
        w.handoff_states(),
        [Some("ready".to_owned()), Some("ready".to_owned())]
    );
}

#[test]
fn a_draft_leaves_the_project_awake() {
    let mut w = world(&["draft", "compacts"]);
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    wait_for("the failure", 30, || {
        w.handoff_states()[0].as_deref() == Some("failed")
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(!w.hibernated());
    assert!(w.records().is_empty(), "{:?}", w.records());
}

#[test]
fn wake_cancels_a_hibernate_in_progress() {
    let mut w = world(&["busy"]);
    assert!(matches!(
        w.hibernate(true, None),
        Msg::Hibernating { compacting: 1, .. }
    ));
    wait_for("the request to be typed", 15, || {
        w.home
            .join(format!("fake-claude-typed-conv-0-{}", &w.panes[0].0[..8]))
            .exists()
    });
    assert_eq!(w.handoff_states(), [Some("writing".to_owned())]);
    let project = w.project.clone();
    match w
        .c
        .request(Msg::Wake {
            project,
            mode: "resume".into(),
        })
        .unwrap()
    {
        Msg::Woke { agents: 0 } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(w.handoff_states(), [None]);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!w.hibernated());
    assert!(w.records().is_empty());
}

#[test]
fn closing_a_pane_cancels_it() {
    let mut w = world(&["busy"]);
    // A plain shell beside the agent: closing it is the only thing that
    // can end this attempt early.
    let project = w.project.clone();
    let a = edit(
        &mut w.c,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let closing = a["created"][0]["id"].as_str().unwrap().to_owned();
    assert!(matches!(
        w.hibernate(true, None),
        Msg::Hibernating { compacting: 1, .. }
    ));
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.handoff_states()[0].as_deref(), Some("writing"));
    edit(&mut w.c, json!({"type": "close_pane", "pane": closing}));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(w.handoff_states()[0], None, "no longer writing");
    assert!(!w.hibernated());
    assert!(w.records().is_empty());
}

#[test]
fn no_handoff_puts_away_at_once() {
    let mut w = world(&["compacts"]);
    match w.hibernate(false, None) {
        Msg::Hibernating { compacting: 0, .. } => {}
        other => panic!("{other:?}"),
    }
    wait_for("the project to be put away", 5, || w.hibernated());
    assert_eq!(w.markers(0), 0);
    assert!(w.records().is_empty());
}

#[test]
fn own_pane_is_not_typed_into() {
    let mut w = world(&["compacts"]);
    let own = w.panes[0].0.clone();
    match w.hibernate(true, Some(&own)) {
        Msg::Hibernating {
            compacting: 1,
            own: Some(word),
        } => assert_eq!(word, "compact"),
        other => panic!("{other:?}"),
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(!w.hibernated());
    assert_eq!(w.markers(0), 0, "nothing typed into the asking pane");
    // The pane compacts itself (the mod types /compact).
    let path = w
        .home
        .join(format!(".claude/projects/-tmp/conv-0-{}.jsonl", &own[..8]));
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(
        &mut f,
        b"{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
    )
    .unwrap();
    wait_for("the project to be put away", 10, || w.hibernated());
    assert_eq!(w.records().len(), 1);
}

#[test]
fn a_restarted_server_forgets_a_preparation() {
    let mut w = world(&["busy"]);
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    std::thread::sleep(Duration::from_secs(1));
    w.s.kill();
    let dir = w.s.dir.clone();
    let home = w.home.to_str().unwrap().to_owned();
    w.s = Server::start_env(
        &dir,
        &[("HOME", home.as_str()), ("ZETTY_HANDOFF_TIMING", "test")],
    );
    w.c = w.s.conn();
    assert!(!w.hibernated());
    assert!(w.records().is_empty());
    assert_eq!(w.handoff_states(), [None]);
}

#[test]
fn wake_resumes_from_the_handoff_with_the_wake_line() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    let conv = format!("conv-0-{}", &w.panes[0].0[..8]);
    assert_eq!(
        w.starts()[1],
        format!("--resume {conv} {}", zetty_model::handoff::WAKE_LINE)
    );
}

#[test]
fn a_gone_conversation_wakes_fresh() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    std::fs::remove_file(w.transcript(0)).unwrap();
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    assert_eq!(w.starts()[1], "", "started afresh, with no arguments");
}

#[test]
fn wake_shell_drops_the_handoffs() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    assert!(matches!(w.wake("shell"), Msg::Woke { agents: 0 }));
    assert!(w.records().is_empty(), "{:?}", w.records());
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(w.starts().len(), 1, "nothing started: {:?}", w.starts());
    assert_eq!(w.handoff_states(), [None]);
}

#[test]
fn records_are_gone_after_wake() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    assert_eq!(w.handoff_states(), [Some("ready".to_owned())]);
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    // Kept until the agent is back (W3): a quit before then types it again.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.records().len(), 1, "spent before the agent reported");
    w.agent_back(0);
    wait_for("the record to go", 5, || w.records().is_empty());
}

#[test]
fn a_hibernate_without_handoffs_drops_old_ones() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    assert!(matches!(w.wake("fresh"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    // The fresh start reports a new conversation, which spends the record;
    // hibernate without handoffs must not leave it to be woken from.
    w.agent_back(0);
    wait_for("the record to go", 5, || w.records().is_empty());
    assert!(matches!(
        w.hibernate(false, None),
        Msg::Hibernating { compacting: 0, .. }
    ));
    wait_for("the project to be put away", 5, || w.hibernated());
    assert!(w.records().is_empty(), "{:?}", w.records());
}

#[test]
fn an_already_compacted_chat_still_wakes_from_its_handoff() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    w.agent_back(0);
    wait_for("the record to go", 5, || w.records().is_empty());
    // Nothing said since the compaction: a handoff already, typed nothing.
    match w.hibernate(true, None) {
        Msg::Hibernating { compacting: 0, .. } => {}
        other => panic!("{other:?}"),
    }
    wait_for("the project to be put away", 10, || w.hibernated());
    assert_eq!(w.markers(0), 1, "compacted again");
    assert_eq!(w.records().len(), 1, "{:?}", w.records());
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 3
    });
    assert!(
        w.starts()[2].ends_with(zetty_model::handoff::WAKE_LINE),
        "{:?}",
        w.starts()
    );
}

#[test]
fn a_wake_inside_the_asking_panes_grace_types_nothing() {
    let mut w = world(&["compacts", "compacts"]);
    let own = w.panes[0].0.clone();
    // Mid-turn: its job would start with an interrupt.
    let report = json!({"pane": w.panes[1].0, "harness": "claude", "state": "running",
                        "at": 2.0, "session": format!("conv-1-{}", &w.panes[1].0[..8]),
                        "cwd": "/tmp", "config": ""});
    assert!(matches!(
        w.c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
    assert!(matches!(
        w.hibernate(true, Some(&own)),
        Msg::Hibernating { compacting: 2, .. }
    ));
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 0 }));
    std::thread::sleep(Duration::from_secs(3));
    let keys = w
        .home
        .join(format!("fake-claude-keys-conv-1-{}", &w.panes[1].0[..8]));
    assert!(
        !keys.exists(),
        "keys sent after the cancel: {:?}",
        std::fs::read(&keys)
    );
    assert_eq!(w.markers(1), 0);
    assert!(!w.hibernated());
}

#[test]
fn a_compaction_still_running_is_not_asked_for_again() {
    let mut w = world(&["busy"]);
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    let typed = w
        .home
        .join(format!("fake-claude-typed-conv-0-{}", &w.panes[0].0[..8]));
    wait_for("the request to be typed", 15, || typed.exists());
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 0 }));
    // Still compacting from the attempt just called off: the new attempt
    // waits on it rather than asking again (B4).
    match w.hibernate(true, None) {
        Msg::Hibernating { compacting: 1, .. } => {}
        other => panic!("{other:?}"),
    }
    std::thread::sleep(Duration::from_secs(1));
    let asked = std::fs::read_to_string(&typed).unwrap();
    assert_eq!(asked.matches("/compact").count(), 1, "{asked}");
    let keys = w
        .home
        .join(format!("fake-claude-keys-conv-0-{}", &w.panes[0].0[..8]));
    assert_eq!(
        std::fs::read_to_string(keys)
            .unwrap()
            .matches("/compact")
            .count(),
        1
    );
}

#[test]
fn dropping_a_world_ends_its_holders() {
    let mut w = world(&["compacts"]);
    let pids = common::holder_pids(&mut w.c);
    assert!(!pids.is_empty());
    drop(w);
    assert_eq!(
        common::still_alive(&pids),
        Vec::<i32>::new(),
        "holders outlived the test"
    );
}

impl World {
    /// A handoff record left by a crash between saving the records and
    /// putting the project away, for pane `n`'s agent under `session`.
    fn leave_stale_record(&self, n: usize, session: &str) {
        let dir = self.s.dir.join("state/handoffs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let record = json!({"pane": self.panes[n].0, "project": self.project,
                            "agent": {"harness": "claude", "session": session, "cwd": "/tmp", "config": ""},
                            "requested_at": 1.0});
        std::fs::write(
            dir.join(format!("{}.json", self.panes[n].0)),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }
}

// B8: a put-away saves the records of the panes that compacted and leaves
// every other record alone: a handoff waiting to be picked outlives it.
#[test]
fn a_put_away_keeps_waiting_records_of_other_panes() {
    let mut w = world(&["compacts"]);
    let conv = format!("conv-0-{}", &w.panes[0].0[..8]);
    w.leave_stale_record(0, &conv);
    assert!(matches!(
        w.hibernate(false, None),
        Msg::Hibernating { compacting: 0, .. }
    ));
    wait_for("the project to be put away", 5, || w.hibernated());
    assert_eq!(w.records(), [format!("{}.json", w.panes[0].0)]);
}

#[test]
fn a_record_that_cannot_be_saved_fails_its_own_pane() {
    let mut w = world(&["compacts", "compacts"]);
    // Pane 1's record cannot be written: a folder stands in its place.
    let blocked =
        w.s.dir
            .join("state/handoffs")
            .join(format!("{}.json", w.panes[1].0));
    std::fs::create_dir_all(&blocked).unwrap();
    std::fs::set_permissions(
        blocked.parent().unwrap(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    wait_for("the failure", 30, || {
        w.handoff_states()
            .iter()
            .any(|s| s.as_deref() == Some("failed"))
    });
    assert_eq!(w.handoff_states(), [None, Some("failed".to_owned())]);
    assert!(!w.hibernated());
}

#[test]
fn two_wakes_at_once_type_the_resume_line_once() {
    // `zetty-rs send` to two panes of a hibernated project wakes it twice
    // at once: the second must not type the line again, into the agent
    // the first one started.
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    // A login shell slow to draw its prompt, as a real one is: both wakes
    // are then waiting for it when it comes.
    let shell = w.home.parent().unwrap().join("fakebin/shell");
    let script = std::fs::read_to_string(&shell).unwrap();
    std::fs::write(
        &shell,
        script.replace("exec /bin/sh -i", "sleep 1; exec /bin/sh -i"),
    )
    .unwrap();
    let project = w.project.clone();
    let wakes: Vec<_> = (0..2)
        .map(|_| {
            let mut c = w.s.conn();
            let project = project.clone();
            std::thread::spawn(move || {
                c.request(Msg::Wake {
                    project,
                    mode: "resume".into(),
                })
                .unwrap()
            })
        })
        .collect();
    for wake in wakes {
        let reply = wake.join().unwrap();
        assert!(matches!(reply, Msg::Woke { .. }), "{reply:?}");
    }
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(w.starts().len(), 2, "{:?}", w.starts());
    let typed: String = std::fs::read_dir(&w.home)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("fake-claude-keys-")
        })
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    assert!(
        !typed.contains("--resume"),
        "typed into the agent: {typed:?}"
    );
}

impl World {
    /// Pane `n`'s agent says it is back through its hooks, as a woken
    /// agent's first report does.
    fn agent_back(&mut self, n: usize) {
        let pane = self.panes[n].0.clone();
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let report = json!({"pane": pane, "harness": "claude", "state": "idle", "at": at,
                            "session": format!("conv-{n}-{}", &pane[..8]), "cwd": "/tmp", "config": ""});
        assert!(matches!(
            self.c.request(Msg::AgentReport { report }).unwrap(),
            Msg::Reported
        ));
    }

    /// A plain shell beside the agents: (pane, session).
    fn shell_tab(&mut self) -> (String, String) {
        let project = self.project.clone();
        let a = edit(
            &mut self.c,
            json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
        );
        let p = &a["created"][0];
        (
            p["id"].as_str().unwrap().to_owned(),
            p["session"].as_str().unwrap().to_owned(),
        )
    }

    fn project_panes(&mut self) -> Vec<String> {
        let id = self.project.clone();
        self.workspace()
            .projects
            .iter()
            .find(|p| p.id.to_string() == id)
            .map(|p| {
                p.tabs
                    .iter()
                    .flat_map(|t| t.root.panes())
                    .map(|p| p.id.to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn kept_awake(&mut self) -> bool {
        let id = self.project.clone();
        self.workspace()
            .projects
            .iter()
            .any(|p| p.id.to_string() == id && p.kept_awake)
    }

    fn server_env(&self) -> Vec<(String, String)> {
        let shell = self.home.parent().unwrap().join("fakebin/shell");
        vec![
            ("SHELL".into(), shell.display().to_string()),
            ("HOME".into(), self.home.display().to_string()),
            ("ZETTY_HANDOFF_TIMING".into(), "test".into()),
            ("ZETTY_PROBE_SECS".into(), "1".into()),
        ]
    }
}

/// Types `text` into a session the way a person does: through an attached
/// client, which the holder stamps as the last input.
fn type_as_a_person(c: &mut Conn, session: &str, text: &str) {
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
    assert!(matches!(
        h.request(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true
        })
        .unwrap(),
        Msg::Attached { .. }
    ));
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
    std::thread::sleep(Duration::from_millis(300));
}

// B14: a shell at its prompt is asked to exit before its session is ended,
// so it leaves the way a person would (its EXIT trap runs).
#[test]
fn an_idle_shell_is_typed_exit_before_its_session_ends() {
    let mut w = world(&["compacts"]);
    let (_, session) = w.shell_tab();
    let marker = w.home.join("shell-exited");
    wait_for("the shell's prompt", 10, || {
        screen(&mut w.c, &session).contains('$')
    });
    // Signals cannot run the trap: only a typed exit does.
    type_into(
        &mut w.c,
        &session,
        &format!("trap '' HUP TERM; trap 'touch {}' EXIT\r", marker.display()),
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(matches!(w.hibernate(false, None), Msg::Hibernating { .. }));
    wait_for("the project to be put away", 10, || w.hibernated());
    wait_for("the shell's exit", 5, || marker.exists());
}

// B14: a Codex with a terminal still running under its daemon is told to
// /stop before its session ends: killing the session would not reach it.
#[test]
fn codex_background_terminals_are_stopped_before_teardown() {
    let mut w = world(&[]);
    let bin = w.home.parent().unwrap().join("fakebin");
    let typed = w.home.join("codex-typed");
    std::fs::write(
        bin.join("codex"),
        format!(
            concat!(
                "#!/usr/bin/perl\n$| = 1;\nbinmode STDOUT, ':utf8';\n",
                "print \"\\x{{2022}} 1 background terminal running\\n\\n\\x{{203a}} \";\n",
                "system('stty raw -echo');\n",
                "open(my $log, '>>', '{}');\n",
                "while (sysread(STDIN, my $c, 256)) {{ print $log $c; flush $log; }}\n"
            ),
            typed.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        bin.join("codex"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let (_, session) = w.shell_tab();
    wait_for("the shell's prompt", 10, || {
        screen(&mut w.c, &session).contains('$')
    });
    type_into(&mut w.c, &session, "codex\r");
    wait_for("the composer", 10, || {
        screen(&mut w.c, &session).contains('›')
    });
    assert!(matches!(
        w.hibernate(false, None),
        Msg::Hibernating { .. } | Msg::Error { .. }
    ));
    wait_for("/stop to be typed", 15, || {
        std::fs::read_to_string(&typed).is_ok_and(|t| t.contains("/stop"))
    });
}

// B12: a person typing into one of the project's panes calls the
// hibernate off: they are using it.
#[test]
fn typing_into_a_pane_cancels_its_hibernate() {
    let mut w = world(&["busy"]);
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    wait_for("the request to be typed", 15, || {
        w.home
            .join(format!("fake-claude-typed-conv-0-{}", &w.panes[0].0[..8]))
            .exists()
    });
    let session = w.panes[0].1.clone();
    type_as_a_person(&mut w.c, &session, "x");
    wait_for("the hibernate to be called off", 5, || {
        w.handoff_states() == [None]
    });
    std::thread::sleep(Duration::from_secs(1));
    assert!(!w.hibernated());
}

// B11: a hibernate a pane could not hand off for leaves the project awake,
// marked so auto-hibernate passes it over.
#[test]
fn a_failed_handoff_keeps_the_project_awake() {
    let mut w = world(&["draft"]);
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    wait_for("the failure", 30, || {
        w.handoff_states()[0].as_deref() == Some("failed")
    });
    assert!(!w.hibernated());
    assert!(w.kept_awake());
}

// W1: a project is only put away once its agents compacted, so a pane
// with no record never had a handoff: it wakes as a shell.
#[test]
fn a_pane_without_a_record_wakes_as_a_shell() {
    let mut w = world(&["compacts"]);
    assert!(matches!(
        w.hibernate(false, None),
        Msg::Hibernating { compacting: 0, .. }
    ));
    wait_for("the project to be put away", 5, || w.hibernated());
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 0 }));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(w.starts().len(), 1, "nothing started: {:?}", w.starts());
}

// W2: a project woken from one picked handoff comes back as that one pane,
// started from it; the other handoffs wait to be picked.
#[test]
fn one_pane_wake_keeps_one_pane_and_types_its_handoff() {
    let mut w = world(&["compacts", "compacts"]);
    w.hibernate_with_handoffs();
    let picked = w.panes[1].0.clone();
    let project = w.project.clone();
    match w
        .c
        .request(Msg::WakePane {
            project,
            pane: picked.clone(),
            start: format!("handoff:{picked}"),
        })
        .unwrap()
    {
        Msg::Woke { agents: 1 } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(w.project_panes(), std::slice::from_ref(&picked));
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 3
    });
    let conv = format!("conv-1-{}", &picked[..8]);
    assert_eq!(
        w.starts()[2],
        format!("--resume {conv} {}", zetty_model::handoff::WAKE_LINE)
    );
    assert!(
        w.records().contains(&format!("{}.json", w.panes[0].0)),
        "the other handoff waits: {:?}",
        w.records()
    );
}

// W3: a wake line not yet typed when zettyd stopped is typed by the next
// zettyd, once.
#[test]
fn a_wake_record_survives_a_server_restart_and_is_typed_once() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    // A shell slow to start: the wake answers long before its line goes.
    let shell = w.home.parent().unwrap().join("fakebin/shell");
    let script = std::fs::read_to_string(&shell).unwrap();
    std::fs::write(
        &shell,
        script.replace("exec /bin/sh -i", "sleep 2; exec /bin/sh -i"),
    )
    .unwrap();
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    w.s.kill();
    assert_eq!(w.starts().len(), 1, "typed before zettyd stopped");
    let env = w.server_env();
    let pairs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let dir = w.s.dir.clone();
    // The old handle is kept: dropping it ends the holders in its folder.
    let _old = std::mem::replace(&mut w.s, Server::start_env(&dir, &pairs));
    w.c = w.s.conn();
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 2
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(w.starts().len(), 2, "{:?}", w.starts());
    let conv = format!("conv-0-{}", &w.panes[0].0[..8]);
    assert_eq!(
        w.starts()[1],
        format!("--resume {conv} {}", zetty_model::handoff::WAKE_LINE)
    );
}

// A line typed whose agent quits before it reports is spent at the
// backstop all the same: kept, a later zettyd start would type it again
// into a shell somebody is using.
#[test]
fn a_typed_line_is_spent_at_the_backstop_even_if_its_agent_is_gone() {
    let mut w = world(&["compacts"]);
    w.hibernate_with_handoffs();
    let claude = w.home.parent().unwrap().join("fakebin/claude");
    std::fs::write(&claude, "#!/usr/bin/perl\nexit 0;\n").unwrap();
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the record to be spent", 20, || w.records().is_empty());
}

/// The handoffs a subscriber is pushed, until `want` holds.
fn pushed_handoffs(
    sub: &mut Conn,
    secs: u64,
    want: impl Fn(&std::collections::BTreeMap<String, String>) -> bool,
) -> bool {
    sub.set_timeout(Some(Duration::from_millis(200))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if let Ok(Some(Frame::Control(Msg::Handoffs { panes }))) = sub.recv()
            && want(&panes)
        {
            return true;
        }
    }
    false
}

/// A subscriber hears a handoff being written, and its end, without asking
/// for the status.
#[test]
fn a_subscriber_is_pushed_each_handoff_state() {
    let mut w = world(&["busy"]);
    let mut sub = w.s.conn();
    assert!(matches!(
        sub.request(Msg::Subscribe).unwrap(),
        Msg::WorkspaceChanged { .. }
    ));
    let pane = w.panes[0].0.clone();
    assert!(matches!(w.hibernate(true, None), Msg::Hibernating { .. }));
    assert!(
        pushed_handoffs(&mut sub, 15, |p| p.get(&pane).map(String::as_str)
            == Some("writing")),
        "writing is pushed"
    );
    let project = w.project.clone();
    assert!(matches!(
        w.c.request(Msg::Wake {
            project,
            mode: "resume".into(),
        })
        .unwrap(),
        Msg::Woke { .. }
    ));
    assert!(
        pushed_handoffs(&mut sub, 15, |p| !p.contains_key(&pane)),
        "its end is pushed"
    );
}

// The app lists a Server Project's waiting handoffs from here: its own
// records only, in the bridge's wire shape.
#[test]
fn get_handoffs_lists_a_projects_records() {
    let mut w = world(&["compacts"]);
    let conv = format!("conv-0-{}", &w.panes[0].0[..8]);
    w.leave_stale_record(0, &conv);
    let ask = |w: &mut World, project: &str| match w
        .c
        .request(Msg::GetHandoffs {
            project: project.to_owned(),
        })
        .unwrap()
    {
        Msg::HandoffList { records } => records,
        other => panic!("{other:?}"),
    };
    let project = w.project.clone();
    let records = ask(&mut w, &project);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["surface"], json!(w.panes[0].0));
    assert_eq!(records[0]["sessionID"], json!(conv));
    assert_eq!(records[0]["project"], json!(project));
    assert!(ask(&mut w, "0123456789abcdef0123456789abcdef").is_empty());
}

// W2: the picked handoff is kept, on its way back under the kept pane,
// until its agent is back: nothing that fails before then (an edit, a slow
// shell, zettyd stopping) loses it (final review, Important 4).
#[test]
fn one_pane_wake_keeps_its_handoff_until_the_agent_is_back() {
    let mut w = world(&["compacts", "compacts"]);
    w.hibernate_with_handoffs();
    let picked = w.panes[1].0.clone();
    let project = w.project.clone();
    assert!(matches!(
        w.c.request(Msg::WakePane {
            project,
            pane: picked.clone(),
            start: format!("handoff:{picked}"),
        })
        .unwrap(),
        Msg::Woke { agents: 1 }
    ));
    let mine = format!("{picked}.json");
    assert!(
        w.records().contains(&mine),
        "spent before its line went: {:?}",
        w.records()
    );
    wait_for("the agent to be started again", 20, || {
        w.starts().len() == 3
    });
    wait_for("the handoff to be spent", 20, || {
        !w.records().contains(&mine)
    });
}

// A Server Project the app hibernated before handing hibernation over has
// its handoffs in the app's folder, filed under the app's pane ids: zettyd
// brings them in at the handover, so the wake resumes from them (final
// review, Important 2).
#[test]
fn the_apps_handoffs_are_brought_in_at_the_handover() {
    let mut w = world(&["compacts"]);
    let pane = w.panes[0].0.clone();
    let conv = format!("conv-0-{}", &pane[..8]);
    let record = app_record(&w.home, &pane);
    let project = w.project.clone();
    edit(
        &mut w.c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    assert!(matches!(
        w.c.request(Msg::OwnHibernation).unwrap(),
        Msg::Edited { .. }
    ));
    assert_eq!(w.records(), vec![format!("{pane}.json")]);
    assert!(!record.exists());
    assert!(matches!(w.wake("resume"), Msg::Woke { agents: 1 }));
    wait_for("the agent to be resumed", 20, || w.starts().len() == 2);
    assert_eq!(
        w.starts()[1],
        format!("--resume {conv} {}", zetty_model::handoff::WAKE_LINE)
    );
}

/// An app handoff record for `pane` under `home`, as the app files it.
fn app_record(home: &Path, pane: &str) -> PathBuf {
    let conv = format!("conv-0-{}", &pane[..8]);
    let u = pane.to_uppercase();
    let app_id = format!(
        "{}-{}-{}-{}-{}",
        &u[..8],
        &u[8..12],
        &u[12..16],
        &u[16..20],
        &u[20..]
    );
    let dir = home.join(".zetty/handoffs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{app_id}.json"));
    std::fs::write(
        &file,
        format!(
            r#"{{"surface":"{app_id}","agent":"claude","sessionID":"{conv}","cwd":"/tmp","requestedAt":1000,"project":"/tmp","title":"T"}}"#
        ),
    )
    .unwrap();
    file
}

// A test copy's zettyd runs under launchd with the account's HOME: the
// handoffs it brings in are its own app's (ZETTY_APP_HOME), and the real
// app's are left where they are.
#[test]
fn the_handoffs_brought_in_are_the_app_homes() {
    let apps = tempfile::tempdir().unwrap();
    let mut w = world_with(&["compacts"], Some(apps.path()));
    let pane = w.panes[0].0.clone();
    let copys = app_record(apps.path(), &pane);
    let real = app_record(&w.home, &pane);
    let project = w.project.clone();
    edit(
        &mut w.c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    assert!(matches!(
        w.c.request(Msg::OwnHibernation).unwrap(),
        Msg::Edited { .. }
    ));
    assert_eq!(w.records(), vec![format!("{pane}.json")]);
    assert!(!copys.exists(), "the copy's own handoff was not brought in");
    assert!(real.exists(), "the real app's handoff was taken");
}

// Ruling 177 reversed (Glen: "decide for me", 2026-12-29): a handoff left
// waiting on an awake Server Project is offered in the new-pane chooser, as
// a zmx project's is. Taking one answers the line to start it with in the
// new pane, on the login asked for, and spends its record.
#[test]
fn a_waiting_handoff_of_an_awake_project_is_taken_for_a_new_pane() {
    let mut w = world(&["compacts", "compacts"]);
    w.hibernate_with_handoffs();
    let kept = w.panes[0].0.clone();
    let project = w.project.clone();
    assert!(matches!(
        w.c.request(Msg::WakePane {
            project: project.clone(),
            pane: kept.clone(),
            start: format!("handoff:{kept}"),
        })
        .unwrap(),
        Msg::Woke { agents: 1 }
    ));
    let waiting = match w.c.request(Msg::GetHandoffs { project }).unwrap() {
        Msg::HandoffList { records } => records,
        other => panic!("{other:?}"),
    };
    let other = waiting
        .iter()
        .find(|r| r["sessionID"] == json!(format!("conv-1-{}", &w.panes[1].0[..8])))
        .expect("pane 1's handoff waits")["surface"]
        .as_str()
        .unwrap()
        .to_owned();
    match w
        .c
        .request(Msg::TakeHandoff {
            pane: other.clone(),
            account: None,
        })
        .unwrap()
    {
        Msg::HandoffLine { line, resuming } => {
            let line = line.expect("an agent line");
            assert!(
                line.contains(&format!("conv-1-{}", &w.panes[1].0[..8])),
                "{line}"
            );
            assert!(resuming);
        }
        other => panic!("{other:?}"),
    }
    assert!(!w.records().contains(&format!("{other}.json")), "spent");
    // Taken once.
    assert!(matches!(
        w.c.request(Msg::TakeHandoff {
            pane: other,
            account: None,
        })
        .unwrap(),
        Msg::Error { .. }
    ));
}

// A handoff whose conversation the pane's agent is already running was
// spent by a wake that left its file behind (an app before the handover
// did): brought in as waiting, it showed "handoff: ready" on an awake
// project, and a later hibernate that failed would have woken it from
// that old brief (library, 2026-12-30). Dropped at the handover, from
// the app's folder and from zettyd's own; a waiting one for another
// conversation stays.
#[test]
fn a_handoff_the_pane_already_resumed_is_dropped_at_the_handover() {
    let mut w = world(&["compacts", "compacts"]);
    let (spent_pane, other_pane) = (w.panes[0].0.clone(), w.panes[1].0.clone());
    let spent = app_record(&w.home, &spent_pane);
    let store = w.s.dir.join("state/handoffs");
    std::fs::create_dir_all(&store).unwrap();
    // One already brought in by an earlier handover, and one waiting for
    // a conversation the pane is not running.
    std::fs::write(
        store.join(format!("{other_pane}.json")),
        format!(
            r#"{{"surface":"{other_pane}","agent":"claude","sessionID":"conv-1-{}","cwd":"/tmp","requestedAt":1000,"project":"{}","title":"T"}}"#,
            &other_pane[..8],
            w.project
        ),
    )
    .unwrap();
    let waiting = store.join("0123456789abcdef0123456789abcdef.json");
    std::fs::write(
        &waiting,
        format!(
            r#"{{"surface":"0123456789abcdef0123456789abcdef","agent":"claude","sessionID":"conv-elsewhere","cwd":"/tmp","requestedAt":1000,"project":"{}","title":"T"}}"#,
            w.project
        ),
    )
    .unwrap();
    assert!(matches!(
        w.c.request(Msg::OwnHibernation).unwrap(),
        Msg::Edited { .. }
    ));
    assert!(!spent.exists(), "the app's spent handoff was left");
    assert_eq!(
        w.records(),
        vec!["0123456789abcdef0123456789abcdef.json".to_owned()]
    );
}
