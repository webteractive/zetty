mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Server, alive, holder_exe, server_dir};
use zetty_proto::{CreateSession, ErrorCode, Frame, Msg, SessionInfo};
use zettyd::client::Conn;

const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

fn create(conn: &mut Conn, name: Option<&str>, script: &str) -> Msg {
    conn.request(Msg::Create(CreateSession {
        name: name.map(str::to_owned),
        cwd: "/tmp".into(),
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: vec![],
        cols: 0,
        rows: 0,
    }))
    .unwrap()
}

fn created(conn: &mut Conn, name: Option<&str>, script: &str) -> SessionInfo {
    match create(conn, name, script) {
        Msg::Created(info) => *info,
        other => panic!("not created: {other:?}"),
    }
}

fn list(conn: &mut Conn) -> Vec<SessionInfo> {
    match conn.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions,
        other => panic!("not a list: {other:?}"),
    }
}

fn capture_until(conn: &mut Conn, name: &str, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let msg = Msg::To {
            name: name.into(),
            msg: Box::new(Msg::Capture { vt: false }),
        };
        match conn.request(msg).unwrap() {
            Msg::Captured { text } if text.contains(what) => return,
            Msg::Captured { .. } => {}
            other => panic!("not a capture: {other:?}"),
        }
        assert!(Instant::now() < deadline, "never captured {what:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn create_list_capture_kill() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let mut c = s.conn();
    let info = created(&mut c, None, "echo hi; sleep 60");
    assert!(
        info.name.starts_with("s-") && info.name.len() == 10,
        "{}",
        info.name
    );
    assert_eq!((info.cols, info.rows), (80, 24));
    assert_eq!(
        list(&mut c).iter().map(|i| &i.name).collect::<Vec<_>>(),
        [&info.name]
    );
    capture_until(&mut c, &info.name, "hi");
    let reply = c
        .request(Msg::To {
            name: info.name.clone(),
            msg: Box::new(Msg::Kill),
        })
        .unwrap();
    assert!(matches!(reply, Msg::Exited { .. }), "{reply:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !list(&mut c).is_empty() {
        assert!(Instant::now() < deadline, "session still listed");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sessions_survive_the_supervisor_being_killed() {
    let tmp = server_dir();
    let mut s = Server::start(tmp.path());
    let info = created(&mut s.conn(), Some("keep"), "echo hi; sleep 60");
    s.kill();
    let s2 = Server::start(tmp.path());
    let mut c = s2.conn();
    let listed = list(&mut c);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].holder_pid, info.holder_pid);
    capture_until(&mut c, "keep", "hi");
    drop(s);
}

#[test]
fn an_attach_keeps_working_while_the_supervisor_restarts() {
    let tmp = server_dir();
    let mut s = Server::start(tmp.path());
    let mut c = s.conn();
    created(&mut c, Some("cat"), "exec cat");
    let socket = match c.request(Msg::Resolve { name: "cat".into() }).unwrap() {
        Msg::Resolved { socket } => socket,
        other => panic!("not resolved: {other:?}"),
    };
    assert!(Path::new(&socket).is_absolute());
    let mut a = Conn::connect(Path::new(&socket), "test").unwrap();
    assert!(matches!(
        a.request(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true
        })
        .unwrap(),
        Msg::Attached { .. }
    ));
    s.kill();
    a.send(&Frame::Input(b"xyzzy\r".to_vec())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = String::new();
    while !seen.contains("xyzzy") {
        assert!(Instant::now() < deadline, "no echo; saw {seen:?}");
        if let Some(Frame::Output(b)) = a.recv().unwrap() {
            seen.push_str(&String::from_utf8_lossy(&b));
        }
    }
}

#[test]
fn leftovers_of_a_dead_holder_are_swept() {
    let tmp = server_dir();
    let mut s = Server::start(tmp.path());
    let info = created(&mut s.conn(), Some("dead"), "sleep 60");
    unsafe {
        libc::kill(info.holder_pid, libc::SIGKILL);
        libc::kill(-info.child_pid, libc::SIGKILL);
    }
    while alive(info.holder_pid) {
        std::thread::sleep(Duration::from_millis(20));
    }
    s.kill();
    let holders = tmp.path().join("holders");
    assert!(holders.join("dead.sock").exists() && holders.join("dead.json").exists());
    let s2 = Server::start(tmp.path());
    assert!(!holders.join("dead.sock").exists() && !holders.join("dead.json").exists());
    created(&mut s2.conn(), Some("dead"), "sleep 60");
}

#[test]
fn a_second_supervisor_is_refused() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let out = Command::new(ZETTYD)
        .args(["serve", "--holder"])
        .arg(holder_exe())
        .env("ZETTY_SERVER_DIR", tmp.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(&format!("already running (pid {})", s.child.id())),
        "{err}"
    );
}

#[test]
fn bad_and_duplicate_names_are_refused() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let mut c = s.conn();
    assert!(matches!(
        create(&mut c, Some("../x"), "sleep 60"),
        Msg::Error {
            code: ErrorCode::BadName,
            ..
        }
    ));
    created(&mut c, Some("twice"), "sleep 60");
    assert!(matches!(
        create(&mut c, Some("twice"), "sleep 60"),
        Msg::Error {
            code: ErrorCode::Exists,
            ..
        }
    ));
    let gone = c
        .request(Msg::To {
            name: "nope".into(),
            msg: Box::new(Msg::Info),
        })
        .unwrap();
    assert!(
        matches!(
            gone,
            Msg::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ),
        "{gone:?}"
    );
}

#[test]
fn too_long_a_socket_path_is_a_clear_error() {
    let dir = format!("/tmp/{}", "d".repeat(115));
    let out = Command::new(ZETTYD)
        .args(["serve", "--holder"])
        .arg(holder_exe())
        .env("ZETTY_SERVER_DIR", &dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&dir), "{err}");
    assert!(!Path::new(&dir).exists(), "created the directory anyway");
}

fn signal(pid: i32, sig: i32) {
    unsafe {
        libc::kill(pid, sig);
    }
}

#[test]
fn a_stopped_holder_survives_a_supervisor_restart() {
    // A holder that cannot answer the start-up scan in time is not gone:
    // its files stay and the session stays reachable once it answers again.
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let info = created(&mut s.conn(), Some("paused"), "sleep 100");
    signal(info.holder_pid, libc::SIGSTOP);
    s.kill();
    let t = Instant::now();
    let s = Server::start(dir.path());
    assert!(
        t.elapsed() < Duration::from_secs(4),
        "start-up took {:?}",
        t.elapsed()
    );
    let holders = dir.path().join("holders");
    assert!(holders.join("paused.sock").exists() && holders.join("paused.json").exists());
    signal(info.holder_pid, libc::SIGCONT);
    let mut c = s.conn();
    match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => assert!(sessions.iter().any(|x| x.name == "paused")),
        other => panic!("{other:?}"),
    }
    let to = Msg::To {
        name: "paused".into(),
        msg: Box::new(Msg::Info),
    };
    assert!(matches!(c.request(to).unwrap(), Msg::InfoReply(_)));
}

#[test]
fn a_holder_that_is_slow_to_answer_is_not_forgotten() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let info = created(&mut c, Some("slow"), "sleep 100");
    signal(info.holder_pid, libc::SIGSTOP);
    let to = Msg::To {
        name: "slow".into(),
        msg: Box::new(Msg::Info),
    };
    match c.request(to.clone()).unwrap() {
        Msg::Error { code, .. } => {
            assert_eq!(code, ErrorCode::Internal, "a timeout is not 'ended'")
        }
        other => panic!("{other:?}"),
    }
    signal(info.holder_pid, libc::SIGCONT);
    match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => {
            assert!(sessions.iter().any(|x| x.name == "slow"), "forgotten")
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(c.request(to).unwrap(), Msg::InfoReply(_)));
}

#[test]
fn a_dead_holder_whose_pid_was_reused_is_swept() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let info = created(&mut s.conn(), Some("ghost"), "sleep 100");
    s.kill();
    // The holder dies hard and leaves its files; its pid now belongs to
    // another live process (a sleep stands in for it).
    signal(-info.child_pid, libc::SIGKILL);
    signal(info.holder_pid, libc::SIGKILL);
    let deadline = Instant::now() + Duration::from_secs(5);
    while common::alive(info.holder_pid) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let meta = dir.path().join("holders/ghost.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
    let mut stand_in = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    v["holder_pid"] = serde_json::json!(stand_in.id());
    std::fs::write(&meta, serde_json::to_vec(&v).unwrap()).unwrap();
    let s = Server::start(dir.path());
    let listed = list(&mut s.conn()).iter().any(|x| x.name == "ghost");
    let _ = stand_in.kill();
    let _ = stand_in.wait();
    assert!(
        !listed,
        "a refused socket is a dead holder, whoever has its pid now"
    );
    assert!(!meta.exists());
}

/// The process's state letter from `ps`, or none once it is gone.
fn ps_state(pid: i32) -> Option<String> {
    let out = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

#[test]
fn an_ended_holder_is_not_left_a_zombie() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let info = created(&mut c, Some("brief"), "sleep 0.3");
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match ps_state(info.holder_pid) {
            None => break,
            Some(st) => assert!(
                Instant::now() < deadline,
                "holder {} still {st}",
                info.holder_pid
            ),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// CPU seconds a process has used, from ps (mm:ss.cc on macOS, hh:mm:ss on Linux).
fn cpu_seconds(pid: u32) -> f64 {
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout)
        .trim()
        .replace('-', ":");
    s.split(':').fold(0.0, |acc, part| {
        acc * 60.0 + part.parse::<f64>().unwrap_or(0.0)
    })
}

#[test]
fn a_supervisor_out_of_descriptors_does_not_spin_on_waiting_connections() {
    // At its descriptor limit zettyd cannot accept the connections waiting
    // on its socket; retrying at once would spin. (Linux leaves a
    // connection it could not accept in the queue; macOS drops it.)
    let tmp = server_dir();
    let s = Server::start_limited(tmp.path(), &[], Some(128));
    // More than it can take. A full listen queue refuses a connection
    // until zettyd has taken more off it (slow under a loaded parallel
    // run), so a refused one is tried again for a while.
    let deadline = Instant::now() + Duration::from_secs(20);
    let waiting: Vec<std::os::unix::net::UnixStream> = (0..200)
        .map(|i| {
            loop {
                match std::os::unix::net::UnixStream::connect(s.socket()) {
                    Ok(c) => break c,
                    Err(e)
                        if Instant::now() < deadline
                            && matches!(
                                e.kind(),
                                std::io::ErrorKind::ConnectionRefused
                                    | std::io::ErrorKind::WouldBlock
                            ) =>
                    {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) => panic!("connection {i} still refused: {e}"),
                }
            }
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    let before = cpu_seconds(s.pid());
    std::thread::sleep(Duration::from_secs(3));
    let used = cpu_seconds(s.pid()) - before;
    assert!(
        used < 1.0,
        "zettyd used {used:.2}s of CPU in 3s with connections it cannot accept"
    );
    drop(waiting);
}

#[test]
fn creates_racing_for_one_name_start_one_holder() {
    // Every racer that is told Created owns a holder; two Createds for one
    // name would leave one of them running with nobody to reach it.
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    for round in 0..5 {
        let name = format!("race{round}");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let racers: Vec<_> = (0..6)
            .map(|_| {
                let (mut c, barrier, name) = (s.conn(), barrier.clone(), name.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    create(&mut c, Some(&name), "sleep 60")
                })
            })
            .collect();
        let replies: Vec<Msg> = racers.into_iter().map(|t| t.join().unwrap()).collect();
        let created: Vec<&Msg> = replies
            .iter()
            .filter(|m| matches!(m, Msg::Created(_)))
            .collect();
        assert_eq!(created.len(), 1, "round {round}: {replies:?}");
        for m in &replies {
            assert!(
                matches!(
                    m,
                    Msg::Created(_)
                        | Msg::Error {
                            code: ErrorCode::Exists,
                            ..
                        }
                ),
                "round {round}: {m:?}"
            );
        }
    }
}

/// Raises this process's descriptor limit to `n` if it is lower (zettyd,
/// started after, inherits it).
fn at_least_descriptors(n: u64) {
    unsafe {
        let mut lim: libc::rlimit = std::mem::zeroed();
        libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim);
        if (lim.rlim_cur as u64) < n {
            lim.rlim_cur = (n as libc::rlim_t).min(lim.rlim_max);
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[test]
fn local_connections_past_the_cap_are_closed_until_one_ends() {
    at_least_descriptors(4096);
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    // Idle, never saying hello: each still holds a slot.
    // One at a time past a full listen queue (macOS keeps 128).
    let connect = || loop {
        match std::os::unix::net::UnixStream::connect(s.socket()) {
            Ok(c) => return c,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("{e}"),
        }
    };
    let idle: Vec<std::os::unix::net::UnixStream> =
        (0..zettyd::api::MAX_LOCAL).map(|_| connect()).collect();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        Conn::connect(&s.socket(), "test").is_err(),
        "a connection past the cap was served"
    );
    drop(idle);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Conn::connect(&s.socket(), "test").is_err() {
        assert!(Instant::now() < deadline, "no slot came free");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The login shell the password database names for this user.
fn passwd_shell() -> String {
    // SAFETY: read at once, on this thread.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        assert!(!pw.is_null());
        std::ffi::CStr::from_ptr((*pw).pw_shell)
            .to_string_lossy()
            .into_owned()
    }
}

#[test]
fn a_session_with_no_command_runs_the_login_shell_from_the_password_database() {
    // launchd and systemd give a service no SHELL.
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("SHELL", "")]);
    let info = match s
        .conn()
        .request(Msg::Create(CreateSession {
            name: None,
            cwd: "/tmp".into(),
            command: vec![],
            env: vec![],
            cols: 0,
            rows: 0,
        }))
        .unwrap()
    {
        Msg::Created(info) => *info,
        other => panic!("not created: {other:?}"),
    };
    assert_eq!(info.command, [passwd_shell(), "-l".to_owned()]);
}

/// The list gives a session's size now, not the size it started at: a
/// client resizes it through its holder, which zettyd never sees.
#[test]
fn the_list_gives_a_resized_sessions_size() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let mut c = s.conn();
    created(&mut c, Some("sized"), "exec cat");
    let socket = match c
        .request(Msg::Resolve {
            name: "sized".into(),
        })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("not resolved: {other:?}"),
    };
    let mut a = Conn::connect(Path::new(&socket), "test").unwrap();
    assert!(matches!(
        a.request(Msg::Attach {
            cols: 184,
            rows: 50,
            shown: true
        })
        .unwrap(),
        Msg::Attached { .. }
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let listed = list(&mut c);
        if (listed[0].cols, listed[0].rows) == (184, 50) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "listed {}x{}",
            listed[0].cols,
            listed[0].rows
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A process's command line as any user on the machine can read it (`ps`).
fn command_line(pid: i32) -> String {
    let out = Command::new("ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_panes_environment_stays_off_the_holders_command_line() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let mut c = s.conn();
    let reply = c
        .request(Msg::Create(CreateSession {
            name: Some("envs".into()),
            cwd: "/tmp".into(),
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo \"got:$PANE_TOKEN:${ZETTY_HOLDER_ENV-none}\"; sleep 60".into(),
            ],
            env: vec![("PANE_TOKEN".into(), "tok-8125".into())],
            cols: 0,
            rows: 0,
        }))
        .unwrap();
    let Msg::Created(info) = reply else {
        panic!("not created: {reply:?}")
    };
    // The program still gets it, and nothing of how it was passed.
    capture_until(&mut c, "envs", "got:tok-8125:none");
    let line = command_line(info.holder_pid);
    assert!(line.contains("zetty-holder"), "{line}");
    assert!(!line.contains("tok-8125"), "{line}");
    assert!(!line.contains("--env"), "{line}");
}

/// A kill's answer forgets the session it killed, not one started under
/// the same name meanwhile (a pane's session made again at once).
#[test]
fn a_kill_forgets_only_the_session_it_killed() {
    let tmp = server_dir();
    let s = Server::start_env(tmp.path(), &[("ZETTY_TEST_KILL_PAUSE_MS", "1500")]);
    let mut c = s.conn();
    created(&mut c, Some("again"), "sleep 60");
    let mut killer = s.conn();
    let kill = std::thread::spawn(move || {
        killer
            .request(Msg::To {
                name: "again".into(),
                msg: Box::new(Msg::Kill),
            })
            .unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while list(&mut c).iter().any(|i| i.name == "again") {
        assert!(
            Instant::now() < deadline,
            "the killed session is still listed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let new = created(&mut c, Some("again"), "sleep 60");
    assert!(matches!(kill.join().unwrap(), Msg::Exited { .. }));
    let listed = list(&mut c);
    assert!(
        listed
            .iter()
            .any(|i| i.name == "again" && i.holder_pid == new.holder_pid),
        "{listed:?}"
    );
}

/// No answer is not proof a holder is gone: a pane closed while its holder
/// is stopped stays listed while it lives, so a wake of that pane does not
/// start a second holder over its socket.
#[test]
fn a_kill_that_times_out_keeps_the_holder_listed() {
    let tmp = server_dir();
    let s = Server::start(tmp.path());
    let mut c = s.conn();
    let edit = |c: &mut Conn, e: serde_json::Value| match c.request(Msg::Edit { edit: e }).unwrap()
    {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    };
    let project = edit(
        &mut c,
        serde_json::json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let tab = edit(
        &mut c,
        serde_json::json!({"type": "new_tab", "project": project["project"], "cwd": "/tmp", "owner": "server"}),
    );
    let pane = tab["created"][0]["id"].as_str().unwrap().to_owned();
    let session = tab["created"][0]["session"].as_str().unwrap().to_owned();
    let pid = list(&mut c)
        .into_iter()
        .find(|i| i.name == session)
        .unwrap()
        .holder_pid;
    let signal = |sig: &str| {
        Command::new("kill")
            .args([sig, &pid.to_string()])
            .status()
            .unwrap()
    };
    signal("-STOP");
    edit(
        &mut c,
        serde_json::json!({"type": "close_pane", "pane": pane}),
    );
    // Past the kill's 8 s.
    std::thread::sleep(Duration::from_secs(10));
    let listed = list(&mut c).iter().any(|i| i.name == session);
    signal("-CONT");
    signal("-KILL");
    assert!(listed, "a stopped holder was forgotten while it ran");
}

/// Fills the listen queue of the socket at `path` with connections closed
/// before they are accepted, each made without blocking.
fn fill_queue(path: &Path) {
    for _ in 0..65536 {
        // SAFETY: a fresh socket of ours, closed before the next.
        let connected = unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            let mut addr: libc::sockaddr_un = std::mem::zeroed();
            addr.sun_family = libc::AF_UNIX as _;
            for (i, b) in path.as_os_str().as_encoded_bytes().iter().enumerate() {
                addr.sun_path[i] = *b as _;
            }
            let r = libc::connect(
                fd,
                (&raw const addr).cast(),
                std::mem::size_of::<libc::sockaddr_un>() as _,
            );
            libc::close(fd);
            r == 0
        };
        if !connected {
            return;
        }
    }
    panic!("the queue never filled");
}

/// A holder that stops accepting (stopped, wedged) fills its queue with the
/// connections its callers gave up on, and a full queue refuses the next
/// one as a missing listener does: that is not proof it is gone, so a
/// restarted server keeps it, files and all, and it answers once resumed.
#[test]
fn a_stopped_holder_with_a_full_queue_is_kept() {
    let tmp = server_dir();
    let mut s = Server::start(tmp.path());
    let info = created(&mut s.conn(), Some("full"), "sleep 60");
    let sock = tmp.path().join("holders/full.sock");
    assert!(sock.exists(), "{}", sock.display());
    let signal = |sig: &str| {
        Command::new("kill")
            .args([sig, &info.holder_pid.to_string()])
            .status()
            .unwrap()
    };
    signal("-STOP");
    fill_queue(&sock);
    s.kill();
    let s2 = Server::start(tmp.path());
    signal("-CONT");
    let mut c = s2.conn();
    let listed = list(&mut c).iter().any(|i| i.name == "full");
    let kept = sock.exists();
    let _ = signal("-KILL");
    assert!(listed && kept, "listed {listed}, socket kept {kept}");
}
