//! A holder's files: `<name>.sock` it listens on and `<name>.json`
//! describing the session, both in the holders directory.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use zetty_proto::SessionInfo;

/// The longest socket path `bind` accepts: `sun_path` is 104 bytes on macOS
/// and 108 on Linux, one of them the terminating NUL.
#[cfg(target_os = "macos")]
pub const SOCKET_PATH_MAX: usize = 103;
#[cfg(not(target_os = "macos"))]
pub const SOCKET_PATH_MAX: usize = 107;

pub fn socket_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

pub fn meta_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

/// Creates the holders directory 0700, or checks an existing one is ours and
/// shut to everyone else: anyone who can write there can take a session over.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let md = fs::symlink_metadata(dir)?;
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    if !md.is_dir() || md.uid() != uid || md.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} must be a directory owned by you with mode 0700",
                dir.display()
            ),
        ));
    }
    Ok(())
}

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
    f.sync_all()?;
    fs::rename(&tmp, &path)
}

pub fn read(dir: &Path, name: &str) -> io::Result<SessionInfo> {
    let bytes = fs::read(meta_path(dir, name))?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn remove(dir: &Path, name: &str) {
    let _ = fs::remove_file(socket_path(dir, name));
    let _ = fs::remove_file(meta_path(dir, name));
}
