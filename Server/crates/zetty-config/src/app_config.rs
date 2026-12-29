//! The app's config file (`~/.config/zetty/config`): parsed and written
//! exactly as the app's `AppConfig` did, so the app, zettyd and `zetty-rs`
//! read one file one way. Swift is the reference; `tests/fixtures/config`
//! pins every render, and the divergences (P1–P4) are listed in the slice 2
//! plan.
//!
//! The format: one `key = value` per line; a line whose first non-space
//! character is `#` is a comment (an inline `#` is not, so `#`-colors
//! survive); keys are case-insensitive, values trimmed. Zetty's own keys
//! are read here; any other key is a Ghostty directive and is forwarded to
//! the terminal verbatim, except a key in Zetty's namespaces
//! (`is_reserved_but_unsupported`), which is swallowed: libghostty rejects
//! its whole config over one key it does not know.

use serde::{Deserialize, Serialize};

use crate::text::{file_bool, file_duration, holdable, lines, swift_number, swift_trim};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarPosition {
    #[default]
    Left,
    Right,
}

/// Where the Sessions view (and the tile manager) appears.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionsViewMode {
    #[default]
    Drawer,
    Window,
}

macro_rules! words {
    ($t:ty { $($v:ident = $w:literal),* }) => {
        impl $t {
            pub fn word(self) -> &'static str {
                match self { $(Self::$v => $w),* }
            }
            pub fn from_word(word: &str) -> Option<Self> {
                match word { $($w => Some(Self::$v),)* _ => None }
            }
        }
    };
}
words!(AppearanceMode { System = "system", Dark = "dark", Light = "light" });
words!(SidebarPosition { Left = "left", Right = "right" });
words!(SessionsViewMode { Drawer = "drawer", Window = "window" });

/// A Ghostty directive forwarded verbatim. Order is kept and keys repeat
/// (`keybind`, `palette`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhosttyDirective {
    pub key: String,
    pub value: String,
}

/// A line of the prefix-key layer (`prefix`, `bind` or `copy-bind`), kept
/// as written (P4). Reading the chords stays in Swift.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyLine {
    pub key: String,
    pub value: String,
}

/// The per-pane file tree's preferences (`zetty-file-tree-*`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileTreeSettings {
    pub show_hidden: bool,
    pub respect_gitignore: bool,
    pub extra_ignores: Vec<String>,
    pub width: f64,
}

pub const DEFAULT_FILE_TREE_WIDTH: f64 = 220.0;

impl Default for FileTreeSettings {
    fn default() -> Self {
        FileTreeSettings {
            show_hidden: true,
            respect_gitignore: false,
            extra_ignores: Vec::new(),
            width: DEFAULT_FILE_TREE_WIDTH,
        }
    }
}

/// The app's configuration. Field for field the app's `AppConfig`; the key
/// layer is kept as lines (`key_lines`) plus `tmux_passthrough`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub appearance: AppearanceMode,
    pub theme_dark: String,
    pub theme_light: String,
    pub editor: Option<String>,
    pub preserve_sessions: bool,
    pub restore_scrollback: bool,
    pub restart_recovery: bool,
    pub zmx_auto_migrate: bool,
    pub server_enabled: bool,
    pub server_ssh_hosts: Vec<String>,
    pub check_updates: bool,
    pub serve_remote: bool,
    pub show_remote_machines: bool,
    pub show_hibernating_in_sidebar: bool,
    /// Seconds; 0 is off.
    pub hibernate_after: f64,
    pub hibernate_handoffs: bool,
    /// Seconds; 0 is off.
    pub free_background_panes_after: f64,
    pub notify_sound: bool,
    pub notify_badge: bool,
    pub notify_system: bool,
    pub claude_mod: bool,
    pub claude_tools: bool,
    pub sidebar_position: SidebarPosition,
    /// As written (a leading `~` unexpanded); `None` roots Home at the
    /// account's home. Resolve with `resolved_home_path`.
    pub home_path: Option<String>,
    pub sessions_view: SessionsViewMode,
    pub tile_manager_view: SessionsViewMode,
    /// Empty: no highlighting.
    pub viewer_highlight_command: String,
    pub viewer_max_bytes: i64,
    pub file_tree: FileTreeSettings,
    pub ghostty: Vec<GhosttyDirective>,
    pub key_lines: Vec<KeyLine>,
    pub tmux_passthrough: bool,
    /// Keys in Zetty's namespaces this build does not read: never
    /// forwarded, never written back.
    pub unsupported_keys: Vec<String>,
}

pub const DEFAULT_THEME_DARK: &str = "Twilight";
pub const DEFAULT_THEME_LIGHT: &str = "Daylight";
pub const DEFAULT_VIEWER_HIGHLIGHT_COMMAND: &str =
    "bat --style=plain --color=always --paging=never";
pub const DEFAULT_VIEWER_MAX_BYTES: i64 = 2_097_152;

/// Retired Zetty keys that must still never reach Ghostty.
pub const RETIRED_RESERVED_KEYS: &[&str] = &["confirm-quit", "notify-poke"];

/// What Zetty puts before the user's directives (the app's
/// `AppDelegate` defaults): libghostty reads them first, so the user's own
/// lines win.
pub const ZETTY_DEFAULT_DIRECTIVES: &[(&str, &str)] = &[
    ("shell-integration", "zsh"),
    ("shell-integration-features", "ssh-env,ssh-terminfo"),
];

/// Every key `AppConfig::parse` reads (lowercase).
pub const PARSED_KEYS: &[&str] = &[
    "appearance",
    "theme-dark",
    "theme-light",
    "editor",
    "preserve-sessions",
    "restore-scrollback",
    "check-updates",
    "hibernate-after",
    "free-background-panes-after",
    "notify-sound",
    "notify-badge",
    "notify-system",
    "zetty-claude-mod",
    "zetty-claude-tools",
    "sidebar-position",
    "viewer-highlight-command",
    "viewer-max-bytes",
    "zetty-home-path",
    "zetty-sessions-view",
    "zetty-tile-manager-view",
    "zetty-restart-recovery",
    "zetty-zmx-auto-migrate",
    "zetty-server",
    "zetty-server-ssh-hosts",
    "zetty-serve",
    "zetty-remote-machines",
    "zetty-sidebar-hibernating",
    "zetty-hibernate-handoffs",
    "zetty-file-tree-show-hidden",
    "zetty-file-tree-respect-gitignore",
    "zetty-file-tree-ignore",
    "zetty-file-tree-width",
    "zetty-tmux-passthrough",
    "prefix",
    "bind",
    "copy-bind",
];

/// A key that belongs to Zetty although this build does not read it:
/// a retired key, or one under `notify-` (grandfathered) or `zetty-` (the
/// namespace new keys use). Forwarding one would make libghostty drop the
/// whole config, the session-preservation `command` with it.
pub fn is_reserved_but_unsupported(key: &str) -> bool {
    RETIRED_RESERVED_KEYS.contains(&key) || key.starts_with("notify-") || key.starts_with("zetty-")
}

/// `SSHServerHost.isValid`: a name or `user@name` ssh can take as a
/// destination and never as an option: ASCII letters, digits and `_`
/// first, then also `.`, `_`, `@`, `-`; at most 255 bytes.
pub fn ssh_host_valid(host: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    match host.chars().next() {
        Some(first) if host.len() <= 255 && plain(first) => host
            .chars()
            .all(|c| plain(c) || matches!(c, '.' | '@' | '-')),
        _ => false,
    }
}

/// `SSHServerHost.usable`: trimmed, the valid ones, each once, in order.
pub fn ssh_hosts_usable(hosts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for host in hosts.iter().map(|h| swift_trim(h)) {
        if ssh_host_valid(host) && !out.iter().any(|h| h == host) {
            out.push(host.to_owned());
        }
    }
    out
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            appearance: AppearanceMode::System,
            theme_dark: DEFAULT_THEME_DARK.into(),
            theme_light: DEFAULT_THEME_LIGHT.into(),
            editor: None,
            preserve_sessions: true,
            restore_scrollback: true,
            restart_recovery: true,
            zmx_auto_migrate: true,
            server_enabled: false,
            server_ssh_hosts: Vec::new(),
            check_updates: true,
            serve_remote: false,
            show_remote_machines: false,
            show_hibernating_in_sidebar: false,
            hibernate_after: 0.0,
            hibernate_handoffs: true,
            free_background_panes_after: 0.0,
            notify_sound: true,
            notify_badge: true,
            notify_system: true,
            claude_mod: true,
            claude_tools: true,
            sidebar_position: SidebarPosition::Left,
            home_path: None,
            sessions_view: SessionsViewMode::Drawer,
            tile_manager_view: SessionsViewMode::Drawer,
            viewer_highlight_command: DEFAULT_VIEWER_HIGHLIGHT_COMMAND.into(),
            viewer_max_bytes: DEFAULT_VIEWER_MAX_BYTES,
            file_tree: FileTreeSettings::default(),
            ghostty: Vec::new(),
            key_lines: Vec::new(),
            tmux_passthrough: true,
            unsupported_keys: Vec::new(),
        }
    }
}

/// Swift's `Int(String)`: an optional sign and decimal digits that fit.
fn swift_int(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A positive width the file can be written back with (P2: finite, below
/// 2^63).
fn file_width(value: &str) -> Option<f64> {
    swift_number(value).filter(|w| *w > 0.0).and_then(holdable)
}

/// `Int(seconds)` for a duration line: whole seconds, toward zero.
fn whole(seconds: f64) -> i64 {
    seconds as i64
}

fn duration_text(seconds: f64) -> String {
    if seconds == 0.0 {
        "off".into()
    } else {
        whole(seconds).to_string()
    }
}

impl AppConfig {
    pub fn parse(text: &str) -> AppConfig {
        let mut c = AppConfig::default();
        for raw in lines(text) {
            let trimmed = swift_trim(raw);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some(eq) = trimmed.find('=') else {
                continue;
            };
            let raw_key = swift_trim(&trimmed[..eq]);
            let key = raw_key.to_lowercase();
            let value = swift_trim(&trimmed[eq + 1..]);
            if value.is_empty() {
                continue;
            }
            let lower = value.to_lowercase();
            let flag = file_bool(value);
            match key.as_str() {
                "appearance" => {
                    if let Some(mode) = AppearanceMode::from_word(&lower) {
                        c.appearance = mode;
                    }
                }
                "theme-dark" => c.theme_dark = value.into(),
                "theme-light" => c.theme_light = value.into(),
                "editor" => c.editor = Some(value.into()),
                "preserve-sessions" => c.preserve_sessions = flag,
                "restore-scrollback" => c.restore_scrollback = flag,
                "check-updates" => c.check_updates = flag,
                "hibernate-after" => c.hibernate_after = file_duration(value),
                "free-background-panes-after" => {
                    c.free_background_panes_after = file_duration(value)
                }
                "notify-sound" => c.notify_sound = flag,
                "notify-badge" => c.notify_badge = flag,
                "notify-system" => c.notify_system = flag,
                "zetty-claude-mod" => c.claude_mod = flag,
                "zetty-claude-tools" => c.claude_tools = flag,
                "sidebar-position" => {
                    if let Some(position) = SidebarPosition::from_word(&lower) {
                        c.sidebar_position = position;
                    }
                }
                "viewer-highlight-command" => {
                    c.viewer_highlight_command =
                        if ["off", "none", "false"].contains(&lower.as_str()) {
                            String::new()
                        } else {
                            value.into()
                        };
                }
                "viewer-max-bytes" => {
                    if let Some(bytes) = swift_int(value).filter(|b| *b > 0) {
                        c.viewer_max_bytes = bytes;
                    }
                }
                "zetty-home-path" => {
                    c.home_path = if ["off", "none", "default", "~"].contains(&lower.as_str()) {
                        None
                    } else {
                        Some(value.into())
                    };
                }
                "zetty-sessions-view" => {
                    c.sessions_view = SessionsViewMode::from_word(&lower).unwrap_or_default()
                }
                "zetty-tile-manager-view" => {
                    c.tile_manager_view = SessionsViewMode::from_word(&lower).unwrap_or_default();
                }
                "zetty-restart-recovery" => c.restart_recovery = flag,
                "zetty-zmx-auto-migrate" => c.zmx_auto_migrate = flag,
                "zetty-server" => c.server_enabled = flag,
                "zetty-server-ssh-hosts" => {
                    let hosts: Vec<String> = value.split(',').map(str::to_owned).collect();
                    c.server_ssh_hosts = ssh_hosts_usable(&hosts);
                }
                "zetty-serve" => c.serve_remote = flag,
                "zetty-remote-machines" => c.show_remote_machines = flag,
                "zetty-sidebar-hibernating" => c.show_hibernating_in_sidebar = flag,
                "zetty-hibernate-handoffs" => c.hibernate_handoffs = flag,
                "zetty-file-tree-show-hidden" => c.file_tree.show_hidden = flag,
                "zetty-file-tree-respect-gitignore" => c.file_tree.respect_gitignore = flag,
                "zetty-file-tree-ignore" => {
                    c.file_tree.extra_ignores = value
                        .split(',')
                        .map(swift_trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                "zetty-file-tree-width" => {
                    if let Some(width) = file_width(value) {
                        c.file_tree.width = width;
                    }
                }
                "zetty-tmux-passthrough" => c.tmux_passthrough = flag,
                "prefix" | "bind" | "copy-bind" => c.key_lines.push(KeyLine {
                    key,
                    value: value.into(),
                }),
                _ if is_reserved_but_unsupported(&key) => c.unsupported_keys.push(key),
                _ => c.ghostty.push(GhosttyDirective {
                    key: raw_key.into(),
                    value: value.into(),
                }),
            }
        }
        c
    }

    /// What libghostty gets: Zetty's defaults, then the user's directives.
    pub fn ghostty_directives(&self) -> Vec<GhosttyDirective> {
        ZETTY_DEFAULT_DIRECTIVES
            .iter()
            .map(|(k, v)| GhosttyDirective {
                key: (*k).into(),
                value: (*v).into(),
            })
            .chain(self.ghostty.iter().cloned())
            .collect()
    }

    /// The last occurrence of `key` (case-insensitive): Ghostty's last-wins.
    pub fn ghostty_value(&self, key: &str) -> Option<&str> {
        let needle = key.to_lowercase();
        self.ghostty
            .iter()
            .rev()
            .find(|d| d.key.to_lowercase() == needle)
            .map(|d| d.value.as_str())
    }

    /// A copy with `key` set: the last occurrence replaced in place and
    /// earlier ones dropped, or appended when absent; `None` removes every
    /// occurrence.
    pub fn setting_ghostty(&self, key: &str, value: Option<&str>) -> AppConfig {
        let needle = key.to_lowercase();
        let matches = |d: &GhosttyDirective| d.key.to_lowercase() == needle;
        let mut c = self.clone();
        let Some(value) = value else {
            c.ghostty.retain(|d| !matches(d));
            return c;
        };
        let Some(last) = c.ghostty.iter().rposition(matches) else {
            c.ghostty.push(GhosttyDirective {
                key: key.into(),
                value: value.into(),
            });
            return c;
        };
        c.ghostty = c
            .ghostty
            .iter()
            .enumerate()
            .filter_map(|(i, d)| match () {
                _ if !matches(d) => Some(d.clone()),
                _ if i == last => Some(GhosttyDirective {
                    key: d.key.clone(),
                    value: value.into(),
                }),
                _ => None,
            })
            .collect();
        c
    }

    /// The prefix the key layer was given last, as written.
    pub fn prefix_value(&self) -> Option<&str> {
        self.key_lines
            .iter()
            .rev()
            .find(|l| l.key == "prefix")
            .map(|l| l.value.as_str())
    }

    /// The `bind` and `copy-bind` lines, one per line, as the Settings
    /// editor shows them.
    pub fn binding_lines_text(&self) -> String {
        self.key_lines
            .iter()
            .filter(|l| l.key != "prefix")
            .map(|l| format!("{} = {}", l.key, l.value))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The user's Ghostty directives, one per line.
    pub fn ghostty_text(&self) -> String {
        self.ghostty
            .iter()
            .map(|d| format!("{} = {}", d.key, d.value))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Where Home is rooted: `home_path` with a leading `~` (alone or `~/`)
    /// expanded and trailing slashes trimmed, or `default_home`. `~name`
    /// is a real directory name, not another account's home. Pure: the
    /// caller checks the directory exists.
    pub fn resolved_home_path(&self, default_home: &str) -> String {
        let raw = self.home_path.as_deref().map(swift_trim).unwrap_or("");
        if raw.is_empty() {
            return default_home.into();
        }
        let mut path = if raw == "~" {
            default_home.to_owned()
        } else if let Some(rest) = raw.strip_prefix('~').filter(|r| r.starts_with('/')) {
            format!("{default_home}{rest}")
        } else {
            raw.to_owned()
        };
        while path.len() > 1 && path.ends_with('/') {
            path.pop();
        }
        path
    }

    /// What to write for `zetty-home-path` when `path` is picked:
    /// `~`-abbreviated inside `default_home`, or `None` for the home
    /// itself (the default). The inverse of `resolved_home_path`.
    pub fn home_path_value(path: &str, default_home: &str) -> Option<String> {
        let mut trimmed = swift_trim(path).to_owned();
        while trimmed.len() > 1 && trimmed.ends_with('/') {
            trimmed.pop();
        }
        if trimmed.is_empty() || trimmed == default_home {
            return None;
        }
        match trimmed
            .strip_prefix(default_home)
            .filter(|rest| rest.starts_with('/'))
        {
            Some(rest) => Some(format!("~{rest}")),
            None => Some(trimmed),
        }
    }

    /// The file as the app writes it, byte for byte (Swift's `rendered()`),
    /// except that every key-layer line is kept (P4).
    pub fn render(&self) -> String {
        let home = match &self.home_path {
            Some(path) => format!("zetty-home-path = {path}"),
            None => "# zetty-home-path = ~/Projects".into(),
        };
        let highlight = if self.viewer_highlight_command.is_empty() {
            "off"
        } else {
            self.viewer_highlight_command.as_str()
        };
        let mut out = format!(
            "# Zetty configuration
# Plain text, one `key = value` per line. A line starting with # is a comment.

# Appearance mode: system | dark | light
#   system -> follow the macOS appearance (uses theme-dark or theme-light)
#   dark   -> always use theme-dark
#   light  -> always use theme-light
appearance = {appearance}

# Color scheme for each appearance.
# Built-in schemes \u{2014} dark: Midnight, Nocturne, Frost, Twilight, Ember, Velvet,
#   Eclipse, Rosewood, Neon, Ukiyo \u{b7} light: Daylight, Paper, Glacier, Dawn,
#   Latte, Porcelain, Harvest, Citrus, Daybreak, Sakura
theme-dark  = {theme_dark}
theme-light = {theme_light}

# Keep terminal sessions alive across app quit/relaunch (zmx ships inside Zetty).
preserve-sessions = {preserve_sessions}

# Replay preserved panes' scrollback history when relaunch reattaches
# them (only meaningful with preserve-sessions = true).
restore-scrollback = {restore_scrollback}

# After a macOS restart, shutdown or logout, replay each preserved pane's
# last screen and resume the Claude/Codex session it was running.
zetty-restart-recovery = {restart_recovery}

# Move panes still running an older zmx onto the one bundled with Zetty
# once they are at rest (an idle shell keeps its screen, an idle Claude
# its conversation). Off: only a pane whose session ended comes back on it.
zetty-zmx-auto-migrate = {zmx_auto_migrate}

# Run Zetty's own session server in the background (a preview: panes
# still use zmx unless a project turns on Server Panes in its settings).
zetty-server = {server_enabled}

# Zetty servers to list over SSH while the server is on, comma-separated
# (a name or user@name from your ssh config; it must log in without a prompt).
zetty-server-ssh-hosts = {ssh_hosts}

# Check GitHub for newer Zetty releases and show an update pill.
check-updates = {check_updates}

# Let other Macs on your Tailscale connect to this one and see its
# workspace (only Macs signed in to Tailscale as you).
zetty-serve = {serve_remote}

# Show other Macs on your Tailscale in the sidebar.
zetty-remote-machines = {show_remote_machines}

# Auto-hibernate a project after it's idle and quiet (0/off = disabled,
# e.g. 60m or 2h). Frees its sessions/processes; waking spawns fresh shells.
hibernate-after = {hibernate_after}

# Show the Hibernating section (hibernated projects) in the sidebar.
zetty-sidebar-hibernating = {show_hibernating}

# Hibernating a project has each Claude or Codex pane compact its own
# conversation into a handoff first (/compact, in its chat), and waking
# resumes it instead of opening a bare shell (only with
# preserve-sessions = true).
zetty-hibernate-handoffs = {hibernate_handoffs}

# Release a background project's GPU surfaces after it's been out of view
# this long, while its shells keep running in their preserved sessions
# (0/off = disabled, e.g. 5m). Reclaims ~37MB per pane; the pane
# re-attaches with its scrollback when you switch back. Only affects
# panes that have a preserved session \u{2014} plain shells are never freed.
free-background-panes-after = {free_background}

# Agent needs-attention alerts: sound, Dock badge (attention-pane count),
# and macOS Notification Center (fires only while Zetty is in background).
notify-sound  = {notify_sound}
notify-badge  = {notify_badge}
notify-system = {notify_system}

# Claude Code integration: loads Zetty's mod into new Claude panes, which
# reports each pane's usage and rate limits back to Zetty.
zetty-claude-mod = {claude_mod}
# Whether that mod may also give the MODEL tools: show a file in the
# viewer, list this project's panes, open a pane, read one it opened.
zetty-claude-tools = {claude_tools}

# Which side of the window the project sidebar sits on: left | right
sidebar-position = {sidebar_position}

# Directory the permanent Home project is rooted at (new tabs and panes
# open here). Defaults to your home directory; `off` or `~` restores it.
{home}

# Where the Sessions view appears: docked to the bottom of the window,
# or in its own window. The detach and dock buttons rewrite this.
zetty-sessions-view = {sessions_view}

# Where the tile manager (saved tile views) appears \u{2014} the same choice.
zetty-tile-manager-view = {tile_manager_view}

# Syntax highlighting for the read-only file viewer: the file is piped
# through this command and its ANSI colors are rendered. `off` disables
# it. A missing or failing command falls back to plain text.
viewer-highlight-command = {highlight}

# Largest file the viewer will render, in bytes.
viewer-max-bytes = {viewer_max_bytes}

# Per-pane file tree (toggle from the pane gutter, or Ctrl+B e).
# Defaults show the raw filesystem; filtering is opt-in.
zetty-file-tree-show-hidden = {show_hidden}
zetty-file-tree-respect-gitignore = {respect_gitignore}
zetty-file-tree-ignore = {ignores}
zetty-file-tree-width = {width}
",
            appearance = self.appearance.word(),
            theme_dark = self.theme_dark,
            theme_light = self.theme_light,
            preserve_sessions = self.preserve_sessions,
            restore_scrollback = self.restore_scrollback,
            restart_recovery = self.restart_recovery,
            zmx_auto_migrate = self.zmx_auto_migrate,
            server_enabled = self.server_enabled,
            ssh_hosts = self.server_ssh_hosts.join(", "),
            check_updates = self.check_updates,
            serve_remote = self.serve_remote,
            show_remote_machines = self.show_remote_machines,
            hibernate_after = duration_text(self.hibernate_after),
            show_hibernating = self.show_hibernating_in_sidebar,
            hibernate_handoffs = self.hibernate_handoffs,
            free_background = duration_text(self.free_background_panes_after),
            notify_sound = self.notify_sound,
            notify_badge = self.notify_badge,
            notify_system = self.notify_system,
            claude_mod = self.claude_mod,
            claude_tools = self.claude_tools,
            sidebar_position = self.sidebar_position.word(),
            sessions_view = self.sessions_view.word(),
            tile_manager_view = self.tile_manager_view.word(),
            viewer_max_bytes = self.viewer_max_bytes,
            show_hidden = self.file_tree.show_hidden,
            respect_gitignore = self.file_tree.respect_gitignore,
            ignores = self.file_tree.extra_ignores.join(", "),
            width = whole(self.file_tree.width),
        );
        if let Some(editor) = self.editor.as_deref().filter(|e| !e.is_empty()) {
            out.push_str(&format!(
                "# App used by Settings \u{2192} \"Open in Editor\" (app name or bundle id).\neditor = {editor}\n"
            ));
        }
        out.push_str(&format!(
            "# While tmux or screen runs in a pane, its prefix goes to it (Ctrl+B d
# detaches) instead of arming Zetty's prefix layer. \u{2318} shortcuts still work.
zetty-tmux-passthrough = {}
",
            self.tmux_passthrough
        ));
        if !self.key_lines.is_empty() {
            out.push_str(
                "# Prefix-key layer (tmux-style). `prefix = <chord>`, then repeated
# `bind = <chord> <command>` / `copy-bind = <chord> <command>` lines.
",
            );
            for line in &self.key_lines {
                out.push_str(&format!("{} = {}\n", line.key, line.value));
            }
        }
        out.push_str(
            "# Paste any ghostty config lines below \u{2014} they're forwarded to the terminal
# as-is (e.g. font-family, font-size, cursor-style, window-padding-x, keybind).
",
        );
        for d in &self.ghostty {
            out.push_str(&format!("{} = {}\n", d.key, d.value));
        }
        out
    }
}

/// The starter file written on first launch (`AppConfig.defaultFileContents`).
pub const DEFAULT_FILE: &str = "# Zetty configuration
# Plain text, one `key = value` per line. Text after # is a comment.

# Appearance mode: system | dark | light
#   system -> follow the macOS appearance (uses theme-dark or theme-light)
#   dark   -> always use theme-dark
#   light  -> always use theme-light
appearance = system

# Color scheme for each appearance.
# Built-in schemes \u{2014} dark: Midnight, Nocturne, Frost, Twilight, Ember, Velvet,
#   Eclipse, Rosewood, Neon, Ukiyo \u{b7} light: Daylight, Paper, Glacier, Dawn,
#   Latte, Porcelain, Harvest, Citrus, Daybreak, Sakura
theme-dark  = Twilight
theme-light = Daylight

# App used by Settings \u{2192} \"Open in Editor\" (an app name like Zed, or a bundle
# id like dev.zed.Zed). When unset, the system default app for the file opens.
# editor = Zed

# Keep terminal sessions alive across app quit/relaunch, using the zmx
# that ships inside Zetty. Also toggleable in Settings (\u{2318},).
preserve-sessions = true

# Replay preserved panes' scrollback history when relaunch reattaches
# them (only meaningful with preserve-sessions = true).
restore-scrollback = true

# Agent needs-attention alerts: sound, Dock badge (attention-pane count),
# and macOS Notification Center (fires only while Zetty is in background).
notify-sound  = true
notify-badge  = true
notify-system = true

# Claude Code integration: loads Zetty's mod into new Claude panes, which
# reports each pane's usage and rate limits back to Zetty.
zetty-claude-mod = true
# Whether that mod may also give the MODEL tools: show a file in the
# viewer, list this project's panes, open a pane, read one it opened.
zetty-claude-tools = true

# Which side of the window the project sidebar sits on: left | right
sidebar-position = left

# Directory the permanent Home project is rooted at \u{2014} its new tabs and panes
# open here. Defaults to your home directory; `off` or `~` restores that.
# zetty-home-path = ~/Projects

# tmux-style prefix key layer. Ctrl+B then a key: % \" split \u{b7} h/j/k/l or
# arrows focus panes \u{b7} o cycle \u{b7} x close \u{b7} z zoom \u{b7} c new tab \u{b7} n/p/1-9
# tabs \u{b7} , rename \u{b7} [ copy mode (vi keys) \u{b7} ] paste. Remap with:
#   prefix = ctrl+b
#   bind = <chord> <command>        (e.g. bind = s split-vertical)
#   copy-bind = <chord> <command>   (e.g. copy-bind = n copy-cursor-down)

# While tmux or screen runs in a pane, its prefix goes to it (Ctrl+B d
# detaches) instead of arming Zetty's prefix layer. \u{2318} shortcuts still work.
zetty-tmux-passthrough = true

# Paste your ghostty config below \u{2014} any non-Zetty key is forwarded to the
# terminal verbatim, so an existing ghostty config works as-is. For example:
#   font-family = JetBrains Mono
#   font-size = 14
#   cursor-style = bar
#   window-padding-x = 8
";
