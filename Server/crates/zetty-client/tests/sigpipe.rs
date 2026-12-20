//! The library never raises SIGPIPE in its host. A Rust program ignores it
//! from the start, but the app links this library into a process that may
//! not: writing to a server that has gone must be an error, not a signal.
//! Its own test binary: the signal's handler is the whole process's.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::*;
use zetty_client::*;

static PIPES: AtomicUsize = AtomicUsize::new(0);

extern "C" fn count(_: libc::c_int) {
    PIPES.fetch_add(1, Ordering::SeqCst);
}

fn gone(s: &mut Server) {
    s.child.kill().unwrap();
    s.child.wait().unwrap();
}

#[test]
fn writing_to_a_server_that_went_raises_no_sigpipe() {
    // SAFETY: a handler that only bumps an atomic.
    let before = unsafe { libc::signal(libc::SIGPIPE, count as *const () as libc::sighandler_t) };
    assert_ne!(before, libc::SIG_ERR);

    // A request on a connection whose server went.
    let mut s = Server::start();
    let c = connect(&s.socket()).unwrap();
    gone(&mut s);
    assert!(request(c, r#"{"type":"list"}"#).is_err());
    unsafe { zc_close(c) };

    // A reply on an app link whose server went.
    let mut s = Server::start();
    let mut err = null_mut();
    let link = unsafe {
        zc_app_link_open(
            cstr(&s.socket().display().to_string()).as_ptr(),
            cstr("t").as_ptr(),
            &mut err,
        )
    };
    assert!(!link.is_null(), "{}", take(err));
    gone(&mut s);
    let text = cstr("x");
    for _ in 0..3 {
        unsafe { zc_app_link_reply(link, 1, text.as_ptr(), std::ptr::null(), 0) };
    }
    unsafe { zc_app_link_close(link) };

    // A request over ssh (a socket pair) whose ssh went.
    let s = Server::start();
    let dir = private_dir("zsp");
    let pid_file = dir.path().join("pid");
    let ssh = dir.path().join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\necho $$ > '{pid}'\nZETTY_SERVER_DIR='{server}' exec '{zettyd}' relay\n",
            pid = pid_file.display(),
            server = s.dir.path().display(),
            zettyd = sibling("zettyd").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let c = Box::into_raw(Box::new(
        connect_ssh_with(&ssh, "host", "t", Duration::from_secs(5))
            .map_err(|(why, _)| why)
            .unwrap(),
    ));
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: signal 0 only checks that the process exists.
    while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(request(c, r#"{"type":"list"}"#).is_err());
    unsafe { zc_close(c) };

    assert_eq!(PIPES.load(Ordering::SeqCst), 0, "SIGPIPE was raised");
}
