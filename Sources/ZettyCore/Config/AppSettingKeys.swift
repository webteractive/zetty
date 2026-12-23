import Foundation

/// Every Zetty key in `~/.config/zetty/config`, as `zetty config` reads and
/// writes it. A key `AppConfig.parse` handles without a descriptor here fails
/// `everyParsedKeyHasADescriptor`. Groups follow the Settings window.
public enum AppSettingKeys {
    public static let descriptors: [SettingDescriptor<AppConfig>] = general + sessions + notifications + files + keys

    public static func descriptor(_ key: String) -> SettingDescriptor<AppConfig>? {
        let wanted = key.lowercased()
        return descriptors.first { $0.key == wanted }
    }

    private typealias D = SettingDescriptor<AppConfig>

    // MARK: Builders

    private static func bool(_ key: String, _ group: String, applies: SettingApplies = .now,
                             get: @escaping @Sendable (AppConfig) -> Bool,
                             set: @escaping @Sendable (inout AppConfig, Bool) -> Void) -> D {
        D(key: key, kind: .bool, group: group, applies: applies, defaultValue: .bool(get(AppConfig())),
          read: { .bool(get($0)) },
          write: { config, raw, _ throws(SettingRefusal) in set(&config, try SettingCheck.bool(key, raw)) },
          reset: { set(&$0, get(AppConfig())) })
    }

    private static func choice(_ key: String, _ group: String, _ choices: [String],
                               get: @escaping @Sendable (AppConfig) -> String,
                               set: @escaping @Sendable (inout AppConfig, String) -> Void) -> D {
        D(key: key, kind: .choice(choices), group: group, defaultValue: .string(get(AppConfig())),
          read: { .string(get($0)) },
          write: { config, raw, _ throws(SettingRefusal) in set(&config, try SettingCheck.choice(key, raw, choices)) },
          reset: { set(&$0, get(AppConfig())) })
    }

    private static func scheme(_ key: String, get: @escaping @Sendable (AppConfig) -> String,
                               set: @escaping @Sendable (inout AppConfig, String) -> Void) -> D {
        D(key: key, kind: .scheme, group: "General", defaultValue: .string(get(AppConfig())),
          read: { .string(get($0)) },
          write: { config, raw, context throws(SettingRefusal) in
              set(&config, try SettingCheck.scheme(key, raw, context))
          },
          reset: { set(&$0, get(AppConfig())) })
    }

    private static func duration(_ key: String, get: @escaping @Sendable (AppConfig) -> TimeInterval,
                                 set: @escaping @Sendable (inout AppConfig, TimeInterval) -> Void) -> D {
        D(key: key, kind: .duration, group: "Sessions", defaultValue: .number(get(AppConfig())),
          read: { .number(get($0)) },
          write: { config, raw, _ throws(SettingRefusal) in set(&config, try SettingCheck.duration(key, raw)) },
          reset: { set(&$0, get(AppConfig())) })
    }

    // MARK: Groups

    private static let general: [D] = [
        choice("appearance", "General", AppearanceMode.allCases.map(\.rawValue),
               get: { $0.appearance.rawValue },
               set: { $0.appearance = AppearanceMode(rawValue: $1) ?? .system }),
        scheme("theme-dark", get: { $0.themeDark }, set: { $0.themeDark = $1 }),
        scheme("theme-light", get: { $0.themeLight }, set: { $0.themeLight = $1 }),
        D(key: "editor", kind: .text, group: "General",
          defaultValue: AppConfig().editor.map(SettingValue.string) ?? .null,
          read: { $0.editor.map(SettingValue.string) ?? .null },
          write: { config, raw, _ throws(SettingRefusal) in config.editor = try SettingCheck.text("editor", raw) },
          reset: { $0.editor = AppConfig().editor }),
        bool("check-updates", "General", get: { $0.checkUpdates }, set: { $0.checkUpdates = $1 }),
        choice("sidebar-position", "General", SidebarPosition.allCases.map(\.rawValue),
               get: { $0.sidebarPosition.rawValue },
               set: { $0.sidebarPosition = SidebarPosition(rawValue: $1) ?? .left }),
        D(key: "zetty-home-path", kind: .path, group: "General",
          defaultValue: AppConfig().homePath.map(SettingValue.string) ?? .null,
          read: { $0.homePath.map(SettingValue.string) ?? .null },
          write: { config, raw, _ throws(SettingRefusal) in
              let value = try SettingCheck.text("zetty-home-path", raw)
              config.homePath = ["off", "none", "default", "~"].contains(value.lowercased()) ? nil : value
          },
          reset: { $0.homePath = AppConfig().homePath }),
        bool("zetty-claude-mod", "General", get: { $0.claudeMod }, set: { $0.claudeMod = $1 }),
        bool("zetty-claude-tools", "General", get: { $0.claudeTools }, set: { $0.claudeTools = $1 }),
    ]

    private static let sessions: [D] = [
        bool("preserve-sessions", "Sessions", applies: .newPanes,
             get: { $0.preserveSessions }, set: { $0.preserveSessions = $1 }),
        bool("restore-scrollback", "Sessions", get: { $0.restoreScrollback }, set: { $0.restoreScrollback = $1 }),
        bool("zetty-restart-recovery", "Sessions", get: { $0.restartRecovery }, set: { $0.restartRecovery = $1 }),
        bool("zetty-zmx-auto-migrate", "Sessions", get: { $0.zmxAutoMigrate }, set: { $0.zmxAutoMigrate = $1 }),
        bool("zetty-hibernate-handoffs", "Sessions", get: { $0.hibernateHandoffs }, set: { $0.hibernateHandoffs = $1 }),
        bool("zetty-sidebar-hibernating", "Sessions",
             get: { $0.showHibernatingInSidebar }, set: { $0.showHibernatingInSidebar = $1 }),
        duration("hibernate-after", get: { $0.hibernateAfter }, set: { $0.hibernateAfter = $1 }),
        duration("free-background-panes-after",
                 get: { $0.freeBackgroundPanesAfter }, set: { $0.freeBackgroundPanesAfter = $1 }),
        choice("zetty-sessions-view", "Sessions", SessionsViewMode.allCases.map(\.rawValue),
               get: { $0.sessionsView.rawValue },
               set: { $0.sessionsView = SessionsViewMode(rawValue: $1) ?? .drawer }),
        choice("zetty-tile-manager-view", "Sessions", SessionsViewMode.allCases.map(\.rawValue),
               get: { $0.tileManagerView.rawValue },
               set: { $0.tileManagerView = SessionsViewMode(rawValue: $1) ?? .drawer }),
        bool("zetty-server", "Sessions", get: { $0.serverEnabled }, set: { $0.serverEnabled = $1 }),
        D(key: "zetty-server-ssh-hosts", kind: .list, group: "Sessions",
          defaultValue: .list(AppConfig().serverSSHHosts),
          read: { .list($0.serverSSHHosts) },
          write: { config, raw, _ throws(SettingRefusal) in
              let items = SettingCheck.items(raw)
              for item in items where SSHServerHost.usable([item]).isEmpty {
                  throw SettingRefusal("zetty-server-ssh-hosts: \"\(item)\" is not a host ssh can be given")
              }
              config.serverSSHHosts = SSHServerHost.usable(items)
          },
          reset: { $0.serverSSHHosts = AppConfig().serverSSHHosts }),
        bool("zetty-serve", "Sessions", get: { $0.serveRemote }, set: { $0.serveRemote = $1 }),
        bool("zetty-remote-machines", "Sessions",
             get: { $0.showRemoteMachines }, set: { $0.showRemoteMachines = $1 }),
    ]

    private static let notifications: [D] = [
        bool("notify-sound", "Notifications", get: { $0.notifySound }, set: { $0.notifySound = $1 }),
        bool("notify-badge", "Notifications", get: { $0.notifyBadge }, set: { $0.notifyBadge = $1 }),
        bool("notify-system", "Notifications", get: { $0.notifySystem }, set: { $0.notifySystem = $1 }),
    ]

    private static let files: [D] = [
        D(key: "viewer-highlight-command", kind: .text, group: "Files",
          defaultValue: highlightValue(AppConfig().viewerHighlightCommand),
          read: { highlightValue($0.viewerHighlightCommand) },
          write: { config, raw, _ throws(SettingRefusal) in
              let value = try SettingCheck.text("viewer-highlight-command", raw)
              config.viewerHighlightCommand = ["off", "none", "false"].contains(value.lowercased()) ? "" : value
          },
          reset: { $0.viewerHighlightCommand = AppConfig().viewerHighlightCommand }),
        D(key: "viewer-max-bytes", kind: .positiveNumber, group: "Files",
          defaultValue: .number(Double(AppConfig().viewerMaxBytes)),
          read: { .number(Double($0.viewerMaxBytes)) },
          write: { config, raw, _ throws(SettingRefusal) in
              guard let bytes = Int(raw.trimmingCharacters(in: .whitespaces)), bytes > 0 else {
                  throw SettingRefusal("viewer-max-bytes: \"\(raw)\" is not a whole number above 0")
              }
              config.viewerMaxBytes = bytes
          },
          reset: { $0.viewerMaxBytes = AppConfig().viewerMaxBytes }),
        bool("zetty-file-tree-show-hidden", "Files",
             get: { $0.fileTree.showHidden }, set: { $0.fileTree.showHidden = $1 }),
        bool("zetty-file-tree-respect-gitignore", "Files",
             get: { $0.fileTree.respectGitignore }, set: { $0.fileTree.respectGitignore = $1 }),
        D(key: "zetty-file-tree-ignore", kind: .list, group: "Files",
          defaultValue: .list(AppConfig().fileTree.extraIgnores),
          read: { .list($0.fileTree.extraIgnores) },
          write: { config, raw, _ throws(SettingRefusal) in config.fileTree.extraIgnores = SettingCheck.items(raw) },
          reset: { $0.fileTree.extraIgnores = AppConfig().fileTree.extraIgnores }),
        D(key: "zetty-file-tree-width", kind: .positiveNumber, group: "Files",
          defaultValue: .number(AppConfig().fileTree.width),
          read: { .number($0.fileTree.width) },
          write: { config, raw, _ throws(SettingRefusal) in
              config.fileTree.width = try SettingCheck.positive("zetty-file-tree-width", raw)
          },
          reset: { $0.fileTree.width = AppConfig().fileTree.width }),
    ]

    private static let keys: [D] = [
        bool("zetty-tmux-passthrough", "Keys",
             get: { $0.keybindings.passPrefixToMultiplexer },
             set: { $0.keybindings.passPrefixToMultiplexer = $1 }),
        D(key: "prefix", kind: .text, group: "Keys", defaultValue: .null,
          read: { $0.prefixSourceValue.map(SettingValue.string) ?? .null },
          write: { config, raw, _ throws(SettingRefusal) in
              let value = try SettingCheck.text("prefix", raw)
              config = try rebind(config, prefix: value, lines: config.bindingLinesText)
          },
          reset: { config in
              if let next = try? rebind(config, prefix: "", lines: config.bindingLinesText) { config = next }
          }),
        bindings("bind"),
        bindings("copy-bind"),
    ]

    // MARK: Key bindings

    /// The values of one binding key's lines, in file order.
    static func bindingValues(_ config: AppConfig, _ key: String) -> [String] {
        config.keybindings.sourceLines.compactMap { line in
            line.hasPrefix("\(key) = ") ? String(line.dropFirst("\(key) = ".count)) : nil
        }
    }

    /// The binding lines with `key`'s replaced by `values` (appended after
    /// the others), through the bindings editor's own rules: any issue refuses.
    static func settingBindings(_ config: AppConfig, _ key: String, _ values: [String]) throws(SettingRefusal) -> AppConfig {
        let others = config.bindingLinesText.split(separator: "\n").map(String.init)
            .filter { !$0.hasPrefix("\(key) = ") }
        let lines = others + values.map { "\(key) = \($0)" }
        return try rebind(config, prefix: config.prefixSourceValue ?? "", lines: lines.joined(separator: "\n"))
    }

    private static func bindings(_ key: String) -> D {
        D(key: key, kind: .repeatable, group: "Keys", defaultValue: .list([]),
          read: { .list(bindingValues($0, key)) },
          write: { config, raw, _ throws(SettingRefusal) in
              config = try settingBindings(config, key, [try SettingCheck.text(key, raw)])
          },
          reset: { config in
              if let next = try? settingBindings(config, key, []) { config = next }
          })
    }

    private static func rebind(_ config: AppConfig, prefix: String, lines: String) throws(SettingRefusal) -> AppConfig {
        let result = config.settingKeybindings(prefix: prefix, lines: lines)
        if let issue = result.issues.first { throw SettingRefusal(issue) }
        return result.config
    }

    private static func highlightValue(_ command: String) -> SettingValue {
        command.isEmpty ? .string("off") : .string(command)
    }
}
