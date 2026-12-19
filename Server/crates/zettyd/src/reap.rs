//! Reaping the holders this supervisor started, and only those: SIGCHLD
//! keeps its default, so a command the server runs and waits for (`git`)
//! gets its own exit status.

use std::sync::Mutex;
use std::time::Duration;

static SPAWNED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// How often ended holders are collected; until then one is a zombie.
const EVERY: Duration = Duration::from_millis(500);

/// Remembers a holder this process started, to be reaped when it ends.
pub fn adopt(pid: i32) {
    SPAWNED.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
}

/// Collects every adopted holder that has ended.
pub fn reap() {
    let mut pids = SPAWNED.lock().unwrap_or_else(|e| e.into_inner());
    pids.retain(|&pid| {
        let mut status = 0;
        // SAFETY: waitpid on one pid, with WNOHANG.
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        r == 0
    });
}

/// Reaps adopted holders for the life of the process.
pub fn start() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(EVERY);
            reap();
        }
    });
}
