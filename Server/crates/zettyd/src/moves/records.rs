//! What a Mac kept when it handed a project away or received it, under
//! `<state>/moves/records/` (`0700`), one file per project key.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use zetty_model::moves::Record;

/// `<state>/moves/<name>`, made private if it is not there.
pub fn private_dir(state_root: &Path, name: &str) -> std::io::Result<PathBuf> {
    let dir = state_root.join("moves").join(name);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// The key as a file name: its bytes in hex, so any path maps to one name.
fn file_name(key: &str) -> String {
    let hex: String = key.bytes().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.json")
}

pub fn save(state_root: &Path, record: &Record) -> std::io::Result<()> {
    let dir = private_dir(state_root, "records")?;
    let json = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    crate::durable::write(&dir.join(file_name(&record.key)), &json)
}

pub fn load(state_root: &Path, key: &str) -> Option<Record> {
    let at = state_root.join("moves/records").join(file_name(key));
    serde_json::from_slice(&std::fs::read(at).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zetty_model::moves::Direction;

    #[test]
    fn records_round_trip_per_key() {
        let t = tempfile::tempdir().unwrap();
        let r = Record {
            key: "~/AI/x".into(),
            direction: Direction::Received,
            at: 1.5,
            peer: "zetty-one".into(),
            manifest: None,
            git: None,
        };
        save(t.path(), &r).unwrap();
        assert_eq!(load(t.path(), "~/AI/x"), Some(r));
        assert_eq!(load(t.path(), "~/AI/y"), None);
        let mode = std::fs::metadata(t.path().join("moves/records"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
