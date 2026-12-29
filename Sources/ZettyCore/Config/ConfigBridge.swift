import Foundation

// The config core's requests, replies and events (zetty-config's bridge.rs),
// tagged by `type` as the core reads and writes them. Pure requests compute
// and touch no file: the app may ask them on the main thread. The rest read
// or write the user's files and are asked off it.

public enum ConfigRequest: Codable, Sendable, Equatable {
    case describe
    case reportConfig(config: AppConfig, all: Bool, key: String?)
    case resolveProject(settings: ProjectSettings?, fallbackName: String, global: AppConfig)
    case reportProject(state: ProjectConfigState, project: ConfigReport.ProjectRef,
                       all: Bool, key: String?, palette: [String])
    case planProjectEdit(command: ConfigCommand, state: ProjectConfigState,
                         context: Context)
    case homePathValue(path: String, home: String)
    case captureLayout(template: LayoutTemplate, root: String)
    case sanitizeEnv(env: [String: String])
    /// Settings' Ghostty editor text, read as the file parser would.
    case ghosttyLines(text: String)
    case loadConfig
    case planConfigEdit(command: ConfigCommand, context: Context)
    case commitConfig(config: AppConfig, seq: UInt64)
    case setValues(values: [(key: String, value: String)], context: Context)
    case loadProjectSettings
    case saveProjectSettings(root: String, isHome: Bool, settings: ProjectSettings)
    case resolveLayout(root: String)
    /// A given template (a moved project's) resolved against `root`.
    case resolveTemplate(template: LayoutTemplate, root: String, source: LayoutSource)
    case writeRepoLayout(root: String, template: LayoutTemplate?)
    case approveCommands(key: String, projectName: String, source: LayoutSource,
                         commands: [TemplateCommand])
    case windowAnswer(ask: UInt64, answer: WindowAnswer)

    /// The request types that compute only (the core's `is_pure`).
    public static let pureTypes = [
        "describe", "report_config", "resolve_project", "report_project", "plan_project_edit",
        "home_path_value", "capture_layout", "sanitize_env", "ghostty_lines",
    ]

    /// Asks nothing of a file: allowed on the main thread.
    public var isPure: Bool { Self.pureTypes.contains(type) }

    public var type: String {
        switch self {
        case .describe: "describe"
        case .reportConfig: "report_config"
        case .resolveProject: "resolve_project"
        case .reportProject: "report_project"
        case .planProjectEdit: "plan_project_edit"
        case .homePathValue: "home_path_value"
        case .captureLayout: "capture_layout"
        case .sanitizeEnv: "sanitize_env"
        case .ghosttyLines: "ghostty_lines"
        case .loadConfig: "load_config"
        case .planConfigEdit: "plan_config_edit"
        case .commitConfig: "commit_config"
        case .setValues: "set_values"
        case .loadProjectSettings: "load_project_settings"
        case .saveProjectSettings: "save_project_settings"
        case .resolveLayout: "resolve_layout"
        case .resolveTemplate: "resolve_template"
        case .writeRepoLayout: "write_repo_layout"
        case .approveCommands: "approve_commands"
        case .windowAnswer: "window_answer"
        }
    }

    public static func == (a: ConfigRequest, b: ConfigRequest) -> Bool {
        let e = JSONEncoder()
        e.outputFormatting = .sortedKeys
        return (try? e.encode(a)) == (try? e.encode(b))
    }

    enum K: String, CodingKey {
        case type, config, all, key, settings, fallbackName = "fallback_name", global, state, project
        case palette, command, context, path, home, template, root, env, seq, values, text
        case isHome = "is_home", projectName = "project_name", source, commands, ask, answer
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        func flag(_ k: K) throws -> Bool { try c.decodeIfPresent(Bool.self, forKey: k) ?? false }
        switch try c.decode(String.self, forKey: .type) {
        case "describe": self = .describe
        case "report_config":
            self = .reportConfig(config: try c.decode(AppConfig.self, forKey: .config),
                                 all: try flag(.all), key: try c.decodeIfPresent(String.self, forKey: .key))
        case "resolve_project":
            self = .resolveProject(settings: try c.decodeIfPresent(ProjectSettings.self, forKey: .settings),
                                   fallbackName: try c.decode(String.self, forKey: .fallbackName),
                                   global: try c.decode(AppConfig.self, forKey: .global))
        case "report_project":
            self = .reportProject(state: try c.decode(ProjectConfigState.self, forKey: .state),
                                  project: try c.decode(ConfigReport.ProjectRef.self, forKey: .project),
                                  all: try flag(.all), key: try c.decodeIfPresent(String.self, forKey: .key),
                                  palette: try c.decodeIfPresent([String].self, forKey: .palette) ?? [])
        case "plan_project_edit":
            self = .planProjectEdit(command: try c.decode(ConfigCommand.self, forKey: .command),
                                    state: try c.decode(ProjectConfigState.self, forKey: .state),
                                    context: try c.decode(Context.self, forKey: .context))
        case "home_path_value":
            self = .homePathValue(path: try c.decode(String.self, forKey: .path), home: try c.decode(String.self, forKey: .home))
        case "capture_layout":
            self = .captureLayout(template: try c.decode(LayoutTemplate.self, forKey: .template),
                                  root: try c.decode(String.self, forKey: .root))
        case "sanitize_env": self = .sanitizeEnv(env: try c.decode([String: String].self, forKey: .env))
        case "ghostty_lines": self = .ghosttyLines(text: try c.decode(String.self, forKey: .text))
        case "load_config": self = .loadConfig
        case "plan_config_edit":
            self = .planConfigEdit(command: try c.decode(ConfigCommand.self, forKey: .command),
                                   context: try c.decode(Context.self, forKey: .context))
        case "commit_config":
            self = .commitConfig(config: try c.decode(AppConfig.self, forKey: .config),
                                 seq: try c.decode(UInt64.self, forKey: .seq))
        case "set_values":
            let pairs = try c.decode([[String]].self, forKey: .values)
            guard pairs.allSatisfy({ $0.count == 2 }) else {
                throw DecodingError.dataCorruptedError(forKey: .values, in: c, debugDescription: "a value is not a key and a value")
            }
            self = .setValues(values: pairs.map { (key: $0[0], value: $0[1]) },
                              context: try c.decode(Context.self, forKey: .context))
        case "load_project_settings": self = .loadProjectSettings
        case "save_project_settings":
            self = .saveProjectSettings(root: try c.decode(String.self, forKey: .root), isHome: try flag(.isHome),
                                        settings: try c.decode(ProjectSettings.self, forKey: .settings))
        case "resolve_layout": self = .resolveLayout(root: try c.decode(String.self, forKey: .root))
        case "resolve_template":
            self = .resolveTemplate(template: try c.decode(LayoutTemplate.self, forKey: .template),
                                    root: try c.decode(String.self, forKey: .root),
                                    source: try c.decode(LayoutSource.self, forKey: .source))
        case "write_repo_layout":
            self = .writeRepoLayout(root: try c.decode(String.self, forKey: .root),
                                    template: try c.decodeIfPresent(LayoutTemplate.self, forKey: .template))
        case "approve_commands":
            self = .approveCommands(key: try c.decode(String.self, forKey: .key),
                                    projectName: try c.decode(String.self, forKey: .projectName),
                                    source: try c.decode(LayoutSource.self, forKey: .source),
                                    commands: try c.decode([TemplateCommand].self, forKey: .commands))
        case "window_answer":
            self = .windowAnswer(ask: try c.decode(UInt64.self, forKey: .ask),
                                 answer: try c.decode(WindowAnswer.self, forKey: .answer))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no config request \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        try c.encode(type, forKey: .type)
        switch self {
        case .describe, .loadConfig, .loadProjectSettings: break
        case .reportConfig(let config, let all, let key):
            try c.encode(config, forKey: .config); try c.encode(all, forKey: .all)
            try c.encodeIfPresent(key, forKey: .key)
        case .resolveProject(let settings, let fallbackName, let global):
            try c.encodeIfPresent(settings, forKey: .settings); try c.encode(fallbackName, forKey: .fallbackName)
            try c.encode(global, forKey: .global)
        case .reportProject(let state, let project, let all, let key, let palette):
            try c.encode(state, forKey: .state); try c.encode(project, forKey: .project)
            try c.encode(all, forKey: .all); try c.encodeIfPresent(key, forKey: .key)
            try c.encode(palette, forKey: .palette)
        case .planProjectEdit(let command, let state, let context):
            try c.encode(command, forKey: .command); try c.encode(state, forKey: .state)
            try c.encode(context, forKey: .context)
        case .homePathValue(let path, let home):
            try c.encode(path, forKey: .path); try c.encode(home, forKey: .home)
        case .captureLayout(let template, let root):
            try c.encode(template, forKey: .template); try c.encode(root, forKey: .root)
        case .sanitizeEnv(let env): try c.encode(env, forKey: .env)
        case .ghosttyLines(let text): try c.encode(text, forKey: .text)
        case .planConfigEdit(let command, let context):
            try c.encode(command, forKey: .command); try c.encode(context, forKey: .context)
        case .commitConfig(let config, let seq):
            try c.encode(config, forKey: .config); try c.encode(seq, forKey: .seq)
        case .setValues(let values, let context):
            try c.encode(values.map { [$0.key, $0.value] }, forKey: .values); try c.encode(context, forKey: .context)
        case .saveProjectSettings(let root, let isHome, let settings):
            try c.encode(root, forKey: .root); try c.encode(isHome, forKey: .isHome)
            try c.encode(settings, forKey: .settings)
        case .resolveLayout(let root): try c.encode(root, forKey: .root)
        case .resolveTemplate(let template, let root, let source):
            try c.encode(template, forKey: .template); try c.encode(root, forKey: .root)
            try c.encode(source, forKey: .source)
        case .writeRepoLayout(let root, let template):
            try c.encode(root, forKey: .root); try c.encodeIfPresent(template, forKey: .template)
        case .approveCommands(let key, let projectName, let source, let commands):
            try c.encode(key, forKey: .key); try c.encode(projectName, forKey: .projectName)
            try c.encode(source, forKey: .source); try c.encode(commands, forKey: .commands)
        case .windowAnswer(let ask, let answer):
            try c.encode(ask, forKey: .ask); try c.encode(answer, forKey: .answer)
        }
    }
}

public enum ConfigReply: Codable, Sendable, Equatable {
    case descriptors(app: [DescriptorInfo], project: [DescriptorInfo])
    case report(ConfigReport)
    case resolvedProject(ResolvedProjectSettings)
    case projectPlanned(settings: ProjectSettings, action: ProjectAction?, message: String)
    case homePath(String?)
    case layout(LayoutTemplate)
    case env([String: String])
    /// The Ghostty editor's lines: what the file would forward, and one
    /// message per line it would not.
    case ghosttyLines(directives: [GhosttyDirective], issues: [String])
    case config(ConfigSnapshot)
    case configPlanned(Planned, seq: UInt64)
    /// The edit is not allowed; `message` says why, as the CLI prints it.
    case refused(message: String)
    /// The file changed after the plan was made: plan again.
    case stale
    case projectSettings(ProjectSettingsFile)
    case layoutResolved(ResolvedLayout?, commands: [TemplateCommand], status: String)
    case approval(run: Bool)
    case done
    case error(message: String)

    enum K: String, CodingKey {
        case type, app, project, report, resolved, settings, action, message, value, template, env
        case snapshot, planned, seq, file, commands, status, run, directives, issues
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .type) {
        case "descriptors":
            self = .descriptors(app: try c.decode([DescriptorInfo].self, forKey: .app),
                                project: try c.decode([DescriptorInfo].self, forKey: .project))
        case "report": self = .report(try c.decode(ConfigReport.self, forKey: .report))
        case "resolved_project": self = .resolvedProject(try c.decode(ResolvedProjectSettings.self, forKey: .resolved))
        case "project_planned":
            self = .projectPlanned(settings: try c.decode(ProjectSettings.self, forKey: .settings),
                                   action: try c.decodeIfPresent(ProjectAction.self, forKey: .action),
                                   message: try c.decode(String.self, forKey: .message))
        case "home_path": self = .homePath(try c.decodeIfPresent(String.self, forKey: .value))
        case "layout": self = .layout(try c.decode(LayoutTemplate.self, forKey: .template))
        case "env": self = .env(try c.decode([String: String].self, forKey: .env))
        case "ghostty_lines":
            self = .ghosttyLines(directives: try c.decode([GhosttyDirective].self, forKey: .directives),
                                 issues: try c.decode([String].self, forKey: .issues))
        case "config": self = .config(try c.decode(ConfigSnapshot.self, forKey: .snapshot))
        case "config_planned":
            self = .configPlanned(try c.decode(Planned.self, forKey: .planned),
                                  seq: try c.decode(UInt64.self, forKey: .seq))
        case "refused": self = .refused(message: try c.decode(String.self, forKey: .message))
        case "stale": self = .stale
        case "project_settings": self = .projectSettings(try c.decode(ProjectSettingsFile.self, forKey: .file))
        case "layout_resolved":
            self = .layoutResolved(try c.decodeIfPresent(ResolvedLayout.self, forKey: .resolved),
                                   commands: try c.decode([TemplateCommand].self, forKey: .commands),
                                   status: try c.decode(String.self, forKey: .status))
        case "approval": self = .approval(run: try c.decode(Bool.self, forKey: .run))
        case "done": self = .done
        case "error": self = .error(message: try c.decode(String.self, forKey: .message))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no config reply \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .descriptors(let app, let project):
            try c.encode("descriptors", forKey: .type); try c.encode(app, forKey: .app)
            try c.encode(project, forKey: .project)
        case .report(let r): try c.encode("report", forKey: .type); try c.encode(r, forKey: .report)
        case .resolvedProject(let r): try c.encode("resolved_project", forKey: .type); try c.encode(r, forKey: .resolved)
        case .projectPlanned(let settings, let action, let message):
            try c.encode("project_planned", forKey: .type); try c.encode(settings, forKey: .settings)
            try c.encodeIfPresent(action, forKey: .action); try c.encode(message, forKey: .message)
        case .homePath(let v): try c.encode("home_path", forKey: .type); try c.encodeIfPresent(v, forKey: .value)
        case .layout(let t): try c.encode("layout", forKey: .type); try c.encode(t, forKey: .template)
        case .env(let e): try c.encode("env", forKey: .type); try c.encode(e, forKey: .env)
        case .ghosttyLines(let directives, let issues):
            try c.encode("ghostty_lines", forKey: .type)
            try c.encode(directives, forKey: .directives)
            try c.encode(issues, forKey: .issues)
        case .config(let s): try c.encode("config", forKey: .type); try c.encode(s, forKey: .snapshot)
        case .configPlanned(let p, let seq):
            try c.encode("config_planned", forKey: .type); try c.encode(p, forKey: .planned)
            try c.encode(seq, forKey: .seq)
        case .refused(let m): try c.encode("refused", forKey: .type); try c.encode(m, forKey: .message)
        case .stale: try c.encode("stale", forKey: .type)
        case .projectSettings(let f): try c.encode("project_settings", forKey: .type); try c.encode(f, forKey: .file)
        case .layoutResolved(let resolved, let commands, let status):
            try c.encode("layout_resolved", forKey: .type); try c.encodeIfPresent(resolved, forKey: .resolved)
            try c.encode(commands, forKey: .commands); try c.encode(status, forKey: .status)
        case .approval(let run): try c.encode("approval", forKey: .type); try c.encode(run, forKey: .run)
        case .done: try c.encode("done", forKey: .type)
        case .error(let m): try c.encode("error", forKey: .type); try c.encode(m, forKey: .message)
        }
    }
}

/// What the core tells the app without being asked.
public enum ConfigEvent: Codable, Sendable, Equatable {
    /// The config file changed on disk (an edit by hand, or the CLI's).
    case configChanged(ConfigSnapshot)

    /// The event types the config core sends, beside the agent core's.
    public static let types = ["config_changed"]

    enum K: String, CodingKey { case type, snapshot }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .type) {
        case "config_changed": self = .configChanged(try c.decode(ConfigSnapshot.self, forKey: .snapshot))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no config event \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .configChanged(let s): try c.encode("config_changed", forKey: .type); try c.encode(s, forKey: .snapshot)
        }
    }
}

/// What the core asks a window to show.
public enum WindowRequest: Codable, Sendable, Equatable {
    /// A repo's startup commands, to run or not.
    case trustCommands(projectName: String, commands: [TemplateCommand])

    enum K: String, CodingKey { case kind, projectName = "project_name", commands }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "trust_commands":
            self = .trustCommands(projectName: try c.decode(String.self, forKey: .projectName),
                                  commands: try c.decode([TemplateCommand].self, forKey: .commands))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "no window request \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .trustCommands(let name, let commands):
            try c.encode("trust_commands", forKey: .kind); try c.encode(name, forKey: .projectName)
            try c.encode(commands, forKey: .commands)
        }
    }
}

/// The window's answer to a `WindowRequest`.
public enum WindowAnswer: Codable, Sendable, Equatable {
    case trust(run: Bool)

    enum K: String, CodingKey { case kind, run }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "trust": self = .trust(run: try c.decode(Bool.self, forKey: .run))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "no window answer \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .trust(let run): try c.encode("trust", forKey: .kind); try c.encode(run, forKey: .run)
        }
    }
}
