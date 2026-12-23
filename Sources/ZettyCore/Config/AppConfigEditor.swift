import Foundation

/// `zetty config` for the app's settings (`~/.config/zetty/config`): Zetty
/// keys through `AppSettingKeys`, key bindings, and Ghostty lines written
/// `ghostty.<key>`. Pure: the app saves the result and checks Ghostty lines
/// with libghostty when `ghosttyChanged`.
public enum AppConfigEditor {
    public static let ghosttyPrefix = "ghostty."

    public static func report(_ config: AppConfig, all: Bool, key: String?) throws(SettingRefusal) -> ConfigReport {
        if let key {
            return ConfigReport(scope: "app", settings: [try entry(config, key)])
        }
        let entries = AppSettingKeys.descriptors.map { $0.entry(config) }
            + ghosttyKeys(config).map { ghosttyEntry(config, $0) }
        return ConfigReport(scope: "app", settings: all ? entries : entries.filter { !$0.isDefault })
    }

    public static func apply(_ command: ConfigCommand, to config: AppConfig,
                             context: SettingContext) throws(SettingRefusal)
        -> (config: AppConfig, message: String, ghosttyChanged: Bool) {
        guard let rawKey = command.key?.trimmingCharacters(in: .whitespaces), !rawKey.isEmpty else {
            throw SettingRefusal("which setting? zetty config \(command.action.rawValue) <key>")
        }
        let key = rawKey.lowercased()
        if let value = command.value { try SettingCheck.oneLine(key, value) }
        if command.action == .unset, AppConfig.isReservedButUnsupported(key), AppSettingKeys.descriptor(key) == nil {
            guard config.unsupportedKeys.contains(key) else { throw SettingRefusal("\(key) is not set") }
            var next = config
            next.unsupportedKeys.removeAll { $0 == key }
            return (next, "\(key) removed", false)
        }
        if key.hasPrefix(ghosttyPrefix) {
            return try applyGhostty(command, String(rawKey.dropFirst(ghosttyPrefix.count)), config)
        }
        let descriptor = try descriptor(key)
        if command.add, descriptor.kind != .repeatable {
            throw SettingRefusal("--add is for bind, copy-bind and ghostty.<key>")
        }
        var next = config
        switch command.action {
        case .set:
            let raw = try value(command, key)
            if command.add {
                let values = AppSettingKeys.bindingValues(config, key) + [try SettingCheck.text(key, raw)]
                next = try AppSettingKeys.settingBindings(config, key, values)
            } else {
                try descriptor.write(&next, raw, context)
            }
            // What the file would read back differently (0.5 seconds is
            // written "0", which is off) is refused, not saved as that.
            let saved = descriptor.read(AppConfig.parse(next.rendered()))
            if saved != descriptor.read(next) {
                throw SettingRefusal("\(key): \"\(raw)\" would be saved as \(saved.display)")
            }
            let shown = descriptor.read(next).display
            let message = next == config ? "\(key) is already \(shown)" : "\(key) = \(shown)"
            return (next, message, false)
        case .unset:
            descriptor.reset(&next)
            let message = next == config ? "\(key) is already the default"
                : "\(key) = \(descriptor.read(next).display) (the default)"
            return (next, message, false)
        case .list, .get:
            throw SettingRefusal("\(command.action.rawValue) changes nothing; ask for set or unset")
        }
    }

    // MARK: - Ghostty lines

    private static func applyGhostty(_ command: ConfigCommand, _ name: String, _ config: AppConfig)
        throws(SettingRefusal) -> (config: AppConfig, message: String, ghosttyChanged: Bool) {
        let key = "\(ghosttyPrefix)\(name)"
        guard !name.isEmpty, !name.contains(where: { $0 == "=" || $0.isWhitespace }) else {
            throw SettingRefusal("\(key): not a Ghostty key")
        }
        let existing = config.ghostty.filter { $0.key == name }
        var directives = config.ghostty.filter { $0.key != name }
        switch command.action {
        case .set:
            let raw = try SettingCheck.text(key, try value(command, key))
            // set replaces every line of the key; --add appends one more.
            directives = (command.add ? config.ghostty : directives)
                + [GhosttyDirective(key: name, value: raw)]
        case .unset:
            guard !existing.isEmpty else { return (config, "\(key) is not set", false) }
        case .list, .get:
            throw SettingRefusal("\(command.action.rawValue) changes nothing; ask for set or unset")
        }
        // Through the Settings editor's own rules: a line the parser would
        // read as a Zetty key is reported, not kept.
        let text = directives.map { "\($0.key) = \($0.value)" }.joined(separator: "\n")
        let result = config.settingGhosttyDirectives(text)
        if let issue = result.issues.first { throw SettingRefusal("\(key): \(issue)") }
        var next = config
        next.ghostty = result.config.ghostty
        let values = next.ghostty.filter { $0.key == name }.map(\.value)
        let message: String
        if next == config {
            message = "\(key) is already \(values.joined(separator: ", "))"
        } else if command.action == .unset {
            message = "\(key) removed"
        } else {
            message = "\(key) = \(values.joined(separator: ", "))"
        }
        return (next, message, next != config)
    }

    // MARK: - Helpers

    private static func descriptor(_ key: String) throws(SettingRefusal) -> SettingDescriptor<AppConfig> {
        if let descriptor = AppSettingKeys.descriptor(key) { return descriptor }
        if ProjectSettingKeys.descriptor(key) != nil || ProjectSettingKeys.isFamilyKey(key) {
            throw SettingRefusal("\(key) is a project setting: add --project <name>")
        }
        if AppConfig.isReservedButUnsupported(key) {
            throw SettingRefusal("\(key): not a setting this Zetty has")
        }
        throw SettingRefusal("\(key): not a Zetty setting (Ghostty settings are \(ghosttyPrefix)\(key))")
    }

    private static func value(_ command: ConfigCommand, _ key: String) throws(SettingRefusal) -> String {
        guard let value = command.value, !value.trimmingCharacters(in: .whitespaces).isEmpty else {
            throw SettingRefusal("\(key): needs a value (zetty config unset \(key) for the default)")
        }
        return value
    }

    private static func entry(_ config: AppConfig, _ rawKey: String) throws(SettingRefusal) -> ConfigReport.Entry {
        let key = rawKey.trimmingCharacters(in: .whitespaces)
        if key.lowercased().hasPrefix(ghosttyPrefix) {
            return ghosttyEntry(config, String(key.dropFirst(ghosttyPrefix.count)))
        }
        return try descriptor(key.lowercased()).entry(config)
    }

    /// Ghostty keys in the order they first appear.
    private static func ghosttyKeys(_ config: AppConfig) -> [String] {
        var seen = Set<String>()
        return config.ghostty.map(\.key).filter { seen.insert($0).inserted }
    }

    private static func ghosttyEntry(_ config: AppConfig, _ name: String) -> ConfigReport.Entry {
        let values = config.ghostty.filter { $0.key == name }.map(\.value)
        let value: SettingValue = values.isEmpty ? .null : .list(values)
        return ConfigReport.Entry(key: "\(ghosttyPrefix)\(name)", value: value, effective: value, default: .null,
                                  isDefault: values.isEmpty, kind: SettingKind.repeatable.name, choices: nil,
                                  group: "Ghostty", applies: .now)
    }
}
