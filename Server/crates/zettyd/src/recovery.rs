//! After a reboot: every pane of an awake project whose session is gone is
//! started again, its last screen replayed inside the new session.
//!
//! Only after a reboot. A session gone without one ended (its program
//! exited, or someone killed it), and a running session is never replaced.

use std::io;

use zetty_model::Workspace;

use crate::checkpoint::snapshot_path;
use crate::durable;
use crate::registry::Registry;
use crate::sessions;
use crate::state::{StateDirs, boot_id};
use crate::workspace::pane_spec;

/// What recovery did, for the log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    pub rebooted: bool,
    pub started: usize,
    pub failed: usize,
}

pub fn recover(
    registry: &Registry,
    holder_exe: &std::path::Path,
    ws: &Workspace,
    dirs: &StateDirs,
) -> io::Result<Recovered> {
    let now = boot_id()?;
    let last = std::fs::read_to_string(&dirs.boot).ok();
    let mut done = Recovered {
        rebooted: last.is_some_and(|l| l.trim() != now),
        ..Recovered::default()
    };
    if done.rebooted {
        for (project, _, pane) in ws.panes() {
            if project.hibernated || registry.get(&pane.session).is_some() {
                continue;
            }
            let snap = snapshot_path(&dirs.snapshots, &pane.session);
            let replay = snap.exists().then_some(snap);
            match sessions::start(registry, holder_exe, pane_spec(pane, replay)) {
                Ok(_) => done.started += 1,
                Err(e) => {
                    done.failed += 1;
                    eprintln!("zettyd: could not rebuild pane {}: {e}", pane.id);
                }
            }
        }
    }
    durable::write(&dirs.boot, now.as_bytes())?;
    Ok(done)
}
