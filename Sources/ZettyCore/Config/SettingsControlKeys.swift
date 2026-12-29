import Foundation

/// The app settings Settings (⌘,) has a control for, and the ones it has
/// none for, each with its reason. `everyDescriptorHasASettingsControl`
/// holds this to the core's descriptors; the Settings window refuses to
/// write a key not listed in `shown`.
public enum SettingsControlKeys {
    public static let shown: [String] = [
        // General
        "appearance", "theme-dark", "theme-light", "editor", "check-updates", "sidebar-position",
        "zetty-home-path", "zetty-claude-mod", "zetty-claude-tools",
        // Sessions
        "preserve-sessions", "restore-scrollback", "zetty-restart-recovery", "zetty-zmx-auto-migrate",
        "zetty-hibernate-handoffs", "zetty-sidebar-hibernating", "hibernate-after",
        "zetty-sessions-view", "zetty-tile-manager-view", "zetty-server", "zetty-server-ssh-hosts",
        "zetty-serve", "zetty-remote-machines",
        // Notifications
        "notify-sound", "notify-badge", "notify-system",
        // Files
        "viewer-highlight-command", "viewer-max-bytes", "zetty-file-tree-show-hidden",
        "zetty-file-tree-respect-gitignore", "zetty-file-tree-ignore", "zetty-file-tree-width",
        // Keys
        "zetty-tmux-passthrough", "prefix", "bind", "copy-bind",
    ]

    public static let withoutControl: [String: String] = [
        "free-background-panes-after": "its feature is disabled: background panes are never freed",
    ]
}
