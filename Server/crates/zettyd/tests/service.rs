//! `zettyd service`: the unit it writes and the tools it runs, against
//! stand-in `launchctl`, `systemctl` and `loginctl` and a made-up home.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{ZETTYD, private_dir};

const LABEL: &str = "co.webteractive.zetty.server.test";

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let dir = private_dir("zsv");
        let root = dir.path().to_owned();
        for d in ["home", "bin", "fake"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        for exe in ["zettyd", "zetty-holder"] {
            std::fs::write(root.join("bin").join(exe), "").unwrap();
        }
        // Each stand-in logs how it was called; `fail` names a word that
        // makes it fail, `FAKE_FAIL_ONCE` one that fails the first time.
        for t in ["launchctl", "systemctl", "loginctl"] {
            let p = root.join("fake").join(t);
            std::fs::write(
                &p,
                format!(
                    "#!/bin/sh\necho \"{t} $*\" >> '{log}'\ncase \" $* \" in *\" $FAKE_FAIL \"*) echo \"{t}: refused\" >&2; exit 5;; esac\ncase \" $* \" in *\" $FAKE_FAIL_ONCE \"*) [ -f '{once}' ] || {{ : > '{once}'; echo \"{t}: Bootstrap failed: 5: Input/output error\" >&2; exit 5; }};; esac\n[ \"$1\" = print ] && echo 'state = running'\nexit 0\n",
                    log = root.join("calls").display(),
                    once = root.join("failed-once").display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        Sandbox { _dir: dir, root }
    }

    fn zettyd(&self, args: &[&str], fail: &str) -> Output {
        self.zettyd_failing_once(args, fail, "none")
    }

    fn zettyd_failing_once(&self, args: &[&str], fail: &str, once: &str) -> Output {
        let fake = |t: &str| self.root.join("fake").join(t);
        Command::new(ZETTYD)
            .args(args)
            .env("HOME", self.root.join("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env("ZETTY_STATE_DIR", self.root.join("state"))
            .env("ZETTY_SERVER_DIR", self.root.join("srv"))
            .env("ZETTY_SERVICE_LABEL", LABEL)
            .env("ZETTY_LAUNCHCTL", fake("launchctl"))
            .env("ZETTY_SYSTEMCTL", fake("systemctl"))
            .env("ZETTY_LOGINCTL", fake("loginctl"))
            .env("SHELL", "/bin/test-shell")
            .env("USER", "tester")
            .env("FAKE_FAIL", fail)
            .env("FAKE_FAIL_ONCE", once)
            .output()
            .unwrap()
    }

    fn install(&self) -> Output {
        let bin = self.root.join("bin");
        self.zettyd(
            &["service", "install", "--bin-dir", bin.to_str().unwrap()],
            "none",
        )
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }

    fn unit(&self) -> PathBuf {
        let home = self.root.join("home");
        if cfg!(target_os = "macos") {
            home.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        } else {
            home.join(".config/systemd/user")
                .join(format!("{LABEL}.service"))
        }
    }
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[cfg(target_os = "macos")]
fn plist_value(plist: &Path, key: &str) -> String {
    let o = Command::new("plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{key}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

#[cfg(target_os = "macos")]
#[test]
fn install_writes_a_launch_agent_that_keeps_holders() {
    let b = Sandbox::new();
    ok(&b.install());
    let plist = b.unit();
    let lint = Command::new("plutil")
        .arg("-lint")
        .arg(&plist)
        .output()
        .unwrap();
    assert!(
        lint.status.success(),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );
    assert_eq!(plist_value(&plist, "AbandonProcessGroup"), "true");
    assert_eq!(plist_value(&plist, "KeepAlive"), "true");
    assert_eq!(plist_value(&plist, "RunAtLoad"), "true");
    assert_eq!(plist_value(&plist, "Label"), LABEL);
    assert_eq!(
        plist_value(&plist, "ProgramArguments.0"),
        b.root.join("bin/zettyd").to_str().unwrap()
    );
    assert_eq!(
        plist_value(&plist, "ProgramArguments.3"),
        b.root.join("bin/zetty-holder").to_str().unwrap()
    );
    assert_eq!(
        plist_value(&plist, "EnvironmentVariables.SHELL"),
        "/bin/test-shell"
    );
    assert_eq!(
        plist_value(&plist, "EnvironmentVariables.ZETTY_SERVER_DIR"),
        b.root.join("srv").to_str().unwrap()
    );
    assert_eq!(
        plist_value(&plist, "StandardErrorPath"),
        b.root.join("state/zettyd.log").to_str().unwrap()
    );
    let calls = b.calls();
    let service = format!("gui/{}/{LABEL}", unsafe { libc::getuid() });
    assert!(
        calls.contains(&format!("launchctl bootout {service}")),
        "{calls}"
    );
    assert!(
        calls.contains(&format!(
            "launchctl bootstrap gui/{} {}",
            unsafe { libc::getuid() },
            plist.display()
        )),
        "{calls}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn install_writes_a_systemd_unit_that_keeps_holders() {
    let b = Sandbox::new();
    ok(&b.install());
    let unit = std::fs::read_to_string(b.unit()).unwrap();
    for line in [
        "KillMode=process",
        "Restart=always",
        "WantedBy=default.target",
        "Environment=\"SHELL=/bin/test-shell\"",
        &format!(
            "Environment=\"ZETTY_SERVER_DIR={}\"",
            b.root.join("srv").display()
        ),
        &format!(
            "ExecStart=\"{}\" serve --holder \"{}\"",
            b.root.join("bin/zettyd").display(),
            b.root.join("bin/zetty-holder").display()
        ),
        &format!(
            "StandardError=append:{}",
            b.root.join("state/zettyd.log").display()
        ),
    ] {
        assert!(unit.lines().any(|l| l == line), "no {line:?} in:\n{unit}");
    }
    let calls = b.calls();
    for call in [
        "systemctl --user daemon-reload",
        &format!("systemctl --user enable {LABEL}.service"),
        &format!("systemctl --user restart {LABEL}.service"),
        "loginctl enable-linger tester",
    ] {
        assert!(calls.lines().any(|l| l == call), "no {call:?} in:\n{calls}");
    }
}

#[test]
fn install_is_idempotent_and_uninstall_removes_it() {
    let b = Sandbox::new();
    ok(&b.install());
    let first = std::fs::read(b.unit()).unwrap();
    ok(&b.install());
    assert_eq!(std::fs::read(b.unit()).unwrap(), first);
    assert!(ok(&b.zettyd(&["service", "status"], "none")).contains("installed at"));
    ok(&b.zettyd(&["service", "uninstall"], "none"));
    assert!(!b.unit().exists());
    assert_eq!(
        ok(&b.zettyd(&["service", "status"], "none")).trim(),
        "not installed"
    );
    assert_eq!(
        ok(&b.zettyd(&["service", "uninstall"], "none")).trim(),
        "not installed"
    );
}

/// A stop the supervisor refuses, with zettyd still running, fails the
/// removal: the app then shows the error, not "Off" over a server that
/// still runs. The unit stays, for the next try.
#[test]
fn a_server_that_does_not_stop_fails_its_removal() {
    let b = Sandbox::new();
    ok(&b.install());
    let word = if cfg!(target_os = "macos") {
        "bootout"
    } else {
        "disable"
    };
    let o = b.zettyd(&["service", "uninstall"], word);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("still running"), "{err}");
    assert!(b.unit().exists());
}

#[test]
fn a_failed_load_is_reported_not_hidden() {
    let b = Sandbox::new();
    let word = if cfg!(target_os = "macos") {
        "bootstrap"
    } else {
        "restart"
    };
    let bin = b.root.join("bin");
    let o = b.zettyd(
        &["service", "install", "--bin-dir", bin.to_str().unwrap()],
        word,
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("refused") && err.contains(word), "{err}");
}

/// launchd refuses a bootstrap (error 5) while it is still taking out the
/// job a bootout just ended.
#[cfg(target_os = "macos")]
#[test]
fn a_bootstrap_refused_right_after_a_bootout_is_tried_again() {
    let b = Sandbox::new();
    let bin = b.root.join("bin");
    let o = b.zettyd_failing_once(
        &["service", "install", "--bin-dir", bin.to_str().unwrap()],
        "none",
        "bootstrap",
    );
    ok(&o);
    let bootstraps = b
        .calls()
        .lines()
        .filter(|l| l.starts_with("launchctl bootstrap"))
        .count();
    assert_eq!(bootstraps, 2, "{}", b.calls());
}

#[test]
fn install_needs_the_binaries() {
    let b = Sandbox::new();
    let o = b.zettyd(&["service", "install", "--bin-dir", "/nonexistent"], "none");
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no zettyd in /nonexistent"));
    assert!(!b.unit().exists());
}

/// The real thing, run by hand once per platform:
/// `ZETTY_E2E_SERVICE=1 cargo test -p zettyd --test service real_`.
/// It loads a LaunchAgent or user unit under a test label (macOS: from a
/// made-up home; Linux: the real `~/.config/systemd/user`, as systemd reads
/// no other), and removes it at the end.
#[test]
fn real_restart_keeps_the_holders() {
    use zetty_proto::{CreateSession, Msg};
    use zettyd::client::Conn;
    if std::env::var("ZETTY_E2E_SERVICE").as_deref() != Ok("1") {
        eprintln!("skipped: set ZETTY_E2E_SERVICE=1");
        return;
    }
    let dir = private_dir("zse");
    let srv = dir.path().join("srv");
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let bin = Path::new(ZETTYD).parent().unwrap();
    let label = if cfg!(target_os = "macos") {
        LABEL
    } else {
        "zettyd-e2e"
    };
    let zettyd = |args: &[&str]| {
        let mut c = Command::new(ZETTYD);
        c.args(args)
            .env("ZETTY_SERVER_DIR", &srv)
            .env("ZETTY_STATE_DIR", dir.path().join("state"))
            .env("ZETTY_SERVICE_LABEL", label);
        if cfg!(target_os = "macos") {
            c.env("HOME", &home);
        }
        let o = c.output().unwrap();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let socket = srv.join("zettyd.sock");
    let pid = || std::fs::read_to_string(srv.join("zettyd.lock")).unwrap_or_default();
    let connect = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            match Conn::connect(&socket, "e2e") {
                Ok(c) => return c,
                Err(e) => assert!(std::time::Instant::now() < deadline, "no server: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    };
    zettyd(&["service", "install", "--bin-dir", bin.to_str().unwrap()]);
    let mut c = connect();
    let first = pid();
    let holder = match c
        .request(Msg::Create(CreateSession {
            name: Some("kept".into()),
            cwd: "/tmp".into(),
            command: vec!["/bin/sh".into(), "-c".into(), "sleep 600".into()],
            env: vec![],
            cols: 0,
            rows: 0,
        }))
        .unwrap()
    {
        Msg::Created(info) => info.holder_pid,
        other => panic!("{other:?}"),
    };
    drop(c);
    assert!(zettyd(&["service", "status"]).contains("running"));
    zettyd(&["service", "restart"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while pid() == first || pid().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the supervisor did not restart"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let mut c = connect();
    let sessions = match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    };
    let kept = sessions
        .iter()
        .find(|s| s.name == "kept")
        .expect("the session survived");
    assert_eq!(kept.holder_pid, holder);
    drop(c);
    zettyd(&["service", "uninstall"]);
    common::kill(holder);
    assert_eq!(zettyd(&["service", "status"]).trim(), "not installed");
}

#[test]
fn a_percent_in_the_log_path_is_not_read_as_a_systemd_specifier() {
    let unit = zettyd::service::systemd_unit(
        Path::new("/opt/z/bin"),
        &[],
        Path::new("/home/a%h/state/zettyd.log"),
    );
    assert!(
        unit.contains("StandardOutput=append:/home/a%%h/state/zettyd.log\n")
            && unit.contains("StandardError=append:/home/a%%h/state/zettyd.log\n"),
        "{unit}"
    );
}

/// The app reads these endings (`ServerService.upkeep` in ZettyCore): a
/// plist whose job is not loaded is installed again, and only a job that
/// runs is restarted for another build. Rewording either breaks the app.
#[test]
fn status_ends_with_the_words_the_app_reads() {
    let b = Sandbox::new();
    ok(&b.install());
    let running = ok(&b.zettyd(&["service", "status"], "none"));
    assert!(running.trim_end().ends_with(", running"), "{running}");
    if cfg!(target_os = "macos") {
        let unloaded = ok(&b.zettyd(&["service", "status"], "print"));
        assert!(unloaded.trim_end().ends_with(", not loaded"), "{unloaded}");
    } else {
        let stopped = ok(&b.zettyd(&["service", "status"], "is-active"));
        assert!(stopped.trim_end().ends_with(", not running"), "{stopped}");
    }
}
