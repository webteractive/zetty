#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use std::sync::OnceLock;
use std::time::Duration;
use zettyd::client::Conn;

use zetty_proto::{Frame, Msg, SessionInfo, read_frame, write_frame};

/// The zetty-holder binary from this workspace's build, built if missing
/// (`cargo test -p zettyd` alone does not build another package's binary).
pub fn holder_exe() -> PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let deps = std::env::current_exe().unwrap();
        let exe = deps
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("zetty-holder");
        if !exe.exists() {
            let ok = std::process::Command::new(env!("CARGO"))
                .args(["build", "-q", "-p", "zetty-holder"])
                .status()
                .unwrap()
                .success();
            assert!(
                ok && exe.exists(),
                "could not build zetty-holder at {}",
                exe.display()
            );
        }
        exe
    })
    .clone()
}

pub fn holder_args(dir: &Path, name: &str, script: &str) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["--dir".into(), dir.into(), "--name".into(), name.into()];
    for s in [
        "--cwd", "/tmp", "--cols", "80", "--rows", "24", "--", "/bin/sh", "-c", script,
    ] {
        a.push(s.into());
    }
    a
}

/// Asks a holder for its info over its socket.
pub fn info(dir: &Path, name: &str) -> SessionInfo {
    let mut s = UnixStream::connect(dir.join(format!("{name}.sock"))).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for m in [
        Msg::Hello {
            min: 1,
            max: 1,
            client: "test".into(),
        },
        Msg::Info,
    ] {
        write_frame(&mut s, &Frame::Control(m)).unwrap();
    }
    loop {
        match read_frame(&mut s).unwrap() {
            Some(Frame::Control(Msg::InfoReply(i))) => return *i,
            Some(_) => {}
            None => panic!("holder closed without answering"),
        }
    }
}

pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

pub fn kill(pid: i32) {
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

pub const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

/// A private temp dir under /tmp (short enough for socket paths). A umask of
/// 002, Ubuntu's, leaves a new dir group-writable, which zettyd refuses.
pub fn private_dir(prefix: &str) -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    d
}

/// A short server directory: macOS's temp dir is too deep for socket paths.
pub fn server_dir() -> tempfile::TempDir {
    private_dir("zt")
}

/// What a real server or the pane these tests run in may have set, kept
/// from a test's zettyd: the state folder would load the real workspace
/// and start its panes, and the test hooks change how it behaves. A test
/// that wants one sets it again.
pub const NOT_INHERITED: [&str; 5] = [
    "ZETTY_STATE_DIR",
    "ZETTY_BOOT_ID",
    "ZETTY_CHECKPOINT_SECS",
    "ZETTY_OWNER_GRACE_SECS",
    "ZETTY_PROBE_SECS",
];

pub struct Server {
    pub child: Child,
    pub dir: PathBuf,
    _home: tempfile::TempDir,
}

impl Server {
    pub fn start(dir: &Path) -> Server {
        Server::start_env(dir, &[])
    }

    pub fn start_env(dir: &Path, env: &[(&str, &str)]) -> Server {
        Server::start_limited(dir, env, None)
    }

    /// `start_env`, with at most `nofile` descriptors open in zettyd.
    pub fn start_limited(dir: &Path, env: &[(&str, &str)], nofile: Option<u64>) -> Server {
        // Never the real home: hibernate reads agents' transcripts there.
        // Its own dir: creating one inside `dir` would make `dir` too,
        // group-writable under Ubuntu's umask, which zettyd refuses.
        let home = private_dir("zhome");
        let mut cmd = Command::new(ZETTYD);
        if let Some(n) = nofile {
            use std::os::unix::process::CommandExt;
            // SAFETY: setrlimit is async-signal-safe.
            unsafe {
                cmd.pre_exec(move || {
                    let lim = libc::rlimit {
                        rlim_cur: n as libc::rlim_t,
                        rlim_max: n as libc::rlim_t,
                    };
                    if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        for key in NOT_INHERITED {
            cmd.env_remove(key);
        }
        let child = cmd
            .args(["serve", "--holder"])
            .arg(holder_exe())
            .env("ZETTY_SERVER_DIR", dir)
            .env("HOME", home.path())
            // The test home's config file, never the user's (a test that
            // wants another sets it again).
            .env(
                "ZETTY_CONFIG_FILE",
                home.path().join(".config/zetty/config"),
            )
            .env("ZETTY_APP_SUPPORT_DIR", home.path().join("app-support"))
            .env_remove("XDG_CONFIG_HOME")
            // Pane sessions run $SHELL -l: keep the user's shell setup out.
            .env("SHELL", "/bin/sh")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let s = Server {
            child,
            dir: dir.to_owned(),
            _home: home,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(e) = Conn::connect(&s.socket(), "test") {
            assert!(
                Instant::now() < deadline,
                "zettyd did not start listening: {e}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        s
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("zettyd.sock")
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn conn(&self) -> Conn {
        Conn::connect(&self.socket(), "test").unwrap()
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
        // Holders outlive the supervisor by design; end this test's ones.
        if let Ok(entries) = std::fs::read_dir(self.dir.join("holders")) {
            for e in entries.flatten() {
                if let Ok(info) = serde_json::from_slice::<SessionInfo>(
                    &std::fs::read(e.path()).unwrap_or_default(),
                ) {
                    unsafe {
                        libc::kill(-info.child_pid, libc::SIGKILL);
                        libc::kill(info.holder_pid, libc::SIGKILL);
                    }
                }
            }
        }
    }
}

/// Makes `rel` under `dir` the way zettyd would: private, whatever the umask
/// (Ubuntu's leaves new directories group-writable, which zettyd refuses).
pub fn private_dirs(dir: &Path, rel: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let target = dir.join(rel);
    std::fs::create_dir_all(&target).unwrap();
    let mut p = target.clone();
    while p != dir {
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p.pop();
    }
    target
}

/// A shell whose PATH starts with fake `claude` and `codex` harnesses, so no
/// real one ever runs in a test. Both are perl scripts, so the program in
/// front reads as the harness (argv: perl, then the script). The fake
/// claude prints how it was called and waits (ending on SIGTERM unless
/// `ignores_term`); the fake codex quits only on "/quit" and Enter arriving
/// as two writes, and treats one write holding both as a paste. The shell
/// skips login profiles (macOS's path_helper would put system folders first).
pub fn fake_harness(dir: &Path, ignores_term: bool) -> String {
    fake_harness_rc(dir, ignores_term, None)
}

/// `fake_harness`, with `rc` run by the interactive shell as it starts.
pub fn fake_harness_rc(dir: &Path, ignores_term: bool, rc: Option<&str>) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = private_dirs(dir, "fakebin");
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        format!(
            "#!/usr/bin/perl\n$| = 1;\n{}print \"fake-claude args=@ARGV cfg=\" . (exists $ENV{{CLAUDE_CONFIG_DIR}} ? $ENV{{CLAUDE_CONFIG_DIR}} : \"unset\") . \".\\n\";\nbinmode STDOUT, ':utf8';\nprint \"{rule}\\n\\x{{276f}} \\n{rule}\\n\";\nsleep {secs};\n",
            if ignores_term { "$SIG{TERM} = 'IGNORE';\n" } else { "" },
            rule = "\\x{2500}".repeat(24),
            // One that will not quit outlasts the 30 seconds it is given.
            secs = if ignores_term { 90 } else { 30 },
        ),
    )
    .unwrap();
    let codex = bin.join("codex");
    std::fs::write(
        &codex,
        concat!(
            "#!/usr/bin/perl\n$| = 1;\n",
            "print \"fake-codex args=@ARGV cfg=\" . (exists $ENV{CODEX_HOME} ? $ENV{CODEX_HOME} : \"unset\") . \".\\n\";\n",
            "binmode STDOUT, ':utf8';\nprint \"\\x{203a} \";\n",
            "system('stty raw -echo');\nmy $q = 0;\n",
            "while (sysread(STDIN, my $c, 256)) {\n",
            "  if ($c eq '/quit') { $q = 1 }\n",
            "  elsif ($c eq \"\\r\" && $q) { system('stty sane'); exit 0 }\n",
            "  else { print \"[pasted]\" if $c =~ /quit/; $q = 0 }\n",
            "}\n"
        ),
    )
    .unwrap();
    let mut shell_text = format!("#!/bin/sh\nPATH='{}':$PATH\nexport PATH\n", bin.display());
    if let Some(rc) = rc {
        let rc_file = bin.join("rc");
        std::fs::write(&rc_file, rc).unwrap();
        shell_text.push_str(&format!("ENV='{}'\nexport ENV\n", rc_file.display()));
    }
    shell_text.push_str("exec /bin/sh -i\n");
    let shell = bin.join("shell");
    std::fs::write(&shell, shell_text).unwrap();
    for f in [&claude, &codex, &shell] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    shell.display().to_string()
}

/// A holder from an older build, standing in at a session's socket: it
/// answers `Info` with `info` (no `foreground` field, as old holders sent
/// none) and keeps every byte typed into it.
pub struct FakeHolder {
    pub typed: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl FakeHolder {
    pub fn start(socket: &Path, info: SessionInfo) -> FakeHolder {
        let _ = std::fs::remove_file(socket);
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let typed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let keep = typed.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { return };
                let (info, keep) = (info.clone(), keep.clone());
                std::thread::spawn(move || {
                    while let Ok(Some(frame)) = read_frame(&mut s) {
                        let reply = match frame {
                            Frame::Control(Msg::Hello { .. }) => Msg::Welcome {
                                version: zetty_proto::PROTOCOL,
                                server: "old holder".into(),
                            },
                            Frame::Control(Msg::Info) => Msg::InfoReply(Box::new(info.clone())),
                            Frame::Input(bytes) => {
                                keep.lock().unwrap().extend_from_slice(&bytes);
                                continue;
                            }
                            _ => continue,
                        };
                        if write_frame(&mut s, &Frame::Control(reply)).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        FakeHolder { typed }
    }

    pub fn typed(&self) -> String {
        String::from_utf8_lossy(&self.typed.lock().unwrap()).into_owned()
    }
}

/// The holder of every session `c`'s server runs.
pub fn holder_pids(c: &mut Conn) -> Vec<i32> {
    match c.request(zetty_proto::Msg::List).unwrap() {
        zetty_proto::Msg::Sessions { sessions } => sessions.iter().map(|s| s.holder_pid).collect(),
        other => panic!("{other:?}"),
    }
}

/// Waits up to 3 s for every pid to be gone; the ones still alive.
pub fn still_alive(pids: &[i32]) -> Vec<i32> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let left: Vec<i32> = pids.iter().copied().filter(|p| alive(*p)).collect();
        if left.is_empty() || Instant::now() > deadline {
            return left;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
