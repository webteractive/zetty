import Foundation

// MARK: - AppearanceMode

/// How Zetty chooses its color scheme.
///
/// - `system`: follow the macOS appearance — use `themeDark` when the OS is
///   dark, `themeLight` when it is light, and switch live when the user toggles.
/// - `dark`: always use `themeDark`.
/// - `light`: always use `themeLight`.
public enum AppearanceMode: String, Sendable, CaseIterable {
    case system
    case dark
    case light
}

// MARK: - SidebarPosition

/// Which side of the window the project sidebar sits on.
public enum SidebarPosition: String, Sendable, CaseIterable {
    case left
    case right
}

// MARK: - GhosttyDirective

/// A raw ghostty config directive to forward verbatim to libghostty, sourced
/// from `ghostty.<key> = <value>` lines in Zetty's config. Order is preserved
/// and duplicate keys are allowed (ghostty's `keybind`/`palette` repeat).
public struct GhosttyDirective: Equatable, Sendable {
    public let key: String
    public let value: String
    public init(key: String, value: String) {
        self.key = key
        self.value = value
    }
}

// MARK: - AppConfig

/// User configuration, parsed from a ghostty-style plain-text file
/// (`key = value`, full-line `#` comments). Unknown keys are ignored so the

// MARK: - SessionsViewMode

/// Where a docked-or-detached view appears: Sessions, and the tile manager.
///
/// Docked by default: it is a monitor you glance at while working in a pane,
/// and a separate window is one more thing to arrange. Detaching is for when
/// you want it beside the terminal rather than below it.
public enum SessionsViewMode: String, Sendable, CaseIterable {
    case drawer
    case window
}

// MARK: - SettingRefusal

/// Why a setting was not changed, worded for the person who asked.
public struct SettingRefusal: Error, Equatable, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
}

// MARK: - The app's config: defaults and the UI's helpers

extension AppConfig {
    public static let defaultThemeDark = "Twilight"
    public static let defaultThemeLight = "Daylight"
    public static let defaultViewerHighlightCommand = "bat --style=plain --color=always --paging=never"
    public static let defaultViewerMaxBytes = 2_097_152

    /// The core's defaults (its descriptors say the same): the config before
    /// the core's first read, and without a core.
    public init(
        appearance: AppearanceMode = .system,
        themeDark: String = AppConfig.defaultThemeDark,
        themeLight: String = AppConfig.defaultThemeLight,
        editor: String? = nil,
        preserveSessions: Bool = true,
        restoreScrollback: Bool = true,
        restartRecovery: Bool = true,
        zmxAutoMigrate: Bool = true,
        serverEnabled: Bool = false,
        serverSSHHosts: [String] = [],
        checkUpdates: Bool = true,
        serveRemote: Bool = false,
        showRemoteMachines: Bool = false,
        showHibernatingInSidebar: Bool = false,
        hibernateAfter: TimeInterval = 0,
        hibernateHandoffs: Bool = true,
        freeBackgroundPanesAfter: TimeInterval = 0,
        notifySound: Bool = true,
        notifyBadge: Bool = true,
        notifySystem: Bool = true,
        claudeMod: Bool = true,
        claudeTools: Bool = true,
        sidebarPosition: SidebarPosition = .left,
        homePath: String? = nil,
        sessionsView: SessionsViewMode = .drawer,
        tileManagerView: SessionsViewMode = .drawer,
        viewerHighlightCommand: String = AppConfig.defaultViewerHighlightCommand,
        viewerMaxBytes: Int = AppConfig.defaultViewerMaxBytes,
        fileTree: FileTreeSettings = FileTreeSettings(),
        ghostty: [GhosttyDirective] = [],
        keyLines: [KeyLine] = [],
        tmuxPassthrough: Bool = true,
        unsupportedKeys: [String] = []
    ) {
        self.appearance = appearance
        self.themeDark = themeDark
        self.themeLight = themeLight
        self.editor = editor
        self.preserveSessions = preserveSessions
        self.restoreScrollback = restoreScrollback
        self.restartRecovery = restartRecovery
        self.zmxAutoMigrate = zmxAutoMigrate
        self.serverEnabled = serverEnabled
        self.serverSSHHosts = serverSSHHosts
        self.checkUpdates = checkUpdates
        self.serveRemote = serveRemote
        self.showRemoteMachines = showRemoteMachines
        self.showHibernatingInSidebar = showHibernatingInSidebar
        self.hibernateAfter = hibernateAfter
        self.hibernateHandoffs = hibernateHandoffs
        self.freeBackgroundPanesAfter = freeBackgroundPanesAfter
        self.notifySound = notifySound
        self.notifyBadge = notifyBadge
        self.notifySystem = notifySystem
        self.claudeMod = claudeMod
        self.claudeTools = claudeTools
        self.sidebarPosition = sidebarPosition
        self.homePath = homePath
        self.sessionsView = sessionsView
        self.tileManagerView = tileManagerView
        self.viewerHighlightCommand = viewerHighlightCommand
        self.viewerMaxBytes = viewerMaxBytes
        self.fileTree = fileTree
        self.ghostty = ghostty
        self.keyLines = keyLines
        self.tmuxPassthrough = tmuxPassthrough
        self.unsupportedKeys = unsupportedKeys
        self.keybindings = KeyBindingConfiguration(lines: keyLines, passthrough: tmuxPassthrough)
    }

    /// A copy with the `key` Ghostty line set to `value` (the last one
    /// replaced in place, earlier ones dropped, or appended), or every
    /// `key` line removed for nil.
    public func settingGhostty(key: String, value: String?) -> AppConfig {
        let needle = key.lowercased()
        var config = self
        guard let value else {
            config.ghostty.removeAll { $0.key.lowercased() == needle }
            return config
        }
        guard let last = config.ghostty.lastIndex(where: { $0.key.lowercased() == needle }) else {
            config.ghostty.append(GhosttyDirective(key: key, value: value))
            return config
        }
        config.ghostty = config.ghostty.enumerated().compactMap { index, directive in
            guard directive.key.lowercased() == needle else { return directive }
            return index == last ? GhosttyDirective(key: directive.key, value: value) : nil
        }
        return config
    }

    /// The last `key` Ghostty line's value (Ghostty's last-wins), or nil.
    public func ghosttyValue(_ key: String) -> String? {
        let needle = key.lowercased()
        return ghostty.last { $0.key.lowercased() == needle }?.value
    }
}

// MARK: - Where the file is

/// Zetty's config file, Ghostty-style: `$XDG_CONFIG_HOME/zetty/config` when
/// `XDG_CONFIG_HOME` is set, otherwise `~/.config/zetty/config`. The app
/// hands this path to the config core, which reads, seeds and writes it.
public enum ConfigFileLocation {
    public static func url(environment: [String: String] = ProcessInfo.processInfo.environment,
                           home: String = NSHomeDirectory()) -> URL {
        let base: URL
        if let xdg = environment["XDG_CONFIG_HOME"], !xdg.isEmpty {
            base = URL(fileURLWithPath: xdg, isDirectory: true)
        } else {
            base = URL(fileURLWithPath: home, isDirectory: true).appendingPathComponent(".config", isDirectory: true)
        }
        return base.appendingPathComponent("zetty", isDirectory: true).appendingPathComponent("config")
    }
}
