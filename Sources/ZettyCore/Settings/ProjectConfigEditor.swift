import Foundation

/// `zetty config --project` for one project: pure. The app resolves the
/// project, saves the settings it returns, and carries out the action
/// (layout capture or clear, the server switches).
public enum ProjectConfigEditor {
    /// How `list` shows an env value; `get env.<NAME>` prints it.
    public static let masked = "••••"

    /// `palette`: the ids `color` takes, listed as its choices.
    public static func report(_ state: ProjectConfigState, project: ConfigReport.ProjectRef, all: Bool,
                              key: String?, palette: [String] = []) throws(SettingRefusal) -> ConfigReport {
        let report = try plainReport(state, project: project, all: all, key: key)
        guard !palette.isEmpty else { return report }
        var withPalette = report
        withPalette.settings = report.settings.map { $0.key == "color" ? $0.offering(palette) : $0 }
        return withPalette
    }

    private static func plainReport(_ state: ProjectConfigState, project: ConfigReport.ProjectRef, all: Bool,
                                    key: String?) throws(SettingRefusal) -> ConfigReport {
        if let key {
            let descriptor = try descriptor(key)
            return ConfigReport(scope: "project", project: project,
                                settings: [entry(descriptor, state, mask: false)])
        }
        var entries: [ConfigReport.Entry] = []
        for descriptor in ProjectSettingKeys.descriptors {
            if !all, descriptor.read(state) == .null, descriptor.defaultValue != .null { continue }
            entries.append(entry(descriptor, state, mask: false))
        }
        for name in (state.settings.env ?? [:]).keys.sorted() {
            if let d = ProjectSettingKeys.descriptor("env.\(name)") { entries.append(entry(d, state, mask: true)) }
        }
        for agent in state.settings.agents ?? [] {
            if let d = ProjectSettingKeys.descriptor("agent.\(agent.id)") { entries.append(entry(d, state, mask: false)) }
        }
        return ConfigReport(scope: "project", project: project,
                            settings: all ? entries : entries.filter { !$0.isDefault })
    }

    public static func apply(_ command: ConfigCommand, to state: ProjectConfigState,
                             context: SettingContext) throws(SettingRefusal)
        -> (settings: ProjectSettings, action: ProjectAction?, message: String) {
        guard let rawKey = command.key?.trimmingCharacters(in: .whitespaces), !rawKey.isEmpty else {
            throw SettingRefusal("which setting? zetty config \(command.action.rawValue) --project <name> <key>")
        }
        let descriptor = try descriptor(rawKey)
        let key = descriptor.key
        let name = state.projectName
        if command.add { throw SettingRefusal("--add is for bind, copy-bind and ghostty.<key>") }
        guard command.action == .set || command.action == .unset else {
            throw SettingRefusal("\(command.action.rawValue) changes nothing; ask for set or unset")
        }
        let raw = command.action == .set ? try value(command, key) : nil
        if let raw { try SettingCheck.oneLine(key, raw) }

        if ProjectSettingKeys.actionKeys.contains(key) {
            return (state.settings, try action(key, raw, state, context), actionMessage(key, raw, state))
        }

        var next = state
        if let raw { try descriptor.write(&next, raw, context) } else { descriptor.reset(&next) }
        let value = descriptor.read(next)
        let secret = key.hasPrefix("env.")
        let global = globalValue(key, state.global)
        var shown = value == .null ? "unset" : (secret ? "set" : value.display)
        if value == .null, global != .null { shown = "follows the app's setting (\(global.display))" }
        let following = value == .null && global != .null
        let message: String
        if next.settings == state.settings {
            message = following ? "\(name): \(key) already \(shown)" : "\(name): \(key) is already \(shown)"
        } else {
            message = value == .null || secret ? "\(name): \(key) \(shown)" : "\(name): \(key) = \(shown)"
        }
        return (next.settings, nil, message)
    }

    // MARK: - Actions

    private static func action(_ key: String, _ raw: String?, _ state: ProjectConfigState,
                               _ context: SettingContext) throws(SettingRefusal) -> ProjectAction? {
        switch key {
        case "layout":
            let capture = try raw.map { raw throws(SettingRefusal) in
                try SettingCheck.choice("layout", raw, ["capture", "clear"]) == "capture"
            } ?? false
            if capture { return .captureLayout }
            // Only the repo file's layout is the project's; the global
            // default is Settings' to change.
            guard state.layout.hasPrefix(repoLayoutPrefix) else {
                throw SettingRefusal("\(state.projectName) has no layout in .zetty/project.json to clear")
            }
            return .clearLayout
        case "server-panes":
            guard let current = state.serverPanes else {
                throw SettingRefusal("server-panes needs zetty-server on (and not a scratch project)")
            }
            let on = try raw.map { raw throws(SettingRefusal) in try SettingCheck.bool(key, raw) } ?? false
            return on == current ? nil : .serverPanes(on)
        default:   // server-project
            if state.serverSwitching {
                throw SettingRefusal("\(state.projectName) is switching to or from Zetty's server: wait for it "
                    + "(zetty config get --project \(ControlCLI.shellWord(state.projectName)) server-project)")
            }
            guard let current = state.serverProject else {
                throw SettingRefusal("server-project needs zetty-server on (and not Home or a scratch project)")
            }
            let on = try raw.map { raw throws(SettingRefusal) in try SettingCheck.bool(key, raw) } ?? false
            return on == current ? nil : .serverProject(on)
        }
    }

    private static func actionMessage(_ key: String, _ raw: String?, _ state: ProjectConfigState) -> String {
        let name = state.projectName
        let on = raw.flatMap(SettingKind.parseBool) ?? false
        switch key {
        case "layout":
            return raw?.lowercased() == "capture" ? "\(name): layout captured into .zetty/project.json"
                : "\(name): layout cleared from .zetty/project.json"
        case "server-panes":
            return state.serverPanes == on ? "\(name): server-panes is already \(on)" : "\(name): server-panes = \(on)"
        default:
            if state.serverProject == on { return "\(name): server-project is already \(on)" }
            return on ? "switching \(name) to Zetty's server" : "taking \(name) back from Zetty's server"
        }
    }

    // MARK: - Helpers

    /// How the layout row begins when the repo file holds the layout
    /// (`AppDelegate.layoutStatus(for:)`).
    public static let repoLayoutPrefix = "Repo file"

    private static func descriptor(_ rawKey: String) throws(SettingRefusal) -> SettingDescriptor<ProjectConfigState> {
        if let descriptor = ProjectSettingKeys.descriptor(rawKey) { return descriptor }
        let key = rawKey.lowercased()
        if key.hasPrefix("env.") { throw SettingRefusal("\(rawKey): not an environment variable name") }
        if key.hasPrefix("agent.") {
            let ids = SpawnableAgent.catalog.map(\.id).joined(separator: ", ")
            throw SettingRefusal("\(rawKey): no such agent (agents: \(ids))")
        }
        if AppSettingKeys.descriptor(key) != nil || key.hasPrefix(AppConfigEditor.ghosttyPrefix) {
            throw SettingRefusal("\(key) is an app setting: drop --project")
        }
        throw SettingRefusal("\(rawKey): not a project setting")
    }

    private static func value(_ command: ConfigCommand, _ key: String) throws(SettingRefusal) -> String {
        guard let value = command.value, !value.trimmingCharacters(in: .whitespaces).isEmpty else {
            throw SettingRefusal("\(key): needs a value (zetty config unset --project <name> \(key) to clear it)")
        }
        return value
    }

    private static func entry(_ descriptor: SettingDescriptor<ProjectConfigState>, _ state: ProjectConfigState,
                              mask: Bool) -> ConfigReport.Entry {
        let value = descriptor.read(state)
        let effective = value != .null ? value : globalValue(descriptor.key, state.global)
        guard mask, value != .null else { return descriptor.entry(state, effective: effective) }
        let hidden = SettingValue.string(masked)
        return ConfigReport.Entry(key: descriptor.key, value: hidden, effective: hidden,
                                  default: descriptor.defaultValue, isDefault: false, kind: descriptor.kind.name,
                                  choices: descriptor.kind.choices, group: descriptor.group,
                                  applies: descriptor.applies)
    }

    /// What an override that follows falls back to; null where no one global
    /// setting stands behind it (notifications are three keys; an account
    /// follows the agent's own login).
    private static func globalValue(_ key: String, _ global: AppConfig) -> SettingValue {
        switch key {
        case "appearance": return .string(global.appearance.rawValue)
        case "theme-dark": return .string(global.themeDark)
        case "theme-light": return .string(global.themeLight)
        case "preserve-sessions": return .bool(global.preserveSessions)
        case "auto-hibernate": return .bool(global.hibernateAfter > 0)
        default: return .null
        }
    }
}
