//! `zc_connect_ssh`: a server reached over SSH (`zettyd relay` there), as
//! the app polls the hosts named in `zetty-server-ssh-hosts`.

mod common;

use std::path::PathBuf;
use std::ptr;
use std::time::{Duration, Instant};

use common::{Server, connect, cstr, private_dir, request, take};
use zetty_client::*;

/// A stand-in `ssh` for `s`: records its arguments and pid, fails like ssh
/// for the host `nowhere`, stands for a box with no server running for
/// `gone` (the relay's exit 3, ssh a moment later), and otherwise runs `zettyd relay` against `s`.
struct FakeSsh {
    dir: tempfile::TempDir,
}

/// Writes an executable from another process: written here, it is open for
/// writing in any test's child forked meanwhile, until that child's exec,
/// and running it then fails with ETXTBSY (Linux).
fn write_program(path: &std::path::Path, script: &str) {
    use std::io::Write;
    let mut sh = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(sh.wait().unwrap().success());
}

impl FakeSsh {
    fn new(s: &Server) -> FakeSsh {
        let dir = private_dir("zss");
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$@\" > '{args}'\n\
             echo $$ > '{pid}'\n\
             while [ \"$1\" != -- ]; do shift; done\n\
             [ \"$2\" = nowhere ] && {{ echo 'ssh: Could not resolve hostname nowhere' >&2; exit 255; }}\n\
             [ \"$2\" = mute ] && exit 1\n\
             [ \"$2\" = slow ] && sleep 3\n\
             [ \"$2\" = gone ] && {{ exec 0<&- 1>&-; sleep 0.5; exit 3; }}\n\
             ZETTY_SERVER_DIR='{server}' exec '{zettyd}' relay\n",
            args = dir.path().join("args").display(),
            pid = dir.path().join("pid").display(),
            server = s.dir.path().display(),
            zettyd = common::sibling("zettyd").display(),
        );
        write_program(&dir.path().join("ssh"), &script);
        FakeSsh { dir }
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("ssh")
    }

    fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("args"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn pid(&self) -> Option<i32> {
        std::fs::read_to_string(self.dir.path().join("pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
}

fn over(fake: &FakeSsh, host: &str) -> Result<*mut ZcConn, String> {
    connect_ssh_with(&fake.program(), host, "t", Duration::from_secs(5))
        .map(|c| Box::into_raw(Box::new(c)))
        .map_err(|(why, _)| why)
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn a_server_is_reached_over_ssh() {
    let s = Server::start();
    let direct = connect(&s.socket()).unwrap();
    let edit = r#"{"type":"edit","edit":{"type":"new_project","name":"far-away","root":"/tmp","preserve":true}}"#;
    assert_eq!(request(direct, edit).unwrap()["type"], "edited");
    unsafe { zc_close(direct) };

    let fake = FakeSsh::new(&s);
    let conn = over(&fake, "me@box").unwrap();
    let ws = request(conn, r#"{"type":"get_workspace"}"#).unwrap();
    assert!(ws.to_string().contains("far-away"), "{ws}");
    unsafe { zc_close(conn) };
}

#[test]
fn polls_never_prompt() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let conn = over(&fake, "box").unwrap();
    unsafe { zc_close(conn) };
    let args = fake.args();
    assert_eq!(args.first().map(String::as_str), Some("-T"), "{args:?}");
    let at = |s: &str| args.iter().position(|a| a == s);
    let batch = at("BatchMode=yes").expect("BatchMode");
    assert_eq!(args[batch - 1], "-o", "{args:?}");
    assert!(
        args.iter().any(|a| a.starts_with("ConnectTimeout=")),
        "{args:?}"
    );
    let dashes = at("--").expect("-- before the host");
    assert_eq!(args[dashes + 1], "box", "{args:?}");
    assert_eq!(
        args.last().map(String::as_str),
        Some(zetty_proto::client::SSH_RELAY),
        "{args:?}"
    );
}

#[test]
fn an_unreachable_host_is_named() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let why = over(&fake, "nowhere").unwrap_err();
    assert!(why.contains("nowhere"), "{why}");
    assert!(why.contains("ssh could not connect"), "{why}");
}

// A login slower than a request's timeout (a jump host, a busy box) is
// still a login: the hello waits on ssh's own connect timeout as well.
#[test]
fn a_slow_login_is_waited_for() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let conn = connect_ssh_with(&fake.program(), "slow", "t", Duration::from_secs(1))
        .unwrap_or_else(|(why, _)| panic!("{why}"));
    let args = fake.args();
    assert!(args.iter().any(|a| a == "ConnectTimeout=10"), "{args:?}");
    drop(conn);
}

#[test]
fn a_box_with_no_server_running_says_so() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let why = over(&fake, "gone").unwrap_err();
    assert!(why.contains("zettyd is not running there"), "{why}");
}

#[test]
fn a_failed_login_names_the_host_once() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let why = over(&fake, "mute").unwrap_err();
    assert_eq!(why.matches("cannot reach ssh:mute").count(), 1, "{why}");
}

#[test]
fn a_host_that_reads_as_an_option_is_refused() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    for host in ["-oProxyCommand=touch /tmp/x", "", "a b", "box;id"] {
        let why = over(&fake, host).unwrap_err();
        assert!(why.contains("not an ssh host"), "{host}: {why}");
    }
    assert!(fake.pid().is_none(), "ssh ran");

    // The C entry point checks the same way, without running ssh.
    let mut error = ptr::null_mut();
    let conn = unsafe {
        zc_connect_ssh(
            cstr("-oProxyCommand=x").as_ptr(),
            cstr("t").as_ptr(),
            0,
            ptr::null_mut(),
            &mut error,
        )
    };
    assert!(conn.is_null());
    assert!(take(error).contains("not an ssh host"));
}

#[test]
fn closing_ends_ssh() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let conn = over(&fake, "box").unwrap();
    let pid = fake.pid().expect("ssh ran");
    assert!(alive(pid));
    unsafe { zc_close(conn) };
    let deadline = Instant::now() + Duration::from_secs(2);
    while alive(pid) {
        assert!(Instant::now() < deadline, "ssh outlived its connection");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A connection that fails after ssh started (here the handle's timeout is
/// refused; in life, out of file descriptors) ends that ssh and reaps it.
#[test]
fn a_failure_after_ssh_started_ends_it() {
    let s = Server::start();
    let fake = FakeSsh::new(&s);
    let made = connect_ssh_with(&fake.program(), "box", "t", Duration::ZERO);
    assert!(made.is_err());
    let pid = fake.pid().expect("ssh ran");
    let start = Instant::now();
    while alive(pid) && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(pid), "the ssh was left running (or unreaped)");
}
