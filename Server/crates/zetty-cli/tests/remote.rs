//! `--server`: the same verbs against another machine's server, over SSH
//! (a fake `ssh` that runs this machine's `zettyd relay`) or a tailnet peer
//! (the loopback stand-in, debug builds).

mod common;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;

/// A directory holding a fake `ssh`: `ssh -T <host> … zettyd relay`
/// runs this machine's relay; host `nowhere` cannot be resolved, and
/// `gone` has no server running (the relay's exit 3, ssh a moment later).
fn fake_ssh() -> tempfile::TempDir {
    let dir = private_dir("zs");
    let script = format!(
        "#!/bin/sh\n\
         host=$2\n\
         case \"$*\" in *\"exec zettyd relay'\") ;; *) echo \"fake ssh: unexpected $*\" >&2; exit 64 ;; esac\n\
         [ \"$host\" = nowhere ] && {{ echo 'ssh: Could not resolve hostname nowhere' >&2; exit 255; }}\n\
         [ \"$host\" = gone ] && {{ exec 0<&- 1>&-; sleep 0.5; exit 3; }}\n\
         exec '{}' relay\n",
        sibling("zettyd").display()
    );
    let path = dir.path().join("ssh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn with_ssh(s: &Server, ssh: &Path, server: &str) -> Command {
    let mut c = s.cli();
    let path = format!(
        "{}:{}",
        ssh.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    c.env("PATH", path).args(["--server", server]);
    c
}

fn new_session(s: &Server, name: &str) {
    ok(s.run(&["session", "new", "--name", name, "--", "sh"]));
}

#[test]
fn list_over_ssh() {
    let s = Server::start();
    new_session(&s, "far");
    let ssh = fake_ssh();
    let out = ok(with_ssh(&s, ssh.path(), "ssh:box")
        .args(["session", "list", "--json"])
        .output()
        .unwrap());
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["sessions"][0]["name"], "far", "{out}");
}

#[test]
fn attach_over_ssh_types_and_reads() {
    let s = Server::start();
    new_session(&s, "far");
    let ssh = fake_ssh();
    let mut child = with_ssh(&s, ssh.path(), "ssh:box")
        .args(["session", "attach", "far"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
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
    stdin.write_all(b"echo over-ssh-$((6*7))\r").unwrap();
    let mut seen = String::new();
    while !seen.contains("over-ssh-42") {
        seen.push_str(&rx.recv_timeout(Duration::from_secs(10)).expect(&seen));
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn list_on_a_tailnet_peer() {
    let net = private_dir("zn");
    let node = |host: &str| {
        serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "linux",
                           "user_id": 7, "tags": [], "addresses": [], "online": true})
    };
    let whois =
        serde_json::json!({"192.0.2.10": node("zetty-one"), "192.0.2.11": node("zetty-two")});
    std::fs::write(net.path().join("whois.json"), whois.to_string()).unwrap();
    let n = net.path().display().to_string();
    let env = |me: &'static str| {
        [
            ("ZETTY_TEST_TAILNET", n.clone()),
            ("ZETTY_TEST_TAILNET_ME", me.to_owned()),
        ]
    };
    let start = |me| {
        let e = env(me);
        Server::start_env(&[(e[0].0, e[0].1.as_str()), (e[1].0, e[1].1.as_str())])
    };
    let one = start("192.0.2.10");
    let two = start("192.0.2.11");
    new_session(&two, "on-two");
    let listener: PathBuf = net.path().join("192.0.2.11-47392.sock");
    while !listener.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = ok(one.run(&["--server", "zetty-two", "session", "list", "--json"]));
    assert!(out.contains("on-two"), "{out}");
    let servers = ok(one.run(&["servers"]));
    assert!(
        servers.contains("zetty-two") && servers.contains("local"),
        "{servers}"
    );
}

#[test]
fn an_unreachable_server_is_named_in_the_error() {
    let s = Server::start();
    let ssh = fake_ssh();
    let failed = |o: Output, name: &str| {
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(o.status.code(), Some(3), "{err}");
        assert!(err.contains(name), "{err}");
    };
    failed(
        with_ssh(&s, ssh.path(), "ssh:nowhere")
            .args(["session", "list"])
            .output()
            .unwrap(),
        "ssh:nowhere",
    );
    failed(
        s.run(&["--server", "zetty-gone", "session", "list"]),
        "zetty-gone",
    );
}

#[test]
fn a_box_with_no_server_running_says_so() {
    let s = Server::start();
    let ssh = fake_ssh();
    let o = with_ssh(&s, ssh.path(), "ssh:gone")
        .args(["session", "list"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(3), "{err}");
    assert!(err.contains("zettyd is not running there"), "{err}");
}

#[test]
fn a_local_attach_survives_a_server_restart() {
    let mut s = Server::start();
    new_session(&s, "here");
    let mut child = s
        .cli()
        .args(["session", "attach", "here"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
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
    stdin.write_all(b"echo before-$((6*7))\r").unwrap();
    let mut seen = String::new();
    while !seen.contains("before-42") {
        seen.push_str(&rx.recv_timeout(Duration::from_secs(10)).expect(&seen));
    }
    s.child.kill().unwrap();
    s.child.wait().unwrap();
    stdin.write_all(b"echo after-$((6*7))\r").unwrap();
    while !seen.contains("after-42") {
        seen.push_str(&rx.recv_timeout(Duration::from_secs(10)).expect(&seen));
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_slow_peer_is_named_and_exits_3() {
    let (_net, one, _two) = tailnet_pair(&[("ZETTY_TEST_TAILNET_DIAL_SECS", "12")], true);
    let o = one.run(&["--server", "zetty-two", "session", "list"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(3), "{err}");
    assert!(err.contains("zetty-two"), "{err}");
}

#[test]
fn an_offline_peer_is_refused_at_once() {
    let (_net, one, _two) = tailnet_pair(&[], false);
    let started = std::time::Instant::now();
    let o = one.run(&["--server", "zetty-two", "session", "list"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(3), "{err}");
    assert!(
        err.contains("zetty-two") && err.contains("offline"),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_peers_name_cannot_write_escapes_to_the_terminal() {
    let net = private_dir("zn");
    let evil = "zetty-x\u{1b}]52;c;aGk=\u{7}\u{9b}31m";
    let node = |host: &str, user: i64| {
        serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "linux",
                           "user_id": user, "tags": [], "addresses": [], "online": true})
    };
    let whois =
        serde_json::json!({"192.0.2.10": node("zetty-one", 7), "192.0.2.16": node(evil, 8)});
    std::fs::write(net.path().join("whois.json"), whois.to_string()).unwrap();
    let n = net.path().display().to_string();
    let one = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", n.as_str()),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
    ]);
    let clean = |s: &str| !s.chars().any(|c| c.is_control() && c != '\n');
    let listed = ok(one.run(&["servers"]));
    assert!(listed.contains("zetty-x") && clean(&listed), "{listed:?}");
    let o = one.run(&["--server", "192.0.2.16", "session", "list"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("zetty-x") && clean(&err), "{err:?}");
}

#[test]
fn send_over_ssh() {
    let s = Server::start_env(&[("SHELL", "/bin/sh"), ("PS1", "$ ")]);
    let ssh = fake_ssh();
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    let mut edit =
        |e: serde_json::Value| match c.request(zetty_proto::Msg::Edit { edit: e }).unwrap() {
            zetty_proto::Msg::Edited { applied, .. } => applied,
            other => panic!("{other:?}"),
        };
    let a = edit(
        serde_json::json!({"type": "new_project", "name": "r", "root": "/tmp", "preserve": true}),
    );
    let p = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        serde_json::json!({"type": "new_tab", "project": p, "cwd": "/tmp", "owner": "server"}),
    );
    let pane = a["created"][0]["id"].as_str().unwrap()[..8].to_owned();
    ok(with_ssh(&s, ssh.path(), "ssh:box")
        .args(["send", "--pane", &pane, "echo", "over-ssh", "--enter"])
        .output()
        .unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let shown = stdout(
            &with_ssh(&s, ssh.path(), "ssh:box")
                .args(["capture", "--pane", &pane])
                .output()
                .unwrap(),
        );
        if shown.lines().any(|l| l.trim_end() == "over-ssh") {
            break;
        }
        assert!(Instant::now() < deadline, "{shown}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A fake `ssh` to a box set up by `install.sh`: the remote command runs
/// in `sh -c` with a bare PATH, as a non-interactive SSH command does, and
/// zettyd is only in `~/.local/bin`.
fn fake_ssh_to_a_fresh_install() -> (tempfile::TempDir, tempfile::TempDir) {
    fake_ssh_with_login_shell("/bin/sh")
}

/// The same, for a login whose shell is `shell` (ssh runs the command with
/// `<shell> -c`).
fn fake_ssh_with_login_shell(shell: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = private_dir("zs");
    let home = private_dir("zh");
    std::fs::create_dir_all(home.path().join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(sibling("zettyd"), home.path().join(".local/bin/zettyd")).unwrap();
    let script = format!(
        "#!/bin/sh\n\
         [ \"$1\" = -T ] && shift\n\
         shift\n\
         HOME='{}' PATH=/usr/bin:/bin exec {shell} -c \"$*\"\n",
        home.path().display()
    );
    let path = dir.path().join("ssh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, home)
}

#[test]
fn ssh_finds_zettyd_where_install_sh_puts_it() {
    let s = Server::start();
    new_session(&s, "far");
    let (ssh, _home) = fake_ssh_to_a_fresh_install();
    let out = ok(with_ssh(&s, ssh.path(), "ssh:box")
        .args(["session", "list", "--json"])
        .output()
        .unwrap());
    assert!(out.contains("\"far\""), "{out}");
}

#[test]
fn ssh_reaches_a_box_whose_login_shell_is_csh() {
    // csh reads `$PATH:` as a variable modifier, so the remote command
    // must keep its PATH change away from the login shell.
    if !Path::new("/bin/csh").exists() {
        eprintln!("no /bin/csh here; skipped");
        return;
    }
    let s = Server::start();
    new_session(&s, "far");
    let (ssh, _home) = fake_ssh_with_login_shell("/bin/csh");
    let out = ok(with_ssh(&s, ssh.path(), "ssh:box")
        .args(["session", "list", "--json"])
        .output()
        .unwrap());
    assert!(out.contains("\"far\""), "{out}");
}

/// A new session on another machine's server starts in its home there with
/// its login shell: this machine's folder and `$SHELL` may not exist there.
#[test]
fn a_session_on_another_machine_starts_in_its_home_with_its_shell() {
    let s = Server::start_env(&[("SHELL", "/bin/sh")]);
    let ssh = fake_ssh();
    let here = private_dir("zh");
    let out = ok(with_ssh(&s, ssh.path(), "ssh:box")
        .current_dir(here.path())
        .env("SHELL", "/nowhere/zsh")
        .args(["session", "new", "--name", "there", "--json"])
        .output()
        .unwrap());
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let home = s.dir.path().join("home");
    assert_eq!(v["cwd"], home.to_string_lossy().as_ref(), "{out}");
    assert_eq!(v["command"][0], "/bin/sh", "{out}");
}

/// `config` aimed at another machine never edits this machine's config
/// file: it goes to that server's app, which is not there to take it.
#[test]
fn config_for_another_server_never_edits_this_machines_file() {
    let s = Server::start();
    let ssh = fake_ssh();
    let out = with_ssh(&s, ssh.path(), "ssh:box")
        .env("HOME", s.home())
        .args(["config", "set", "hibernate-after", "1h"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let file = std::fs::read_to_string(s.config_file()).unwrap_or_default();
    assert!(!file.contains("hibernate-after = 3600"), "{file}");
}
