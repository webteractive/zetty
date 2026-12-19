//! The macOS privacy grants pane programs need, as this binary (the holder
//! identity) holds them. A session's programs are charged to their holder
//! (it is spawned disclaimed), so a grant given to the holder reaches every
//! pane. Only the identity that asks gets a prompt, and only a process
//! judged as the holder reads the holder's status: zettyd runs this binary
//! in `--permissions` / `--request` mode, spawned as it spawns a session.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    FullDisk,
    Accessibility,
    ScreenRecording,
}

impl Grant {
    pub const ALL: [Grant; 3] = [
        Grant::FullDisk,
        Grant::Accessibility,
        Grant::ScreenRecording,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Grant::FullDisk => "full_disk",
            Grant::Accessibility => "accessibility",
            Grant::ScreenRecording => "screen_recording",
        }
    }

    pub fn parse(key: &str) -> Option<Grant> {
        Grant::ALL.into_iter().find(|g| g.key() == key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Granted,
    Missing,
    Unknown,
}

impl Status {
    pub fn key(self) -> &'static str {
        match self {
            Status::Granted => "granted",
            Status::Missing => "missing",
            Status::Unknown => "unknown",
        }
    }
}

/// Full Disk Access, read by opening a file only it unlocks (read-only; no
/// byte is read): opened is granted, refused is missing, anything else
/// (no such file, another error) is unknown, never granted.
pub fn full_disk_status_from(path: &Path) -> Status {
    match std::fs::File::open(path) {
        Ok(_) => Status::Granted,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Status::Missing,
        Err(_) => Status::Unknown,
    }
}

/// The user's own TCC database: readable only with Full Disk Access.
fn tcc_db() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/com.apple.TCC/TCC.db"))
}

/// The grant's status. Never prompts.
pub fn status(grant: Grant) -> Status {
    #[cfg(target_os = "macos")]
    {
        match grant {
            Grant::FullDisk => tcc_db().map_or(Status::Unknown, |p| full_disk_status_from(&p)),
            Grant::Accessibility => mac::granted(mac::accessibility()),
            Grant::ScreenRecording => mac::granted(mac::screen_recording()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (grant, tcc_db);
        Status::Unknown
    }
}

/// Asks for the grant as this identity: macOS's prompt for Accessibility
/// and Screen Recording (shown once; after that only System Settings
/// changes it). Full Disk Access has no prompt: its status is returned.
pub fn request(grant: Grant) -> Status {
    #[cfg(target_os = "macos")]
    {
        match grant {
            Grant::FullDisk => status(grant),
            Grant::Accessibility => mac::granted(mac::ask_accessibility()),
            Grant::ScreenRecording => mac::granted(mac::ask_screen_recording()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        status(grant)
    }
}

/// `{"supported": bool, "grants": [{"kind", "status"}…]}`, in `Grant::ALL`
/// order.
pub fn report() -> Value {
    let grants: Vec<Value> = Grant::ALL
        .into_iter()
        .map(|g| json!({ "kind": g.key(), "status": status(g).key() }))
        .collect();
    json!({ "supported": cfg!(target_os = "macos"), "grants": grants })
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::ptr;

    use super::Status;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
        static kAXTrustedCheckOptionPrompt: *const c_void;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const u8,
            value_callbacks: *const u8,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    pub fn granted(yes: bool) -> Status {
        if yes {
            Status::Granted
        } else {
            Status::Missing
        }
    }

    pub fn accessibility() -> bool {
        // SAFETY: no arguments; reads this process's trust.
        unsafe { AXIsProcessTrusted() != 0 }
    }

    pub fn screen_recording() -> bool {
        // SAFETY: no arguments; never prompts.
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    pub fn ask_accessibility() -> bool {
        // SAFETY: a one-entry CFDictionary of framework constants, released
        // after the call; a NULL dictionary is never passed on.
        unsafe {
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let options = CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            if options.is_null() {
                return accessibility();
            }
            let trusted = AXIsProcessTrustedWithOptions(options) != 0;
            CFRelease(options);
            trusted
        }
    }

    pub fn ask_screen_recording() -> bool {
        // SAFETY: no arguments.
        unsafe { CGRequestScreenCaptureAccess() }
    }
}
