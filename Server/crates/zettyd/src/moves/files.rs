//! A project folder read for sending, and written on arrival into a staging
//! folder beside it that only becomes the project once everything is in.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use zetty_model::moves::{Entry, EntryKind, Manifest, safe_relative};

fn invalid(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m.into())
}

/// The permission bits a move carries: never setuid, setgid or sticky.
const MODE_BITS: u32 = 0o777;

fn mtime_ns(m: &fs::Metadata) -> i128 {
    i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec())
}

/// Everything in `root`, sorted by path: files, folders and symlinks (as
/// links, never followed), `.git` and ignored files included. Sockets,
/// pipes and devices are left out; `scan_counting` names them.
pub fn scan(root: &Path) -> io::Result<Manifest> {
    scan_counting(root).map(|(m, _)| m)
}

/// `scan`, and what it left out (sockets, pipes, devices).
pub fn scan_counting(root: &Path) -> io::Result<(Manifest, Vec<String>)> {
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for item in fs::read_dir(root.join(&rel))? {
            let item = item?;
            let path = rel.join(item.file_name());
            let Some(name) = path.to_str().map(str::to_owned) else {
                skipped.push(path.display().to_string());
                continue;
            };
            let meta = fs::symlink_metadata(root.join(&path))?;
            let ft = meta.file_type();
            let (kind, link) = if ft.is_symlink() {
                let to = fs::read_link(root.join(&path))?;
                (EntryKind::Symlink, Some(to.to_string_lossy().into_owned()))
            } else if ft.is_dir() {
                stack.push(path.clone());
                (EntryKind::Dir, None)
            } else if ft.is_file() {
                (EntryKind::File, None)
            } else {
                skipped.push(name);
                continue;
            };
            entries.push(Entry {
                path: name,
                kind,
                size: if kind == EntryKind::File {
                    meta.len()
                } else {
                    0
                },
                mtime_ns: mtime_ns(&meta),
                mode: meta.mode() & MODE_BITS,
                link,
            });
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    skipped.sort();
    Ok((Manifest { entries }, skipped))
}

/// A regular file of `root` opened for sending, never through a symlink:
/// not the file itself, not a folder on the way to it. Each folder is
/// opened from the one before (`openat`, `O_NOFOLLOW`), so one swapped for
/// a link mid-move is refused, and a pipe or device is refused without
/// waiting on it (`O_NONBLOCK`, then a regular-file check).
pub fn open_for_send(root: &Path, e: &Entry) -> io::Result<File> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let rel = safe_relative(&e.path).map_err(invalid)?;
    let c = |p: &std::ffi::OsStr| {
        std::ffi::CString::new(p.as_bytes()).map_err(|_| invalid("a path with a NUL"))
    };
    let open_at = |dir: libc::c_int, name: &std::ffi::CStr, flags: libc::c_int| {
        // SAFETY: a valid C string and an open folder (or AT_FDCWD).
        let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: a descriptor just opened, owned by nothing else.
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        }
    };
    let mut dir = open_at(
        libc::AT_FDCWD,
        &c(root.as_os_str())?,
        libc::O_RDONLY | libc::O_DIRECTORY,
    )?;
    let parts: Vec<_> = rel.components().collect();
    let Some((last, parents)) = parts.split_last() else {
        return Err(invalid("an empty path"));
    };
    for part in parents {
        dir = open_at(
            std::os::fd::AsRawFd::as_raw_fd(&dir),
            &c(part.as_os_str())?,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )?;
    }
    let fd = open_at(
        std::os::fd::AsRawFd::as_raw_fd(&dir),
        &c(last.as_os_str())?,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
    )?;
    let f = File::from(fd);
    if !f.metadata()?.file_type().is_file() {
        return Err(invalid(format!("{} is not a file", e.path)));
    }
    Ok(f)
}

/// The permission bits of a project folder, for `Staging::finish_full`.
pub fn root_mode(root: &Path) -> io::Result<u32> {
    let m = fs::metadata(root)?;
    if !m.is_dir() {
        return Err(invalid(format!("{} is not a folder", root.display())));
    }
    Ok(m.mode() & MODE_BITS)
}

/// Sets a path's modification (and access) time without following a link.
fn set_mtime(path: &Path, mtime_ns: i128) -> io::Result<()> {
    let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| invalid("a NUL in a path"))?;
    let ts = libc::timespec {
        tv_sec: (mtime_ns.div_euclid(1_000_000_000)) as libc::time_t,
        tv_nsec: (mtime_ns.rem_euclid(1_000_000_000)) as libc::c_long,
    };
    let times = [ts, ts];
    // SAFETY: a valid C string and two timespecs.
    let r = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            c.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Every folder between `base` and `rel`'s parent is a real folder (never a
/// symlink); missing ones are made when `make`.
fn real_parents(base: &Path, rel: &Path, make: bool) -> io::Result<()> {
    let mut at = base.to_path_buf();
    let Some(parent) = rel.parent() else {
        return Ok(());
    };
    for c in parent.components() {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(invalid(format!("{} is not a folder", at.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound && make => fs::create_dir(&at)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Incoming files, written beside the project in `.<name>.zetty-move-<id>`
/// (`0700`) and swapped in only by `finish_full` or `finish_sync`. Dropped
/// unfinished, it is removed.
pub struct Staging {
    root: PathBuf,
    dir: PathBuf,
    written: Vec<Entry>,
    done: bool,
}

impl Staging {
    pub fn new(target_root: &Path, id: &str) -> io::Result<Staging> {
        let (Some(parent), Some(name)) = (target_root.parent(), target_root.file_name()) else {
            return Err(invalid("the project folder has no parent"));
        };
        if id.is_empty() || id.contains(['/', '\0']) {
            return Err(invalid("not a move id"));
        }
        fs::create_dir_all(parent)?;
        let dir = parent.join(format!(".{}.zetty-move-{id}", name.to_string_lossy()));
        if fs::symlink_metadata(&dir).is_ok() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        Ok(Staging {
            root: target_root.to_path_buf(),
            dir,
            written: Vec::new(),
            done: false,
        })
    }

    /// One entry, its bytes read from `data` (a file's `size` of them).
    pub fn write(&mut self, e: &Entry, data: &mut dyn Read) -> io::Result<()> {
        let rel = safe_relative(&e.path).map_err(invalid)?;
        real_parents(&self.dir, &rel, true)?;
        let at = self.dir.join(&rel);
        match e.kind {
            EntryKind::Dir => match fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_dir() => {}
                Ok(_) => return Err(invalid(format!("{} sent twice", e.path))),
                Err(_) => fs::create_dir(&at)?,
            },
            EntryKind::Symlink => {
                let to = e
                    .link
                    .as_deref()
                    .ok_or_else(|| invalid("a symlink with no target"))?;
                symlink(to, &at)?;
            }
            EntryKind::File => {
                let mut f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .mode(0o600)
                    .open(&at)?;
                let copied = io::copy(&mut data.take(e.size), &mut f)?;
                if copied != e.size {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("{} arrived short", e.path),
                    ));
                }
                f.flush()?;
                fs::set_permissions(&at, fs::Permissions::from_mode(e.mode & MODE_BITS))?;
                set_mtime(&at, e.mtime_ns)?;
            }
        }
        if e.kind == EntryKind::Symlink {
            set_mtime(&at, e.mtime_ns)?;
        }
        self.written.push(e.clone());
        Ok(())
    }

    /// Folders' modes and times, deepest first (writing into a folder moves
    /// its time), under `base`.
    fn settle_dirs(&self, base: &Path) -> io::Result<()> {
        let mut dirs: Vec<&Entry> = self
            .written
            .iter()
            .filter(|e| e.kind == EntryKind::Dir)
            .collect();
        dirs.sort_by(|a, b| b.path.cmp(&a.path));
        for d in dirs {
            let at = base.join(&d.path);
            fs::set_permissions(&at, fs::Permissions::from_mode(d.mode & MODE_BITS))?;
            set_mtime(&at, d.mtime_ns)?;
        }
        Ok(())
    }

    /// The staging folder becomes the project, which must not exist yet,
    /// with the source folder's mode (`root_mode` there); unknown, it stays
    /// private (`0700`).
    pub fn finish_full(mut self, root_mode: Option<u32>) -> io::Result<()> {
        if fs::symlink_metadata(&self.root).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", self.root.display()),
            ));
        }
        self.settle_dirs(&self.dir)?;
        let mode = root_mode.map_or(0o700, |m| m & MODE_BITS);
        fs::set_permissions(&self.dir, fs::Permissions::from_mode(mode))?;
        fs::rename(&self.dir, &self.root)?;
        self.done = true;
        Ok(())
    }

    /// Into the existing project: `delete` first (children before their
    /// folders), then each staged path in place of the old one, then the
    /// folders' modes and times; the staging folder goes.
    pub fn finish_sync(mut self, delete: &[String]) -> io::Result<()> {
        for path in delete {
            let rel = safe_relative(path).map_err(invalid)?;
            real_parents(&self.root, &rel, false)?;
            let at = self.root.join(&rel);
            match fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_dir() => fs::remove_dir(&at)?,
                Ok(_) => fs::remove_file(&at)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let mut order = self.written.clone();
        order.sort_by(|a, b| a.path.cmp(&b.path));
        for e in &order {
            let rel = safe_relative(&e.path).map_err(invalid)?;
            real_parents(&self.root, &rel, true)?;
            let (from, to) = (self.dir.join(&rel), self.root.join(&rel));
            let there = fs::symlink_metadata(&to).ok();
            match (e.kind, there) {
                (EntryKind::Dir, Some(m)) if m.file_type().is_dir() => {}
                (EntryKind::Dir, Some(_)) => {
                    fs::remove_file(&to)?;
                    fs::create_dir(&to)?;
                }
                (EntryKind::Dir, None) => fs::create_dir(&to)?,
                (_, Some(m)) if m.file_type().is_dir() => {
                    fs::remove_dir(&to)?;
                    fs::rename(&from, &to)?;
                }
                _ => fs::rename(&from, &to)?,
            }
        }
        self.settle_dirs(&self.root)?;
        fs::remove_dir_all(&self.dir)?;
        self.done = true;
        Ok(())
    }

    /// Removes what arrived; the project is as it was.
    pub fn abandon(mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        self.done = true;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, mtime_ns: i128, mode: u32, len: u64) -> Entry {
        Entry {
            path: path.into(),
            kind: EntryKind::File,
            size: len,
            mtime_ns,
            mode,
            link: None,
        }
    }

    #[test]
    fn scan_records_links_without_following() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), "hi").unwrap();
        symlink("/etc", root.join("etc")).unwrap();
        let m = scan(&root).unwrap();
        let paths: Vec<&str> = m.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["a.txt", "etc"]);
        assert_eq!(m.entries[1].kind, EntryKind::Symlink);
        assert_eq!(m.entries[1].link.as_deref(), Some("/etc"));
        assert_eq!(m.entries[0].size, 2);
    }

    #[test]
    fn writer_refuses_escapes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let mut st = Staging::new(&root, "t1").unwrap();
        let abs = format!("/tmp/zetty-move-escape-{}", std::process::id());
        for bad in ["../x", abs.as_str()] {
            assert!(
                st.write(&file(bad, 0, 0o644, 1), &mut &b"x"[..]).is_err(),
                "{bad}"
            );
        }
        let link = Entry {
            path: "l".into(),
            kind: EntryKind::Symlink,
            size: 0,
            mtime_ns: 0,
            mode: 0o777,
            link: Some(outside.display().to_string()),
        };
        st.write(&link, &mut &b""[..]).unwrap();
        assert!(st.write(&file("l/x", 0, 0o644, 1), &mut &b"x"[..]).is_err());
        assert!(!outside.join("x").exists());
        assert!(!std::path::Path::new(&abs).exists());
        assert!(!tmp.path().join("x").exists());
    }

    #[test]
    fn full_copy_lands_all_or_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        let entries = [
            file("a", 1_600_000_000_123_456_789, 0o600, 1),
            file("b", 1_600_000_001_000_000_000, 0o755, 1),
            file("c", 1_600_000_002_000_000_000, 0o644, 1),
        ];
        let mut st = Staging::new(&root, "t2").unwrap();
        for e in &entries {
            st.write(e, &mut &b"x"[..]).unwrap();
        }
        st.abandon();
        assert!(!root.exists());
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "staging left behind"
        );
        let mut st = Staging::new(&root, "t3").unwrap();
        for e in &entries {
            st.write(e, &mut &b"x"[..]).unwrap();
        }
        st.finish_full(Some(0o750)).unwrap();
        let m = scan(&root).unwrap();
        for (got, sent) in m.entries.iter().zip(&entries) {
            assert_eq!(got.path, sent.path);
            assert_eq!(got.mode, sent.mode, "{}", sent.path);
            assert_eq!(got.mtime_ns, sent.mtime_ns, "{}", sent.path);
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn sync_replaces_and_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a"), "old").unwrap();
        std::fs::write(root.join("gone"), "bye").unwrap();
        let mut st = Staging::new(&root, "t4").unwrap();
        st.write(
            &file("a", 1_600_000_000_000_000_000, 0o644, 3),
            &mut &b"new"[..],
        )
        .unwrap();
        st.finish_sync(&["gone".to_owned()]).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "new");
        assert!(!root.join("gone").exists());
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            1,
            "staging left behind"
        );
        let mode = std::fs::metadata(root.join("a"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o644);
    }

    #[test]
    fn open_for_send_does_not_follow_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("secret"), "s").unwrap();
        symlink(tmp.path().join("secret"), tmp.path().join("l")).unwrap();
        let e = Entry {
            path: "l".into(),
            kind: EntryKind::File,
            size: 1,
            mtime_ns: 0,
            mode: 0o644,
            link: None,
        };
        assert!(open_for_send(tmp.path(), &e).is_err());
    }

    // Security review 2026-12-29: a symlinked folder is not a way out of
    // the project when sending.
    #[test]
    fn open_for_send_does_not_follow_a_linked_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, elsewhere) = (tmp.path().join("p"), tmp.path().join("elsewhere"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("secret"), "s").unwrap();
        symlink(&elsewhere, root.join("l")).unwrap();
        let mut e = file("l/secret", 0, 0o644, 1);
        assert!(open_for_send(&root, &e).is_err());
        std::fs::create_dir(root.join("d")).unwrap();
        e.path = "d".into();
        assert!(
            open_for_send(&root, &e).is_err(),
            "a folder is not a file to send"
        );
    }

    // Security review 2026-12-29: a peer cannot plant setuid or setgid
    // files, and a full copy's folder takes the source's mode, never wider.
    #[test]
    fn modes_lose_setuid_and_the_root_keeps_the_sources_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        let mut st = Staging::new(&root, "t5").unwrap();
        st.write(&file("run", 0, 0o4755, 1), &mut &b"x"[..])
            .unwrap();
        let mut dir = file("shared", 0, 0o2775, 0);
        dir.kind = EntryKind::Dir;
        st.write(&dir, &mut &b""[..]).unwrap();
        st.finish_full(None).unwrap();
        let mode =
            |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&root.join("run")), 0o755);
        assert_eq!(mode(&root.join("shared")), 0o775);
        assert_eq!(mode(&root), 0o700, "an unknown mode stays private");
        let m = scan(&root).unwrap();
        assert!(m.entries.iter().all(|e| e.mode & !0o777 == 0));
    }

    // Security review 2026-12-29: a pipe in the project fails at once
    // instead of blocking the send forever.
    #[test]
    fn open_for_send_refuses_a_pipe_without_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("f");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let root = tmp.path().to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(open_for_send(&root, &file("f", 0, 0o600, 0)).is_err());
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap(),
            "a pipe was opened for sending"
        );
    }

    // Security review 2026-12-29: the mode is the folder's that is read,
    // through a symlinked root.
    #[test]
    fn root_mode_reads_through_a_linked_root() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&real, tmp.path().join("link")).unwrap();
        assert_eq!(root_mode(&tmp.path().join("link")).unwrap(), 0o700);
        std::fs::write(tmp.path().join("plain"), "").unwrap();
        assert!(root_mode(&tmp.path().join("plain")).is_err());
    }
}
