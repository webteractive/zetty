import AppKit
import ZettyCore
import ZettyServer

/// A project's layout as the config core resolved it: folders absolute,
/// with the startup commands the template would type.
struct LayoutResolution {
    let layout: ResolvedLayout
    let commands: [TemplateCommand]
}

/// Project settings, layout templates and startup-command trust through the
/// config core (zetty-config): it reads and writes `project-settings.json`,
/// the repo's `.zetty/project.json`, the global template and the trust file.
extension AppDelegate {
    /// Every project's settings, read once at launch (before the window).
    func loadProjectSettingsAtLaunch() -> ProjectSettingsFile {
        guard let core = agentCore else { return ProjectSettingsFile() }
        do {
            guard case .projectSettings(let file) = try core.configWaiting(.loadProjectSettings) else {
                throw ServerError(message: "the core did not answer with the project settings")
            }
            return file
        } catch {
            ZettyLog.lifecycle.error("project settings: launch read failed: \(String(describing: error))")
            return ProjectSettingsFile()
        }
    }

    /// `settings` (already applied in memory) written for `project`, off
    /// main. `done`, on main, gets the error, or nil once saved.
    func saveProjectSettings(_ settings: ProjectSettings, for project: ProjectRuntime,
                             done: (@MainActor @Sendable (String?) -> Void)? = nil) {
        guard let core = agentCore else {
            ZettyLog.lifecycle.error("project settings: not saved, the config core did not start")
            if let done { MainActor.assumeIsolated { done(Self.noCore) } }
            return
        }
        let name = project.name
        core.config(.saveProjectSettings(root: project.rootPath, isHome: project.isHome, settings: settings)) { result in
            let error: String?
            switch result {
            case .success(.projectSettings): error = nil
            case .success(.error(let message)), .success(.refused(let message)): error = message
            case .success(let other): error = "the config core answered \(String(describing: other))"
            case .failure(let failure): error = failure.message
            }
            if let error { ZettyLog.lifecycle.error("project settings: \(name) not saved: \(error)") }
            if let done { DispatchQueue.main.async { MainActor.assumeIsolated { done(error) } } }
        }
    }

    /// `saveProjectSettings`, waited for: the socket's `zetty config`
    /// reports the error. The error's words, or nil once saved.
    func saveProjectSettingsWaiting(_ settings: ProjectSettings, for project: ProjectRuntime) -> String? {
        guard let core = agentCore else { return Self.noCore }
        do {
            switch try core.configWaiting(.saveProjectSettings(root: project.rootPath, isHome: project.isHome,
                                                               settings: settings)) {
            case .projectSettings: return nil
            case .error(let message), .refused(let message): return message
            case let other: return "the config core answered \(String(describing: other))"
            }
        } catch {
            return "the config core did not answer: \(error)"
        }
    }

    /// `own` settings (or the source's, for a clone) over the app's config.
    func resolvedProjectSettings(_ settings: ProjectSettings?, fallbackName: String) -> ResolvedProjectSettings {
        if let core = agentCore,
           case .resolvedProject(let resolved)? = try? core.pure(
               .resolveProject(settings: settings, fallbackName: fallbackName, global: appConfig)) {
            return resolved
        }
        return .withoutOverrides(name: fallbackName, global: appConfig)
    }

    /// The project's layout (its repo file's, else the global default) and
    /// the Layout row's words. Reads files: on main it waits for the core,
    /// which never needs main to answer it.
    func resolveLayout(for project: ProjectRuntime) -> (resolution: LayoutResolution?, status: String) {
        layoutReply(.resolveLayout(root: project.rootPath))
    }

    /// A moved project's template (folders relative to the project) made
    /// absolute against `root`, a folder it no longer has opening at the root.
    func resolveMovedLayout(_ template: LayoutTemplate, root: String) -> LayoutTemplate? {
        layoutReply(.resolveTemplate(template: template, root: root, source: .globalDefault))
            .resolution?.layout.template
    }

    private func layoutReply(_ request: ConfigRequest) -> (resolution: LayoutResolution?, status: String) {
        guard let core = agentCore else { return (nil, "None") }
        do {
            guard case .layoutResolved(let layout, let commands, let status) = try core.configWaiting(request) else {
                throw ServerError(message: "the core did not answer with a layout")
            }
            return (layout.map { LayoutResolution(layout: $0, commands: commands) }, status)
        } catch {
            ZettyLog.lifecycle.error("layout: \(request.type) failed: \(String(describing: error))")
            return (nil, "None")
        }
    }

    /// `project`'s live tabs as a template, folders relative to the project
    /// (what the repo file and a move's manifest hold).
    func capturedLayout(of project: ProjectRuntime) -> LayoutTemplate {
        let absolute = LayoutTemplate.capture(from: project.tabList)
        guard let core = agentCore,
              case .layout(let relative)? = try? core.pure(.captureLayout(template: absolute, root: project.rootPath))
        else { return absolute }
        return relative
    }

    /// Captures (`template`) or clears (nil) the layout in the project's
    /// `.zetty/project.json`. Waits for the core; the error's words, or nil.
    @discardableResult
    func writeRepoLayout(_ template: LayoutTemplate?, for project: ProjectRuntime) -> String? {
        guard let core = agentCore else { return Self.noCore }
        do {
            switch try core.configWaiting(.writeRepoLayout(root: project.rootPath, template: template)) {
            case .done: return nil
            case .error(let message), .refused(let message): return message
            case let other: return "the config core answered \(String(describing: other))"
            }
        } catch {
            return "the config core did not answer: \(error)"
        }
    }

    /// Whether a template's startup commands may run. The user's own global
    /// template never asks; a repo's new or changed commands are put to the
    /// person by the core (the window's trust prompt), which remembers a yes
    /// for exactly the commands shown. `decide` is called on main.
    func approveTemplateCommands(_ resolution: LayoutResolution, for project: ProjectRuntime,
                                 decide: @escaping (Bool) -> Void) {
        guard resolution.layout.source == .repoFile, !resolution.commands.isEmpty else { return decide(true) }
        guard let core = agentCore else {
            ZettyLog.lifecycle.error("startup commands: not run for \(project.name), the config core did not start")
            return decide(false)
        }
        let name = project.name
        let answer = MainCallback(decide)
        core.config(.approveCommands(key: project.settingsKey, projectName: name,
                                     source: resolution.layout.source, commands: resolution.commands)) { result in
            let run: Bool
            switch result {
            case .success(.approval(let yes)): run = yes
            case .success(let other):
                ZettyLog.lifecycle.error("startup commands: \(name): the core answered \(String(describing: other))")
                run = false
            case .failure(let error):
                ZettyLog.lifecycle.error("startup commands: \(name): \(error.message)")
                run = false
            }
            if !run { ZettyLog.lifecycle.log("startup commands: not run for \(name)") }
            DispatchQueue.main.async { answer.call(run) }
        }
    }
}

/// A main-thread callback carried across the core's thread.
private final class MainCallback: @unchecked Sendable {
    private let body: (Bool) -> Void
    init(_ body: @escaping (Bool) -> Void) { self.body = body }
    func call(_ value: Bool) { body(value) }
}
