import AppKit
import ZettyCore
import ZettyGhostty

/// `zetty config`: the editors in ZettyCore decide; this saves through the
/// same paths as the Settings window and the Project Settings sheet. It runs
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
        let current = configStore.load()
        switch command.action {
        case .list:
            return try AppConfigEditor.report(current, all: command.all, key: nil)
        case .get:
            return try AppConfigEditor.report(current, all: false, key: command.key)
        case .set, .unset:
            try refuseUnappliedEditor(for: command.key ?? "")
            let result = try AppConfigEditor.apply(command, to: current, context: settingContext())
            if result.ghosttyChanged, let issue = GhosttyConfigCheck.issue(for: result.config.ghostty) {
                throw SettingRefusal("\(command.key ?? "ghostty"): Ghostty refused it: \(issue)")
            }
            if result.config != current {
                do { try configStore.saveChecked(result.config) } catch {
                    throw SettingRefusal("could not save \(configStore.fileURL.path): \(error.localizedDescription)")
                }
                // What Settings' own save does (`onConfigSaved`), then show it
                // there, minimized or not: its editors keep typed text.
                reloadConfiguration(nil)
                configWatcher?.markSaved()
                settingsWindowController?.refresh()
                MainActor.assumeIsolated { moveShownViews(from: current) }   // the socket handler runs on main
            }
            return ConfigReport(scope: "app", settings: [], message: result.message)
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
            serverProject: appConfig.serverEnabled && !project.isScratch && !project.isHome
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
