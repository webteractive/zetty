//! Moving a project between two servers over the loopback stand-in tailnet
//! (debug builds): files, git work and the records that keep a copy safe.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Server, private_dirs, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

const ONE: &str = "192.0.2.10";
const TWO: &str = "192.0.2.11";
const T: Duration = Duration::from_secs(10);

fn node(id: &str, host: &str, user: i64) -> Value {
    json!({"stable_id": id, "host_name": host, "dns_name": format!("{host}.tailnet.example"),
           "os": "macOS", "user_id": user, "tags": [], "addresses": [], "online": true})
}

/// Two servers of the same user, each with its own home folder.
struct Pair {
    _dir: tempfile::TempDir,
    net: PathBuf,
    one: (Server, PathBuf),
    two: (Server, PathBuf),
    home_one: PathBuf,
    home_two: PathBuf,
}

impl Pair {
    fn new() -> Pair {
        Pair::with(&[])
    }

    /// `one_env` goes to the first server only.
    fn with(one_env: &[(&str, &str)]) -> Pair {
        Pair::with_both(one_env, &[])
    }

    fn with_both(one_env: &[(&str, &str)], two_env: &[(&str, &str)]) -> Pair {
        let dir = server_dir();
        let net = private_dirs(dir.path(), "net");
        let whois = json!({ ONE: node("n-1", "zetty-one", 7), TWO: node("n-2", "zetty-two", 7) });
        std::fs::write(net.join("whois.json"), whois.to_string()).unwrap();
        let home_one = private_dirs(dir.path(), "a");
        let home_two = private_dirs(dir.path(), "b");
        let start = |me: &str, home: &Path, extra: &[(&str, &str)]| {
            let srv = dir.path().join(me);
            let (net_s, home_s) = (net.display().to_string(), home.display().to_string());
            let mut env = vec![
                ("ZETTY_TEST_TAILNET", net_s.as_str()),
                ("ZETTY_TEST_TAILNET_ME", me),
                ("HOME", home_s.as_str()),
            ];
            env.extend_from_slice(extra);
            let s = Server::start_env(&srv, &env);
            let sock = net.join(format!("{me}-47392.sock"));
            let deadline = Instant::now() + T;
            while !sock.exists() {
                assert!(Instant::now() < deadline, "no tailnet listener for {me}");
                std::thread::sleep(Duration::from_millis(20));
            }
            (s, srv)
        };
        let one = start(ONE, &home_one, one_env);
        let two = start(TWO, &home_two, two_env);
        Pair {
            _dir: dir,
            net,
            one,
            two,
            home_one,
            home_two,
        }
    }
}

impl Pair {
    /// Every peer is reached through Tailscale's relay in `hkg`.
    fn relayed(self) -> Pair {
        std::fs::write(
            self.net.join("path.json"),
            r#"{"direct":false,"relay":"hkg","latency_ms":130}"#,
        )
        .unwrap();
        self
    }
}

fn conn(srv: &Path) -> Conn {
    Conn::connect_within(&srv.join("zettyd.sock"), "test", T).unwrap()
}

/// Moves `root` from the server at `srv` to `peer`: the landed path and
/// summary, or the refusal.
fn send(srv: &Path, peer: &str, root: &Path, id: &str) -> Result<(String, Value), String> {
    let mut c = conn(srv);
    c.set_timeout(Some(Duration::from_secs(120))).unwrap();
    c.send(&Frame::Control(Msg::MoveSend {
        id: id.into(),
        root: root.display().to_string(),
        peer: peer.into(),
        manifest: json!({"version": 1, "agents": [
            {"tab": 0, "leaf": 1, "harness": "claude", "brief": "carry on from here"}
        ]}),
    }))
    .unwrap();
    loop {
        match c.recv().unwrap() {
            Some(Frame::Control(Msg::MoveProgress { .. })) => {}
            Some(Frame::Control(Msg::MoveSent { path, summary })) => return Ok((path, summary)),
            Some(Frame::Control(Msg::Error { message, .. })) => return Err(message),
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

/// A repository with an ignored `.env` and `node_modules/`.
fn repo(dir: &Path) {
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    sh(dir, &["init", "-q", "-b", "main"]);
    sh(dir, &["config", "user.name", "Test"]);
    sh(dir, &["config", "user.email", "test@example.com"]);
    sh(dir, &["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    std::fs::write(dir.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(dir.join("node_modules/x"), "dep\n").unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["commit", "-q", "-m", "one"]);
}

fn plain(dir: &Path) {
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(dir.join("f.txt"), "f\n").unwrap();
    std::fs::write(dir.join("notes/n.txt"), "n\n").unwrap();
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

/// Staging folders a move left beside `root`.
fn staging_left(root: &Path) -> Vec<String> {
    let name = root.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::read_dir(root.parent().unwrap())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(&format!(".{name}.zetty-move-")))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn first_move_copies_everything() {
    let p = Pair::new();
    let src = p.home_one.join("AI/proj");
    repo(&src);
    let (path, summary) = send(&p.one.1, "zetty-two", &src, "m1").unwrap();
    let dst = p.home_two.join("AI/proj");
    assert_eq!(path, dst.display().to_string());
    assert_eq!(read(&dst.join(".env")), "SECRET=1\n");
    assert_eq!(read(&dst.join("node_modules/x")), "dep\n");
    assert!(dst.join(".git").is_dir());
    assert_eq!(sh(&dst, &["status", "--porcelain"]), "");
    assert_eq!(summary["mode"], "full");
    let brief = p.home_two.join(".zetty/transfers/move-m1-0-1.md");
    assert_eq!(read(&brief), "carry on from here");
    // The target's app finds what landed.
    match conn(&p.two.1)
        .request(Msg::GetMove { id: "m1".into() })
        .unwrap()
    {
        Msg::MoveInfo { path, manifest, .. } => {
            assert_eq!(path, dst.display().to_string());
            assert_eq!(manifest["agents"][0]["brief"], "carry on from here");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn second_move_uses_git_and_glens_rule() {
    let p = Pair::new();
    let a = p.home_one.join("AI/proj");
    repo(&a);
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    // Left behind on the parked side, then worked on over there.
    std::fs::write(a.join("b.txt"), "left on a\n").unwrap();
    let b = p.home_two.join("AI/proj");
    std::fs::write(b.join("a.txt"), "edited on b\n").unwrap();
    let (_, summary) = send(&p.two.1, "zetty-one", &b, "m2").unwrap();
    assert_eq!(summary["mode"], "git");
    assert_eq!(read(&a.join("a.txt")), "edited on b\n");
    assert_eq!(read(&a.join("b.txt")), "b\n");
    assert!(sh(&a, &["stash", "list"]).contains("zetty move m2"));
    assert_eq!(read(&a.join(".env")), "SECRET=1\n");
}

#[test]
fn non_git_sync_brings_changes_back() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    let b = p.home_two.join("notes");
    std::fs::write(b.join("f.txt"), "edited on b\n").unwrap();
    std::fs::remove_file(b.join("notes/n.txt")).unwrap();
    let (_, summary) = send(&p.two.1, "zetty-one", &b, "m2").unwrap();
    assert_eq!(summary["mode"], "sync");
    assert_eq!(read(&a.join("f.txt")), "edited on b\n");
    assert!(!a.join("notes/n.txt").exists());
}

#[test]
fn non_git_sync_refuses_target_edited_since() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    std::fs::write(a.join("f.txt"), "worked on the parked copy\n").unwrap();
    let b = p.home_two.join("notes");
    std::fs::write(b.join("notes/n.txt"), "edited on b\n").unwrap();
    let err = send(&p.two.1, "zetty-one", &b, "m2").unwrap_err();
    assert!(err.contains("f.txt"), "{err}");
    // Read on the Mac the move started from: "here" would name the wrong one
    // (two-Mac run, 2026-12-29).
    assert!(
        err.contains("the copy there") && !err.contains(" here "),
        "{err}"
    );
    // The quick check is size and time: a file edited back still differs,
    // so the way out offered is one that works.
    assert!(
        err.contains("rename") && !err.contains("put it back") && !err.contains("undo"),
        "{err}"
    );
    assert_eq!(read(&a.join("f.txt")), "worked on the parked copy\n");
    assert_eq!(read(&a.join("notes/n.txt")), "n\n");
}

#[test]
fn existing_folder_not_from_a_move_refuses_for_non_git() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    let b = p.home_two.join("notes");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(b.join("theirs.txt"), "mine\n").unwrap();
    let err = send(&p.one.1, "zetty-two", &a, "m1").unwrap_err();
    assert!(err.contains("not put there by a move"), "{err}");
    assert_eq!(read(&b.join("theirs.txt")), "mine\n");
    assert!(!b.join("f.txt").exists());
}

#[test]
fn dropped_link_leaves_target_untouched() {
    let p = Pair::with(&[("ZETTY_TEST_MOVE_DROP_AFTER", "1048576")]);
    let a = p.home_one.join("notes");
    plain(&a);
    std::fs::write(a.join("big.bin"), vec![7u8; 3 << 20]).unwrap();
    assert!(send(&p.one.1, "zetty-two", &a, "m1").is_err());
    let b = p.home_two.join("notes");
    let deadline = Instant::now() + T;
    while !staging_left(&b).is_empty() {
        assert!(
            Instant::now() < deadline,
            "staging left: {:?}",
            staging_left(&b)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!b.exists());
}

#[test]
fn large_tree_streams_in_bounded_frames() {
    let p = Pair::new();
    let a = p.home_one.join("big");
    for d in 0..100 {
        let dir = a.join(format!("d{d}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..200 {
            std::fs::write(dir.join(format!("f{f}")), format!("{d}-{f}")).unwrap();
        }
    }
    std::fs::write(a.join("large.bin"), vec![1u8; 40 << 20]).unwrap();
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    let b = p.home_two.join("big");
    assert_eq!(
        std::fs::metadata(b.join("large.bin")).unwrap().len(),
        40 << 20
    );
    assert_eq!(read(&b.join("d99/f199")), "99-199");
    assert_eq!(std::fs::read_dir(b.join("d42")).unwrap().count(), 200);
}

#[test]
fn peer_cannot_send_local_only_requests() {
    let p = Pair::new();
    let mut c = conn(&p.one.1);
    match c
        .request(Msg::Dial {
            peer: "zetty-two".into(),
            app: false,
        })
        .unwrap()
    {
        Msg::Dialed => {}
        other => panic!("not dialled: {other:?}"),
    }
    let mut two = Conn::over(c.into_stream(), "test", T).unwrap();
    for m in [
        Msg::MovePlan {
            root: "/tmp".into(),
            peer: "zetty-one".into(),
        },
        Msg::GetMove { id: "m1".into() },
        Msg::MoveSend {
            id: "m1".into(),
            root: "/tmp".into(),
            peer: "zetty-one".into(),
            manifest: Value::Null,
        },
    ] {
        match two.request(m).unwrap() {
            Msg::Error {
                code: ErrorCode::Refused,
                ..
            } => {}
            other => panic!("not refused: {other:?}"),
        }
    }
}

#[test]
fn plan_changes_nothing() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    let plan = match conn(&p.one.1)
        .request(Msg::MovePlan {
            root: a.display().to_string(),
            peer: "zetty-two".into(),
        })
        .unwrap()
    {
        Msg::MovePlanned { plan } => plan,
        other => panic!("{other:?}"),
    };
    assert_eq!(plan["mode"], "full");
    assert_eq!(plan["bytes"], 4);
    assert_eq!(plan["path"], p.home_two.join("notes").display().to_string());
    assert!(!p.home_two.join("notes").exists());
    assert!(staging_left(&p.home_two.join("notes")).is_empty());
    for srv in [&p.one.1, &p.two.1] {
        assert!(
            !srv.join("state/moves/records").exists()
                || std::fs::read_dir(srv.join("state/moves/records"))
                    .unwrap()
                    .count()
                    == 0
        );
    }
}

fn plan(srv: &Path, peer: &str, root: &Path) -> Value {
    match conn(srv)
        .request(Msg::MovePlan {
            root: root.display().to_string(),
            peer: peer.into(),
        })
        .unwrap()
    {
        Msg::MovePlanned { plan } => plan,
        other => panic!("{other:?}"),
    }
}

// Final review 2026-12-29: a branch the other Mac moved on is refused by the
// plan, before any agent is asked for a brief.
#[test]
fn plan_refuses_a_diverged_branch() {
    let p = Pair::new();
    let a = p.home_one.join("AI/proj");
    repo(&a);
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    let b = p.home_two.join("AI/proj");
    std::fs::write(b.join("a.txt"), "only on two\n").unwrap();
    sh(&b, &["commit", "-q", "-am", "only on two"]);
    std::fs::write(a.join("a.txt"), "only on one\n").unwrap();
    sh(&a, &["commit", "-q", "-am", "only on one"]);
    let got = plan(&p.one.1, "zetty-two", &a);
    let why = got["refusal"].as_str().unwrap_or_default();
    assert!(why.contains("commits this Mac lacks"), "{got}");
}

// Final review 2026-12-29: too little room there is a plan's refusal too.
#[test]
fn plan_refuses_too_little_room() {
    let p = Pair::with(&[("ZETTY_TEST_MOVE_FREE", "1")]);
    let b = p.home_two.join("notes");
    plain(&b);
    let got = plan(&p.two.1, "zetty-one", &b);
    let why = got["refusal"].as_str().unwrap_or_default();
    assert!(why.contains("too little room"), "{got}");
}

// Final review 2026-12-29: a slow landing there (a pre-commit hook) is not a
// quiet link here: the source keeps its client posted.
#[test]
fn a_slow_landing_keeps_the_client_posted() {
    let p = Pair::with_both(
        &[("ZETTY_TEST_MOVE_LAND_DELAY_MS", "2500")],
        &[("ZETTY_TEST_MOVE_HEARTBEAT_MS", "300")],
    );
    let b = p.home_two.join("notes");
    plain(&b);
    let mut c = conn(&p.two.1);
    c.set_timeout(Some(Duration::from_secs(1))).unwrap();
    c.send(&Frame::Control(Msg::MoveSend {
        id: "m1".into(),
        root: b.display().to_string(),
        peer: "zetty-one".into(),
        manifest: json!({"version": 1, "agents": []}),
    }))
    .unwrap();
    loop {
        match c.recv() {
            Ok(Some(Frame::Control(Msg::MoveProgress { .. }))) => {}
            Ok(Some(Frame::Control(Msg::MoveSent { .. }))) => break,
            other => panic!("unexpected {other:?}"),
        }
    }
}

// Two-Mac run 2026-12-29: the plan said 31 files and the landing 49, its
// count taking in the 18 folders. Both count files.
#[test]
fn the_landing_counts_files_as_the_plan_did() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    assert_eq!(plan(&p.one.1, "zetty-two", &a)["files"], 2);
    let (_, summary) = send(&p.one.1, "zetty-two", &a, "m-count").unwrap();
    assert_eq!(summary["files"], 2, "{summary}");
}

// Two-Mac run 2026-12-29: Zetty quit mid-send and zettyd sent on, with no
// app left to park this copy or open the other: the work ended up live in
// both. A send whose app goes away before the landing is given up, the
// target left as it was, and the move can be run again.
#[test]
fn a_send_whose_app_goes_away_is_given_up() {
    // 1 MiB chunks: an 8 MiB send takes 1.6 s that the test outlasts.
    let p = Pair::with_both(&[("ZETTY_TEST_MOVE_CHUNK_DELAY_MS", "200")], &[]);
    let a = p.home_one.join("notes");
    plain(&a);
    std::fs::write(a.join("big.bin"), vec![7u8; 8 << 20]).unwrap();
    {
        let mut c = conn(&p.one.1);
        c.set_timeout(Some(Duration::from_secs(60))).unwrap();
        c.send(&Frame::Control(Msg::MoveSend {
            id: "m-quit".into(),
            root: a.display().to_string(),
            peer: "zetty-two".into(),
            manifest: json!({"version": 1, "agents": []}),
        }))
        .unwrap();
        loop {
            match c.recv().unwrap() {
                Some(Frame::Control(Msg::MoveProgress { sent, .. })) if sent > 0 => break,
                Some(Frame::Control(Msg::MoveProgress { .. })) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    } // the app quits
    let b = p.home_two.join("notes");
    std::thread::sleep(Duration::from_secs(4));
    assert!(!b.exists(), "nothing lands");
    let deadline = Instant::now() + T;
    while !staging_left(&b).is_empty() {
        assert!(
            Instant::now() < deadline,
            "staging kept: {:?}",
            staging_left(&b)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // The work is still here, and moves when asked again.
    assert!(a.join("big.bin").exists());
    send(&p.one.1, "zetty-two", &a, "m-again").unwrap();
    assert_eq!(read(&b.join("f.txt")), "f\n");
}

/// Bytes that don't compress: a xorshift stream.
fn noise(len: usize) -> Vec<u8> {
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[test]
fn the_plan_names_a_relayed_link() {
    let p = Pair::new().relayed();
    let a = p.home_one.join("notes");
    plain(&a);
    let plan = plan(&p.one.1, "zetty-two", &a);
    assert_eq!(
        plan["link"],
        json!({"direct": false, "relay": "hkg", "latency_ms": 130})
    );
}

#[test]
fn a_move_over_a_relay_is_compressed_and_lands_the_same_bytes() {
    let p = Pair::new().relayed();
    let a = p.home_one.join("deps");
    std::fs::create_dir_all(&a).unwrap();
    let text: String = (0..200_000)
        .map(|i| format!("line {i} of a generated file\n"))
        .collect();
    std::fs::write(a.join("text.js"), &text).unwrap();
    let raw = noise(3 << 20);
    std::fs::write(a.join("noise.bin"), &raw).unwrap();
    let (_, summary) = send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    let b = p.home_two.join("deps");
    assert_eq!(std::fs::read(b.join("text.js")).unwrap(), text.as_bytes());
    assert_eq!(std::fs::read(b.join("noise.bin")).unwrap(), raw);
    assert_eq!(summary["compress"], "deflate");
    assert_eq!(summary["link"]["relay"], "hkg");
    let total = (text.len() + raw.len()) as u64;
    let wire = summary["wire_bytes"].as_u64().unwrap();
    assert!(wire < total / 2, "{wire} of {total} on the wire");
    assert!(wire > raw.len() as u64, "the noise went as it was");
}

#[test]
fn a_git_move_over_a_relay_lands() {
    let p = Pair::new().relayed();
    let a = p.home_one.join("AI/proj");
    repo(&a);
    send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    let b = p.home_two.join("AI/proj");
    std::fs::write(b.join("a.txt"), "edited on b\n").unwrap();
    let (_, summary) = send(&p.two.1, "zetty-one", &b, "m2").unwrap();
    assert_eq!(summary["mode"], "git");
    assert_eq!(summary["compress"], "deflate");
    assert_eq!(read(&a.join("a.txt")), "edited on b\n");
}

#[test]
fn a_direct_move_is_sent_as_it_is_and_says_how_long_it_took() {
    let p = Pair::new();
    let a = p.home_one.join("notes");
    plain(&a);
    let (_, summary) = send(&p.one.1, "zetty-two", &a, "m1").unwrap();
    assert!(summary.get("compress").is_none(), "{summary}");
    assert_eq!(summary["link"]["direct"], true);
    assert_eq!(summary["wire_bytes"], 4);
    assert!(
        summary["seconds"].as_f64().is_some_and(|s| s >= 0.0),
        "{summary}"
    );
}

// Other Macs: the peer list says how each peer is reached, found in the
// background so the answer never waits on a ping.
#[test]
fn the_peer_list_says_a_peer_is_reached_through_a_relay() {
    let p = Pair::new().relayed();
    let deadline = Instant::now() + T;
    loop {
        let peers = match conn(&p.one.1).request(Msg::Peers).unwrap() {
            Msg::PeerList { peers } => peers,
            other => panic!("{other:?}"),
        };
        let two = peers.iter().find(|p| p["address"] == TWO).unwrap().clone();
        if !two["link"].is_null() {
            assert_eq!(two["link"]["relay"], "hkg");
            assert_eq!(two["link"]["direct"], false);
            break;
        }
        assert!(Instant::now() < deadline, "no link in {two}");
        std::thread::sleep(Duration::from_millis(100));
    }
}
