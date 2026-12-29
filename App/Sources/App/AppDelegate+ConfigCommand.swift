import AppKit
import ZettyCore
import ZettyGhostty
import ZettyServer

/// `zetty config`: app settings through the config core (planned, checked
/// here, committed); project settings reported and planned by the core and
/// saved as the Project Settings sheet saves. It runs inside the socket's
/// main-thread handler, so it never shows a dialog.
extension AppDelegate {
    func handleConfigCommand(_ command: ConfigCommand) -> ControlResponse {
        do {
            if let project = command.project {
                return .config(try projectConfig(command, project: project))
            }
            return .config(try appConfigCommand(command))
        } catch {
            return .error(error.message)
        }
    }

    // MARK: - App settings

    private func appConfigCommand(_ command: ConfigCommand) throws(SettingRefusal) -> ConfigReport {
        guard let core = agentCore else { throw SettingRefusal("the config core did not start: see the log") }
        // The file as it is now, not as the core last saw it (a hand edit
        // less than a second old).
        let fresh: ConfigSnapshot
        switch try ask(core, .loadConfig) {
        case .config(let snapshot): fresh = snapshot
        case let other: throw SettingRefusal("the config core answered \(String(describing: other))")
        }
        switch command.action {
        case .list, .get:
            let all = command.action == .list && command.all
            let key = command.action == .get ? command.key : nil
            let reply: ConfigReply
            do { reply = try core.pure(.reportConfig(config: fresh.config, all: all, key: key)) } catch {
                throw SettingRefusal("the config core did not answer: \(error)")
            }
            switch reply {
            case .report(let report): return report
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("the config core answered \(String(describing: other))")
            }
        case .set, .unset:
            try refuseUnappliedEditor(for: command.key ?? "")
            let before = fresh.config
            let done = try Self.planAndCommit(command, core: core, context: configContext(), current: fresh.config)
            if let snapshot = done.snapshot {
                // What a change on disk does (an open Settings refreshes).
                applyConfigSnapshot(snapshot)
                MainActor.assumeIsolated { moveShownViews(from: before) }   // the socket handler runs on main
            }
            return ConfigReport(scope: "app", settings: [], message: done.message)
        }
    }

    /// The core's answer, waited for: this runs in the socket's handler on
    /// main, which waited for the config file itself before.
    private func ask(_ core: AgentCore, _ request: ConfigRequest) throws(SettingRefusal) -> ConfigReply {
        do { return try core.configWaiting(request) } catch {
            throw SettingRefusal("the config core did not answer: \(error)")
        }
    }

    /// Bindings and Ghostty lines typed into Settings and not applied would be
    /// overwritten by the editor's next Apply, or would overwrite this change.
    private func refuseUnappliedEditor(for rawKey: String) throws(SettingRefusal) {
        guard let pending = settingsWindowController?.unappliedEditorText else { return }
        let key = rawKey.lowercased()
        if pending.bindings, ["prefix", "bind", "copy-bind"].contains(key) {
            throw SettingRefusal("Settings → Keys has key bindings typed and not applied: apply or undo them first")
        }
        if pending.ghostty, key.hasPrefix("ghostty.") {
            throw SettingRefusal("Settings → Terminal has Ghostty lines typed and not applied: apply or undo them first")
        }
    }

    // MARK: - Project settings

    private func projectConfig(_ command: ConfigCommand, project query: String) throws(SettingRefusal) -> ConfigReport {
        guard let tvc = terminalViewController else { throw SettingRefusal("Zetty is still starting up") }
        guard let core = agentCore else { throw SettingRefusal("the config core did not start: see the log") }
        let project = try tvc.workspace.project(matching: query).get()
        let ref = ConfigReport.ProjectRef(id: WorkspaceModel.shortID(project), name: project.name)
        var state = ProjectConfigState(
            projectName: project.name,
            settings: projectSettings.settings(for: project.settingsKey) ?? ProjectSettings(),
            layout: layoutStatus(for: project),
            serverPanes: appConfig.serverEnabled && !project.isScratch ? project.newPanesOnServer : nil,
            serverProject: appConfig.serverEnabled && !project.isScratch
                ? project.serverOwned : nil,
            global: appConfig)
        state.serverSwitching = serverSwitchesRunning.contains(project.id)
        func pure(_ request: ConfigRequest) throws(SettingRefusal) -> ConfigReply {
            do { return try core.pure(request) } catch { throw SettingRefusal("the config core did not answer: \(error)") }
        }
        switch command.action {
        case .list, .get:
            let key = command.action == .get ? command.key : nil
            let all = command.action == .list && command.all
            switch try pure(.reportProject(state: state, project: ref, all: all, key: key,
                                           palette: ZTheme.projectPalette.map(\.id))) {
            case .report(let report): return report
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("the config core answered \(String(describing: other))")
            }
        case .set, .unset:
            if ProjectSettingsSheet.isOpen(for: project.id) {
                throw SettingRefusal("Project Settings for \(project.name) is open: save or close it first")
            }
            var context = configContext()
            if command.key?.lowercased() == "icon", command.action == .set, let symbol = command.value {
                context.iconExists = NSImage(systemSymbolName: symbol, accessibilityDescription: nil) != nil
            }
            let settings: ProjectSettings
            let action: ProjectAction?
            let message: String
            switch try pure(.planProjectEdit(command: command, state: state, context: context)) {
            case .projectPlanned(let s, let a, let m): settings = s; action = a; message = m
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("the config core answered \(String(describing: other))")
            }
            if settings != state.settings {
                if let error = saveProjectSettingsWaiting(settings, for: project) {
                    throw SettingRefusal("could not save \(project.name)'s settings: \(error)")
                }
                updateProjectSettings(settings, for: project, save: false)
            }
            if let action { try perform(action, on: project) }
            return ConfigReport(scope: "project", project: ref, settings: [], message: message)
        }
    }

    /// The sheet's own buttons and switches, without the sheet.
    private func perform(_ action: ProjectAction, on project: ProjectRuntime) throws(SettingRefusal) {
        switch action {
        case .captureLayout:
            if let error = writeRepoLayout(capturedLayout(of: project), for: project) {
                throw SettingRefusal("layout: \(error)")
            }
        case .clearLayout:
            if let error = writeRepoLayout(nil, for: project) { throw SettingRefusal("layout: \(error)") }
        case .serverPanes(let on):
            project.newPanesOnServer = on
            scheduleSave()
        case .serverProject(let on):
            setServerOwned(on, project, reportFailure: .windowSheet)
        }
    }
}
