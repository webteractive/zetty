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

/// The kept choice; the default (both) only when none was ever kept. One
/// kept but unreadable is read from its backup, and with none that reads,
/// nothing is served: a choice is never widened to both.
pub fn load(state_root: &Path) -> Serving {
    let path = state_root.join(FILE);
    if !path.exists() {
        return Serving::default();
    }
    let read = |path: &Path| -> Option<Serving> {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        Some(Serving {
            server: v["server"].as_bool()?,
            app: v["app"].as_bool()?,
        })
    };
    read(&path)
        .or_else(|| read(&crate::durable::backup_path(&path).ok()?))
        .unwrap_or(Serving {
            server: false,
            app: false,
        })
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
    }

    /// A choice that was kept but can't be read is never widened to both:
    /// its backup is read instead, and with none, nothing is served.
    #[test]
    fn a_kept_choice_that_cannot_be_read_serves_its_backup_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let off = Serving {
            server: false,
            app: true,
        };
        save(dir.path(), off).unwrap();
        // A second save leaves the first as the backup.
        save(dir.path(), off).unwrap();
        std::fs::write(dir.path().join(FILE), b"not json").unwrap();
        assert_eq!(load(dir.path()), off);

        let bare = tempfile::tempdir().unwrap();
        std::fs::write(bare.path().join(FILE), b"{\"server\":true}").unwrap();
        assert_eq!(
            load(bare.path()),
            Serving {
                server: false,
                app: false
            }
        );
    }
}
