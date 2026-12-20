//! The server's state directory: what must survive a reboot (the
//! workspace, screen snapshots, the boot it last ran in). Sockets live in the
//! runtime directory instead (`dirs`).

use std::io;
use std::path::PathBuf;

use zetty_proto::local::ensure_private_dir;

pub struct StateDirs {
    pub root: PathBuf,
    pub workspace: PathBuf,
    pub snapshots: PathBuf,
    pub boot: PathBuf,
    pub accounts: PathBuf,
}

fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))
}

fn default_root() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Ok(home()?.join("Library/Application Support/Zetty/server"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
            Some(s) => Ok(PathBuf::from(s).join("zetty")),
            None => Ok(home()?.join(".local/state/zetty")),
        }
    }
}

impl StateDirs {
    /// `ZETTY_STATE_DIR` if set; else `state` inside `ZETTY_SERVER_DIR` if
    /// that is set, so a test or development server never loads or
    /// overwrites the real workspace; else the platform's state directory.
    pub fn resolve() -> io::Result<StateDirs> {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let root = match (var("ZETTY_STATE_DIR"), var("ZETTY_SERVER_DIR")) {
            (Some(r), _) => PathBuf::from(r),
            (None, Some(server)) => PathBuf::from(server).join("state"),
            (None, None) => default_root()?,
        };
        StateDirs::at(std::path::absolute(root)?)
    }

    pub fn at(root: PathBuf) -> io::Result<StateDirs> {
        let dirs = StateDirs {
            workspace: root.join("workspace.json"),
            snapshots: root.join("snapshots"),
            boot: root.join("boot-id"),
            accounts: root.join("accounts.json"),
            root,
        };
        ensure_private_dir(&dirs.root)?;
        ensure_private_dir(&dirs.snapshots)?;
        Ok(dirs)
    }
}

/// Changes with every boot: macOS `kern.bootsessionuuid`, Linux's boot_id.
/// `ZETTY_BOOT_ID` is added to it, so tests can act out a reboot by
/// changing it; added, not put in its place, so one left set where a real
/// server runs cannot hide a real reboot.
pub fn boot_id() -> io::Result<String> {
    boot_id_with(
        std::env::var_os("ZETTY_BOOT_ID")
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string_lossy().into_owned()),
    )
}

/// `boot_id`, with `stand_in` for `ZETTY_BOOT_ID`.
pub fn boot_id_with(stand_in: Option<String>) -> io::Result<String> {
    let system = system_boot_id()?;
    Ok(match stand_in {
        Some(id) => format!("{system}+{id}"),
        None => system,
    })
}

fn system_boot_id() -> io::Result<String> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 128];
        let mut len = buf.len();
        let name = c"kern.bootsessionuuid";
        // SAFETY: sysctlbyname writes at most `len` bytes into `buf`.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let s = String::from_utf8_lossy(&buf[..len])
            .trim_end_matches('\0')
            .trim()
            .to_owned();
        Ok(s)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .to_owned())
    }
}
