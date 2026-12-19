//! After a reboot: every pane of an awake project whose session is gone is
//! started again, its last screen replayed inside the new session.
//!
//! Only after a reboot. A session gone without one ended (its program
//! exited, or someone killed it), and a running session is never replaced.

use zetty_model::Workspace;
use zetty_model::accounts::Account;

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
    accounts: &[Account],
    dirs: &StateDirs,
) -> Recovered {
    // Neither failure below may stop the server from starting: every
    // running session would be out of reach.
    let now = match boot_id() {
        Ok(id) => id,
        Err(e) => {
            eprintln!("zettyd: cannot tell whether this is a new boot ({e}); rebuilding nothing");
            return Recovered::default();
        }
    };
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
            match sessions::start(registry, holder_exe, pane_spec(pane, replay, accounts)) {
                Ok(_) => done.started += 1,
                Err(e) => {
                    done.failed += 1;
                    eprintln!("zettyd: could not rebuild pane {}: {e}", pane.id);
                }
            }
        }
    }
    if let Err(e) = durable::write(&dirs.boot, now.as_bytes()) {
        eprintln!(
            "zettyd: could not save the boot id to {}: {e}",
            dirs.boot.display()
        );
    }
    done
}
