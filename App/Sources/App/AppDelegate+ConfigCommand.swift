import AppKit
import ZettyCore
import ZettyGhostty
import ZettyServer

/// `zetty config`: app settings through the config core (planned, checked
/// here, committed); project settings through the editors in ZettyCore and
/// the Project Settings sheet's save. It runs
/// inside the socket's main-thread handler, so it never shows a dialog.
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
            case .report(let report): return try socketReport(report)
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("the config core answered \(String(describing: other))")
            }
        case .set, .unset:
            try refuseUnappliedEditor(for: command.key ?? "")
            let edit: ConfigMirror.ConfigCommand
            do { edit = try bridged(command) } catch { throw SettingRefusal("could not read the command: \(error)") }
            let before = AppConfig(fresh.config)
            let done = try Self.planAndCommit(edit, core: core, context: configContext(), current: fresh.config)
            if let snapshot = done.snapshot {
                // What a change on disk does, then show it in Settings,
                // minimized or not: its editors keep typed text.
                applyConfigSnapshot(snapshot)
                settingsWindowController?.refresh()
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

    /// The core's report as the socket's (the same JSON).
    private func socketReport(_ report: ConfigMirror.ConfigReport) throws(SettingRefusal) -> ConfigReport {
        do { return try bridged(report) } catch { throw SettingRefusal("could not read the core's report: \(error)") }
    }

    /// Bindings and Ghostty lines typed into Settings and not applied would be
    /// overwritten by the editor's next Apply, or would overwrite this change.
    private func refuseUnappliedEditor(for rawKey: String) throws(SettingRefusal) {
        guard let pending = settingsWindowController?.unappliedEditorText else { return }
        let key = rawKey.lowercased()
        if pending.bindings, ["prefix", "bind", "copy-bind"].contains(key) {
            throw SettingRefusal("Settings → Keys has key bindings typed and not applied: apply or undo them first")
        }
        if pending.ghostty, key.hasPrefix(AppConfigEditor.ghosttyPrefix) {
            throw SettingRefusal("Settings → Terminal has Ghostty lines typed and not applied: apply or undo them first")
        }
    }

    // MARK: - Project settings

    private func projectConfig(_ command: ConfigCommand, project query: String) throws(SettingRefusal) -> ConfigReport {
        guard let tvc = terminalViewController else { throw SettingRefusal("Zetty is still starting up") }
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
        switch command.action {
        case .list:
            return try ProjectConfigEditor.report(state, project: ref, all: command.all, key: nil,
                                                  palette: ZTheme.projectPalette.map(\.id))
        case .get:
            return try ProjectConfigEditor.report(state, project: ref, all: false, key: command.key,
                                                  palette: ZTheme.projectPalette.map(\.id))
        case .set, .unset:
            if ProjectSettingsSheet.isOpen(for: project.id) {
                throw SettingRefusal("Project Settings for \(project.name) is open: save or close it first")
            }
            let result = try ProjectConfigEditor.apply(command, to: state, context: settingContext())
            if result.settings != state.settings, let error = updateProjectSettings(result.settings, for: project) {
                throw SettingRefusal("could not save \(project.name)'s settings: \(error.localizedDescription)")
            }
            if let action = result.action { try perform(action, on: project, tvc) }
            return ConfigReport(scope: "project", project: ref, settings: [], message: result.message)
        }
    }

    /// The sheet's own buttons and switches, without the sheet.
    private func perform(_ action: ProjectAction, on project: ProjectRuntime,
                         _ tvc: TerminalViewController) throws(SettingRefusal) {
        switch action {
        case .captureLayout:
            var file = ProjectFileIO.load(projectRoot: project.rootPath) ?? ProjectFile()
            file.layoutTemplate = tvc.captureLayoutTemplate(for: project)
            do { try ProjectFileIO.save(file, projectRoot: project.rootPath) } catch {
                throw SettingRefusal("layout: could not write .zetty/project.json: \(error.localizedDescription)")
            }
        case .clearLayout:
            guard var file = ProjectFileIO.load(projectRoot: project.rootPath) else { return }
            file.layoutTemplate = nil
            do { try ProjectFileIO.save(file, projectRoot: project.rootPath) } catch {
                throw SettingRefusal("layout: could not write .zetty/project.json: \(error.localizedDescription)")
            }
        case .serverPanes(let on):
            project.newPanesOnServer = on
            scheduleSave()
        case .serverProject(let on):
            setServerOwned(on, project, reportFailure: .windowSheet)
        }
    }

    // MARK: - Context

    /// What only the app knows: the schemes Settings offers per axis, the
    /// project palette, the agent accounts, and which SF Symbols exist.
    private func settingContext() -> SettingContext {
        SettingContext(
            darkSchemeNames: ZColorScheme.darkSchemes.map(\.displayName),
            lightSchemeNames: ZColorScheme.lightSchemes.map(\.displayName),
            paletteIDs: ZTheme.projectPalette.map(\.id),
            accounts: agentAccounts.accounts.map { SettingContext.Account(id: $0.id, name: $0.name) },
            symbolExists: { NSImage(systemSymbolName: $0, accessibilityDescription: nil) != nil })
    }
}
