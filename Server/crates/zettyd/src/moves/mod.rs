pub mod files;
pub mod git;
pub mod link;
pub mod receive;
pub mod records;
pub mod send;

use std::collections::BTreeSet;
use std::sync::Mutex;

/// The projects moving on this Mac now, by key: one move each at a time.
static MOVING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Holds a project's key while it moves.
pub struct MoveLock(String);

impl MoveLock {
    pub fn take(key: &str) -> Result<MoveLock, String> {
        let mut moving = MOVING.lock().unwrap_or_else(|p| p.into_inner());
        if !moving.insert(key.to_owned()) {
            return Err(format!("{key} is already moving"));
        }
        Ok(MoveLock(key.to_owned()))
    }
}

impl Drop for MoveLock {
    fn drop(&mut self) {
        MOVING
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

/// A move id is a file name: letters, digits, `-` and `_`, at most 64.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Seconds since 1970, for a record.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Free bytes on the volume `path` would be on (its nearest existing
/// folder).
pub fn free_bytes(path: &std::path::Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let mut at = path;
    while std::fs::symlink_metadata(at).is_err() {
        match at.parent() {
            Some(p) => at = p,
            None => return 0,
        }
    }
    let Ok(c) = std::ffi::CString::new(at.as_os_str().as_bytes()) else {
        return 0;
    };
    // SAFETY: a valid C string and a zeroed statvfs to fill.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return 0;
    }
    (st.f_bavail as u64).saturating_mul(st.f_frsize as u64)
}
