//! A server pane as the agent core sees it: its screen, its input, what is
//! in front, and work left running.

mod common;

use std::time::{Duration, Instant};

use common::{holder_args, holder_exe};
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::seams::Pane;
use zettyd::holder_pane::HolderPane;
use zettyd::spawn::spawn_holder;

struct Reap(Vec<i32>);
impl Drop for Reap {
    fn drop(&mut self) {
        for &pid in &self.0 {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn front_within(pane: &HolderPane, want: impl Fn(&PaneForeground) -> bool) -> PaneForeground {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let f = pane.foreground();
        if want(&f) || Instant::now() > deadline {
            return f;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// An interactive shell puts each command in its own group: what is in
// front is the program, and a shell started from the shell is still a shell.
#[test]
fn a_holder_pane_reads_a_nested_shell_as_the_shell() {
    let tmp = tempfile::tempdir().unwrap();
    let holders = tmp.path().join("h");
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(&holders, "s", "exec /bin/bash --norc --noprofile -i"),
        &[],
    )
    .unwrap();
    let _reap = Reap(vec![pid, info.child_pid]);
    let pane = HolderPane {
        holders,
        session: "s".into(),
    };
    assert_eq!(
        front_within(&pane, |f| *f == PaneForeground::Shell),
        PaneForeground::Shell
    );
    pane.send(b"sleep 30\r").unwrap();
    let f = front_within(&pane, |f| matches!(f, PaneForeground::Tool { .. }));
    assert!(
        matches!(&f, PaneForeground::Tool { name, .. } if name == "sleep"),
        "{f:?}"
    );
    pane.send(b"\x03").unwrap();
    front_within(&pane, |f| *f == PaneForeground::Shell);
    pane.send(b"/bin/bash --norc -i\r").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(pane.foreground(), PaneForeground::Shell);
    assert!(!pane.detached_work());
}

// What a program in front leaves running with no terminal (a dev server an
// agent started) is work a hibernate would kill.
#[test]
fn a_holder_pane_sees_work_left_running() {
    let tmp = tempfile::tempdir().unwrap();
    let holders = tmp.path().join("h");
    let (pid, info) = spawn_holder(
        &holder_exe(),
        &holder_args(&holders, "s", "exec /bin/bash --norc --noprofile -i"),
        &[],
    )
    .unwrap();
    let _reap = Reap(vec![pid, info.child_pid]);
    let pane = HolderPane {
        holders,
        session: "s".into(),
    };
    front_within(&pane, |f| *f == PaneForeground::Shell);
    pane.send(
        b"perl -MPOSIX -e 'if (!fork) { POSIX::setsid(); open STDIN, \"</dev/null\"; sleep 30; exit } sleep 30'\r",
    )
    .unwrap();
    front_within(&pane, |f| matches!(f, PaneForeground::Tool { .. }));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pane.detached_work() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(pane.detached_work());
    pane.send(b"\x03").unwrap();
}

// A pane whose holder or process table cannot be read is not known to be
// free of work: it keeps its project awake and is asked about, never
// counted idle (final review, Important 8).
#[test]
fn an_unreadable_holder_pane_counts_as_having_work() {
    let tmp = tempfile::tempdir().unwrap();
    let pane = HolderPane {
        holders: tmp.path().join("h"),
        session: "gone".into(),
    };
    assert!(pane.detached_work());
}
