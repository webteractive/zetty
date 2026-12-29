import AppKit
import ZettyGhostty
import ZettyServer
import ServiceManagement
import UserNotifications

/// Window that gives the app's main-menu key equivalents (⌘D / ⇧⌘D / ⌘W)
/// priority over the focused view. The embedded GhosttyTerminal view otherwise
/// consumes those key equivalents (AppKit hands the view hierarchy first crack),
/// so menu shortcuts never fire. Checking the main menu before `super` (which
/// forwards to the view hierarchy) restores the expected app-shortcut behaviour.
final class ZettyWindow: NSWindow {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if NSApp.mainMenu?.performKeyEquivalent(with: event) == true { return true }
        return super.performKeyEquivalent(with: event)
    }
}

private final class StatusMenuDestination: NSObject {
    let projectID: UUID
    let tabIndex: Int?

    init(projectID: UUID, tabIndex: Int?) {
        self.projectID = projectID
        self.tabIndex = tabIndex
    }
}

// NOTE: no `@main` here. Tuist's default macOS Info.plist sets
// NSMainStoryboardFile = "Main", and `@main` on an NSApplicationDelegate routes
// through NSApplicationMain, which eagerly loads that (nonexistent) storyboard
// and crashes before the delegate runs. We bootstrap NSApplication manually in
// main.swift instead, which never consults the storyboard key.
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuDelegate {
    private let defaultContentSize = NSSize(width: 1280, height: 800)
    /// 320pt wide is roughly 30 terminal columns with the sidebar closed — a
    /// log-watching width. It is reachable only because the status bar folds
    /// its ambient stats into one chip and the tab strip clips; both keep
    /// themselves out of `fittingSize`, which is what AppKit would otherwise
    /// derive a much larger floor from.
    private let minimumContentSize = NSSize(width: 320, height: 320)
    private var window: NSWindow?
    /// Exists only while the retained main window is hidden.
    private var statusItem: NSStatusItem?

    /// Strong reference to the terminal view controller so it survives until
    /// `applicationWillTerminate` (the window — and thus its contentViewController —
    /// is released on last-window-close, BEFORE terminate; a weak ref would be nil
    /// at save time and the workspace would never persist).
    private(set) var terminalViewController: TerminalViewController?

    // MARK: - ssh:// URL handover
    //
    // Another app opens ssh://user@host; macOS delivers it here (Zetty is
    // registered for the scheme in Project.swift). URLs that arrive before the
    // workspace is restored on cold launch wait in `pendingSSHURLs`.
    private var pendingSSHURLs: [URL] = []
    private var workspaceReady = false

    private lazy var updateChecker = UpdateChecker(
        currentVersion: (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "")
    private let updateInstaller = UpdateInstaller()
    private var updateProgressAlert: NSAlert?
    private var updateTimer: Timer?

    /// User config (`~/.config/zetty/config`) and its store.
    let configStore = ConfigStore()
    /// The bundled server's LaunchAgent, kept in step with `zetty-server`.
    let serverService = ServerServiceRunner()
    /// Panes on Zetty's own server (`Surface.onServer`). Idle, with no
    /// server call, until a pane is on the server.
    /// The server's socket, for `zetty migrate` (`AppDelegate+ServerMigration`).
    var serverSocket: String { serverPanes.socket }

    /// A hibernated project `zetty migrate` switched: its panes wake on the
    /// server, as those of one put away after its switch do (`onProjectPutAway`).
    func forgetZmxPanes(of project: ProjectRuntime) {
        let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        existingPanes.forget(panes)
        startedOffServer.subtract(panes)
    }
    private lazy var serverPanes = ServerPaneHost(socket: ServerPanes.socketPath(
        serverDir: ServerServiceRunner.serverDir, uid: getuid()))
    /// The agent core for this app's zmx panes: opened at launch, closed at
    /// terminate. nil only when the library refused to open it.
    private(set) var agentCore: AgentCore?
    /// zettyd's agent statuses for server panes, while Server Panes is on.
    private var serverAgentFeed: ServerAgentFeed?
    /// What is on screen and used, told to zettyd on a connection of its own.
    private var serverUseReporter: ServerUseReporter?
    /// A handover to zettyd is out (`handOverHibernation`).
    private var handingOverHibernation = false
    /// Every pane in the workspace at launch, and the zmx migration's
    /// replacements of them: each keeps the path it had (its zmx session or a
    /// plain shell); only panes made since may start on the server
    /// (`ServerPanes.backend`).
    private var existingPanes = ServerPanes.ExistingPanes([])
    /// Panes opened off the server in this run: a switched project's marks
    /// keep them zmx once Server Panes is on (`ServerPanes.inZmx`).
    private var startedOffServer = Set<UUID>()
    /// This app attached to its server, for `zetty-rs`'s window verbs.
    private let serverAppLink = ServerAppLinkRunner()
    /// Sends switched projects' layouts to the server (`Project.serverOwned`).
    private lazy var serverProjects = ServerProjectSync(directory: appSupportDirectory)
    /// Projects whose server-project switch has started and not finished
    /// (main only): `zetty config` reports them as switching.
    private(set) var serverSwitchesRunning: Set<UUID> = []
    /// Set from the config core's snapshot (`applyConfigSnapshot`), or
    /// ahead of a save the app makes itself (`persistConfig`).
    var appConfig = AppConfig()
    /// The config core's last snapshot: the config plus what is derived
    /// from it (the panes' Ghostty lines). Nil while the core is not open.
    var configSnapshot: ConfigSnapshot?
    /// Keeps the rolling recovery checkpoint current (power-loss recovery).
    private var checkpointWriter: RecoveryCheckpointWriter?

    /// KVO token for `NSApp.effectiveAppearance`, active only in `system` mode.
    private var appearanceObservation: NSKeyValueObservation?

    /// Routes SIGTERM (killall, logout) through the normal terminate path so
    /// the workspace save + socket cleanup run instead of dying mid-debounce.
    private var sigtermSource: DispatchSourceSignal?

    /// Watches the config file for external edits (auto-reload).

    /// Installs/removes agent hooks in each harness's config.
    private let hookInstaller = HookInstaller()
    private var modInstaller = ModInstaller()

    /// `~/Library/Application Support/zetty/` (created on first use) — shared
    /// by the workspace and project-settings stores.
    private lazy var appSupportDirectory: URL = {
        let dir = ZettyPaths.applicationSupportDirectory(home: NSHomeDirectory())
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }()

    /// The persistent workspace store backed by `~/Library/Application Support/zetty/`.
    private lazy var workspaceStore = WorkspaceStore(directory: appSupportDirectory)

    /// Private per-project settings (identity + overrides), keyed by rootPath.
    private lazy var projectSettingsStore = ProjectSettingsStore(directory: appSupportDirectory)

    /// The saved tile-view library. Global rather than per-project — a tile
    /// view spans projects by definition.
    private lazy var tileProfileStore = TileProfileStore(directory: appSupportDirectory)

    /// Global default layout template (hand-editable; a project's repo file
    /// wins when it carries its own).
    private(set) lazy var layoutTemplateStore = LayoutTemplateStore(directory: appSupportDirectory)

    /// Repo startup commands the user agreed to run, per project.
    private lazy var startupCommandTrustStore = StartupCommandTrustStore(directory: appSupportDirectory)

    /// Named agent logins (Claude accounts), each with its own config directory.
    private lazy var agentAccountStore = AgentAccountStore(directory: appSupportDirectory)

    /// In-memory project settings; loaded at launch, saved on every edit.
    private(set) var projectSettings = ProjectSettingsFile()

    /// In-memory agent accounts; loaded at launch, saved on every edit.
    private(set) var agentAccounts = AgentAccountsFile()
    /// Serializes launch-time read-modify-writes of Claude's `settings.json`
    /// (mod sync, hook repair), which would otherwise race on the same file.
    private let claudeSettingsQueue = DispatchQueue(label: "co.webteractive.zetty.claude-settings", qos: .utility)

    func applicationDidFinishLaunching(_: Notification) {
        // TerminalController internally calls ghostty_init(0, nil) exactly once
        // via its own initializeRuntimeIfNeeded() guard, so we do not call
        // Ghostty.initializeRuntime() here to avoid a double-init. The guard
        // is run early, before Tailscale starts, by TerminalRuntime.start().

        // Mark Zetty-hosted shells so agent hooks only report sessions running
        // inside Zetty (must be set before any pane spawns its shell). Also
        // refresh the installed hook script so the guard reaches existing hooks.
        setenv("ZETTY", "1", 1)
        hookInstaller.refreshInstalledScriptIfPresent()

        // Graceful SIGTERM: save the workspace and tear down via the normal
        // terminate path (no confirmation — the signal IS the intent). Without
        // this, killall drops any structural change still in the 0.4s autosave
        // debounce window. A no-op handler (NOT SIG_IGN) keeps default delivery
        // from killing us before the source fires — SIG_IGN would survive exec
        // and make every pane's shell tree immune to SIGTERM.
        signal(SIGTERM) { _ in }
        let sigterm = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        sigterm.setEventHandler { NSApp.terminate(nil) }
        sigterm.resume()
        sigtermSource = sigterm
        // Before anything lists, attaches or reads a session: maps every live
        // session to the zmx its daemon runs, and installs the bundled one
        // for new panes (session-preservation.md, "The bundled zmx"). Before
        // the core too: its host finds the zmx when it opens.
        ZmxBinaries.prepare()
        // The core reads the config: open it first. Its events reach the
        // view controller once there is one (`coreTarget.tvc` below).
        let coreTarget = CoreTarget(app: self)
        agentCore = openAgentCore(for: coreTarget)
        // Load config and resolve the active scheme BEFORE the view controller
        // is created (it reads ZTheme.current in viewDidLoad).
        appConfig = loadConfigAtLaunch()
        // Before any pane spawns, like ZETTY above: its first call is the only
        // process-environment change it makes (ModInstaller.applyEnvironment).
        modInstaller.applyEnvironment(enabled: appConfig.claudeMod, tools: appConfig.claudeTools)
        ZTheme.scheme = resolvedScheme()
        applyChromeFontFromConfig()             // chrome font before any view reads monoFont
        NSApp.appearance = appearanceOverride
        ZTheme.registerBundledFonts()           // JetBrains Mono default ships with the app

        let tvc = TerminalViewController()
        // Before the restore: the replayed hook events go to its board.
        coreTarget.tvc = tvc
        tvc.agentCore = agentCore
        tvc.sidebarPosition = appConfig.sidebarPosition
        tvc.showsHibernatingInSidebar = appConfig.showHibernatingInSidebar
        tvc.onSetHibernatingInSidebar = { [weak self] show in self?.setHibernatingInSidebar(show) }
        // BEFORE the restore: `restoreWorkspace` loads the tile library, and a
        // nil store there silently seeds All Running in memory only — so the
        // library never reaches disk and every launch mints a new one.
        tvc.tileProfileStore = tileProfileStore
        let restoredFromDisk = restoreWorkspace(into: tvc)
        terminalViewController = tvc
        // Restart recovery: the manifest exists only after a power-off quit and
        // is deleted by this read. Only a restored layout can own its surfaces;
        // after a fallback every entry would be dropped anyway.
        // Accounts first: a resume pins the login its agent was running under.
        agentAccounts = agentAccountStore.load()
        repairClaudeHooks()
        syncModIntoClaudeSettings()
        let launchResumes = applyLaunchRecovery(to: tvc, restoredFromDisk: restoredFromDisk)
        projectSettings = projectSettingsStore.load()
        // Drop stamps naming an account that no longer exists, so workspace.json
        // stays honest about which login each pane actually got.
        if tvc.workspace.healAccountIDs(known: Set(agentAccounts.accounts.map(\.id))) {
            scheduleSave()
        }
        // Idempotent: repairs shims after an app move, and clears any left by
        // an account removed while this build wasn't running.
        AccountShimInstaller.sync(accounts: agentAccounts.accounts)
        syncSSHShim()
        // A pane with no preserved session had its process killed when the app
        // quit, so a `zetty run` override that survived in workspace.json is
        // stale. A pane WITH a session may still be running its agent, so it is
        // left alone and the foreground probe decides.
        let preservedOwners = Set(tvc.workspace.sessionOwnerSurfaceIDs)
        for project in tvc.workspace.projects {
            for tree in project.tabList.trees {
                for surface in tree.layout.surfaces
                where surface.runningAccountID != nil && !preservedOwners.contains(surface.id) {
                    _ = project.tabList.updateSurface(surface.id) { $0.runningAccountID = nil }
                }
            }
        }
        applyProjectNameOverrides(to: tvc)
        applyThemeForActiveProject()   // initial active project's theme override
        // Autosave on every structural change (debounced), so the on-disk
        // workspace always reflects the current layout — not just on clean quit.
        tvc.onMoveToMac = { [weak self] project, machine in self?.moveFromUI(project, to: machine) }
        tvc.onResumeMove = { [weak self] project in self?.resumeFromUI(project) }
        tvc.onWorkspaceDidChange = { [weak self] in
            self?.scheduleSave()
            self?.checkpointWriter?.setNeedsRecordsPass()
        }
        tvc.onAgentSessionReported = { [weak self] in self?.checkpointWriter?.setNeedsRecordsPass() }
        checkpointWriter = makeCheckpointWriter(for: tvc)
        // After a recovery, wait out the staggered resumes too, so the first
        // pass doesn't record panes whose agents haven't come back yet.
        // The applied manifest (or, on an ordinary launch, the last run's
        // checkpoint) goes back on disk under this boot then too.
        if appConfig.restartRecovery {
            checkpointWriter?.start(initialDelay: Double(launchResumes) * 2, inherited: inheritedCheckpoint)
        }
        inheritedCheckpoint = nil
        tvc.onSelectScheme = { [weak self] scheme in self?.applyScheme(scheme) }
        tvc.onCycleScheme = { [weak self] in self?.cycleColorScheme(nil) }
        tvc.onSetAppearance = { [weak self] mode in self?.setAppearanceMode(mode) }
        tvc.onCycleAppearance = { [weak self] in self?.cycleAppearanceMode() }
        tvc.appearanceModeName = { [weak self] in (self?.appConfig.appearance ?? .system).rawValue.capitalized }
        // Forward the user's ghostty config (file + passthrough) to the terminal.
        tvc.ghosttyConfiguration = makeTerminalConfiguration()
        tvc.onReloadConfig = { [weak self] in self?.reloadConfiguration(nil) }
        tvc.onShowTaskManager = { [weak self] in self?.showTaskManager() }
        tvc.onShowTileManager = { [weak self] in self?.showTileManager() }
        tvc.onToggleTileManagerMode = { [weak self] in self?.toggleTileManagerMode() }
        tvc.onToggleSessionsMode = { [weak self] in self?.toggleSessionsMode() }
        tvc.onOpenSettings = { [weak self] in self?.openSettings(nil) }
        tvc.onOpenSettingsTab = { [weak self] tab in self?.openSettings(tab: tab) }
        tvc.onCheckForUpdates = { [weak self] in self?.checkForUpdates(nil) }
        tvc.onQuitApp = { [weak self] in self?.quitApplication(nil) }
        tvc.onShutdownApp = { [weak self] in self?.shutDownApplication(nil) }
        // A rejected terminal config used to be silent — and since rejection
        // drops the session-preservation `command`, it stranded preserved
        // sessions on every relaunch. Surface it once per run instead.
        tvc.onGhosttyConfigurationRejected = { [weak self] issue in
            self?.presentGhosttyConfigRejectedAlertOnce(issue: issue)
        }
        // Session preservation must be threaded before the view loads (the
        // launch command is consulted when each pane spawns).
        if appConfig.serverEnabled { adoptRebuiltServerPanes(tvc) }
        // A switched project hibernated at launch is already put away: its
        // panes wake on the server (`onProjectPutAway` below).
        existingPanes = ServerPanes.ExistingPanes(Set(tvc.workspace.projects.filter {
            !($0.serverOwned && $0.isHibernated)
        }.flatMap {
            $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        }))
        tvc.onPaneReplaced = { [weak self] old, new in self?.existingPanes.replaced(old, by: new) }
        // A switched project's panes wake on the server: forgotten as it is
        // put away, not at the next save (a wake can come first).
        tvc.onProjectPutAway = { [weak self] project, panes in
            guard project.serverOwned else { return }
            self?.existingPanes.forget(panes)
            self?.startedOffServer.subtract(panes)
        }
        applySessionPreservation(to: tvc)
        // Reap only against a successfully restored layout — after a fallback
        // every preserved session would look like an orphan and be killed.
        if restoredFromDisk {
            reapOrphanSessions(tvc)
            reapServerOrphans(tvc)
        }
        startControlSocket()
        // Before the Tailscale node: its Go runtime forks, and a fork while
        // ghostty_init is inside setlocale deadlocks the app (TerminalRuntime).
        // Every environment change above is already made.
        TerminalRuntime.start()
        ZettyLog.lifecycle.log("ghostty: runtime started")
        applyRemoteConfig()
        // zetty-server: off and never installed, this runs nothing.
        serverService.onStatus = { [weak self] line in self?.settingsWindowController?.showServerStatus(line) }
        applyServerService()
        syncServerPeers()
        serverPanes.serverEnabled = appConfig.serverEnabled
        applyServerAgentFeed()
        CLILink.serverOn = appConfig.serverEnabled
        CLILink.follow()
        refreshCLIStatus()

        // Agent needs-attention notifications (two levels, config-gated).
        UNUserNotificationCenter.current().delegate = self
        tvc.onAgentNeedsAttention = { [weak self] surface, kind, project, message in
            self?.agentNeedsAttention(surface: surface, kind: kind, project: project, message: message)
        }
        tvc.onAgentTurnFinished = { [weak self] surface, kind, project, message in
            self?.agentTurnFinished(surface: surface, kind: kind, project: project, message: message)
        }
        tvc.badgeEligible = { [weak self] project in
            self?.resolvedSettings(for: project).notifyBadge ?? true
        }
        tvc.projectIdentity = { [weak self] project in
            guard let self else { return (nil, nil) }
            let resolved = self.resolvedSettings(for: project)
            return (ZTheme.projectColor(id: resolved.colorID), resolved.icon)
        }
        tvc.agentsProvider = { [weak self] project in
            guard let self else { return .disabled }
            let settings = self.projectSettings.settings(for: project.settingsKey)
            return SpawnableAgent.spawnConfig(
                agents: settings?.agents,
                promptOnNewPane: settings?.promptAgentOnNewPane != false)
        }
        tvc.onRenameProject = { [weak self] project in self?.promptRenameProject(project) }
        tvc.onOpenProjectSettings = { [weak self] project in self?.presentProjectSettings(project) }
        tvc.accountsProvider = { [weak self] in self?.agentAccounts.accounts ?? [] }
        tvc.accountLimitsStore = AccountLimitsStore(directory: appSupportDirectory)
        tvc.attentionInboxStore = AttentionInboxStore(directory: appSupportDirectory)
        tvc.onAgentTurnFailed = { [weak self] surface, project, failure in
            self?.agentTurnFailed(surface: surface, project: project, failure: failure)
        }
        tvc.onOpenAccountSettings = { [weak self] in self?.openSettings(tab: .accounts) }
        // Routed through resolvedSettings so a clone inherits its source's
        // account along with the rest of its settings.
        tvc.projectAccountProvider = { [weak self] project in
            guard let self, !project.isScratch else { return nil }
            return self.resolvedSettings(for: project).accountID
        }
        tvc.onOpenAgentSettings = { [weak self] project in self?.presentProjectSettings(project, initialTab: "agents") }
        tvc.onUpdatePillClicked = { [weak self] in self?.versionPillClicked() }
        tvc.onCLIReinstallClicked = { [weak self] in
            CLILink.install()
            self?.refreshCLIStatus()
        }
        tvc.autoHibernateAfter = { [weak self] in self?.appConfig.hibernateAfter ?? 0 }
        tvc.autoHibernateDisabled = { [weak self] project in
            self?.projectSettings.settings(for: project.settingsKey)?.autoHibernate == false
        }
        tvc.handoffsEnabled = { [weak self] project in
            guard let self, self.appConfig.hibernateHandoffs else { return false }
            return self.resolvedSettings(for: project).preserveSessions
        }
        tvc.broadcastScopeProvider = { [weak self] project in
            BroadcastScope(code: self?.projectSettings.settings(for: project.settingsKey)?.broadcastScope)
        }
        tvc.onSetBroadcastScope = { [weak self] project, scope in
            self?.setBroadcastScope(scope, for: project)
        }
        tvc.onActiveProjectChanged = { [weak self] in
            self?.applyThemeForActiveProject()
            self?.terminalViewController?.reportServerUse(throttled: false)
        }
        tvc.viewerSettingsProvider = { [weak self] in
            let config = self?.appConfig ?? AppConfig()
            return (config.viewerHighlightCommand, config.viewerMaxBytes)
        }
        tvc.fileTreeSettingsProvider = { [weak self] in
            self?.appConfig.fileTree ?? FileTreeSettings()
        }
        tvc.editorProvider = { [weak self] in self?.appConfig.editor }
        tvc.zmxAutoMigrate = { [weak self] in self?.appConfig.zmxAutoMigrate ?? true }
        tvc.layoutTemplateProvider = { [weak self] project in
            if let template = ProjectFileIO.load(projectRoot: project.rootPath)?.layoutTemplate {
                return ResolvedLayoutTemplate(template: template, source: .repoFile)
            }
            return self?.layoutTemplateStore.load().map {
                ResolvedLayoutTemplate(template: $0, source: .globalDefault)
            }
        }
        tvc.templateCommandApproval = { [weak self] project, resolved, decide in
            guard let self else { return decide(false) }
            self.approveTemplateCommands(resolved, for: project, decide: decide)
        }
        tvc.surfaceEnvironmentProvider = { [weak self, weak tvc] surface in
            // The mod's variables are per pane, never process-wide: see
            // ModInstaller.applyEnvironment.
            var env: [String: String] = self?.modInstaller.paneEnvironment ?? [:]
            // `zetty-rs config` in a pane edits this app's config file, the
            // one the core reads (a test copy's, not the account's).
            if let path = self?.configStore.fileURL.path { env["ZETTY_CONFIG_FILE"] = path }
            if let self, let tvc {
                var projectAccountID: String?
                if let project = tvc.workspace.project(containing: surface.id) {
                    // A scratch terminal is rooted at home, so without this guard
                    // it would silently adopt the settings — and the account — of
                    // whatever project sits at that path. `sessionCommandProvider`
                    // already draws the same line.
                    if !project.isScratch {
                        let resolved = self.resolvedSettings(for: project)
                        env.merge(resolved.env) { _, project in project }
                        // Inherited by clones along with the rest of the source's
                        // settings, which is what we want: a clone of a work
                        // project is still work.
                        projectAccountID = resolved.accountID
                    }
                }
                // Merged LAST so the account wins any collision. A
                // `CLAUDE_CONFIG_DIR` left behind in Project Settings →
                // Environment must not quietly point the pane at a different
                // login than the one the chip names.
                let resolution = AgentAccountResolver.resolve(
                    paneAccountID: surface.accountID,
                    projectAccountID: projectAccountID,
                    accounts: self.agentAccounts.accounts,
                    home: NSHomeDirectory())
                env.merge(resolution.env) { _, account in account }
            }
            // The bundled zsh integration writes $PWD here on every cd so the
            // status bar can show the focused pane's live working directory.
            // A project's own plugin folders replace the mod's value in this
            // pane, so Zetty's mod has to be put back beside them.
            if let own = env[ModInstall.pluginDirsVariable], self?.appConfig.claudeMod == true {
                env[ModInstall.pluginDirsVariable] = ModInstall.pluginDirs(
                    existing: own,
                    modPath: ModInstall.installedPath(home: NSHomeDirectory()),
                    enabled: true)
            }
            env["ZETTY_CWD_FILE"] = PaneCwdStore.path(for: surface.id)
            // The hook helper reports this back so an event routes to exactly
            // this pane rather than to every pane sharing its cwd.
            env["ZETTY_SURFACE"] = surface.id.uuidString
            return env
        }
        tvc.onAttentionCountChanged = { [weak self] count in
            guard let self else { return }
            NSApp.dockTile.badgeLabel = (self.appConfig.notifyBadge && count > 0) ? "\(count)" : nil
        }
        // Reading an attention item in-app also sweeps its Notification
        // Center banners, so visited alerts don't linger there.
        tvc.onAttentionRead = { surfaceID in
            let shortID = SessionPersistence.shortID(for: surfaceID)
            let center = UNUserNotificationCenter.current()
            center.getDeliveredNotifications { delivered in
                let ids = delivered
                    .filter { ($0.request.content.userInfo["pane"] as? String) == shortID }
                    .map(\.request.identifier)
                if !ids.isEmpty { center.removeDeliveredNotifications(withIdentifiers: ids) }
            }
        }
        tvc.onAttentionReadAll = {
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        }

        let window = ZettyWindow(
            contentRect: NSRect(origin: .zero, size: defaultContentSize),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Zetty"
        window.isOpaque = true
        window.appearance = appearanceOverride
        window.backgroundColor = ZTheme.current.bg1Color
        window.titlebarAppearsTransparent = true
        window.contentMinSize = minimumContentSize
        window.contentViewController = tvc
        window.delegate = self   // red x hands the retained window to the status item
        // We hold a strong reference in self.window; the AppKit default (true)
        // would over-release the window if it ever closes while the app lives.
        window.isReleasedWhenClosed = false
        // Persist and restore the window frame across launches. On first launch
        // (no saved frame) fall back to centering the default size.
        window.setFrameAutosaveName("ZettyMainWindow")
        let restored = window.setFrameUsingName("ZettyMainWindow")
        if !restored { window.center() }
        window.makeKeyAndOrderFront(nil)
        repairRestoredWindowSizeIfNeeded(window)
        NSApp.activate(ignoringOtherApps: true)
        self.window = window
        // After the restore has settled, so the sheet doesn't land mid-layout.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
            self?.offerLoginItemAfterRecovery()
        }
        // Window visibility narrates itself. A window that exists, is on a sane
        // frame and still never reaches the screen is the same picture for an
        // app that is hidden, a window ordered out by something later, and a
        // window assigned to another Space — and none of it reproduces from a
        // screenshot. Sampled at creation and again once AppKit has settled.
        logWindowState(window, "create", restored: restored)
        // Fill the Open picker's roster and icons now, off the click. Lazily,
        // the first Open of every session pays ~330ms of lookups plus a 60ms
        // rasterisation of 32-representation app icons, under the pointer.
        EditorCatalog.prime()
        for delay in [0.0, 0.5, 2.0] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self, weak window] in
                guard let window else { return }
                self?.logWindowState(window, "t+\(delay)", restored: restored)
            }
        }

        // tmux-style prefix-key layer (Ctrl+B by default; prefix/bind/copy-bind
        // config lines remap it). Installed after the window exists so the
        // interceptor's window guard has something to compare against.
        tvc.installKeyBindings(appConfig.keybindings)

        startObservingSystemAppearance()
        buildMenuBar()

        // A change to the config file on disk arrives from the core
        // (`configChanged`, openAgentCore's onConfigEvent).

        startUpdateChecks()
        refreshCLIStatus()
        // Wake lines a quit lost. After the accounts, settings and recovery
        // manifest above: it reads all three.
        tvc.restoreHandoffState()
        tvc.startHibernationTimer()
        // Panes still on an older zmx move onto the bundled one once at rest.
        // Its first pass waits for recovery and the first rebuilds to settle.
        tvc.startZmxMigration()

        // The workspace is fully restored and the window is up — any ssh:// URL
        // that cold-launched us (queued in application(_:open:)) can now open.
        workspaceReady = true
        drainPendingSSHURLs()

        // One baseline reading of the chrome's width floors, once layout has
        // settled. Free when nobody reads it, and it is the first thing worth
        // seeing when someone reports that the window will not shrink.
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
            self?.terminalViewController?.logChromeFloors("launch")
            self?.terminalViewController?.probeWindowFloor()
        }
    }

    /// Reflects the CLI symlink's staleness in the status bar (pill when it
    /// points at an old build or is missing).
    private func refreshCLIStatus() {
        // Always called on main (launch, config reload, the CLI pill's
        // reinstall); the delegate itself is nonisolated.
        let status = MainActor.assumeIsolated { CLILink.status() }
        terminalViewController?.showCLIStatus(status)
    }

    func applicationDidBecomeActive(_: Notification) {
        // Re-check on focus so moving/replacing the app (which staleifies the
        // symlink) is reflected without a relaunch.
        refreshCLIStatus()
    }

    // MARK: - ssh:// URL handover

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls where url.scheme?.lowercased() == "ssh" {
            if workspaceReady {
                handleSSHURL(url)
            } else {
                pendingSSHURLs.append(url)
            }
        }
    }

    /// Validates one ssh:// URL and, if safe, opens it in a Home tab and brings
    /// Zetty to the front. Invalid/unsafe URLs are ignored (with a beep).
    private func handleSSHURL(_ url: URL) {
        guard let command = SSHURLHandler.command(for: url) else {
            NSSound.beep()
            return
        }
        terminalViewController?.openSSHSession(command: command)
        showMainWindow()
    }

    /// Drains ssh:// URLs that arrived before the workspace was ready.
    private func drainPendingSSHURLs() {
        let urls = pendingSSHURLs
        pendingSSHURLs.removeAll()
        urls.forEach(handleSSHURL)
    }

    // MARK: - Update checks

    /// Auto-check on launch + a periodic timer, gated by config + a 6h throttle.
    private func startUpdateChecks() {
        guard appConfig.checkUpdates else { return }
        runUpdateCheckIfDue()
        updateTimer = Timer.scheduledTimer(withTimeInterval: 6 * 3600, repeats: true) { [weak self] _ in
            self?.runUpdateCheckIfDue()
        }
    }

    private func runUpdateCheckIfDue() {
        guard appConfig.checkUpdates else { return }
        let key = "Zetty.lastUpdateCheck"
        let last = UserDefaults.standard.double(forKey: key)
        let now = Date().timeIntervalSince1970
        guard now - last >= 6 * 3600 else { return }
        UserDefaults.standard.set(now, forKey: key)
        updateChecker.check { [weak self] result in
            if case .success(let update) = result { self?.terminalViewController?.showUpdate(update) }
        }
    }

    /// Version-pill click: check now, reflect the result in the pill, then
    /// offer to install a newer version (or report up-to-date).
    private func versionPillClicked() {
        checkThenOfferUpdate()
    }

    /// Manual "Check for Updates…" — always runs, reports the outcome.
    @objc private func checkForUpdates(_ sender: Any?) {
        checkThenOfferUpdate()
    }

    private func checkThenOfferUpdate() {
        updateChecker.check { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let update):
                self.terminalViewController?.showUpdate(update)
                if let update { self.presentUpdate(update) }
                else { self.showUpdateInfo("You're up to date.") }
            case .failure:
                self.showUpdateInfo("Couldn't check for updates.")
            }
        }
    }

    /// Confirm dialog for a newer version, then download+install in place.
    /// Falls back to the release page when the release isn't installable.
    private func presentUpdate(_ update: AvailableUpdate) {
        let alert = NSAlert()
        alert.messageText = "Update to \(update.version)?"
        if update.isInstallable {
            alert.informativeText = "Zetty will download the update and restart."
            alert.addButton(withTitle: "Install & Restart")
            alert.addButton(withTitle: "View Release Notes")
            alert.addButton(withTitle: "Later")
        } else {
            alert.informativeText = "A newer version is available on the releases page."
            alert.addButton(withTitle: "View Release Notes")
            alert.addButton(withTitle: "Later")
        }
        let respond: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self else { return }
            if update.isInstallable {
                switch response {
                case .alertFirstButtonReturn: self.startInstall(update)
                case .alertSecondButtonReturn: NSWorkspace.shared.open(update.releasePage)
                default: break
                }
            } else if response == .alertFirstButtonReturn {
                NSWorkspace.shared.open(update.releasePage)
            }
        }
        if let window = terminalViewController?.view.window {
            alert.beginSheetModal(for: window, completionHandler: respond)
        } else {
            respond(alert.runModal())
        }
    }

    /// Runs the installer behind a modeless progress sheet. On success the
    /// installer terminates the app into the swap helper; on failure the
    /// current app is untouched and we surface the reason.
    private func startInstall(_ update: AvailableUpdate) {
        let progress = NSAlert()
        progress.messageText = "Updating to \(update.version)…"
        progress.informativeText = "Downloading…"
        let bar = NSProgressIndicator(frame: NSRect(x: 0, y: 0, width: 260, height: 16))
        bar.isIndeterminate = false
        bar.minValue = 0; bar.maxValue = 1
        progress.accessoryView = bar
        updateProgressAlert = progress

        let onProgress: (UpdateInstallProgress) -> Void = { [weak progress, weak bar] p in
            switch p {
            case .downloading(let f): bar?.doubleValue = f; progress?.informativeText = "Downloading…"
            case .verifying: bar?.isIndeterminate = true; bar?.startAnimation(nil); progress?.informativeText = "Verifying…"
            case .preparing: progress?.informativeText = "Preparing…"
            case .relaunching: progress?.informativeText = "Restarting…"
            }
        }
        let onDone: (Result<Void, UpdateInstallError>) -> Void = { [weak self] result in
            guard let self else { return }
            if let window = self.terminalViewController?.view.window,
               let sheet = self.updateProgressAlert?.window {
                window.endSheet(sheet)
            }
            self.updateProgressAlert = nil
            if case .failure(let error) = result {
                self.showUpdateInfo(String(describing: error))
            }
            // .success terminates the app from the installer.
        }

        if let window = terminalViewController?.view.window {
            progress.beginSheetModal(for: window) { _ in }
        }
        updateInstaller.install(update, progress: onProgress, completion: onDone)
    }

    private func showUpdateInfo(_ text: String) {
        let alert = NSAlert()
        alert.messageText = text
        alert.addButton(withTitle: "OK")
        if let window = terminalViewController?.view.window {
            alert.beginSheetModal(for: window, completionHandler: nil)
        } else {
            alert.runModal()
        }
    }


    // MARK: - Appearance

    /// Whether the OS is currently in dark mode — pin-free: while
    /// `NSApp.appearance` is pinned (explicit global mode, or a per-project
    /// appearance override), `effectiveAppearance` follows the pin and would
    /// lie about the OS, so read the system default instead.
    private var osIsDark: Bool {
        if NSApp.appearance == nil {
            return NSApp.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        }
        return UserDefaults.standard.string(forKey: "AppleInterfaceStyle") == "Dark"
    }

    /// The concrete scheme for the current config + OS appearance.
    private func resolvedScheme() -> ZColorScheme {
        switch appConfig.appearance {
        case .dark:
            return ZColorScheme.named(appConfig.themeDark) ?? .midnight
        case .light:
            return ZColorScheme.named(appConfig.themeLight) ?? .paper
        case .system:
            let name = osIsDark ? appConfig.themeDark : appConfig.themeLight
            return ZColorScheme.named(name) ?? (osIsDark ? .midnight : .paper)
        }
    }

    /// The app/window appearance to pin. `nil` in system mode so
    /// `NSApp.effectiveAppearance` keeps tracking the OS (and our KVO keeps firing);
    /// the resolved scheme's appearance in the explicit dark/light modes.
    private var appearanceOverride: NSAppearance? {
        appConfig.appearance == .system ? nil : ZTheme.current.appearance
    }

    /// OS appearance-change observer (distributed notification). Fires on
    /// the system toggle even while `NSApp.appearance` is pinned — the KVO
    /// on `effectiveAppearance` goes silent under a pin, and a per-project
    /// appearance override can make the EFFECTIVE mode system while the
    /// global is pinned. The decision point no-ops when the flip doesn't
    /// matter.
    private var interfaceThemeObserver: NSObjectProtocol?

    private func startObservingSystemAppearance() {
        appearanceObservation = nil
        appearanceObservation = NSApp.observe(\.effectiveAppearance) { [weak self] _, _ in
            DispatchQueue.main.async { self?.systemAppearanceDidChange() }
        }
        guard interfaceThemeObserver == nil else { return }
        interfaceThemeObserver = DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name("AppleInterfaceThemeChangedNotification"),
            object: nil, queue: .main
        ) { [weak self] _ in
            self?.systemAppearanceDidChange()
        }
    }

    private func systemAppearanceDidChange() {
        applyThemeForActiveProject()
    }

    /// Applies `scheme` to chrome + terminals WITHOUT persisting — the
    /// visual half of `applyScheme`, also used for per-project overrides
    /// (which must never write into the global config).
    private func applySchemeTransient(_ scheme: ZColorScheme) {
        guard scheme != ZTheme.scheme else { return }
        ZTheme.scheme = scheme
        window?.backgroundColor = ZTheme.current.bg1Color
        terminalViewController?.applyTheme()
    }

    /// The single visual theme decision point, modeled exactly on the global
    /// resolution (appearance axis → scheme per axis) with the active
    /// project's overrides folded in per field: effective appearance =
    /// project override ?? global; effective scheme = the project's
    /// theme-dark/-light override for that axis ?? the global one. Unknown
    /// scheme names fall back to the global choice. Called on project
    /// activation, OS appearance flips, config reloads, and settings edits.
    func applyThemeForActiveProject() {
        var appearance = appConfig.appearance
        var themeDark = appConfig.themeDark
        var themeLight = appConfig.themeLight
        if let tvc = terminalViewController {
            let resolved = resolvedSettings(for: tvc.workspace.activeProject)
            if let mode = resolved.appearanceOverride.flatMap(AppearanceMode.init(rawValue:)) {
                appearance = mode
            }
            if let dark = resolved.themeDarkOverride, ZColorScheme.named(dark) != nil {
                themeDark = dark
            }
            if let light = resolved.themeLightOverride, ZColorScheme.named(light) != nil {
                themeLight = light
            }
        }

        let isDark: Bool
        switch appearance {
        case .dark: isDark = true
        case .light: isDark = false
        case .system: isDark = osIsDark
        }
        let scheme = ZColorScheme.named(isDark ? themeDark : themeLight)
            ?? (isDark ? .midnight : .paper)
        applySchemeTransient(scheme)
        // Pin (or release) the app/window appearance for the EFFECTIVE axis,
        // like the global appearanceOverride does — a project pinned dark
        // under a light system needs dark chrome for menus/sheets too.
        // Set only on a change: assigning even the same value invalidates
        // `effectiveAppearance`, whose KVO calls back here, and in system mode
        // that looped (~400k invalidations a minute, the log quarantined).
        let pin: NSAppearance? = appearance == .system ? nil : ZTheme.current.appearance
        if NSApp.appearance?.name != pin?.name { NSApp.appearance = pin }
        if let window, window.appearance?.name != pin?.name { window.appearance = pin }
    }

    /// Cycles to the next scheme WITHIN the current dark/light axis (⇧⌘T), so it
    /// never crosses the light↔dark boundary. Applies + persists.
    @objc func cycleColorScheme(_ sender: Any?) {
        let scoped = ZTheme.current.isDark ? ZColorScheme.darkSchemes : ZColorScheme.lightSchemes
        guard !scoped.isEmpty else { return }
        let index = scoped.firstIndex(of: ZTheme.scheme) ?? -1
        applyScheme(scoped[(index + 1) % scoped.count])
    }

    /// Applies `scheme` live (chrome + terminals) and persists it to the config
    /// as the dark or light choice (matching the scheme's own darkness).
    ///
    /// Does NOT touch the appearance axis: schemes only change within the current
    /// axis, so the existing app appearance already matches.
    func applyScheme(_ scheme: ZColorScheme) {
        if scheme.isDark {
            appConfig.themeDark = scheme.displayName
        } else {
            appConfig.themeLight = scheme.displayName
        }
        persistConfig(scheme.isDark ? [("theme-dark", scheme.displayName)] : [("theme-light", scheme.displayName)])
        // Visuals route through the per-project decision point: while the
        // active project has a theme override it keeps winning (the new
        // global shows on projects without one); otherwise the newly
        // persisted global applies immediately.
        applyThemeForActiveProject()
    }

    /// Persists `scheme` as the dark or light choice, applying it live only
    /// when it belongs to the currently visible axis — picking the other
    /// axis's theme (e.g. the light theme while in dark mode) shouldn't flip
    /// the window; it takes effect next time that axis is active.
    func selectTheme(_ scheme: ZColorScheme) {
        if scheme.isDark == ZTheme.scheme.isDark {
            applyScheme(scheme)   // applies live + persists
            return
        }
        if scheme.isDark {
            appConfig.themeDark = scheme.displayName
        } else {
            appConfig.themeLight = scheme.displayName
        }
        persistConfig(scheme.isDark ? [("theme-dark", scheme.displayName)] : [("theme-light", scheme.displayName)])
    }

    /// Switches the appearance axis (system / dark / light), re-resolving the
    /// scheme, updating chrome + observation, and persisting.
    func setAppearanceMode(_ mode: AppearanceMode) {
        appConfig.appearance = mode
        // Visuals + appearance pinning route through the per-project decision
        // point, so an active project's appearance/theme overrides keep
        // winning over the new global.
        applyThemeForActiveProject()
        startObservingSystemAppearance()   // (re)arm the OS-follow observers
        persistConfig([("appearance", appConfig.appearance.rawValue)])
    }

    @objc private func setAppearanceSystem(_ sender: Any?) { setAppearanceMode(.system) }
    @objc private func setAppearanceDark(_ sender: Any?) { setAppearanceMode(.dark) }
    @objc private func setAppearanceLight(_ sender: Any?) { setAppearanceMode(.light) }

    /// Keeps the `ssh` stand-in in `~/.local/bin` while the panes' ssh
    /// integration is on (Zetty's default), and removes it when the user's
    /// directives turn it off.
    private func syncSSHShim() {
        let key = "shell-integration-features"
        let values = ghosttyDirectives.filter { $0.key == key }.map(\.value)
        SSHShimInstaller.sync(featureValues: values)
    }

    /// Builds the terminal config: Zetty's default directives, then the
    /// ghostty directives pasted into Zetty's config.
    private func makeTerminalConfiguration() -> TerminalConfiguration? {
        TerminalConfiguration { builder in
            // Zetty's defaults come first in the core's list, so the
            // user's lines win (ghostty's last-wins for scalar keys).
            for directive in ghosttyDirectives {
                builder.withCustom(directive.key, directive.value)
            }
        }
    }

    /// Reloads all config from disk (⇧⌘,, like ghostty): re-reads Zetty's
    /// config + the ghostty file, re-resolves appearance/scheme, and re-applies
    /// the theme + terminal overrides to every live pane — no relaunch needed.
    @objc func reloadConfiguration(_ sender: Any?) {
        guard let core = agentCore else {
            appConfig = configStore.load()
            return applyLoadedConfig()
        }
        let target = CoreTarget(app: self)
        core.config(.loadConfig) { result in
            DispatchQueue.main.async {
                switch result {
                case .success(.config(let snapshot)): target.app?.applyConfigSnapshot(snapshot)
                case .success(let other): ZettyLog.lifecycle.error("config: reload answered \(String(describing: other))")
                case .failure(let error): ZettyLog.lifecycle.error("config: reload failed: \(error.message)")
                }
            }
        }
    }

    /// The core's config, applied to every part of the app that reads it.
    func applyConfigSnapshot(_ snapshot: ConfigSnapshot) {
        configSnapshot = snapshot
        appConfig = AppConfig(snapshot.config)
        applyLoadedConfig()
        refreshShownSettings()
    }

    /// An open Settings window (minimized too) shows the core's latest
    /// snapshot: after a hand edit, the CLI, or a save of the app's or its
    /// own. Its editors keep typed text.
    func refreshShownSettings() {
        if let window = settingsWindowController?.window, window.isVisible || window.isMiniaturized {
            settingsWindowController?.refresh()
        }
    }

    /// `appConfig` as just read, applied everywhere.
    private func applyLoadedConfig() {
        modInstaller.applyEnvironment(enabled: appConfig.claudeMod,
                                      tools: appConfig.claudeTools)   // new panes only
        syncModIntoClaudeSettings()
        syncSSHShim()
        // Turned on after launch (Settings, or a hand edit): start the timer
        // now rather than at the next relaunch. Turning it off needs nothing —
        // every check re-reads the flag.
        if appConfig.checkUpdates, updateTimer == nil { startUpdateChecks() }
        if let writer = checkpointWriter {
            if !appConfig.restartRecovery, writer.isRunning || writer.isStarting {
                writer.discard()
            } else if appConfig.restartRecovery, !writer.isRunning, !writer.isStarting {
                writer.start()
            }
        }
        // A menu action, so this always runs on main — but the delegate itself
        // is nonisolated, hence the explicit assumption rather than an await.
        MainActor.assumeIsolated { EditorCatalog.invalidate() }  // pick up an editor installed since launch
        applyChromeFontFromConfig()             // hand-edited font directives drive chrome too
        // Theme + appearance pinning route through the per-project decision
        // point (active project's overrides win over the reloaded global).
        applyThemeForActiveProject()
        window?.backgroundColor = ZTheme.current.bg1Color
        startObservingSystemAppearance()
        terminalViewController?.applyTheme()                                  // chrome + terminal theme
        terminalViewController?.reloadGhosttyConfiguration(makeTerminalConfiguration())  // terminal overrides
        if let tvc = terminalViewController {
            applySessionPreservation(to: tvc)                                 // affects new panes only
            applyHomeRoot(to: tvc)                                            // new Home tabs/panes only
            tvc.publishAttentionCount()                                       // re-apply Dock badge gating
            tvc.sidebarPosition = appConfig.sidebarPosition                   // re-pins only on change
            tvc.showsHibernatingInSidebar = appConfig.showHibernatingInSidebar
            tvc.applyKeyBindings(appConfig.keybindings)                       // prefix/bind/copy-bind lines
        }
        applyRemoteConfig()                                                   // zetty-serve / zetty-remote-machines
        applyServerService()
        syncServerPeers()
        serverPanes.serverEnabled = appConfig.serverEnabled
        applyServerAgentFeed()
        let serverOn = appConfig.serverEnabled
        MainActor.assumeIsolated {
            CLILink.serverOn = serverOn
            CLILink.follow()
        }
        refreshCLIStatus()                 // zetty-server
    }

    /// ⌘K's Show/Hide Hibernating in Sidebar: saves the key, applies it live,
    /// and updates the Settings switch if Settings is open.
    func setHibernatingInSidebar(_ show: Bool) {
        appConfig.showHibernatingInSidebar = show
        persistConfig([("zetty-sidebar-hibernating", show ? "true" : "false")])
        terminalViewController?.showsHibernatingInSidebar = show
        if settingsWindowController?.window?.isVisible == true { settingsWindowController?.refresh() }
    }

    /// Applies a sidebar-position choice live and persists it to the config
    /// (Settings → Appearance).
    func setSidebarPosition(_ position: SidebarPosition) {
        appConfig.sidebarPosition = position
        terminalViewController?.sidebarPosition = position
        persistConfig([("sidebar-position", position.rawValue)])
    }

    // MARK: - Font

    /// Renders a font size for the config file: locale-independent, no
    /// trailing ".0" (ghostty parses a plain float; `Double.init` reads it back).
    private static func renderFontSize(_ size: Float) -> String {
        let value = Double(size)
        return value == value.rounded() ? String(Int(value)) : String(value)
    }

    /// Coalesces rapid font commits (stepper runs, overlapping combo callbacks)
    /// into one apply — re-fonting every pane + rebuilding chrome per click
    /// makes both visibly stutter.
    private var fontApplyDebounce: DispatchWorkItem?

    /// Applies a Settings font change: persists the ghostty directive at once,
    /// then (debounced) re-fonts every live pane and rescales the chrome.
    private func setGhosttyFontDirective(key: String, value: String?) {
        appConfig = appConfig.settingGhostty(key: key, value: value)
        persistGhostty(key: key, value: value)
        fontApplyDebounce?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.terminalViewController?.reloadGhosttyConfiguration(self.makeTerminalConfiguration())
            self.applyChromeFontFromConfig()
            self.terminalViewController?.applyTheme()
        }
        fontApplyDebounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: work)
    }

    /// Threads the effective font directives into `ZTheme` so the chrome
    /// (tabs, sidebar, status bar) tracks the terminal font. Called at startup
    /// and on every config change/reload.
    private func applyChromeFontFromConfig() {
        ZTheme.setFont(
            family: appConfig.ghosttyValue("font-family"),
            size: appConfig.ghosttyValue("font-size").flatMap(Double.init).map { CGFloat($0) }
        )
    }

    // MARK: - Per-project settings

    /// What applies to `project` right now (private override → global).
    /// The fallback name is the folder name, NOT the runtime name — the
    /// runtime name may already carry the override.
    func resolvedSettings(for project: ProjectRuntime) -> ResolvedProjectSettings {
        // A clone without its own settings inherits its source project's
        // (env, theme, preserve-sessions); its own file, once created, wins
        // wholesale. The source's `name` and `icon` are deliberately dropped —
        // an inherited name would rename the clone to match the source (see
        // `updateProjectSettings`'s rename-apply call site), and an inherited
        // icon would suppress the fork glyph that marks the row as a clone.
        let own = projectSettings.settings(for: project.settingsKey)
        let inherited = own == nil
            ? project.cloneSource.flatMap { source in
                projectSettings.settings(for: source).map {
                    var s = $0; s.name = nil; s.icon = nil; return s
                }
            } : nil
        // A clone's fallback is its runtime name ("Zetty/fork-1"), not the
        // directory basename ("zetty-fork-1") — otherwise the launch-time
        // rename-apply pass (`applyProjectNameOverrides`) clobbers every
        // override-less clone's display name on restore.
        let fallbackName = project.isHome ? "Home"
            : project.cloneSource != nil ? project.name
            : (project.rootPath as NSString).lastPathComponent
        return ProjectSettingsResolver.resolve(
            own ?? inherited,
            fallbackName: fallbackName,
            global: appConfig)
    }

    // MARK: - Agent accounts

    /// Outcome of resolving a `--account` argument.
    enum AccountArgument {
        case success(String?)
        case failure(String)
    }

    /// Turns a `--account <name>` argument into an account id.
    ///
    /// An unknown name is an ERROR, never a fallback to the default login. This
    /// is the one place in the control protocol where tolerance would be wrong:
    /// silently landing an agent's pane on the wrong account is exactly the
    /// mistake accounts exist to prevent, and a stale `/Applications` copy makes
    /// version skew a real possibility.
    func resolveAccountArgument(_ name: String?) -> AccountArgument {
        guard let name, !name.isEmpty else { return .success(nil) }
        let lowered = name.lowercased()
        if lowered == "default" || lowered == AgentAccountSupport.defaultID {
            return .success(AgentAccountSupport.defaultID)
        }
        guard let account = agentAccounts.account(named: name) else {
            let known = agentAccounts.accounts.map(\.name).joined(separator: ", ")
            return .failure(known.isEmpty
                ? "no account named \"\(name)\" — no accounts are configured"
                : "no account named \"\(name)\" — known accounts: \(known)")
        }
        return .success(account.id)
    }

    /// A plain informational alert. Account work is mostly best-effort, so most
    /// failures are reported rather than thrown.
    private func presentNotice(title: String, detail: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    /// Creates an account: makes its directory, seeds it, and records it.
    ///
    /// `signIn` opens a pane running the agent's login command. When false the
    /// account is created unauthenticated — equally real, just reported as "Not
    /// signed in yet" until **Sign In** is used from the Accounts list. A pane
    /// on such an account still gets its config directory; the agent running
    /// there is simply logged out.
    func addAgentAccount(_ account: AgentAccount, seeding selections: Set<String>,
                         signIn: Bool = true) {
        // Filesystem work off-main; the model write and the pane back on it.
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let outcome: Result<[AccountSeeder.Result], Error>
            do {
                outcome = .success(try AccountSeeder.prepare(account: account, selections: selections))
            } catch {
                outcome = .failure(error)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                switch outcome {
                case .failure(let error):
                    self.presentNotice(
                        title: "Couldn't create that account's directory",
                        detail: error.localizedDescription)
                case .success(let results):
                    self.agentAccounts.upsert(account)
                    try? self.agentAccountStore.save(self.agentAccounts)
                    AccountShimInstaller.sync(accounts: self.agentAccounts.accounts)
                    // A new account's settings.json needs Zetty's status hooks
                    // written into it, or its panes would show no agent dots.
                    self.installHooksForAccounts()
                    self.syncModIntoClaudeSettings()
                    self.settingsWindowController?.refresh()
                    self.reportSeedProblems(results, for: account)
                    if signIn { self.signInToAccount(account) }
                }
            }
        }
    }

    /// Mirrors the Claude status hooks into every account's own config
    /// directory, so an account's panes report agent status like any other.
    ///
    /// Claude reads `settings.json` from `CLAUDE_CONFIG_DIR`, so hooks written
    /// only into `~/.claude` are invisible to an account — its panes would show
    /// no status dots at all. Follows the DEFAULT directory's state, so the
    /// Settings toggle stays the single switch for the whole feature.
    /// Every Claude config dir (default and accounts) whose settings.json
    /// lists its own plugin dirs gets the mod in that list: Claude applies it
    /// over the process environment, which is otherwise how the mod arrives.
    func syncModIntoClaudeSettings() {
        let home = NSHomeDirectory()
        let directories = [(home as NSString).appendingPathComponent(".claude")]
            + agentAccounts.accounts(forAgent: "claude").map {
                AgentAccountSupport.canonical($0.directory, home: home)
            }
        let enabled = appConfig.claudeMod
        claudeSettingsQueue.async { [modInstaller] in
            modInstaller.syncSettings(configDirectories: directories, enabled: enabled)
        }
    }

    /// Launch-time repair of Zetty's Claude hooks in the default config dir
    /// and every Claude account's (`HookInstaller.repairClaudeHooksEverywhere`).
    private func repairClaudeHooks() {
        let home = NSHomeDirectory()
        let directories = agentAccounts.accounts(forAgent: "claude")
            .map { AgentAccountSupport.canonical($0.directory, home: home) }
        claudeSettingsQueue.async { [hookInstaller] in
            hookInstaller.repairClaudeHooksEverywhere(accountDirectories: directories)
        }
    }

    func installHooksForAccounts() {
        // Each harness stores hooks in its own config file inside its config
        // dir, so every account needs its own copy. Follows the DEFAULT
        // directory's state, so the Settings toggle stays one switch.
        let work: [(Harness, [AgentAccount], Bool)] = [
            (.claude, agentAccounts.accounts(forAgent: "claude"), hookInstaller.isInstalled(.claude)),
            (.codex, agentAccounts.accounts(forAgent: "codex"), hookInstaller.isInstalled(.codex)),
        ].filter { !$0.1.isEmpty }
        guard !work.isEmpty else { return }

        let home = NSHomeDirectory()
        claudeSettingsQueue.async { [hookInstaller] in
            for (harness, accounts, wanted) in work {
                for account in accounts {
                    let directory = AgentAccountSupport.canonical(account.directory, home: home)
                    switch (harness, wanted) {
                    case (.claude, true):  hookInstaller.installClaudeHooks(inConfigDirectory: directory)
                    case (.claude, false): hookInstaller.uninstallClaudeHooks(inConfigDirectory: directory)
                    case (.codex, true):   hookInstaller.installCodexHooks(inConfigDirectory: directory)
                    case (.codex, false):  hookInstaller.uninstallCodexHooks(inConfigDirectory: directory)
                    default: break
                    }
                }
            }
        }
    }

    /// Forgets an account. The directory is deliberately left on disk — it holds
    /// a live login, and removing a row from a list must never destroy credentials.
    func removeAgentAccount(_ account: AgentAccount) {
        agentAccounts.remove(id: account.id)
        try? agentAccountStore.save(agentAccounts)
        AccountShimInstaller.sync(accounts: agentAccounts.accounts)
        // Clear stamps naming it, so workspace.json doesn't keep a dangling id.
        if let tvc = terminalViewController,
           tvc.workspace.healAccountIDs(known: Set(agentAccounts.accounts.map(\.id))) {
            scheduleSave()
        }
        terminalViewController?.refreshTabBar()
        terminalViewController?.refreshSidebar()
    }

    /// Opens a throwaway pane carrying the account's environment, running its
    /// login command.
    func signInToAccount(_ account: AgentAccount) {
        guard let tvc = terminalViewController else { return }
        // Repair the account's preferences before signing in. `claude auth
        // login` authenticates without marking onboarding complete, so an
        // account missing that flag greets you with the first-run login
        // selector even once it IS signed in. Fills only missing keys, so this
        // is a no-op for an account that already has them — which is what lets
        // an account created before this existed heal itself here.
        let directory = AgentAccountSupport.canonical(account.directory, home: NSHomeDirectory())
        DispatchQueue.global(qos: .userInitiated).async {
            AccountSeeder.seedPreferences(from: NSHomeDirectory(), to: directory)
        }
        let command = SpawnableAgent.byID(account.agentID)?.loginCommand
        tvc.newScratchTerminal(focus: true, accountID: account.id, startupCommand: command)
        // Bring the terminal forward — the sign-in happens in the pane, not in
        // the Settings window that started it.
        tvc.view.window?.makeKeyAndOrderFront(nil)
    }

    /// Re-probes every account's identity off-main, then persists and calls back.
    ///
    /// On demand ONLY (Settings → Check, or after a sign-in): each probe is a
    /// separate heavyweight process, so this must never sit on a timer or on any
    /// chrome-refresh path.
    func refreshAccountIdentities(then done: @escaping () -> Void) {
        let accounts = agentAccounts.accounts
        guard !accounts.isEmpty else { done(); return }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let probed = accounts.map { ($0.id, AgentAuthRunner.probe(account: $0)) }
            DispatchQueue.main.async {
                guard let self else { return }
                for (id, status) in probed {
                    guard let status, var account = self.agentAccounts.account(id: id) else { continue }
                    account.lastKnownEmail = status.loggedIn ? status.email : nil
                    account.lastKnownOrg = status.loggedIn ? status.orgName : nil
                    self.agentAccounts.upsert(account)
                }
                try? self.agentAccountStore.save(self.agentAccounts)
                done()
            }
        }
    }

    /// Surfaces only the seed results worth acting on — a missing source folder
    /// is normal and stays quiet.
    private func reportSeedProblems(_ results: [AccountSeeder.Result], for account: AgentAccount) {
        let problems = results.filter(\.isProblem)
        guard !problems.isEmpty else { return }
        presentNotice(
            title: "\(account.name) was created, with some items not shared",
            detail: problems.map { result in
                switch result {
                case let .refusedUnsafe(id):      return "\(id) — refused as unsafe to link"
                case let .failed(id, reason):     return "\(id) — \(reason)"
                default:                          return result.itemID
                }
            }.joined(separator: "\n")
            + "\n\nThe account works; these items just aren't shared with it.")
    }

    /// Persists new settings for `project` and re-applies everything they
    /// influence: runtime name (+ sidebar re-sort), session preservation for
    /// future panes, and chrome refresh. Notifications are resolved at fire
    /// time, so no re-apply is needed there.
    /// Persists just the active project's broadcast scope. Light on purpose —
    /// broadcast is toggled live, so it skips the rename/re-sort/session re-apply
    /// that `updateProjectSettings` does. `.off` clears the stored field.
    func setBroadcastScope(_ scope: BroadcastScope, for project: ProjectRuntime) {
        var settings = projectSettings.settings(for: project.settingsKey) ?? ProjectSettings()
        settings.broadcastScope = scope.code
        projectSettings.set(settings, for: project.settingsKey)
        try? projectSettingsStore.save(projectSettings)
    }

    /// The save's error, for a caller that reports it (`zetty config`).
    @discardableResult
    func updateProjectSettings(_ new: ProjectSettings, for project: ProjectRuntime) -> Error? {
        projectSettings.set(new, for: project.settingsKey)
        var saveError: Error?
        do { try projectSettingsStore.save(projectSettings) } catch { saveError = error }
        guard let tvc = terminalViewController else { return saveError }
        if let index = tvc.workspace.projects.firstIndex(where: { $0 === project }) {
            tvc.workspace.rename(projectAt: index, to: resolvedSettings(for: project).name)
        }
        applySessionPreservation(to: tvc)
        if tvc.workspace.activeProject === project {
            applyThemeForActiveProject()   // theme override may have changed
        }
        tvc.refreshSidebar()
        tvc.refreshTabBar()
        scheduleSave()   // runtime name persists via the workspace snapshot
        return saveError
    }

    /// `add-project --name`: the name is stored as the project's own, as the
    /// sheet's Name field does. Left only on the live project, the next save
    /// of its settings, or the next launch, renamed it back to its folder.
    private func keepAddedName(_ name: String?, root path: String, in tvc: TerminalViewController) {
        guard let name = name?.trimmingCharacters(in: .whitespaces), !name.isEmpty else { return }
        let root = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL.path
        guard let index = tvc.workspace.projectIndex(forRoot: root) else { return }
        let project = tvc.workspace.projects[index]
        var settings = projectSettings.settings(for: project.settingsKey) ?? ProjectSettings()
        guard settings.name == nil, name != resolvedSettings(for: project).name else { return }
        settings.name = name
        updateProjectSettings(settings, for: project)
    }

    /// What the Project Settings sheet's Layout row says (and `zetty config
    /// get --project <p> layout`): the repo file's template, the global
    /// default, or "None".
    func layoutStatus(for project: ProjectRuntime) -> String {
        if let template = ProjectFileIO.load(projectRoot: project.rootPath)?.layoutTemplate {
            return "Repo file — \(template.tabs.count) tab\(template.tabs.count == 1 ? "" : "s")"
        }
        if let template = layoutTemplateStore.load() {
            return "Global default — \(template.tabs.count) tab\(template.tabs.count == 1 ? "" : "s")"
        }
        return "None"
    }

    /// Project menu / ⌥⌘, — opens the ACTIVE project's settings sheet.
    @objc func openActiveProjectSettings(_ sender: Any?) {
        guard let project = terminalViewController?.workspace.activeProject else { return }
        presentProjectSettings(project)
    }

    /// "Project Settings…" sheet: identity + overrides for one project.
    private func presentProjectSettings(_ project: ProjectRuntime, initialTab: String? = nil) {
        guard let window = terminalViewController?.view.window else { return }

        let layoutStatus: () -> String = { [weak self] in self?.layoutStatus(for: project) ?? "None" }

        ProjectSettingsSheet.present(
            for: project.name,
            projectID: project.id,
            current: projectSettings.settings(for: project.settingsKey) ?? ProjectSettings(),
            fallbackName: (project.rootPath as NSString).lastPathComponent,
            layoutStatus: layoutStatus,
            onSaveLayout: { [weak self] in
                guard let tvc = self?.terminalViewController else { return }
                var file = ProjectFileIO.load(projectRoot: project.rootPath) ?? ProjectFile()
                file.layoutTemplate = tvc.captureLayoutTemplate(for: project)
                try? ProjectFileIO.save(file, projectRoot: project.rootPath)
            },
            onApplyLayout: { [weak self] in
                guard let self, let tvc = self.terminalViewController else { return }
                let alert = NSAlert()
                alert.messageText = "Apply layout template?"
                alert.informativeText =
                    "This replaces \(project.name)'s current tabs and panes; their sessions end."
                alert.addButton(withTitle: "Apply")
                alert.addButton(withTitle: "Cancel")
                guard alert.runModal() == .alertFirstButtonReturn else { return }
                tvc.applyLayoutTemplate(to: project)
            },
            onClearLayout: {
                guard var file = ProjectFileIO.load(projectRoot: project.rootPath) else { return }
                file.layoutTemplate = nil
                try? ProjectFileIO.save(file, projectRoot: project.rootPath)
            },
            on: window,
            initialTab: initialTab,
            // Unique to Home: every other project is rooted where it was added.
            homeDirectory: project.isHome ? project.rootPath : nil,
            accounts: agentAccounts.accounts,
            onSaveHomeDirectory: project.isHome ? { [weak self] path in
                self?.setHomeDirectory(path)
            } : nil,
            // Shown while `zetty-server` is on; panes already made keep their
            // path, only new ones start on the server.
            serverPanes: appConfig.serverEnabled && !project.isScratch ? project.newPanesOnServer : nil,
            onSaveServerPanes: { [weak self] on in
                project.newPanesOnServer = on
                self?.scheduleSave()
            },
            serverOwned: appConfig.serverEnabled && !project.isScratch
                ? project.serverOwned : nil,
            onSaveServerOwned: { [weak self] on, panes in self?.setServerOwned(on, project, panesChoice: panes) }
        ) { [weak self] edited in
            self?.updateProjectSettings(edited, for: project)
        }
    }

    /// Asks before a repo's own `.zetty/project.json` types its startup
    /// commands into the user's shells: they come from whoever wrote the repo,
    /// so adding a cloned project would otherwise run them unseen. The answer
    /// is remembered for exactly the commands shown, so a change asks again.
    /// The user's own global template never asks.
    private func approveTemplateCommands(_ resolved: ResolvedLayoutTemplate,
                                         for project: ProjectRuntime,
                                         decide: @escaping (Bool) -> Void) {
        let commands = resolved.template.startupCommands
        guard resolved.source == .repoFile, !commands.isEmpty else { return decide(true) }
        let key = project.settingsKey
        if startupCommandTrustStore.load().allows(commands, inProject: key) { return decide(true) }

        StartupCommandPrompt.present(
            projectName: project.name, commands: commands,
            over: terminalViewController?.view.window
        ) { [weak self] run in
            guard run else {
                ZettyLog.lifecycle.log("startup commands: not run for \(project.name)")
                return decide(false)
            }
            if let store = self?.startupCommandTrustStore {
                var trust = store.load()
                trust.approve(commands, inProject: key)
                do { try store.save(trust) } catch {
                    ZettyLog.lifecycle.error(
                        "startup commands: approval not saved: \(error.localizedDescription)")
                }
            }
            decide(true)
        }
    }

    /// Applies a Home working directory picked in Project Settings: persisted as
    /// the global `zetty-home-path` key (tilde-abbreviated, and cleared outright
    /// when it IS the home directory) so the config stays the one source of
    /// truth, then re-rooted live. New tabs and panes only — a running shell
    /// owns its cwd, and a preserved session captured it at creation.
    private func setHomeDirectory(_ path: String) {
        appConfig.homePath = AppConfig.homePathValue(for: path, defaultHome: NSHomeDirectory())
        persistConfig([("zetty-home-path", appConfig.homePath ?? "default")])   // "default": the home folder
        if let tvc = terminalViewController { applyHomeRoot(to: tvc) }
    }

    /// Re-roots Home from the current config. A moved root is persisted state
    /// and shows in the sidebar row, so a real move saves and re-renders; an
    /// unchanged one does nothing.
    private func applyHomeRoot(to tvc: TerminalViewController) {
        guard tvc.workspace.setHomeRoot(resolvedHomeRoot) else { return }
        tvc.refreshSidebar()
        scheduleSave()
    }

    /// "Rename…" prompt: an NSAlert sheet with a text field (the established
    /// sheet pattern — see confirmRemoveProject). An empty submission clears
    /// the override, restoring the folder name.
    private func promptRenameProject(_ project: ProjectRuntime) {
        guard let window = terminalViewController?.view.window else { return }
        let alert = NSAlert()
        alert.messageText = "Rename Project"
        alert.informativeText = "Leave empty to use the folder name (\((project.rootPath as NSString).lastPathComponent))."
        alert.addButton(withTitle: "Rename")
        alert.addButton(withTitle: "Cancel")
        let field = NSTextField(string: project.name)
        field.frame = NSRect(x: 0, y: 0, width: 240, height: 24)
        alert.accessoryView = field
        alert.window.initialFirstResponder = field
        alert.beginSheetModal(for: window) { [weak self] response in
            guard let self, response == .alertFirstButtonReturn else { return }
            var settings = self.projectSettings.settings(for: project.settingsKey) ?? ProjectSettings()
            let trimmed = field.stringValue.trimmingCharacters(in: .whitespaces)
            settings.name = trimmed.isEmpty ? nil : trimmed
            self.updateProjectSettings(settings, for: project)
        }
    }

    /// Applies stored name overrides to the restored runtimes (called once
    /// right after the workspace is restored, before the first sidebar render).
    /// Iterates a snapshot by identity — each rename resorts the array, so
    /// positional indices from before the rename would go stale.
    private func applyProjectNameOverrides(to tvc: TerminalViewController) {
        for project in Array(tvc.workspace.projects) {
            let resolved = resolvedSettings(for: project)
            if resolved.name != project.name,
               let index = tvc.workspace.projects.firstIndex(where: { $0 === project }) {
                tvc.workspace.rename(projectAt: index, to: resolved.name)
            }
        }
    }

    // MARK: - Session preservation

    /// Threads session preservation into the terminal VC: when enabled and the
    /// bundled zmx runs, new panes launch `zmx attach zetty-<id>` instead of a
    /// bare shell. When restore-scrollback is on, panes launch through the
    /// scrollback-restore wrapper script instead (replays zmx history, then
    /// attaches). Affects NEW panes only. Explicitly closed panes always get
    /// their sessions killed when zmx is present (regardless of the toggle, so
    /// closing panes after disabling still cleans up).
    private func applySessionPreservation(to tvc: TerminalViewController) {
        let zmxPath = ZmxRunner.locate()
        applyServerPanes(to: tvc)

        // The provider must be installed if ANY project can preserve — the
        // global toggle or a per-project override forcing it on. The
        // per-pane decision happens inside the closure at spawn time.
        let anyPreserve = appConfig.preserveSessions || projectSettings.anyPreserveOverrideOn
        if anyPreserve, zmxPath != nil {
            // A snapshot needs the wrapper even when history replay is off:
            // the file is the only copy of that pane's screen.
            let wantsScript = appConfig.restoreScrollback || !recoverySnapshotPaths.isEmpty
            let restoreScript = wantsScript ? ScrollbackRestore.ensureScript() : nil
            // A new session's shell starts through it, without the no-detach key.
            let sessionShell = ScrollbackRestore.sessionShell()
            tvc.sessionCommandProvider = { [weak self, weak tvc] id in
                guard let self else { return nil }
                // Resolve the owning project's effective value; a surface not
                // yet in the model (shouldn't happen) follows the global.
                if let project = tvc?.workspace.project(containing: id) {
                    // Scratch panes ARE preserved, deliberately: without a
                    // session their pty child is the shell with the agent under
                    // it, and closing such a pane while that agent is still
                    // writing wedges the main thread forever (Subprocess.stop
                    // stops draining the pty while waiting for a child blocked
                    // writing to it; Surface.deinit then joins that thread).
                    // With a session the pty child is a `zmx attach` leaf, which
                    // dies cleanly. Their sessions are killed on every quit, so
                    // none outlives its pane — see applicationWillTerminate.
                    //
                    // Scratch follows the GLOBAL setting, never per-project: it
                    // is rooted at home and would otherwise adopt the settings
                    // of whatever project shares that path.
                    if project.isScratch {
                        guard self.appConfig.preserveSessions else { return nil }
                    } else {
                        guard self.resolvedSettings(for: project).preserveSessions else { return nil }
                    }
                } else {
                    guard self.appConfig.preserveSessions else { return nil }
                }
                // Each session attaches with the zmx its daemon runs. One whose
                // zmx is gone gets a notice instead: `zmx attach` on its name
                // would start a fresh session over it, or hang against it.
                let session = SessionPersistence.sessionName(for: id)
                guard let binary = ZmxBinaries.binary(for: session) else {
                    return ZmxBinaries.unreachableNoticeCommand(session: session)
                }
                // A pane just moved off an older zmx replays the old screen,
                // under its own divider; the file is the only copy of it.
                if self.recoverySnapshotPaths[id] == nil, let moved = tvc?.takeZmxMigrationSnapshot(for: id) {
                    return SessionPersistence.attachCommand(
                        zmxPath: binary, surfaceID: id,
                        restoreScriptPath: restoreScript ?? ScrollbackRestore.ensureScript(),
                        snapshotPath: moved, snapshotKind: .moved, sessionShell: sessionShell)
                }
                return SessionPersistence.attachCommand(
                    zmxPath: binary, surfaceID: id, restoreScriptPath: restoreScript,
                    snapshotPath: self.recoverySnapshotPaths[id], sessionShell: sessionShell)
            }
        } else {
            tvc.sessionCommandProvider = nil
            if anyPreserve { presentZmxMissingAlertOnce() }
        }

        // Server panes end with their pane too; the host ignores the rest.
        let server = serverPanes
        if let zmx = zmxPath {
            tvc.onSurfacesClosed = { ids in
                // The kill reads the server panes' routes now and ends them
                // after stopping a Codex in them; the host only lets go.
                ZmxRunner.kill(sessions: ids.map(SessionPersistence.sessionName(for:)), zmxPath: zmx)
                MainActor.assumeIsolated { server.release(ids) }
            }
            tvc.onSurfacesHibernating = { [weak tvc] asks, exits, completion in
                // Server panes end through the same teardown (the route), and
                // count as gone only once their holders are.
                let sessions = asks.map(\.session)
                MainActor.assumeIsolated { server.detach(zmxNames: sessions) }
                let core = MainActor.assumeIsolated { tvc?.agentCore }
                DispatchQueue.global(qos: .userInitiated).async {
                    // The core types `exit` into the idle shells and has each
                    // Codex stop its terminals; with no core, everything is
                    // killed straight away.
                    var plan = ZmxRunner.Teardown(exit: [], all: sessions)
                    if let core,
                       case .teardown(let exit, _)? = try? core.call(.teardown(panes: asks, exits: exits, together: false)) {
                        plan.exit = exit
                    }
                    ZmxRunner.endSessions(plan, zmxPath: zmx) {
                        server.forget(zmxNames: sessions)
                        completion()
                    }
                }
            }
        } else {
            tvc.onSurfacesClosed = { ids in MainActor.assumeIsolated { server.end(ids) } }
            tvc.onSurfacesHibernating = nil
        }
    }

    // MARK: - Server panes (zetty-server.md, "Server panes")

    /// Threads server panes into the terminal VC: a pane already on the
    /// server, or a new one in a project opted in while `zetty-server` is on,
    /// gets a host-fed terminal attached to its server session instead of a
    /// program of its own.
    private func applyServerPanes(to tvc: TerminalViewController) {
        tvc.serverPanes = serverPanes
        // Every server pane, built in this run or not: closing or hibernating
        // one never seen since launch must still end its session.
        let serverIDs = tvc.workspace.projects.flatMap {
            $0.tabList.trees.flatMap { $0.layout.surfaces.filter(\.onServer).map(\.id) }
        }
        MainActor.assumeIsolated { serverPanes.register(serverIDs) }
        tvc.surfaceBackendProvider = { [weak self, weak tvc] surface in
            guard let self, let tvc else { return nil }
            let project = tvc.workspace.project(containing: surface.id)
            let choice = ServerPanes.backend(
                onServer: surface.onServer,
                projectWantsServer: project.map { $0.newPanesOnServer && !$0.isScratch } ?? false,
                serverEnabled: self.appConfig.serverEnabled,
                zmxSessionLive: self.existingPanes.contains(surface.id),
                preserve: false)
            guard choice == .server else {
                self.startedOffServer.insert(surface.id)
                return nil
            }
            if !surface.onServer {
                tvc.updateSurfaceAnywhere(surface.id) { $0.onServer = true }
                self.scheduleSave()
            }
            var launch = self.serverPaneLaunch(for: surface, in: tvc)
            // A pane `zetty migrate` just moved off zmx replays the old
            // screen first; the file is the only copy of it.
            if let moved = tvc.takeZmxMigrationSnapshot(for: surface.id) {
                launch = ServerPanes.replaying(launch, snapshotPath: moved)
            }
            // The registry asks on main, as it builds the pane's view.
            return MainActor.assumeIsolated {
                self.serverPanes.backend(for: surface.id, cwd: surface.workingDir,
                                         command: launch.command, env: launch.env)
            }
        }
    }

    /// Whether this build runs on macOS, where `/bin/bash` is Apple's.
    #if os(macOS)
    private static let isDarwin = true
    #else
    private static let isDarwin = false
    #endif

    /// A server pane's program and environment: the app's own shell, as a
    /// local pane runs it, with what a local pane gets (its per-pane
    /// variables, `ZETTY`, the app's PATH and locale) plus what libghostty
    /// would have given its child (terminfo, shell integration), since the
    /// server's holder spawns it, not libghostty.
    private func serverPaneLaunch(for surface: Surface,
                                  in tvc: TerminalViewController) -> (command: [String], env: [String: String]) {
        let app = ProcessInfo.processInfo.environment
        var env = tvc.surfaceEnvironmentProvider?(surface) ?? [:]
        for key in ["ZETTY", "PATH", "LANG", "LC_ALL", "LC_CTYPE"] where env[key] == nil {
            env[key] = app[key]
        }
        env["COLORTERM"] = "truecolor"
        env["TERM_PROGRAM"] = "ghostty"
        let directives = ghosttyDirectives.map { ($0.key, $0.value) }
        func last(_ key: String) -> String? { directives.last { $0.0 == key }?.1 }
        let blink = last("cursor-style-blink").map { $0.trimmingCharacters(in: .whitespaces) }
        let features = ServerPanes.shellFeatures(
            config: last("shell-integration-features"),
            cursorBlink: blink.flatMap { ["true", "t", "T", "1"].contains($0) ? true
                : ["false", "f", "F", "0"].contains($0) ? false : nil })
        let shell = app["SHELL"].flatMap { $0.isEmpty ? nil : $0 } ?? "/bin/zsh"
        return ServerPanes.launch(
            surface: env, app: app, shell: shell,
            integration: last("shell-integration")?.trimmingCharacters(in: .whitespaces) != "none",
            features: features, isDarwin: Self.isDarwin)
    }

    /// Ends server sessions named like a pane's that no pane owns any more
    /// (a pane closed while the app was not running to hear it), never one of
    /// the server's own workspace. Ownership is checked again on main before
    /// anything is killed, as `reconcileSessions` does for zmx.
    private func reapServerOrphans(_ tvc: TerminalViewController) {
        guard appConfig.serverEnabled else { return }
        let socket = serverPanes.socket
        DispatchQueue.global(qos: .utility).async { [weak self, weak tvc] in
            guard let listed = try? ServerPane.sessions(socket: socket),
                  let owned = try? ServerPane.workspaceSessions(socket: socket)
            else { return }
            DispatchQueue.main.async {
                guard let self, let tvc else { return }
                let panes = tvc.workspace.projects.flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) } }
                let orphans = ServerPanes.orphans(serverSessions: listed, workspaceSessions: owned, appSurfaces: panes)
                guard !orphans.isEmpty, self.appConfig.serverEnabled else { return }
                ZettyLog.lifecycle.log("server: ending \(orphans.count) session(s) no pane owns")
                DispatchQueue.global(qos: .utility).async { ServerPane.kill(socket: socket, names: orphans) }
            }
        }
    }

    /// One-shot startup reap: kills Zetty zmx sessions that no restored
    /// surface owns. Clean quits kill sessions on explicit close, so orphans
    /// only appear after crashes or workspace-file loss; without this they
    /// would accumulate silently (Settings also offers a manual kill).
    private func reapOrphanSessions(_ tvc: TerminalViewController) {
        guard let zmx = ZmxRunner.locate() else { return }
        // Ownership, NOT attachment: hibernating frees a project's sessions only
        // best-effort, so a hibernated project's surface may still have one.
        // `allSurfaceIDs` excludes those surfaces, which made any such session
        // look orphaned and killed it on launch — unattended, since
        // auto-hibernation needs no user action.
        let liveIDs = tvc.sessionOwnerSurfaceIDs
        DispatchQueue.global(qos: .utility).async {
            let existing = ZmxRunner.listZettySessions(zmxPath: zmx)
            let orphans = SessionPersistence.orphans(existing: existing, liveSurfaceIDs: liveIDs)
            ZmxRunner.kill(sessions: orphans, zmxPath: zmx)
        }
    }

    /// Shown once per run when libghostty rejected the merged terminal config.
    /// Ghostty validates all-or-nothing, so one bad directive drops every
    /// custom setting; panes keep working (Zetty's own directives are re-applied
    /// alone) but the user's passthrough is inert until the key is fixed.
    private var ghosttyConfigRejectedAlertShown = false

    private func presentGhosttyConfigRejectedAlertOnce(issue: String?) {
        guard !ghosttyConfigRejectedAlertShown else { return }
        ghosttyConfigRejectedAlertShown = true
        let unsupported = appConfig.unsupportedKeys
        let configPath = configStore.fileURL.path
        // Deferred: this fires while a pane's surface is being built, and an
        // alert must not start inside that.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let cause = issue ?? (unsupported.isEmpty
                ? "Check for a misspelled key."
                : "Unrecognized Zetty keys: \(unsupported.joined(separator: ", ")).")
            let alert = NSAlert()
            // "Some … were ignored" undersold it: ghostty validates
            // all-or-nothing, so one bad line drops EVERY pasted setting. The
            // title now matches what the body already said.
            alert.messageText = "Your terminal settings aren't being applied"
            alert.informativeText = """
            One line in \(configPath) was rejected, and the terminal accepts your \
            settings all together or not at all — so every pasted ghostty setting \
            (fonts, colors, …) is currently being ignored.

            \(cause)

            Panes still run normally — session preservation is unaffected.
            """
            // No window yet: the next pane built is rejected the same way and
            // tries again.
            if !self.presentUnattendedAlert(alert) { self.ghosttyConfigRejectedAlertShown = false }
        }
    }

    /// An alert nobody asked for (a check that failed on its own) goes on the
    /// terminal window as a sheet. `runModal` held the main thread until it
    /// was dismissed, and with it every `zetty` command: a hand-edited Ghostty
    /// line libghostty rejects hung `zetty status`. False when there is no
    /// window to attach it to yet; AppKit queues a sheet behind one already open.
    @discardableResult
    private func presentUnattendedAlert(_ alert: NSAlert) -> Bool {
        guard let window = terminalViewController?.view.window else { return false }
        alert.beginSheetModal(for: window, completionHandler: nil)
        return true
    }

    /// One-time notice when preservation is on but the zmx inside the app is
    /// missing or broken, which only a damaged bundle does.
    private var zmxMissingAlertQueued = false

    private func presentZmxMissingAlertOnce() {
        let key = "Zetty.bundledZmxMissingAlertShown"
        guard !UserDefaults.standard.bool(forKey: key), !zmxMissingAlertQueued else { return }
        zmxMissingAlertQueued = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let alert = NSAlert()
            // Leads with the consequence, not the config key, and matches the
            // wording Settings uses for the same condition ("Session
            // preservation requires zmx") so the two don't read as two problems.
            alert.messageText = "Session preservation isn't working: Zetty's zmx is missing"
            alert.informativeText = """
            The zmx that ships inside Zetty is missing or won't run, so panes run \
            plain shells, and whatever runs in them ends when Zetty quits.

            Reinstall Zetty to restore it.
            """
            // Marked shown only once it is: with no window yet, the next check says it.
            if self.presentUnattendedAlert(alert) { UserDefaults.standard.set(true, forKey: key) }
            else { self.zmxMissingAlertQueued = false }
        }
    }

    // MARK: - Task manager

    /// Built once and kept, like Settings: the sampler it holds must survive
    /// a close so reopening does not rebuild the whole thing.
    private var taskManagerWindowController: TaskManagerWindowController?

    /// Built once and kept, like the Sessions window.
    private var tileManagerWindowController: TileManagerWindowController?

    /// Opens the tile manager in whichever form `zetty-tile-manager-view`
    /// names — every saved tile view, with open, rename, duplicate and delete.
    /// ⇧⌘J, the View menu, the palette and the `+` library menu. Like
    /// Sessions, the drawer form is a toggle.
    @MainActor @objc func showTileManager() {
        guard let tvc = terminalViewController else { return }
        switch appConfig.tileManagerView {
        case .drawer:
            tvc.setTileManagerDrawer(visible: !tvc.isTileManagerDrawerVisible)
        case .window:
            if tileManagerWindowController == nil {
                tileManagerWindowController =
                    TileManagerWindowController(manager: tvc.makeTileManagerView(mode: .window))
            }
            tileManagerWindowController?.show()
        }
    }

    /// Flips between docked and detached and REWRITES the setting, as
    /// `toggleSessionsMode` does — the toggle is the setting.
    @MainActor func toggleTileManagerMode() {
        guard let tvc = terminalViewController else { return }
        switch appConfig.tileManagerView {
        case .drawer:
            tvc.setTileManagerDrawer(visible: false)
            appConfig.tileManagerView = .window
            persistConfig([("zetty-tile-manager-view", appConfig.tileManagerView.rawValue)])
            tileManagerWindowController =
                TileManagerWindowController(manager: tvc.makeTileManagerView(mode: .window))
            tileManagerWindowController?.show()
        case .window:
            tileManagerWindowController?.close()
            tileManagerWindowController = nil
            appConfig.tileManagerView = .drawer
            persistConfig([("zetty-tile-manager-view", appConfig.tileManagerView.rawValue)])
            tvc.setTileManagerDrawer(visible: true)
        }
    }

    /// Toggles the grid of running sessions. Menu, palette, prefix `g` and
    /// `zetty tiles` all land here.
    @MainActor @objc func toggleTileMode() {
        terminalViewController?.toggleTileMode()
    }

    /// Opens Sessions in whichever form `zetty-sessions-view` names, and
    /// closes the drawer again if it is already showing — the status bar pill
    /// and the menu item are both toggles.
    @MainActor @objc func showTaskManager() {
        guard let tvc = terminalViewController else { return }
        switch appConfig.sessionsView {
        case .drawer:
            tvc.setSessionsDrawer(visible: !tvc.isSessionsDrawerVisible)
        case .window:
            if taskManagerWindowController == nil {
                taskManagerWindowController =
                    TaskManagerWindowController(sessions: tvc.makeSessionsView(mode: .window))
            }
            taskManagerWindowController?.show()
        }
        terminalViewController?.sessionsWindowOpen =
            appConfig.sessionsView == .window && taskManagerWindowController?.window?.isVisible == true
        refreshSessionsChrome()
    }

    /// Repaints the status bar's Sessions pill after the view opens, closes or
    /// changes form.
    @MainActor private func refreshSessionsChrome() {
        terminalViewController?.refreshStatusBarSessions()
    }

    /// Flips between docked and detached, and REWRITES the setting — the
    /// toggle is the setting, so the form it is in survives a relaunch.
    @MainActor func toggleSessionsMode() {
        guard let tvc = terminalViewController else { return }
        switch appConfig.sessionsView {
        case .drawer:
            tvc.setSessionsDrawer(visible: false)
            appConfig.sessionsView = .window
            persistConfig([("zetty-sessions-view", appConfig.sessionsView.rawValue)])
            taskManagerWindowController =
                TaskManagerWindowController(sessions: tvc.makeSessionsView(mode: .window))
            taskManagerWindowController?.show()
        case .window:
            taskManagerWindowController?.close()
            taskManagerWindowController = nil
            appConfig.sessionsView = .drawer
            persistConfig([("zetty-sessions-view", appConfig.sessionsView.rawValue)])
            tvc.setSessionsDrawer(visible: true)
        }
        refreshSessionsChrome()
    }

    /// Settings → Appearance. While Sessions is showing, the change goes
    /// through the toggle so it moves to the new form at once; otherwise only
    /// the setting is rewritten, for the next time it opens.
    @MainActor func setSessionsView(_ mode: SessionsViewMode) {
        guard mode != appConfig.sessionsView else { return }
        let showing = terminalViewController?.isSessionsDrawerVisible == true
            || taskManagerWindowController?.window?.isVisible == true
        guard !showing else { return toggleSessionsMode() }
        appConfig.sessionsView = mode
        persistConfig([("zetty-sessions-view", appConfig.sessionsView.rawValue)])
    }

    /// After a config save that changed where Sessions or the Tile Manager
    /// opens (`zetty config`, already reloaded): one on screen moves to the
    /// new form at once, as its Settings control does. The toggle moves from
    /// the form shown, so it starts from `old`'s.
    @MainActor func moveShownViews(from old: AppConfig) {
        let new = appConfig
        if new.sessionsView != old.sessionsView,
           terminalViewController?.isSessionsDrawerVisible == true
            || taskManagerWindowController?.window?.isVisible == true {
            appConfig.sessionsView = old.sessionsView
            toggleSessionsMode()
        }
        if new.tileManagerView != old.tileManagerView,
           terminalViewController?.isTileManagerDrawerVisible == true
            || tileManagerWindowController?.window?.isVisible == true {
            appConfig.tileManagerView = old.tileManagerView
            toggleTileManagerMode()
        }
    }

    /// Settings → Appearance: the same choice for the tile manager.
    @MainActor func setTileManagerView(_ mode: SessionsViewMode) {
        guard mode != appConfig.tileManagerView else { return }
        let showing = terminalViewController?.isTileManagerDrawerVisible == true
            || tileManagerWindowController?.window?.isVisible == true
        guard !showing else { return toggleTileManagerMode() }
        appConfig.tileManagerView = mode
        persistConfig([("zetty-tile-manager-view", appConfig.tileManagerView.rawValue)])
    }

    // MARK: - Settings

    private(set) var settingsWindowController: SettingsWindowController?

    /// Shows Settings and jumps to one of its panes — the status-bar account
    /// chip and the palette's per-pane entries both arrive here.
    private func openSettings(tab: SettingsWindowController.Tab) {
        openSettings(nil)
        settingsWindowController?.selectTab(tab)
    }

    @objc private func openSettings(_ sender: Any?) {
        let controller = settingsWindowController ?? SettingsWindowController(
            installer: hookInstaller,
            liveSurfaceIDs: { [weak self] in self?.terminalViewController?.sessionOwnerSurfaceIDs ?? [] }
        )
        controller.onSetAppearance = { [weak self] mode in self?.setAppearanceMode(mode) }
        controller.onSelectTheme = { [weak self] scheme in self?.selectTheme(scheme) }
        controller.onSetSidebarPosition = { [weak self] position in self?.setSidebarPosition(position) }
        controller.onSetFontFamily = { [weak self] family in
            self?.setGhosttyFontDirective(key: "font-family", value: family)
        }
        controller.onSetFontSize = { [weak self] size in
            self?.setGhosttyFontDirective(key: "font-size", value: size.map(Self.renderFontSize))
        }
        controller.accountsProvider = { [weak self] in self?.agentAccounts.accounts ?? [] }
        controller.onAddAccount = { [weak self] account, selections, signIn in
            self?.addAgentAccount(account, seeding: selections, signIn: signIn)
        }
        controller.onRemoveAccount = { [weak self] account in self?.removeAgentAccount(account) }
        controller.onSignInAccount = { [weak self] account in self?.signInToAccount(account) }
        controller.onCheckAccounts = { [weak self] done in self?.refreshAccountIdentities(then: done) }
        controller.onHooksChanged = { [weak self] in self?.installHooksForAccounts() }
        controller.tailnetStateProvider = { [weak self] in self?.tailnetState ?? .off }
        controller.serverStatusProvider = { [weak self] in self?.serverService.status ?? "" }
        controller.serverSocketProvider = { [weak self] in
            guard let self, self.appConfig.serverEnabled else { return nil }
            return self.serverPanes.socket
        }
        controller.deviceNameProvider = { [weak self] in self?.tailnetDeviceName ?? ZettyDeviceName.prefix + "mac" }
        controller.onSignIn = { [weak self] in self?.signInToTailscale() }
        controller.onSignOut = { [weak self] in self?.tailnet.logout() }
        controller.onTryAgain = { [weak self] in self?.tailnet.retry() }
        controller.onShowSignInCode = { [weak self] in self?.showTailscaleSignInCode() }
        controller.onRename = { [weak self] input in self?.renameTailnetDevice(input) ?? input }
        controller.configSnapshotProvider = { [weak self] in self?.configSnapshot }
        controller.onSetValues = { [weak self] values, done in self?.setConfigValues(values, done: done) }
        controller.onChangeConfig = { [weak self] what, change, done in self?.changeConfig(what, change, done: done) }
        controller.pureConfig = { [weak self] request in try? self?.agentCore?.pure(request) }
        controller.onSetHomeDirectory = { [weak self] path in self?.setHomeDirectory(path) }
        controller.onSetSessionsView = { [weak self] mode in
            MainActor.assumeIsolated { self?.setSessionsView(mode) }
        }
        controller.onSetTileManagerView = { [weak self] mode in
            MainActor.assumeIsolated { self?.setTileManagerView(mode) }
        }
        settingsWindowController = controller
        controller.refresh()
        controller.showAdoptionNote(adoptionNote)
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc func cycleAppearance(_ sender: Any?) { cycleAppearanceMode() }

    /// Cycles the appearance axis System → Dark → Light → System.
    func cycleAppearanceMode() {
        let order: [AppearanceMode] = [.system, .dark, .light]
        let index = order.firstIndex(of: appConfig.appearance) ?? 0
        setAppearanceMode(order[(index + 1) % order.count])
    }

    // MARK: - Agent notifications

    /// An agent raised "needs you" (a decision; repeats included). Config-
    /// gated levels: attention sound, Dock badge (follows the attention
    /// count, applied in the count callback), and a macOS notification —
    /// posted whenever the pane isn't in view (`isPaneInView`), Zetty in
    /// front included. Gating uses the project's RESOLVED settings
    /// (per-project override folded over the global notify-* keys).
    private func agentNeedsAttention(surface: Surface, kind: AgentKind, project: ProjectRuntime,
                                     message reported: String? = nil) {
        let resolved = resolvedSettings(for: project)
        if resolved.notifySound {
            NSSound(named: "Ping")?.play()
            if !NSApp.isActive {
                NSApp.requestUserAttention(.informationalRequest)   // one Dock bounce
            }
        }
        // A banner whenever you can't see the pane — another project, tab or
        // window, or Zetty in the background — not only while Zetty is.
        guard resolved.notifySystem, !paneInView(surface) else { return }
        // Read on main, before the authorization callback hops off it. The
        // report's own words first (a Codex approval notice), else what the
        // mod's snapshot says the agent is waiting on.
        let message = reported ?? terminalViewController?.attentionMessage(for: surface.id)
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = "\(kind.displayName.capitalized) needs attention"
            // What it is waiting on, in the harness's own words, when Zetty's
            // mod reported it; the project then moves up to the subtitle.
            if let message {
                content.subtitle = project.name
                content.body = message
            } else {
                content.body = "\(project.name) — \(surface.workingDir)"
            }
            content.userInfo = ["pane": SessionPersistence.shortID(for: surface.id)]
            center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
        }
    }

    private func paneInView(_ surface: Surface) -> Bool {
        terminalViewController?.isPaneInView(surface.id) ?? false
    }

    /// An agent finished a turn. Not "needs you" (decisions only, Glen
    /// 2026-11-15): a banner when you can't see the pane, and nothing else —
    /// no sound, no badge, no bell entry.
    private func agentTurnFinished(surface: Surface, kind: AgentKind, project: ProjectRuntime, message: String?) {
        let resolved = resolvedSettings(for: project)
        guard resolved.notifySystem, !paneInView(surface) else { return }
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            if let message, !message.isEmpty {
                content.title = "\(kind.displayName.capitalized) finished"
                content.subtitle = project.name
                content.body = message
            } else {
                content.title = "\(kind.displayName.capitalized) finished"
                content.body = "\(kind.displayName.capitalized) finished in \(project.name)"
            }
            content.userInfo = ["pane": SessionPersistence.shortID(for: surface.id)]
            center.add(UNNotificationRequest(identifier: Self.finishedNotificationID(for: surface),
                                             content: content, trigger: nil))
        }
    }

    /// One "finished" banner per pane at a time, so a failure banner for the
    /// same moment can take its place (one moment, one banner).
    private static func finishedNotificationID(for surface: Surface) -> String {
        "zetty.finished.\(surface.id.uuidString)"
    }

    /// An agent's turn ended in an API error or a refusal. Same gates as
    /// needs-attention (sound, and a macOS notification while Zetty is in the
    /// background), but NOT the Dock badge: that counts panes waiting on you,
    /// and it clears when a pane is visited, which an error does not.
    private func agentTurnFailed(surface: Surface, project: ProjectRuntime, failure: String) {
        let resolved = resolvedSettings(for: project)
        if resolved.notifySound {
            NSSound(named: "Ping")?.play()
            if !NSApp.isActive {
                NSApp.requestUserAttention(.informationalRequest)
            }
        }
        guard resolved.notifySystem, !NSApp.isActive else { return }
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = "Claude stopped: \(failure)"
            content.body = "\(project.name) — \(surface.workingDir)"
            content.userInfo = ["pane": SessionPersistence.shortID(for: surface.id)]
            // The finished banner's identifier: a "finished" a hook posted a
            // moment earlier for this same turn is replaced, not doubled.
            center.add(UNNotificationRequest(identifier: Self.finishedNotificationID(for: surface),
                                             content: content, trigger: nil))
        }
    }

    // (UNUserNotificationCenterDelegate conformance in the extension below.)

    /// App menu Close / ⌘H: use the exact retained-window handoff owned by
    /// `windowShouldClose`, matching the main window's red close button.
    @objc private func closeApplication(_ sender: Any?) {
        window?.performClose(sender)
    }

    /// App menu Quit / ⌘Q: explicit intent to close the app while leaving
    /// preserved zmx sessions available for the next launch.
    @objc private func quitApplication(_ sender: Any?) {
        requestApplicationTermination(killingSessions: false)
    }

    /// App menu full shutdown. Unlike Quit, this always confirms because every
    /// Zetty-owned preserved session and its running processes will be ended.
    @objc private func shutDownApplication(_ sender: Any?) {
        let alert = NSAlert()
        alert.messageText = "Shut Down Zetty?"
        alert.informativeText = "All running processes and preserved terminal sessions will be ended. This cannot be undone."
        alert.addButton(withTitle: "Shut Down")
        alert.addButton(withTitle: "Cancel")
        guard alert.runModal() == .alertFirstButtonReturn else { return }

        requestApplicationTermination(killingSessions: true)
    }

    /// Shared exit primitive for App menu actions and the control CLI. Session
    /// cleanup is blocking process IO, so it completes off-main before AppKit is
    /// asked to terminate. `applicationWillTerminate` then saves the workspace
    /// and stops the control socket.
    private func requestApplicationTermination(killingSessions: Bool) {
        precondition(Thread.isMainThread)

        // Sessions ended on purpose must not come back after a reboot.
        if killingSessions { checkpointWriter?.discard() }
        guard killingSessions else {
            NSApp.terminate(nil)
            return
        }
        endSessionsAndTerminate()
    }

    /// Ends the server panes' sessions and every zmx session off main, then
    /// quits. Either may be missing: zmx absent still ends the server's.
    private func endSessionsAndTerminate() {
        let serverSessions = terminalViewController?.serverSessionNames ?? []
        let zmx = ZmxRunner.locate()
        guard zmx != nil || !serverSessions.isEmpty else {
            NSApp.terminate(nil)
            return
        }
        let socket = serverPanes.socket
        DispatchQueue.global(qos: .userInitiated).async {
            ServerPane.kill(socket: socket, names: serverSessions)
            if let zmx {
                ZmxRunner.killAndWait(sessions: ZmxRunner.listZettySessions(zmxPath: zmx), zmxPath: zmx)
            }
            DispatchQueue.main.async { NSApp.terminate(nil) }
        }
    }

    /// `zetty quit --simulate-power-loss`: what a power cut leaves behind. The
    /// checkpoint is written (and the writer stopped, so the quit neither
    /// rewrites nor discards it), every session is killed, and the app quits
    /// with no restart manifest. The next launch then finds the checkpoint's
    /// sessions gone and recovers from it.
    private func simulatePowerLoss() {
        precondition(Thread.isMainThread)
        checkpointWriter?.writeFinalRecords()
        // A power cut ends the server's sessions with everything else, zmx
        // or not.
        endSessionsAndTerminate()
    }

    /// The main window's close button (red x) hides the retained window while
    /// leaving every surface, service, and session alive. The status item is the
    /// handoff back into the running workspace.
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        sender.orderOut(nil)
        installStatusItem()
        _ = NSApp.setActivationPolicy(.accessory)
        DispatchQueue.main.async { NSApp.hide(nil) }
        return false
    }

    func windowDidBecomeKey(_ notification: Notification) {
        guard let mainWindow = window,
              notification.object as? NSWindow === mainWindow else { return }
        removeStatusItem()
    }

    func applicationShouldHandleReopen(
        _: NSApplication,
        hasVisibleWindows _: Bool
    ) -> Bool {
        showMainWindow()
        return true
    }

    /// Classifies the in-flight quit from the Apple Event that caused it.
    /// Power-off quits (restart / shutdown / logout) carry `kAEQuitReason`;
    /// ⌘Q, `zetty quit` and `NSApp.terminate(nil)` do not.
    private func currentQuitReason() -> QuitReason {
        guard let event = NSAppleEventManager.shared().currentAppleEvent else {
            return QuitReason.classify(eventClass: nil, eventID: nil, reason: nil)
        }
        // AEEventClass/AEEventID/OSType are all FourCharCode (UInt32) already.
        let reason = event.attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason))?.enumCodeValue
        let sender = event.attributeDescriptor(forKeyword: AEKeyword(keySenderPIDAttr))
            .flatMap { descriptor -> String? in
                let pid = descriptor.int32Value
                guard pid > 0 else { return nil }
                var name = [CChar](repeating: 0, count: 256)
                guard proc_name(pid, &name, UInt32(name.count)) > 0 else { return nil }
                return String(cString: name)
            }
        let classified = QuitReason.classify(
            eventClass: event.eventClass,
            eventID: event.eventID,
            reason: reason,
            sender: sender)
        ZettyLog.lifecycle.log("quit: event from \(sender ?? "an unknown sender")")
        return classified
    }

    /// A restart / shutdown / logout kills every zmx session; snapshot what we
    /// can first and leave a manifest for the next launch. Never cancels the
    /// quit: `.terminateLater` buys a bounded window, then we always reply true
    /// — an app that stalls a shutdown is a bug met at the login window.
    func applicationShouldTerminate(_: NSApplication) -> NSApplication.TerminateReply {
        let reason = currentQuitReason()
        ZettyLog.lifecycle.log("quit: reason \(reason)")
        guard reason == .powerOff, appConfig.restartRecovery, terminalViewController != nil else {
            return .terminateNow
        }
        performPowerOffRecovery(killingSessions: false) {
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    /// Snapshots preserved panes' scrollback (off-main, within
    /// `RestartRecovery.shutdownBudget`), tallies harness sessions, writes the
    /// recovery manifest, optionally kills every zmx session (what a real
    /// power-off would do — for `zetty quit --simulate-restart`), then calls
    /// `completion` on main. `completion` ALWAYS runs, whatever failed.
    func performPowerOffRecovery(killingSessions: Bool, completion: @escaping () -> Void) {
        precondition(Thread.isMainThread)
        guard let tvc = terminalViewController else { completion(); return }
        // The manifest supersedes the checkpoint; no pass may race it.
        checkpointWriter?.stop()

        // Snapshot candidates: awake, non-scratch projects that preserve
        // sessions. A hibernated project's sessions are already gone; scratch
        // never preserves.
        var snapshotCandidates: [UUID] = []
        for project in tvc.workspace.projects where !project.isHibernated && !project.isScratch {
            guard resolvedSettings(for: project).preserveSessions else { continue }
            // A server pane has no zmx session to snapshot.
            snapshotCandidates += project.tabList.trees.flatMap {
                $0.layout.surfaces.filter { !$0.onServer }.map(\.id)
            }
        }
        // Tally candidates: every session owner (a plain-shell pane has no
        // scrollback to snapshot but can still resume its agent).
        let tally = RecoveryTally.gather(from: tvc, surfaces: tvc.sessionOwnerSurfaceIDs)
        let zmx = ZmxRunner.locate()
        let bootSession = BootSession.current()

        DispatchQueue.global(qos: .userInitiated).async {
            var snapshots: [UUID: String] = [:]
            if let zmx {
                snapshots = RestartRecoveryRunner.captureSnapshots(
                    for: snapshotCandidates, zmxPath: zmx, budget: RestartRecovery.shutdownBudget)
            } else {
                ZettyLog.lifecycle.log("snapshot: zmx not installed; manifest will carry resumes only")
            }
            let manifest = tally.manifest(
                snapshots: snapshots, lookedUp: tally.lookUpSessions(), now: Date(), bootSession: bootSession)
            _ = RestartRecoveryRunner.write(manifest)
            if killingSessions, let zmx {
                let sessions = ZmxRunner.listZettySessions(zmxPath: zmx)
                ZmxRunner.killAndWait(sessions: sessions, zmxPath: zmx)
            }
            DispatchQueue.main.async(execute: completion)
        }
    }

    func applicationWillTerminate(_: Notification) {
        // The server sees the app go now (calls fail at once), and the link
        // is never attached again mid-teardown.
        serverAppLink.apply(socket: nil)
        controlSocketServer?.stop()
        remoteServer?.stop()
        remoteMachinesClient?.stop()
        if appConfig.serveRemote || appConfig.showRemoteMachines { tailnet.stopBeforeQuit() }
        killScratchSessions()
        saveWorkspace()
        // A no-op when a quit that ends the sessions already discarded it, or
        // the power-off path stopped it to write the manifest.
        checkpointWriter?.writeFinalRecords()
        serverAgentFeed?.stop()
        terminalViewController?.agentCore = nil
        agentCore?.close()
    }

    /// The agent core over this app's zmx panes, its files where the app and
    /// zettyd keep them. Its status events reach the snapshot on main.
    private func openAgentCore(for target: CoreTarget) -> AgentCore? {
        let home = NSHomeDirectory()
        let serverState = ServerServiceRunner.serverDir.map { "\($0)/state" }
            ?? "\(home)/Library/Application Support/Zetty/server"
        let config = AgentCore.Config(
            home: home, handoffsDir: "\(home)/.zetty/handoffs",
            transfersDir: "\(home)/.zetty/transfers",
            appAccounts: appSupportDirectory.appendingPathComponent("agent-accounts.json").path,
            serverAccounts: "\(serverState)/accounts.json",
            // This app's own files, never the core's guess from $HOME: the
            // isolated test copy's home is CFFIXED_USER_HOME, not $HOME.
            configFile: configStore.fileURL.path,
            appSupport: appSupportDirectory.path)
        let host = {
            var host = ZmxPaneHost()
            host.window = WindowHost(core: { [weak self] in self?.agentCore }, window: { target.tvc?.view.window })
            return host
        }()
        do {
            let core = try AgentCore(config: config, host: { host.answer($0) }, onEvent: { event in
                let tvc = target.tvc
                switch event {
                case .agentStatus(let pane, _, _, _, _, let agent):
                    guard let id = UUID(uuidString: pane) else { return }
                    let change = AgentStateChange(pane: id, source: .zmx,
                                                  state: agent.flatMap(AgentState.init(core:)))
                    DispatchQueue.main.async { tvc?.agentStates.apply(change) }
                case .jobStarted(let pane, let job):
                    guard let id = UUID(uuidString: pane) else { return }
                    DispatchQueue.main.async { tvc?.agentJobStarted(id, kind: job) }
                case .jobFinished(let pane, let job, let finish, let message):
                    guard let id = UUID(uuidString: pane) else { return }
                    DispatchQueue.main.async {
                        tvc?.agentJobFinished(id, kind: job, finish: finish, message: message)
                    }
                case .hibernationFinished(let project, let outcome, let pane, let reason):
                    DispatchQueue.main.async {
                        tvc?.coreHibernationFinished(project, outcome: outcome, pane: pane, reason: reason)
                    }
                }
            }, onConfigEvent: { data in
                // The config file changed on disk (a hand edit, the CLI).
                guard case .configChanged(let snapshot)? = try? JSONDecoder().decode(ConfigEvent.self, from: data)
                else { return }
                DispatchQueue.main.async { target.app?.applyConfigSnapshot(snapshot) }
            })
            // Handoff briefs nobody read (their session took no turn, or hooks
            // are off) are a day old before they go.
            DispatchQueue.global(qos: .utility).async { _ = try? core.call(.sweepBriefs) }
            // A Codex is stopped by the core before any session of it ends.
            // Quitting asks from main (`killScratchSessions`): it waits.
            ZmxRunner.codexStopper = { sessions, together in
                _ = try? core.callWaiting(.teardown(panes: sessions.map { AgentCore.TeardownAsk(session: $0) },
                                             exits: false, together: together))
            }
            DispatchQueue.main.async { target.tvc?.refreshHandoffTargets() }
            return core
        } catch {
            ZettyLog.lifecycle.error("agent core: \(String(describing: error))")
            return nil
        }
    }

    /// zettyd's feed of server panes' agents runs while Server Panes is on.
    private func applyServerAgentFeed() {
        terminalViewController?.serverAgentSocket = appConfig.serverEnabled ? serverPanes.socket : nil
        terminalViewController?.makeServerScratch = appConfig.serverEnabled
            ? Self.serverScratchMaker(socket: serverPanes.socket, link: serverAppLink) : nil
        guard appConfig.serverEnabled else {
            serverAgentFeed?.stop()
            serverAgentFeed = nil
            serverUseReporter?.stop()
            serverUseReporter = nil
            terminalViewController?.serverOwnsHibernation = false
            terminalViewController?.onServerUse = nil
            return
        }
        // At every config change too: zettyd runs Server Projects' agent
        // features with the app's settings.
        handOverHibernation()
        if serverUseReporter == nil {
            let reporter = ServerUseReporter(socket: serverPanes.socket)
            serverUseReporter = reporter
            terminalViewController?.onServerUse = { [weak self] shown, used, periodic in
                reporter.report(onScreen: shown, used: used)
                if periodic { self?.handOverHibernation() }
            }
        }
        guard serverAgentFeed == nil else { return }
        serverAgentFeed = ServerAgentFeed(socket: serverPanes.socket, client: "zetty-app") { [weak self] update in
            DispatchQueue.main.async { self?.terminalViewController?.applyServerAgentUpdate(update) }
        }
    }

    /// Makes the app's scratch panes on zettyd, owned by this run's token
    /// (spec 2026-12-29: one the app made ends when the app quits). Only
    /// while the app link is attached: an owner with no claim is expired
    /// after the grace, so the pane would end under the app. Otherwise, or
    /// when zettyd refuses, nil: the app's own scratch, as with the server off.
    private static func serverScratchMaker(socket: String, link: ServerAppLinkRunner)
        -> @Sendable () -> (project: UUID, pane: UUID)? {
        { [weak link] in
            guard let link, link.isAttached else { return nil }
            do {
                let made = try ServerScratch.make(socket: socket, owner: link.owner,
                                                  timeout: TerminalViewController.serverRequestTimeout)
                guard let project = UUID(serverID: made.project), let pane = UUID(serverID: made.pane) else {
                    return nil
                }
                return (project, pane)
            } catch {
                ZettyLog.lifecycle.error("server: scratch made in the app instead: \(String(describing: error))")
                return nil
            }
        }
    }

    /// Hands Server Projects' hibernation to zettyd (`OwnHibernation`) with
    /// the settings it runs it by (`SetSettings`), off main. Again at each
    /// minute's pass and config change: a zettyd restarted since has
    /// forgotten both, and until it has them the app's core runs them.
    private func handOverHibernation() {
        guard appConfig.serverEnabled, !handingOverHibernation else { return }
        handingOverHibernation = true
        let socket = serverPanes.socket
        let values = [
            "hibernate-after": String(Int(appConfig.hibernateAfter.rounded())),
            "zetty-hibernate-handoffs": appConfig.hibernateHandoffs ? "true" : "false",
            "preserve-sessions": appConfig.preserveSessions ? "true" : "false",
        ]
        DispatchQueue.global(qos: .utility).async { [weak self] in
            var failure: Error?
            do {
                // A zettyd that reads the config file itself needs no copy.
                if try ServerHibernation.needsSettingsPush(socket: socket,
                                                           timeout: TerminalViewController.serverRequestTimeout) {
                    try ServerHibernation.setSettings(socket: socket, values: values,
                                                      timeout: TerminalViewController.serverRequestTimeout)
                }
                try ServerHibernation.ownHibernation(socket: socket,
                                                     timeout: TerminalViewController.serverRequestTimeout)
            } catch { failure = error }
            DispatchQueue.main.async {
                guard let self else { return }
                self.handingOverHibernation = false
                guard self.appConfig.serverEnabled, let tvc = self.terminalViewController else { return }
                if let failure {
                    // zettyd not up yet: the next pass tries again.
                    if tvc.serverOwnsHibernation {
                        ZettyLog.lifecycle.error("server: hibernation handover failed: \(failure)")
                    }
                    return
                }
                if !tvc.serverOwnsHibernation {
                    ZettyLog.lifecycle.log("server: zettyd runs Server Projects' hibernation")
                    tvc.serverOwnsHibernation = true
                }
            }
        }
    }

    /// Ends every scratch pane's zmx session, on EVERY quit path (this is the
    /// one choke point they all reach).
    ///
    /// Scratch is the host for an account sign-in — a throwaway pane carrying
    /// that account's environment — so a session of its own must never survive
    /// to be reattached by hand. That risk is why scratch was exempt from zmx
    /// altogether; killing here keeps the boundary while letting scratch panes
    /// have the session that makes closing them safe.
    private func killScratchSessions() {
        guard let zmx = ZmxRunner.locate(), let tvc = terminalViewController else { return }
        let sessions = tvc.workspace.projects.filter(\.isScratch)
            .flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) } }
            .map(SessionPersistence.sessionName(for:))
        guard !sessions.isEmpty else { return }
        // Synchronous: an async kill would race app termination.
        ZmxRunner.killAndWait(sessions: sessions, zmxPath: zmx)
    }

    // MARK: - Remote machines (Zetty's own Tailscale node)

    /// The machine's Zetty device, held by zettyd: every Other Macs
    /// connection goes through it. Watched only while serving or showing
    /// other Macs.
    private lazy var tailnet = Tailnet(socket: { [path = serverPanes.socket] in path }) { [weak self] state in
        self?.tailnetChanged(state)
    }

    /// zettyd runs while any of its users is on: its panes (`zetty-server`),
    /// or Other Macs (`zetty-serve`, `zetty-remote-machines`), which reach
    /// the tailnet only through it. The app link carries Other Macs callers
    /// as well as window verbs, so it follows the same rule.
    private func applyServerService() {
        let wanted = deviceWanted
        sharingForCallers.value = appConfig.serveRemote
        if serverAppLink.onIncoming == nil {
            let callers = remoteServerForCallers
            let sharing = sharingForCallers
            let machine = thisMachineName
            serverAppLink.onIncoming = { incoming, socket in
                Self.takeCaller(incoming, socket: socket, server: callers.value, sharing: sharing.value,
                                machine: machine)
            }
        }
        serverService.apply(enabled: wanted, socket: wanted ? serverPanes.socket : "",
                            serving: (server: appConfig.serverEnabled, app: appConfig.serveRemote))
        serverAppLink.apply(socket: wanted ? serverPanes.socket : nil)
        // zettyd serves its peers only what this Mac's settings say.
        servingSender.apply(socket: wanted ? serverPanes.socket : nil,
                            server: appConfig.serverEnabled, app: appConfig.serveRemote)
    }

    private lazy var servingSender: ServerServingSender = {
        let sender = ServerServingSender()
        // zettyd is up and has what this Mac serves: only now may the
        // app's old sign-in move to it.
        sender.onSent = { [weak self] socket in
            DispatchQueue.main.async { self?.adoptOldSignInOnce(socket: socket) }
        }
        return sender
    }()

    private var adoptionTried = false
    /// Why the old sign-in didn't move this launch (Settings shows it).
    private var adoptionNote: String?

    /// Moves the app's own Tailscale sign-in from before zettyd held the
    /// device to zettyd, once per launch, off main (the Keychain may ask).
    private func adoptOldSignInOnce(socket: String) {
        guard !adoptionTried else { return }
        adoptionTried = true
        let name = tailnetDeviceName
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let outcome = TailnetAdoptionRunner.run(socket: socket, name: name)
            DispatchQueue.main.async {
                guard let self else { return }
                switch outcome {
                case .nothing: return
                case .moved:
                    ZettyLog.remote.log("tailnet: the old sign-in moved to Zetty's server")
                    self.adoptionNote = nil
                case .movedLeavingOld(let note):
                    ZettyLog.remote.log("tailnet: the old sign-in moved to Zetty's server; \(note)")
                    self.adoptionNote = note
                case .kept(let why), .failed(let why):
                    ZettyLog.remote.error("tailnet: \(why)")
                    self.adoptionNote = why
                }
                self.settingsWindowController?.showAdoptionNote(self.adoptionNote)
            }
        }
    }

    /// An Other Macs caller zettyd took on the machine's device: taken, and
    /// served, or told this Mac isn't sharing. Off main (it blocks).
    nonisolated private static func takeCaller(_ incoming: ServerAppLink.Incoming, socket: String,
                                               server: RemoteServer?, sharing: Bool, machine: String) {
        let fd: Int32
        do {
            fd = try ServerRawStream.takeIncoming(socket: socket, id: incoming.id)
        } catch {
            ZettyLog.remote.log("server: caller \(incoming.id) not taken: \(String(describing: error))")
            return
        }
        let peer = incoming.peer.flatMap(TailscaleNode.parseServer)
        if let server {
            server.accept(fd: fd, address: incoming.address, peer: peer)
        } else {
            RemoteServer.refuse(fd: fd, reason: RemoteServing.callerRefusal(sharing: sharing, machine: machine))
        }
    }
    private let tailnetNotifier = TailnetNotifier()
    /// The node's latest state, on main (`.off` until it first starts).
    private var tailnetState: TailnetState = .off
    /// The same state and node for the control socket's queue, which must not
    /// `main.sync` for the remote feature (remote-machines.md).
    private let tailnetStateForSocket = LockedValue<TailnetState>(.off)
    private let tailnetForSocket = LockedBox<Tailnet>()
    /// Exists only while `zetty-serve` is on and the device runs.
    private var remoteServer: RemoteServer? {
        didSet { remoteServerForCallers.value = remoteServer }
    }
    /// The same server for the app link's queue, which takes Other Macs
    /// callers off main.
    private let remoteServerForCallers = LockedBox<RemoteServer>()
    /// `zetty-serve` for the same queue: a caller with no server yet hears
    /// this Mac is starting, not that it isn't sharing.
    private let sharingForCallers = LockedValue<Bool>(false)
    /// Exists only while `zetty-remote-machines` is on.
    private var remoteMachinesClient: RemoteMachinesClient? {
        didSet { relayClient.value = remoteMachinesClient }
    }
    /// The same client for the control socket's queue, which must never
    /// wait on main.
    private let relayClient = LockedBox<RemoteMachinesClient>()
    /// This Zetty's identity among the user's Macs, sent in every hello.
    private lazy var machineID = RemoteMachineID.loadOrCreate(
        at: URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".zetty/machine-id"),
        hardware: MacHardware.uuid)

    private var thisMachineName: String { Host.current().localizedName ?? "Mac" }
    private var zettyVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? ""
    }

    /// Per Mac (never the config file, which people sync between Macs).
    private static let tailnetDeviceNameKey = "ZettyTailnetDeviceName"

    /// The device name this Zetty asks Tailscale for (`zetty-…`).
    var tailnetDeviceName: String {
        UserDefaults.standard.string(forKey: Self.tailnetDeviceNameKey)
            .flatMap { ZettyDeviceName.isZetty($0) ? $0 : nil }
            ?? ZettyDeviceName.defaultName(hostName: thisMachineName)
    }

    /// Settings' rename: always `zetty-…`; input with nothing usable keeps
    /// the current name.
    func renameTailnetDevice(_ input: String) -> String {
        let name = ZettyDeviceName.normalized(input, keeping: tailnetDeviceName)
        UserDefaults.standard.set(name, forKey: Self.tailnetDeviceNameKey)
        tailnet.rename(name)
        return name
    }

    /// Starts or stops everything the two remote keys control. Safe to call
    /// repeatedly: launch, every config reload, every Settings toggle.
    /// The Mac's one Zetty device: zettyd runs and the app shows its sign-in.
    private var deviceWanted: Bool {
        RemoteServing.deviceWanted(server: appConfig.serverEnabled, serve: appConfig.serveRemote,
                                   showMachines: appConfig.showRemoteMachines)
    }

    func applyRemoteConfig() {
        if deviceWanted {
            tailnet.start(hostname: tailnetDeviceName)
            deleteOldPairingKeyOnce()
        } else {
            tailnet.stop()
        }
        syncRemoteServer()
        syncRemoteMachinesClient()
    }

    /// Settings' Sign In… and the sign-in notification: opens the page
    /// Tailscale sends for this request, never a cached one that may have
    /// expired.
    func signInToTailscale() {
        guard case .needsLogin = tailnetState else { return }
        tailnet.login { NSWorkspace.shared.open($0) }
    }

    /// Settings' Show QR Code…: the page Tailscale sends back, as a code to
    /// scan with a phone. The browser instead if no code can be made.
    func showTailscaleSignInCode() {
        guard case .needsLogin = tailnetState else { return }
        tailnet.login { [weak self] url in
            guard let modules = QRCode.modules(for: url.absoluteString) else {
                NSWorkspace.shared.open(url)
                return
            }
            self?.settingsWindowController?.presentSignInCode(url: url, modules: modules)
        }
    }

    /// `zetty remote sign-in`, off main (it waits for Tailscale's page): a
    /// fresh page and its QR code, or why there's nothing to sign in.
    func remoteSignInResponse() -> ControlResponse {
        let state = tailnetStateForSocket.value
        switch state {
        case .off:
            return .error("Zetty isn't on Tailscale: turn on zetty-remote-machines, zetty-serve "
                          + "or zetty-server (Settings → Remote)")
        case .starting: return .error("Zetty is still connecting to Tailscale: try again in a moment")
        case .failed(let message): return .error(message)
        case .needsApproval: return .signIn(.init(state: .needsApproval))
        case .running(let status):
            return .signIn(.init(state: .signedIn, account: status.loginName, device: status.me?.hostName))
        case .needsLogin:
            let page = SignInPage()
            // Tailnet.login hops to its own queue; no main hop needed.
            guard let node = tailnetForSocket.value else {
                return .error("Zetty isn't on Tailscale: turn on zetty-remote-machines, zetty-serve "
                              + "or zetty-server (Settings → Remote)")
            }
            node.login { page.deliver($0) }
            guard let url = page.wait(seconds: 10) else {
                return .error("Tailscale didn't send a sign-in page: try again, "
                              + "or use Sign In… in Settings → Remote")
            }
            let text = url.absoluteString
            return .signIn(.init(state: .needsSignIn, url: text, qr: QRCode.modules(for: text).map(QRCode.rows)))
        }
    }

    private var deletedOldPairingKey = false

    /// The pairing key from before 0.1.62 is no longer used: its Keychain
    /// item goes, off main and without a prompt.
    private func deleteOldPairingKeyOnce() {
        guard !deletedOldPairingKey else { return }
        deletedOldPairingKey = true
        let home = NSHomeDirectory()
        DispatchQueue.global(qos: .utility).async { TailnetStateStore.deleteOldPairingKey(home: home) }
    }

    private func tailnetChanged(_ state: TailnetState) {
        tailnetState = state
        tailnetStateForSocket.value = state
        ZettyLog.remote.log("tailnet: \(state.logDescription)")
        tailnetNotifier.note(state)
        syncRemoteServer()
        remoteMachinesClient?.update(state)
        settingsWindowController?.showTailnetState(state)
    }

    /// Other Macs' apps (Other Macs) and other machines' servers (7n), as
    /// the sidebar shows them: one row per machine (`MachineListing`).
    private var appMachines: [RemoteMachine] = []
    private var serverMachines: [RemoteMachine] = [] {
        didSet { serverNames.value = serverMachines.map(\.name) }
    }
    /// The server rows' names, for `remote run`'s `--server` hint off main.
    private let serverNames = LockedValue<[String]>([])
    private lazy var serverPeersWatcher = ServerPeersWatcher { [weak self] in
        self?.serverMachines = $0
        self?.showRemoteMachines()
    }

    private func showRemoteMachines() {
        terminalViewController?.setRemoteMachines(
            MachineListing.oneRowPerMachine(app: appMachines, servers: serverMachines))
    }

    /// Other machines' servers show while `zetty-server` is on: tailnet
    /// peers with `zetty-remote-machines` on too (7n), SSH servers when
    /// `zetty-server-ssh-hosts` names any (7p).
    private func syncServerPeers() {
        let hosts = appConfig.serverSSHHosts
        let on = appConfig.serverEnabled && (appConfig.showRemoteMachines || !hosts.isEmpty)
        serverPeersWatcher.apply(socket: on ? serverPanes.socket : nil,
                                 tailnet: appConfig.showRemoteMachines, sshHosts: hosts)
    }

    /// Mirrors the other Macs while `zetty-remote-machines` is on.
    private func syncRemoteMachinesClient() {
        guard appConfig.showRemoteMachines else {
            remoteMachinesClient?.stop()
            remoteMachinesClient = nil
            appMachines = []
            showRemoteMachines()
            return
        }
        guard remoteMachinesClient == nil else { return }
        let zettyDir = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".zetty", isDirectory: true)
        // The cache from before 0.1.62 keys Macs by their old Tailscale
        // devices, which never come back: start a fresh one.
        try? FileManager.default.removeItem(at: zettyDir.appendingPathComponent("remote-machines.json"))
        let client = RemoteMachinesClient(
            cache: RemoteMachineCache(url: zettyDir.appendingPathComponent("remote-machines-v2.json")),
            machineName: thisMachineName, zettyVersion: zettyVersion, machineID: machineID, tailnet: tailnet,
            onChange: { [weak self] in
                self?.appMachines = $0
                self?.showRemoteMachines()
            })
        remoteMachinesClient = client
        client.update(tailnetState)
    }

    /// Serves the callers zettyd hands over while the device runs, or stops
    /// serving.
    private func syncRemoteServer() {
        guard appConfig.serveRemote, let tvc = terminalViewController, let me = tailnetState.status?.me else {
            remoteServer?.stop()
            remoteServer = nil
            terminalViewController?.onSnapshotChanged = nil
            terminalViewController?.remoteSizeHandoff.onLocalTakeover = nil
            terminalViewController?.isSessionViewedRemotely = nil
            return
        }
        if remoteServer == nil {
            let host = RemoteTerminalHost(viewController: tvc, machineName: thisMachineName)
            let socketBox = controlSocketForRemote
            let server = RemoteServer(machineName: thisMachineName, zettyVersion: zettyVersion, machineID: machineID,
                                      terminalHost: host,
                                      controlHost: { request, done in
                                          guard let socket = socketBox.value else {
                                              // Before the socket starts, or after it stops.
                                              return done(.error("Zetty isn't ready for commands yet (starting or quitting); try again"))
                                          }
                                          socket.perform(request, completion: done)
                                      })
            remoteServer = server
            tvc.onSnapshotChanged = { [weak server] in server?.publish($0) }
            tvc.remoteSizeHandoff.onLocalTakeover = { [weak server] in server?.localTookSize(session: $0) }
            // No zmx move under another Mac's eyes.
            tvc.isSessionViewedRemotely = { [weak server] in server?.isServing(session: $0) ?? false }
            server.publish(tvc.statusSnapshot())
        }
        remoteServer?.serve(me: me)
    }

    /// A `zetty attach` relay's connection, dialled through the node: only
    /// to an online Mac's current address. Runs off main, so it reaches the
    /// node only through `relayClient` (never the main-only `tailnet`).
    private func connectRelay(to address: String) -> Result<Int32, RemoteConnectFailure> {
        guard TailnetAddress.isAllowed(address) else {
            return .failure(.refused("\(address) isn't on your tailnet, so Zetty won't connect to it"))
        }
        guard let client = relayClient.value else {
            return .failure(.refused("Other Macs is off in this Zetty"))
        }
        guard client.isOnlineAddress(address) else {
            ZettyLog.remote.log("relay: \(address) isn't an online Mac's address now")
            return .failure(.unreachable(address))
        }
        switch client.dialForRelay(address) {
        case .success(let fd):
            return .success(fd)
        case .failure(let error):
            ZettyLog.remote.log("relay: dialling \(address) failed: \(error.message)")
            return .failure(.unreachable(address))
        }
    }

    /// `zetty remote run`: `request` run on another Mac, dialled through the
    /// node like a relay (`relayClient`, never the main-only `tailnet`).
    /// Off main: on the control socket's remote queue, or `RemoteEditSender`'s
    /// queue for the window's edits; it reads only the lock-guarded `relayClient`.
    nonisolated private func runRemoteCommand(machine query: String, request: ControlRequest,
                                  hello: RemoteHello) -> ControlResponse {
        let (outcome, name) = remoteCommandOutcome(machine: query, request: request, hello: hello)
        return outcome.response(machineName: name)
    }

    /// `runRemoteCommand`'s outcome before it is told to a CLI, with the
    /// Mac's name: `zetty move` must tell a command that may have run there
    /// from one that certainly did not.
    nonisolated func remoteCommandOutcome(machine query: String, request: ControlRequest,
                                          hello: RemoteHello) -> (RemoteCommandOutcome, String) {
        guard let client = relayClient.value else {
            return (.notRun(RemoteRunPolicy.serverHint(for: query, servers: serverNames.value)
                ?? "Other Macs is off in this Zetty: turn on zetty-remote-machines"), query)
        }
        let target: RemoteRunTarget
        switch client.commandTarget(matching: query, servers: serverNames.value) {
        case .success(let found): target = found
        case .failure(let refusal): return (.notRun(refusal.message), query)
        }
        let fd: Int32
        switch client.dialForRelay(target.address) {
        case .success(let dialled): fd = dialled
        case .failure(let error):
            ZettyLog.remote.log("run: dialling \(target.name) failed: \(error.message)")
            return (.notRun("can't reach \(target.name) (\(error.message)); the command did not run"), target.name)
        }
        defer { Darwin.close(fd) }
        RemoteProtocol.configureLink(fd)
        let answer = ProjectMove.answerLimit(for: request, otherwise: RemoteCommandExchange.answerTimeout)
        return (RemoteCommandExchange.run(fd: fd, hello: hello, request: request, machineName: target.name,
                                          answerTimeout: answer), target.name)
    }

    // MARK: - Control socket (Zetty CLI)

    private var controlSocketServer: ControlSocketServer? {
        didSet { controlSocketForRemote.value = controlSocketServer }
    }
    /// The control socket for `RemoteServer`'s queue, which runs another
    /// Mac's `remote run` command through it (never the main-only property).
    private let controlSocketForRemote = LockedBox<ControlSocketServer>()
    /// This Mac's hello for a move's `move-in` to the other Mac, read off main.
    let moveHello = LockedValue<RemoteHello?>(nil)

    /// Hosts `~/.zetty/zetty.sock` for the `zetty` CLI: status snapshot,
    /// input injection (`send`), and config reload.
    ///
    /// The server invokes this handler on its own socket queue. Fast verbs
    /// hop to main (they read UI/workspace state); `capture`'s blocking
    /// `zmx history` subprocess and `quit --kill-sessions`' kill-wait run
    /// off-main so a slow/hung zmx can't freeze the UI.
    private func startControlSocket() {
        tailnetForSocket.value = tailnet
        let server = ControlSocketServer { [weak self] request in
            guard let self else { return .error("Zetty is shutting down") }
            // Taken here, off-main, before any of the paths below reaches
            // `cliRefusal`. The socket queue is serial, so the reading belongs
            // to this request alone until it is cleared.
            if request.takesForegroundReading {
                let panes = DispatchQueue.main.sync { self.terminalViewController?.panesForBusyRead() }
                let reading = Self.readForegroundForRequest(
                    panes: panes ?? (zmx: [], server: []), core: self.agentCore,
                    serverSocket: self.appConfig.serverEnabled ? self.serverPanes.socket : nil)
                DispatchQueue.main.sync { self.terminalViewController?.cliForegroundReading = reading }
            }
            // Cleared ASYNC: a `quit` has already queued the terminate, and
            // `applicationWillTerminate` stops this server with a sync onto
            // the socket queue, so a sync back onto main here deadlocks the
            // app. Main is serial, so the clear still lands before the next
            // request reads it.
            defer {
                if request.takesForegroundReading {
                    DispatchQueue.main.async { self.terminalViewController?.cliForegroundReading = nil }
                }
            }
            switch request {
            case .handoffAgent(let target, let to, let asking, let force, let cancel):
                // Resolved on main; asked HERE, off it: the core or zettyd
                // types the request before answering, so a draft in the box
                // is the caller's error rather than a dialog it never sees.
                return Self.runCLIAgentJob(.handoff, target: target, cancel: cancel, to: to, tvc: {
                    self.terminalViewController
                }) { route, pane in
                    let answer = TerminalViewController.requestHandoff(route, to: to, asking: asking,
                                                                       force: force, cancel: cancel)
                    switch answer {
                    case .started: return (answer, .ok)
                    case .asked(let prompt): return (answer, .text(prompt))
                    case .cancelled(let waiting):
                        return (answer, waiting ? .ok
                            : .error("pane \(pane) has no handoff waiting on its brief"))
                    case .refused(let message): return (answer, .error(message))
                    case .declined:
                        return (answer, .error(
                            "the agent in pane \(pane) is running a turn — pass --force to interrupt it and hand off"))
                    }
                }
            case .hibernateProject(let name, let force, let handoff, let asker):
                // Started on main; the core asked HERE, off it: a `--self`
                // pane waits on its answer to know whether to compact itself.
                let prepared = DispatchQueue.main.sync { () -> Result<HibernationTicket?, ControlError> in
                    guard let tvc = self.terminalViewController else {
                        return .failure(.protocolError("Zetty is still starting up"))
                    }
                    return tvc.hibernateProjectNamed(name, force: force, handoff: handoff, asker: asker)
                }
                switch prepared {
                case .failure(let error): return .error(error.localizedDescription)
                case .success(nil): return asker == nil ? .ok : .text(SelfCompaction.none.rawValue)
                case .success(let ticket?):
                    let reply = ticket.ask()
                    DispatchQueue.main.async { self.terminalViewController?.hibernationAnswered(ticket.projectID, reply) }
                    switch reply {
                    case .hibernating(let compactSelf):
                        return asker == nil ? .ok : .text((compactSelf ? SelfCompaction.compact : .none).rawValue)
                    case .refused(let message), .error(let message): return .error(message)
                    default: return .error("the agent core gave no answer")
                    }
                }
            case .restartAgent(let target, let force):
                // Covered on main; asked HERE, off it (zettyd is a socket away).
                return Self.runCLIAgentJob(.restart, target: target, tvc: { self.terminalViewController }) { route, pane in
                    let answer = TerminalViewController.requestRestart(route, force: force, keepingInput: !force)
                    switch answer {
                    case .started, .asked, .cancelled: return (answer, .ok)
                    case .refused(let message): return (answer, .error(message))
                    case .declined: return (answer, .error(BusyPaneGate.agentMidTurn(pane: pane)))
                    }
                }
            case .zmxMigrate(let pane, let force):
                // Decided on main from a fresh probe taken off it; the answer
                // comes before the panes move. Waited for HERE, off main.
                let answer = ZmxMigrationAnswer()
                let done = DispatchSemaphore(value: 0)
                DispatchQueue.main.async {
                    guard let tvc = self.terminalViewController else {
                        answer.result = .failure(.protocolError("Zetty is still starting up"))
                        done.signal()
                        return
                    }
                    tvc.requestZmxMigration(pane: pane, force: force) { result in
                        answer.result = result
                        done.signal()
                    }
                }
                guard done.wait(timeout: .now() + 60) == .success, let result = answer.result else {
                    return .error("zmx migrate timed out reading the panes; try again")
                }
                switch result {
                case .failure(let error): return .error(error.localizedDescription)
                case .success(let report): return .zmxMigration(report)
                }
            case .serverMigrate(let pane, let project, let force, let dryRun, let asker):
                // Started on main, the server waited for off it; the answer
                // comes before the panes move. Waited for HERE, off main.
                let answer = ServerMigrationAnswer()
                let done = DispatchSemaphore(value: 0)
                DispatchQueue.main.async {
                    self.requestServerMigration(pane: pane, project: project, force: force, dryRun: dryRun,
                                                asker: asker) { result in
                        answer.result = result
                        done.signal()
                    }
                }
                let wait = ServerMigration.serverStartWait + 30
                guard done.wait(timeout: .now() + wait) == .success, let result = answer.result else {
                    return .error("migrate took longer than \(Int(wait)) s to answer; run zetty status to see where it got")
                }
                switch result {
                case .failure(let error): return .error(error.localizedDescription)
                case .success(let report): return .serverMigration(report)
                }
            case .moveProject, .moveResume, .moveIn:
                // Answered by the socket's move runner, off this serial queue.
                return .error("Zetty is still starting up")
            case .capture(let target, let lines):
                let resolved = DispatchQueue.main.sync { () -> Result<TerminalViewController.CaptureSource, ControlError> in
                    guard let tvc = self.terminalViewController else {
                        return .failure(.protocolError("Zetty is still starting up"))
                    }
                    return tvc.captureSource(target: target)
                }
                switch resolved {
                case .failure(let error):
                    return .error(error.localizedDescription)
                case .success(let source):
                    let read = source.read ?? { ZmxRunner.history(session: source.session, zmxPath: source.zmxPath) }
                    guard let history = read() else {
                        return .error(
                            "no captured output — pane \(source.paneID) has no preserved session (preserve-sessions off?)"
                        )
                    }
                    let allLines = history.split(separator: "\n", omittingEmptySubsequences: false)
                    let tail = lines.map { Array(allLines.suffix(max(0, $0))) } ?? Array(allLines)
                    return .text(tail.joined(separator: "\n"))
                }
            case .quit(let killSessions, let simulateRestart, let force, let simulatePowerLoss):
                // Refuse first when the quit would end busy panes: scratch
                // sessions always die with the app, and so does every pane
                // whose project does not preserve sessions.
                let refusal = DispatchQueue.main.sync { () -> String? in
                    guard let tvc = self.terminalViewController else { return nil }
                    let ending = tvc.workspace.projects.filter { project in
                        !project.isHibernated && (killSessions || simulateRestart || simulatePowerLoss || project.isScratch
                            || !self.resolvedSettings(for: project).preserveSessions)
                    }.flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) } }
                    return tvc.cliRefusal(closing: ending, force: force)
                }
                if let refusal { return .error(refusal) }
                // Respond first; the shared helpers perform any kill-wait
                // off-main, then terminate without displaying a GUI prompt.
                DispatchQueue.main.async {
                    if simulateRestart {
                        // The manifest is written before the sessions die, exactly
                        // like a real power-off; the terminate that follows carries
                        // no Apple Event, so it classifies as ordinary and doesn't
                        // write a second manifest.
                        self.performPowerOffRecovery(killingSessions: true) { NSApp.terminate(nil) }
                    } else if simulatePowerLoss {
                        self.simulatePowerLoss()
                    } else {
                        self.requestApplicationTermination(killingSessions: killSessions)
                    }
                }
                return .ok
            case .cloneProject(let project, let name, let focus):
                // Plan on main (workspace state), copy on this socket queue (cp can be
                // slow on a non-APFS fallback), register on main.
                let planned = DispatchQueue.main.sync { () -> Result<ClonePlan, ControlError> in
                    guard let tvc = self.terminalViewController else {
                        return .failure(.protocolError("Zetty is still starting up"))
                    }
                    return tvc.planClone(projectName: project, cloneName: name)
                }
                switch planned {
                case .failure(let error):
                    return .error(error.localizedDescription)
                case .success(let plan):
                    // Spinner row under the source while the copy runs on this
                    // socket queue (mirrors the GUI clone's feedback).
                    let pendingToken = DispatchQueue.main.sync {
                        self.terminalViewController?.beginPendingClone(plan: plan)
                    }
                    let cloneResult = CloneRunner.clone(plan)
                    return DispatchQueue.main.sync {
                        guard let tvc = self.terminalViewController else {
                            return .error("Zetty is shutting down")
                        }
                        if let pendingToken { tvc.endPendingClone(pendingToken) }
                        switch cloneResult {
                        case .failure(let failure):
                            return .error(failure.message)
                        case .success(let outcome):
                            switch tvc.registerClone(plan: plan, outcome: outcome, focus: focus) {
                            case .success(let pane): return .pane(pane)
                            case .failure(let error): return .error(error.localizedDescription)
                            }
                        }
                    }
                }
            case .removeProject(let name, let fetch, let discard, let force):
                // Plan on main (workspace state); a clone's git probe/fetch-back
                // runs on this socket queue so a slow `git fetch` can't beachball
                // the app; the actual removal happens back on main.
                let planned = DispatchQueue.main.sync { () -> Result<TerminalViewController.RemoveProjectPlan, ControlError> in
                    guard let tvc = self.terminalViewController else {
                        return .failure(.protocolError("Zetty is still starting up"))
                    }
                    return .success(tvc.planRemoveProject(name: name, fetch: fetch, discard: discard,
                                                          force: force))
                }
                switch planned {
                case .failure(let error):
                    return .error(error.localizedDescription)
                case .success(.failed(let message)):
                    return .error(message)
                case .success(.completed):
                    return .ok
                case .success(.clonePending(let cloneID, let cloneRoot, let sourceRoot)):
                    // No dialogs on the CLI — unsaved work demands an explicit flag.
                    let state = CloneRunner.probeWorkState(cloneRoot: cloneRoot, sourceRoot: sourceRoot)
                    if state != .clean && !fetch && !discard {
                        return .error(
                            "clone has unsaved work — pass --fetch to land its branch in the"
                            + " original first, or --discard to delete anyway")
                    }
                    if fetch {
                        guard let branch = CloneRunner.currentBranch(in: cloneRoot) else {
                            return .error(
                                "fetch-back failed — the clone has no current branch"
                                + " (detached HEAD?); nothing was deleted")
                        }
                        if let error = CloneRunner.fetchBack(sourceRoot: sourceRoot, clonePath: cloneRoot,
                                                             branch: branch) {
                            return .error("fetch-back failed — nothing was deleted: \(error)")
                        }
                    }
                    return DispatchQueue.main.sync {
                        guard let tvc = self.terminalViewController else {
                            return .error("Zetty is shutting down")
                        }
                        if let message = tvc.completeRemoveClone(cloneID: cloneID, cloneRoot: cloneRoot) {
                            return .error(message)
                        }
                        return .ok
                    }
                }
            case .accounts(let probe):
                // Slow: --probe starts one process per account. Reads the model
                // on main, then does the probing here on the socket queue.
                let accounts = DispatchQueue.main.sync { self.agentAccounts.accounts }
                let home = NSHomeDirectory()
                let rows = accounts.map { account -> AccountsSnapshot.Account in
                    let status = probe ? AgentAuthRunner.probe(account: account, home: home) : nil
                    return AccountsSnapshot.Account(
                        id: account.id,
                        name: account.name,
                        directory: account.directory,
                        agent: account.agentID,
                        // A fresh probe wins; otherwise show what sign-in recorded.
                        email: status?.email ?? account.lastKnownEmail,
                        orgName: status?.orgName ?? account.lastKnownOrg,
                        loggedIn: status?.loggedIn)
                }
                return .accounts(AccountsSnapshot(
                    accounts: rows,
                    defaultDirectory: AgentAccountSupport
                        .agentHomeDirectory(agentID: AgentAccountSupport.defaultAgentID, home: home)
                        .map { AgentAccountSupport.abbreviate($0, home: home) }))
            case .updateClone(let name), .mergeClone(let name), .pushClone(let name):
                // Slow verbs: plan on main, run git off it. Merge and push are
                // the runners the sidebar's Merge to Source… uses, with their
                // refusals and their abort-on-conflict.
                let planned = DispatchQueue.main.sync { () -> TerminalViewController.UpdateClonePlan in
                    guard let tvc = self.terminalViewController else {
                        return .failed("Zetty is still starting up")
                    }
                    return tvc.planUpdateClone(name: name)
                }
                let cloneRoot: String, sourceRoot: String
                switch planned {
                case .failed(let message):
                    return .error(message)
                case .ready(let clone, let source):
                    (cloneRoot, sourceRoot) = (clone, source)
                }
                func conflictsInClone(_ files: [String], then next: String) -> ControlResponse {
                    .error("merge conflicts left in the clone — resolve them there, then \(next). "
                        + "Conflicting files:\n" + files.joined(separator: "\n"))
                }
                switch request {
                case .mergeClone:
                    switch CloneRunner.mergeUpdates(cloneRoot: cloneRoot, sourceRoot: sourceRoot) {
                    case .merged(let summary): return .text("merged into the source: \(summary)")
                    case .syncConflicts(let files): return conflictsInClone(files, then: "commit")
                    case .sourceConflict(let files):
                        return .error("merging into the source conflicted and was aborted — the source "
                            + "is untouched. Conflicting files:\n" + files.joined(separator: "\n"))
                    case .refused(let message), .failed(let message): return .error(message)
                    }
                case .pushClone:
                    switch CloneRunner.pushBranch(cloneRoot: cloneRoot, sourceRoot: sourceRoot) {
                    case .pushed(let summary): return .text("pushed: \(summary)")
                    case .syncConflicts(let files): return conflictsInClone(files, then: "commit")
                    case .refused(let message), .failed(let message): return .error(message)
                    }
                default:
                    switch CloneRunner.updateFromSource(cloneRoot: cloneRoot, sourceRoot: sourceRoot) {
                    case .updated(let summary): return .text(summary)
                    case .upToDate: return .text("already up to date with the source")
                    case .conflicts(let files): return conflictsInClone(files, then: "commit and PR")
                    case .refused(let message), .failed(let message): return .error(message)
                    }
                }
            case .scratch(let focus):
                // zettyd makes it when the server is on, asked here, off main.
                let make = DispatchQueue.main.sync { self.terminalViewController?.makeServerScratch }
                let made = make?()
                return DispatchQueue.main.sync {
                    guard let tvc = self.terminalViewController else { return .error("Zetty is still starting up") }
                    return .pane(tvc.newScratchTerminal(focus: focus, onServer: made))
                }
            default:
                return DispatchQueue.main.sync {
                    // Nothing on this path may raise a modal: it would hold
                    // the socket, and every zetty command, until clicked.
                    let tvc = self.terminalViewController
                    tvc?.isServingControlRequest = true
                    defer { tvc?.isServingControlRequest = false }
                    return self.handleOnMain(request)
                }
            }
        }
        server.remoteConnector = { [weak self] address in
            self?.connectRelay(to: address) ?? .failure(.refused("Zetty is shutting down"))
        }
        server.signInResponder = { [weak self] in
            self?.remoteSignInResponse() ?? .error("Zetty is shutting down")
        }
        // Read on main now: the runner runs off main.
        let hello = RemoteHello(machine: thisMachineName, zettyVersion: zettyVersion,
                                protocolVersion: RemoteProtocol.version, machineID: machineID,
                                features: RemoteFeature.all, command: true)
        moveHello.value = hello
        server.moveRunner = { [weak self] request, reply in
            guard let self else { return reply(.error("Zetty is shutting down")) }
            self.runMoveRequest(request, reply: reply)
        }
        server.remoteRunner = { @Sendable [weak self] machine, request in
            self?.runRemoteCommand(machine: machine, request: request, hello: hello)
                ?? .error("Zetty is shutting down")
        }
        // The window's edits of another Mac's project go the same way
        // (phase 4), one at a time per Mac on `RemoteEditSender`'s queues.
        terminalViewController?.remoteCommandRunner = RemoteEditSender.Runner { [weak self] machine, request in
            self?.runRemoteCommand(machine: machine, request: request, hello: hello)
                ?? .error("Zetty is shutting down")
        }
        server.start()
        controlSocketServer = server
    }

    /// A CLI restart or handoff: the pane resolved (and covered) on main,
    /// `ask` run here off it with the pane's short id, and its answer told
    /// back to main, where a job that did not start uncovers the pane.
    private static func runCLIAgentJob(
        _ job: AgentJob, target: PaneSelector, cancel: Bool = false, to name: String? = nil,
        tvc: @escaping () -> TerminalViewController?,
        ask: (AgentJobRoute, String) -> (AgentJobAnswer, ControlResponse)
    ) -> ControlResponse {
        let prepared = DispatchQueue.main.sync { () -> Result<(UUID, AgentJobRoute), ControlError> in
            guard let tvc = tvc() else { return .failure(.protocolError("Zetty is still starting up")) }
            return tvc.prepareCLIAgentJob(target: target, job, cancel: cancel)
        }
        switch prepared {
        case .failure(let error): return .error(error.localizedDescription)
        case .success(let (id, route)):
            let (answer, response) = ask(route, SessionPersistence.shortID(for: id))
            DispatchQueue.main.async { tvc()?.agentJobAnswered(id, job, answer, to: name) }
            return response
        }
    }

    /// What runs in front of every pane right now, for one request that may
    /// end busy panes: a zmx pane's from the agent core (one `zmx list` and
    /// one `ps`, each bounded; the table itself if the core is not open), a
    /// server pane's from zettyd's `Busy`. Keyed by session name, "" for a
    /// shell. Either half unreadable — no `ps`, no core answer, server panes
    /// and no server to ask — makes the reading `.failed`: busy cannot be
    /// known (`BusyPaneGate.reading`).
    static func readForegroundForRequest(panes: (zmx: [UUID], server: [UUID]), core: AgentCore?,
                                                 serverSocket: String?) -> BusyPaneGate.Reading? {
        var zmxPart = BusyPaneGate.ReadingPart.nothing
        var detached: Set<String> = []
        // Server panes' pids come from their holders, so the table is read
        // for them with no zmx too; only the zmx part needs zmx.
        let zmx = ZmxRunner.locate()
        let pids = ZmxRunner.sessionPIDs(zmxPath: zmx, timeout: foregroundReadTimeout)
        if zmx != nil || !pids.isEmpty {
            if let ps = ZmxRunner.psSnapshot(timeout: foregroundReadTimeout) {
                ZmxPaneHost.share(ps: ps)
                if zmx != nil { zmxPart = zmxCommands(panes.zmx, pids: pids, ps: ps, core: core) }
                // The quiet-pane rule (`BusyPaneGate.handsOffQuietly`) reads
                // each pane's detached work from this table.
                detached = ForegroundProcess.detachedWork(forSessionPIDs: pids, psOutput: ps)
            } else if zmx != nil {
                zmxPart = .unreadable
            }
        }
        var serverPart = BusyPaneGate.ReadingPart.nothing
        if !panes.server.isEmpty {
            if let socket = serverSocket, let busy = serverBusy(panes.server, socket: socket) {
                var commands: [String: String] = [:]
                for id in panes.server { commands[SessionPersistence.sessionName(for: id)] = "" }
                for (short, command) in busy { commands[SessionPersistence.namePrefix + short] = command }
                serverPart = .read(commands)
            } else {
                serverPart = .unreadable
            }
        }
        return BusyPaneGate.reading(zmx: zmxPart, server: serverPart, detached: detached)
    }

    /// The zmx panes' fronts from the core's `busy`, or straight from the
    /// table when the core is not open.
    private static func zmxCommands(_ panes: [UUID], pids: [String: Int32], ps: String,
                                    core: AgentCore?) -> BusyPaneGate.ReadingPart {
        guard let core else { return .read(ForegroundProcess.commands(forSessionPIDs: pids, psOutput: ps)) }
        var commands: [String: String] = [:]
        var asks: [AgentCore.BusyAsk] = []
        for id in panes {
            let name = SessionPersistence.sessionName(for: id)
            guard let pid = pids[name] else { continue }
            asks.append(.init(pane: id.uuidString, sessionPid: pid))
            commands[name] = ""
        }
        guard case .busyPanes(let busy)? = try? core.call(.busy(panes: asks, hibernating: false)) else {
            return .unreadable
        }
        for pane in busy { commands[SessionPersistence.namePrefix + pane.pane] = pane.command }
        return .read(commands)
    }

    /// zettyd's busy server panes among `panes`: short id → command; nil
    /// when it cannot be asked.
    private static func serverBusy(_ panes: [UUID], socket: String) -> [(String, String)]? {
        guard let conn = try? ServerConnection(socket: socket, client: "zetty-app", timeout: foregroundReadTimeout * 2),
              let reply = try? conn.request(["type": "busy", "panes": panes.map(\.serverID),
                                             "hibernating": false]),
              reply["type"] as? String == "busy_panes",
              let busy = reply["busy"] as? [[String: Any]] else { return nil }
        return busy.compactMap { b in
            guard let pane = b["pane"] as? String, let command = b["command"] as? String else { return nil }
            return (String(pane.prefix(8)), command)
        }
    }

    /// Seconds each of `readForegroundForRequest`'s two calls may take.
    private static let foregroundReadTimeout: TimeInterval = 3

    private func handleOnMain(_ request: ControlRequest) -> ControlResponse {
        guard let tvc = terminalViewController else {
            return .error("Zetty is still starting up")
        }
        switch request {
        case .status:
            return .status(tvc.statusSnapshot())
        case .reload:
            self.reloadConfiguration(nil)
            return .ok
        case .config(let command):
            return handleConfigCommand(command)
        case .remoteList:
            var report = tvc.remoteReport(listing: remoteMachinesClient != nil,
                                          serving: appConfig.serveRemote && remoteServer != nil)
            report.problem = deviceWanted ? RemoteServing.problem(tailnetState) : nil
            return .remote(report)
        case .remoteOpen(let machine, let project):
            guard remoteMachinesClient != nil else {
                return .error("Other Macs is off: turn on zetty-remote-machines (Settings → Remote)")
            }
            if let message = tvc.openRemoteProject(machine: machine, project: project) {
                return .error(message)
            }
            return .ok
        case .remoteClose:
            tvc.leaveRemoteProject()
            return .ok
        case .remoteConnect, .remoteSignIn, .remoteRun:
            return .error("answered by the control socket itself")
        case .tiles(let on, let profile):
            // A fast verb: plain view-state mutation through handleOnMain,
            // never the slow-verb path clone/capture/quit use.
            if let profile {
                // An unknown name is an ERROR listing the known ones, the rule
                // `--account` follows: silently falling back would land you in
                // the wrong view, which is what naming one is meant to prevent.
                let known = tvc.tileLibraryProfiles
                guard let match = known.first(where: {
                    $0.name.caseInsensitiveCompare(profile) == .orderedSame
                }) else {
                    let names = known.map(\.name).joined(separator: ", ")
                    return .error("unknown tile profile '\(profile)'"
                        + (names.isEmpty ? "" : " — known: \(names)"))
                }
                tvc.setTileMode(true)
                tvc.openTileView(profileID: match.id)
                return .ok
            }
            if let on { tvc.setTileMode(on) } else { tvc.toggleTileMode() }
            return .ok
        case .tileNew, .tileRename, .tileDelete, .tileDuplicate,
             .tileAttach, .tileDetach, .tileSplit:
            return tvc.handleTileRequest(request)
        case .viewFile(let path, let line, let column):
            if let message = tvc.presentFileViewer(path: path, line: line, column: column) {
                return .error(message)
            }
            return .ok
        case .accountRunning(let surface, let account):
            guard let id = UUID(uuidString: surface) else {
                return .error("bad surface id \"\(surface)\"")
            }
            if let message = tvc.setRunningAccount(surfaceID: id, accountID: account) {
                return .error(message)
            }
            return .ok
        case .scratch(let focus):
            return .pane(tvc.newScratchTerminal(focus: focus))
        case .scratchClear(let force):
            if let message = tvc.clearScratchTerminals(force: force) { return .error(message) }
            return .ok
        case .send(let target, let text, let enter, let keys):
            if let message = tvc.sendInput(target: target, text: text, enter: enter, keys: keys) {
                return .error(message)
            }
            return .ok
        case .newTab(let project, let focus, let account):
            let resolvedAccount: String?
            switch resolveAccountArgument(account) {
            case .success(let id): resolvedAccount = id
            case .failure(let message): return .error(message)
            }
            switch tvc.openNewTab(inProject: project, focus: focus, accountID: resolvedAccount) {
            case .success(let pane): return .pane(pane)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .addProject(let path, let name, let space, let focus):
            switch tvc.addProject(path: path, name: name, space: space, focus: focus) {
            case .success(let pane):
                keepAddedName(name, root: path, in: tvc)
                return .pane(pane)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .newSpace(let name, let colorID, let glyph):
            if let message = tvc.createSpaceNamed(name, colorID: colorID, glyph: glyph) {
                return .error(message)
            }
            return .ok
        case .renameSpace(let name, let newName):
            if let message = tvc.renameSpaceNamed(name, to: newName) { return .error(message) }
            return .ok
        case .removeSpace(let name):
            if let message = tvc.removeSpaceNamed(name) { return .error(message) }
            return .ok
        case .moveToSpace(let project, let space):
            if let message = tvc.moveProjectNamed(project, toSpace: space) { return .error(message) }
            return .ok
        case .hibernateSpace(let name, let force, let handoff):
            if let message = tvc.hibernateSpaceNamed(name, force: force, handoff: handoff) { return .error(message) }
            return .ok
        case .wakeSpace(let name, let handoffs):
            if let message = tvc.wakeSpaceNamed(name, handoffs: handoffs) { return .error(message) }
            return .ok
        case .hibernateProject:
            return .error("hibernate is answered off the main thread")   // handled before the hop
        case .wakeProject(let name, let handoffs, let background):
            if let message = tvc.wakeProjectNamed(name, handoffs: handoffs, movesView: !background) {
                return .error(message)
            }
            return .ok
        case .newProject(let path, let name, let gitInit, let focus):
            switch tvc.newProject(path: path, name: name, gitInit: gitInit, focus: focus) {
            case .success(let pane): return .pane(pane)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .close(let target, let wholeTab, let force):
            if let message = tvc.closePane(target: target, wholeTab: wholeTab, force: force) {
                return .error(message)
            }
            return .ok
        case .split(let target, let vertical, let focus, let account):
            let resolvedAccount: String?
            switch resolveAccountArgument(account) {
            case .success(let id): resolvedAccount = id
            case .failure(let message): return .error(message)
            }
            switch tvc.splitPane(target: target, vertical: vertical, focus: focus,
                                 accountID: resolvedAccount) {
            case .success(let pane): return .pane(pane)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .breakPane(let target, let focus):
            switch tvc.breakPaneToTab(target: target, focus: focus) {
            case .success(let pane): return .pane(pane)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .focus(let target):
            if let message = tvc.focusPane(target: target) {
                return .error(message)
            }
            return .ok
        case .openInEditor(let target):
            switch tvc.openProjectInEditor(target: target) {
            case .success(let text): return .text(text)
            case .failure(let error): return .error(error.localizedDescription)
            }
        case .capture, .quit, .cloneProject, .removeProject, .updateClone, .mergeClone,
             .pushClone, .accounts, .handoffAgent, .restartAgent, .zmxMigrate, .serverMigrate,
             .moveProject, .moveResume, .moveIn:
            // Slow verbs — handled on the socket queue in startControlSocket.
            return .error("internal: slow verb routed to the main handler")
        }
    }

    // MARK: - Persistence helpers

    /// Directory the Home project is rooted at: the resolved `zetty-home-path`
    /// when it still names an existing directory, else the account's home
    /// directory.
    ///
    /// A bad path degrades to `~` with a log line rather than an alert: Home is
    /// the guaranteed floor of the sidebar and must always open somewhere, and
    /// the same config is re-read on every ⇧⌘, — an alert per reload while a
    /// volume is unmounted would be worse than a quiet, discoverable fallback
    /// (`log show --predicate 'subsystem == "co.webteractive.zetty"'`).
    private var resolvedHomeRoot: String {
        let home = NSHomeDirectory()
        // Standardized like `addProject` does, so `zetty add-project` still
        // recognises this directory as already taken by Home.
        let path = URL(fileURLWithPath: appConfig.resolvedHomePath(defaultHome: home))
            .standardizedFileURL.path
        guard path != home else { return home }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory),
              isDirectory.boolValue else {
            ZettyLog.config.error("zetty-home-path: \(path) is not an existing directory — Home stays at \(home)")
            return home
        }
        return path
    }

    /// What the launch recovered, when it came from the rolling checkpoint:
    /// the trigger and how many panes it named. Read by the Launch at login
    /// offer.
    private(set) var recoveredFromCheckpoint: (decision: RecoveryCheckpoint.Decision, panes: Int)?

    /// Restart recovery at launch, before any pane spawns (a snapshot rides on
    /// the attach command). A clean restart's manifest wins; otherwise the
    /// rolling checkpoint is applied when `RecoveryCheckpoint.decide` says its
    /// sessions are dead. Returns how many resumes were queued.
    private func applyLaunchRecovery(to tvc: TerminalViewController, restoredFromDisk: Bool) -> Int {
        // Before anything writes: temp files an interrupted write left behind.
        RestartRecoveryRunner.removeOrphanedTemps(alsoIn: [appSupportDirectory])
        if let manifest = RestartRecoveryRunner.consumeManifest() {
            RestartRecoveryRunner.deleteCheckpoint()
            ZettyLog.lifecycle.log("recovery: clean-restart manifest")
            return applyRecoveryManifest(manifest, to: tvc, restoredFromDisk: restoredFromDisk)
        }
        guard appConfig.restartRecovery else {
            RestartRecoveryRunner.deleteCheckpoint()
            return 0
        }
        let checkpoint = RestartRecoveryRunner.readCheckpoint()
        let workspaceURL = appSupportDirectory.appendingPathComponent("workspace.json")
        let workspaceModified = (try? FileManager.default.attributesOfItem(atPath: workspaceURL.path))?[.modificationDate] as? Date
        let decision = RecoveryCheckpoint.decide(
            checkpoint: checkpoint,
            currentBootSession: BootSession.current(),
            liveSessions: ZmxBinaries.launchScan,
            workspaceModifiedAt: workspaceModified)
        guard let checkpoint else {
            // Absent, or torn by the power cut: nothing to recover from.
            RestartRecoveryRunner.deleteCheckpoint()
            ZettyLog.lifecycle.log("recovery: ordinary launch (no checkpoint)")
            return 0
        }
        switch decision {
        case .uncleanReboot, .sessionsDied:
            ZettyLog.lifecycle.log(decision == .uncleanReboot
                ? "recovery: unclean reboot (checkpoint written \(checkpoint.writtenAt))"
                : "recovery: sessions died without a reboot (checkpoint written \(checkpoint.writtenAt))")
            let resumes = applyRecoveryManifest(checkpoint, to: tvc, restoredFromDisk: restoredFromDisk)
            // Rewritten under this boot at once, never deleted: a hang or crash
            // before the writer starts (a force quit at boot, 2026-12-05) then
            // finds it, and with none of its sessions alive recovers again.
            if let recovered = inheritedCheckpoint?.manifest {
                RestartRecoveryRunner.writeCheckpoint(
                    recovered.restamped(now: Date(), bootSession: BootSession.current()))
            }
            let known: Set<UUID> = restoredFromDisk ? Set(tvc.sessionOwnerSurfaceIDs) : []
            let panes = checkpoint.entries(applyingTo: known).kept.count
            if panes > 0 { recoveredFromCheckpoint = (decision, panes) }
            return resumes
        case .stale:
            RestartRecoveryRunner.deleteCheckpoint()
            let gap = workspaceModified.map { Int($0.timeIntervalSince(checkpoint.writtenAt)) } ?? 0
            ZettyLog.lifecycle.log("recovery: checkpoint ignored, workspace changed \(gap)s after it")
            return 0
        case .ordinary:
            // The sessions live on, but screens a recovery left for panes that
            // never came up (a project not opened before the last quit) are
            // still waiting: replay them when those panes spawn.
            let pending = RecoveryCheckpoint.pendingReplays(
                in: checkpoint, liveSessions: ZmxBinaries.launchScan,
                fileExists: { FileManager.default.fileExists(atPath: $0) })
            let known: Set<UUID> = restoredFromDisk ? Set(tvc.sessionOwnerSurfaceIDs) : []
            for (surface, path) in pending where known.contains(surface) {
                recoverySnapshotPaths[surface] = path
            }
            inheritedCheckpoint = .previous(RecoveryCheckpoint.carriedOver(
                checkpoint, fileExists: { FileManager.default.fileExists(atPath: $0) }))
            ZettyLog.lifecycle.log("recovery: ordinary launch"
                + (recoverySnapshotPaths.isEmpty ? "" : ", \(recoverySnapshotPaths.count) waiting screen(s) kept"))
            return 0
        }
    }

    /// Remembers "Not Now" on the Launch at login offer. UI memory, not a
    /// config key: the Settings switch stays the way back.
    private static let loginItemOfferDeclinedKey = "ZettyLoginItemOfferDeclined"

    /// After a recovery from the checkpoint, Zetty had to be started by hand
    /// (or by the login item). If it isn't a login item, offer once to make it
    /// one, so the next power cut brings it back by itself.
    private func offerLoginItemAfterRecovery() {
        guard let recovered = recoveredFromCheckpoint,
              SMAppService.mainApp.status != .enabled,
              !UserDefaults.standard.bool(forKey: Self.loginItemOfferDeclinedKey)
        else { return }
        let panes = recovered.panes == 1 ? "1 pane" : "\(recovered.panes) panes"
        let message = recovered.decision == .sessionsDied
            ? "Zetty recovered \(panes) after its sessions ended unexpectedly."
            : "Zetty recovered \(panes) after your Mac restarted unexpectedly."
        // A window of its own, not a sheet: a sheet blocks every terminate.
        let window = terminalViewController?.view.window
        FloatingPrompt.present(
            message: message,
            informative: "Turn on Launch at login so Zetty comes back by itself next time.",
            buttons: ["Turn On", "Not Now"], over: window) { choice in
            guard choice == 0 else {
                UserDefaults.standard.set(true, forKey: Self.loginItemOfferDeclinedKey)
                return
            }
            let service = SMAppService.mainApp
            do {
                try service.register()
                // The system may hold a new item for approval; send them there.
                if service.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
                ZettyLog.lifecycle.log("login item: registered from the recovery offer")
            } catch {
                ZettyLog.lifecycle.error("login item: \(error.localizedDescription)")
                Self.reportLoginItemFailure(error, over: window)
            }
        }
    }

    /// Turning on Launch at login failed: say so, with the way to do it by
    /// hand, rather than leave the person thinking it is on.
    static func reportLoginItemFailure(_ error: Error, over window: NSWindow?) {
        FloatingPrompt.present(
            message: "Zetty couldn’t turn on Launch at login.",
            informative: "\(error.localizedDescription)\n\nYou can add Zetty in System Settings → General → Login Items.",
            buttons: ["Open Login Items", "OK"], style: .warning, over: window) { choice in
            if choice == 0 { SMAppService.openSystemSettingsLoginItems() }
        }
    }

    /// The rolling checkpoint covers awake, non-scratch projects; scrollback
    /// only where the project preserves sessions (as the power-off capture).
    private func makeCheckpointWriter(for tvc: TerminalViewController) -> RecoveryCheckpointWriter {
        RecoveryCheckpointWriter(
            terminalViewController: tvc,
            candidates: { [weak tvc] in
                guard let tvc else { return [] }
                return tvc.workspace.projects.filter { !$0.isHibernated && !$0.isScratch }
                    .flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) } }
            },
            snapshotCandidates: { [weak self, weak tvc] in
                guard let self, let tvc else { return [] }
                return tvc.workspace.projects
                    .filter { !$0.isHibernated && !$0.isScratch && self.resolvedSettings(for: $0).preserveSessions }
                    // A server pane is no zmx session: recorded `unpreserved`,
                    // so its absence from zmx never reads as sessions lost.
                    .flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.filter { !$0.onServer }.map(\.id) } }
            })
    }

    /// Reconciles a consumed manifest against the restored workspace: keeps
    /// snapshot paths for the attach command, queues resume commands, and
    /// sweeps snapshot files nothing references any more.
    @discardableResult
    private func applyRecoveryManifest(_ manifest: RestartRecovery.Manifest,
                                       to tvc: TerminalViewController,
                                       restoredFromDisk: Bool) -> Int {
        let known: Set<UUID> = restoredFromDisk ? Set(tvc.sessionOwnerSurfaceIDs) : []
        let (applied, dropped) = manifest.entries(applyingTo: known)
        let kept = applied.map(RestartRecoveryRunner.prepareForReplay)
        inheritedCheckpoint = .recovered(RestartRecovery.Manifest(
            version: manifest.version, writtenAt: manifest.writtenAt, entries: kept, bootSession: manifest.bootSession))
        var resumes: [UUID: String] = [:]
        // A server pane whose session outlived the app (a restart that was
        // cancelled or simulated, zmx gone but the server not) still runs its
        // agent: a resume typed into it would land in the agent's prompt.
        let serverPaneIDs = Set(tvc.workspace.projects.flatMap {
            $0.tabList.trees.flatMap { $0.layout.surfaces.filter(\.onServer).map(\.id) }
        })
        let liveServerSessions = serverPaneIDs.isEmpty ? [] : Set(ServerPane.holderPIDs(socket: serverPanes.socket).keys)
        for entry in kept {
            if let path = entry.snapshot { recoverySnapshotPaths[entry.surface] = path }
            guard let agent = entry.agent, let id = entry.agentSession, let cwd = entry.agentCwd
            else { continue }
            guard !ServerPanes.resumes([entry.surface: ""], serverPanes: serverPaneIDs,
                                       live: liveServerSessions).isEmpty
            else { continue }
            // The pane respawns carrying the account it was SPAWNED with; an
            // agent that ran under another login is pinned back to that one.
            let pinned = RestartRecovery.pinnedLogin(
                for: entry,
                spawnedAccountID: tvc.workspace.surface(with: entry.surface)?.accountID,
                accounts: agentAccounts.accounts, home: NSHomeDirectory())
            guard let command = RestartRecovery.resumeCommand(
                agent: agent, sessionID: id, cwd: cwd,
                environment: pinned?.login.environment ?? [:],
                unsetting: pinned?.login.unsetting ?? [])
            else { continue }
            resumes[entry.surface] = command
            if let pinned {
                tvc.holdRunningAccountForResume(surfaceID: entry.surface, accountID: pinned.accountID)
            }
        }
        tvc.queueStartupCommands(resumes, asAgentResume: true)
        // Panes in a project's non-active tabs have no pty yet, and the resume
        // rides on the spawn — so bring them up ourselves, spaced out, instead
        // of waiting for the user to click each one.
        if !resumes.isEmpty { tvc.spawnPanesAwaitingResume() }
        RestartRecoveryRunner.sweepSnapshots(keeping: Set(recoverySnapshotPaths.values))
        ZettyLog.lifecycle.log(
            "recovery: \(recoverySnapshotPaths.count) snapshot(s), \(resumes.count) resume(s) queued, "
            + "\(manifest.entries.count - kept.count) entr(y/ies) dropped, "
            + "\(dropped.count) dropped snapshot file(s)")
        return resumes.count
    }

    /// Load the saved workspace and seed the terminal view controller with it.
    ///
    /// Restoration is unconditional — even if `preserveSessions` is false in the
    /// persisted project, we still restore the tab layout.  On any error (missing
    /// file, corrupt JSON) this silently falls back to the default fresh-tab layout
    /// so the app never crashes on bad data.
    ///
    /// Returns true only when a saved workspace was actually decoded and
    /// restored. Callers MUST NOT reap "orphan" zmx sessions otherwise: after
    /// a fallback, no session is owned by a restored surface, and reaping
    /// would kill every preserved session — the user's running work — over a
    /// merely missing/corrupt layout file.
    @discardableResult
    private func restoreWorkspace(into tvc: TerminalViewController) -> Bool {
        // Home follows the config, not the rootPath saved in workspace.json —
        // that's what lets `zetty-home-path` move it (and lets dropping the key
        // move it back). Applied to the fallback model too, since a missing or
        // corrupt layout file must not strand Home at ~.
        let homeRoot = resolvedHomeRoot
        tvc.workspace.setHomeRoot(homeRoot)
        do {
            let workspace = try workspaceStore.load()
            tvc.restoreSidebar(collapsed: workspace.sidebarCollapsed, width: workspace.sidebarWidth)
            tvc.loadTileLibrary(openIDs: workspace.openTileViewIDs,
                                activeIndex: workspace.activeTileViewIndex)
            tvc.restoreTileMode(workspace.tileModeActive)
            let runtimes = SessionSnapshot.projectRuntimes(from: workspace)
            // Empty runtimes → fall back to the default WorkspaceModel already in
            // tvc (keeps the reap-safety contract: no restored surfaces to own).
            guard !runtimes.isEmpty else { return false }
            // `restored(from:)` guarantees a Home exists (injecting one for
            // pre-Home saved files) and never returns nil for non-empty input.
            if let model = WorkspaceModel.restored(from: runtimes,
                                                   spaces: workspace.spaces,
                                                   activeIndex: workspace.activeProjectIndex,
                                                   homeRoot: homeRoot) {
                tvc.restore(workspace: model)
                return true
            }
            return false
        } catch {
            // Corrupt or unreadable — start fresh (tvc already has a default
            // model). The tile library is separate and still wants loading, or
            // a first launch would find no All Running to open.
            tvc.loadTileLibrary(openIDs: [], activeIndex: 0)
            return false
        }
    }

    /// Snapshot file per surface from a consumed recovery manifest — handed to
    /// the pane's attach command as the wrapper script's third argument. The
    /// script deletes the file after replaying it, so a later respawn of the
    /// same surface finds nothing and falls through to the live history.
    private var recoverySnapshotPaths: [UUID: String] = [:]
    /// What the checkpoint writer starts from and writes back under this
    /// boot: the manifest this launch applied (captures renamed for replay),
    /// or on an ordinary launch the last run's checkpoint.
    private var inheritedCheckpoint: RecoveryCheckpointWriter.Inherited?

    /// Pending debounced autosave (coalesces rapid structural changes into one write).
    private var pendingSave: DispatchWorkItem?

    /// Schedule a debounced autosave. Multiple changes within the window collapse
    /// to a single disk write.
    func scheduleSave() {
        pendingSave?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.saveWorkspace() }
        pendingSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: work)
    }

    /// Snapshot the current workspace and write it to disk.
    /// Errors are swallowed so a full disk or sandbox denial never crashes the quit path.
    private func saveWorkspace() {
        pendingSave?.cancel()
        pendingSave = nil
        guard let tvc = terminalViewController else { return }
        var workspace = SessionSnapshot.workspace(from: tvc.currentWorkspace)
        let sidebar = tvc.sidebarStateForPersistence
        workspace.sidebarCollapsed = sidebar.collapsed
        workspace.sidebarWidth = sidebar.width
        workspace.openTileViewIDs = tvc.openTileViewIDs
        workspace.activeTileViewIndex = tvc.activeTileViewIndex
        workspace.tileModeActive = tvc.isTileMode
        try? workspaceStore.save(workspace)
        syncServerProjects(workspace, tvc)
    }

    // MARK: - Switched projects (7j)

    /// A switched project as the server is sent it: the saved project, with
    /// whether it preserves its sessions as this app decides it.
    private func serverCopy(of project: ProjectRuntime, in tvc: TerminalViewController,
                            saved: Workspace? = nil) -> Project? {
        let workspace = saved ?? SessionSnapshot.workspace(from: tvc.currentWorkspace)
        guard var copy = workspace.projects.first(where: { $0.id == project.id }) else { return nil }
        copy.preserveSessions = resolvedSettings(for: project).preserveSessions
        return copy
    }

    /// Where each pane of a switched project lives: one not on the server
    /// is in zmx when there since launch, opened off the server since, or
    /// new with Server Panes unticked (`ServerPanes.inZmx`, `backend`'s rule).
    /// A server pane with no holder yet (`serverLive`, the holders' files)
    /// is marked the app's, so switching over starts nothing for it; not in
    /// a hibernated project zettyd runs, whose wake starts them.
    private func serverMarks(for project: Project, serverLive: Set<String>) -> [String: [String: String]] {
        ServerPanes.elsewhere(of: project, zmx: { [existingPanes, startedOffServer] id in
            ServerPanes.inZmx(id, existing: existingPanes, startedOffServer: startedOffServer,
                              newPanesOnServer: project.newPanesOnServer)
                ? ZmxBinaries.binary(for: SessionPersistence.sessionName(for: id)) : nil
        }, held: { serverLive.contains(ServerPanes.sessionName(for: $0)) },
           wokenByServer: project.isHibernated && terminalViewController?.serverOwnsHibernation == true)
    }

    /// Switches `project` onto the server, or back, from Project Settings.
    /// Nothing changes unless the server agrees. `panesChoice`: the Server
    /// Panes choice made in the same save, kept over the switch's default.
    /// How a failed switch is reported: the sheet's own path waits on a modal
    /// alert; one `zetty config` started attaches it to the window, since a
    /// modal on the main thread would hold every later `zetty` command.
    /// `toCaller`: no alert; `zetty migrate` puts the failure in its answer.
    enum SwitchFailureReport { case modal, windowSheet, toCaller }

    /// `completion` is called once, on main, when the switch is over: nil
    /// when it went through, else why not.
    func setServerOwned(_ on: Bool, _ project: ProjectRuntime, panesChoice: Bool? = nil,
                        reportFailure: SwitchFailureReport = .modal,
                        completion: ((Error?) -> Void)? = nil) {
        guard let tvc = terminalViewController else {
            completion?(ControlError.protocolError("Zetty is still starting up"))
            return
        }
        let socket = serverPanes.socket
        let finish: @MainActor (Error?) -> Void = { [weak self] error in
            defer { completion?(error) }
            guard let self else { return }
            self.serverSwitchesRunning.remove(project.id)
            defer { self.serverProjects.settle(project.id) }
            if let error {
                guard reportFailure != .toCaller else { return }
                let alert = NSAlert()
                alert.messageText = on ? "Couldn't switch “\(project.name)” to Zetty's server"
                                       : "Couldn't take “\(project.name)” back from Zetty's server"
                alert.informativeText = "\(error)"
                if reportFailure == .windowSheet, let window = self.terminalViewController?.view.window {
                    alert.beginSheetModal(for: window, completionHandler: nil)
                } else {
                    alert.runModal()
                }
                return
            }
            project.serverOwned = on
            // Switching back: a server pane stays until it restarts, then
            // comes back on zmx, so new panes start there too, unless the
            // person set Server Panes in the same save.
            project.newPanesOnServer = panesChoice ?? on
            self.scheduleSave()
        }
        if on {
            guard let copy = serverCopy(of: project, in: tvc) else {
                completion?(ControlError.protocolError("\(project.name) is no longer in the workspace"))
                return
            }
            let live = Set(ServerPane.holderPIDs(socket: socket).keys)
            serverSwitchesRunning.insert(project.id)
            serverProjects.switchOn(socket: socket, project: copy,
                                    autoHibernate: projectSettings.settings(for: project.settingsKey)?.autoHibernate,
                                    env: resolvedSettings(for: project).env,
                                    elsewhere: serverMarks(for: copy, serverLive: live), done: finish)
        } else {
            serverSwitchesRunning.insert(project.id)
            serverProjects.switchOff(socket: socket, project: project.id, done: finish)
        }
    }

    /// After each save: the server gets every switched project that changed.
    private func syncServerProjects(_ saved: Workspace, _ tvc: TerminalViewController) {
        guard appConfig.serverEnabled else { return }
        var switched: [Project] = []
        var marks: [UUID: [String: [String: String]]] = [:]
        var autoHibernate: [UUID: Bool] = [:]
        var env: [UUID: [String: String]] = [:]
        var serverLive: Set<String>?     // read once, only with a switched project
        for project in tvc.workspace.projects where project.serverOwned {
            guard let copy = serverCopy(of: project, in: tvc, saved: saved) else { continue }
            switched.append(copy)
            autoHibernate[copy.id] = projectSettings.settings(for: project.settingsKey)?.autoHibernate
            // The panes zettyd starts itself (a wake, a reboot) get what
            // `surfaceEnvironmentProvider` gives the app's.
            env[copy.id] = resolvedSettings(for: project).env
            if serverLive == nil { serverLive = Set(ServerPane.holderPIDs(socket: serverPanes.socket).keys) }
            marks[copy.id] = serverMarks(for: copy, serverLive: serverLive ?? [])
        }
        serverProjects.sync(socket: serverPanes.socket, switched: switched, autoHibernate: autoHibernate,
                            env: env, marks: marks)
    }

    /// After a reboot the server rebuilt each switched project's panes, zmx
    /// ones included: attach those on the server, not on a new zmx session.
    private func adoptRebuiltServerPanes(_ tvc: TerminalViewController) {
        let switched = tvc.workspace.projects.filter { $0.serverOwned && !$0.isHibernated }
        guard !switched.isEmpty else { return }
        // Local files only: the main thread never waits on the server. A pane
        // the server is still rebuilding gets a zmx session here, and the
        // first send marks it so; the server then ends its unseen holder.
        let zmxLive = ZmxBinaries.launchScan
        let serverLive = Set(ServerPane.holderPIDs(socket: serverPanes.socket).keys)
        for project in switched {
            let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces }
            for id in ServerPanes.adoptedAfterRestart(surfaces, zmxLive: zmxLive,
                                                      serverLive: serverLive) {
                _ = tvc.updateSurfaceAnywhere(id) { $0.onServer = true }
            }
        }
    }

    func applicationSupportsSecureRestorableState(_: NSApplication) -> Bool {
        true
    }

    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool {
        false
    }

    /// One line naming every reason a window can be invisible, so the report
    /// stops being a guess between hidden / ordered-out / off-Space.
    private func logWindowState(_ window: NSWindow, _ phase: String, restored: Bool) {
        let screen = window.screen ?? NSScreen.main
        ZettyLog.chrome.log(
            "window(\(phase)) restored=\(restored) visible=\(window.isVisible) "
            + "key=\(window.isKeyWindow) miniaturized=\(window.isMiniaturized) "
            + "appHidden=\(NSApp.isHidden) active=\(NSApp.isActive) "
            + "policy=\(NSApp.activationPolicy().rawValue) "
            + "occlusion=\(window.occlusionState.contains(.visible)) "
            + "collection=\(window.collectionBehavior.rawValue) "
            + "level=\(window.level.rawValue) alpha=\(window.alphaValue) "
            + "frame=\(window.frame) screen=\(screen?.visibleFrame.debugDescription ?? "nil") "
            + "onActiveSpace=\(window.isOnActiveSpace)")
    }

    private func repairRestoredWindowSizeIfNeeded(_ window: NSWindow) {
        DispatchQueue.main.async { [defaultContentSize, minimumContentSize] in
            let contentRect = window.contentRect(forFrameRect: window.frame)
            guard contentRect.width < minimumContentSize.width
                || contentRect.height < minimumContentSize.height
            else { return }
            window.setContentSize(defaultContentSize)
            window.center()
        }
    }

    // MARK: - Hidden-window status menu

    private func installStatusItem() {
        guard statusItem == nil else { return }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button {
            button.image = ZettyMark.menuBarImage()
            button.toolTip = "Zetty"
            button.setAccessibilityLabel("Zetty")
        }
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        statusItem = item
    }

    private func removeStatusItem() {
        guard let item = statusItem else { return }
        NSStatusBar.system.removeStatusItem(item)
        statusItem = nil
    }

    private func showMainWindow() {
        _ = NSApp.setActivationPolicy(.regular)
        NSApp.unhide(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        removeStatusItem()
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard let statusMenu = statusItem?.menu, menu === statusMenu else { return }
        rebuildStatusMenu(menu)
    }

    private func rebuildStatusMenu(_ menu: NSMenu) {
        menu.removeAllItems()

        let showItem = NSMenuItem(
            title: "Show Zetty",
            action: #selector(showZettyFromStatusMenu(_:)),
            keyEquivalent: ""
        )
        showItem.target = self
        menu.addItem(showItem)

        let projects = terminalViewController?.menuBarSnapshot() ?? []
        if !projects.isEmpty {
            menu.addItem(.separator())
            for project in projects {
                if project.tabs.count == 1, let tab = project.tabs.first {
                    let item = statusMenuItem(
                        title: project.title,
                        projectID: project.id,
                        tabIndex: tab.index,
                        status: tab.status
                    )
                    item.state = project.isActive ? .on : .off
                    menu.addItem(item)
                    continue
                }

                let projectItem = NSMenuItem(title: project.title, action: nil, keyEquivalent: "")
                applyStatus(project.status, title: project.title, to: projectItem)
                projectItem.state = project.isActive ? .on : .off
                let submenu = NSMenu(title: project.title)
                for tab in project.tabs {
                    let item = statusMenuItem(
                        title: tab.title,
                        projectID: project.id,
                        tabIndex: tab.index,
                        status: tab.status
                    )
                    item.state = tab.isActive ? .on : .off
                    submenu.addItem(item)
                }
                projectItem.submenu = submenu
                menu.addItem(projectItem)
            }
        }
    }

    private func statusMenuItem(
        title: String,
        projectID: UUID,
        tabIndex: Int?,
        status: AgentStatus?
    ) -> NSMenuItem {
        let item = NSMenuItem(
            title: title,
            action: #selector(selectStatusMenuDestination(_:)),
            keyEquivalent: ""
        )
        item.target = self
        item.representedObject = StatusMenuDestination(projectID: projectID, tabIndex: tabIndex)
        applyStatus(status, title: title, to: item)
        return item
    }

    private func applyStatus(_ status: AgentStatus?, title: String, to item: NSMenuItem) {
        guard let status, let color = agentStatusColor(status) else { return }
        let attributedTitle = NSMutableAttributedString(
            string: "● ",
            attributes: [.foregroundColor: color]
        )
        attributedTitle.append(NSAttributedString(string: title))
        item.attributedTitle = attributedTitle

        let accessibleTitle = "\(title), \(status.statusMenuDescription)"
        item.toolTip = accessibleTitle
        item.setAccessibilityLabel(accessibleTitle)
    }

    @objc private func showZettyFromStatusMenu(_ sender: Any?) {
        showMainWindow()
    }

    @objc private func selectStatusMenuDestination(_ sender: NSMenuItem) {
        if let destination = sender.representedObject as? StatusMenuDestination {
            _ = terminalViewController?.selectAwakeProject(
                id: destination.projectID,
                tabIndex: destination.tabIndex
            )
        }
        showMainWindow()
    }

    // MARK: - Application menu bar

    /// Builds the full menu bar programmatically.
    ///
    /// We bootstrap without a storyboard (see `main.swift`) so AppKit never
    /// loads a `Main.storyboard`; without an explicit menu, the app has no
    /// Quit item or standard shortcuts.  This method creates the minimal set of
    /// menus Zetty needs.
    private func buildMenuBar() {
        let mainMenu = NSMenu()

        // ── App menu ──────────────────────────────────────────────────────────
        let appMenuItem = NSMenuItem()
        mainMenu.addItem(appMenuItem)
        let appMenu = NSMenu()
        appMenuItem.submenu = appMenu
        let settingsItem = NSMenuItem(
            title: "Settings\u{2026}",
            action: #selector(openSettings(_:)),
            keyEquivalent: ","
        )
        settingsItem.keyEquivalentModifierMask = [.command]
        settingsItem.target = self
        appMenu.addItem(settingsItem)

        let checkUpdatesItem = NSMenuItem(
            title: "Check for Updates\u{2026}",
            action: #selector(checkForUpdates(_:)), keyEquivalent: "")
        checkUpdatesItem.target = self
        appMenu.addItem(checkUpdatesItem)

        let reloadConfig = NSMenuItem(
            title: "Reload Configuration",
            action: #selector(reloadConfiguration(_:)),
            keyEquivalent: ","
        )
        reloadConfig.keyEquivalentModifierMask = [.command, .shift]
        reloadConfig.target = self
        appMenu.addItem(reloadConfig)
        appMenu.addItem(.separator())

        let closeItem = NSMenuItem(
            title: "Close Zetty",
            action: #selector(closeApplication(_:)),
            keyEquivalent: "h"
        )
        closeItem.keyEquivalentModifierMask = [.command]
        closeItem.target = self
        appMenu.addItem(closeItem)

        let quitItem = NSMenuItem(
            title: "Quit Zetty",
            action: #selector(quitApplication(_:)),
            keyEquivalent: "q"
        )
        quitItem.keyEquivalentModifierMask = [.command]
        quitItem.target = self
        appMenu.addItem(quitItem)

        let shutDownItem = NSMenuItem(
            title: "Shutdown Zetty",
            action: #selector(shutDownApplication(_:)),
            keyEquivalent: ""
        )
        shutDownItem.target = self
        appMenu.addItem(shutDownItem)

        // ── Shell menu ────────────────────────────────────────────────────────
        let shellMenuItem = NSMenuItem()
        mainMenu.addItem(shellMenuItem)
        let shellMenu = NSMenu(title: "Shell")
        shellMenuItem.submenu = shellMenu

        // "New Scratch Terminal"  ⌃⌘N — a project-less, ephemeral terminal in
        // the Scratch sidebar section. Routed to the TVC by the loop below.
        let newScratch = NSMenuItem(
            title: "New Scratch Terminal",
            action: #selector(TerminalViewController.newScratchTerminal(_:)),
            keyEquivalent: "n"
        )
        newScratch.keyEquivalentModifierMask = [.command, .control]
        shellMenu.addItem(newScratch)

        shellMenu.addItem(.separator())

        // "New Tab"  ⌘T
        let newTab = NSMenuItem(
            title: "New Tab",
            action: #selector(TerminalViewController.newTab(_:)),
            keyEquivalent: "t"
        )
        newTab.keyEquivalentModifierMask = [.command]
        shellMenu.addItem(newTab)

        shellMenu.addItem(.separator())

        // "Split Vertically"  ⌘D
        let splitV = NSMenuItem(
            title: "Split Vertically",
            action: #selector(TerminalViewController.splitVertical(_:)),
            keyEquivalent: "d"
        )
        splitV.keyEquivalentModifierMask = [.command]
        shellMenu.addItem(splitV)

        // "Split Horizontally"  ⇧⌘D
        let splitH = NSMenuItem(
            title: "Split Horizontally",
            action: #selector(TerminalViewController.splitHorizontal(_:)),
            keyEquivalent: "D"
        )
        splitH.keyEquivalentModifierMask = [.command, .shift]
        shellMenu.addItem(splitH)

        shellMenu.addItem(.separator())

        // "Resize Pane …"  ⌥⌘←/→/↑/↓ — nudge the focused pane's divider.
        let resizeSpecs: [(String, Selector, Int)] = [
            ("Resize Pane Left", #selector(TerminalViewController.resizePaneLeft(_:)), NSLeftArrowFunctionKey),
            ("Resize Pane Right", #selector(TerminalViewController.resizePaneRight(_:)), NSRightArrowFunctionKey),
            ("Resize Pane Up", #selector(TerminalViewController.resizePaneUp(_:)), NSUpArrowFunctionKey),
            ("Resize Pane Down", #selector(TerminalViewController.resizePaneDown(_:)), NSDownArrowFunctionKey),
        ]
        for (title, selector, arrowKey) in resizeSpecs {
            let item = NSMenuItem(
                title: title,
                action: selector,
                keyEquivalent: String(UnicodeScalar(UInt16(arrowKey))!)
            )
            item.keyEquivalentModifierMask = [.command, .option]
            shellMenu.addItem(item)
        }

        shellMenu.addItem(.separator())

        // "Close Pane"  ⌘W
        let closePane = NSMenuItem(
            title: "Close Pane",
            action: #selector(TerminalViewController.closePane(_:)),
            keyEquivalent: "w"
        )
        closePane.keyEquivalentModifierMask = [.command]
        shellMenu.addItem(closePane)

        // "Close Tab"  ⇧⌘W
        let closeTab = NSMenuItem(
            title: "Close Tab",
            action: #selector(TerminalViewController.closeTab(_:)),
            keyEquivalent: "W"
        )
        closeTab.keyEquivalentModifierMask = [.command, .shift]
        shellMenu.addItem(closeTab)

        // "Break Pane into Tab"  ⌥⌘T
        let breakPane = NSMenuItem(
            title: "Break Pane into Tab",
            action: #selector(TerminalViewController.breakPaneIntoTab(_:)),
            keyEquivalent: "t"
        )
        breakPane.keyEquivalentModifierMask = [.command, .option]
        shellMenu.addItem(breakPane)

        shellMenu.addItem(.separator())

        // "Select Next Tab"  ⌘}
        let nextTab = NSMenuItem(
            title: "Select Next Tab",
            action: #selector(TerminalViewController.selectNextTab(_:)),
            keyEquivalent: "}"
        )
        nextTab.keyEquivalentModifierMask = [.command]
        shellMenu.addItem(nextTab)

        // "Select Previous Tab"  ⌘{
        let prevTab = NSMenuItem(
            title: "Select Previous Tab",
            action: #selector(TerminalViewController.selectPreviousTab(_:)),
            keyEquivalent: "{"
        )
        prevTab.keyEquivalentModifierMask = [.command]
        shellMenu.addItem(prevTab)

        // "Select Tab N"  ⌘1…⌘9 — the item tag carries the zero-based index.
        for number in 1...9 {
            let item = NSMenuItem(
                title: "Select Tab \(number)",
                action: #selector(TerminalViewController.selectTabByNumber(_:)),
                keyEquivalent: "\(number)"
            )
            item.keyEquivalentModifierMask = [.command]
            item.tag = number - 1
            shellMenu.addItem(item)
        }

        // ── View menu ─────────────────────────────────────────────────────────
        let viewMenuItem = NSMenuItem()
        mainMenu.addItem(viewMenuItem)
        let viewMenu = NSMenu(title: "View")
        viewMenuItem.submenu = viewMenu

        // "Command Palette…"  ⌘K
        let palette = NSMenuItem(
            title: "Command Palette\u{2026}",
            action: #selector(TerminalViewController.toggleCommandPalette(_:)),
            keyEquivalent: "k"
        )
        palette.keyEquivalentModifierMask = [.command]
        viewMenu.addItem(palette)

        // ⌘J, audited free across all four surfaces plus the system: no other
        // menu equivalent uses j; the prefix layer's and copy mode's `j` are
        // BARE j (focus/cursor down), which is a different chord; and ⌘J is not
        // a macOS shortcut. ⌘ rather than ⌃ deliberately — a native equivalent
        // is resolved before the terminal surface sees the event, and Control
        // chords must keep reaching the pty (⌃J is LF).
        //
        // It costs the Finder/VS Code muscle memory for "view options" and
        // "toggle panel"; the latter is close to what this does.
        let sessions = NSMenuItem(title: "Sessions\u{2026}",
                                  action: #selector(showTaskManager),
                                  keyEquivalent: "j")
        sessions.keyEquivalentModifierMask = [.command]
        sessions.target = self
        viewMenu.addItem(sessions)

        // ⇧⌘G, audited free across all four surfaces on 2026-09-20. ⇧⌘G rather
        // than ⌘G deliberately: ⌘G conventionally means find-next and the
        // deferred find-in-file for the viewer will want it. What ⇧⌘G costs is
        // find-previous in editors and Go to Folder in Finder, neither of
        // which Zetty has. ⌘ rather than ⌃ so the chord never reaches the pty.
        let tiles = NSMenuItem(title: "Tile Running Sessions",
                               action: #selector(toggleTileMode),
                               keyEquivalent: "G")
        tiles.keyEquivalentModifierMask = [.command, .shift]
        tiles.target = self
        viewMenu.addItem(tiles)

        // ⇧⌘J, audited free across all four surfaces on 2026-09-25: no menu
        // item uses J with shift, J is bare j (not a chord) on the prefix layer
        // and in copy mode, and the user config binds nothing. It sits beside
        // ⌘J because the two are the two docked drawers. What it costs is
        // Chrome's Downloads and Xcode's Reveal in Project Navigator, neither
        // of which Zetty has; ⌘ rather than ⌃ so it never reaches the pty.
        let manageTiles = NSMenuItem(title: "Manage Tile Views\u{2026}",
                                     action: #selector(showTileManager),
                                     keyEquivalent: "J")
        manageTiles.keyEquivalentModifierMask = [.command, .shift]
        manageTiles.target = self
        viewMenu.addItem(manageTiles)

        // "Toggle Sidebar"  ⌘B
        let toggleSidebar = NSMenuItem(
            title: "Toggle Sidebar",
            action: #selector(TerminalViewController.toggleSidebar(_:)),
            keyEquivalent: "b"
        )
        toggleSidebar.keyEquivalentModifierMask = [.command]
        viewMenu.addItem(toggleSidebar)

        // "Toggle File Tree"  ⇧⌘F — "F for files". Command rather than Control
        // so the chord never reaches the pty: menu key equivalents are resolved
        // in NSApplication.sendEvent before the terminal surface sees the
        // event, and a Control chord bound here would permanently swallow a
        // keystroke the shell might want. `Ctrl+B e` does the same on the
        // prefix layer and stays rebindable.
        //
        // Note for whoever adds project-wide content search later: ⇧⌘F is what
        // VS Code and Zed use for exactly that, and it is spent here. Pick
        // another chord rather than stealing this one back.
        let toggleFileTree = NSMenuItem(
            title: "Toggle File Tree",
            action: #selector(TerminalViewController.toggleFileTree(_:)),
            keyEquivalent: "F"
        )
        toggleFileTree.keyEquivalentModifierMask = [.command, .shift]
        viewMenu.addItem(toggleFileTree)

        // "Scroll to Bottom"  ⌘↓ — rejoin the live tail after scrolling back
        // through a long log. ⌥⌘↓ is Resize Pane Down; plain ⌘↓ is free, and
        // the prefix/copy-mode `down` bindings are mode-scoped so they don't
        // collide with a native equivalent.
        let scrollBottom = NSMenuItem(
            title: "Scroll to Bottom",
            action: #selector(TerminalViewController.scrollToBottom(_:)),
            keyEquivalent: String(UnicodeScalar(UInt16(NSDownArrowFunctionKey))!)
        )
        scrollBottom.keyEquivalentModifierMask = [.command]
        viewMenu.addItem(scrollBottom)

        // "Cycle Broadcast"  ⇧⌘B — mirrors Cycle Appearance / Cycle Color Scheme:
        // one shortcut steps Off → Tab → Project → Agents → Workspace → Off.
        let cycleBroadcast = NSMenuItem(
            title: "Cycle Broadcast Input",
            action: #selector(TerminalViewController.broadcastCycle(_:)),
            keyEquivalent: "B"
        )
        cycleBroadcast.keyEquivalentModifierMask = [.command, .shift]
        viewMenu.addItem(cycleBroadcast)

        // "Broadcast Input" submenu — synchronized input across panes.
        let broadcastItem = NSMenuItem()
        broadcastItem.title = "Broadcast Input"
        let broadcastMenu = NSMenu(title: "Broadcast Input")
        broadcastItem.submenu = broadcastMenu
        for (title, action) in [
            ("Off", #selector(TerminalViewController.broadcastOff(_:))),
            ("Tab", #selector(TerminalViewController.broadcastTab(_:))),
            ("Project", #selector(TerminalViewController.broadcastProject(_:))),
            ("Agents", #selector(TerminalViewController.broadcastAgents(_:))),
            ("Workspace", #selector(TerminalViewController.broadcastWorkspace(_:))),
        ] {
            broadcastMenu.addItem(NSMenuItem(title: title, action: action, keyEquivalent: ""))
        }
        viewMenu.addItem(broadcastItem)

        // "Cycle Color Scheme"  ⇧⌘T — targets the app delegate (owns the config).
        let cycleScheme = NSMenuItem(
            title: "Cycle Color Scheme",
            action: #selector(cycleColorScheme(_:)),
            keyEquivalent: "T"
        )
        cycleScheme.keyEquivalentModifierMask = [.command, .shift]
        cycleScheme.target = self
        viewMenu.addItem(cycleScheme)

        // "Cycle Appearance"  ⇧⌘A
        let cycleAppearanceItem = NSMenuItem(
            title: "Cycle Appearance",
            action: #selector(cycleAppearance(_:)),
            keyEquivalent: "A"
        )
        cycleAppearanceItem.keyEquivalentModifierMask = [.command, .shift]
        cycleAppearanceItem.target = self
        viewMenu.addItem(cycleAppearanceItem)

        // "Appearance" submenu — the dark/light/system axis.
        let appearanceItem = NSMenuItem()
        appearanceItem.title = "Appearance"
        let appearanceMenu = NSMenu(title: "Appearance")
        appearanceItem.submenu = appearanceMenu
        for (title, action) in [
            ("System", #selector(setAppearanceSystem(_:))),
            ("Dark", #selector(setAppearanceDark(_:))),
            ("Light", #selector(setAppearanceLight(_:))),
        ] {
            let entry = NSMenuItem(title: title, action: action, keyEquivalent: "")
            entry.target = self
            appearanceMenu.addItem(entry)
        }
        viewMenu.addItem(appearanceItem)

        // ── Project menu ──────────────────────────────────────────────────────
        let projectMenuItem = NSMenuItem()
        mainMenu.addItem(projectMenuItem)
        let projectMenu = NSMenu(title: "Project")
        projectMenuItem.submenu = projectMenu

        // "Add Project…"  ⌘O — the unified picker (choose or create a folder,
        // with an "Initialize git repository" checkbox).
        let addProject = NSMenuItem(
            title: "Add Project\u{2026}",
            action: #selector(TerminalViewController.addProject(_:)),
            keyEquivalent: "o"
        )
        addProject.keyEquivalentModifierMask = [.command]
        projectMenu.addItem(addProject)

        // Hidden alternate so the old New-Project ⇧⌘N muscle memory still opens
        // the same picker (a hidden item still fires its key equivalent).
        let addProjectAlt = NSMenuItem(
            title: "Add Project\u{2026}",
            action: #selector(TerminalViewController.addProject(_:)),
            keyEquivalent: "n"
        )
        addProjectAlt.keyEquivalentModifierMask = [.command, .shift]
        addProjectAlt.isHidden = true
        projectMenu.addItem(addProjectAlt)

        // "Project Settings…"  ⌥⌘, — the ACTIVE project's settings sheet
        // (comma mirrors the app-wide Settings ⌘, convention).
        let projectSettings = NSMenuItem(
            title: "Project Settings\u{2026}",
            action: #selector(openActiveProjectSettings(_:)),
            keyEquivalent: ","
        )
        projectSettings.keyEquivalentModifierMask = [.command, .option]
        projectSettings.target = self
        projectMenu.addItem(projectSettings)

        // "Remove Project…" — no shortcut (destructive); disabled on the last
        // project via the TVC's menu validation.
        let removeProject = NSMenuItem(
            title: "Remove Project\u{2026}",
            action: #selector(TerminalViewController.removeProject(_:)),
            keyEquivalent: ""
        )
        projectMenu.addItem(removeProject)

        // Target the view-controller actions DIRECTLY at the (retained) TVC rather
        // than relying on the responder chain. Responder-chain routing only reaches
        // the TVC when a terminal pane holds first responder, so ⌘W/⇧⌘W etc. would
        // silently no-op whenever focus wasn't on a pane. An explicit target always fires.
        // Route menu actions directly at the (retained) TVC, except items that
        // already have an explicit target (e.g. the scheme cycler → app delegate).
        for item in shellMenu.items + projectMenu.items + viewMenu.items
        where item.action != nil && item.target == nil {
            item.target = terminalViewController
        }

        NSApp.mainMenu = mainMenu
    }
}

private extension AgentStatus {
    var statusMenuDescription: String {
        switch self {
        case .running: return "running"
        case .needsAttention: return "needs attention"
        case .idle: return "idle"
        case .errored: return "stopped on an error"
        }
    }
}

// MARK: - UNUserNotificationCenterDelegate

extension AppDelegate: UNUserNotificationCenterDelegate {
    /// Agent banners show while Zetty is active too: whether one is posted at
    /// all was decided before it was added (`isPaneInView`), and without this
    /// macOS hides every banner of the frontmost app. Other notifications
    /// (Tailscale's) keep the system default, hidden while Zetty is in front.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let isAgent = notification.request.content.userInfo["pane"] != nil
        completionHandler(isAgent ? [.banner, .list] : [])
    }

    /// Clicking a needs-attention notification focuses the pane it came from.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if response.notification.request.content.userInfo[TailnetNotifier.signInKey] != nil {
            DispatchQueue.main.async { [weak self] in self?.signInToTailscale() }
        }
        if let pane = response.notification.request.content.userInfo["pane"] as? String {
            DispatchQueue.main.async { [weak self] in
                self?.showMainWindow()
                _ = self?.terminalViewController?.focusPane(target: .pane(pane))
            }
        }
        completionHandler()
    }
}

/// The page `zetty remote sign-in` waits for: handed over on main, read on
/// the socket's queue.
private final class SignInPage: @unchecked Sendable {
    private let lock = NSLock()
    private let arrived = DispatchSemaphore(value: 0)
    private var url: URL?

    func deliver(_ url: URL) {
        lock.withLock { self.url = url }
        arrived.signal()
    }

    func wait(seconds: Double) -> URL? {
        guard arrived.wait(timeout: .now() + seconds) == .success else { return nil }
        return lock.withLock { url }
    }
}
