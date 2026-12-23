import Foundation

/// What `zetty config` asks the app: one of list, get, set or unset, for the
/// app's settings or (with `project`) one project's.
public struct ConfigCommand: Codable, Equatable, Sendable {
    public enum Action: String, Codable, Sendable {
        case list, get, set, unset
    }

    public var action: Action
    public var key: String?
    public var value: String?
    /// `set --add`: append another line of a repeatable key.
    public var add: Bool
    /// `list --all`: every setting, not only those off their default.
    public var all: Bool
    /// A project's name or id; nil for the app's settings.
    public var project: String?

    public init(action: Action, key: String? = nil, value: String? = nil, add: Bool = false,
                all: Bool = false, project: String? = nil) {
        self.action = action
        self.key = key
        self.value = value
        self.add = add
        self.all = all
        self.project = project
    }

    private enum CodingKeys: String, CodingKey { case action, key, value, add, all, project }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        action = try c.decode(Action.self, forKey: .action)
        key = try c.decodeIfPresent(String.self, forKey: .key)
        value = try c.decodeIfPresent(String.self, forKey: .value)
        add = try c.decodeIfPresent(Bool.self, forKey: .add) ?? false
        all = try c.decodeIfPresent(Bool.self, forKey: .all) ?? false
        project = try c.decodeIfPresent(String.self, forKey: .project)
    }
}

/// What `zetty config` answers: the settings asked for, and for set/unset the
/// one line saying what happened. Its JSON is `zetty config … --json`'s
/// documented shape (`control-cli.md`).
public struct ConfigReport: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public let key: String
        /// What is stored; for a project override, null follows the global setting.
        public let value: SettingValue
        /// What is in force.
        public let effective: SettingValue
        /// What `unset` gives.
        public let `default`: SettingValue
        public let isDefault: Bool
        public let kind: String
        public let choices: [String]?
        public let group: String
        public let applies: SettingApplies

        /// The same entry offering `choices`.
        func offering(_ choices: [String]) -> Entry {
            Entry(key: key, value: value, effective: effective, default: `default`, isDefault: isDefault,
                  kind: kind, choices: choices, group: group, applies: applies)
        }

        public init(key: String, value: SettingValue, effective: SettingValue, default: SettingValue,
                    isDefault: Bool, kind: String, choices: [String]?, group: String, applies: SettingApplies) {
            self.key = key
            self.value = value
            self.effective = effective
            self.default = `default`
            self.isDefault = isDefault
            self.kind = kind
            self.choices = choices
            self.group = group
            self.applies = applies
        }
    }

    public struct ProjectRef: Codable, Equatable, Sendable {
        public let id: String
        public let name: String
        public init(id: String, name: String) {
            self.id = id
            self.name = name
        }
    }

    /// "app" or "project".
    public var scope: String
    public var project: ProjectRef?
    public var settings: [Entry]
    public var message: String?

    public init(scope: String, project: ProjectRef? = nil, settings: [Entry], message: String? = nil) {
        self.scope = scope
        self.project = project
        self.settings = settings
        self.message = message
    }
}

extension SettingDescriptor {
    /// This setting's report entry for `model`; `effective` defaults to the value.
    func entry(_ model: Model, effective: SettingValue? = nil, key: String? = nil) -> ConfigReport.Entry {
        let value = read(model)
        return ConfigReport.Entry(key: key ?? self.key, value: value, effective: effective ?? value,
                                  default: defaultValue, isDefault: value == defaultValue, kind: kind.name,
                                  choices: kind.choices, group: group, applies: applies)
    }
}
