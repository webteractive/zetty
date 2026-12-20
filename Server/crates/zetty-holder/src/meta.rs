//! A holder's files, all in the holders directory: `<name>.sock` it listens
//! on, `<name>.json` describing the session, and `<name>.lock` it keeps
//! locked while it runs.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use zetty_proto::SessionInfo;
pub use zetty_proto::local::{
    SOCKET_PATH_MAX, check_socket_path, ensure_private_dir as ensure_dir, lock_path, meta_path,
    socket_path,
};

/// Writes the meta file 0600, whole or not at all (a temp file renamed over it).
pub fn write(dir: &Path, info: &SessionInfo) -> io::Result<()> {
    let path = meta_path(dir, &info.name);
    let tmp = dir.join(format!(".{}.json.tmp", info.name));
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec(info).map_err(io::Error::other)?)?;
    // No flush to disk: this is runtime data that a reboot ends anyway, and
    // a flush per resize would stall the holder's loop. The rename alone
    // keeps readers from ever seeing half a file.
    fs::rename(&tmp, &path)
}

pub fn read(dir: &Path, name: &str) -> io::Result<SessionInfo> {
    let bytes = fs::read(meta_path(dir, name))?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn remove(dir: &Path, name: &str) {
    let _ = fs::remove_file(socket_path(dir, name));
    let _ = fs::remove_file(meta_path(dir, name));
    let _ = fs::remove_file(lock_path(dir, name));
}
