//! Verbs only the Zetty app can carry out, `attach` by pane, and the
//! `remote` verbs.

mod common;

use std::io::{Read, Write};
use std::process::{Child, Stdio};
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
        &["quit"],
        &["new-space", "Client Acme", "--color", "sky"],
        &["rename-space", "A", "B"],
        &["remove-space", "A"],
        &["move-to-space", "api", "A"],
        &["scratch"],
        &["scratch-clear", "--force"],
        &["handoff", "--pane", "ab12"],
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
fn help_after_a_window_verbs_arguments_stays_here() {
    let s = plain();
    for (verb, args) in [
        ("focus", &["--pane", "ab12", "--help"][..]),
        ("quit", &["--force", "-h"]),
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
