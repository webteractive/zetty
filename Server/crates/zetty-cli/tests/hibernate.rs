//! `hibernate` with handoffs from the command line. The server runs with a
//! temp home holding the agents' transcripts and the short test timings;
//! its panes are plain shells, so a compaction it types never lands.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};
use zetty_proto::Msg;

/// The fake Claude of zettyd's handoff tests (see its header).
const FAKE_CLAUDE: &str = include_str!("../../zettyd/tests/fixtures/fake-claude.pl");

const CHAT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[]}}\n";
const MARKER: &str = "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";

struct World {
    s: Server,
    home: tempfile::TempDir,
}

fn world() -> World {
    let home = private_dir("zh");
    let s = Server::start_env(&[
        ("SHELL", "/bin/sh"),
        ("PS1", "$ "),
        ("HOME", home.path().to_str().unwrap()),
        ("ZETTY_HANDOFF_TIMING", "test"),
    ]);
    World { s, home }
}

impl World {
    fn transcript(&self, conv: &str) -> PathBuf {
        self.home
            .path()
            .join(format!(".claude/projects/-tmp/{conv}.jsonl"))
    }

    /// The pane's agent reports conversation `conv`; with `chat`, the
    /// conversation has a reply to hand off.
    fn agent(&self, pane: &str, conv: &str, state: &str, chat: bool) {
        if chat {
            let path = self.transcript(conv);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, CHAT).unwrap();
        }
        let report = json!({"pane": pane, "harness": "claude", "state": state, "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),
                            "session": conv, "cwd": "/tmp", "config": ""});
        let mut c = zettyd::client::Conn::connect(&self.s.socket(), "test").unwrap();
        assert!(matches!(
            c.request(Msg::AgentReport { report }).unwrap(),
            Msg::Reported
        ));
        wait("the conversation to be kept", || {
            let mut c = zettyd::client::Conn::connect(&self.s.socket(), "test").unwrap();
            match c.request(Msg::GetWorkspace).unwrap() {
                Msg::WorkspaceState { workspace } => {
                    let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
                    ws.panes()
                        .any(|(_, _, p)| p.id.to_string() == pane && p.agent.is_some())
                }
                other => panic!("{other:?}"),
            }
        });
    }

    /// Starts the fake Claude in the pane, compacting forever when asked.
    fn busy_claude(&self, pane: &str, conv: &str) {
        let script = self.home.path().join("claude");
        if !script.exists() {
            std::fs::write(&script, FAKE_CLAUDE).unwrap();
            std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
        }
        let line = format!("FAKE_MODE=busy FAKE_SESSION={conv} {}", script.display());
        ok(self
            .s
            .run(&["send", "--pane", &pane[..8], line.as_str(), "--enter"]));
        wait("the fake claude's box", || {
            ok(self.s.run(&["capture", "--pane", &pane[..8]])).contains('❯')
        });
    }

    fn status(&self) -> Value {
        serde_json::from_str(&ok(self.s.run(&["status", "--json"]))).unwrap()
    }

    fn hibernated(&self) -> bool {
        self.status()["projects"][0]["hibernated"] == true
    }

    fn handoffs(&self) -> Vec<Value> {
        self.status()["projects"][0]["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| t["panes"].as_array().unwrap().clone())
            .map(|p| p["handoff"].clone())
            .collect()
    }
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A second tab in the project that holds `pane`.
fn second_pane(s: &Server, pane: &str) -> String {
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    let project = match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
            ws.panes()
                .find(|(_, _, p)| p.id.to_string() == pane)
                .unwrap()
                .0
                .id
                .to_string()
        }
        other => panic!("{other:?}"),
    };
    let a = edit(
        s,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    a["created"][0]["id"].as_str().unwrap().to_owned()
}

fn append(path: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(&mut f, text.as_bytes()).unwrap();
}

#[test]
fn hibernate_prints_what_it_started() {
    let w = world();
    let one = project(&w.s, "a");
    let two = second_pane(&w.s, &one);
    let three = second_pane(&w.s, &one);
    for p in [&one, &two, &three] {
        prompt_drawn(&w.s, p);
    }
    w.agent(&one, "conv-one", "idle", true);
    w.agent(&two, "conv-two", "idle", true);
    w.busy_claude(&one, "conv-one");
    w.busy_claude(&two, "conv-two");
    // A conversation with nothing in it has nothing to hand off.
    w.agent(&three, "conv-three", "idle", false);
    let out = ok(w.s.run(&["hibernate", "a", "--force"]));
    assert_eq!(
        out,
        "compacting 2 agents; the project is put away when they finish\n"
    );
    assert!(!w.hibernated());
    assert_eq!(
        w.handoffs(),
        [json!("writing"), json!("writing"), Value::Null]
    );
}

#[test]
fn hibernate_self_prints_compact() {
    let w = world();
    let pane = project(&w.s, "a");
    prompt_drawn(&w.s, &pane);
    // Busy running this very command: --self is not refused for it.
    w.agent(&pane, "conv-self", "running", true);
    w.busy_claude(&pane, "conv-self");
    let out = ok(w.s.run(&["hibernate", "a", "--self", &pane[..8]]));
    assert_eq!(out, "compact\n");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!w.hibernated(), "put away before it compacted");
    assert!(
        !ok(w.s.run(&["capture", "--pane", &pane[..8]])).contains("/compact"),
        "typed into the asking pane"
    );
    append(&w.transcript("conv-self"), MARKER);
    wait("the project to be put away", || w.hibernated());
}

#[test]
fn hibernate_cancel_keeps_it_awake() {
    let w = world();
    let pane = project(&w.s, "a");
    prompt_drawn(&w.s, &pane);
    w.agent(&pane, "conv-c", "idle", true);
    w.busy_claude(&pane, "conv-c");
    ok(w.s.run(&["hibernate", "a", "--force"]));
    wait("the compaction to be asked for", || {
        w.home.path().join("fake-claude-typed-conv-c").exists()
    });
    assert_eq!(w.handoffs(), [json!("writing")]);
    let out = ok(w.s.run(&["hibernate", "a", "--cancel"]));
    assert_eq!(out, "cancelled; a stays awake\n");
    assert_eq!(w.handoffs(), [Value::Null]);
    std::thread::sleep(Duration::from_secs(1));
    assert!(!w.hibernated());
    let o = w.s.run(&["hibernate", "a", "--cancel"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("not being hibernated"),
        "{o:?}"
    );
}

#[test]
fn status_shows_the_handoff_state() {
    let w = world();
    let pane = project(&w.s, "a");
    prompt_drawn(&w.s, &pane);
    w.agent(&pane, "conv-s", "idle", true);
    // The asking agent, in front.
    w.busy_claude(&pane, "conv-s");
    ok(w.s.run(&["hibernate", "a", "--self", &pane[..8]]));
    std::thread::sleep(Duration::from_millis(800));
    let text = ok(w.s.run(&["status"]));
    assert!(text.contains("‹handoff: writing›"), "{text}");
    append(&w.transcript("conv-s"), MARKER);
    wait("the project to be put away", || w.hibernated());
    let text = ok(w.s.run(&["status"]));
    assert!(text.contains("‹handoff: ready›"), "{text}");
}

#[test]
fn hibernate_without_agents_is_put_away_before_it_returns() {
    let w = world();
    let pane = project(&w.s, "a");
    prompt_drawn(&w.s, &pane);
    let out = ok(w.s.run(&["hibernate", "a"]));
    assert_eq!(out, "");
    assert!(w.hibernated());
}

fn refused(o: &std::process::Output) -> String {
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn hibernate_says_why_before_asking_for_force() {
    let w = world();
    let pane = project(&w.s, "a");
    prompt_drawn(&w.s, &pane);
    w.agent(&pane, "conv-p", "idle", true);
    w.busy_claude(&pane, "conv-p");
    ok(w.s.run(&["hibernate", "a", "--force"]));
    wait("the handoff to be written", || {
        w.handoffs() == [json!("writing")]
    });
    // Its agent is busy compacting: being hibernated is the reason.
    let err = refused(&w.s.run(&["hibernate", "a"]));
    assert!(
        err.contains("project \"a\" is already being hibernated"),
        "{err}"
    );
    ok(w.s.run(&["hibernate", "a", "--cancel"]));

    let err = refused(&w.s.run(&["hibernate", "a", "--self", "ffffffff"]));
    assert!(
        err.contains("pane ffffffff is not one of project \"a\"'s panes"),
        "{err}"
    );
}

#[test]
fn hibernate_of_a_hibernated_project_says_so() {
    let w = world();
    let one = project(&w.s, "a");
    let two = second_pane(&w.s, &one);
    for p in [&one, &two] {
        prompt_drawn(&w.s, p);
    }
    ok(w.s.run(&["hibernate", "a"]));
    assert!(w.hibernated());
    let err = refused(&w.s.run(&["hibernate", "a"]));
    assert!(err.contains("project \"a\" is already hibernated"), "{err}");
}

// W2: `wake --pane` brings the project back as that one pane, started from
// the handoff picked; the other handoffs keep waiting.
#[test]
fn wake_one_pane_starts_from_the_handoff_picked() {
    let w = world();
    let one = project(&w.s, "a");
    let two = second_pane(&w.s, &one);
    for (p, conv) in [(&one, "conv-one"), (&two, "conv-two")] {
        prompt_drawn(&w.s, p);
        w.agent(p, conv, "idle", true);
        w.busy_claude(p, conv);
        // Compacted already: filed at once.
        append(&w.transcript(conv), MARKER);
    }
    ok(w.s.run(&["hibernate", "a", "--force"]));
    assert!(w.hibernated());
    assert_eq!(w.handoffs(), [json!("ready"), json!("ready")]);
    let out =
        ok(w.s.run(&["wake", "a", "--pane", &one[..8], "--handoff", &two[..8]]));
    assert_eq!(out, "Woke a, resuming 1 agent.\n");
    assert!(!w.hibernated());
    assert_eq!(w.handoffs().len(), 1, "the other pane is closed");
    let o = w.s.run(&["wake", "a", "--pane", &one[..8], "--fresh"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
}
