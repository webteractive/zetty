mod common;

use std::os::fd::RawFd;
use std::time::{Duration, Instant};

use common::{alive, holder_args, holder_exe, info, kill};
use zettyd::spawn::spawn_holder;

/// Kills the holder and its session when a test ends, pass or fail.
struct Reap(Vec<i32>);
impl Drop for Reap {
    fn drop(&mut self) {
        for &pid in &self.0 {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            kill(pid);
        }
    }
}

#[test]
fn holder_leads_its_own_session() {
    let tmp = tempfile::tempdir().unwrap();
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(&tmp.path().join("h"), "s", "sleep 30"),
        &[],
    )
    .unwrap();
    let _reap = Reap(vec![pid, info.child_pid]);
    assert_eq!(info.holder_pid, pid);
    assert_eq!(unsafe { libc::getsid(pid) }, pid);
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
}

#[cfg(target_os = "macos")]
#[test]
fn holder_is_its_own_responsible_process() {
    let tmp = tempfile::tempdir().unwrap();
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(&tmp.path().join("h"), "s", "sleep 30"),
        &[],
    )
    .unwrap();
    let _reap = Reap(vec![pid, info.child_pid]);
    assert_eq!(
        unsafe { responsibility_get_pid_responsible_for_pid(pid) },
        pid
    );
    // And the session's program inherits it from the holder, not from us.
    assert_eq!(
        unsafe { responsibility_get_pid_responsible_for_pid(info.child_pid) },
        pid
    );
}

fn open_files(pid: i32) -> String {
    #[cfg(target_os = "linux")]
    {
        let mut out = String::new();
        for e in std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .flatten()
        {
            if let Ok(t) = std::fs::read_link(e.path()) {
                out.push_str(&format!(
                    "{} {}\n",
                    e.file_name().to_string_lossy(),
                    t.display()
                ));
            }
        }
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        let o = std::process::Command::new("lsof")
            .args(["-p", &pid.to_string(), "-Fn"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

#[test]
fn holder_gets_no_other_descriptor() {
    let tmp = tempfile::tempdir().unwrap();
    let marker = tmp.path().join("leak-marker-7f3a");
    std::fs::write(&marker, b"x").unwrap();
    let c = std::ffi::CString::new(marker.to_str().unwrap()).unwrap();
    // Deliberately inheritable: no O_CLOEXEC.
    let fd: RawFd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY) };
    assert!(fd >= 0);
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(&tmp.path().join("h"), "s", "sleep 30"),
        &[],
    )
    .unwrap();
    let _reap = Reap(vec![pid, info.child_pid]);
    let files = open_files(pid);
    unsafe { libc::close(fd) };
    assert!(
        files.contains("s.sock") || files.contains("socket") || files.contains("unix"),
        "lsof output looks empty: {files}"
    );
    assert!(
        !files.contains("leak-marker-7f3a"),
        "holder inherited the marker:\n{files}"
    );
}

#[test]
fn startup_error_comes_back_as_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let err = spawn_holder(
        &holder_exe(),
        &holder_args(&tmp.path().join("h"), "../x", "sleep 30"),
        &[],
    )
    .unwrap_err();
    assert!(err.to_string().contains("../x"), "{err}");
}

/// Run as a child process by `holder_outlives_the_spawning_process`: spawns a
/// holder, prints its pids, and exits.
#[test]
fn spawn_helper() {
    let Some(dir) = std::env::var_os("ZETTY_SPAWN_HELPER_DIR") else {
        return;
    };
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(std::path::Path::new(&dir), "s", "sleep 30"),
        &[],
    )
    .unwrap();
    println!("PIDS {pid} {}", info.child_pid);
}

#[test]
fn holder_outlives_the_spawning_process() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("h");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "spawn_helper", "--nocapture", "--test-threads=1"])
        .env("ZETTY_SPAWN_HELPER_DIR", &dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    // The harness prints "test spawn_helper ... " on the same line.
    let at = text
        .find("PIDS ")
        .unwrap_or_else(|| panic!("helper said: {text}"));
    let pids: Vec<i32> = text[at + 5..]
        .split_whitespace()
        .take(2)
        .map(|p| p.parse().unwrap())
        .collect();
    let _reap = Reap(pids.clone());
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(alive(pids[0]), "holder died with its spawner");
    assert_eq!(info(&dir, "s").child_pid, pids[1]);
}
