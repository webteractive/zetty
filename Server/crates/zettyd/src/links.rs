//! How each tailnet peer is reached, for Other Macs: straight to it or
//! through a relay. Pinged in the background, at most once a minute per
//! peer, so a `Peers` answer never waits on a ping.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zetty_model::peers::LinkPath;

use crate::transport::Transport;

/// How long a peer's link stands before it is pinged again.
const FRESH: Duration = Duration::from_secs(60);
/// How long one ping may take.
const PING_WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Entry {
    at: Option<Instant>,
    path: Option<LinkPath>,
    pinging: bool,
}

static LINKS: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

/// The last link found to the peer at `address`, if any.
pub fn known(address: &str) -> Option<LinkPath> {
    let links = LINKS.lock().ok()?;
    links.as_ref()?.get(address)?.path.clone()
}

/// Pings each address whose link is unknown or stale, each on its own
/// thread; returns at once.
pub fn refresh(transport: Arc<dyn Transport>, addresses: Vec<String>) {
    let Ok(mut guard) = LINKS.lock() else { return };
    let links = guard.get_or_insert_with(HashMap::new);
    for address in addresses {
        let entry = links.entry(address.clone()).or_default();
        if entry.pinging || entry.at.is_some_and(|at| at.elapsed() < FRESH) {
            continue;
        }
        entry.pinging = true;
        let t = transport.clone();
        std::thread::spawn(move || {
            let path = t.path(&address, PING_WAIT).ok();
            if let Ok(mut guard) = LINKS.lock()
                && let Some(entry) = guard.as_mut().and_then(|l| l.get_mut(&address))
            {
                entry.at = Some(Instant::now());
                entry.path = path;
                entry.pinging = false;
            }
        });
    }
}
