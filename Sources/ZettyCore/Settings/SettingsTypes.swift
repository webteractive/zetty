import Foundation

// A project's settings, layout and startup commands as the config core
// (zetty-config) writes them across the bridge. `LayoutTemplate` is the
// Swift one: its JSON is the repo file's, which both sides write alike.

extension ConfigMirror {
    /// An agent a project offers in its new-pane chooser.
    public struct ProjectAgent: Codable, Sendable, Equatable {
        public var id: String
        public var command: String
        public init(id: String, command: String) { self.id = id; self.command = command }
    }

    /// One project's overrides, as `project-settings.json` keeps them.
    public struct ProjectSettings: Codable, Sendable, Equatable {
        public var name: String?
        public var color: String?
        public var icon: String?
        public var appearanceOverride: String?
        public var themeDarkOverride: String?
        public var themeLightOverride: String?
        public var preserveSessionsOverride: Bool?
        public var notificationsOverride: Bool?
        public var env: [String: String]?
        public var accountID: String?
        public var agents: [ProjectAgent]?
        public var promptAgentOnNewPane: Bool?
        public var autoHibernate: Bool?
        public var broadcastScope: String?

        public init() {}
    }

    /// `project-settings.json`: every project's overrides by key.
    public struct ProjectSettingsFile: Codable, Sendable, Equatable {
        public var schemaVersion: Int
        public var settings: [String: ProjectSettings]

        public init(schemaVersion: Int = 1, settings: [String: ProjectSettings] = [:]) {
            self.schemaVersion = schemaVersion
            self.settings = settings
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            schemaVersion = try c.decodeIfPresent(Int.self, forKey: .schemaVersion) ?? 1
            settings = try c.decodeIfPresent([String: ProjectSettings].self, forKey: .settings) ?? [:]
        }
    }

    /// A project's settings with the app's config filled in.
    public struct ResolvedProjectSettings: Codable, Sendable, Equatable {
        public var name: String
        public var colorID: String?
        public var icon: String?
        public var appearanceOverride: String?
        public var themeDarkOverride: String?
        public var themeLightOverride: String?
        public var preserveSessions: Bool
        public var notifySound: Bool
        public var notifyBadge: Bool
        public var notifySystem: Bool
        public var env: [String: String]
        public var accountID: String?

        enum CodingKeys: String, CodingKey {
            case name, colorID = "color_id", icon, appearanceOverride = "appearance_override"
            case themeDarkOverride = "theme_dark_override", themeLightOverride = "theme_light_override"
            case preserveSessions = "preserve_sessions", notifySound = "notify_sound"
            case notifyBadge = "notify_badge", notifySystem = "notify_system", env
            case accountID = "account_id"
        }
    }

    /// What `zetty config --project` reads and edits for one project.
    public struct ProjectConfigState: Codable, Sendable, Equatable {
        public var projectName: String
        public var settings: ProjectSettings
        public var layout: String
        public var serverPanes: Bool?
        public var serverProject: Bool?
        public var global: AppConfig
        public var serverSwitching: Bool

        public init(projectName: String, settings: ProjectSettings, layout: String,
                    serverPanes: Bool? = nil, serverProject: Bool? = nil, global: AppConfig,
                    serverSwitching: Bool = false) {
            self.projectName = projectName; self.settings = settings; self.layout = layout
            self.serverPanes = serverPanes; self.serverProject = serverProject
            self.global = global; self.serverSwitching = serverSwitching
        }

        enum CodingKeys: String, CodingKey {
            case projectName = "project_name", settings, layout, serverPanes = "server_panes"
            case serverProject = "server_project", global, serverSwitching = "server_switching"
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            projectName = try c.decode(String.self, forKey: .projectName)
            settings = try c.decode(ProjectSettings.self, forKey: .settings)
            layout = try c.decode(String.self, forKey: .layout)
            serverPanes = try c.decodeIfPresent(Bool.self, forKey: .serverPanes)
            serverProject = try c.decodeIfPresent(Bool.self, forKey: .serverProject)
            global = try c.decode(AppConfig.self, forKey: .global)
            serverSwitching = try c.decodeIfPresent(Bool.self, forKey: .serverSwitching) ?? false
        }
    }

    /// What a project edit asks the app to do beyond saving its settings.
    public enum ProjectAction: Codable, Sendable, Equatable {
        case captureLayout
        case clearLayout
        case serverPanes(Bool)
        case serverProject(Bool)

        enum CodingKeys: String, CodingKey { case type, on }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            switch try c.decode(String.self, forKey: .type) {
            case "capture_layout": self = .captureLayout
            case "clear_layout": self = .clearLayout
            case "server_panes": self = .serverPanes(try c.decode(Bool.self, forKey: .on))
            case "server_project": self = .serverProject(try c.decode(Bool.self, forKey: .on))
            case let other:
                throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no project action \(other)")
            }
        }

        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            switch self {
            case .captureLayout: try c.encode("capture_layout", forKey: .type)
            case .clearLayout: try c.encode("clear_layout", forKey: .type)
            case .serverPanes(let on): try c.encode("server_panes", forKey: .type); try c.encode(on, forKey: .on)
            case .serverProject(let on): try c.encode("server_project", forKey: .type); try c.encode(on, forKey: .on)
            }
        }
    }

    /// One pane's startup command, with the folder as the template wrote it.
    public struct TemplateCommand: Codable, Sendable, Equatable {
        public var workingDir: String
        public var command: String
        public init(workingDir: String, command: String) { self.workingDir = workingDir; self.command = command }
    }

    /// Where a project's template came from.
    public enum LayoutSource: String, Codable, Sendable {
        case repoFile = "repo_file"
        case globalDefault = "global_default"
    }

    public struct ResolvedLayout: Codable, Sendable, Equatable {
        public var template: LayoutTemplate
        public var source: LayoutSource
    }
}
