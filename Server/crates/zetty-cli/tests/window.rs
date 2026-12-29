//! Verbs only the Zetty app can carry out, `attach` by pane, and the
//! `remote` verbs.

mod common;

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use common::*;

const NO_APP: &str = "no Zetty app is attached to this server";

#[test]
fn window_verbs_say_no_app_is_attached() {
    let s = plain();
    for verb in [
        &["view", "README.md"][..],
        &["focus", "--pane", "ab12"],
        &["tiles", "attach"],
        &["edit"],
        &["reload"],
        // With no app, config is the server's: only its own keys.
        &["config", "set", "--project", "web", "env.A", "x y"],
        &["config", "set", "font-size", "12"],
        &["quit"],
        &["new-space", "Client Acme", "--color", "sky"],
        &["rename-space", "A", "B"],
        &["remove-space", "A"],
        &["move-to-space", "api", "A"],
        &["migrate", "--dry-run"],
        &["move", "api", "--to", "mini"],
    ] {
        let o = s.run(verb);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{verb:?}: {err}");
        assert!(err.contains(NO_APP), "{verb:?}: {err}");
    }
}

/// `attach …` run with pipes; what the pane prints arrives on the channel.
fn attach(
    cmd: &mut std::process::Command,
) -> (Child, std::process::ChildStdin, mpsc::Receiver<String>) {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0
                || tx
                    .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                    .is_err()
            {
                break;
            }
        }
    });
    (child, stdin, rx)
}

fn shows(rx: &mpsc::Receiver<String>, stdin: &mut std::process::ChildStdin, what: &str) {
    stdin
        .write_all(format!("echo {what}-$((6*7))\r").as_bytes())
        .unwrap();
    let mut seen = String::new();
    while !seen.contains(&format!("{what}-42")) {
        seen.push_str(&rx.recv_timeout(Duration::from_secs(10)).expect(&seen));
    }
}

#[test]
fn attach_a_pane_by_prefix() {
    let s = plain();
    let pane = project(&s, "a");
    let (mut child, mut stdin, rx) = attach(s.cli().args(["attach", "--pane", &pane[..4]]));
    shows(&rx, &mut stdin, "here");
    drop(stdin);
    child.kill().unwrap();
    let o = s.run(&["attach", "--pane", "zzzz"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
}

#[test]
fn attach_machine_colon_pane() {
    let (_net, one, two) = tailnet_pair(&[], true);
    let pane = project(&two, "far");
    let target = format!("zetty-two:{}", &pane[..6]);
    let (mut child, mut stdin, rx) = attach(one.cli().args(["attach", &target]));
    shows(&rx, &mut stdin, "far");
    drop(stdin);
    child.kill().unwrap();
    let o = one.run(&["--server", "zetty-two", "attach", "zetty-two:abc"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("not both"),
        "{o:?}"
    );
}

#[test]
fn remote_run_is_server() {
    let (_net, one, two) = tailnet_pair(&[], true);
    project(&two, "far");
    let via_run = ok(one.run(&["remote", "run", "zetty-two", "status"]));
    let via_server = ok(one.run(&["--server", "zetty-two", "status"]));
    assert_eq!(via_run, via_server);
    assert!(via_run.contains("far"), "{via_run}");
    assert_eq!(ok(one.run(&["remote", "list"])), ok(one.run(&["servers"])));
}

#[test]
fn remote_run_inside_remote_run_is_refused_not_a_panic() {
    let o = Command::new(CLI)
        .args(["remote", "run", "a", "remote", "run", "b", "status"])
        .env_remove("ZETTY_SERVER")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("one machine"),
        "{o:?}"
    );
}

#[test]
fn help_after_a_window_verbs_arguments_stays_here() {
    let s = plain();
    for (verb, args) in [
        ("focus", &["--pane", "ab12", "--help"][..]),
        ("quit", &["--force", "-h"]),
        ("move", &["api", "--to", "mini", "--help"]),
    ] {
        let o = s.run(&[&[verb][..], args].concat());
        let out = stdout(&o);
        assert!(o.status.success(), "{verb}: {o:?}");
        assert!(
            out.contains(&format!("Usage: zetty-rs {verb}")),
            "{verb}: {out}"
        );
    }
}

/// A stand-in for the Zetty app: attaches, then answers one call with
/// `answer` (output, error, the app's exit status) and hands back the
/// call's verb and args.
fn stand_in_app(
    s: &Server,
    answer: (&'static str, Option<&'static str>, Option<i32>),
    delay: Duration,
) -> std::thread::JoinHandle<(String, serde_json::Value)> {
    use zetty_proto::{Frame, Msg};
    let mut app = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    assert!(matches!(
        app.request(Msg::AttachApp).unwrap(),
        Msg::AppAttached
    ));
    std::thread::spawn(move || {
        loop {
            // The server closing the link ends the stand-in, never spins it.
            let frame = app.recv().unwrap().expect("the server closed the app link");
            if let Frame::Control(Msg::AppCall { id, verb, args, .. }) = frame {
                std::thread::sleep(delay);
                app.send(&Frame::Control(Msg::AppReply {
                    id,
                    output: answer.0.into(),
                    error: answer.1.map(str::to_owned),
                    status: answer.2,
                }))
                .unwrap();
                // Keep the connection until the caller has its answer.
                std::thread::sleep(Duration::from_millis(500));
                return (verb, args);
            }
        }
    })
}

#[test]
fn a_window_verb_prints_what_the_app_says() {
    let s = plain();
    let app = stand_in_app(&s, ("shown README.md\n", None, None), Duration::ZERO);
    let here = private_dir("zw");
    let o = s
        .cli()
        .current_dir(here.path())
        .env("ZETTY_PANE", "0a1b2c3d")
        .args(["view", "README.md"])
        .output()
        .unwrap();
    assert_eq!(ok(o), "shown README.md\n");
    let (verb, args) = app.join().unwrap();
    assert_eq!(verb, "view");
    // Where it was asked from, so the app can read a relative path and
    // "this pane".
    let cwd = std::fs::canonicalize(here.path()).unwrap();
    assert_eq!(
        args,
        serde_json::json!({"argv": ["README.md"], "cwd": cwd, "pane": "0a1b2c3d"})
    );
}

/// A pane the app opened on the server has no `ZETTY_PANE`, only
/// `ZETTY_SURFACE`: that names the caller's pane instead (`migrate` never
/// moves the pane it runs in).
#[test]
fn the_callers_surface_names_the_pane_without_zetty_pane() {
    let s = plain();
    let app = stand_in_app(&s, ("ok\n", None, None), Duration::ZERO);
    let o = s
        .cli()
        .env_remove("ZETTY_PANE")
        .env("ZETTY_SURFACE", "C82E9D78-C121-4F71-9C9F-35468E8E08D7")
        .args(["migrate", "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(ok(o), "ok\n");
    let (verb, args) = app.join().unwrap();
    assert_eq!(verb, "migrate");
    assert_eq!(args["pane"], "C82E9D78-C121-4F71-9C9F-35468E8E08D7");
}

#[test]
fn a_slow_app_is_waited_for() {
    let s = plain();
    let app = stand_in_app(&s, ("done\n", None, None), Duration::from_secs(12));
    assert_eq!(ok(s.run(&["reload"])), "done\n");
    app.join().unwrap();
}

#[test]
fn an_app_refusal_exits_1() {
    let s = plain();
    let app = stand_in_app(&s, ("", Some("no editor is set"), None), Duration::ZERO);
    let o = s.run(&["edit", "README.md"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no editor is set"),
        "{o:?}"
    );
    app.join().unwrap();
}

/// `--focus` asks the app as `focus --pane ID` would, so the app's own
/// `zetty focus` shows that pane, not the one already focused.
#[test]
fn focus_after_new_tab_names_the_pane_as_argv() {
    let s = plain();
    project(&s, "a");
    let app = stand_in_app(&s, ("", None, None), Duration::ZERO);
    let pane = ok(s.run(&["new-tab", "--focus"])).trim().to_owned();
    let (verb, args) = app.join().unwrap();
    assert_eq!(verb, "focus");
    assert_eq!(args, serde_json::json!({"argv": ["--pane", pane]}));
}

/// The app's usage error (its `zetty` exits 2) is this command's too.
#[test]
fn an_app_usage_error_exits_2() {
    let s = plain();
    let app = stand_in_app(
        &s,
        ("", Some("unknown flag --nope"), Some(2)),
        Duration::ZERO,
    );
    let o = s.run(&["tiles", "--nope"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("unknown flag --nope"),
        "{o:?}"
    );
    app.join().unwrap();
}

/// `zetty config` takes everything after the key as the value, `-h`
/// included: only a help flag before the key asks for help.
#[test]
fn config_keeps_a_help_flag_after_the_key_in_the_value() {
    let s = plain();
    let app = stand_in_app(
        &s,
        ("web: agent.claude = claude -h\n", None, None),
        Duration::ZERO,
    );
    let o = s.run(&[
        "config",
        "set",
        "--project",
        "web",
        "agent.claude",
        "claude",
        "-h",
    ]);
    assert_eq!(ok(o), "web: agent.claude = claude -h\n");
    let (verb, args) = app.join().unwrap();
    assert_eq!(verb, "config");
    assert_eq!(
        args["argv"],
        serde_json::json!(["set", "--project", "web", "agent.claude", "claude", "-h"])
    );
    for asks in [
        &["config", "--help"][..],
        &["config", "set", "--project", "web", "-h"],
    ] {
        let o = s.run(asks);
        assert!(
            stdout(&o).contains("Usage: zetty-rs config"),
            "{asks:?}: {o:?}"
        );
    }
}

#[test]
fn forwards_move_to_the_app() {
    let s = plain();
    let app = stand_in_app(&s, ("moved api to mini\n", None, None), Duration::ZERO);
    let o = s
        .cli()
        .env("ZETTY_PANE", "0a1b2c3d")
        .args(["move", "api", "--to", "mini", "--json"])
        .output()
        .unwrap();
    assert_eq!(ok(o), "moved api to mini\n");
    let (verb, args) = app.join().unwrap();
    assert_eq!(verb, "move");
    assert_eq!(
        args["argv"],
        serde_json::json!(["api", "--to", "mini", "--json"])
    );
    assert_eq!(args["pane"], "0a1b2c3d");
}

/// A verb that fails but printed its answer (`move --json` refused or
/// uncertain) keeps both: the answer on stdout, its exit status.
#[test]
fn a_failed_verb_keeps_its_output_and_status() {
    let s = plain();
    let app = stand_in_app(
        &s,
        (
            "{\"outcome\":\"uncertain\"}\n",
            Some("may have moved; check mini"),
            Some(3),
        ),
        Duration::ZERO,
    );
    let o = s.run(&["move", "api", "--to", "mini", "--json"]);
    app.join().unwrap();
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "{\"outcome\":\"uncertain\"}\n"
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("may have moved; check mini"));
}
