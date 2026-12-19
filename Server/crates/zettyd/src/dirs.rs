//! Where the supervisor keeps its socket, its lock and its holders.

use std::io;
use std::path::PathBuf;

use zetty_proto::local::{check_socket_path, ensure_private_dir, socket_path};

pub struct ServerDirs {
    pub root: PathBuf,
    pub holders: PathBuf,
    pub socket: PathBuf,
    pub lock: PathBuf,
}

fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

/// Sockets need a short path (`sun_path`), so the runtime directory is
/// `/tmp/zetty-<uid>` on macOS (Application Support is for saved state), and
/// `$XDG_RUNTIME_DIR/zetty` on Linux.
fn default_root() -> PathBuf {
    #[cfg(not(target_os = "macos"))]
    if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(run).join("zetty");
    }
    PathBuf::from(format!("/tmp/zetty-{}", uid()))
}

impl ServerDirs {
    /// `ZETTY_SERVER_DIR` if set, else the default. Checks every socket path
    /// fits (a holder's at the longest name) before creating anything.
    pub fn resolve() -> io::Result<ServerDirs> {
        let root = std::env::var_os("ZETTY_SERVER_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_root);
        ServerDirs::at(std::path::absolute(root)?)
    }

    /// Where the directories are, creating and checking nothing: for a
    /// client such as `zettyd relay`, which must not make a server's
    /// directory, and checks it itself.
    pub fn locate() -> io::Result<ServerDirs> {
        let root = std::env::var_os("ZETTY_SERVER_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_root);
        let root = std::path::absolute(root)?;
        Ok(ServerDirs {
            holders: root.join("holders"),
            socket: root.join("zettyd.sock"),
            lock: root.join("zettyd.lock"),
            root,
        })
    }

    pub fn at(root: PathBuf) -> io::Result<ServerDirs> {
        let dirs = ServerDirs {
            holders: root.join("holders"),
            socket: root.join("zettyd.sock"),
            lock: root.join("zettyd.lock"),
            root,
        };
        check_socket_path(&dirs.socket)?;
        check_socket_path(&socket_path(&dirs.holders, &"x".repeat(64)))?;
        ensure_private_dir(&dirs.root)?;
        ensure_private_dir(&dirs.holders)?;
        Ok(dirs)
    }
}
