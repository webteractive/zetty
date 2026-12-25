//! Dialling another server through this one, over the loopback stand-in
//! tailnet (debug builds): three servers, two of them the same user's.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{Server, private_dirs, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg, read_frame, write_frame};
use zettyd::client::Conn;

const ONE: &str = "192.0.2.10";
const TWO: &str = "192.0.2.11";
const THEIRS: &str = "192.0.2.17";
const T: Duration = Duration::from_secs(10);

fn node(id: &str, host: &str, user: i64) -> Value {
    json!({"stable_id": id, "host_name": host, "dns_name": format!("{host}.tailnet.example"),
           "os": "linux", "user_id": user, "tags": [], "addresses": [], "online": true})
}

struct Net {
    dir: tempfile::TempDir,
    net: PathBuf,
}

impl Net {
    fn new() -> Net {
        let dir = server_dir();
        let net = private_dirs(dir.path(), "net");
        let whois = json!({
            ONE: node("n-1", "zetty-one", 7),
            TWO: node("n-2", "zetty-two", 7),
            THEIRS: node("n-66", "zetty-theirs", 8),
            "192.0.2.18": node("n-67", "glens-macbook", 7),
        });
        std::fs::write(net.join("whois.json"), whois.to_string()).unwrap();
        Net { dir, net }
    }

    fn server(&self, me: &str) -> (Server, PathBuf) {
        let srv = self.dir.path().join(me);
        let net = self.net.display().to_string();
        let s = Server::start_env(
            &srv,
            &[
                ("ZETTY_TEST_TAILNET", net.as_str()),
                ("ZETTY_TEST_TAILNET_ME", me),
            ],
        );
        // Its listener is up once its socket is there.
        let sock = self.net.join(format!("{me}-47392.sock"));
        let deadline = std::time::Instant::now() + T;
        while !sock.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "no tailnet listener for {me}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (s, srv)
    }
}

fn conn(srv: &Path) -> Conn {
    Conn::connect_within(&srv.join("zettyd.sock"), "test", T).unwrap()
}

/// A connection to `peer`, dialled through `srv`, said hello to.
fn dial(srv: &Path, peer: &str) -> Conn {
    let mut c = conn(srv);
    match c
        .request(Msg::Dial {
            peer: peer.into(),
            app: false,
        })
        .unwrap()
    {
        Msg::Dialed => {}
        other => panic!("not dialled: {other:?}"),
    }
    Conn::over(c.into_stream(), "test", T).unwrap()
}

fn refused(m: Msg) -> String {
    match m {
        Msg::Error {
            code: ErrorCode::Refused,
            message,
        } => message,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn dial_reaches_another_server_and_its_sessions() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_two, _) = net.server(TWO);
    let mut two = dial(&one, "zetty-two");
    let edit = |c: &mut Conn, e| match c.request(Msg::Edit { edit: e }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    };
    let a = edit(
        &mut two,
        json!({"type": "new_project", "name": "far", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        &mut two,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let name = a["created"][0]["session"].as_str().unwrap().to_owned();
    assert!(matches!(
        two.request(Msg::Join { name }).unwrap(),
        Msg::Joined
    ));
    let mut pane = Conn::over(two.into_stream(), "test", T).unwrap();
    assert!(matches!(
        pane.request(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true
        })
        .unwrap(),
        Msg::Attached { .. }
    ));
    pane.send(&Frame::Input(b"echo dialled-$((6*7))\r".to_vec()))
        .unwrap();
    let mut seen = String::new();
    while !seen.contains("dialled-42") {
        if let Some(Frame::Output(b)) = pane.recv().unwrap() {
            seen.push_str(&String::from_utf8_lossy(&b));
        }
    }
}

#[test]
fn dial_refuses_a_peer_that_is_not_ours() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_theirs, _) = net.server(THEIRS);
    let mut c = conn(&one);
    let why = refused(
        c.request(Msg::Dial {
            peer: "zetty-theirs".into(),
            app: false,
        })
        .unwrap(),
    );
    assert!(why.contains("isn't signed in to Tailscale as you"), "{why}");
    assert!(matches!(
        c.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

#[test]
fn a_dialled_connection_cannot_dial_again() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_two, _) = net.server(TWO);
    let mut two = dial(&one, TWO);
    let why = refused(
        two.request(Msg::Dial {
            peer: "zetty-one".into(),
            app: false,
        })
        .unwrap(),
    );
    assert!(why.contains("only from this machine"), "{why}");
}

#[test]
fn a_relayed_connection_cannot_dial() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_two, _) = net.server(TWO);
    let mut relay = Command::new(env!("CARGO_BIN_EXE_zettyd"))
        .arg("relay")
        .env("ZETTY_SERVER_DIR", &one)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut to, mut from) = (relay.stdin.take().unwrap(), relay.stdout.take().unwrap());
    let mut ask = |m: Msg| {
        write_frame(&mut to, &Frame::Control(m)).unwrap();
        to.flush().unwrap();
        match read_frame(&mut from).unwrap() {
            Some(Frame::Control(m)) => m,
            other => panic!("{other:?}"),
        }
    };
    assert!(matches!(
        ask(Msg::Hello {
            min: 1,
            max: 1,
            client: "test".into()
        }),
        Msg::Welcome { .. }
    ));
    let why = refused(ask(Msg::Dial {
        peer: "zetty-two".into(),
        app: false,
    }));
    assert!(why.contains("only from this machine"), "{why}");
    let _ = relay.kill();
    let _ = relay.wait();
}

#[test]
fn peers_lists_zettys_with_their_refusals() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let peers = match conn(&one).request(Msg::Peers).unwrap() {
        Msg::PeerList { peers } => peers,
        other => panic!("{other:?}"),
    };
    let names: Vec<&str> = peers.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["zetty-theirs", "zetty-two"], "{peers:?}");
    assert_eq!(peers[1]["admitted"], true);
    assert_eq!(peers[1]["address"], TWO);
    // The tailnet node, which the app matches a Mac's app row by.
    assert!(
        peers[1]["node"].as_str().is_some_and(|n| !n.is_empty()),
        "{peers:?}"
    );
    assert_eq!(peers[0]["admitted"], false);
    assert!(
        peers[0]["refusal"]
            .as_str()
            .unwrap()
            .contains("isn't signed in to Tailscale as you")
    );
}

/// Descriptors the server has open (its socket connections among them).
fn open_fds(pid: u32) -> usize {
    let out = Command::new("lsof")
        .args(["-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

#[test]
fn a_dial_whose_far_end_closes_leaves_nothing_open() {
    let net = Net::new();
    let (one_server, one) = net.server(ONE);
    let (mut two_server, _) = net.server(TWO);
    // One dial first, so whatever a first dial sets up is in the count.
    drop(dial(&one, "zetty-two"));
    std::thread::sleep(Duration::from_millis(300));
    let before = open_fds(one_server.pid());
    let mut two = dial(&one, "zetty-two");
    assert!(matches!(
        two.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
    two_server.kill();
    assert!(
        matches!(two.recv(), Ok(None) | Err(_)),
        "the dialled connection outlived its far end"
    );
    // The client, told the far end is gone, closes its side.
    drop(two);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while open_fds(one_server.pid()) > before {
        assert!(
            std::time::Instant::now() < deadline,
            "the server kept the dial's pipe open"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(matches!(
        conn(&one).request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

#[test]
fn peers_and_dial_wait_for_a_node_still_starting() {
    let net = Net::new();
    let (_two, _) = net.server(TWO);
    let srv = net.dir.path().join(ONE);
    let n = net.net.display().to_string();
    let _one = Server::start_env(
        &srv,
        &[
            ("ZETTY_TEST_TAILNET", n.as_str()),
            ("ZETTY_TEST_TAILNET_ME", ONE),
            ("ZETTY_TEST_TAILNET_START_SECS", "2"),
        ],
    );
    let peers = match conn(&srv).request(Msg::Peers).unwrap() {
        Msg::PeerList { peers } => peers,
        other => panic!("{other:?}"),
    };
    assert!(peers.iter().any(|p| p["name"] == "zetty-two"), "{peers:?}");
    let mut two = dial(&srv, "zetty-two");
    assert!(matches!(
        two.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

/// A peer cannot attach as the app, and its window verbs reach this
/// machine's app marked `peer`, for the app to weigh.
#[test]
fn a_peer_cannot_be_the_app_and_its_calls_say_peer() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_two, two) = net.server(TWO);
    let mut far = dial(&one, "zetty-two");
    let why = refused(far.request(Msg::AttachApp).unwrap());
    assert!(why.contains("only this machine's"), "{why}");
    let mut app = conn(&two);
    assert!(matches!(
        app.request(Msg::AttachApp).unwrap(),
        Msg::AppAttached
    ));
    let asked = std::thread::spawn(move || {
        far.request(Msg::AppRequest {
            verb: "view".into(),
            args: json!({"argv": []}),
        })
        .unwrap()
    });
    let (id, origin) = loop {
        match app.recv().unwrap() {
            Some(Frame::Control(Msg::AppCall { id, origin, .. })) => break (id, origin),
            Some(_) => {}
            None => panic!("the server closed the app link"),
        }
    };
    assert_eq!(origin, "peer");
    app.send(&Frame::Control(Msg::AppReply {
        id,
        output: String::new(),
        error: Some("refused".into()),
        status: None,
    }))
    .unwrap();
    assert!(matches!(asked.join().unwrap(), Msg::Error { .. }));
}

/// What a pane resumes is the server's record, from its own hooks: a peer
/// that reports for a pane is refused, as its `SetAgent` is.
#[test]
fn a_peer_cannot_report_a_panes_agent() {
    let net = Net::new();
    let (_one, one) = net.server(ONE);
    let (_two, two) = net.server(TWO);
    let mut here = conn(&two);
    let mut edit = |e| match here.request(Msg::Edit { edit: e }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    };
    let project =
        edit(json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}));
    let tab = edit(
        json!({"type": "new_tab", "project": project["project"], "cwd": "/tmp", "owner": "server"}),
    );
    let pane = tab["created"][0]["id"].as_str().unwrap().to_owned();
    let report = json!({"pane": pane, "harness": "claude", "state": "idle", "at": 1.0,
                        "session": "theirs", "cwd": "/tmp", "config": ""});
    let mut far = dial(&one, "zetty-two");
    let why = refused(far.request(Msg::AgentReport { report }).unwrap());
    assert!(why.contains("only this machine"), "{why}");
}

#[test]
fn the_server_protocol_listens_on_its_own_port() {
    let net = Net::new();
    let (_one, _) = net.server(ONE);
    assert!(net.net.join(format!("{ONE}-47392.sock")).exists());
    let (_two, two) = net.server(TWO);
    // Dialled through TWO, ONE answers the server protocol's hello.
    let mut one = dial(&two, "zetty-one");
    assert!(matches!(
        one.request(Msg::GetStatus).unwrap(),
        Msg::Status { .. }
    ));
}
