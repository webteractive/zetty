//! Where the Tailscale node keeps its sign-in (its private keys among it).
//! macOS: one generic password in the login Keychain, never a file (a VM
//! that mounts the home folder would read the node key, and whoever holds it
//! *is* this server on the tailnet). Linux: `<state>/tailnet-state`, 0600.

use std::io;
use std::path::{Path, PathBuf};

/// The Keychain item's service, apart from the app's own
/// (`co.webteractive.zetty.tailscale-state`).
pub const SERVICE: &str = "co.webteractive.zetty.server.tailscale-state";

pub enum Saved {
    Nothing,
    Blob(Vec<u8>),
    /// There is one but it cannot be read (a denied prompt, a damaged
    /// item). The node must not start: an empty store would enroll a
    /// second device in place of this one.
    Unreadable(String),
    /// The login Keychain is locked: the item is readable once it is
    /// unlocked, so the start waits for that and is tried again.
    Locked,
}

/// What a Keychain read that failed with `code` means for the saved
/// sign-in.
pub fn keychain_error(code: i32, message: &str) -> Saved {
    // errSecItemNotFound
    const NOT_FOUND: i32 = -25300;
    // errSecInteractionNotAllowed: locked, and no way to ask for it (no
    // window session, as over SSH). Asks nothing, so trying again is free.
    const INTERACTION_NOT_ALLOWED: i32 = -25308;
    match code {
        NOT_FOUND => Saved::Nothing,
        INTERACTION_NOT_ALLOWED => Saved::Locked,
        _ => Saved::Unreadable(format!("the Keychain refused ({message})")),
    }
}

pub struct NodeState {
    /// The Keychain account: the state directory and this machine, so a
    /// test server never finds the real one and a Keychain moved to another
    /// machine never hands it this one's device.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    account: String,
    file: PathBuf,
    /// The test stand-in tailnet (debug builds): kept in the file on macOS
    /// too, so no test writes the Keychain.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    test_file: bool,
}

#[cfg(target_os = "macos")]
fn machine() -> Option<String> {
    let mut id = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    // SAFETY: gethostuuid writes 16 bytes.
    if unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) } != 0 {
        return None;
    }
    let hex: String = id.iter().map(|b| format!("{b:02X}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

impl NodeState {
    pub fn at(state_root: &Path) -> NodeState {
        #[cfg(target_os = "macos")]
        let account = match machine() {
            Some(m) => format!("{} @ {m}", state_root.display()),
            None => state_root.display().to_string(),
        };
        #[cfg(not(target_os = "macos"))]
        let account = state_root.display().to_string();
        NodeState {
            account,
            file: state_root.join("tailnet-state"),
            test_file: cfg!(debug_assertions)
                && std::env::var_os("ZETTY_TEST_TAILNET").is_some_and(|v| !v.is_empty()),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn load(&self) -> Saved {
        use security_framework::passwords::get_generic_password;
        if self.test_file {
            return self.load_file();
        }
        match get_generic_password(SERVICE, &self.account) {
            Ok(blob) if blob.is_empty() => Saved::Nothing,
            Ok(blob) => Saved::Blob(blob),
            Err(e) => keychain_error(e.code(), &e.to_string()),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn save(&self, blob: &[u8]) -> io::Result<()> {
        if self.test_file {
            return self.save_file(blob);
        }
        security_framework::passwords::set_generic_password(SERVICE, &self.account, blob)
            .map_err(io::Error::other)
    }

    /// Deletes the saved sign-in; none saved is not an error.
    #[cfg(target_os = "macos")]
    pub fn clear(&self) -> io::Result<()> {
        use security_framework::passwords::delete_generic_password;
        // errSecItemNotFound
        const NOT_FOUND: i32 = -25300;
        if self.test_file {
            return self.clear_file();
        }
        match delete_generic_password(SERVICE, &self.account) {
            Err(e) if e.code() != NOT_FOUND => Err(io::Error::other(e)),
            _ => Ok(()),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn clear(&self) -> io::Result<()> {
        self.clear_file()
    }

    fn clear_file(&self) -> io::Result<()> {
        for path in [self.file.clone(), crate::durable::backup_path(&self.file)?] {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    pub fn load(&self) -> Saved {
        self.load_file()
    }

    fn load_file(&self) -> Saved {
        match std::fs::read(&self.file) {
            Ok(blob) if blob.is_empty() => Saved::Nothing,
            Ok(blob) => Saved::Blob(blob),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Saved::Nothing,
            Err(e) => Saved::Unreadable(format!("{} is unreadable ({e})", self.file.display())),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn save(&self, blob: &[u8]) -> io::Result<()> {
        self.save_file(blob)
    }

    fn save_file(&self, blob: &[u8]) -> io::Result<()> {
        // 0600, and its backup with it.
        crate::durable::write(&self.file, blob)
    }
}

#[cfg(test)]
mod tests {
    use super::{Saved, keychain_error};

    #[test]
    fn a_locked_keychain_is_waited_for_not_unreadable() {
        assert!(matches!(keychain_error(-25308, "locked"), Saved::Locked));
        assert!(matches!(keychain_error(-25300, "none"), Saved::Nothing));
        // A denied or cancelled prompt asks again if tried: never retried.
        assert!(matches!(
            keychain_error(-128, "cancelled"),
            Saved::Unreadable(_)
        ));
    }
}
