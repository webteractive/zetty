//! Other Macs callers (port 47391 on the machine's one Zetty device),
//! admitted and waiting for the attached Zetty app to take them with
//! `TakeIncoming`. Other Macs has the serving side speak first, so a caller
//! sends nothing until it hears from the app; one that can't be served is
//! told why in Other Macs' own framing: a 4-byte big-endian length, then
//! JSON (no kind byte, unlike the server protocol).

use std::collections::HashMap;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long a caller waits for the app to take it.
pub const TAKE_WINDOW: Duration = Duration::from_secs(10);

/// `TAKE_WINDOW`, which tests shorten with `ZETTY_TEST_TAKE_SECS` (debug
/// builds only).
pub fn take_window() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(secs) = std::env::var("ZETTY_TEST_TAKE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Duration::from_secs(secs);
    }
    TAKE_WINDOW
}

/// What a caller is told when the app did not take it in time.
pub const NOT_TAKEN: &str = "the Zetty app did not take the connection in time";

/// Other Macs' `refused` frame.
pub fn app_refusal(reason: &str) -> Vec<u8> {
    let body = serde_json::json!({"type": "refused", "reason": reason}).to_string();
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Tells the caller why and closes it, reading nothing it sent. Blocks for
/// at most a second.
pub fn refuse(mut s: UnixStream, reason: &str) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
    let _ = s.write_all(&app_refusal(reason));
    let _ = s.shutdown(Shutdown::Both);
}

/// Callers waiting, each with what it is told if the app leaves first.
#[derive(Default)]
pub struct Callers {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, (UnixStream, String)>>,
}

impl Callers {
    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<u64, (UnixStream, String)>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Holds `caller` for the app; `if_gone` is its refusal should the app
    /// leave before taking it.
    pub fn park(&self, caller: UnixStream, if_gone: String) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.waiting().insert(id, (caller, if_gone));
        id
    }

    /// Caller `id`, once: None if it was taken, expired or refused.
    pub fn take(&self, id: u64) -> Option<UnixStream> {
        self.waiting().remove(&id).map(|(s, _)| s)
    }

    /// Caller `id`'s window has passed: refused if still waiting.
    pub fn expire(&self, id: u64) {
        if let Some(s) = self.take(id) {
            refuse(s, NOT_TAKEN);
        }
    }

    /// The app has gone: every caller still waiting is told so.
    pub fn refuse_all(&self) {
        let gone: Vec<(UnixStream, String)> = self.waiting().drain().map(|(_, v)| v).collect();
        for (s, why) in gone {
            refuse(s, &why);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_a_length_then_json() {
        let frame = app_refusal("no");
        let len = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
        assert_eq!(len, frame.len() - 4);
        let body: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
        assert_eq!(body, serde_json::json!({"type": "refused", "reason": "no"}));
    }

    #[test]
    fn a_caller_is_taken_once() {
        let callers = Callers::default();
        let (a, _b) = UnixStream::pair().unwrap();
        let id = callers.park(a, "gone".into());
        assert!(callers.take(id).is_some());
        assert!(callers.take(id).is_none());
    }
}
