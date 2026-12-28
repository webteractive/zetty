//! `GetStatus`: the workspace as the app's `zetty status` shows it.

mod common;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::Msg;
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

/// A project named `name` with one tab: (project id, pane id).
fn project(conn: &mut Conn, name: &str) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": name, "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    (project, a["created"][0]["id"].as_str().unwrap().to_owned())
}

fn status(conn: &mut Conn) -> Value {
    match conn.request(Msg::GetStatus).unwrap() {
        Msg::Status { status } => status,
        other => panic!("{other:?}"),
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn status_lists_projects_tabs_and_panes() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pid, pane) = project(&mut c, "alpha");
    let st = status(&mut c);
    let p = &st["projects"][0];
    assert_eq!(
        (p["name"].as_str(), p["id"].as_str()),
        (Some("alpha"), Some(pid.as_str()))
    );
    assert_eq!(p["hibernated"], false);
    let pn = &p["tabs"][0]["panes"][0];
    assert_eq!(pn["id"].as_str(), Some(&pane[..8]));
    assert_eq!(pn["cwd"], "/tmp");
    assert_eq!(pn["live"], true);
    assert!(
        pn.get("tool").is_none_or(Value::is_null),
        "a shell names no tool: {pn}"
    );
}

#[test]
fn a_hibernated_project_shows_no_live_panes() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pid, _) = project(&mut c, "sleepy");
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": pid, "hibernated": true}),
    );
    wait_for("its panes to end", || {
        let st = status(&mut c);
        st["projects"][0]["hibernated"] == true
            && st["projects"][0]["tabs"][0]["panes"][0]["live"] == false
    });
}

#[test]
fn an_agent_pane_shows_its_status() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (_, pane) = project(&mut c, "agent");
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    // Each report later than the one before: a tie with the same source loses.
    for (i, (state, shown)) in [
        ("running", "running"),
        ("needs_attention", "needsAttention"),
        ("idle", "idle"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = at - 10.0 + i as f64;
        let r = c
            .request(Msg::AgentReport {
                report: json!({"pane": pane, "harness": "claude", "state": state, "at": at,
                               "session": "conv-1", "cwd": "/tmp", "config": ""}),
            })
            .unwrap();
        assert!(matches!(r, Msg::Reported), "{r:?}");
        let st = status(&mut c);
        assert_eq!(
            st["projects"][0]["tabs"][0]["panes"][0]["agentStatus"], shown,
            "{state}"
        );
    }
}

/// `(key, JSON type)` pairs the app's `CodingKeys` enum `name` lists, read
/// from the app's own source so the two cannot drift apart unnoticed.
fn app_keys(kind: &str) -> Vec<String> {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../Sources/ZettyCore/CLI/ControlProtocol.swift"
    ))
    .unwrap();
    let start = src.find("public struct StatusSnapshot").unwrap();
    let body = &src[start..];
    let at = body
        .find(&format!("public struct {kind}: Codable"))
        .unwrap();
    let body = &body[at..];
    let keys = body.find("enum CodingKeys").unwrap();
    let line = &body[keys..];
    let case = line.find("case ").unwrap();
    let end = line[case..].find('\n').unwrap();
    let mut s = &line[case + 5..case + end];
    if let Some(i) = s.find('}') {
        s = &s[..i];
    }
    s.split(',')
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .collect()
}

#[test]
fn status_json_keys_match_the_app() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    project(&mut c, "keys");
    let st = status(&mut c);
    let p = &st["projects"][0];
    let t = &p["tabs"][0];
    let pn = &t["panes"][0];
    // What the app requires, with the type its decoder wants.
    type Check<'a> = (&'a Value, &'a str, fn(&Value) -> bool);
    let required: [Check; 11] = [
        (p, "name", Value::is_string),
        (p, "isActive", Value::is_boolean),
        (p, "hibernated", Value::is_boolean),
        (p, "id", Value::is_string),
        (p, "tabs", Value::is_array),
        (t, "title", Value::is_string),
        (t, "isActive", Value::is_boolean),
        (t, "panes", Value::is_array),
        (pn, "id", Value::is_string),
        (pn, "isFocused", Value::is_boolean),
        (pn, "live", Value::is_boolean),
    ];
    for (obj, key, is) in required {
        assert!(obj.get(key).is_some_and(is), "{key} in {obj}");
    }
    assert!(st["spaces"].is_array(), "{st}");
    // Nothing the app does not know.
    for (obj, kind) in [(p, "Project"), (t, "Tab"), (pn, "Pane")] {
        let known = app_keys(kind);
        for key in obj.as_object().unwrap().keys() {
            assert!(
                known.contains(key),
                "{kind}.{key} is not one of the app's {known:?}"
            );
        }
    }
}

#[test]
fn a_request_from_a_newer_client_is_refused_not_dropped() {
    use std::io::Write;
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut stream = s.conn().into_stream();
    let json = br#"{"type":"from_the_future","x":1}"#;
    let mut frame = ((json.len() + 1) as u32).to_be_bytes().to_vec();
    frame.push(0); // a control frame
    frame.extend_from_slice(json);
    stream.write_all(&frame).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut again = stream.try_clone().unwrap();
    let mut next = || match zetty_proto::read_frame(&mut stream) {
        Ok(Some(zetty_proto::Frame::Control(m))) => m,
        other => panic!("{other:?}"),
    };
    match next() {
        Msg::Error { code, message } => {
            assert_eq!(code, zetty_proto::ErrorCode::Unsupported);
            assert!(message.contains("newer"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // The connection is still served.
    zetty_proto::write_frame(&mut again, &zetty_proto::Frame::Control(Msg::GetStatus)).unwrap();
    assert!(matches!(next(), Msg::Status { .. }));
}

/// The app compares this with its bundled `zettyd --version` to restart a
/// server left running from before an update.
#[test]
fn get_version_answers_this_build() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    match s.conn().request(Msg::GetVersion).unwrap() {
        Msg::Version { server } => assert_eq!(server, zetty_proto::VERSION),
        other => panic!("{other:?}"),
    }
}
