//! What this machine serves its tailnet peers, as its own user chose:
//! the server protocol (`zetty-server`) and Other Macs callers for the app
//! (`zetty-serve`). The app sets it (`SetServing`); it is kept in the state
//! directory so it holds with the app closed and across restarts. A server
//! nobody set it for (a headless Linux server, an older app) serves both,
//! as before; the app port's callers still go nowhere the app refuses.

use std::io;
use std::path::Path;

pub const FILE: &str = "serving.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Serving {
    /// Peers are served the server protocol (47392).
    pub server: bool,
    /// Other Macs callers (47391) are handed to the app.
    pub app: bool,
}

impl Default for Serving {
    fn default() -> Self {
        Serving {
            server: true,
            app: true,
        }
    }
}

/// The kept choice; the default when none was kept or it cannot be read.
pub fn load(state_root: &Path) -> Serving {
    let kept: Option<serde_json::Value> = std::fs::read(state_root.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    match kept
        .as_ref()
        .map(|v| (v["server"].as_bool(), v["app"].as_bool()))
    {
        Some((Some(server), Some(app))) => Serving { server, app },
        _ => Serving::default(),
    }
}

pub fn save(state_root: &Path, serving: Serving) -> io::Result<()> {
    let bytes = serde_json::json!({"server": serving.server, "app": serving.app}).to_string();
    crate::durable::write(&state_root.join(FILE), bytes.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_kept_serves_both_and_a_choice_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Serving::default());
        let off = Serving {
            server: false,
            app: true,
        };
        save(dir.path(), off).unwrap();
        assert_eq!(load(dir.path()), off);
        std::fs::write(dir.path().join(FILE), b"not json").unwrap();
        assert_eq!(load(dir.path()), Serving::default());
    }
}
