import Foundation

// The config core's data, as the Rust side (zetty-config) writes it across
// the bridge: plain Codable values the app reads and sends back. Types whose
// names the Swift config still uses sit in `ConfigMirror` until the cut-over
// deletes the Swift copies and takes the names over.

/// Namespace for the config core's types whose names the Swift config
/// still owns.
public enum ConfigMirror {}

// MARK: - Shared with the Swift config

extension AppearanceMode: Codable {}
extension SidebarPosition: Codable {}
extension SessionsViewMode: Codable {}

extension GhosttyDirective: Codable {
    enum CodingKeys: String, CodingKey { case key, value }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(key: try c.decode(String.self, forKey: .key), value: try c.decode(String.self, forKey: .value))
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(key, forKey: .key)
        try c.encode(value, forKey: .value)
    }
}

extension FileTreeSettings: Codable {
    enum CodingKeys: String, CodingKey {
        case showHidden = "show_hidden", respectGitignore = "respect_gitignore"
        case extraIgnores = "extra_ignores", width
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            showHidden: try c.decode(Bool.self, forKey: .showHidden),
            respectGitignore: try c.decode(Bool.self, forKey: .respectGitignore),
            extraIgnores: try c.decode([String].self, forKey: .extraIgnores),
            width: try c.decode(Double.self, forKey: .width))
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(showHidden, forKey: .showHidden)
        try c.encode(respectGitignore, forKey: .respectGitignore)
        try c.encode(extraIgnores, forKey: .extraIgnores)
        try c.encode(width, forKey: .width)
    }
}

/// One `prefix`, `bind` or `copy-bind` line of the config file, as written.
public struct KeyLine: Codable, Sendable, Equatable {
    public var key: String
    public var value: String
    public init(key: String, value: String) { self.key = key; self.value = value }
}

extension KeyBindingConfiguration {
    /// The key layer the file's lines build, in file order, over the
    /// defaults: the same layer the file parse built.
    public init(lines: [KeyLine], passthrough: Bool) {
        self.init(passPrefixToMultiplexer: passthrough)
        for line in lines {
            switch line.key {
            case "prefix": applyPrefix(line.value)
            case "bind": applyBind(line.value, toCopyTable: false)
            case "copy-bind": applyBind(line.value, toCopyTable: true)
            default: issues.append("\(line.key): not a key line")
            }
        }
    }

    /// Settings' Keys editor: the prefix field (blank is the default) and
    /// the bindings text as the file's key lines, keeping only the lines
    /// that applied, plus one message per line that did not. Blank lines
    /// and full-line `#` comments are skipped; a `prefix` line is refused
    /// (it has its own field, and two sources would make the editor lie
    /// about which one won), as is anything but `bind` / `copy-bind`.
    public static func editing(prefix: String, lines text: String) -> (lines: [KeyLine], issues: [String]) {
        var layer = KeyBindingConfiguration(passPrefixToMultiplexer: true)
        var issues: [String] = []
        let prefixValue = prefix.trimmingCharacters(in: .whitespaces)
        if !prefixValue.isEmpty { layer.applyPrefix(prefixValue) }
        for rawLine in text.split(separator: "\n", omittingEmptySubsequences: true) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("#") { continue }
            guard let eq = line.firstIndex(of: "=") else {
                issues.append("not a binding: \"\(line)\"")
                continue
            }
            let key = line[..<eq].trimmingCharacters(in: .whitespaces).lowercased()
            let value = line[line.index(after: eq)...].trimmingCharacters(in: .whitespaces)
            switch key {
            case "bind": layer.applyBind(value, toCopyTable: false)
            case "copy-bind": layer.applyBind(value, toCopyTable: true)
            case "prefix": issues.append("set the prefix in its own field, not as a line")
            default: issues.append("not a binding: \"\(line)\"")
            }
        }
        // The layer keeps a source line only for what it applied.
        let kept = layer.sourceLines.compactMap { source -> KeyLine? in
            guard let range = source.range(of: " = ") else { return nil }
            return KeyLine(key: String(source[..<range.lowerBound]), value: String(source[range.upperBound...]))
        }
        return (kept, layer.issues + issues)
    }
}

// MARK: - The app's config

extension ConfigMirror {
    /// The user's config as the core parsed it. `keybindings` is built from
    /// `keyLines` once, when it is read.
    public struct AppConfig: Codable, Sendable, Equatable {
        public var appearance: AppearanceMode
        public var themeDark: String
        public var themeLight: String
        public var editor: String?
        public var preserveSessions: Bool
        public var restoreScrollback: Bool
        public var restartRecovery: Bool
        public var zmxAutoMigrate: Bool
        public var serverEnabled: Bool
        public var serverSSHHosts: [String]
        public var checkUpdates: Bool
        public var serveRemote: Bool
        public var showRemoteMachines: Bool
        public var showHibernatingInSidebar: Bool
        public var hibernateAfter: TimeInterval
        public var hibernateHandoffs: Bool
        public var freeBackgroundPanesAfter: TimeInterval
        public var notifySound: Bool
        public var notifyBadge: Bool
        public var notifySystem: Bool
        public var claudeMod: Bool
        public var claudeTools: Bool
        public var sidebarPosition: SidebarPosition
        public var homePath: String?
        public var sessionsView: SessionsViewMode
        public var tileManagerView: SessionsViewMode
        public var viewerHighlightCommand: String
        public var viewerMaxBytes: Int
        public var fileTree: FileTreeSettings
        public var ghostty: [GhosttyDirective]
        public var keyLines: [KeyLine]
        public var tmuxPassthrough: Bool
        public var unsupportedKeys: [String]
        /// Built from `keyLines` and `tmuxPassthrough`; never sent.
        public private(set) var keybindings: KeyBindingConfiguration

        enum CodingKeys: String, CodingKey {
            case appearance, themeDark = "theme_dark", themeLight = "theme_light", editor
            case preserveSessions = "preserve_sessions", restoreScrollback = "restore_scrollback"
            case restartRecovery = "restart_recovery", zmxAutoMigrate = "zmx_auto_migrate"
            case serverEnabled = "server_enabled", serverSSHHosts = "server_ssh_hosts"
            case checkUpdates = "check_updates", serveRemote = "serve_remote"
            case showRemoteMachines = "show_remote_machines"
            case showHibernatingInSidebar = "show_hibernating_in_sidebar"
            case hibernateAfter = "hibernate_after", hibernateHandoffs = "hibernate_handoffs"
            case freeBackgroundPanesAfter = "free_background_panes_after"
            case notifySound = "notify_sound", notifyBadge = "notify_badge", notifySystem = "notify_system"
            case claudeMod = "claude_mod", claudeTools = "claude_tools"
            case sidebarPosition = "sidebar_position", homePath = "home_path"
            case sessionsView = "sessions_view", tileManagerView = "tile_manager_view"
            case viewerHighlightCommand = "viewer_highlight_command", viewerMaxBytes = "viewer_max_bytes"
            case fileTree = "file_tree", ghostty, keyLines = "key_lines"
            case tmuxPassthrough = "tmux_passthrough", unsupportedKeys = "unsupported_keys"
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            appearance = try c.decode(AppearanceMode.self, forKey: .appearance)
            themeDark = try c.decode(String.self, forKey: .themeDark)
            themeLight = try c.decode(String.self, forKey: .themeLight)
            editor = try c.decodeIfPresent(String.self, forKey: .editor)
            preserveSessions = try c.decode(Bool.self, forKey: .preserveSessions)
            restoreScrollback = try c.decode(Bool.self, forKey: .restoreScrollback)
            restartRecovery = try c.decode(Bool.self, forKey: .restartRecovery)
            zmxAutoMigrate = try c.decode(Bool.self, forKey: .zmxAutoMigrate)
            serverEnabled = try c.decode(Bool.self, forKey: .serverEnabled)
            serverSSHHosts = try c.decode([String].self, forKey: .serverSSHHosts)
            checkUpdates = try c.decode(Bool.self, forKey: .checkUpdates)
            serveRemote = try c.decode(Bool.self, forKey: .serveRemote)
            showRemoteMachines = try c.decode(Bool.self, forKey: .showRemoteMachines)
            showHibernatingInSidebar = try c.decode(Bool.self, forKey: .showHibernatingInSidebar)
            hibernateAfter = try c.decode(TimeInterval.self, forKey: .hibernateAfter)
            hibernateHandoffs = try c.decode(Bool.self, forKey: .hibernateHandoffs)
            freeBackgroundPanesAfter = try c.decode(TimeInterval.self, forKey: .freeBackgroundPanesAfter)
            notifySound = try c.decode(Bool.self, forKey: .notifySound)
            notifyBadge = try c.decode(Bool.self, forKey: .notifyBadge)
            notifySystem = try c.decode(Bool.self, forKey: .notifySystem)
            claudeMod = try c.decode(Bool.self, forKey: .claudeMod)
            claudeTools = try c.decode(Bool.self, forKey: .claudeTools)
            sidebarPosition = try c.decode(SidebarPosition.self, forKey: .sidebarPosition)
            homePath = try c.decodeIfPresent(String.self, forKey: .homePath)
            sessionsView = try c.decode(SessionsViewMode.self, forKey: .sessionsView)
            tileManagerView = try c.decode(SessionsViewMode.self, forKey: .tileManagerView)
            viewerHighlightCommand = try c.decode(String.self, forKey: .viewerHighlightCommand)
            viewerMaxBytes = try c.decode(Int.self, forKey: .viewerMaxBytes)
            fileTree = try c.decode(FileTreeSettings.self, forKey: .fileTree)
            ghostty = try c.decode([GhosttyDirective].self, forKey: .ghostty)
            keyLines = try c.decode([KeyLine].self, forKey: .keyLines)
            tmuxPassthrough = try c.decode(Bool.self, forKey: .tmuxPassthrough)
            unsupportedKeys = try c.decode([String].self, forKey: .unsupportedKeys)
            keybindings = KeyBindingConfiguration(lines: keyLines, passthrough: tmuxPassthrough)
        }
    }

    /// A setting's value as the core reports it: text, a flag, a number, a
    /// list of lines, or nothing.
    public enum SettingValue: Codable, Sendable, Equatable {
        case string(String)
        case bool(Bool)
        case number(Double)
        case list([String])
        case null

        public init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if c.decodeNil() { self = .null }
            else if let b = try? c.decode(Bool.self) { self = .bool(b) }
            else if let n = try? c.decode(Double.self) { self = .number(n) }
            else if let s = try? c.decode(String.self) { self = .string(s) }
            else { self = .list(try c.decode([String].self)) }
        }

        public func encode(to encoder: Encoder) throws {
            var c = encoder.singleValueContainer()
            switch self {
            case .string(let s): try c.encode(s)
            case .bool(let b): try c.encode(b)
            case .number(let n): try c.encode(n)
            case .list(let l): try c.encode(l)
            case .null: try c.encodeNil()
            }
        }
    }

    /// When a setting takes effect.
    public enum SettingApplies: String, Codable, Sendable {
        case now
        case newPanes = "new-panes"
    }

    /// One setting as `describe` lists it.
    public struct DescriptorInfo: Codable, Sendable, Equatable {
        public var key: String
        public var kind: String
        public var choices: [String]?
        public var group: String
        public var applies: SettingApplies
        public var defaultValue: SettingValue

        enum CodingKeys: String, CodingKey {
            case key, kind, choices, group, applies, defaultValue = "default"
        }
    }

    /// What only the app knows, for checking a value: its schemes, the
    /// project palette, its accounts and agents, and whether an icon exists.
    public struct Context: Codable, Sendable, Equatable {
        public var app: Bool
        public var darkSchemes: [String]?
        public var lightSchemes: [String]?
        public var palette: [String]?
        public var accounts: [Account]?
        public var agentIDs: [String]?
        public var iconExists: Bool?

        public init(app: Bool = true, darkSchemes: [String]? = nil, lightSchemes: [String]? = nil,
                    palette: [String]? = nil, accounts: [Account]? = nil, agentIDs: [String]? = nil,
                    iconExists: Bool? = nil) {
            self.app = app; self.darkSchemes = darkSchemes; self.lightSchemes = lightSchemes
            self.palette = palette; self.accounts = accounts; self.agentIDs = agentIDs
            self.iconExists = iconExists
        }

        enum CodingKeys: String, CodingKey {
            case app, darkSchemes = "dark_schemes", lightSchemes = "light_schemes", palette, accounts
            case agentIDs = "agent_ids", iconExists = "icon_exists"
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            app = try c.decodeIfPresent(Bool.self, forKey: .app) ?? false
            darkSchemes = try c.decodeIfPresent([String].self, forKey: .darkSchemes)
            lightSchemes = try c.decodeIfPresent([String].self, forKey: .lightSchemes)
            palette = try c.decodeIfPresent([String].self, forKey: .palette)
            accounts = try c.decodeIfPresent([Account].self, forKey: .accounts)
            agentIDs = try c.decodeIfPresent([String].self, forKey: .agentIDs)
            iconExists = try c.decodeIfPresent(Bool.self, forKey: .iconExists)
        }
    }

    public struct Account: Codable, Sendable, Equatable {
        public var id: String
        public var name: String
        public init(id: String, name: String) { self.id = id; self.name = name }
    }

    /// Lines only the app can check before a planned edit is committed.
    public struct Checks: Codable, Sendable, Equatable {
        public var ghostty: [GhosttyDirective]?
        public var keyLines: [KeyLine]?
        enum CodingKeys: String, CodingKey { case ghostty, keyLines = "key_lines" }
        public var isEmpty: Bool { ghostty == nil && keyLines == nil }
    }

    /// An edit planned against the config: the config it makes, the line to
    /// print, and what the app must check first.
    public struct Planned: Codable, Sendable, Equatable {
        public var config: AppConfig
        public var message: String
        public var checks: Checks
    }

    public enum ConfigAction: String, Codable, Sendable { case list, get, set, unset }

    /// `zetty config`'s arguments, parsed.
    public struct ConfigCommand: Codable, Sendable, Equatable {
        public var action: ConfigAction
        public var key: String?
        public var value: String?
        public var add: Bool
        public var all: Bool
        public var project: String?

        public init(action: ConfigAction, key: String? = nil, value: String? = nil,
                    add: Bool = false, all: Bool = false, project: String? = nil) {
            self.action = action; self.key = key; self.value = value
            self.add = add; self.all = all; self.project = project
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            action = try c.decode(ConfigAction.self, forKey: .action)
            key = try c.decodeIfPresent(String.self, forKey: .key)
            value = try c.decodeIfPresent(String.self, forKey: .value)
            add = try c.decodeIfPresent(Bool.self, forKey: .add) ?? false
            all = try c.decodeIfPresent(Bool.self, forKey: .all) ?? false
            project = try c.decodeIfPresent(String.self, forKey: .project)
        }
    }

    /// One row of a `zetty config` report.
    public struct Entry: Codable, Sendable, Equatable {
        public var key: String
        public var value: SettingValue
        public var effective: SettingValue
        public var defaultValue: SettingValue
        public var isDefault: Bool
        public var kind: String
        public var choices: [String]?
        public var group: String
        public var applies: SettingApplies

        enum CodingKeys: String, CodingKey {
            case key, value, effective, defaultValue = "default", isDefault, kind, choices, group, applies
        }
    }

    public struct ProjectRef: Codable, Sendable, Equatable {
        public var id: String
        public var name: String
        public init(id: String, name: String) { self.id = id; self.name = name }
    }

    /// What `zetty config` prints, as data.
    public struct ConfigReport: Codable, Sendable, Equatable {
        public var scope: String
        public var project: ProjectRef?
        public var settings: [Entry]
        public var message: String?
    }

    /// What the app reads off a config without parsing it again.
    public struct Derived: Codable, Sendable, Equatable {
        public var ghosttyDirectives: [GhosttyDirective]
        public var ghosttyText: String
        public var prefix: String?
        public var bindingLinesText: String
        public var values: [String: SettingValue]
        public var homePathResolved: String

        enum CodingKeys: String, CodingKey {
            case ghosttyDirectives = "ghostty_directives", ghosttyText = "ghostty_text", prefix
            case bindingLinesText = "binding_lines_text", values, homePathResolved = "home_path_resolved"
        }
    }
}

/// The config as the core last read it: `seq` counts the core's reads, and
/// a commit names the one its plan was made from.
public struct ConfigSnapshot: Codable, Sendable, Equatable {
    public var seq: UInt64
    public var config: ConfigMirror.AppConfig
    public var derived: ConfigMirror.Derived
}

extension AppConfig {
    /// The core's config as the app's, while the app's views still read
    /// `AppConfig` (until the cut-over renames the core's over it).
    public init(_ core: ConfigMirror.AppConfig) {
        self.init(
            appearance: core.appearance, themeDark: core.themeDark, themeLight: core.themeLight,
            editor: core.editor, preserveSessions: core.preserveSessions,
            restoreScrollback: core.restoreScrollback, restartRecovery: core.restartRecovery,
            zmxAutoMigrate: core.zmxAutoMigrate, serverEnabled: core.serverEnabled,
            serverSSHHosts: core.serverSSHHosts, checkUpdates: core.checkUpdates,
            serveRemote: core.serveRemote, showRemoteMachines: core.showRemoteMachines,
            showHibernatingInSidebar: core.showHibernatingInSidebar, hibernateAfter: core.hibernateAfter,
            hibernateHandoffs: core.hibernateHandoffs, freeBackgroundPanesAfter: core.freeBackgroundPanesAfter,
            notifySound: core.notifySound, notifyBadge: core.notifyBadge, notifySystem: core.notifySystem,
            claudeMod: core.claudeMod, claudeTools: core.claudeTools, sidebarPosition: core.sidebarPosition,
            homePath: core.homePath, sessionsView: core.sessionsView, tileManagerView: core.tileManagerView,
            viewerHighlightCommand: core.viewerHighlightCommand, viewerMaxBytes: core.viewerMaxBytes,
            fileTree: core.fileTree, ghostty: core.ghostty, keybindings: core.keybindings,
            unsupportedKeys: core.unsupportedKeys)
    }
}
