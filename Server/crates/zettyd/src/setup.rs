//! `zettyd setup [--off]`: what agents in the server's panes need to report
//! back. Claude Code hooks in `~/.claude` and each Claude account's folder,
//! Codex's `notify` in `~/.codex` and each Codex account's (chained in front
//! of what was there), and the Claude Code mod copied to
//! `~/.zetty/mods/zetty-bridge` (the folder the app copies it to as well).
//! A marker in the state folder says setup is on, and for which home:
//! `serve` repeats it at start for that home (not its own `HOME`, which a
//! LaunchAgent for another home does not carry), and the panes it starts
//! get `ZETTY_BIN` and the mod.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use zetty_model::accounts::Account;
use zetty_model::agents::Harness;
use zetty_model::setup::{
    BIN_VAR, CodexInstall, MOD_MANIFEST, MOD_NAME, PLUGIN_DIRS_VAR, codex_install, codex_uninstall,
    mod_needs_install, plugin_dirs, settings_loading_mod,
};

use crate::claude_hooks;

pub fn marker(state_root: &Path) -> PathBuf {
    state_root.join("setup-on")
}

/// What setup did, line by line, and what it could not do.
#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<String>,
    pub failed: Vec<String>,
}

impl Report {
    fn note(&mut self, what: Result<Option<String>, String>) {
        match what {
            Ok(Some(line)) => self.done.push(line),
            Ok(None) => {}
            Err(e) => self.failed.push(e),
        }
    }
}

pub struct Setup {
    pub home: PathBuf,
    /// The folder holding `zetty-rs`.
    pub bin: PathBuf,
    pub state_root: PathBuf,
    pub accounts: Vec<Account>,
    /// The mod to copy: `$ZETTY_MOD_DIR`, else `<bin>/../share/zetty/mods/zetty-bridge`.
    pub mod_source: Option<PathBuf>,
}

fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// The folder zettyd runs from, which holds `zetty-rs` too; an installed
/// version's through `current`, so hooks and units outlive an update.
pub fn bin_dir() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(crate::update::stable_bin(
        exe.parent().unwrap_or(Path::new("")),
    ))
}

/// The home setup was turned on for, as its marker names it; none for a
/// marker written before it named one.
pub fn marked_home(state_root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(marker(state_root)).ok()?;
    let home = text.trim();
    (!home.is_empty()).then(|| PathBuf::from(home))
}

impl Setup {
    /// For `HOME`: what `zettyd setup` applies, and records in its marker.
    pub fn new(state_root: PathBuf, accounts: Vec<Account>) -> io::Result<Setup> {
        Setup::for_home(state_root, accounts, home()?)
    }

    /// For the home setup was turned on for (`marked_home`), else `HOME`:
    /// what `serve` repeats.
    pub fn as_marked(state_root: PathBuf, accounts: Vec<Account>) -> io::Result<Setup> {
        match marked_home(&state_root) {
            Some(h) => Setup::for_home(state_root, accounts, h),
            None => Setup::new(state_root, accounts),
        }
    }

    fn for_home(state_root: PathBuf, accounts: Vec<Account>, home: PathBuf) -> io::Result<Setup> {
        let bin = bin_dir()?;
        let mod_source = match std::env::var_os("ZETTY_MOD_DIR").filter(|v| !v.is_empty()) {
            Some(d) => Some(PathBuf::from(d)),
            None => Some(bin.join("../share/zetty/mods").join(MOD_NAME)),
        }
        .filter(|d| d.join(MOD_MANIFEST).is_file());
        Ok(Setup {
            home,
            bin,
            state_root,
            accounts,
            mod_source,
        })
    }

    fn zetty_rs(&self) -> String {
        self.bin.join("zetty-rs").display().to_string()
    }

    /// The app's hook script, which the app installs beside its mod.
    fn app_is_set_up(&self) -> bool {
        self.home.join(".zetty/hooks/zetty-hook.py").is_file()
    }

    fn mod_path(&self) -> PathBuf {
        installed_mod(&self.home)
    }

    /// The default folder and each account's, for one harness: only those
    /// that exist (a harness that is not installed is left alone).
    fn folders(&self, harness: Harness, default: &str) -> Vec<PathBuf> {
        std::iter::once(self.home.join(default))
            .chain(
                self.accounts
                    .iter()
                    .filter(|a| a.harness == harness)
                    .map(|a| PathBuf::from(&a.config_dir)),
            )
            .filter(|d| d.is_dir())
            .collect()
    }

    /// Turns setup on. Each part is tried even when another fails.
    pub fn on(&self) -> Report {
        let mut r = Report::default();
        r.note(write_marker(&self.state_root, &self.home));
        let program = self.zetty_rs();
        let have_mod = match &self.mod_source {
            Some(src) => {
                r.note(copy_mod(src, &self.mod_path()));
                true
            }
            None => self.mod_path().join(MOD_MANIFEST).is_file(),
        };
        for dir in self.folders(Harness::Claude, ".claude") {
            let file = dir.join("settings.json");
            r.note(
                claude_hooks::install(&file, &program)
                    .map(|changed| changed.then(|| format!("claude hooks in {}", file.display()))),
            );
            if have_mod {
                r.note(settings_mod(&file, &self.mod_path(), true));
            }
        }
        for dir in self.folders(Harness::Codex, ".codex") {
            r.note(codex_on(&dir, &program));
        }
        r
    }

    /// Takes all of it out. The mod's copy and its plugin-folder entries go
    /// too, unless the app is set up here (its hook script is in place): it
    /// uses the same folder and entry, and a Claude it started would lose
    /// its module.
    pub fn off(&self) -> Report {
        let mut r = Report::default();
        let app_uses_mod = self.app_is_set_up();
        for dir in self.folders(Harness::Claude, ".claude") {
            let file = dir.join("settings.json");
            r.note(
                claude_hooks::uninstall(&file).map(|changed| {
                    changed.then(|| format!("claude hooks out of {}", file.display()))
                }),
            );
            if !app_uses_mod {
                r.note(settings_mod(&file, &self.mod_path(), false));
            }
        }
        for dir in self.folders(Harness::Codex, ".codex") {
            r.note(codex_off(&dir));
        }
        let installed = self.mod_path();
        if installed.exists() && !app_uses_mod {
            r.note(
                std::fs::remove_dir_all(&installed)
                    .map(|()| Some(format!("removed {}", installed.display())))
                    .map_err(|e| format!("cannot remove {}: {e}", installed.display())),
            );
        }
        let m = marker(&self.state_root);
        if m.exists() {
            r.note(
                std::fs::remove_file(&m)
                    .map(|()| None)
                    .map_err(|e| format!("cannot remove {}: {e}", m.display())),
            );
        }
        r
    }
}

pub fn installed_mod(home: &Path) -> PathBuf {
    home.join(".zetty/mods").join(MOD_NAME)
}

fn write_marker(state_root: &Path, home: &Path) -> Result<Option<String>, String> {
    let m = marker(state_root);
    if marked_home(state_root).as_deref() == Some(home) {
        return Ok(None);
    }
    std::fs::write(&m, format!("{}\n", home.display()))
        .map(|()| None)
        .map_err(|e| format!("cannot write {}: {e}", m.display()))
}

/// The mod in (or out of) a settings file's own plugin list, when it has
/// one; a missing file stays missing.
fn settings_mod(file: &Path, mod_path: &Path, enabled: bool) -> Result<Option<String>, String> {
    let Some(mut settings) = claude_hooks::read_settings(file)? else {
        return Ok(None);
    };
    if !settings_loading_mod(&mut settings, &mod_path.display().to_string(), enabled) {
        return Ok(None);
    }
    claude_hooks::write_settings(file, &settings)?;
    Ok(Some(format!(
        "mod {} the plugin folders in {}",
        if enabled { "added to" } else { "taken out of" },
        file.display()
    )))
}

fn codex_on(dir: &Path, program: &str) -> Result<Option<String>, String> {
    let file = dir.join("config.toml");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    let installed = codex_install(&text, &[program, "hook", "codex"])
        .map_err(|e| format!("{}: {e}", file.display()))?;
    match installed {
        CodexInstall::AlreadyInstalled => Ok(None),
        CodexInstall::Updated(text) => {
            write_keeping_link(&file, text.as_bytes())?;
            Ok(Some(format!("codex notify in {}", file.display())))
        }
    }
}

/// Our hook comes out of the chain wherever it sits, and the rest of the
/// chain stays: no backup to restore, so the app wrapping ours (or ours
/// wrapping the app's) never leaves either behind.
fn codex_off(dir: &Path) -> Result<Option<String>, String> {
    let file = dir.join("config.toml");
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(None);
    };
    match codex_uninstall(&text).map_err(|e| format!("{}: {e}", file.display()))? {
        Some(restored) => {
            write_keeping_link(&file, restored.as_bytes())?;
            Ok(Some(format!("codex notify out of {}", file.display())))
        }
        None => Ok(None),
    }
}

/// A user's file: through a temporary file, keeping an existing file's mode
/// and a link's link (its target rewritten), with nothing left beside it.
fn write_keeping_link(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: io::Error| format!("cannot write {}: {e}", file.display());
    match std::fs::canonicalize(file) {
        Ok(target) => claude_hooks::replace_in_place(&target, bytes).map_err(fail),
        Err(_) => {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let tmp = file.with_file_name(format!(".{name}.{}.zetty.tmp", std::process::id()));
            std::fs::write(&tmp, bytes)
                .and_then(|()| std::fs::rename(&tmp, file))
                .map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    fail(e)
                })
        }
    }
}

/// Brings the installed copy up to the shipped one when their versions
/// differ. Files are overwritten one by one, never the folder replaced (a
/// running Claude watches it), the repo's tests are left out, files the mod
/// no longer has go from `hooks/` and `types/`, and the manifest goes last
/// so a copy cut short is redone next time.
fn copy_mod(src: &Path, dest: &Path) -> Result<Option<String>, String> {
    let read = |p: &Path| std::fs::read(p.join(MOD_MANIFEST)).ok();
    if !mod_needs_install(read(src).as_deref(), read(dest).as_deref()) {
        return Ok(None);
    }
    let fail =
        |what: &Path, e: io::Error| format!("cannot copy the mod to {}: {e}", what.display());
    let mut files = Vec::new();
    list_files(src, Path::new(""), &mut files).map_err(|e| fail(src, e))?;
    files.retain(|rel| !rel.starts_with("tests") && rel != Path::new(MOD_MANIFEST));
    let copy = |rel: &Path| -> Result<(), String> {
        let to = dest.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail(dir, e))?;
        }
        let bytes = std::fs::read(src.join(rel)).map_err(|e| fail(&src.join(rel), e))?;
        write_keeping_link(&to, &bytes)
    };
    for rel in &files {
        copy(rel)?;
    }
    for folder in ["hooks", "types"] {
        let mut installed = Vec::new();
        let _ = list_files(&dest.join(folder), Path::new(folder), &mut installed);
        for rel in installed {
            if !files.contains(&rel) {
                let _ = std::fs::remove_file(dest.join(&rel));
            }
        }
    }
    copy(Path::new(MOD_MANIFEST))?;
    Ok(Some(format!("mod copied to {}", dest.display())))
}

/// Regular files under `dir`, relative to the mod's root; links are skipped.
fn list_files(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let rel = rel.join(entry.file_name());
        if kind.is_dir() {
            list_files(&entry.path(), &rel, out)?;
        } else if kind.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

/// What `serve` knows to give panes: its state folder, its `bin` and home.
static PANES: OnceLock<(PathBuf, PathBuf, PathBuf)> = OnceLock::new();

/// Called once by `serve`.
pub fn init_panes(state_root: PathBuf, bin: PathBuf, home: PathBuf) {
    let _ = PANES.set((state_root, bin, home));
}

/// The variables a new pane gets while setup is on (read at each start, so
/// `zettyd setup` takes effect without a restart): `ZETTY_BIN`, and the
/// mod added to Claude Code's plugin folders when its copy is in place.
pub fn pane_env(project_plugin_dirs: Option<&str>) -> Vec<(String, String)> {
    let Some((state, bin, home)) = PANES.get() else {
        return Vec::new();
    };
    if !marker(state).exists() {
        return Vec::new();
    }
    let mut env = vec![(
        BIN_VAR.to_owned(),
        bin.join("zetty-rs").display().to_string(),
    )];
    let installed = installed_mod(home);
    if installed.join(MOD_MANIFEST).is_file() {
        // A project's own plugin folders replace the server's in its
        // panes: the mod goes back beside them, as the app puts it.
        let existing = project_plugin_dirs
            .map(str::to_owned)
            .or_else(|| std::env::var(PLUGIN_DIRS_VAR).ok());
        if let Some(dirs) = plugin_dirs(existing.as_deref(), &installed.display().to_string(), true)
        {
            env.push((PLUGIN_DIRS_VAR.to_owned(), dirs));
        }
    }
    env
}
