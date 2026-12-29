//! Crash-safe files: a write either replaces the whole file or leaves the
//! previous one, and the generation before that is kept as `<name>.bak` in
//! case the newest is ever unreadable. (The app's `DurableFile`, plus the
//! directory fsync and the backup.)

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Main,
    Backup,
}

fn sibling(path: &Path, prefix: &str, suffix: &str) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            ErrorKind::InvalidInput,
            format!("{} has no file name", path.display()),
        )
    })?;
    let mut n = OsString::from(prefix);
    n.push(name);
    n.push(suffix);
    Ok(path.with_file_name(n))
}

pub fn backup_path(path: &Path) -> io::Result<PathBuf> {
    sibling(path, "", ".bak")
}

/// Flushes to the disk itself: on macOS plain fsync only reaches the drive's cache.
fn full_sync(f: &fs::File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: fcntl on an open descriptor.
        if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
    }
    f.sync_all()
}

/// Links `path`'s current contents as its backup. A courtesy, never the
/// write's failure: another writer of the same file may have linked its own
/// between the remove and the link (tried once more), and a backup that
/// still cannot be made is left as it is.
fn keep_backup(path: &Path) {
    let Ok(bak) = backup_path(path) else {
        return;
    };
    for _ in 0..2 {
        let _ = fs::remove_file(&bak);
        match fs::hard_link(path, &bak) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            _ => return,
        }
    }
}

/// Replaces `path` with `bytes`, mode 0600.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let rand = zetty_model::Id::random().to_string();
    let tmp = sibling(path, ".", &format!(".{}.tmp", &rand[..16]))?;
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        full_sync(&f)?;
        drop(f);
        if path.exists() {
            keep_backup(path);
        }
        fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent() {
            fs::File::open(if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            })?
            .sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Reads `path` and parses it; if it is unreadable or `parse` rejects it,
/// tries `<path>.bak`. `None` only when neither file exists: a file that
/// exists but cannot be used is an error, never an empty start.
pub fn read_with_fallback<T>(
    path: &Path,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> io::Result<Option<(T, Source)>> {
    let mut seen = false;
    for (p, source) in [
        (path.to_path_buf(), Source::Main),
        (backup_path(path)?, Source::Backup),
    ] {
        match fs::read(&p) {
            Ok(bytes) => {
                seen = true;
                if let Some(v) = parse(&bytes) {
                    return Ok(Some((v, source)));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            // A file that could not be read may be fine: never treat it as
            // corrupt (that would move it aside and start from nothing).
            Err(e) => return Err(e),
        }
    }
    if seen {
        Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("{} and its backup are both unreadable", path.display()),
        ))
    } else {
        Ok(None)
    }
}

/// Moves `path` aside as `<path>.corrupt-<unix time>` (`-1`, `-2`… after
/// it when another was set aside that second), keeping it for a person to
/// look at. After a fallback to the backup this must come before the next
/// `write`, which would otherwise link the unusable file in as the new
/// backup in place of the good one.
pub fn set_aside(path: &Path) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for n in 0..1000 {
        let mut aside = path.as_os_str().to_owned();
        aside.push(format!(".corrupt-{stamp}"));
        if n > 0 {
            aside.push(format!("-{n}"));
        }
        // A link, unlike a rename, never takes the place of a file kept
        // aside before.
        match fs::hard_link(path, &aside) {
            Ok(()) => return fs::remove_file(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        format!(
            "{} has too many copies set aside this second",
            path.display()
        ),
    ))
}

/// Flushes a file written elsewhere (a holder's checkpoint) to the disk,
/// with its directory entry.
pub fn sync_written(path: &Path) -> io::Result<()> {
    full_sync(&fs::File::open(path)?)?;
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Removes `.<name>.<random>.tmp` files older than `older_than` left by a
/// write that never finished.
pub fn sweep_temps(dir: &Path, older_than: Duration) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with('.') && name.ends_with(".tmp")) {
            continue;
        }
        let age = entry
            .metadata()?
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok());
        if age.is_some_and(|a| a > older_than) {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}
