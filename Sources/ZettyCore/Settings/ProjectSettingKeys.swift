import Foundation

/// One project's settings as `zetty config --project` sees them: the
/// Project Settings sheet's fields, its layout row and its two server
/// switches (nil while they are not offered).
public struct ProjectConfigState: Equatable, Sendable {
    public var projectName: String
    public var settings: ProjectSettings
    /// What the sheet's Layout row says: "Repo file — 2 tabs", "Global default — 1 tab" or "None".
    public var layout: String
    /// Server Panes; nil while `zetty-server` is off, or for a scratch project.
    public var serverPanes: Bool?
    /// Server Project; nil while `zetty-server` is off, or for Home or a scratch project.
    public var serverProject: Bool?
    /// The app's settings, which an override that follows falls back to.
    public var global: AppConfig
    /// A server-project switch this project started is still running.
    public var serverSwitching = false

    public init(projectName: String, settings: ProjectSettings, layout: String, serverPanes: Bool?,
                serverProject: Bool?, global: AppConfig) {
        self.projectName = projectName
        self.settings = settings
        self.layout = layout
        self.serverPanes = serverPanes
        self.serverProject = serverProject
        self.global = global
    }
}

/// What a project key does beyond saving its settings.
public enum ProjectAction: Equatable, Sendable {
    case captureLayout
    case clearLayout
    case serverPanes(Bool)
    case serverProject(Bool)
}

/// Every per-project key `zetty config --project` knows, plus the
/// `env.<NAME>` and `agent.<id>` families. `follow` (or unset) clears an
/// override so the global setting applies.
public enum ProjectSettingKeys {
    public static let follow = "follow"
    public static let actionKeys: Set<String> = ["layout", "server-panes", "server-project"]

    public static let descriptors: [SettingDescriptor<ProjectConfigState>] = [
        // Identity
        text("name", "Identity", get: { $0.name }, set: { $0.name = $1 }),
        D(key: "color", kind: .text, group: "Identity", defaultValue: .null,
          read: { optional($0.settings.color) },
          write: { state, raw, context throws(SettingRefusal) in
              state.settings.color = try SettingCheck.choice("color", raw, context.paletteIDs)
          },
          reset: { $0.settings.color = nil }),
        D(key: "icon", kind: .text, group: "Identity", defaultValue: .null,
          read: { optional($0.settings.icon) },
          write: { state, raw, context throws(SettingRefusal) in
              let name = try SettingCheck.text("icon", raw)
              guard context.symbolExists(name) else { throw SettingRefusal("icon: no SF Symbol named \"\(name)\"") }
              state.settings.icon = name
          },
          reset: { $0.settings.icon = nil }),
        // Appearance
        D(key: "appearance", kind: .choice(AppearanceMode.allCases.map(\.rawValue) + [follow]),
          group: "Appearance", defaultValue: .null,
          read: { optional($0.settings.appearanceOverride) },
          write: { state, raw, _ throws(SettingRefusal) in
              let value = try SettingCheck.choice("appearance", raw,
                                                  AppearanceMode.allCases.map(\.rawValue) + [follow])
              state.settings.appearanceOverride = value == follow ? nil : value
          },
          reset: { $0.settings.appearanceOverride = nil }),
        scheme("theme-dark", get: { $0.themeDarkOverride }, set: { $0.themeDarkOverride = $1 }),
        scheme("theme-light", get: { $0.themeLightOverride }, set: { $0.themeLightOverride = $1 }),
        // Sessions
        tristate("preserve-sessions", "Sessions", applies: .newPanes,
                 get: { $0.preserveSessionsOverride }, set: { $0.preserveSessionsOverride = $1 }),
        tristate("notifications", "Sessions",
                 get: { $0.notificationsOverride }, set: { $0.notificationsOverride = $1 }),
        tristate("auto-hibernate", "Sessions", get: { $0.autoHibernate }, set: { $0.autoHibernate = $1 }),
        // Agents
        D(key: "account", kind: .text, group: "Agents", applies: .newPanes, defaultValue: .null,
          read: { optional($0.settings.accountID) },
          write: { state, raw, context throws(SettingRefusal) in
              let wanted = try SettingCheck.text("account", raw)
              if wanted.lowercased() == follow { state.settings.accountID = nil; return }
              guard let account = context.accounts.first(where: {
                  $0.id == wanted || $0.name.lowercased() == wanted.lowercased()
              }) else {
                  let known = context.accounts.map(\.name).joined(separator: ", ")
                  throw SettingRefusal("account: no account \"\(wanted)\"\(known.isEmpty ? "" : " (accounts: \(known))")")
              }
              state.settings.accountID = account.id
          },
          reset: { $0.settings.accountID = nil }),
        D(key: "prompt-agent", kind: .bool, group: "Agents", defaultValue: .bool(true),
          read: { .bool($0.settings.promptAgentOnNewPane ?? true) },
          write: { state, raw, _ throws(SettingRefusal) in
              state.settings.promptAgentOnNewPane = try SettingCheck.bool("prompt-agent", raw) ? nil : false
          },
          reset: { $0.settings.promptAgentOnNewPane = nil }),
        D(key: "broadcast", kind: .choice(broadcastChoices), group: "Agents", defaultValue: .string("off"),
          read: { .string($0.settings.broadcastScope ?? "off") },
          write: { state, raw, _ throws(SettingRefusal) in
              let value = try SettingCheck.choice("broadcast", raw, broadcastChoices)
              state.settings.broadcastScope = value == "off" ? nil : value
          },
          reset: { $0.settings.broadcastScope = nil }),
        // Shared and Server: actions, read here, carried out by the app.
        D(key: "layout", kind: .choice(["capture", "clear"]), group: "Shared", defaultValue: .string("None"),
          read: { .string($0.layout) },
          write: { _, raw, _ throws(SettingRefusal) in _ = try SettingCheck.choice("layout", raw, ["capture", "clear"]) },
          reset: { _ in }),
        server("server-panes", get: { $0.serverPanes }),
        D(key: "server-project", kind: .bool, group: "Server", defaultValue: .bool(false),
          read: { state in
              state.serverSwitching ? .string("switching") : state.serverProject.map(SettingValue.bool) ?? .null
          },
          write: { _, raw, _ throws(SettingRefusal) in _ = try SettingCheck.bool("server-project", raw) },
          reset: { _ in }),
    ]

    /// The key's descriptor, the `env.` and `agent.` families included.
    public static func descriptor(_ key: String) -> SettingDescriptor<ProjectConfigState>? {
        let trimmed = key.trimmingCharacters(in: .whitespaces)
        if trimmed.lowercased().hasPrefix("env.") { return env(String(trimmed.dropFirst(4))) }
        if trimmed.lowercased().hasPrefix("agent.") { return agent(String(trimmed.dropFirst(6)).lowercased()) }
        let wanted = trimmed.lowercased()
        return descriptors.first { $0.key == wanted }
    }

    /// True for keys of the families, which `descriptor` builds on demand.
    public static func isFamilyKey(_ key: String) -> Bool {
        let lowered = key.lowercased()
        return lowered.hasPrefix("env.") || lowered.hasPrefix("agent.")
    }

    // MARK: - Builders

    private typealias D = SettingDescriptor<ProjectConfigState>
    private static let broadcastChoices = ["off", "tab", "project", "agents", "workspace"]

    private static func optional(_ value: String?) -> SettingValue { value.map(SettingValue.string) ?? .null }

    private static func text(_ key: String, _ group: String,
                             get: @escaping @Sendable (ProjectSettings) -> String?,
                             set: @escaping @Sendable (inout ProjectSettings, String?) -> Void) -> D {
        D(key: key, kind: .text, group: group, defaultValue: .null,
          read: { optional(get($0.settings)) },
          write: { state, raw, _ throws(SettingRefusal) in set(&state.settings, try SettingCheck.text(key, raw)) },
          reset: { set(&$0.settings, nil) })
    }

    private static func scheme(_ key: String, get: @escaping @Sendable (ProjectSettings) -> String?,
                               set: @escaping @Sendable (inout ProjectSettings, String?) -> Void) -> D {
        D(key: key, kind: .scheme, group: "Appearance", defaultValue: .null,
          read: { optional(get($0.settings)) },
          write: { state, raw, context throws(SettingRefusal) in
              if raw.trimmingCharacters(in: .whitespaces).lowercased() == follow { set(&state.settings, nil); return }
              set(&state.settings, try SettingCheck.scheme(key, raw, context))
          },
          reset: { set(&$0.settings, nil) })
    }

    /// true, false or follow (nil).
    private static func tristate(_ key: String, _ group: String, applies: SettingApplies = .now,
                                 get: @escaping @Sendable (ProjectSettings) -> Bool?,
                                 set: @escaping @Sendable (inout ProjectSettings, Bool?) -> Void) -> D {
        D(key: key, kind: .bool, group: group, applies: applies, defaultValue: .null,
          read: { get($0.settings).map(SettingValue.bool) ?? .null },
          write: { state, raw, _ throws(SettingRefusal) in
              if raw.trimmingCharacters(in: .whitespaces).lowercased() == follow { set(&state.settings, nil); return }
              guard let value = SettingKind.parseBool(raw) else {
                  throw SettingRefusal("\(key): \"\(raw)\" is not true, false or follow")
              }
              set(&state.settings, value)
          },
          reset: { set(&$0.settings, nil) })
    }

    private static func server(_ key: String, get: @escaping @Sendable (ProjectConfigState) -> Bool?) -> D {
        D(key: key, kind: .bool, group: "Server", defaultValue: .bool(false),
          read: { get($0).map(SettingValue.bool) ?? .null },
          write: { _, raw, _ throws(SettingRefusal) in _ = try SettingCheck.bool(key, raw) },
          reset: { _ in })
    }

    private static func env(_ name: String) -> D? {
        guard name.wholeMatch(of: /[A-Za-z_][A-Za-z0-9_]*/) != nil else { return nil }
        return D(key: "env.\(name)", kind: .text, group: "Environment", applies: .newPanes, defaultValue: .null,
                 read: { optional($0.settings.env?[name]) },
                 write: { state, raw, _ throws(SettingRefusal) in
                     try SettingCheck.oneLine("env.\(name)", raw)
                     state.settings.env = (state.settings.env ?? [:]).merging([name: raw]) { $1 }
                 },
                 reset: { state in
                     state.settings.env?[name] = nil
                     if state.settings.env?.isEmpty == true { state.settings.env = nil }
                 })
    }

    private static func agent(_ id: String) -> D? {
        guard SpawnableAgent.catalog.contains(where: { $0.id == id }) else { return nil }
        return D(key: "agent.\(id)", kind: .text, group: "Agents", defaultValue: .null,
                 read: { optional($0.settings.agents?.first { $0.id == id }?.command) },
                 write: { state, raw, _ throws(SettingRefusal) in
                     let command = try SettingCheck.text("agent.\(id)", raw)
                     var agents = state.settings.agents ?? []
                     if let index = agents.firstIndex(where: { $0.id == id }) {
                         agents[index].command = command
                     } else {
                         agents.append(ProjectAgent(id: id, command: command))
                     }
                     state.settings.agents = agents
                 },
                 reset: { state in
                     state.settings.agents?.removeAll { $0.id == id }
                     if state.settings.agents?.isEmpty == true { state.settings.agents = nil }
                 })
    }
}
