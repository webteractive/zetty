import AppKit
import ZettyGhostty
import ZettyServer

struct MenuBarTabSnapshot {
    let index: Int
    let title: String
    let status: AgentStatus?
    let isActive: Bool
}

struct MenuBarProjectSnapshot {
    let id: UUID
    let title: String
    let tabs: [MenuBarTabSnapshot]
    let status: AgentStatus?
    let isActive: Bool
}

// MARK: - TerminalViewController

/// Hosts a recursive split-pane terminal layout driven by a `PaneTree`,
/// with full tab support via `TabList` and project management via `WorkspaceModel`.
///
/// # Layout model
/// `paneTree.layout.root` is a `SurfaceNode` tree.  Each time the tree
/// changes, `rebuildSurfaceNodeView()` replaces the root content view with a
/// fresh `SurfaceNodeView`.  Unchanged leaf panes share their persistent
/// `TerminalView` from `registry`, so splits never kill a sibling session.
///
/// # Tab model
/// A `TabList` holds one `PaneTree` per tab.  The computed `paneTree`
/// property forwards to `workspace.activeTabList.activeTree`, so all `PaneActions`
/// methods operate on the active tab without modification.
///
/// # Project model
/// A `WorkspaceModel` holds one `ProjectRuntime` (each with its own `TabList`)
/// per project.  Switching projects swaps the entire tab+pane area.
///
/// # Registry pruning
/// After each rebuild the registry is pruned to the UNION of surface IDs across
/// ALL projects' ALL tabs.  Background tabs and projects keep their live PTY
/// sessions; only truly closed surfaces are torn down.
///
/// # Session ownership
/// The live PTY lives inside `TerminalView` (AppTerminalView) via its
/// embedded `TerminalSurfaceCoordinator → TerminalSurface`.
/// `SurfaceRegistry` retains both; `prune(keeping:)` tears down removed panes.
final class TerminalViewController: NSViewController {

    // MARK: - State

    /// Shared registry — persists terminal views across re-renders, tab switches,
    /// and project switches.
    private let registry = SurfaceRegistry()

    /// Per-session CPU and memory for the task manager. Inert until its window
    /// opens; see `SessionSampler`.
    let sessionSampler = SessionSampler()
    /// The most recent session → root-pid map, cached from the foreground
    /// probe's background hop. `ZmxRunner.sessionPIDs` blocks, so the task
    /// manager reads this instead of calling it on the main thread.
    private(set) var lastSessionPIDs: [String: Int32] = [:]

    /// Workspace model — ordered list of projects, each owning its own TabList.
    /// Read by AppDelegate (per-project settings resolution at spawn time and
    /// on settings edits); mutation stays in this class.
    private(set) var workspace = WorkspaceModel()

    /// The logical pane tree for the ACTIVE tab in the ACTIVE project.  Mutate
    /// this, then call `rebuildSurfaceNodeView()`.  Declared `internal` so the
    /// `PaneActions` extension (same module) can write it.
    var paneTree: PaneTree {
        get { workspace.activeTabList.activeTree }
        set { workspace.activeTabList.activeTree = newValue }
    }

    /// The currently installed root content view (a `SurfaceNodeView`).
    private var rootContentView: SurfaceNodeView?
    /// The dormant-project placeholder, shown instead of `rootContentView` when
    /// the active project is hibernated.
    private var placeholderView: HibernationPlaceholderView?
    /// The caution strip shown below the tab bar when the active project is a
    /// clone (copy-on-write fork). Nil for ordinary projects.
    private var cloneWarningBanner: CloneWarningBanner?
    private var handoffBanner: HandoffBanner?

    /// The tab bar strip shown above the pane area.
    private var tabBarView: TabBarView?

    /// The project sidebar shown on the left.
    private var sidebarView: SidebarView?

    /// The bottom status strip (cwd · scheme · shell · libghostty version).
    private var statusBarView: StatusBarView?

    /// The command palette overlay, when open.
    private var commandPaletteView: CommandPaletteView?
    /// The read-only file viewer overlay, when open.
    private var fileViewerOverlay: FileViewerOverlay?
    /// Supplies the viewer's config. A provider (like `agentsProvider`) so the
    /// controller never re-reads the config file itself.
    var viewerSettingsProvider: (() -> (highlightCommand: String, maxBytes: Int))?

    /// The `editor` config value (app name or bundle id), or nil when unset.
    /// Supplied by `AppDelegate`, never read from disk here.
    var editorProvider: (() -> String?)?
    /// ⌘-hover/⌘-click path detection over the terminal surfaces.
    private let pathHover = PathHoverTracker()
    /// Bumped per peek request so a slow load (a big file, a slow highlighter)
    /// can't land after a newer click and show the wrong file.
    private var fileViewerRequest = 0

    /// The prefix-key layer's event monitor + engine (nil until the owner
    /// calls `installKeyBindings`).
    private var keyInterceptor: KeyInterceptor?

    /// Copy-mode driver for the focused pane (selection-as-cursor mechanics).
    let copyMode = CopyModeController()

    /// Every pane's agent as the boards show it: the agent core's for zmx
    /// panes (hooks, the mod, terminal signals and the probe), zettyd's for
    /// server panes (`ServerAgentFeed`). What every redraw reads.
    var agentStates = AgentStateSnapshot()
    /// The app's agent core, run for its zmx panes; opened by `AppDelegate`
    /// at launch and closed at terminate.
    var agentCore: AgentCore?
    /// Every call into the core goes through here, so replies reach main in
    /// the order the reports were sent.
    let agentCoreQueue = DispatchQueue(label: "co.webteractive.zetty.agent-core", qos: .userInitiated)
    /// zettyd's socket while Server Panes is on: server panes' agent signals
    /// go there (`reportToServer`). Set by `AppDelegate`.
    var serverAgentSocket: String?
    /// With `zetty-server` on (set by `AppDelegate`): makes a scratch pane
    /// on zettyd for this app (`ServerScratch.make`), its project and pane
    /// ids; nil when zettyd cannot, and the scratch is the app's own.
    /// Blocking: call it off main.
    var makeServerScratch: (@Sendable () -> (project: UUID, pane: UUID)?)?
    /// Keeps the reports to zettyd in the order they were seen.
    let serverReportQueue = DispatchQueue(label: "co.webteractive.zetty.server-reports", qos: .userInitiated)
    /// Watches the hook event sink (`~/.zetty/agent-events.jsonl`).
    private var agentEventWatcher: AgentEventWatcher?
    /// What Zetty's Claude Code mod reports per pane (context fill, cost, rate
    /// limits) — things the hooks above cannot see.
    private var agentUsage = AgentUsageStore()
    private var agentUsageWatcher: AgentUsageWatcher?
    /// Rate limits per ACCOUNT, fed by every Claude pane's snapshot and kept
    /// across launches so an account has a figure with no pane running on it.
    private var accountLimits = AccountLimits()
    /// Where those are kept; set by AppDelegate before the watcher starts.
    var accountLimitsStore: AccountLimitsStore? {
        didSet { if let store = accountLimitsStore { accountLimits = store.load() } }
    }
    /// An agent's turn ended in an API error or a refusal: surface, its
    /// project, and a few words for the notification.
    var onAgentTurnFailed: ((Surface, ProjectRuntime, String) -> Void)?

    /// Foreground command per preserved pane, from the zmx/ps probe. This is
    /// the identity used for tab logos/names; hook events only drive the
    /// status dots. Known agents get brand logos; other tools (vim, nano)
    /// get one when we bundle it.
    private(set) var foregroundBySurface: [UUID: String] = [:]
    private var foregroundPollTimer: Timer?

    /// Slow re-probe of the focused pane's git state. The per-refresh probe is
    /// gated on the directory changing, so this is what still notices a commit,
    /// a branch switch, or a file edit made inside the pane.
    private var gitRefreshTimer: Timer?

    /// Broadcast (synchronized input) is per-project and Off by default. The
    /// active project's scope is read/written through these (AppDelegate owns
    /// the persisted per-project store).
    var broadcastScopeProvider: ((ProjectRuntime) -> BroadcastScope)?
    var onSetBroadcastScope: ((ProjectRuntime, BroadcastScope) -> Void)?
    var broadcastScope: BroadcastScope { broadcastScopeProvider?(workspace.activeProject) ?? .off }
    /// Another Mac's project broadcasts on its own Tab-only switch (phase 4).
    var isBroadcasting: Bool {
        if let remote = shownRemoteProject { return remote.isBroadcasting }
        return broadcastScope.isActive
    }

    /// The pinned libghostty-spm version (no runtime version API is exposed).
    /// Keep in sync with `Project.swift`'s package requirement.
    static let libghosttyVersion = "2.2.2026122402"

    /// Build identity for the status bar: the marketing version (`CFBundle
    /// ShortVersionString`) for clean builds — every release DMG and any clean
    /// local build. A dirty (WIP) build instead shows the short git commit with
    /// a `*` suffix (stamped by the "Stamp build commit" phase) for precise
    /// identity; `dev` when neither is available.
    static let buildStamp: String = {
        let info = Bundle.main.infoDictionary
        let commit = (info?["ZettyBuildCommit"] as? String) ?? ""
        // A dirty (WIP) build shows its commit for precise identity; a clean
        // build — every release DMG, and any clean local build — shows the
        // marketing version instead.
        if commit.hasSuffix("*") { return commit }
        if let version = info?["CFBundleShortVersionString"] as? String, !version.isEmpty {
            return version
        }
        return commit.isEmpty ? "dev" : commit
    }()

    /// Background queue + debounce for `git` probes feeding the status bar.
    private let gitQueue = DispatchQueue(label: "co.webteractive.zetty.git", qos: .utility)
    private var gitProbeWork: DispatchWorkItem?

    /// The directory the status bar's git pill currently reflects, so a status-bar
    /// refresh that didn't change directory doesn't spawn another `git` process.
    /// `refreshStatusBar` runs on every title tick; probing per call meant one
    /// subprocess per tick for a branch name that almost never changes.
    private var lastGitProbeDirectory: String?

    // MARK: - Coalesced chrome refresh

    /// Which parts of the chrome a coalesced refresh still owes.
    private struct ChromeRefreshNeeds {
        var tabBar = false
        var sidebar = false
        /// The status bar alone (in tile mode, the tile footers). A tab-bar
        /// refresh reaches it too, but returns early in tile mode and
        /// re-evaluates every pill on the way.
        var statusBar = false
        var isEmpty: Bool { !tabBar && !sidebar && !statusBar }
    }

    private var chromeNeeds = ChromeRefreshNeeds()
    private var chromeRefreshScheduled = false

    /// How long a title-driven refresh waits for more of its kind. Agent CLIs
    /// animate a spinner glyph in their terminal title, so a busy workspace
    /// emits title changes many times a second per pane; each one used to
    /// rebuild the tab bar and reload the whole sidebar synchronously.
    private static let chromeRefreshInterval: TimeInterval = 0.1

    /// Marks the chrome dirty and refreshes ONCE on the next tick.
    ///
    /// High-frequency, machine-driven refreshes (terminal titles, the
    /// foreground-process probe, agent hook events) must come through here.
    /// User-driven changes still call `refreshTabBar()`/`refreshSidebar()`
    /// directly so the UI reacts to input in the same run-loop turn.
    func setNeedsChromeRefresh(tabBar: Bool = false, sidebar: Bool = false, statusBar: Bool = false) {
        if tabBar { chromeNeeds.tabBar = true }
        if sidebar { chromeNeeds.sidebar = true }
        if statusBar { chromeNeeds.statusBar = true }
        guard !chromeNeeds.isEmpty, !chromeRefreshScheduled else { return }
        chromeRefreshScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.chromeRefreshInterval) { [weak self] in
            guard let self else { return }
            self.chromeRefreshScheduled = false
            let needs = self.chromeNeeds
            self.chromeNeeds = ChromeRefreshNeeds()
            // refreshTabBar refreshes the status bar too, so don't double up.
            if needs.tabBar { self.refreshTabBar() }
            if needs.sidebar { self.refreshSidebar() }
            if needs.statusBar, !needs.tabBar || self.tileMode { self.refreshStatusBar() }
            // Agent presence decides the gutter's refresh button, and it
            // changes between rebuilds. One boolean per visible pane, never a
            // rebuild — tree updates stay inside the pane's own view.
            self.updatePaneRefreshButtons()
            // Explicitly, not through `refreshStatusBar`: in tile mode
            // `refreshTabBar` returns before it reaches the status bar, so the
            // footers would otherwise never see a `cd`. Only when some pane
            // actually reported a change, so an idle grid costs nothing.
            if self.tileMode, self.tileDirectories.hasDirty { self.refreshTileStatusLines() }
        }
    }

    /// Retunes each visible pane's refresh button to its current agent state.
    private func updatePaneRefreshButtons() {
        // Tile mode replaces the pane area, so `rootContentView` holds no leaf
        // containers at all while the grid is up — walking only it is why the
        // button never appeared for a workspace that lives in tile mode.
        if tileMode, let grid = tileGridView {
            grid.updateStatuses { [weak self] id in self?.tileStatus(for: id) ?? .idle }
            grid.updateRefreshButtons { [weak self] id in
                guard let self else { return false }
                // A restart in flight keeps its button: the probe stops seeing
                // the agent the instant it quits, which would otherwise hide
                // the spinner halfway through its own animation.
                return (self.relaunchingAgents[id] != nil) || self.canRefreshAgent(surfaceID: id)
            }
            resolveMissingResumeCommands(for: tileFocusableIDs)
            return
        }
        guard let root = rootContentView else { return }
        let leaves = Self.leafContainers(in: root)
        for leaf in leaves {
            leaf.setRefreshVisible((relaunchingAgents[leaf.surfaceID] != nil)
                                   || canRefreshAgent(surfaceID: leaf.surfaceID))
            leaf.setHandoffVisible(agentJobs[leaf.surfaceID] == nil
                                   && canHandOffAgent(surfaceID: leaf.surfaceID))
        }
        resolveMissingResumeCommands(for: leaves.map(\.surfaceID))
    }

    private static func leafContainers(in view: NSView) -> [LeafContainerView] {
        if let leaf = view as? LeafContainerView { return [leaf] }
        return view.subviews.flatMap { leafContainers(in: $0) }
    }

    /// The container that wraps the tab-bar + pane area (right side of the split).
    private var contentContainer: NSView?

    /// The 1pt divider between the sidebar and content (retained so it can be
    /// recolored when the scheme changes).
    private var separatorView: NSView?

    /// Sidebar geometry. The edge constraint pins the sidebar to its window
    /// side (leading or trailing per `sidebarPosition`) and is animated to
    /// collapse it; the width constraint is user-draggable within
    /// `SidebarMetrics` bounds. All position-dependent constraints are kept so
    /// a runtime position change can re-pin in place.
    private var sidebarWidth: CGFloat = SidebarMetrics.defaultWidth
    private var sidebarEdgeConstraint: NSLayoutConstraint?
    private var sidebarWidthConstraint: NSLayoutConstraint?
    /// Required ceiling paired with `sidebarWidthConstraint`'s low-priority
    /// equality — see `applySidebarLayout()` for why it is a second constraint.
    private var sidebarWidthCeiling: NSLayoutConstraint?
    private var sidebarLayoutConstraints: [NSLayoutConstraint] = []
    private var sidebarResizeHandle: SidebarResizeHandle?
    private var sidebarCollapsed = false
    /// Whether the collapsed sidebar is currently floating OVER the content
    /// rather than pushing it aside. Transient — only `sidebarCollapsed` is
    /// persisted, so a relaunch never restores a half-open drawer.
    private var sidebarDrawerOpen = false
    private var sidebarScrim: SidebarScrimView?
    private var sidebarPinButton: NSButton?
    /// Held explicitly: this constraint lives on the common ancestor, not on
    /// the button, so it cannot be found by filtering `pin.constraints`.
    private var sidebarPinEdgeConstraint: NSLayoutConstraint?
    /// Live only while the drawer is open, so Esc closes it without adding a
    /// permanent key path or a third table to `KeyBindingEngine`.
    private var sidebarDrawerKeyMonitor: Any?

    /// `zetty-sidebar-hibernating`: whether the sidebar lists hibernated projects.
    var showsHibernatingInSidebar = false {
        didSet { sidebarView?.showsHibernating = showsHibernatingInSidebar }
    }

    /// Flips `zetty-sidebar-hibernating` from ⌘K: the owner saves the key and
    /// applies it back here.
    var onSetHibernatingInSidebar: ((Bool) -> Void)?

    /// Which window side the sidebar sits on (config `sidebar-position`).
    /// Settable before the view loads; changing it afterwards re-pins live.
    var sidebarPosition: SidebarPosition = .left {
        didSet {
            guard isViewLoaded, oldValue != sidebarPosition else { return }
            applySidebarLayout()
        }
    }

    /// Read/unread bookkeeping for the attention bell (visiting a pane marks
    /// its current attention episode read; session-scoped, not persisted).
    private var attentionInbox = AttentionInbox()
    /// Where the inbox persists. Set by `AppDelegate` at launch, which loads it;
    /// nothing reads it into the badge until the startup replay has run.
    var attentionInboxStore: AttentionInboxStore? {
        didSet {
            if let snapshot = attentionInboxStore?.load() {
                attentionInbox = AttentionInbox(snapshot: snapshot)
            }
        }
    }
    private var savedAttentionSnapshot: AttentionInboxSnapshot?

    /// KVO token for observing `window.firstResponder`.
    private var firstResponderObservation: NSKeyValueObservation?

    /// Called after any change that affects persisted workspace state (tab
    /// add/close, split/close, project add/move, rename). The owner (AppDelegate)
    /// uses this to autosave, so the on-disk workspace always reflects the
    /// current arrangement — surviving crashes/force-quits, not just clean quit.
    var onWorkspaceDidChange: (() -> Void)?

    /// Called to switch to a specific color scheme (owner applies + persists).
    var onSelectScheme: ((ZColorScheme) -> Void)?

    /// Called to cycle to the next color scheme (⌘⇧T).
    var onCycleScheme: (() -> Void)?
    /// The status-bar "update available" pill was clicked.
    var onUpdatePillClicked: (() -> Void)?
    /// The status-bar "reinstall CLI" pill was clicked.
    var onCLIReinstallClicked: (() -> Void)?

    /// Shows/hides the status-bar update pill (driven by AppDelegate's checker).
    func showUpdate(_ update: AvailableUpdate?) {
        statusBarView?.setUpdate(update)
    }

    /// Reflects the CLI symlink status in the status bar (pill when stale).
    func showCLIStatus(_ status: CLIStatus) {
        statusBarView?.setCLIStatus(status)
    }

    /// Called to switch the appearance axis (system / dark / light).
    var onSetAppearance: ((AppearanceMode) -> Void)?

    /// Called to cycle the appearance axis (status-bar switcher).
    var onCycleAppearance: (() -> Void)?

    /// Supplies the current appearance-mode display name ("System"/"Dark"/"Light").
    var appearanceModeName: (() -> String)?

    /// Ghostty config (user's ghostty file + `ghostty.*` passthrough). Set by the
    /// owner before the view loads so the first panes pick it up.
    var ghosttyConfiguration: TerminalConfiguration?

    /// When set, new panes launch this command instead of the default shell
    /// (session preservation: `zmx attach zetty-<id>`). Affects NEW panes only.
    var sessionCommandProvider: ((UUID) -> String?)? {
        didSet {
            registry.surfaceCommand = sessionCommandProvider.map { provider in
                { surface in provider(surface.id) }
            }
        }
    }

    /// Panes on Zetty's own server (`Surface.onServer`): their terminals,
    /// capture and teardown. Set by the owner before the view loads.
    var serverPanes: ServerPaneHost?
    /// A visibility pass is queued (`setNeedsPaneVisibility`).
    var paneVisibilityQueued = false

    /// The pane's terminal view if it was built, never building one.
    func builtTerminalView(_ id: UUID) -> NSView? {
        registry.existingView(id)
    }

    /// When set and non-nil for a surface, the pane's terminal is fed by the
    /// host (a server pane) instead of a program: see
    /// `SurfaceRegistry.surfaceBackend`.
    var surfaceBackendProvider: ((Surface) -> TerminalSessionBackend?)? {
        didSet { registry.surfaceBackend = surfaceBackendProvider }
    }

    /// The server sessions of every server pane in the workspace, hibernated
    /// projects' included.
    var serverSessionNames: [String] {
        workspace.projects.flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces } }
            .filter(\.onServer).map { ServerPanes.sessionName(for: $0.id) }
    }

    /// When set, new panes get these environment variables (per-project env
    /// from settings). Affects NEW panes only — a preserved zmx session
    /// captures its env at first creation.
    ///
    /// Takes the whole `Surface`, not just its id: the pane's own account is a
    /// field on it, and re-deriving that from the id would mean a workspace-wide
    /// pane scan on every spawn.
    var surfaceEnvironmentProvider: ((Surface) -> [String: String]?)? {
        didSet { registry.surfaceEnvironment = surfaceEnvironmentProvider }
    }

    /// Called with surface IDs removed by an explicit close (pane/tab/project),
    /// so their persistent sessions can be killed. App quit never fires this.
    ///
    /// This is the FAST path — it ends a session the moment the user closes
    /// something. It is deliberately not the only path: see
    /// `reconcileSessions()`, which is the actual guarantee.
    var onSurfacesClosed: (([UUID]) -> Void)?

    /// Called when the zmx migration replaces a pane in place (old id, new
    /// id), so the new pane keeps the old one's path (`ServerPanes.ExistingPanes`).
    var onPaneReplaced: ((UUID, UUID) -> Void)?

    /// Called as a project is put away (hibernated), with its panes: a
    /// switched project's are forgotten from `ServerPanes.ExistingPanes`
    /// then, so they wake on the server even before the next save.
    var onProjectPutAway: ((ProjectRuntime, [UUID]) -> Void)?

    /// Hibernation's teardown: with `exits`, the core types `exit` into idle
    /// shells first; the rest are killed, and it calls back on main once
    /// every session is gone. Wired only when zmx exists; without it
    /// hibernation falls back to `onSurfacesClosed`.
    var onSurfacesHibernating: (([AgentCore.TeardownAsk], _ exits: Bool,
                                 @escaping @MainActor () -> Void) -> Void)?

    /// What a teardown is told of each pane: its session, and its hook state
    /// (a busy agent is never typed `exit`).
    func teardownAsks(_ panes: [UUID]) -> [AgentCore.TeardownAsk] {
        panes.map {
            AgentCore.TeardownAsk(session: SessionPersistence.sessionName(for: $0),
                                  status: agentState(for: $0).status.flatMap(AgentCore.State.init(status:)))
        }
    }

    /// Panes of a hibernated project whose sessions are still ending. Their
    /// surfaces stay in `retainedSurfaceIDs` until then: freeing a surface
    /// whose `zmx attach` client is still live can block the main thread (why
    /// `free-background-panes-after` is disabled).
    private var surfacesAwaitingTeardown: Set<UUID> = []
    /// Surfaces whose teardown finished: the next prune frees them. Without
    /// this the release's own rebuild would hold them again, forever.
    private var surfacesReleasedFromTeardown: Set<UUID> = []
    /// Projects woken during their own teardown; woken once it finishes, so
    /// the fresh shells never attach to a session that is about to die.
    private var wakeAfterTeardown: [UUID: PendingWake] = [:]

    /// A wake that has to wait for its project's teardown.
    private struct PendingWake {
        /// The active project when the wake was asked for. If the user has
        /// moved on by the time it runs, it wakes in place rather than pulling
        /// them back to it seconds later.
        let activeAtRequest: UUID
        /// False for a background verb (`ensurePaneIsLive`), which promises
        /// never to move the user's view — it must not switch to the project
        /// seconds later either.
        let movesView: Bool
        /// What the caller wanted to do with the woken project — `focus`
        /// landing on its pane. Runs once it is awake.
        var then: [() -> Void] = []
    }

    // NOTE: `registry.onSurfacesRemoved` is deliberately left unset. Surfaces
    // leaving the registry means their GPU resources are freed — it does NOT
    // mean their sessions should die. Those were once the same event, which was
    // wrong in both directions: a pane closed before it was ever viewed had no
    // pair to prune, so its session leaked forever (a rogue shell), and freeing
    // a background project's surfaces to reclaim memory was impossible without
    // killing them. Session lifetime now follows *model ownership* only.

    // MARK: - Session reconciliation (the no-rogue-process guarantee)

    /// Kills every `zetty-*` zmx session that no surface in the workspace owns.
    ///
    /// Ownership is `WorkspaceModel.sessionOwnerSurfaceIDs` — ALL projects,
    /// hibernated included — so this can never kill a session that some pane
    /// still refers to, however dormant that pane is. It is idempotent and
    /// cheap (one `zmx list`), which is what lets it run as a sweep rather than
    /// relying on every close path remembering to clean up.
    ///
    /// Deliberately structural: the previous design needed an explicit
    /// `onSurfacesClosed` call at each of six close sites, and the two GUI ones
    /// (⌘W and the per-pane ×) simply didn't have it.
    func reconcileSessions() {
        let owned = sessionOwnerSurfaceIDs        // read on main; workspace is main-only
        let projects = Set(workspace.projects.map(\.settingsKey))
        endLeftoverSessionsOfHibernatedProjects()
        // A handoff belongs to a pane. A hibernated pane has no surface to
        // prune, so closing it or removing its project reaches no close hook;
        // ownership is asked here, where the cwd files' is. `owned` spans
        // hibernated projects, whose panes are the ones with handoffs.
        cancelOutdatedHibernations()
        let zmx = ZmxRunner.locate()
        let core = agentCore
        DispatchQueue.global(qos: .utility).async { [weak self] in
            if let core { Self.sweepHandoffs(core: core, keeping: Set(owned), projects: projects) }
            let listed = zmx.map { ZmxRunner.listZettySessions(zmxPath: $0) } ?? []
            let candidates = SessionPersistence.orphans(existing: listed, liveSurfaceIDs: owned)
            let names = (try? FileManager.default
                .contentsOfDirectory(atPath: PaneCwdStore.directory.path)) ?? []
            let staleFiles = SessionPersistence.orphanCwdFiles(existing: names, liveSurfaceIDs: owned)
            guard !candidates.isEmpty || !staleFiles.isEmpty else { return }

            // Re-check ownership on main before destroying anything. `owned` was
            // sampled before the `zmx list` above, so a pane created in between
            // would own a session that this pass sees as an orphan — and killing
            // it would take out a brand-new shell, the exact failure this whole
            // mechanism exists to prevent. The model can't change under us here.
            DispatchQueue.main.async {
                guard let self else { return }
                let confirmed = Set(self.sessionOwnerSurfaceIDs.map(SessionPersistence.sessionName(for:)))
                let ownedNow = self.sessionOwnerSurfaceIDs.map { $0.uuidString.lowercased() }
                let killable = candidates.filter { !confirmed.contains($0) }
                let deletable = staleFiles.filter { name in
                    let stem = String(name.dropLast(SessionPersistence.cwdFileSuffix.count)).lowercased()
                    return !ownedNow.contains(stem)
                }
                guard !killable.isEmpty || !deletable.isEmpty else { return }
                DispatchQueue.global(qos: .utility).async {
                    if let zmx, !killable.isEmpty { ZmxRunner.kill(sessions: killable, zmxPath: zmx) }
                    // The cwd files are the same ownership question, so they are
                    // cleared in the same pass — a closed pane used to leave its
                    // `<uuid>.cwd` behind until the next launch wiped the directory.
                    let dir = PaneCwdStore.directory
                    for name in deletable {
                        try? FileManager.default.removeItem(at: dir.appendingPathComponent(name))
                    }
                }
            }
        }
    }

    /// Coalesces reconciliation so a burst of structural changes (closing a tab
    /// of five panes) costs one `zmx list`, and so it lands *after* the model
    /// has settled rather than mid-mutation.
    func setNeedsSessionReconcile() {
        guard !sessionReconcileScheduled else { return }
        sessionReconcileScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in
            guard let self else { return }
            self.sessionReconcileScheduled = false
            self.reconcileSessions()
        }
    }

    private var sessionReconcileScheduled = false

    /// Periodic backstop, so a session orphaned by a path nobody anticipated
    /// lives minutes rather than until the next launch.
    private func startSessionReconcileTimer() {
        sessionReconcileTimer = Timer.scheduledTimer(withTimeInterval: 300, repeats: true) { [weak self] _ in
            self?.reconcileSessions()
        }
    }

    private var sessionReconcileTimer: Timer?

    /// Every surface ID that should be *attached* right now. Hibernated projects
    /// are excluded so their surfaces are pruned (torn down) and never spawn
    /// until woken.
    ///
    /// NOT the set that owns preserved zmx sessions — a hibernated project's
    /// session must keep running. Use `sessionOwnerSurfaceIDs` for orphan
    /// diffing.
    /// What `prune` may NOT free: every awake project's panes, plus whatever
    /// the tile grid is currently showing.
    ///
    /// The tile half is load-bearing. `TileResolution` deliberately does not
    /// check hibernation — a slot keeps pointing at its pane whatever the
    /// project is doing — but `allSurfaceIDs` excludes hibernated projects, so
    /// pruning against that alone frees a tile's surface the instant after
    /// `tileDescriptors()` creates it. The tile then renders `.attaching`, the
    /// spawn queue re-creates it, and the next rebuild frees it again: a pane
    /// that flickers out on every structural change, which is how it was
    /// reported (opening the Sessions drawer rebuilds, so it looked like the
    /// drawer's fault). Attaching a pane to a tile is an explicit request to
    /// see it, so it outranks hibernation's claim on the memory.
    private var retainedSurfaceIDs: Set<UUID> {
        var keep = Set(allSurfaceIDs)
        if tileMode { keep.formUnion(tileFocusableIDs) }
        keep.formUnion(surfacesAwaitingTeardown)
        return keep
    }

    var allSurfaceIDs: [UUID] {
        workspace.projects.filter { !$0.isHibernated }.flatMap { project in
            project.tabList.trees.flatMap { tree in
                tree.layout.surfaces.map(\.id)
            }
        }
    }

    /// Called when libghostty rejected a pane's merged configuration, so the
    /// pane fell back to Zetty's own directives (see
    /// `SurfaceRegistry.onConfigurationRejected`). The argument is ghostty's own
    /// diagnostic, when it reported one.
    var onGhosttyConfigurationRejected: ((String?) -> Void)? {
        didSet {
            let handler = onGhosttyConfigurationRejected
            registry.onConfigurationRejected = { issue in handler?(issue) }
        }
    }

    /// Every surface ID across ALL projects, hibernated included — the panes
    /// whose preserved zmx sessions this workspace owns (for orphan diffing).
    var sessionOwnerSurfaceIDs: [UUID] { workspace.sessionOwnerSurfaceIDs }

    /// A hibernated project owns no sessions. Any it still has — a kill that
    /// failed or was cut short, or one a tile reattached before tiles stopped
    /// spawning dormant panes — is ended here, through the same teardown
    /// hibernation uses, so a wake meanwhile is queued rather than attaching
    /// to a session about to die. `reconcileSessions` calls it on every
    /// structural change and its 300s backstop.
    ///
    /// Only SESSIONS: the panes and their `<uuid>.cwd` files stay owned, since
    /// waking reopens each pane at that directory. That is why the orphan pass
    /// below still diffs against `sessionOwnerSurfaceIDs`.
    private func endLeftoverSessionsOfHibernatedProjects() {
        // Server sessions are looked for only while the server is on: with it
        // off nothing could end them (a launch with it on reaps them).
        let server = serverPanes.flatMap { $0.serverEnabled ? $0 : nil }
        let zmx = ZmxRunner.locate()
        guard let teardown = onSurfacesHibernating, zmx != nil || server != nil else { return }
        let dormant = workspace.projects.filter(\.isHibernated).map { project in
            (project, project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
                .filter { !surfacesAwaitingTeardown.contains($0) })
        }.filter { !$0.1.isEmpty }
        guard !dormant.isEmpty else { return }
        let socket = server?.socket
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let listed = Set(zmx.map { ZmxRunner.listZettySessions(zmxPath: $0) } ?? [])
            // A server kill that failed during hibernate leaves its holder:
            // read from the holders' files, no server call.
            let serverLive: Set<String> = socket.map { Set(ServerPane.holderPIDs(socket: $0).keys) } ?? []
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard let self else { return }
                    for (project, panes) in dormant {
                        // Re-checked on main: woken meanwhile, or already being
                        // torn down, and it is not ours to end.
                        guard project.isHibernated else { continue }
                        let found = ServerPanes.leftovers(
                            panes: panes.filter { !self.surfacesAwaitingTeardown.contains($0) },
                            zmxListed: listed, serverLive: serverLive)
                        let alive = found.alive
                        guard !alive.isEmpty else { continue }
                        // Hibernate forgot them; routed again, the teardown
                        // ends them through the server and waits.
                        if !found.onServer.isEmpty { server?.register(found.onServer) }
                        ZettyLog.lifecycle.log("reconcile: ending \(alive.count) leftover "
                            + "session(s) of hibernated project")
                        // Dormant panes are typed nothing: killed straight away.
                        self.runTeardown(teardown, asks: self.teardownAsks(alive), exits: false,
                                         panes: alive, of: project)
                    }
                }
            }
        }
    }

    /// A pane's agent as its board shows it — kind, status, and the harness
    /// session it last reported. Read by the restart-recovery tally.
    func agentState(for surfaceID: UUID) -> AgentState {
        agentStates.state(for: surfaceID)
    }

    /// Every pane the foreground probe currently sees running an agent, with
    /// the directory that agent is working in.
    ///
    /// Hook-independent: this is the probe that drives tab identity, so it
    /// reports a long-running agent that has never fired a hook — exactly the
    /// pane restart recovery would otherwise have no session id for. The cwd
    /// is resolved the same way `statusSnapshot` resolves it, so the two can
    /// never disagree about where a pane is.
    func agentPanes() -> [(surface: UUID, cwd: String, agent: AgentKind)] {
        var found: [(surface: UUID, cwd: String, agent: AgentKind)] = []
        for project in workspace.projects {
            for tree in project.tabList.trees {
                for surface in tree.layout.surfaces {
                    guard let command = foregroundBySurface[surface.id], !command.isEmpty,
                          let kind = AgentRegistry.match(command: command)?.kind else { continue }
                    found.append((surface: surface.id, cwd: cachedDirectory(for: surface), agent: kind))
                }
            }
        }
        return found
    }

    /// Queues commands to be typed into panes once they spawn (same path as
    /// layout-template startup commands). In-memory only.
    ///
    /// `asAgentResume` marks them as restart-recovery resumes, which are only
    /// delivered into a pane whose session came back EMPTY — see
    /// `guardedResumeSurfaces`.
    func queueStartupCommands(_ commands: [UUID: String], asAgentResume: Bool = false) {
        pendingStartupCommands.merge(commands) { _, new in new }
        if asAgentResume { guardedResumeSurfaces.formUnion(commands.keys) }
    }

    /// Called to reload configuration from disk (⇧⌘,).
    var onReloadConfig: (() -> Void)?

    /// Called to open the Settings window (sidebar gear; ⌘, equivalent).
    var onOpenSettings: (() -> Void)?

    /// Opens Settings straight to one of its panes — the palette's per-pane
    /// entries.
    var onOpenSettingsTab: ((SettingsWindowController.Tab) -> Void)?

    /// Runs the App menu's update check.
    var onCheckForUpdates: (() -> Void)?

    /// App menu Quit: leaves preserved zmx sessions for the next launch.
    var onQuitApp: (() -> Void)?

    /// App menu full shutdown: ends every preserved session too (confirms).
    var onShutdownApp: (() -> Void)?

    // MARK: - View lifecycle

    override func loadView() {
        view = NSView()
        view.wantsLayer = true
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        // Terminal surfaces must adopt the active palette before the first pane
        // is created (see SurfaceRegistry.terminalTheme).
        registry.terminalTheme = ZTheme.current.terminalTheme()
        registry.terminalConfiguration = ghosttyConfiguration
        view.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        setupSidebarAndContent()
        setupTabBar()
        setupStatusBar()
        rebuildSurfaceNodeView()
        refreshSidebar()
        refreshStatusBar()

        // Refresh the tab bar whenever any live surface reports a title or
        // working-directory change so the active tab's name stays current.
        registry.onTerminalSignal = { [weak self] id, signal in
            self?.handleTerminalSignal(signal, surfaceID: id)
        }
        registry.onTitleChange = { [weak self] id in
            guard let self else { return }
            // A fresh live title supersedes any staleness mark. Fresh means
            // changed: this also fires for a cwd change, with the tool's old
            // title still standing.
            if let surface = self.surface(with: id), let live = self.registry.title(for: surface),
               live != self.suppressedLiveTitles[id] {
                self.staleTitleSurfaces.remove(id)
                self.suppressedLiveTitles[id] = nil
            }
            self.persistTitle(for: id)
            // This subscription fires for a cwd change as well as a title, so
            // it is what tells a tile footer its directory may have moved.
            if self.tileMode { self.tileDirectories.markDirty(id) }
            // Coalesced: an animating agent title fires this many times a second.
            self.setNeedsChromeRefresh(tabBar: true, sidebar: true)
            // The subscription fires once when the pane's surface pair is
            // created, which makes this a reliable per-pane one-shot hook.
            self.nudgeAfterReattach(id)
            self.injectStartupCommandIfPending(id)
        }

        // Back into the mode the last quit left, now that there are views to
        // put the grid in. `setTileMode` rather than the flag alone, so focus
        // seeding and the pane spawn queue run as they do for ⇧⌘G.
        if pendingTileMode {
            pendingTileMode = false
            setTileMode(true)
        }

        startAgentEventWatcher()
        startAgentUsageWatcher()
        startForegroundPolling()
        startGitRefreshPolling()
        startSessionReconcileTimer()
    }

    /// Re-probes the focused pane's git state on a slow cadence. Skipped while
    /// Zetty is in the background — the pill isn't visible and the next tick
    /// after reactivation catches up.
    private func startGitRefreshPolling() {
        gitRefreshTimer = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            guard let self, NSApp.isActive else { return }
            // While the grid is up the bar shows no git; the tile footers do.
            if self.tileMode {
                // A scheduled Timer fires on the main run loop.
                MainActor.assumeIsolated { self.tileGitProber.refreshAll() }
                return
            }
            guard let statusBar = self.statusBarView, !statusBar.isHidden,
                  let directory = self.lastGitProbeDirectory else { return }
            self.scheduleGitProbe(for: directory,
                                  surfaceID: self.statusBarSurface?.id,
                                  force: true)
        }
    }

    /// Polls which known agent CLI is in the foreground of each preserved
    /// pane's zmx session. Cheap (one `zmx list` + one `ps` every few seconds,
    /// off-main); a no-op when zmx isn't installed or no sessions exist.
    private func startForegroundPolling() {
        pollForegroundAgents()
        foregroundPollTimer = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in
            self?.pollForegroundAgents()
        }
    }

    private func pollForegroundAgents() {
        // Before the occlusion check: a covered window's panes go hidden too.
        setNeedsPaneVisibility()
        // Drain every live pane's Ghostty mailbox first, visible or not.
        // libghostty-spm ticks a pane only while its view is attached and the
        // app is active, so a pane in another project (or all of them, with
        // Zetty in the background) queued its notifications, progress and
        // bells until shown, then delivered the backlog stamped as new.
        // Draining here bounds that to one tick (`drainMailboxes`).
        // What a drain delivers happened at some point since the last one,
        // so it is stamped with that earliest time (`drainedSignalStamp`).
        let drainedAt = Date().timeIntervalSince1970
        drainedSignalStamp = lastMailboxDrain ?? drainedAt
        registry.drainMailboxes(of: Set(allSurfaceIDs))
        drainedSignalStamp = nil
        lastMailboxDrain = drainedAt
        // Probe while the window is on screen, not only while Zetty is the
        // active app: a window beside or behind another app still shows tab
        // names and dots, and they froze until you clicked back in. Skipped
        // only when nothing of Zetty can be seen.
        guard view.window?.occlusionState.contains(.visible) == true else { return }
        let ids = allSurfaceIDs
        // Panes closed (or their projects hibernated) since the last tick.
        pruneClosedPaneState(keeping: Set(ids))
        // One tick at a time: with zmx or ps slow, overlapping ticks would
        // count two misses a second apart and end a live agent early.
        guard !foregroundPollInFlight else { return }
        foregroundPollInFlight = true
        let zmx = ZmxRunner.locate()
        let wanted = Set(ids.map(SessionPersistence.sessionName(for:)))
        // The core's board reads zmx panes only: a server pane's agent is
        // zettyd's to read (`ServerAgentFeed`).
        let zmxPanes = ids.filter { workspace.surface(with: $0)?.onServer != true }
        let core = agentCore
        let coreQueue = agentCoreQueue
        DispatchQueue.global(qos: .utility).async { [weak self] in
            // Each pane's cwd file, read here rather than on main: a stat and
            // a read per pane every tick.
            var cwdFiles: [UUID: StampedPath] = [:]
            for id in ids { cwdFiles[id] = PaneCwdStore.readStamped(id) }
            DispatchQueue.main.async { self?.ingestCwdFiles(cwdFiles, for: ids) }
            // Bounded: a hung zmx must not freeze identity for good. With no
            // zmx, the server panes' holders still name their programs.
            let onServer = ZmxRunner.servers.sessionPIDs()
            guard zmx != nil || !onServer.isEmpty else {
                DispatchQueue.main.async { self?.foregroundPollInFlight = false }
                return
            }
            let listed = zmx.map { ZmxRunner.sessionPIDsIfListed(zmxPath: $0, timeout: 2) } ?? onServer
            // The reading's own time: an agent ends when ps saw the shell, not
            // when main got round to it (a SessionStart in between counts).
            let readAt = Date().timeIntervalSince1970
            guard let listed, let ps = ZmxRunner.psSnapshot(timeout: 2) else {
                // No answer: keep the last reading once, then stop trusting
                // it — an unprobed pane falls back to reports, never to a
                // stale identity.
                DispatchQueue.main.async {
                    self?.foregroundPollInFlight = false
                    self?.foregroundProbeFailed()
                }
                return
            }
            // Sessions `zmx list` skipped or couldn't reach (another zmx
            // version) still have a shell under their daemon.
            let pids = SessionPersistence.sessionPIDs(listed: listed,
                                                      daemons: ZmxDaemons.daemons(psOutput: ps),
                                                      wanted: wanted)
            DispatchQueue.main.async { self?.foregroundProbeFailures = 0 }
            // Its OWN main hop, deliberately. The one below returns early when
            // foreground identities are unchanged — which is most ticks — and
            // sampling from inside it would freeze the CPU column exactly when
            // nothing about the tab names happened to change.
            DispatchQueue.main.async { [weak self] in
                self?.lastSessionPIDs = pids
                self?.sessionSampler.ingest(psOutput: ps, sessionPIDs: pids, at: Date())
            }
            // Each session shell's own folder (`ProcessDirectory`): what a
            // pane without a cwd file goes by (never OSC 7, which output can
            // carry).
            var shellFolders: [UUID: String] = [:]
            for id in ids {
                guard let pid = pids[SessionPersistence.sessionName(for: id)] else { continue }
                shellFolders[id] = ProcessDirectory.current(of: pid)
            }
            DispatchQueue.main.async { self?.ingestShellFolders(shellFolders, for: ids, at: readAt) }
            var commands: [UUID: String] = [:]
            for id in ids {
                guard let pid = pids[SessionPersistence.sessionName(for: id)] else { continue }
                // "" = probed and found an idle shell / nothing running. The
                // distinction matters: a probed-idle pane must NOT fall back
                // to hook-detected identity (hooks are cwd-fuzzy and sticky —
                // a claude that once ran in the same cwd would wrongly brand
                // an idle pane with its logo).
                commands[id] = ForegroundProcess.command(forSessionPID: pid, psOutput: ps) ?? ""
            }
            // Every tick, changed or not: two empty readings in a row end an
            // agent that died without reporting (the core's board). The core
            // reads this tick's table, not a second ps.
            ZmxPaneHost.share(ps: ps, at: readAt)
            let observed = Self.observe(
                zmxPanes.map { AgentCore.Reading(pane: $0.uuidString,
                                                 sessionPid: pids[SessionPersistence.sessionName(for: $0)]) },
                at: readAt, core: core, queue: coreQueue)
            DispatchQueue.main.async {
                guard let self else { return }
                self.foregroundPollInFlight = false
                var ended = false
                for (change, moved) in observed {
                    self.agentStates.apply(change)
                    if moved { ended = true }
                }
                if ended {
                    self.setNeedsChromeRefresh(tabBar: true, sidebar: true)
                    self.publishAttentionCount()
                }
                // After a failed probe cleared the readings, compare with
                // the last real ones: against nothing, every idle pane read
                // as "just went idle" and lost its title (release review,
                // 2026-11-20).
                let previous = self.foregroundBeforeProbeFailure ?? self.foregroundBySurface
                self.foregroundBeforeProbeFailure = nil
                guard previous != commands || self.foregroundBySurface != commands else { return }
                self.foregroundBySurface = commands
                // A pane still on an older zmx may have just come to rest.
                self.setNeedsZmxMigrationPass()
                // A pane that just went idle keeps whatever title its tool
                // last emitted (ghostty never resets titles) — mark it stale
                // so the tab falls back to the directory until the terminal
                // emits a fresh title.
                for (id, command) in commands where command.isEmpty && previous[id] != "" {
                    self.markTitleStale(id)
                }
                // An agent identified after its title arrived: persist the
                // title again, now without its status glyph.
                for (id, command) in commands where !command.isEmpty && previous[id] != command {
                    self.persistTitle(for: id)
                }
                // The pane's foreground process is no longer that account's
                // agent, so the `zetty run` it was launched by has ended.
                for (id, command) in commands {
                    // A restart quits the agent on purpose and brings it back
                    // under the same login (see `resumeLogin`), so the
                    // gap is not the `zetty run` ending.
                    guard !(self.relaunchingAgents[id] != nil),
                          let surface = self.workspace.surface(with: id),
                          let running = surface.runningAccountID
                    else { continue }
                    // A hook can report the DEFAULT login, which belongs to no
                    // one harness — it lasts while any of them holds the pane.
                    let harnesses: [String]
                    if running == AgentAccountSupport.defaultID {
                        harnesses = SpawnableAgent.accountCapable.map(\.defaultCommand)
                    } else if let account = self.accountsProvider?()
                                .first(where: { $0.id == running }),
                              let agent = SpawnableAgent.byID(account.agentID) {
                        harnesses = [agent.defaultCommand]
                    } else {
                        continue
                    }
                    if harnesses.contains(command) {
                        self.runningAccountHolds.removeValue(forKey: id)
                        continue
                    }
                    // Same for a recovery resume still on its way.
                    if let until = self.runningAccountHolds[id], Date() < until { continue }
                    self.runningAccountHolds.removeValue(forKey: id)
                    self.updateSurfaceAnywhere(id) { $0.runningAccountID = nil }
                }
                self.setNeedsChromeRefresh(tabBar: true, sidebar: true)
            }
        }
    }

    /// Consecutive probe ticks with no answer from zmx or ps.
    private var foregroundProbeFailures = 0
    /// The panes the last prune kept, to recount attention when they change.
    private var lastPrunedPaneIDs: Set<UUID> = []
    /// The readings a failed probe cleared, until the next one succeeds.
    private var foregroundBeforeProbeFailure: [UUID: String]?
    /// A probe tick is out (off-main); the next waits for it.
    private var foregroundPollInFlight = false

    /// Takes the cwd files read off-main and persists each pane's folder
    /// where it moved.
    private func ingestCwdFiles(_ files: [UUID: StampedPath], for ids: [UUID]) {
        for id in ids {
            cwdFileStamps[id] = files[id]
            refreshCurrentDirectory(id)
        }
    }

    /// Stamps each shell's folder with the reading's time when it moved, and
    /// keeps the earlier stamp while it stays put, so an agent's later
    /// report of its own folder (a worktree) still wins.
    private func ingestShellFolders(_ folders: [UUID: String], for ids: [UUID], at readAt: TimeInterval) {
        for id in ids {
            guard let path = folders[id] else { shellFolderStamps[id] = nil; continue }
            guard shellFolderStamps[id]?.path != path else { continue }
            shellFolderStamps[id] = StampedPath(path: path, at: readAt)
            refreshCurrentDirectory(id)
        }
    }

    /// Drops per-pane state for panes no longer in the workspace (closed, or
    /// in a hibernated project): the status board, folder stamps and stale
    /// titles were otherwise kept for every pane ever opened.
    private func pruneClosedPaneState(keeping ids: Set<UUID>) {
        // Panes went (closed, or their project hibernated): whoever was
        // waiting among them no longer counts on the bell or the badge.
        if ids != lastPrunedPaneIDs {
            lastPrunedPaneIDs = ids
            publishAttentionCount()
            pruneAgentCore(keeping: ids)
        }
        agentStates.prune(source: .zmx, keeping: ids)
        agentStates.prune(source: .server, keeping: ids)
        agentCwdStamps = agentCwdStamps.filter { ids.contains($0.key) }
        cwdFileStamps = cwdFileStamps.filter { ids.contains($0.key) }
        shellFolderStamps = shellFolderStamps.filter { ids.contains($0.key) }
        suppressedLiveTitles = suppressedLiveTitles.filter { ids.contains($0.key) }
        staleTitleSurfaces.formIntersection(ids)
    }

    private func foregroundProbeFailed() {
        foregroundProbeFailures += 1
        guard foregroundProbeFailures >= 2, !foregroundBySurface.isEmpty else { return }
        foregroundBeforeProbeFailure = foregroundBySurface
        foregroundBySurface = [:]
        setNeedsChromeRefresh(tabBar: true, sidebar: true)
    }

    /// Tab-name identity for a pane. The probe is authoritative for any pane
    /// it examined ("" = probed, idle — no identity); the hook-detected agent
    /// only covers panes the probe can't see (no zmx session).
    private func agentIdentity(for surface: Surface?) -> AgentKind? {
        guard let surface else { return nil }
        if let command = foregroundBySurface[surface.id] {
            guard !command.isEmpty else { return nil }
            return AgentRegistry.match(command: command)?.kind
        }
        return agentState(for: surface.id).kind
    }

    /// The agent's display name for tab text, lowercased ("claude code").
    private func agentDisplayName(for surface: Surface?) -> String? {
        guard let surface, let kind = agentIdentity(for: surface) else { return nil }
        let descriptor = AgentRegistry.all.first { $0.kind == kind }
        return (descriptor?.displayName ?? kind.displayName).lowercased()
    }

    /// The pane's tool logo: agent brand mark (bundled SVG or glyph), or a
    /// bundled logo for other tools (vim, nano). Nil → the tab shows the name
    /// prefix / emitted title instead.
    private func agentIcon(for surface: Surface?) -> NSImage? {
        guard let surface else { return nil }
        if let kind = agentIdentity(for: surface) { return AgentIcons.icon(for: kind) }
        if let command = foregroundBySurface[surface.id], !command.isEmpty {
            return AgentIcons.icon(forTool: command)
        }
        return nil
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        // Give focus to whichever terminal the PaneTree considers focused.
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
        // Observe first-responder changes on the window to track which pane the
        // user clicks into.  `AppTerminalView.onFocusChange` is `internal` to
        // GhosttyTerminal, so KVO on `NSWindow.firstResponder` is the only
        // cross-module way to detect the transition.
        startObservingFirstResponder()
        if let window = view.window {
            remoteSizeHandoff.install(in: window)
            observePaneVisibility(of: window)
        }
    }

    override func viewWillDisappear() {
        super.viewWillDisappear()
        firstResponderObservation = nil
    }

    // MARK: - Layout restoration

    /// Replaces the current `WorkspaceModel` with the given one.
    ///
    /// Called by `AppDelegate` before the view appears so the restored layout
    /// is rendered on first draw.
    func restore(workspace model: WorkspaceModel) {
        workspace = model
    }

    /// A snapshot of the current `WorkspaceModel` suitable for persistence.
    var currentWorkspace: WorkspaceModel {
        workspace
    }

    /// Seeds the mode the window was left in. Call before the view loads: the
    /// mode is entered through `setTileMode` once the views exist, so a restored
    /// grid seeds its focus and spawns its panes exactly as ⇧⌘G does.
    func restoreTileMode(_ on: Bool) {
        pendingTileMode = on
    }

    /// Whether tile mode is showing — persisted so a relaunch comes back to it.
    var isTileMode: Bool { tileMode }

    /// Seeds the sidebar's restored state. Call before the view loads.
    func restoreSidebar(collapsed: Bool, width: Double) {
        sidebarCollapsed = collapsed
        sidebarWidth = SidebarMetrics.clampWidth(width)
    }

    /// The sidebar state to persist alongside the workspace.
    var sidebarStateForPersistence: (collapsed: Bool, width: Double) {
        (sidebarCollapsed, Double(sidebarWidth))
    }

    // MARK: - Theme

    /// Re-applies the active `ZTheme` to every surface at runtime (called when
    /// the color scheme changes, e.g. the OS toggled appearance in system mode).
    ///
    /// Static layer colors are updated directly; the tab bar, sidebar, and pane
    /// tree are rebuilt so their cells re-read the theme. The registry recolors
    /// live terminals in place, so PTY sessions are preserved.
    func applyTheme() {
        view.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        contentContainer?.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        separatorView?.layer?.backgroundColor = ZTheme.current.borderColor.cgColor
        tabBarView?.applyTheme()
        sidebarView?.applyTheme()
        statusBarView?.applyTheme()
        fileViewerOverlay?.applyTheme()
        sidebarScrim?.applyTheme()
        if let sidebarPinButton { SidebarPinButton.style(sidebarPinButton) }
        registry.reapplyTerminalTheme(ZTheme.current.terminalTheme())
        remoteProject?.applyTheme()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        // The grid SURVIVES that rebuild (the instance is reused), so its own
        // surfaces — background, empty label, and each tile's focus border —
        // have to be told about the new scheme explicitly.
        tileGridView?.applyTheme()
        tileManagerView?.applyTheme()
        // An open overlay keeps focus — taking it back would break its Esc.
        if fileViewerOverlay == nil, let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    // MARK: - Sidebar + content layout setup

    private func setupSidebarAndContent() {
        let sidebar = SidebarView()
        sidebar.translatesAutoresizingMaskIntoConstraints = false

        let container = NSView()
        container.wantsLayer = true
        container.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        container.translatesAutoresizingMaskIntoConstraints = false
        // The container ALWAYS absorbs leftover width; the sidebar never does.
        //
        // The sidebar's width constraint is `.defaultLow` (250) on purpose — as
        // anything higher it becomes a floor AppKit adds to the window minimum.
        // But a plain NSView also hugs at 250, so the two TIED, and a tie
        // resolves arbitrarily: the container collapsed toward its fitting size
        // and the sidebar stretched to fill the window. That also put the
        // sidebar's 8pt resize handle on top of the panes, so dragging a pane
        // divider resized the sidebar instead.
        //
        // Priority 1 is the same trick `infoHost` uses in the status bar to
        // claim leftover space without ever demanding any.
        container.setContentHuggingPriority(.init(1), for: .horizontal)
        container.setContentCompressionResistancePriority(.init(1), for: .horizontal)

        view.addSubview(sidebar)
        view.addSubview(container)

        // Thin themed separator line between sidebar and content.
        let separator = NSView()
        separator.wantsLayer = true
        separator.layer?.backgroundColor = ZTheme.current.borderColor.cgColor
        separator.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(separator)
        self.separatorView = separator

        // Invisible grab zone straddling the separator; dragging it resizes
        // the sidebar within SidebarMetrics bounds, double-click resets.
        let handle = SidebarResizeHandle()
        handle.translatesAutoresizingMaskIntoConstraints = false
        handle.onDragBegan = { [weak self] in self?.sidebarDragStartWidth = self?.sidebarWidth ?? 0 }
        handle.onDrag = { [weak self] totalDelta in self?.resizeSidebar(totalDelta: totalDelta) }
        handle.onDragEnded = { [weak self] in self?.onWorkspaceDidChange?() }
        handle.onReset = { [weak self] in self?.resetSidebarWidth() }
        view.addSubview(handle)
        self.sidebarResizeHandle = handle

        self.sidebarView = sidebar
        self.contentContainer = container
        applySidebarLayout()

        // Wire sidebar callbacks.
        sidebar.onSelectProject = { [weak self] index in
            guard let self, self.workspace.projects.indices.contains(index) else { return }
            // With the grid up, a project that has a tile is answered by
            // focusing it — switching projects behind the grid shows nothing.
            if self.focusAttachedTile(projectIndex: index, tabIndex: nil) {
                self.closeSidebarDrawer()
                return
            }
            self.leaveTileModeForSidebarClick()
            // Selecting a hibernated project SHOWS it (a dormant placeholder with
            // a Wake button) — it stays hibernated until the wake is intentional.
            self.selectProject(at: index)
            // Picking something is the drawer's whole purpose; leaving it over
            // the pane the user just asked for would hide the result.
            self.closeSidebarDrawer()
        }
        sidebar.onToggleHibernate = { [weak self] index in self?.toggleHibernation(at: index) }
        sidebar.onMoveToMac = { [weak self] index, machine in
            guard let self, self.workspace.projects.indices.contains(index) else { return }
            self.onMoveToMac?(self.workspace.projects[index], machine)
        }
        sidebar.onResumeMove = { [weak self] index in
            guard let self, self.workspace.projects.indices.contains(index) else { return }
            self.onResumeMove?(self.workspace.projects[index])
        }

        sidebar.onShowBellMenu = { [weak self] anchor in self?.showAttentionMenu(from: anchor) }
        sidebar.onOpenSettings = { [weak self] in self?.onOpenSettings?() }
        sidebar.onSelectTab = { [weak self] projectIndex, tabIndex in
            guard let self else { return }
            if !self.focusAttachedTile(projectIndex: projectIndex, tabIndex: tabIndex) {
                self.leaveTileModeForSidebarClick()
                self.selectProject(at: projectIndex, tabIndex: tabIndex)
            }
            self.closeSidebarDrawer()
        }

        sidebar.onSelectActive = { [weak self] target in self?.selectActiveSession(target) }
        sidebar.showsHibernating = showsHibernatingInSidebar

        sidebar.onSelectRemoteProject = { [weak self] machineID, projectID in
            guard let self else { return }
            self.leaveTileModeForSidebarClick()
            self.showRemoteProject(machineID: machineID, projectID: projectID)
            self.closeSidebarDrawer()
        }
        sidebar.onRemoteProjectAction = { [weak self] machineID, projectID, action in
            guard let self else { return }
            self.leaveTileModeForSidebarClick()
            guard self.showRemoteProject(machineID: machineID, projectID: projectID) else { return }
            self.closeSidebarDrawer()
            self.performRemoteEdit(action)
        }
        sidebar.remoteProjectActionUnavailable = { [weak self] machineID, projectID, action in
            guard let machine = self?.remoteMachines.first(where: { $0.stableID == machineID }) else {
                return "that Mac isn't listed any more"
            }
            let name = machine.workspace?.projects.first { ($0.id ?? $0.name) == projectID }?.name ?? projectID
            return RemoteViewEdit.unavailableReason(action, machine: machine, project: name)
        }

        sidebar.onMoveTab = { [weak self] projectIndex, from, to in
            guard let self, self.workspace.projects.indices.contains(projectIndex) else { return }
            self.workspace.projects[projectIndex].tabList.moveTab(from: from, to: to)
            self.refreshTabBar()
            self.refreshSidebar()
            self.onWorkspaceDidChange?()
        }

        sidebar.onMoveProject = { [weak self] from, to in
            guard let self else { return }
            self.workspace.moveProject(from: from, to: to)
            self.refreshSidebar()
            self.onWorkspaceDidChange?()
        }

        sidebar.onAssignProjectToSpace = { [weak self] index, spaceID in
            self?.assignProject(at: index, to: spaceID)
        }
        sidebar.onMoveSpace = { [weak self] from, to in
            self?.moveSpace(from: from, to: to)
        }
        sidebar.onNewSpace = { [weak self] projectIndex in
            guard let self else { return }
            // Resolve the index to the actual project AT CLICK TIME, same
            // idiom as onRenameProject/onOpenProjectSettings below — the sheet
            // is async and the workspace can be restructured while it's open
            // (a background clone landing, a CLI remove-project, a re-pin),
            // so an index re-read inside the completion handler could name a
            // different project by then.
            let project = projectIndex.flatMap { self.workspace.projects.indices.contains($0) ? self.workspace.projects[$0] : nil }
            self.promptNewSpace(assigning: project)
        }
        sidebar.onEditSpace = { [weak self] id in self?.promptEditSpace(id) }
        sidebar.onDeleteSpace = { [weak self] id in self?.confirmDeleteSpace(id) }
        sidebar.onHibernateSpace = { [weak self] id, hibernate in
            guard let self, let space = self.workspace.spaces.first(where: { $0.id == id }) else { return }
            // A click, not a script: no busy refusal, as before.
            _ = hibernate ? self.hibernateSpaceNamed(space.name, force: true)
                : self.wakeSpaceNamed(space.name)
        }

        sidebar.onToggleSpaceCollapsed = { [weak self] id in
            guard let self, let space = self.workspace.spaces.first(where: { $0.id == id }) else { return }
            self.setSpaceCollapsed(id, !space.isCollapsed)
        }

        // Through `addProject(_:)`, the one entry every Add Project control
        // uses, so tile mode's redirect covers the sidebar's `+` too.
        sidebar.onAddProject = { [weak self] in
            self?.addProject(nil)
        }

        sidebar.onRemoveProject = { [weak self] index in
            self?.confirmRemoveProject(at: index)
        }

        sidebar.onCloneProject = { [weak self] index in
            self?.promptCloneProject(at: index)
        }

        sidebar.onMergeToSource = { [weak self] index in
            self?.confirmMergeToSource(at: index)
        }

        sidebar.onRenameProject = { [weak self] index in
            guard let self, self.workspace.projects.indices.contains(index) else { return }
            self.onRenameProject?(self.workspace.projects[index])
        }

        sidebar.onOpenProjectSettings = { [weak self] index in
            guard let self, self.workspace.projects.indices.contains(index) else { return }
            self.onOpenProjectSettings?(self.workspace.projects[index])
        }
    }

    /// (Re)pins the sidebar, separator, resize handle, and content container
    /// for the current `sidebarPosition`, preserving the collapsed state.
    /// Safe to call repeatedly — deactivates the previous constraint set.
    private func applySidebarLayout() {
        guard let sidebar = sidebarView, let container = contentContainer,
              let separator = separatorView, let handle = sidebarResizeHandle else { return }

        NSLayoutConstraint.deactivate(sidebarLayoutConstraints)

        // A drawer must always leave some terminal showing behind it, so at a
        // narrow window it gives way rather than covering everything. The
        // pinned sidebar keeps its full width — there it is sharing space, not
        // sitting on top of it.
        let resolvedWidth = sidebarDrawerOpen
            ? min(sidebarWidth, max(SidebarMetrics.minWidth, view.bounds.width - 60))
            : sidebarWidth
        let width = sidebar.widthAnchor.constraint(equalToConstant: resolvedWidth)
        // LOW, not merely non-required. The sidebar's chosen width is a
        // preference that must yield to the window's actual size: as a required
        // constraint it becomes a floor AppKit adds to the content's own
        // minimum, so revealing the sidebar in a small window RESIZED THE
        // WINDOW instead of splitting it.
        //
        // 999 does NOT fix that, which is worth knowing before "optional"
        // feels like enough: measured, a 999 width of 283 still blocked the
        // window at 479. The tab strip's note says the same thing from the
        // other side — even a 750 hug reaches the minimum. `.defaultLow` is
        // the band that does not, and it is safe here because nothing competes
        // for this width: with room the constraint is simply satisfied, and
        // without it the sidebar compresses to `SidebarView`'s required
        // render floor while the terminal keeps the rest.
        width.priority = .defaultLow
        sidebarWidthConstraint = width

        // …and a REQUIRED ceiling beside it, which is not the same constraint
        // wearing a different hat. The sidebar being no wider than the width
        // the user chose is an invariant; being exactly that wide is only a
        // preference. Splitting them keeps the preference out of the window's
        // minimum (a maximum can never become a floor) while making the
        // stretch unrepresentable.
        //
        // Without the ceiling the equality at 250 is the ONLY thing holding
        // the sidebar to its width, and a measuring pass — `fittingSize`,
        // which AppKit runs on its own schedule — can resolve the leftover
        // width onto the sidebar instead of the container. Observed: a split
        // rebuild left `sidebar=1235 container=274`, so the panes were a
        // sliver and a COLLAPSED sidebar was mostly on screen (it slides off
        // by its requested 237, not by however wide it actually got).
        let ceiling = sidebar.widthAnchor.constraint(lessThanOrEqualToConstant: resolvedWidth)
        sidebarWidthCeiling = ceiling

        var constraints: [NSLayoutConstraint] = [
            sidebar.topAnchor.constraint(equalTo: view.topAnchor),
            sidebar.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            width,
            ceiling,
            container.topAnchor.constraint(equalTo: view.topAnchor),
            container.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            separator.topAnchor.constraint(equalTo: view.topAnchor),
            separator.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            separator.widthAnchor.constraint(equalToConstant: 1),
            handle.topAnchor.constraint(equalTo: view.topAnchor),
            handle.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            handle.widthAnchor.constraint(equalToConstant: 8),
            handle.centerXAnchor.constraint(equalTo: separator.centerXAnchor),
        ]

        // A drawer floats over the content, so the container spans the whole
        // view and stops following the sidebar's edge. Without this the slide-in
        // would drag the terminal along with it.
        let edge: NSLayoutConstraint
        switch sidebarPosition {
        case .left:
            edge = sidebar.leadingAnchor.constraint(equalTo: view.leadingAnchor)
            constraints += [
                sidebarDrawerOpen
                    ? container.leadingAnchor.constraint(equalTo: view.leadingAnchor)
                    : container.leadingAnchor.constraint(equalTo: sidebar.trailingAnchor),
                container.trailingAnchor.constraint(equalTo: view.trailingAnchor),
                separator.leadingAnchor.constraint(equalTo: sidebar.trailingAnchor),
            ]
        case .right:
            edge = sidebar.trailingAnchor.constraint(equalTo: view.trailingAnchor)
            constraints += [
                container.leadingAnchor.constraint(equalTo: view.leadingAnchor),
                sidebarDrawerOpen
                    ? container.trailingAnchor.constraint(equalTo: view.trailingAnchor)
                    : container.trailingAnchor.constraint(equalTo: sidebar.leadingAnchor),
                separator.trailingAnchor.constraint(equalTo: sidebar.leadingAnchor),
            ]
        }
        edge.constant = (sidebarCollapsed && !sidebarDrawerOpen) ? collapsedEdgeConstant : 0
        constraints.append(edge)
        sidebarEdgeConstraint = edge

        sidebarLayoutConstraints = constraints
        NSLayoutConstraint.activate(constraints)

        handle.dragDirectionSign = (sidebarPosition == .left) ? 1 : -1
        // A drawer is dismissed, not resized — dragging its edge would fight
        // the slide animation and resize the pinned sidebar behind it.
        handle.isHidden = sidebarCollapsed
        separator.alphaValue = (sidebarCollapsed && !sidebarDrawerOpen) ? 0 : 1
        if sidebarDrawerOpen { layoutDrawerChrome() }
        // The tab bar's toggle button hugs the sidebar's edge.
        tabBarView?.sidebarPosition = sidebarPosition
    }

    /// The edge-constraint constant that slides the sidebar fully off-screen.
    private var collapsedEdgeConstant: CGFloat {
        // Follows the constraint actually in force, not `sidebarWidth`: a
        // clamped drawer would otherwise park with a sliver still on screen.
        let width = sidebarWidthConstraint?.constant ?? sidebarWidth
        return sidebarPosition == .left ? -width : width
    }

    /// Width captured when a handle drag begins, so each drag event applies
    /// its TOTAL delta to the start width (no drift or clamp hysteresis).
    private var sidebarDragStartWidth: CGFloat = 0

    /// Live width change from a handle drag (delta already sign-corrected).
    private func resizeSidebar(totalDelta: CGFloat) {
        let clamped = CGFloat(SidebarMetrics.clampWidth(Double(sidebarDragStartWidth + totalDelta)))
        guard clamped != sidebarWidth else { return }
        sidebarWidth = clamped
        sidebarWidthConstraint?.constant = clamped
        sidebarWidthCeiling?.constant = clamped
    }

    /// Double-click on the handle: back to the default width.
    private func resetSidebarWidth() {
        sidebarWidth = SidebarMetrics.defaultWidth
        sidebarWidthConstraint?.constant = sidebarWidth
        sidebarWidthCeiling?.constant = sidebarWidth
        onWorkspaceDidChange?()
    }

    // MARK: - Tab bar setup

    private func setupTabBar() {
        guard let container = contentContainer else { return }

        let tabBar = TabBarView()
        tabBar.sidebarPosition = sidebarPosition
        tabBar.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(tabBar)

        // While the grid is up the strip carries tile-view pills, so every
        // one of these verbs addresses a view instead of a tab. Normal mode is
        // untouched — the branch is the whole difference.
        tabBar.onSelect = { [weak self] index in
            guard let self else { return }
            // The first click of a double-click-to-rename lands here too, so
            // re-clicking the showing view must not rebuild the grid and reset
            // tile focus under the field about to open.
            if self.tileMode {
                self.selectTileViewIfDifferent(at: index)
            } else if let remote = self.shownRemoteProject {
                remote.selectTab(at: index)
                self.refreshTabBar()
            } else {
                self.selectTab(at: index)
            }
        }
        tabBar.onNewTab = { [weak self] in
            guard let self else { return }
            self.tileMode ? self.newTileView() : self.newTab(nil)
        }
        tabBar.onRenameTab = { [weak self] index, newName in
            guard let self, !self.isShowingRemoteProject else { return }
            if self.tileMode {
                self.renameTileView(at: index, to: newName)
            } else {
                self.renameTab(at: index, to: newName)
            }
        }
        tabBar.currentManualTitle = { [weak self] index in
            guard let self else { return nil }
            if self.tileMode {
                return self.openTileViews.indices.contains(index)
                    ? self.openTileViews[index].name : nil
            }
            let trees = self.workspace.activeTabList.trees
            return trees.indices.contains(index) ? trees[index].manualTitle : nil
        }
        tabBar.onCloseTab = { [weak self] index in
            guard let self else { return }
            if self.isShowingRemoteProject { return self.closeRemoteTab(at: index) }
            self.tileMode ? self.closeTileView(at: index) : self.closeTab(atIndex: index)
        }
        tabBar.onToggleSidebar = { [weak self] in
            self?.toggleSidebar(nil)
        }
        tabBar.onToggleTiles = { [weak self] in
            self?.toggleTileMode()
        }
        // In tile mode `+` IS the profile library — there is no manager window.
        tabBar.onAddTapped = { [weak self] anchor in
            guard let self else { return }
            guard self.tileMode else { self.newTab(nil); return }
            self.showTileLibraryMenu(from: anchor)
        }
        tabBar.onMoveTab = { [weak self] source, destination in
            guard let self, !self.isShowingRemoteProject else { return }
            if self.tileMode {
                self.moveTileView(from: source, to: destination)
                return
            }
            self.workspace.activeTabList.moveTab(from: source, to: destination)
            // The grabbed tab becomes the active one on drop (browser-style).
            self.workspace.activeTabList.select(index: destination)
            self.refreshTabBar()
            self.refreshSidebar()
            self.rebuildSurfaceNodeView()
            if let focused = self.focusedTerminalView() {
                self.view.window?.makeFirstResponder(focused)
            }
        }

        NSLayoutConstraint.activate([
            tabBar.topAnchor.constraint(equalTo: container.topAnchor),
            tabBar.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            tabBar.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            tabBar.heightAnchor.constraint(equalToConstant: 28),
        ])

        self.tabBarView = tabBar
        refreshTabBar()
    }

    // MARK: - Status bar setup

    private func setupStatusBar() {
        guard let container = contentContainer else { return }

        let statusBar = StatusBarView()
        statusBar.onSelectAppearance = { [weak self] mode in self?.onSetAppearance?(mode) }
        statusBar.onSelectScheme = { [weak self] scheme in self?.onSelectScheme?(scheme) }
        statusBar.onSessionsClicked = { [weak self] in self?.onShowTaskManager?() }
        statusBar.onUpdateClicked = { [weak self] in self?.onUpdatePillClicked?() }
        statusBar.onBroadcastClicked = { [weak self] in self?.cycleBroadcast() }
        statusBar.onAccountClicked = { [weak self] in self?.onOpenAccountSettings?() }
        statusBar.onCLIReinstallClicked = { [weak self] in self?.onCLIReinstallClicked?() }
        container.addSubview(statusBar)
        NSLayoutConstraint.activate([
            statusBar.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            statusBar.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            statusBar.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            statusBar.heightAnchor.constraint(equalToConstant: 30),
        ])
        self.statusBarView = statusBar
    }

    /// Syncs the status bar with the focused pane's working directory and the
    /// active scheme / shell / libghostty version.
    /// Syncs the status bar with the CURRENTLY FOCUSED pane (works across tabs
    /// and splits — the focused leaf of the active tab's tree).
    func refreshStatusBar() {
        // This runs on the same cadence that notices a cwd change, so it is the
        // natural place to re-root any visible file tree. Debounced inside —
        // agents `cd` several times a second.
        setNeedsFileTreeRootRefresh()
        guard let statusBar = statusBarView else { return }
        if let remote = shownRemoteProject {
            refreshStatusBarForRemote(remote, statusBar: statusBar)
            return
        }
        // In tile mode the bar describes the tile you are typing into, not the
        // active project's focused pane — which is not even on screen.
        let focused = statusBarSurface
        let cwd = currentDirectory(for: focused)
        let shell = URL(fileURLWithPath: ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh")
            .lastPathComponent
        statusBar.update(
            cwd: Self.abbreviatingHome(cwd),
            appearance: appearanceModeName?() ?? "System",
            scheme: ZTheme.scheme.displayName,
            shell: shell,
            zetty: "v\(Self.buildStamp)",
            ghostty: "libghostty \(Self.libghosttyVersion)"
        )
        statusBar.setZoomed(paneTree.zoomedSurfaceID != nil)
        statusBar.setBroadcasting(broadcastScope)
        // Tile mode hides the bar's account and git — each tile carries its
        // own — so neither is worth a resolve or a `git` process here. This
        // same coalesced cadence feeds the tile footers instead.
        guard !tileMode else {
            refreshTileStatusLines()
            return
        }
        // Reads the pane's STAMPED account, so the chip describes the process
        // that is actually running rather than what the project would give a
        // new pane. Cached identity only — never a probe on this path.
        let accounts = accountsProvider?() ?? []
        let account = focused.map { paneAccount(for: $0, accounts: accounts) }
        statusBar.setAccount(account, hasAccounts: !accounts.isEmpty,
                             limit: account.flatMap { accountLimitLabel(for: $0.accountID) })
        scheduleGitProbe(for: cwd, surfaceID: focused?.id)
    }

    /// The surface the status bar describes: the focused tile while the grid is
    /// up, otherwise the active tab's focused pane.
    private var statusBarSurface: Surface? {
        if tileMode, let id = tileFocusedSurfaceID {
            return workspace.surface(with: id)
        }
        return paneTree.focusedSurface
    }

    /// The pane's STAMPED account, resolved — the one rule the status bar and
    /// the tile footers both read. The project default is deliberately left
    /// out: the chip describes the running process, not what a new pane gets.
    private func paneAccount(for surface: Surface, accounts: [AgentAccount]) -> AccountResolution {
        AgentAccountResolver.resolve(paneAccountID: effectiveAccountID(for: surface),
                                     projectAccountID: nil,
                                     accounts: accounts,
                                     home: NSHomeDirectory())
    }

    /// The pane's folder, normalised (`CurrentDirectory.choose`): the newest
    /// of the shell's cwd file (else its own folder, read from the kernel)
    /// and — while an agent holds the pane — the folder the agent reported;
    /// else the persisted one; else the spawn folder. Never OSC 7, which any
    /// program's output can carry. Every reader of "where the pane is" goes through this: status
    /// bar, tile footers, Open/Reveal, tab title, file tree, new splits.
    ///
    /// Reads the pane's cwd file fresh (one file): for the readers that act on
    /// one pane. `cachedDirectory(for:)` serves the ones that walk every pane.
    func currentDirectory(for surface: Surface?) -> String {
        guard let surface else { return Self.normalizedPath(NSHomeDirectory()) }
        cwdFileStamps[surface.id] = PaneCwdStore.readStamped(surface.id)
        return Self.normalizedPath(chosenDirectory(for: surface, exists: { path in
            var isDirectory: ObjCBool = false
            return FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) && isDirectory.boolValue
        }))
    }

    /// `currentDirectory(for:)` without touching the disk: the cwd file as the
    /// last 3 s tick read it.
    func cachedDirectory(for surface: Surface) -> String {
        Self.normalizedPath(chosenDirectory(for: surface))
    }

    private func chosenDirectory(for surface: Surface,
                                 exists: (String) -> Bool = { _ in true }) -> String {
        CurrentDirectory.choose(
            cwdFile: cwdFileStamps[surface.id],
            process: shellFolderStamps[surface.id],
            agent: agentIdentity(for: surface) != nil ? agentCwdStamps[surface.id] : nil,
            persisted: surface.currentDirectory,
            spawn: surface.workingDir,
            exists: exists)
    }

    /// Each pane's cwd file as last read (off-main every tick, or fresh by a
    /// single-pane reader).
    private var cwdFileStamps: [UUID: StampedPath] = [:]
    /// The folder each pane's agent last reported, with the report's time.
    private var agentCwdStamps: [UUID: StampedPath] = [:]
    /// Each session shell's own folder as the 3 s tick last read it, stamped
    /// when it last moved (`ProcessDirectory`).
    private var shellFolderStamps: [UUID: StampedPath] = [:]

    /// Persists the pane's chosen folder when it moved, so it survives a
    /// relaunch before the shell reports again.
    private func refreshCurrentDirectory(_ surfaceID: UUID) {
        guard let surface = workspace.surface(with: surfaceID) else { return }
        let chosen = Self.normalizedPath(chosenDirectory(for: surface))
        guard chosen != surface.currentDirectory else { return }
        updateSurfaceAnywhere(surfaceID) { $0.currentDirectory = chosen }
    }

    /// Git state for the tile footers, probed once per directory.
    private lazy var tileGitProber: TileGitProber = {
        let prober = TileGitProber(queue: gitQueue)
        prober.onUpdate = { [weak self] in self?.refreshTileStatusLines() }
        return prober
    }()

    /// Each tile's directory, re-read only for panes that reported a change.
    private var tileDirectories = TileDirectoryCache()
    /// One pending wake-up for re-reads `tileDirectories` deferred.
    private var tileDirectoryRetry: DispatchWorkItem?

    /// The footer for each of `ids`, by surface. Reads cached identity, the
    /// directory cache and the prober's cache — a cwd file is read only for a
    /// pane that changed, and never a probe on this path; `track` schedules
    /// any directory it has not seen.
    private func tileStatusLines(for ids: [UUID]) -> [UUID: TileStatusLine] {
        let accounts = accountsProvider?() ?? []
        let now = Date()
        var lines: [UUID: TileStatusLine] = [:]
        var directories: Set<String> = []
        var retryAfter: TimeInterval?
        tileDirectories.prune(keeping: Set(ids))
        for id in ids {
            guard let surface = workspace.surface(with: id) else { continue }
            let lookup = tileDirectories.directory(for: id, now: now) {
                currentDirectory(for: surface)
            }
            if let wait = lookup.retryAfter { retryAfter = min(retryAfter ?? wait, wait) }
            let directory = lookup.directory
            directories.insert(directory)
            // Same rule as the bar: no configured accounts, no chip.
            let account = accounts.isEmpty ? nil : paneAccount(for: surface, accounts: accounts)
            lines[id] = TileStatusLine(cwd: Self.abbreviatingHome(directory),
                                       git: tileGitProber.status(for: directory),
                                       account: account,
                                       limit: account.flatMap { accountLimitLabel(for: $0.accountID) })
        }
        tileGitProber.track(directories)
        if let retryAfter { scheduleTileDirectoryRetry(after: retryAfter) }
        return lines
    }

    /// A pane changed inside the re-read interval: come back once it has
    /// passed, or a `cd` followed by silence would never reach the footer.
    private func scheduleTileDirectoryRetry(after delay: TimeInterval) {
        guard tileDirectoryRetry == nil else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.tileDirectoryRetry = nil
            self.refreshTileStatusLines()
        }
        tileDirectoryRetry = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    /// In-place footer refresh. Rides the coalesced chrome tick (explicitly —
    /// see `setNeedsChromeRefresh`), `refreshStatusBar` and the prober's
    /// results — never `refreshTileGrid`, which rebuilds every tile.
    private func refreshTileStatusLines() {
        guard tileMode, let grid = tileGridView else { return }
        // The grid's own tiles, not `tileResolution()`: resolving
        // canonicalises every project root (a `realpath` each), and this runs
        // on the chrome tick.
        grid.updateStatusLines(tileStatusLines(for: grid.attachedSurfaceIDs))
    }

    /// Fans raw bytes out to every pane in the active broadcast target set
    /// (including the focused pane, so all panes receive identical input).
    /// Targets are recomputed per call, so panes opened/closed mid-broadcast
    /// are handled; background/unspawned panes silently no-op. Not broadcasting
    /// → nothing happens.
    func broadcast(_ text: String) {
        if let remote = shownRemoteProject { return remote.broadcast(text) }
        guard broadcastScope.isActive else { return }
        let all = workspace.projects.flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces } }
        let byID = Dictionary(all.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let projectSurfaces = workspace.activeProject.tabList.trees.flatMap { $0.layout.surfaces }
        let targets = Broadcast.targets(
            scope: broadcastScope,
            currentTabSurfaces: paneTree.layout.surfaces.map(\.id),
            currentProjectSurfaces: projectSurfaces.map(\.id),
            allSurfaces: all.map(\.id),
            hasAgent: { self.agentIdentity(for: byID[$0]) != nil })
        for id in targets {
            if let surface = byID[id] { _ = registry.sendText(text, to: surface) }
        }
    }

    // MARK: - Prefix-key layer

    /// Creates the copy-mode controller wiring and installs the app-local key
    /// monitor. Called once by the owner (AppDelegate) after launch.
    func installKeyBindings(_ configuration: KeyBindingConfiguration) {
        copyMode.terminalView = { [weak self] id in self?.registry.appTerminalView(for: id) }
        copyMode.gridMetrics = { [weak self] id in self?.registry.viewState(for: id)?.surfaceSize }
        copyMode.captureLines = { [weak self] id, rows in
            let history: String?
            if let host = self?.serverPanes, host.contains(id) {
                // The visible screen, from the pane's own terminal: a server
                // call here would block the main thread.
                history = host.viewportText(id)
            } else if let zmx = ZmxRunner.locate() {
                history = ZmxRunner.history(session: SessionPersistence.sessionName(for: id), zmxPath: zmx)
            } else {
                history = nil
            }
            guard let history else { return nil }
            let all = history.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
            return Array(all.suffix(rows))
        }
        let interceptor = KeyInterceptor(configuration: configuration, viewController: self)
        interceptor.install()
        keyInterceptor = interceptor

        pathHover.gridMetrics = { [weak self] id in self?.registry.viewState(for: id)?.surfaceSize }
        // Reuse copy mode's capture so there's exactly one implementation.
        pathHover.captureLines = copyMode.captureLines
        pathHover.paneCwd = { PaneCwdStore.read($0) }
        pathHover.projectRoot = { [weak self] id in
            self?.workspace.project(containing: id)?.rootPath
        }
        // Hit-test the real hierarchy rather than checking each surface's
        // bounds: `allSurfaceIDs` spans every non-hibernated project and tab,
        // and those views aren't in the window (so a bounds check can match a
        // hidden pane). It also means chrome — and an open file-viewer overlay —
        // correctly blocks detection instead of being peeked through.
        pathHover.terminalViewAndSurface = { [weak self] windowPoint in
            guard let self,
                  let hit = self.view.window?.contentView?.hitTest(windowPoint)
            else { return nil }
            var candidate: NSView? = hit
            while let current = candidate {
                if let terminal = current as? AppTerminalView {
                    guard let id = self.allSurfaceIDs.first(where: {
                        self.registry.appTerminalView(for: $0) === terminal
                    }) else { return nil }
                    return (terminal, id)
                }
                candidate = current.superview
            }
            return nil
        }
        pathHover.onOpen = { [weak self] path, line, column in
            self?.presentFileViewer(path: path, line: line, column: column)
        }
        pathHover.install()
    }

    /// Applies reloaded binding tables (⇧⌘,) and drops any armed/copy state.
    func applyKeyBindings(_ configuration: KeyBindingConfiguration) {
        exitCopyModeIfActive()
        keyInterceptor?.apply(configuration: configuration)
        statusBarView?.setKeyMode(.normal)
    }

    /// Updates the status-bar mode chip (PREFIX / COPY / hidden).
    func keyModeDidChange(_ mode: KeyMode) {
        statusBarView?.setKeyMode(mode)
    }

    /// What the pane receiving keystrokes is running, per the last foreground
    /// probe (nil when idle or unprobed — a pane without a preserved session
    /// has nothing to probe). Resolved from the first responder rather than
    /// `paneTree`, so a tile-grid cell answers for itself.
    func foregroundCommandOfKeyPane() -> String? {
        var candidate = view.window?.firstResponder as? NSView
        while let current = candidate, !(current is AppTerminalView) {
            candidate = current.superview
        }
        let id: UUID?
        if let terminal = candidate as? AppTerminalView {
            id = allSurfaceIDs.first { registry.appTerminalView(for: $0) === terminal }
        } else {
            id = paneTree.focusedSurfaceID
        }
        guard let id, let command = foregroundBySurface[id], !command.isEmpty else { return nil }
        return command
    }

    /// Starts copy mode on the focused pane. False when it has no live view.
    func enterCopyMode() -> Bool {
        guard let id = paneTree.focusedSurfaceID else { return false }
        return copyMode.enter(surfaceID: id)
    }

    /// Ends copy mode from an external cause (layout change, focus change,
    /// config reload) — clears selection, engine state, and the chip.
    func exitCopyModeIfActive() {
        guard copyMode.activeSurfaceID != nil else { return }
        copyMode.exit()
        keyInterceptor?.engine.exitCopyMode()
        statusBarView?.setKeyMode(.normal)
    }

    /// Ghostty-native paste into the focused pane (prefix + ]).
    func pasteIntoFocusedPane() {
        guard let id = paneTree.focusedSurfaceID,
              let view = registry.appTerminalView(for: id) else { return }
        view.performBindingAction("paste_from_clipboard")
    }

    /// Jump to tab N (1-based, prefix + 1…9). Out-of-range is a no-op.
    func selectTab(number: Int) {
        if let remote = shownRemoteProject {
            remote.perform(.selectTab(number))
            refreshTabBar()
            return
        }
        let index = number - 1
        guard workspace.activeTabList.trees.indices.contains(index) else { return }
        selectTab(at: index)
    }

    /// Opens the inline rename editor on the active tab (prefix + ,).
    func beginRenameActiveTab() {
        tabBarView?.beginRenameProgrammatically(at: workspace.activeTabList.activeIndex)
    }

    /// Debounced, off-main `git` probe for the focused pane's directory. The
    /// result is applied only if the SAME pane is still focused — guarding by
    /// surface identity (not directory string), so a shell that reports its cwd
    /// in a slightly different form than the pane's seed dir doesn't get dropped.
    private func scheduleGitProbe(for directory: String, surfaceID: UUID?, force: Bool = false) {
        // `refreshStatusBar` runs on every chrome refresh, but the focused
        // pane's directory almost never changes — probing per call spawned a
        // `git` process per tick. Re-probe on a directory change, or when a
        // caller explicitly wants fresh state (branch/dirtiness may have moved
        // under us without the cwd changing).
        if !force, directory == lastGitProbeDirectory { return }
        lastGitProbeDirectory = directory
        gitProbeWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            let status = GitStatusProbe.probe(directory: directory)
            DispatchQueue.main.async {
                // `statusBarSurface`, not `paneTree`: in tile mode the probe
                // was scheduled for the focused TILE, and comparing against the
                // active tab's pane silently dropped every result.
                guard let self, self.statusBarSurface?.id == surfaceID else { return }
                self.statusBarView?.updateGit(status)
            }
        }
        gitProbeWork = work
        gitQueue.asyncAfter(deadline: .now() + 0.2, execute: work)
    }

    /// Strips a `file://` URL wrapper (some shells report OSC 7 as a URL) to a
    /// plain filesystem path; returns the input unchanged otherwise.
    private static func normalizedPath(_ raw: String) -> String {
        if raw.hasPrefix("file://"), let url = URL(string: raw), url.isFileURL {
            return url.path
        }
        return raw
    }

    /// Replaces a leading home-directory prefix with `~`.
    private static func abbreviatingHome(_ path: String) -> String {
        let home = NSHomeDirectory()
        if path == home { return "~" }
        if path.hasPrefix(home + "/") { return "~" + path.dropFirst(home.count) }
        return path
    }

    // MARK: - AI agent detection

    /// Location of the hook event sink that harness hooks append to.
    private static var agentEventsURL: URL {
        URL(fileURLWithPath: NSHomeDirectory(), isDirectory: true)
            .appendingPathComponent(".zetty", isDirectory: true)
            .appendingPathComponent("agent-events.jsonl")
    }

    private func startAgentEventWatcher() {
        let url = Self.agentEventsURL
        try? FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(), withIntermediateDirectories: true
        )
        rotateAgentEventLog(at: url)
        let watcher = AgentEventWatcher(url: url) { [weak self] events in
            self?.handleAgentEvents(events)
        }
        watcher.start()
        agentEventWatcher = watcher
        replayAgentEvents(from: url)
    }

    private func startAgentUsageWatcher() {
        let watcher = AgentUsageWatcher(
            knownSurfaces: { [weak self] in Set(self?.allSurfaceIDs ?? []) },
            onUsage: { [weak self] usages, isInitial in
                self?.applyAgentUsage(usages, isInitial: isInitial)
            },
            onRemoved: { [weak self] surfaces in
                guard let self else { return }
                var failedGone = false
                for surface in surfaces {
                    if self.agentUsage.usage(for: surface)?.turnFailed == true { failedGone = true }
                    self.agentUsage.remove(surface)
                }
                if failedGone { self.setNeedsChromeRefresh(tabBar: true, sidebar: true) }
            })
        watcher.start()
        agentUsageWatcher = watcher
    }

    /// Takes in a batch of snapshots from the Claude Code mod.
    ///
    /// `session.measure` fires several times a turn, so nothing here refreshes
    /// the chrome unless something a view SHOWS moved, and then only through
    /// the coalescer: a failed turn flips a dot, a limit moves a chip.
    private func applyAgentUsage(_ usages: [AgentUsage], isInitial: Bool) {
        let accounts = accountsProvider?() ?? []
        let now = Date().timeIntervalSince1970
        var dotsChanged = false
        var limitsChanged = false
        var board: [(report: AgentReport, surface: Surface, project: ProjectRuntime, postFinished: Bool)] = []
        for usage in usages {
            let wasFailed = agentUsage.usage(for: usage.surface)?.turnFailed ?? false
            agentUsage.apply(usage)
            // The snapshot's turn state is a report like a hook's: the newest
            // wins. The first batch is a replay (quiet, aged).
            if usage.isShown(foreground: foregroundBySurface[usage.surface]),
               let report = usage.report(),
               let project = workspace.project(containing: usage.surface),
               let surface = workspace.surface(with: usage.surface) {
                if ServerProjectScope.zettydHolds(surface, in: project) {
                    if !isInitial { reportToServer([(report, surface.id)]) }
                } else {
                    // A turn that just failed posts the failure banner below; a
                    // "finished" one too would be two banners for one moment.
                    board.append((report, surface, project, !(usage.turnFailed && !wasFailed)))
                }
            }
            if usage.turnFailed != wasFailed {
                dotsChanged = true
                // The first batch describes turns that ended before this
                // launch — the same reason the hook replay never notifies.
                if usage.turnFailed, !isInitial,
                   usage.isShown(foreground: foregroundBySurface[usage.surface]),
                   let project = workspace.project(containing: usage.surface),
                   let surface = workspace.surface(with: usage.surface),
                   let failure = usage.failureDescription {
                    onAgentTurnFailed?(surface, project, failure)
                }
            }
            // A missing `config` says nothing about the login; "" is the default.
            if let directory = usage.configDirectory,
               let accountID = AgentAccountResolver.accountID(
                   forReportedConfigDirectory: directory, agentID: AgentKind.claude.rawValue,
                   accounts: accounts, home: NSHomeDirectory()),
               accountLimits.record(accountID: accountID, limits: usage.rateLimits,
                                    observedAt: Date(timeIntervalSince1970: usage.updatedAt)) {
                limitsChanged = true
            }
        }
        if dotsChanged { setNeedsChromeRefresh(tabBar: true, sidebar: true) }
        applyAgentReports(board.map { ($0.report, $0.surface.id) }, replay: isInitial) { [weak self] results in
            guard let self else { return }
            var moved = false
            var accepted = false
            for (item, result) in zip(board, results) {
                guard let result else { continue }
                accepted = accepted || Self.movesAttention(result)
                if self.handleAgentResult(result, surface: item.surface, project: item.project, message: nil,
                                          report: item.report, postFinished: item.postFinished) {
                    moved = true
                }
            }
            if moved { self.setNeedsChromeRefresh(tabBar: true, sidebar: true) }
            if accepted { self.attentionChanged() }
        }
        if limitsChanged {
            // A deleted account's reading must not resurface under a reused id.
            accountLimits.prune(keeping: Set(accounts.map(\.id) + [AgentAccountSupport.defaultID]))
            try? accountLimitsStore?.save(accountLimits)
            setNeedsChromeRefresh(statusBar: true)
        }
    }

    /// A pane's snapshot, when it still describes what is running there.
    private func shownUsage(for surfaceID: UUID) -> AgentUsage? {
        guard let usage = agentUsage.usage(for: surfaceID),
              usage.isShown(foreground: foregroundBySurface[surfaceID]) else { return nil }
        return usage
    }

    /// The status a pane's dot shows: the status board's word (mod, hooks
    /// and the probe), with an idle agent whose last turn failed shown as
    /// errored. Every dot reads this, never
    /// `agentStates` directly, or one surface would disagree with another.
    func displayedStatus(for surfaceID: UUID) -> AgentStatus? {
        AgentStatus.displayed(agentState(for: surfaceID).status,
                              usage: agentUsage.usage(for: surfaceID),
                              foreground: foregroundBySurface[surfaceID])
    }

    private func tileStatus(for surfaceID: UUID) -> TileStatus {
        switch displayedStatus(for: surfaceID) {
        case .needsAttention: return .attention
        case .errored: return .errored
        default:
            let running = foregroundBySurface[surfaceID].map { !$0.isEmpty } ?? false
            return running ? .running : .idle
        }
    }

    /// How an account's rate limits read right now, or nil when it has no
    /// live window — an account nothing has reported for, or a harness that
    /// reports none.
    func accountLimitLabel(for accountID: String) -> AccountLimitLabel? {
        AccountLimitLabel(windows: accountLimits.windows(for: accountID, now: Date()))
    }

    /// What a needs-attention in this pane is waiting on, in the harness's own
    /// words. Read from the snapshot file directly: the mod writes it BEFORE
    /// the hook that raises the event runs, but the watcher's own poll may not
    /// have come round yet.
    func attentionMessage(for surfaceID: UUID) -> String? {
        let url = AgentUsageWatcher.directory
            .appendingPathComponent(AgentUsage.fileName(for: surfaceID))
        let usage = (try? Data(contentsOf: url)).flatMap(AgentUsage.parse(data:))
            ?? agentUsage.usage(for: surfaceID)
        // Only a snapshot that still describes this pane's agent, waiting: a
        // Claude that quit mid-prompt left its question in the file, and a
        // later agent's needs-you must not show it.
        guard let usage, usage.turnState == .waiting,
              usage.isShown(foreground: foregroundBySurface[surfaceID]) else { return nil }
        return usage.attention?.message
    }

    /// Trims the hook-event log to a bounded tail, synchronously and BEFORE the
    /// watcher seeds its read offset — rotating under a live tail would leave
    /// that offset past the new end of file.
    ///
    /// Harness hooks append concurrently, so this is deliberately a startup-only,
    /// best-effort operation: the worst case is losing a status ping that raced
    /// the rewrite, and the next hook event restores the dot. Written atomically
    /// so a crash mid-rotation can't leave a truncated log behind.
    private func rotateAgentEventLog(at url: URL) {
        guard let data = try? Data(contentsOf: url),
              let trimmed = AgentEventLogRotation.trimmed(data) else { return }
        try? trimmed.write(to: url, options: .atomic)
    }

    /// One-shot startup replay of the existing event log, so agents that were
    /// already running before launch (panes reattached to preserved sessions)
    /// regain their status dots and tab names. The watcher itself tails only
    /// new lines. Reads a bounded tail of the log off-main; a duplicate of an
    /// event the watcher also delivers is harmless (same-state reduce).
    private func replayAgentEvents(from url: URL) {
        let maxReplayBytes = 256 * 1024
        DispatchQueue.global(qos: .utility).async { [weak self] in
            var events: [AgentEvent] = []
            if let data = try? Data(contentsOf: url), !data.isEmpty {
                let tail = data.count > maxReplayBytes ? data.suffix(maxReplayBytes) : data
                if let text = String(data: tail, encoding: .utf8) {
                    events = AgentEventReplay.liveEvents(fromJSONL: text)
                }
            }
            DispatchQueue.main.async {
                guard let self else { return }
                // Replayed state must not ring bells — it's potentially stale.
                if !events.isEmpty { self.handleAgentEvents(events, replay: true) }
                // Only now is "who is waiting" known; the inbox waits for it.
                self.hasReplayedAgentEvents = true
                self.publishAttentionCount()
            }
        }
    }

    /// Set once the startup replay has been applied: until then the board
    /// doesn't yet know which panes are waiting.
    private(set) var hasReplayedAgentEvents = false

    /// Fired when a report raises "needs you" (a decision; once per 2 s
    /// moment, repeats included, never during replay). Payload: pane surface,
    /// agent kind, the owning project (per-project notification overrides are
    /// resolved by the receiver), and the agent's own words when the report
    /// carried them.
    var onAgentNeedsAttention: ((Surface, AgentKind, ProjectRuntime, String?) -> Void)?

    /// Fired when a pane's agent finished a turn (running → idle, or a
    /// terminal notice classified as finished). The message is the agent's own
    /// notice when one came with it. Banner only: no badge, no inbox entry.
    var onAgentTurnFinished: ((Surface, AgentKind, ProjectRuntime, String?) -> Void)?

    /// Per-project dock-badge gate (nil → everything counts). The in-app
    /// bell/inbox always sees every unread pane — only the Dock badge is
    /// filtered (a suppressed project shouldn't nag from the Dock).
    var badgeEligible: ((ProjectRuntime) -> Bool)?

    /// Resolves a project's identity (color + custom glyph) from its
    /// settings; nil closure or nil fields → default rendering.
    var projectIdentity: ((ProjectRuntime) -> (color: NSColor?, glyph: String?))?

    /// Resolves a project's agent-chooser config (enabled agents + whether the
    /// new-pane prompt is on) from per-project settings.
    var agentsProvider: ((ProjectRuntime) -> AgentSpawnConfig)?

    /// Opens Project Settings on the Agents tab (from the chooser's "Manage
    /// agents…" button).
    var onOpenAgentSettings: ((ProjectRuntime) -> Void)?

    /// If the active project has the chooser enabled AND ≥1 enabled agent,
    /// present a modal chooser BEFORE spawning; `onProceed(command)` runs for a
    /// picked agent, `onProceed(nil)` for a standard session, and neither for
    /// Cancel (no tab/pane created). Otherwise spawns immediately as a standard
    /// session.
    func chooseAgentThenSpawn(_ onProceed: @escaping (_ command: String?, _ accountID: String?) -> Void) {
        guard workspace.projects.indices.contains(workspace.activeIndex) else {
            onProceed(nil, nil); return
        }
        chooseAgentThenSpawn(in: workspace.projects[workspace.activeIndex], onProceed)
    }

    /// The same chooser against an EXPLICIT project rather than the active one.
    ///
    /// Tile mode deliberately never changes the active project, so a new
    /// session attached into a slot would otherwise be offered the agents and
    /// account default of whichever project happens to be selected behind the
    /// grid — a chooser naming the wrong project's agents is worse than none.
    ///
    /// `onCancel` runs for Cancel and for Manage. Every caller that creates
    /// nothing on cancel passes none; adding a project into a tile passes one,
    /// because the folder panel has already committed that project.
    func chooseAgentThenSpawn(in project: ProjectRuntime,
                              onCancel: (() -> Void)? = nil,
                              _ onProceed: @escaping (_ command: String?, _ accountID: String?) -> Void) {
        let config = agentsProvider?(project) ?? .disabled
        // Handoffs still waiting in this project are offered wherever a new
        // pane is: that is how the ones not picked at the wake get started.
        // They show even with the agent prompt off, which is about agents.
        let waiting = waitingHandoffs(for: project)
        let agents = config.promptOnNewPane ? config.agents : []
        guard !agents.isEmpty || !waiting.isEmpty, let window = view.window else {
            onProceed(nil, nil); return
        }
        AgentChooserSheet.present(
            agents: agents,
            handoffs: waiting.compactMap { record in
                record.surfaceID.map { .init(id: $0, title: record.label, agentID: record.agent) }
            },
            accounts: accountsProvider?() ?? [],
            defaultAccountID: projectAccountProvider?(project),
            limitSummary: { [weak self] id in self?.accountLimitLabel(for: id)?.summary },
            on: window
        ) { [weak self] outcome in
            switch outcome {
            // launch chosen agent, on the chosen account
            case let .agent(command, accountID): onProceed(command, accountID)
            case .handoff(let id):
                // The new pane is spawned on the handoff's own login, so the
                // resume line needs none of its own.
                guard let self, let record = waiting.first(where: { $0.surfaceID == id }) else {
                    onProceed(nil, nil); return
                }
                self.startWaitingHandoff(record) { [weak self] command, resuming in
                    guard let self, let command else { onProceed(nil, nil); return }
                    ZettyLog.lifecycle.log("handoff: \(SessionPersistence.shortID(for: id)) started in a new pane")
                    self.handoffBootCommands[command] = resuming ? Self.resumingHandoffMessage : Self.startingAgentMessage
                    onProceed(command, record.accountID)
                }
            case .deleteHandoff(let id):
                // Nothing was picked for the new pane yet: ask again, with
                // what is left.
                if let record = waiting.first(where: { $0.surfaceID == id }) { self?.deleteHandoff(record) }
                // A turn later: the sheet that reported this is still closing.
                DispatchQueue.main.async {
                    self?.chooseAgentThenSpawn(in: project, onCancel: onCancel, onProceed)
                }
            case let .standard(accountID):       onProceed(nil, accountID)
            case .manage:
                self?.onOpenAgentSettings?(project)
                onCancel?()
            case .cancel:                        onCancel?()   // nil → nothing created
            }
        }
    }

    /// Stamps a new pane's account: an explicit pick, else the project's
    /// default, else the agent's own default login.
    ///
    /// Every path that mints a `Surface` goes through here, and the stamp is a
    /// CONCRETE value rather than "nil means inherit". The environment a pane
    /// runs under is captured once, when libghostty creates the surface (and
    /// again by zmx when the session is created), so a value that could drift
    /// afterwards would describe a process that no longer matches — and the
    /// status chip would name the wrong login.
    /// The account a pane is actually running under: an explicit `zetty run`
    /// override if one is live, otherwise the account it was spawned with.
    ///
    /// EVERY chrome read goes through here. Two places deciding this is exactly
    /// the two-sources-of-truth trap the Spaces counts already avoid.
    func effectiveAccountID(for surface: Surface) -> String? {
        surface.runningAccountID ?? surface.accountID
    }

    /// Mutates a surface wherever it lives, mirroring `markTitleStale`.
    @discardableResult
    func updateSurfaceAnywhere(_ id: UUID, _ mutate: (inout Surface) -> Void) -> Bool {
        for project in workspace.projects
        where project.tabList.updateSurface(id, mutate) {
            return true
        }
        return false
    }

    /// Records that `zetty run` launched `accountID` in this pane.
    /// Returns an error message, or nil on success — the shape `focusPane` uses.
    func setRunningAccount(surfaceID: UUID, accountID: String) -> String? {
        guard workspace.surface(with: surfaceID) != nil else {
            return "no pane \(surfaceID.uuidString)"
        }
        updateSurfaceAnywhere(surfaceID) { $0.runningAccountID = accountID }
        setNeedsChromeRefresh(tabBar: true, sidebar: true)
        return nil
    }

    func resolvedAccountID(explicit: String?, project: ProjectRuntime?) -> String {
        if let explicit { return explicit }
        if let project, let fromProject = projectAccountProvider?(project) { return fromProject }
        return AgentAccountSupport.defaultID
    }

    /// Stamps every surface in `project` that has no account yet.
    ///
    /// Used by the paths that mint whole trees at once — layout templates and
    /// clone registration — where there is no single surface to stamp at
    /// construction. Like every other stamping site it must run BEFORE the
    /// rebuild that spawns the panes.
    func stampAccounts(in project: ProjectRuntime, accountID: String? = nil) {
        let stamp = resolvedAccountID(explicit: accountID, project: project)
        for surface in project.tabList.trees.flatMap(\.layout.surfaces) where surface.accountID == nil {
            project.tabList.updateSurface(surface.id) { $0.accountID = stamp }
        }
    }

    /// Opens a new tab, optionally injecting a startup command once its pane
    /// spawns (used by the agent chooser). Shared by the interactive path.
    func performNewTab(startupCommand: String?, accountID: String? = nil) {
        workspace.activeTabList.newTab()
        if let id = workspace.activeTabList.activeTree.focusedSurface?.id {
            // MUST precede rebuildSurfaceNodeView(): `pair(for:)` reads the
            // surface environment exactly once, at creation. A stamp applied
            // after the rebuild leaves a pane whose chip claims one account
            // while its process runs on another.
            let stamp = resolvedAccountID(explicit: accountID, project: workspace.activeProject)
            workspace.activeTabList.updateSurface(id) { $0.accountID = stamp }
            if let startupCommand { pendingStartupCommands[id] = startupCommand }
        }
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// Splits the focused pane, optionally injecting a startup command once the
    /// new pane spawns (used by the agent chooser). Shared by the split actions.
    func performSplit(direction: SplitDirection, startupCommand: String?, accountID: String? = nil) {
        // Where the pane is now, not where it was spawned.
        let workingDir = currentDirectory(for: paneTree.focusedSurface)
        // Stamped at construction, before the surface reaches the tree — so it
        // is in place well ahead of the rebuild that spawns it.
        let newSurface = Surface(
            workingDir: workingDir,
            accountID: resolvedAccountID(explicit: accountID, project: workspace.activeProject))
        if let startupCommand { pendingStartupCommands[newSurface.id] = startupCommand }
        paneTree.splitFocused(direction: direction, newSurface: newSurface)
        rebuildAndFocus()
    }

    /// Every configured agent account, for the pickers.
    var accountsProvider: (() -> [AgentAccount])?

    /// Set while this Mac serves its workspace (`zetty-serve`). Called with
    /// each snapshot that differs from the last one sent.
    var onSnapshotChanged: ((StatusSnapshot) -> Void)? {
        didSet { lastPublishedSnapshot = nil }
    }
    private var lastPublishedSnapshot: StatusSnapshot?
    /// At most one snapshot a second goes out, the last one always.
    private var snapshotThrottle = SnapshotThrottle(interval: 1)

    /// The user's other Macs (`zetty-remote-machines`), as the client last
    /// reported them. Empty while the feature is off.
    private(set) var remoteMachines: [RemoteMachine] = []

    // MARK: - Another Mac's project

    /// Built on first use; it keeps the viewer's remembered tabs and focus
    /// for the app's life, and recently left projects' panes connected.
    private var remoteProject: RemoteProjectController?
    /// Runs one request on another Mac (by stable id) through the control
    /// socket's remote path, blocking; set by `AppDelegate`. Only
    /// `remoteEditSender` calls it, off main (phase 4).
    var remoteCommandRunner: RemoteEditSender.Runner?
    let remoteEditSender = RemoteEditSender()
    /// The remote view an edit's answer belongs to, shown or not: the
    /// answer may come back after the window left it.
    var remoteProjectForAnswers: RemoteProjectController? { remoteProject }

    /// Moves a pane shown on two Macs to the size of this screen when the
    /// user comes to it here (`RemoteSizeHandoff`).
    lazy var remoteSizeHandoff: RemoteSizeHandoffController = {
        let handoff = RemoteSizeHandoffController()
        handoff.viewController = self
        return handoff
    }()

    /// Another Mac's project controller, once built.
    var remoteProjectController: RemoteProjectController? { remoteProject }

    /// This Mac's pane holding `responder`, when it has a live terminal.
    func localSurface(containing responder: NSView) -> Surface? {
        guard let id = registry.surfaceID(containing: responder) else { return nil }
        return surface(with: id)
    }

    /// Writes `text` into `surface`'s pty as typed input.
    func typeRaw(_ text: String, into surface: Surface) {
        registry.sendText(text, to: surface)
    }

    /// The controller while one of another Mac's projects is in the window
    /// (never in tile mode, which spans this Mac's projects only).
    var shownRemoteProject: RemoteProjectController? {
        guard !tileMode, let remoteProject, remoteProject.projectID != nil else { return nil }
        return remoteProject
    }

    var isShowingRemoteProject: Bool { shownRemoteProject != nil }

    /// Shows `projectID` from that Mac in place of the active project's tabs
    /// and panes. The local project stays selected underneath.
    /// Shows that Mac's project; false (doing nothing) when the Mac is no
    /// longer listed.
    @discardableResult
    func showRemoteProject(machineID: String, projectID: String) -> Bool {
        guard let machine = remoteMachines.first(where: { $0.stableID == machineID }) else { return false }
        exitCopyModeIfActive()
        let remote = remoteProject ?? {
            let made = RemoteProjectController(
                zettyExecutable: Bundle.main.executablePath ?? "/Applications/zetty.app/Contents/MacOS/zetty",
                terminalConfiguration: ghosttyConfiguration)
            made.onChange = { [weak self] in self?.setNeedsChromeRefresh(tabBar: true) }
            made.onEdit = { [weak self] in self?.performRemoteEdit($0) }
            made.onScrollToBottom = { [weak made] in made?.scrollToBottom() }
            remoteProject = made
            return made
        }()
        remote.noteMachines(remoteMachines)
        remote.show(machine, projectID: projectID)
        lastGitProbeDirectory = nil
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let terminal = remote.focusedTerminalView {
            view.window?.makeFirstResponder(terminal)
        }
        return true
    }

    /// Back to this Mac's active project, as it was left.
    func leaveRemoteProject() {
        guard isShowingRemoteProject else { return }
        dropRemoteProject()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// What `zetty remote list` reports. The two keys' state comes from the
    /// app delegate, which owns the server and the client.
    func remoteReport(listing: Bool, serving: Bool) -> RemoteMachinesReport {
        let now = Date()
        return RemoteMachinesReport(listing: listing, serving: serving, port: Int(RemoteProtocol.port),
                                    machines: remoteMachines.map { .init($0, now: now) },
                                    shown: shownRemoteProject?.report)
    }

    /// `zetty remote open`: what a click on the project's sidebar row does.
    /// Returns why not, or nil once it shows.
    func openRemoteProject(machine machineQuery: String, project projectQuery: String) -> String? {
        let report = remoteReport(listing: true, serving: false)
        guard let machine = report.machine(matching: machineQuery) else {
            let known = report.machines.map(\.name).joined(separator: ", ")
            return "no other Mac named '\(machineQuery)'" + (known.isEmpty ? "" : " — known: \(known)")
        }
        guard machine.state == "online" else {
            return "\(machine.name) isn't online (\(machine.summary))"
        }
        guard let project = machine.project(matching: projectQuery) else {
            return "no open project '\(projectQuery)' on \(machine.name)"
        }
        leaveTileModeForSidebarClick()
        showRemoteProject(machineID: machine.id, projectID: project.id ?? project.name)
        return nil
    }

    /// Ends the remote view without refreshing, for callers that rebuild
    /// anyway (selecting a local project or tab, entering tile mode).
    private func dropRemoteProject() {
        guard let remoteProject, remoteProject.projectID != nil else { return }
        remoteProject.close()
        remoteProject.view.removeFromSuperview()
        tabBarView?.isReadOnly = false
        lastGitProbeDirectory = nil
    }

    /// `"<machine> · <cwd>"` for the focused remote pane. The account, git
    /// and broadcast pills describe this Mac's panes, so they stand down.
    private func refreshStatusBarForRemote(_ remote: RemoteProjectController, statusBar: StatusBarView) {
        let machine = remote.machine?.name ?? "Another Mac"
        let location = remote.focusedPane?.cwd.map { "\(machine) · \($0)" } ?? machine
        let shell = URL(fileURLWithPath: ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh")
            .lastPathComponent
        statusBar.update(
            cwd: location,
            appearance: appearanceModeName?() ?? "System",
            scheme: ZTheme.scheme.displayName,
            shell: shell,
            zetty: "v\(Self.buildStamp)",
            ghostty: "libghostty \(Self.libghosttyVersion)"
        )
        // Zoom and Tab broadcast here are this window's own (phase 4); a
        // broadcast to another Mac's panes must show, as it does locally.
        statusBar.setZoomed(remote.isZoomed)
        statusBar.setBroadcasting(remote.isBroadcasting ? .currentTab : .off)
        statusBar.setAccount(nil, hasAccounts: false, limit: nil)
        statusBar.updateGit(GitStatus(branch: "", ahead: 0, behind: 0, changes: 0, isRepo: false))
    }

    /// A prefix binding's effect on the remote view (focus or tab moves).
    func performRemote(_ effect: RemoteModeBindings.Effect) {
        switch effect {
        case .edit(let command):
            performRemote(command: command)
        case .zoom:
            zoomPane(nil)
        case .broadcastTab:
            cycleBroadcast()
        case .focus, .cycleFocus, .nextTab, .previousTab, .selectTab:
            shownRemoteProject?.perform(effect)
            refreshTabBar()
            refreshStatusBar()
        case .passThrough, .unavailable:
            break
        }
    }

    /// The literal prefix (prefix pressed twice) goes to the remote pane.
    func sendTextToRemotePane(_ text: String) {
        shownRemoteProject?.sendText(text)
    }

    /// Menu commands that can't reach another Mac's project: this Mac's own
    /// (remove, scratch, file tree), with no verb yet (resize), or broadcast
    /// scopes past the shown tab (Cycle Broadcast toggles the Tab scope). Greyed out while one shows, and their key
    /// equivalents beep instead of falling through to the terminal (see
    /// `KeyInterceptor`). The edits that do reach it are checked per Mac by
    /// `isUnavailableWhileRemote` (phase 4).
    static let unavailableWhileRemote: Set<Selector> = [
        #selector(removeProject(_:)), #selector(newScratchTerminal(_:)), #selector(toggleFileTree(_:)),
        #selector(resizePaneLeft(_:)), #selector(resizePaneRight(_:)),
        #selector(resizePaneUp(_:)), #selector(resizePaneDown(_:)),
        #selector(broadcastProject(_:)), #selector(broadcastAgents(_:)), #selector(broadcastWorkspace(_:)),
    ]

    /// True when `event` is the key equivalent of a main-menu item in
    /// `unavailableWhileRemote`. A disabled item's chord would otherwise go
    /// on to the focused remote terminal as a keystroke.
    func isUnavailableMenuChord(_ event: NSEvent) -> Bool {
        guard let menu = NSApp.mainMenu,
              let typed = event.charactersIgnoringModifiers?.lowercased(), !typed.isEmpty else { return false }
        let mods = event.modifierFlags.intersection([.command, .shift, .option, .control])
        guard mods.contains(.command) else { return false }
        func matches(_ item: NSMenuItem) -> Bool {
            guard !item.keyEquivalent.isEmpty else { return false }
            var mask = item.keyEquivalentModifierMask.intersection([.command, .shift, .option, .control])
            if item.keyEquivalent != item.keyEquivalent.lowercased() { mask.insert(.shift) }
            return item.keyEquivalent.lowercased() == typed && mask == mods
        }
        func search(_ menu: NSMenu) -> Bool {
            menu.items.contains { item in
                if let action = item.action, isUnavailableWhileRemote(action), matches(item) { return true }
                return item.submenu.map(search) ?? false
            }
        }
        return search(menu)
    }

    /// The status-bar account chip was clicked — open Settings → Accounts.
    var onOpenAccountSettings: (() -> Void)?

    /// A project's default account id (nil = the agent's own default login).
    var projectAccountProvider: ((ProjectRuntime) -> String?)?

    /// Moves an open pane to a different account by respawning it in place.
    ///
    /// A pane's environment is captured once — by libghostty when the surface is
    /// created, and by zmx when its session is created — so this cannot be a
    /// mutation. Reusing the surface id would hand back the EXISTING pair
    /// (`SurfaceRegistry.pair(for:)` returns early for a known id) and reattach
    /// the old session with the old environment: the chip would change and
    /// nothing else would. Hence a brand-new `Surface` in the same slot.
    func respawnPane(surfaceID: UUID, accountID: String) {
        guard let old = workspace.surface(with: surfaceID),
              old.accountID != accountID,
              let project = workspace.project(containing: surfaceID),
              let treeIndex = project.tabList.trees.firstIndex(where: {
                  $0.layout.surfaces.contains { $0.id == surfaceID }
              })
        else { return }

        // It is almost certainly running an agent — that is the point of moving it.
        guard confirmClosingBusyPanes([surfaceID], what: "Pane") else { return }

        // Carry the live state forward. `lastTitle` deliberately does NOT come
        // along: the new process announces itself.
        var replacement = Surface(
            workingDir: currentDirectory(for: old),
            accountID: accountID)
        replacement.fileTreeVisible = old.fileTreeVisible
        replacement.fileTreeWidth = old.fileTreeWidth

        // Relaunch whatever was running, on the new account.
        if let running = foregroundBySurface[surfaceID], !running.isEmpty,
           SpawnableAgent.catalog.contains(where: { $0.defaultCommand == running || $0.id == running }) {
            pendingStartupCommands[replacement.id] = running
        }

        var tree = project.tabList.trees[treeIndex]
        guard tree.replaceSurface(surfaceID, with: replacement) else { return }
        project.tabList.replaceTree(at: treeIndex, with: tree)

        // End the old session on the fast path. `reconcileSessions()` is the
        // real guarantee and would catch this anyway — it re-checks ownership on
        // the main thread before killing, and the replacement has a different
        // uuid hence a different session name — but killing now leaves no window
        // where both exist.
        onSurfacesClosed?([surfaceID])
        foregroundBySurface.removeValue(forKey: surfaceID)
        lookedUpResumeSessions.removeValue(forKey: surfaceID)
        resumeLookupRetryAt.removeValue(forKey: surfaceID)

        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let view = terminalView(forSurface: replacement.id) {
            self.view.window?.makeFirstResponder(view)
        }
        onWorkspaceDidChange?()
    }

    /// The resume line for a pane, or nil when it has none.
    ///
    /// Hooks first, then each harness's own store. Hooks name the pane exactly
    /// but only fire when the agent acts, so a long-running Claude or a Codex
    /// pane that never finished a turn would have no id — on the reference
    /// workspace hooks alone covered 2 panes in 11, which would leave this
    /// button absent from most of the panes that want it.
    ///
    /// The line carries the pane's ACCOUNT: see `resumeLogin`.
    ///
    /// `foreground` replaces the probe's last reading with one the caller
    /// just took; see `probedResumableKind`.
    func agentResumeCommand(for surfaceID: UUID, using foreground: [UUID: String]? = nil) -> String? {
        guard let (kind, session) = resumableSession(for: surfaceID, using: foreground) else { return nil }
        return AgentResume.command(for: AgentState(kind: kind, status: nil, session: session),
                                   login: resumeLogin(for: surfaceID, kind: kind))
    }

    // MARK: - Moving a pane onto the bundled zmx (`+ZmxMigration`)

    /// The pane keys go to: the focused tile while the grid is up, otherwise
    /// the active tab's focused pane.
    var keyboardSurfaceID: UUID? { statusBarSurface?.id }

    func isSurfaceLive(_ surfaceID: UUID) -> Bool { registry.isLive(surfaceID) }

    /// Gives a pane that is not on screen its surface (`spawnOffscreen`).
    @discardableResult
    func spawnPaneOffscreen(_ surfaceID: UUID) -> Bool { spawnOffscreen(surfaceID) }

    /// Puts `replacement` in `oldID`'s slot, keeping its tab, split, focus,
    /// zoom and tile, and drops what was known about the old pane. Ends
    /// nothing: the caller ends the old session. False when the pane is gone.
    func swapPaneSurface(_ oldID: UUID, with replacement: Surface) -> Bool {
        guard let project = workspace.project(containing: oldID),
              let treeIndex = project.tabList.trees.firstIndex(where: {
                  $0.layout.surfaces.contains { $0.id == oldID }
              })
        else { return false }
        var tree = project.tabList.trees[treeIndex]
        guard tree.replaceSurface(oldID, with: replacement) else { return false }
        project.tabList.replaceTree(at: treeIndex, with: tree)
        if tileFocusedSurfaceID == oldID { tileFocusedSurfaceID = replacement.id }
        foregroundBySurface.removeValue(forKey: oldID)
        lookedUpResumeSessions.removeValue(forKey: oldID)
        resumeLookupRetryAt.removeValue(forKey: oldID)
        return true
    }

    /// The harness and conversation in a pane, or nil when it has no
    /// resumable agent or no session can be found.
    ///
    /// `foreground` replaces the probe's last reading with one the caller
    /// just took; see `probedResumableKind`.
    func resumableSession(for surfaceID: UUID, using foreground: [UUID: String]? = nil)
        -> (kind: AgentKind, session: AgentSession)? {
        if let known = knownResumableSession(for: surfaceID, using: foreground) { return known }
        guard let kind = probedResumableKind(for: surfaceID, using: foreground),
              let target = sessionLookupTarget(for: surfaceID, kind: kind),
              let found = AgentSessionLookup.fallbackSessions(for: [target], claimed: [])[surfaceID]
        else { return nil }
        return (kind, found)
    }

    /// `resumableSession` without the store scan: what the hooks, the mod and
    /// the cache already say. For a caller on a timer, which must not read a
    /// harness's store on the main thread; see `resumeLookupTarget`.
    func knownResumableSession(for surfaceID: UUID, using foreground: [UUID: String]? = nil)
        -> (kind: AgentKind, session: AgentSession)? {
        // The probe outranks the stored kind: a pane can carry a stale kind
        // from the era when hook events matched by directory, which is what
        // once produced `codex resume <claude id>`.
        guard let kind = probedResumableKind(for: surfaceID, using: foreground) else { return nil }

        // Only a hook session of the PROBED kind: the login a line is built
        // with is that harness's, and a stale kind would get the other one's.
        let state = agentState(for: surfaceID)
        if state.kind == kind, let session = state.session,
           AgentEvent.isValidSessionID(session.id) {
            return (kind, session)
        }
        // The mod's word next: it reports the session as the process starts
        // and again after a /clear, where a hook only names it on the next
        // prompt. Cheaper and more exact than scanning transcripts below.
        if let session = modReportedSession(for: surfaceID, kind: kind) {
            return (kind, session)
        }
        if let cached = lookedUpResumeSessions[surfaceID], cached.kind == kind {
            return (kind, cached.session)
        }
        return nil
    }

    /// What a store scan needs to find this pane's session, for a caller that
    /// runs `AgentSessionLookup` itself, off-main, and hands the answer back
    /// through `rememberLookedUpSession`.
    func resumeLookupTarget(for surfaceID: UUID, using foreground: [UUID: String]? = nil)
        -> AgentSessionLookup.Target? {
        probedResumableKind(for: surfaceID, using: foreground)
            .flatMap { sessionLookupTarget(for: surfaceID, kind: $0) }
    }

    func rememberLookedUpSession(_ session: AgentSession, kind: AgentKind, for surfaceID: UUID) {
        lookedUpResumeSessions[surfaceID] = (kind, session)
    }

    /// The login `kind` is running under in this pane.
    func harnessAccount(for surfaceID: UUID, kind: AgentKind) -> AccountResolution {
        guard let surface = workspace.surface(with: surfaceID) else { return .default }
        return AgentAccountResolver.harnessAccount(
            agentID: kind.rawValue,
            runningAccountID: surface.runningAccountID,
            spawnedAccountID: surface.accountID,
            accounts: accountsProvider?() ?? [],
            home: NSHomeDirectory())
    }

    /// What the resume must change so the agent comes back under the login it
    /// was running as.
    ///
    /// Only a running login that differs from the spawn one needs anything:
    /// the pane's shell still holds the SPAWN account's env, so a bare
    /// `claude --resume` there would reopen the conversation under the wrong
    /// login — an account's variable is assigned, and the default login in a
    /// pane spawned on an account has that variable removed.
    func resumeLogin(for surfaceID: UUID, kind: AgentKind) -> ResumeLogin {
        guard let surface = workspace.surface(with: surfaceID) else { return .inherited }
        return AgentAccountResolver.resumeLogin(
            agentID: kind.rawValue,
            runningAccountID: surface.runningAccountID,
            spawnedAccountID: surface.accountID,
            accounts: accountsProvider?() ?? [],
            home: NSHomeDirectory())
    }

    /// What `AgentSessionLookup` needs for this pane, in the store of the login
    /// it is running — each config dir keeps its own transcripts.
    ///
    /// The directory falls back to the one the pane was created in: a pane
    /// that was never shown has reported none, and an agent started there
    /// recorded exactly that. A wrong guess costs nothing, since a candidate
    /// is confirmed against the directory inside its transcript. It is made
    /// physical because that is what a harness records: a pane under `/tmp`
    /// reports `/tmp/…` while its Codex rollout says `/private/tmp/…`, and
    /// the two never matched.
    private func sessionLookupTarget(for surfaceID: UUID, kind: AgentKind) -> AgentSessionLookup.Target? {
        guard let cwd = PaneCwdStore.read(surfaceID)
                ?? workspace.surface(with: surfaceID).flatMap({
                    registry.workingDirectory(for: $0) ?? $0.workingDir
                })
        else { return nil }
        return AgentSessionLookup.Target(surface: surfaceID, cwd: Self.physicalPath(cwd), agent: kind,
                                         configDirectory: harnessConfigDirectory(for: surfaceID, kind: kind))
    }

    /// `path` with every symlink resolved, or `path` when it names nothing.
    private static func physicalPath(_ path: String) -> String {
        guard let resolved = realpath(path, nil) else { return path }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    /// The config dir `kind` keeps its sessions in for this pane's login; nil
    /// for the default login.
    func harnessConfigDirectory(for surfaceID: UUID, kind: AgentKind) -> String? {
        SpawnableAgent.byID(kind.rawValue)?.configDirEnvVar
            .flatMap { harnessAccount(for: surfaceID, kind: kind).env[$0] }
    }

    /// Panes whose `zetty run` override must survive the agent being gone for
    /// a while, until this deadline or until the probe sees the agent back.
    ///
    /// A restart-recovery resume waits `resumeGracePeriod` in a bare shell
    /// before it is typed, and the probe reads that shell as the `zetty run`
    /// having ended — clearing the override the resume is about to bring back.
    private var runningAccountHolds: [UUID: Date] = [:]

    /// How long a delivered recovery resume keeps its override held for the
    /// agent to appear.
    private static let runningAccountHoldAfterResume: TimeInterval = 30

    /// Marks `accountID` as running in a pane whose resume is queued, and
    /// holds it until that resume has had its chance.
    func holdRunningAccountForResume(surfaceID: UUID, accountID: String) {
        updateSurfaceAnywhere(surfaceID) { $0.runningAccountID = accountID }
        runningAccountHolds[surfaceID] = .distantFuture
    }

    /// Sessions resolved from a harness's own store, per surface.
    ///
    /// Cached because `AgentSessionLookup` reads transcripts off disk, and the
    /// visibility predicate below runs for every visible pane on each coalesced
    /// chrome refresh — resolving inline would put a filesystem scan on the
    /// main thread several times a second, which is the mistake the `git` pill
    /// already made here. The SESSION is cached, not the line: the account it
    /// resumes under is read when the button is pressed.
    private var lookedUpResumeSessions: [UUID: (kind: AgentKind, session: AgentSession)] = [:]
    /// When each surface that found no session may be looked up again, so a
    /// pane with none is not rescanned on every tick but is not given up on
    /// either. A once-only lookup ran as Codex started, before it had written
    /// its session file (it does on the first message), and the pane never
    /// got the button for the rest of that agent's life.
    private var resumeLookupRetryAt: [UUID: Date] = [:]
    private static let resumeLookupRetry: TimeInterval = 10

    /// Whether the pane shows a restart button.
    ///
    /// BOTH halves, because the restart now types into the live agent: there
    /// has to be an agent running to quit (the probe), and an id to come back
    /// to. Requiring only the id would offer the button on a pane sitting at a
    /// shell, where `/exit` goes nowhere.
    func canRefreshAgent(surfaceID: UUID) -> Bool {
        guard let kind = probedResumableKind(for: surfaceID),
              AgentResume.canRestart(kind) else { return false }
        return AgentResume.command(for: agentState(for: surfaceID)) != nil
            || modReportedSession(for: surfaceID, kind: kind) != nil
            || lookedUpResumeSessions[surfaceID] != nil
    }

    /// The Claude session Zetty's mod reports for this pane. Only for a pane
    /// the probe sees Claude in, and only while the snapshot still describes
    /// it — the same two checks every other reader of the snapshot makes.
    private func modReportedSession(for surfaceID: UUID, kind: AgentKind) -> AgentSession? {
        guard kind == .claude, let usage = shownUsage(for: surfaceID),
              let id = usage.session else { return nil }
        let cwd = PaneCwdStore.read(surfaceID)
            ?? workspace.surface(with: surfaceID)?.workingDir ?? NSHomeDirectory()
        return AgentSession(id: id, cwd: usage.cwd ?? cwd)
    }

    /// The resumable harness the probe sees in this pane, if any.
    ///
    /// The PROBE, never `AgentState.kind` — a pane can carry a stale kind from
    /// the era when hook events matched by directory, which is what once
    /// produced `codex resume <claude id>`.
    ///
    /// `foreground` is a reading the caller just took. The poll that fills
    /// `foregroundBySurface` stops while no Zetty window is on screen, so the
    /// map can be hours stale exactly when a project is being put away.
    func probedResumableKind(for surfaceID: UUID, using foreground: [UUID: String]? = nil) -> AgentKind? {
        guard let running = (foreground ?? foregroundBySurface)[surfaceID], !running.isEmpty,
              let kind = AgentKind(rawValue: running) else { return nil }
        // Resumability is `AgentResume`'s answer, not a list kept beside it.
        guard AgentResume.canRestart(kind) else { return nil }
        return kind
    }

    /// Fills the cache for panes the hooks missed, off-main, retrying a pane
    /// that found nothing every `resumeLookupRetry` seconds.
    ///
    /// Hooks name the pane exactly but fire only when the agent acts, so on the
    /// reference workspace they covered 2 panes in 11 — without this the button
    /// is absent from most panes that want it.
    private func resolveMissingResumeCommands(for surfaceIDs: [UUID]) {
        let now = Date()
        var targets: [AgentSessionLookup.Target] = []
        for id in surfaceIDs {
            // A pane that stopped running an agent releases its cache entry, so
            // the button disappears and a later agent is looked up afresh.
            guard let kind = probedResumableKind(for: id) else {
                lookedUpResumeSessions.removeValue(forKey: id)
                resumeLookupRetryAt.removeValue(forKey: id)
                continue
            }
            guard lookedUpResumeSessions[id] == nil, resumeLookupRetryAt[id].map({ $0 <= now }) ?? true,
                  AgentResume.command(for: agentState(for: id)) == nil,
                  let target = sessionLookupTarget(for: id, kind: kind)
            else { continue }
            resumeLookupRetryAt[id] = now + Self.resumeLookupRetry
            targets.append(target)
        }
        guard !targets.isEmpty else { return }

        DispatchQueue.global(qos: .utility).async { [weak self] in
            let found = AgentSessionLookup.fallbackSessions(for: targets, claimed: [])
            guard !found.isEmpty else { return }
            let kinds = Dictionary(targets.map { ($0.surface, $0.agent) },
                                   uniquingKeysWith: { first, _ in first })
            DispatchQueue.main.async {
                guard let self else { return }
                for (surface, session) in found {
                    guard let kind = kinds[surface] else { continue }
                    self.lookedUpResumeSessions[surface] = (kind, session)
                }
                self.updatePaneRefreshButtons()
            }
        }
    }

    /// How often a covered pane is looked at while its agent starts.
    private static let bootCoverPollInterval: TimeInterval = 0.5

    /// Restarts and handoffs under way, per pane (`+AgentJobs`): from the
    /// app's request, or the core's or zettyd's job start, to its finish.
    var agentJobs: [UUID: AgentJob] = [:]
    /// Panes covered while their agent is relaunched, and since when.
    var relaunchingAgents: [UUID: Date] = [:]
    /// The login each handoff goes to, applied to the chip once it is back.
    var handoffTargets: [UUID: AgentCore.Target] = [:]
    /// Brief-only handoffs a move waits on, per pane (`writeBriefOnly`):
    /// where the brief lands, and who is told once the job ends.
    var briefOnlyWaiters: [UUID: (path: String, done: (BriefOnlyResult) -> Void)] = [:]
    /// Projects being moved from the menu, to the Mac's name: their rows say so.
    var projectsMoving: [UUID: String] = [:]
    /// "Move to ▸ <Mac>" chosen in the sidebar; the app runs the move.
    var onMoveToMac: ((ProjectRuntime, String) -> Void)?
    /// "Resume Here" chosen on a failed or uncertain move.
    var onResumeMove: ((ProjectRuntime) -> Void)?
    /// The handoff menu's targets, as the core last listed them
    /// (`refreshHandoffTargets`).
    var handoffTargetList: [AgentCore.TargetEntry] = []
    /// Panes whose ⟳ click is reading the box before it asks or starts, so a
    /// second click meanwhile does not start a second restart.
    private var agentRestartPrechecks: Set<UUID> = []

    /// Moving panes off an older zmx (`+ZmxMigration`).
    let zmxMigration = ZmxMigrationState()
    /// `zetty-zmx-auto-migrate`, read at each pass.
    var zmxAutoMigrate: (() -> Bool)?
    /// Whether another Mac shows a session (`RemoteServer.isServing`); nil
    /// while not serving.
    var isSessionViewedRemotely: ((String) -> Bool)?


    /// Drops what is cached about the pane's conversation: the agent that
    /// comes up next in it is a different one.
    func forgetResumeSession(for surfaceID: UUID) {
        lookedUpResumeSessions.removeValue(forKey: surfaceID)
        resumeLookupRetryAt.removeValue(forKey: surfaceID)
    }

    /// Restarts the pane's agent on its existing conversation: run by the
    /// agent core for a zmx pane and by zettyd for a server pane
    /// (`+AgentJobs`), which quit the agent inside the live session and type
    /// its resume line while the app covers the pane. Nothing is freed —
    /// `ghostty_surface_free` on a live preserved surface can block the main
    /// thread, and driving the session externally avoids the question.
    func refreshAgentPane(surfaceID: UUID) {
        // The button only shows on a resumable agent; a click that races its
        // exit, or a second click mid-restart, is simply ignored.
        guard agentJobs[surfaceID] == nil, !agentRestartPrechecks.contains(surfaceID),
              let kind = probedResumableKind(for: surfaceID) else { return }
        // A draft or a question in the box goes with the agent, and is not
        // ours to throw away: ask first. The core reads the screen (a server
        // pane's through the route), which runs zmx, so off-main.
        agentRestartPrechecks.insert(surfaceID)
        let session = SessionPersistence.sessionName(for: surfaceID)
        let core = agentCore
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var holdsInput = false
            if case .box(let empty, _)? = try? core?.call(.boxEmpty(session: session, harness: kind.rawValue)) {
                holdsInput = !empty
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.agentRestartPrechecks.remove(surfaceID)
                guard self.agentJobs[surfaceID] == nil,
                      self.probedResumableKind(for: surfaceID) != nil else { return }
                if holdsInput, !self.confirmDiscardingAgentInput(kind) { return }
                self.restartFromGutter(surfaceID, force: false)
            }
        }
    }

    /// Covers the pane and asks for the restart; a turn in progress is asked
    /// about, then asked for again with `force`.
    private func restartFromGutter(_ surfaceID: UUID, force: Bool) {
        let route: AgentJobRoute
        switch agentJobRoute(for: surfaceID) {
        case .success(let found): route = found
        case .failure(let refusal): return presentAgentRestartFailure(refusal.message)
        }
        coverForAgentJob(surfaceID, .restart)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            // The box was read and the person answered: nothing is kept.
            let answer = Self.requestRestart(route, force: force, keepingInput: false)
            DispatchQueue.main.async {
                guard let self else { return }
                switch answer {
                case .started, .asked, .cancelled:
                    break
                case .declined:
                    self.endAgentJob(surfaceID, success: nil)
                    if self.confirmClosingBusyPanes([surfaceID], what: "Agent") {
                        self.restartFromGutter(surfaceID, force: true)
                    }
                case .refused(let message):
                    self.endAgentJob(surfaceID, success: nil)
                    self.presentAgentRestartFailure(message)
                }
            }
        }
    }

    /// Asks before a restart discards what the agent's box holds. Neither
    /// harness brings a draft back: measured on claude 2.1.341, a draft was
    /// gone after its Claude was ended and resumed.
    private func confirmDiscardingAgentInput(_ kind: AgentKind) -> Bool {
        guard !isServingControlRequest else { return false }
        let alert = NSAlert()
        alert.messageText = "Restart \(kind.displayName)?"
        alert.informativeText = "Its prompt box holds text that has not been sent, or a question "
            + "waiting for an answer. Restarting discards it."
        alert.addButton(withTitle: "Restart")
        alert.addButton(withTitle: "Cancel")
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// CLI `restart-agent` and `handoff`: the pane named by the caller, where
    /// its job would run, and the pane covered for a restart. On main; the
    /// request itself goes off it (`requestRestart`, `requestHandoff`).
    func prepareCLIAgentJob(target: PaneSelector, _ job: AgentJob,
                            cancel: Bool = false) -> Result<(UUID, AgentJobRoute), ControlError> {
        let pane: StatusSnapshot.Pane
        do { pane = try target.resolve(in: statusSnapshot().panes) } catch {
            return .failure(.protocolError(error.localizedDescription))
        }
        guard let surface = surface(withShortID: pane.id) else {
            return .failure(.protocolError("pane \(pane.id) not found"))
        }
        if !cancel, agentJobs[surface.id] == .restart {
            return .failure(.protocolError("the agent in pane \(pane.id) is already restarting"))
        }
        if job == .restart, !surface.onServer, probedResumableKind(for: surface.id) == nil {
            return .failure(.protocolError("pane \(pane.id) is not running Claude or Codex"))
        }
        switch agentJobRoute(for: surface.id) {
        case .failure(let refusal): return .failure(.protocolError(refusal.message))
        case .success(let route):
            if job == .restart { coverForAgentJob(surface.id, .restart) }
            return .success((surface.id, route))
        }
    }

    /// The answer to a CLI request, on main: a job that did not start leaves
    /// the pane as it was. A handoff remembers the login it goes to.
    func agentJobAnswered(_ surfaceID: UUID, _ job: AgentJob, _ answer: AgentJobAnswer, to name: String? = nil) {
        switch answer {
        case .started, .asked:
            if job == .handoff { noteHandoffStarted(surfaceID, to: name) }
        case .refused, .declined:
            if agentJobs[surfaceID] == job { endAgentJob(surfaceID, success: nil) }
        case .cancelled:
            break
        }
    }

    /// The chrome host for a pane, in whichever view is on screen.
    ///
    /// Tile mode replaces the pane area outright, so while the grid is up
    /// `rootContentView` holds no `LeafContainerView` at all — a lookup walking
    /// only it finds nothing, which is why the restart button never appeared
    /// for a workspace living in tile mode. One lookup rather than a tileMode
    /// branch per action, so a new action cannot forget the grid.
    private func restartPresenter(for surfaceID: UUID) -> (any AgentRestartPresenting)? {
        if tileMode { return tileGridView?.tile(for: surfaceID) }
        guard let root = rootContentView else { return nil }
        return Self.leafContainers(in: root).first { $0.surfaceID == surfaceID }
    }

    func setPaneReloading(_ reloading: Bool, for surfaceID: UUID) {
        restartPresenter(for: surfaceID)?.setReloading(reloading)
    }

    func setRefreshSpinning(_ spinning: Bool, for surfaceID: UUID,
                                    success: Bool? = nil) {
        restartPresenter(for: surfaceID)?.setRefreshSpinning(spinning, success: success)
    }

    func presentAgentRestartFailure(_ message: String, title: String = "Could not restart the agent") {
        guard let window = view.window else { return }
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.beginSheetModal(for: window, completionHandler: nil)
    }

    /// The `Account ▸` menu for a pane: every account plus the default, with the
    /// pane's current one checked.
    func accountMenuEntries(for surfaceID: UUID)
        -> [(id: String, title: String, color: NSColor?, isCurrent: Bool)] {
        let accounts = accountsProvider?() ?? []
        guard !accounts.isEmpty else { return [] }
        let current = workspace.surface(with: surfaceID)?.accountID ?? AgentAccountSupport.defaultID
        var entries: [(id: String, title: String, color: NSColor?, isCurrent: Bool)] = [(
            id: AgentAccountSupport.defaultID,
            title: accountMenuTitle("Default", accountID: AgentAccountSupport.defaultID),
            color: nil,
            isCurrent: current == AgentAccountSupport.defaultID)]
        for account in accounts {
            entries.append((id: account.id,
                            title: accountMenuTitle(account.name, accountID: account.id),
                            color: ZTheme.projectColor(id: account.colorID),
                            isCurrent: current == account.id))
        }
        return entries
    }

    /// An account's name with its rate limits beside it, when it has any: the
    /// moment of choosing an account is when the figure is worth having.
    private func accountMenuTitle(_ name: String, accountID: String) -> String {
        accountLimitLabel(for: accountID).map { "\(name)  —  \($0.summary)" } ?? name
    }

    /// Sidebar "Rename…" — payload is the project runtime (the receiver
    /// resolves and persists the name override).
    var onRenameProject: ((ProjectRuntime) -> Void)?

    /// Sidebar "Project Settings…" — payload is the project runtime.
    var onOpenProjectSettings: ((ProjectRuntime) -> Void)?

    /// Fired when the ACTIVE project changes (select, add, remove) — the
    /// receiver re-applies per-project theme overrides.
    var onActiveProjectChanged: (() -> Void)?

    /// Resolves a project's layout template (repo `.zetty/project.json`
    /// first, then the global default) through the config core, folders
    /// absolute; nil → seed the usual single pane.
    var layoutTemplateProvider: ((ProjectRuntime) -> LayoutResolution?)?

    /// Decides whether a template's startup commands may run, and calls back
    /// with the answer, at once or after asking (a repo's own commands need
    /// the user's OK: `AppDelegate.approveTemplateCommands`). Nil → they run.
    var templateCommandApproval:
        ((ProjectRuntime, LayoutResolution, @escaping (Bool) -> Void) -> Void)?

    /// Panes whose pending command is a restart-recovery resume. Such a
    /// command must NEVER be typed into a pane that already has its agent
    /// running: the manifest is written on the assumption that the power-off
    /// killed every session, and a restart that gets CANCELLED after Zetty
    /// quit (another app blocks it, or the user backs out) breaks exactly that
    /// assumption — the app relaunches, the zmx sessions are still alive, and
    /// the resume would land in a live agent's prompt.
    private var guardedResumeSurfaces: Set<UUID> = []

    /// Startup commands awaiting injection into freshly spawned panes —
    /// in-memory only, so a
    /// relaunch can never re-run a command into a preserved session.
    private var pendingStartupCommands: [UUID: String] = [:]

    /// Template startup commands waiting on `templateCommandApproval`, and
    /// which of their panes spawned meanwhile (those are typed into at once
    /// on approval, since their spawn hook has already fired).
    private var heldTemplateCommands: [UUID: String] = [:]
    private var spawnedWhileHeld: Set<UUID> = []

    /// Queues a template's startup commands once they are allowed to run.
    /// The panes themselves open either way: declining only keeps the
    /// commands from being typed.
    private func queueTemplateCommands(_ commands: [UUID: String],
                                       from resolved: LayoutResolution,
                                       for project: ProjectRuntime) {
        guard !commands.isEmpty else { return }
        guard let approval = templateCommandApproval else {
            pendingStartupCommands.merge(commands) { _, new in new }
            return
        }
        heldTemplateCommands.merge(commands) { _, new in new }
        approval(project, resolved) { [weak self] run in
            self?.releaseHeldTemplateCommands(Array(commands.keys), run: run)
        }
    }

    private func releaseHeldTemplateCommands(_ ids: [UUID], run: Bool) {
        var spawnedCommands: [UUID: String] = [:]
        for id in ids {
            guard let command = heldTemplateCommands.removeValue(forKey: id) else { continue }
            let spawned = spawnedWhileHeld.remove(id) != nil
            guard run else { continue }
            if spawned && registry.isLive(id) {
                spawnedCommands[id] = command
            } else if pendingStartupCommands[id] == nil {
                // Not spawned yet, or hibernated while the prompt was open:
                // typed when its shell starts.
                pendingStartupCommands[id] = command
            }
        }
        typeIntoIdleShells(spawnedCommands)
    }

    /// Panes that opened while the prompt was up: by the time it is answered
    /// one may be running something else (an agent, `ssh`), which would get
    /// the command. It is typed only where the shell is still in front. A
    /// pane whose foreground can't be probed (sessions not preserved) is
    /// typed into as before.
    private func typeIntoIdleShells(_ commands: [UUID: String]) {
        guard !commands.isEmpty else { return }
        let zmx = ZmxRunner.locate()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let pids = ZmxRunner.sessionPIDs(zmxPath: zmx)
            let ps = pids.isEmpty ? nil : ZmxRunner.psSnapshot()
            DispatchQueue.main.async {
                guard let self else { return }
                for (id, command) in commands {
                    if let ps, let pid = pids[SessionPersistence.sessionName(for: id)],
                       let running = ForegroundProcess.command(forSessionPID: pid, psOutput: ps) {
                        ZettyLog.lifecycle.log(
                            "startup commands: not typed into \(SessionPersistence.shortID(for: id))"
                            + " — \(running) is running there")
                        continue
                    }
                    self.deliverAfterSpawn(ShellLine.typed(command), to: id, after: Self.spawnGracePeriod)
                }
            }
        }
    }

    /// Clones whose copy is in flight — rendered as transient "Cloning…"
    /// spinner rows spliced under their source (never persisted). Keyed by a
    /// token returned to the copy site so it can clear its own row on finish.
    private var pendingClones: [(id: UUID, sourceRootPath: String, displayName: String)] = []

    /// Registers a "Cloning…" placeholder row under the source and returns a
    /// token; call `endPendingClone` when the copy finishes (success or fail).
    func beginPendingClone(plan: ClonePlan) -> UUID {
        let id = UUID()
        pendingClones.append((id: id, sourceRootPath: plan.sourceRootPath,
                              displayName: plan.projectName))
        refreshSidebar()
        return id
    }

    /// Clears a "Cloning…" placeholder row (the real clone row, if the copy
    /// succeeded, comes in via `registerClone`'s own refresh).
    func endPendingClone(_ id: UUID) {
        pendingClones.removeAll { $0.id == id }
        refreshSidebar()
    }

    /// How long a freshly spawned pane needs before it reads its pty — the shell,
    /// or the scrollback-restore wrapper's `zmx attach`, has to start first or the
    /// text is written into nothing. Shared by template startup commands and by
    /// CLI `send` when it had to spawn the pane itself.
    private static let spawnGracePeriod: TimeInterval = 0.8

    /// Writes `payload` verbatim into a just-spawned pane once it can read.
    /// Re-resolves the surface at delivery time so a pane closed inside the
    /// grace period is simply skipped.
    ///
    /// `skipIfAgentRunning` is the restart-recovery guard: a resume must never
    /// be typed into a pane whose agent survived (a cancelled restart), so
    /// delivery is dropped when the foreground probe still reports one there.
    private func deliverAfterSpawn(_ payload: String, to surfaceID: UUID,
                                   after delay: TimeInterval,
                                   skipIfAgentRunning: Bool = false) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
            guard let self, let surface = self.surface(with: surfaceID) else { return }
            if skipIfAgentRunning,
               let running = self.foregroundBySurface[surfaceID], !running.isEmpty,
               AgentRegistry.match(command: running) != nil {
                ZettyLog.lifecycle.log(
                    "resume: skipped for \(SessionPersistence.shortID(for: surfaceID))"
                    + " — its agent is still running")
                return
            }
            _ = self.registry.sendText(payload, to: surface)
        }
    }

    /// Injects a pane's pending startup command shortly after its view spawns.
    /// A restart-recovery resume waits longer and is guarded — see
    /// `deliverAfterSpawn` and `guardedResumeSurfaces`.
    private func injectStartupCommandIfPending(_ surfaceID: UUID) {
        if heldTemplateCommands[surfaceID] != nil {
            spawnedWhileHeld.insert(surfaceID)
            return
        }
        // The core is still planning its wake line: delivered on release.
        if wakePlanHolds.contains(surfaceID) { return }
        guard let command = pendingStartupCommands.removeValue(forKey: surfaceID) else { return }
        // A pane starting from a handoff is covered before its line is
        // typed: the grace period below is what lets the cover draw first.
        if let message = handoffBootSurfaces.removeValue(forKey: surfaceID)
            ?? handoffBootCommands.removeValue(forKey: command) {
            coverPaneWhileAgentBoots(surfaceID, message: message)
        }
        let isResume = guardedResumeSurfaces.remove(surfaceID) != nil
        if isResume, runningAccountHolds[surfaceID] != nil {
            runningAccountHolds[surfaceID] = Date()
                + Self.resumeGracePeriod + Self.runningAccountHoldAfterResume
        }
        deliverAfterSpawn(
            ShellLine.typed(command), to: surfaceID,
            after: isResume ? Self.resumeGracePeriod : Self.spawnGracePeriod,
            skipIfAgentRunning: isResume)
        scheduleHandoffConsume(surfaceID)
    }

    /// The core has planned these panes' wake lines (queued by now, or
    /// none): a pane that spawned while they were planned gets its line.
    func releaseWakePlanHold(_ ids: [UUID]) {
        for id in ids where wakePlanHolds.remove(id) != nil && registry.isLive(id) {
            injectStartupCommandIfPending(id)
        }
    }

    /// Whether a command is waiting for this pane to spawn.
    func hasPendingStartupCommand(for surfaceID: UUID) -> Bool {
        pendingStartupCommands[surfaceID] != nil
    }

    // MARK: - A pane starting from a handoff

    /// Panes whose queued startup command starts an agent from a handoff,
    /// with what their cover says. For a pane that already exists when the
    /// start is queued (a project woken as one pane).
    var handoffBootSurfaces: [UUID: String] = [:]
    /// The same, by the command itself, for a pane that does not exist yet:
    /// a new tab or split is handed its command before it has an id. A
    /// resume line names its session, so it cannot be mistaken for another.
    var handoffBootCommands: [String: String] = [:]

    private var handoffBootCovers: [UUID: ReloadingOverlay] = [:]
    private var handoffBootTimers: [UUID: Timer] = [:]

    /// How long a pane stays covered when its agent never shows: long enough
    /// for a slow start, short enough that a line that failed (a session
    /// that is gone) is seen and not hidden for good.
    private static let handoffBootTimeout: TimeInterval = 30

    /// Covers a pane from before its start line is typed until the agent is
    /// up, so what is seen is a loading state and then the agent, never
    /// `cd … && claude --resume '…' 'This project was hibernated…'` being
    /// pasted into a shell (Glen, 2026-10-08).
    ///
    /// The cover is the one the refresh button uses, and for the same
    /// reasons: a child of the terminal view, since the surface composites
    /// over anything beside it. It lifts once the pane's agent reports —
    /// its hooks through the core, or zettyd's feed for a server pane — a
    /// state other than the one it had when covered; a process existing is
    /// not a harness that has finished starting. Without hooks it lifts at
    /// the timeout. It is held here and not on the pane's container: a wake
    /// is followed by rebuilds, which make new containers and would lose
    /// track of a cover the old one put up.
    private func coverPaneWhileAgentBoots(_ surfaceID: UUID, message: String) {
        guard handoffBootCovers[surfaceID] == nil, let surface = surface(with: surfaceID) else { return }
        let cover = ReloadingOverlay(message: message)
        cover.cover(registry.terminalView(for: surface))
        handoffBootCovers[surfaceID] = cover
        ZettyLog.lifecycle.log("handoff: \(SessionPersistence.shortID(for: surfaceID)) covered while its agent starts")

        let started = Date()
        let deadline = started + Self.handoffBootTimeout
        let before = agentState(for: surfaceID)
        handoffBootTimers[surfaceID] = Timer.scheduledTimer(
            withTimeInterval: Self.bootCoverPollInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                // Closed while it was starting.
                guard let self, self.surface(with: surfaceID) != nil else {
                    self?.uncoverBootedPane(surfaceID)
                    return
                }
                let now = self.agentState(for: surfaceID)
                let isUp = now.status != nil && now != before
                guard isUp || Date() >= deadline, self.handoffBootCovers[surfaceID] != nil else { return }
                ZettyLog.lifecycle.log(
                    "handoff: \(SessionPersistence.shortID(for: surfaceID)) uncovered after "
                    + "\(Int(Date().timeIntervalSince(started)))s, agent \(isUp ? "up" : "not heard from")")
                self.uncoverBootedPane(surfaceID)
            }
        }
    }

    private func uncoverBootedPane(_ surfaceID: UUID) {
        handoffBootTimers.removeValue(forKey: surfaceID)?.invalidate()
        handoffBootCovers.removeValue(forKey: surfaceID)?.dismiss()
    }

    /// How long a restart-recovery resume waits after its pane spawns: long
    /// enough to clear `spawnGracePeriod` AND the foreground probe's first
    /// poll, which is what the guard above reads. Nothing about a resume is
    /// latency-critical.
    private static let resumeGracePeriod: TimeInterval = 4.0

    /// Gap between eagerly spawned recovery panes. A pane costs a GPU surface
    /// and its resume starts an agent process, and recovering a large workspace
    /// at login means doing that many times over: eleven agents starting at
    /// once took the reference machine's load average past 35. Spacing them is
    /// what keeps recovery from becoming a thundering herd at login.
    private static let resumeSpawnInterval: TimeInterval = 2.0

    /// Spawns the panes that still owe a queued resume, one every
    /// `resumeSpawnInterval`, WITHOUT changing what the user is looking at.
    ///
    /// A pane has no pty until its tab is shown, and the resume rides on that
    /// spawn — so without this, a project's non-active tabs stay dead until
    /// they are clicked. `ensurePaneIsLive` is the same transient
    /// select-spawn-restore the CLI's background verbs use.
    ///
    /// Hibernated projects are deliberately skipped: they were dormant before
    /// the power-off and waking them would spawn work the user put away.
    func spawnPanesAwaitingResume() {
        let pending = guardedResumeSurfaces.filter { !registry.isLive($0) }
        guard !pending.isEmpty else { return }
        ZettyLog.lifecycle.log("resume: spawning \(pending.count) unattended pane(s), one every \(Int(Self.resumeSpawnInterval))s")
        // Ordered so the log and the load are predictable run to run.
        let queue = pending.sorted { $0.uuidString < $1.uuidString }
        for (offset, surfaceID) in queue.enumerated() {
            let delay = Self.resumeSpawnInterval * Double(offset)
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                guard let self else { return }
                // Re-checked at fire time: the user may have visited the pane,
                // closed it, or hibernated its project while we waited.
                guard self.guardedResumeSurfaces.contains(surfaceID),
                      !self.registry.isLive(surfaceID),
                      let location = self.location(ofSurface: surfaceID),
                      let project = self.workspace.project(containing: surfaceID),
                      !project.isHibernated
                else { return }
                _ = self.ensurePaneIsLive(at: location)
            }
        }
    }

    /// The (project, tab, surface) triple for a surface, or nil when it is gone.
    private func location(ofSurface surfaceID: UUID)
        -> (projectIndex: Int, tabIndex: Int, surfaceID: UUID)? {
        for (projectIndex, project) in workspace.projects.enumerated() {
            for (tabIndex, tree) in project.tabList.trees.enumerated() {
                if tree.layout.surfaces.contains(where: { $0.id == surfaceID }) {
                    return (projectIndex, tabIndex, surfaceID)
                }
            }
        }
        return nil
    }

    /// Replaces `project`'s tabs with its resolved layout template (panes
    /// spawn lazily via the usual rebuild; replaced panes' sessions are
    /// killed like a close). Returns false when no template resolves.
    @discardableResult
    func applyLayoutTemplate(to project: ProjectRuntime) -> Bool {
        guard let resolved = layoutTemplateProvider?(project),
              let built = resolved.layout.template.tabList(rootPath: project.rootPath) else { return false }
        let closingSurfaces = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        project.tabList.replaceTrees(from: built.tabList)
        stampAccounts(in: project)
        queueTemplateCommands(built.commands, from: resolved, for: project)
        onSurfacesClosed?(closingSurfaces)
        refreshTabBar()
        rebuildSurfaceNodeView()
        refreshSidebar()
        return true
    }

    /// A project moved here (`zetty move`): its tabs become `template`'s
    /// (folders already made absolute by the config core).
    /// The commands are Zetty's own (each agent started on its brief), so
    /// they are typed as each shell starts, never put to the startup-command
    /// prompt. A parked project is woken, without moving the view. Returns
    /// each tab's pane ids in leaf order, or nil for an empty template.
    func openMoved(_ project: ProjectRuntime, with template: LayoutTemplate) -> [[UUID]]? {
        guard let built = template.tabList(rootPath: project.rootPath) else { return nil }
        let closing = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        project.tabList.replaceTrees(from: built.tabList)
        project.moved = nil
        stampAccounts(in: project)
        pendingStartupCommands.merge(built.commands) { _, new in new }
        onSurfacesClosed?(closing)
        // Its panes come up now, wherever the user is looking: the agents'
        // launch lines run as their shells start, and a background project's
        // shells otherwise wait for its row to be clicked (two-Mac run,
        // 2026-12-29: the move answered "resumed" and nothing had started).
        let spawn = { [weak self] in
            guard let self, let index = self.workspace.projects.firstIndex(where: { $0.id == project.id }) else { return }
            self.spawnPanesInBackground(ofProjectAt: index)
        }
        if project.isHibernated {
            wakeProject(project, movesView: false, then: spawn)
        } else {
            refreshTabBar()
            rebuildSurfaceNodeView()
            refreshSidebar()
            spawn()
        }
        onWorkspaceDidChange?()
        return project.tabList.trees.map { $0.layout.surfaces.map(\.id) }
    }

    /// Lines typed into these panes as their shells start: a hibernated
    /// project's agents restarted from their briefs as it wakes
    /// (`zetty move --resume`).
    func typeOnStart(_ commands: [UUID: String]) {
        pendingStartupCommands.merge(commands) { _, new in new }
    }

    /// Fired whenever the number of attention panes changes (Dock badge).
    var onAttentionCountChanged: ((Int) -> Void)?

    /// Routes hook events to the pane the event names (`surface`), falling back
    /// to every surface whose working directory matches the event's `cwd`, and
    /// feeds each to the status board. `replay` is the startup read of the
    /// log: quiet (no sound, banner or badge) and aged (the core's board).
    private func handleAgentEvents(_ events: [AgentEvent], replay: Bool = false) {
        let notify = !replay
        var sessionReported = false
        // To the core's board in one batch, in order; reacted to on main as
        // the answers come back.
        var board: [(report: AgentReport, surface: Surface, project: ProjectRuntime)] = []

        var server: [(report: AgentReport, pane: UUID)] = []

        func apply(_ event: AgentEvent, to surface: Surface, in project: ProjectRuntime) {
            // A server pane zettyd holds has its agent on zettyd's board.
            if ServerProjectScope.zettydHolds(surface, in: project) {
                if !replay { server.append((event.report(), surface.id)) }
                return
            }
            board.append((event.report(), surface, project))
        }

        for event in events {
            // Exact routing first: a hook that ran inside a Zetty pane names it.
            if let surfaceID = event.surface,
               let project = workspace.project(containing: surfaceID),
               let surface = project.tabList.trees
                   .flatMap({ $0.layout.surfaces })
                   .first(where: { $0.id == surfaceID }) {
                // A new session id (start, /clear, --resume) is what the
                // recovery checkpoint must not miss; read before applying.
                if notify, let id = event.report().session?.id, agentState(for: surfaceID).session?.id != id {
                    sessionReported = true
                }
                apply(event, to: surface, in: project)
                // Live events only: the startup replay describes sessions that
                // may be long gone, and the override it would set is persisted.
                if notify { applyReportedAccount(from: event, to: surface) }
                // The agent a wake line started is reporting: it is back.
                if notify { consumeHandoff(surfaceID) }
                // A session a handoff started may have read its brief; a
                // server pane's hook reaches zettyd's watcher with its report.
                if notify, !ServerProjectScope.zettydHolds(surface, in: project) {
                    observeHandoffHook(event.report(), pane: surfaceID)
                }
                continue
            }
            // Fallback: an older helper, or a pane Zetty no longer has — every
            // pane whose cwd matches (two panes in one directory both light up).
            let target = Self.normalizedPath(event.cwd)
            for project in workspace.projects {
                for tree in project.tabList.trees {
                    for surface in tree.layout.surfaces {
                        let cwd = Self.normalizedPath(surface.currentDirectory
                            ?? registry.workingDirectory(for: surface) ?? surface.workingDir)
                        if cwd == target { apply(event, to: surface, in: project) }
                    }
                }
            }
        }
        reportToServer(server)
        applyAgentReports(board.map { ($0.report, $0.surface.id) }, replay: replay) { [weak self] results in
            guard let self else { return }
            var dotsChanged = false
            var accepted = false
            for (item, result) in zip(board, results) {
                guard let result else { continue }
                accepted = accepted || Self.movesAttention(result)
                if self.handleAgentResult(result, surface: item.surface, project: item.project, message: nil,
                                          report: item.report) {
                    dotsChanged = true
                }
            }
            if dotsChanged { self.setNeedsChromeRefresh(tabBar: true, sidebar: true) }
            if accepted { self.attentionChanged() }
            if sessionReported { self.onAgentSessionReported?() }
            // An agent on an older zmx may have just gone idle.
            if accepted, !replay { self.setNeedsZmxMigrationPass() }
        }
    }

    /// Called once per live batch of hook events in which some pane reported a
    /// session id it hadn't before. The recovery checkpoint refreshes on it.
    var onAgentSessionReported: (() -> Void)?

    /// Fires the needs-you and finished callbacks a board result asks for.
    /// True when the pane's shown status moved (the dots need a refresh).
    @discardableResult
    private func handleAgentResult(_ result: AgentApplyResult, surface: Surface,
                                   project: ProjectRuntime, message: String?,
                                   report: AgentReport? = nil, postFinished: Bool = true) -> Bool {
        if result.accepted, let report, let cwd = report.session?.cwd, !cwd.isEmpty {
            // Clamped to now: a report stamped in the future must not pin the
            // folder against everything the shell reports after it.
            agentCwdStamps[surface.id] = StampedPath(path: cwd, at: min(report.at, Date().timeIntervalSince1970))
            refreshCurrentDirectory(surface.id)
        }
        if result.raisedAttention, let kind = result.state.kind {
            // A repeat request in a pane already waiting is news again.
            attentionInbox.reopen(surface.id)
            // Raised live before the replay settled the inbox: still news.
            if !hasReplayedAgentEvents { raisedBeforeReplay.insert(surface.id) }
            // The agent's own words when the report carried them (a Codex
            // approval notice, the mod's message).
            onAgentNeedsAttention?(surface, kind, project, report?.message ?? message)
        }
        if result.finished, postFinished, let kind = result.state.kind {
            onAgentTurnFinished?(surface, kind, project, message)
        }
        return result.accepted && result.changedStatus
    }

    /// Whether a result can change who is waiting or unread, so the inbox
    /// and badge need recounting (not every tool call's running-while-running).
    private static func movesAttention(_ result: AgentApplyResult) -> Bool {
        result.accepted && (result.changedStatus || result.raisedAttention)
    }

    /// Panes a live report raised before the startup replay finished.
    private var raisedBeforeReplay: Set<UUID> = []

    /// While the 3 s poll drains the panes' mailboxes: the time of the drain
    /// before it, the earliest a signal delivered now can have happened. Only
    /// "command finished" uses it: stamped on delivery it outranked the
    /// SessionStart of the agent started after it, and ended that agent's
    /// dot and title (release review, 2026-11-20). Every other signal keeps
    /// its delivery time: stamped early, a Codex decision lost to the key
    /// that answered the one before, and a tick's signals all tied
    /// (review of 70c34a5).
    private var drainedSignalStamp: TimeInterval?
    /// Panes whose last progress report was a set: a clear in the same drain
    /// ends that turn before the board has answered it.
    private var progressSentRunning: Set<UUID> = []
    private var lastMailboxDrain: TimeInterval?

    /// A live pane's terminal reported a notification, progress, a finished
    /// command or a bell (spec 2026-11-14, section 7). The main registry
    /// only: a remote project's panes never reach here.
    private func handleTerminalSignal(_ signal: TerminalSignal, surfaceID: UUID) {
        guard let surface = workspace.surface(with: surfaceID),
              let project = workspace.project(containing: surfaceID) else { return }
        let kind = agentIdentity(for: surface)
        let now = Date().timeIntervalSince1970

        func report(_ state: AgentReport.State, agent: AgentKind, message: String? = nil, at: TimeInterval? = nil) {
            let report = AgentReport(source: .terminal, agent: agent, state: state, at: at ?? now, message: message)
            // The board of a server pane zettyd holds is zettyd's.
            if ServerProjectScope.zettydHolds(surface, in: project) { return reportToServer([(report, surfaceID)]) }
            applyAgentReports([(report, surfaceID)], replay: false) { [weak self] results in
                guard let self, let result = results.first ?? nil else { return }
                if self.handleAgentResult(result, surface: surface, project: project, message: message) {
                    self.setNeedsChromeRefresh(tabBar: true, sidebar: true)
                }
                if Self.movesAttention(result) { self.attentionChanged() }
            }
        }

        func finished(_ agent: AgentKind, message: String?) {
            // zettyd posts a server pane's finish (`applyServerAgentUpdate`).
            guard !surface.onServer else { return }
            noteAgentFinished(surfaceID, at: now) { [weak self] in
                self?.onAgentTurnFinished?(surface, agent, project, message)
            }
        }

        switch signal {
        case let .notification(title, body):
            // Outside an agent pane a notification is the program's own
            // business (and Zetty posts none for it, as before).
            guard let kind else { return }
            switch TerminalNotification.classify(title: title, body: body, agent: kind) {
            case .decision(let text):
                report(.needsAttention, agent: kind, message: text)
            case .finished(let text):
                // A turn ended: dim dot and a banner. The report posts the
                // banner when the pane was running; otherwise post it here
                // (deduplicated with the report's within 2 s).
                let message = text.isEmpty ? nil : text
                report(.idle, agent: kind, message: message)
                finished(kind, message: message)
            case .noState:
                break
            }
        case .progress(let active):
            let sentRunning = progressSentRunning.remove(surfaceID) != nil
            guard let kind,
                  let state = TerminalProgressPolicy.report(active: active,
                                                            current: agentState(for: surfaceID).status,
                                                            sentRunning: sentRunning)
            else { return }
            if state == .running { progressSentRunning.insert(surfaceID) }
            report(state, agent: kind)
        case .commandFinished:
            // The shell is back at its prompt: whatever agent the pane had has
            // exited, without waiting for the probe.
            guard let agent = agentState(for: surfaceID).kind else { return }
            // Drained on the tick, it is stamped with the tick before: the
            // earliest it can have happened (`drainedSignalStamp`).
            report(.ended, agent: agent, at: drainedSignalStamp)
            markTitleStale(surfaceID)
        case .bell:
            // A bell can't say whether it means a decision: a banner at most.
            guard let kind, !isPaneInView(surfaceID) else { return }
            finished(kind, message: nil)
        }
    }

    /// A key is on its way to the focused pane. For an agent that never
    /// reports moving on (`PromptAnswerPolicy`: Codex), a key in its waiting
    /// pane is the answer, so the pane runs again.
    func keyReachedFocusedPane() {
        // The focused tile while the grid is up (`statusBarSurface`).
        guard !isShowingRemoteProject, let surface = statusBarSurface,
              let project = workspace.project(containing: surface.id) else { return }
        let id = surface.id
        let current = agentState(for: id)
        guard let agent = current.kind,
              let state = PromptAnswerPolicy.report(agent: agent, current: current.status) else { return }
        let now = Date().timeIntervalSince1970
        let report = AgentReport(source: .terminal, agent: agent, state: state, at: now)
        if ServerProjectScope.zettydHolds(surface, in: project) { return reportToServer([(report, id)]) }
        applyAgentReports([(report, id)], replay: false) { [weak self] results in
            guard let self, let result = results.first ?? nil else { return }
            if self.handleAgentResult(result, surface: surface, project: project, message: nil) {
                self.setNeedsChromeRefresh(tabBar: true, sidebar: true)
            }
            if Self.movesAttention(result) { self.attentionChanged() }
        }
    }

    /// What zettyd pushed about a server pane's agent (`ServerAgentFeed`):
    /// its board is zettyd's, so the snapshot takes its word, and a question
    /// or a finished turn posts as a zmx pane's would.
    func applyServerAgentUpdate(_ update: ServerAgentFeed.Update) {
        switch update {
        case .status(let pane, let agent):
            guard let id = UUID(serverID: pane) else { return }
            let before = agentStates.state(for: id)
            let state = agent.flatMap { AgentState(board: ($0.harness, $0.state, $0.session, $0.cwd)) }
            agentStates.apply(AgentStateChange(pane: id, source: .server, state: state))
            guard agentStates.state(for: id) != before else { return }
            setNeedsChromeRefresh(tabBar: true, sidebar: true)
            if agentStates.status(id) != before.status { attentionChanged() }
        case .attention(let pane, let raised, let finished):
            guard let id = UUID(serverID: pane), let surface = workspace.surface(with: id),
                  let project = workspace.project(containing: id), let kind = agentStates.kind(id) else { return }
            if raised {
                attentionInbox.reopen(id)
                onAgentNeedsAttention?(surface, kind, project, nil)
                attentionChanged()
            }
            if finished { onAgentTurnFinished?(surface, kind, project, nil) }
        case .job(let pane, let kind, let phase, let finish, let message):
            guard let id = UUID(serverID: pane) else { return }
            if phase == "started" {
                agentJobStarted(id, kind: kind)
            } else {
                agentJobFinished(id, kind: kind, finish: finish ?? "back", message: message)
            }
        case .workspace(_, let projects):
            applyServerWorkspace(projects)
        }
    }

    /// After reports moved any pane's state: recount the inbox and badge.
    private func attentionChanged() {
        publishAttentionCount()
        // An episode that starts in the pane the user is already looking
        // at is read on arrival — visiting marks read, and they're there.
        if NSApp.isActive, let focused = paneTree.focusedSurfaceID {
            acknowledgeAttention(for: focused)
        }
    }

    /// Makes the pane's account follow the login its harness REPORTS, which is
    /// the only account of what is really running: `zetty run` reports just the
    /// launches that went through it, so a harness started by hand, or a plain
    /// one started straight after an account's, used to keep the wrong name.
    ///
    /// Only an exactly-routed event reaches here — a cwd match can name several
    /// panes, and a login belongs to one.
    private func applyReportedAccount(from event: AgentEvent, to surface: Surface) {
        let accounts = accountsProvider?() ?? []
        let next: String?
        if event.event == .ended {
            // The harness has gone, so the shell is back on the spawn login. A
            // restart quits it on purpose and brings it back under the same
            // one, and an override another harness set is not this one's to
            // clear.
            guard relaunchingAgents[surface.id] == nil,
                  let running = surface.runningAccountID,
                  running == AgentAccountSupport.defaultID
                    || accounts.first(where: { $0.id == running })?.agentID == event.agent.rawValue
            else { return }
            next = nil
        } else {
            guard let directory = event.configDirectory,
                  let reported = AgentAccountResolver.accountID(
                      forReportedConfigDirectory: directory, agentID: event.agent.rawValue,
                      accounts: accounts, home: NSHomeDirectory())
            else { return }
            next = AgentAccountResolver.runningOverride(reported: reported,
                                                        spawned: surface.accountID)
        }
        guard next != surface.runningAccountID else { return }
        updateSurfaceAnywhere(surface.id) { $0.runningAccountID = next }
    }

    private var attentionInboxSettled = false

    private func saveAttentionInboxIfChanged() {
        let snapshot = attentionInbox.snapshot
        guard snapshot != savedAttentionSnapshot, let store = attentionInboxStore else { return }
        if (try? store.save(snapshot)) != nil { savedAttentionSnapshot = snapshot }
    }

    /// Whether the user can see this pane right now: Zetty is active, its
    /// window is key, and the pane is drawn — in the selected project's
    /// visible tab (only the zoomed pane while one is zoomed), or a tile on
    /// screen. A pane in view never banners: its state is already in front of
    /// you. Per Mac: a remote viewer's screen doesn't count here.
    func isPaneInView(_ surfaceID: UUID) -> Bool {
        guard NSApp.isActive, view.window?.isKeyWindow == true else { return false }
        if tileMode { return tileGridView?.attachedSurfaceIDs.contains(surfaceID) ?? false }
        let project = workspace.activeProject
        guard !project.isHibernated else { return false }
        let tree = project.tabList.activeTree
        if let zoomed = tree.zoomedSurfaceID { return zoomed == surfaceID }
        return tree.layout.surfaces.contains { $0.id == surfaceID }
    }

    /// Recomputes the UNREAD attention count and fires the callback — always,
    /// so a config reload can re-apply Dock-badge gating even when the count
    /// itself is unchanged (re-setting the same badge is free). Syncs the
    /// inbox first so ended attention episodes drop their read marks. The
    /// bell shows every unread pane; the Dock badge only badge-eligible ones.
    func publishAttentionCount() {
        let needsAttention = AttentionInbox.waitingPanes(in: workspace.projects) {
            agentState(for: $0).status
        }
        // Before the replay the board doesn't know who is waiting; syncing
        // then would drop every restored entry (and its read mark).
        guard hasReplayedAgentEvents else { return }
        if !attentionInboxSettled {
            attentionInbox.settleAfterReplay(needsAttention: needsAttention, raisedLive: raisedBeforeReplay)
            raisedBeforeReplay = []
            attentionInboxSettled = true
        } else {
            attentionInbox.update(needsAttention: needsAttention)
        }
        saveAttentionInboxIfChanged()
        sidebarView?.updateBell(count: attentionInbox.unreadCount)

        let unread = attentionInbox.unread
        let badgeCount = workspace.projects
            .filter { badgeEligible?($0) ?? true }
            .flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces } }
            .filter { unread.contains($0.id) }
            .count
        onAttentionCountChanged?(badgeCount)
    }

    /// The bell's menu: every UNREAD needs-attention pane; selecting one jumps
    /// to it, and the visit marks it read. "Clear All" marks everything read
    /// without visiting. The bell is in-app-only — independent of the
    /// notification config toggles.
    private func showAttentionMenu(from anchor: NSView) {
        let menu = NSMenu()
        let unread = attentionInbox.unread
        for (pIdx, project) in workspace.projects.enumerated() {
            for (tIdx, tree) in project.tabList.trees.enumerated() {
                for surface in tree.layout.surfaces where unread.contains(surface.id) {
                    let kind = agentState(for: surface.id).kind
                    let name = kind?.displayName ?? "agent"
                    let item = NSMenuItem(
                        title: "\(name) — \(project.name)",
                        action: #selector(attentionPanePicked(_:)), keyEquivalent: ""
                    )
                    item.target = self
                    if let kind, let icon = AgentIcons.icon(for: kind) { item.image = icon }
                    item.representedObject = [pIdx, tIdx] as [Int]
                    menu.addItem(item)
                }
            }
        }
        if menu.items.isEmpty {
            let item = NSMenuItem(title: "No unread notifications", action: nil, keyEquivalent: "")
            item.isEnabled = false
            menu.addItem(item)
        } else {
            menu.addItem(.separator())
            let clear = NSMenuItem(
                title: "Clear All",
                action: #selector(clearAllNotifications(_:)), keyEquivalent: ""
            )
            clear.target = self
            menu.addItem(clear)
        }
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: -6), in: anchor)
    }

    /// Fired when one pane's attention is marked read (visit), and when the
    /// user clears everything — the owner sweeps the matching macOS
    /// Notification Center items so they don't pile up after being seen.
    var onAttentionRead: ((UUID) -> Void)?
    var onAttentionReadAll: (() -> Void)?

    /// Marks every current attention episode read ("read all") — the bell
    /// empties and the Dock badge clears; the status dots stay truthful.
    @objc func clearAllNotifications(_ sender: Any?) {
        attentionInbox.acknowledgeAll()
        publishAttentionCount()
        onAttentionReadAll?()
    }

    /// Visiting a pane marks its current attention episode read.
    private func acknowledgeAttention(for surfaceID: UUID) {
        guard attentionInbox.unread.contains(surfaceID) else { return }
        attentionInbox.acknowledge(surfaceID)
        publishAttentionCount()
        onAttentionRead?(surfaceID)
    }

    @objc private func attentionPanePicked(_ sender: NSMenuItem) {
        guard let location = sender.representedObject as? [Int], location.count == 2 else { return }
        if location[0] != workspace.activeIndex { selectProject(at: location[0]) }
        let tabList = workspace.activeTabList
        if tabList.activeIndex != location[1] { selectTab(at: location[1]) }
    }

    // MARK: - Chrome floors

    /// Names which widget is holding the window open.
    ///
    /// AppKit turns the content view's `fittingSize` into the window's minimum
    /// content size, but reports only the total — and the symptom of a
    /// regression here is "the window won't resize", which says nothing about
    /// the cause. Every widget that could be responsible is measured
    /// separately, so the answer is in the log rather than in a bisect.
    func logChromeFloors(_ note: String) {
        let parts: [(String, NSView?)] = [
            ("sidebar", sidebarView), ("tabBar", tabBarView),
            ("statusBar", statusBarView), ("panes", rootContentView),
            ("container", contentContainer), ("content", view.window?.contentView),
        ]
        let rendered = parts.compactMap { name, candidate in
            candidate.map { "\(name)=\(Int($0.fittingSize.width))" }
        }.joined(separator: " ")
        // Footprint rides along: it is the same reading the Sessions window
        // shows, and comparing it against `footprint -p <pid>` is what catches
        // a wrong Mach flavour, which compiles fine and returns a plausible
        // wrong number.
        let footprint = ProcessFootprint.current().map(ByteFormat.short) ?? "unknown"
        ZettyLog.chrome.log("floors(\(note)) footprint=\(footprint) "
            + "min=\(Int(view.window?.contentMinSize.width ?? 0)) "
            + "actual=\(Int(view.window?.frame.width ?? 0)) \(rendered)")
        logRenderedGeometry(note)
    }

    /// `floors` reports FITTING sizes — a minimum, which says nothing about
    /// what is actually on screen. This reports the real frames plus what is
    /// living in the content container, which is where a stray full-size view
    /// shows up.
    func logRenderedGeometry(_ note: String) {
        let actual: [(String, NSView?)] = [
            ("sidebar", sidebarView), ("tabBar", tabBarView),
            ("container", contentContainer), ("panes", rootContentView),
        ]
        let widths = actual.compactMap { name, candidate in
            candidate.map { "\(name)=\(Int($0.frame.width))x\(Int($0.frame.height))" }
        }.joined(separator: " ")
        let occupants = (contentContainer?.subviews ?? [])
            .map { "\(type(of: $0)):\(Int($0.frame.width))" }
            .joined(separator: ",")
        // The sidebar's REQUESTED width beside its real one. A frame wider
        // than the request means the ceiling in `applySidebarLayout()` was
        // broken or missing, which crushes the panes and leaves a collapsed
        // sidebar on screen — say so here rather than leaving two plausible
        // numbers to compare by eye.
        let want = Int(sidebarWidthConstraint?.constant ?? 0)
        let got = Int(sidebarView?.frame.width ?? 0)
        let overflow = got > want + 1 ? " SIDEBAR-OVERFLOW want=\(want)" : ""
        ZettyLog.chrome.log("geometry(\(note)) \(widths) container=[\(occupants)]\(overflow)")
    }

    /// Measures the width the window can ACTUALLY reach, by asking for the
    /// minimum and reading back what AppKit allowed.
    ///
    /// `fittingSize` is not that number. It honours optional constraints at
    /// their own priority, so a label that will happily truncate under
    /// pressure still reports its full width — which is why a `fittingSize` of
    /// 657 can sit above a window that drags down to 320 without complaint.
    /// Only a real resize distinguishes "this constraint is required" from
    /// "this constraint is merely preferred".
    ///
    /// Opt-in via `ZETTY_PROBE_FLOOR=1` because it briefly resizes the window.
    func probeWindowFloor() {
        guard ProcessInfo.processInfo.environment["ZETTY_PROBE_FLOOR"] == "1",
              let window = view.window else { return }
        let original = window.frame
        let target = window.contentMinSize
        window.setContentSize(target)
        window.layoutIfNeeded()
        let reached = window.contentRect(forFrameRect: window.frame).size
        ZettyLog.chrome.log("probe: asked=\(Int(target.width))x\(Int(target.height)) "
            + "reached=\(Int(reached.width))x\(Int(reached.height)) "
            + "-> \(Int(reached.width) <= Int(target.width) ? "OK" : "BLOCKED")")
        logChromeFloors("at-min")

        // The reported bug was specifically "revealing the sidebar resizes the
        // window", so the pinned case is measured too rather than inferred
        // from the collapsed one.
        let wasCollapsed = sidebarCollapsed
        let wasDrawerOpen = sidebarDrawerOpen
        sidebarDrawerOpen = false
        sidebarCollapsed = false
        applySidebarLayout()
        window.setContentSize(target)
        window.layoutIfNeeded()
        let pinned = window.contentRect(forFrameRect: window.frame).size
        ZettyLog.chrome.log("probe(sidebar pinned): reached=\(Int(pinned.width)) "
            + "sidebar=\(Int(sidebarView?.bounds.width ?? 0)) "
            + "-> \(Int(pinned.width) <= Int(target.width) ? "OK" : "BLOCKED")")

        sidebarCollapsed = wasCollapsed
        sidebarDrawerOpen = wasDrawerOpen
        applySidebarLayout()

        // Now every overlay, one at a time. An overlay only exists while it is
        // open, so a floor it adds is invisible to every measurement above —
        // which is exactly how the palette shipped resizing the window on ⌘K.
        probeOverlay("palette", window: window, target: target,
                     open: { self.toggleCommandPalette(nil) },
                     isOpen: { self.commandPaletteView != nil },
                     close: { self.toggleCommandPalette(nil) })

        probeOverlay("sidebar drawer", window: window, target: target,
                     open: {
                         self.openSidebarDrawer()
                         // Skip the slide: `.animator()` sets the constant over
                         // 0.22s and the probe measures now.
                         self.sidebarEdgeConstraint?.constant = 0
                     },
                     isOpen: { self.sidebarDrawerOpen },
                     close: {
                         self.sidebarDrawerOpen = false
                         self.removeDrawerChrome()
                         self.applySidebarLayout()
                     })

        // The file viewer loads off-main, so it cannot be measured in this
        // pass. It restores the frame itself, once it has been.
        // The drawer lives INSIDE this window, unlike the detached Sessions
        // window, so it is the first overlay that can actually move the floor.
        probeOverlay("sessions drawer", window: window, target: target,
                     open: { self.setSessionsDrawer(visible: true) },
                     isOpen: { self.isSessionsDrawerVisible },
                     close: { self.setSessionsDrawer(visible: false) })

        probeOverlay("tile manager drawer", window: window, target: target,
                     open: { self.setTileManagerDrawer(visible: true) },
                     isOpen: { self.isTileManagerDrawerVisible },
                     close: { self.setTileManagerDrawer(visible: false) })

        // The grid lives inside this window too, so a floor it sets is
        // invisible to every other measurement — which is how the command
        // palette once shipped growing the window on ⌘K.
        probeOverlay("tiles", window: window, target: target,
                     open: { self.setTileMode(true) },
                     isOpen: { self.isTileModeActive },
                     close: { self.setTileMode(false) })

        // The CHOOSER specifically — it only renders when no view is open, so
        // an ordinary tiles pass measures the grid and never sees it. That gap
        // is how a row of fixed-width buttons reached the window unmeasured.
        let reopen = openTileViews
        openTileViews = []
        probeOverlay("tile chooser", window: window, target: target,
                     open: { self.setTileMode(true) },
                     isOpen: { self.isTileModeActive },
                     close: { self.setTileMode(false) })
        openTileViews = reopen

        // The picker is its own overlay, and an overlay's floor is invisible to
        // every other measurement — which is how the command palette shipped
        // growing the window on ⌘K.
        probeOverlay("tile picker", window: window, target: target,
                     open: {
                         self.setTileMode(true)
                         self.presentTileAttachPicker(slot: 0)
                     },
                     isOpen: { self.isTileAttachPickerOpen },
                     close: {
                         self.dismissTileAttachPicker()
                         self.setTileMode(false)
                     })

        // Another Mac's notice (phase 4) rides on the focused remote pane, so
        // it is measured only while one shows; with none it no-ops as open.
        probeOverlay("remote notice", window: window, target: target,
                     open: {
                         self.shownRemoteProject?.showNotice(
                             "the link to that Mac dropped after the command was sent; it may still have run "
                             + "there (check with zetty remote run that-mac status)")
                     },
                     isOpen: { self.shownRemoteProject?.isShowingNotice ?? true },
                     close: { self.shownRemoteProject?.hideNotice() })

        probeSessionRows()
        probeFileViewer(window: window, target: target, original: original)
    }

    /// Opens one overlay, measures the width the window can reach with it up,
    /// and closes it again. No-ops the open/close when it is already showing.
    private func probeOverlay(_ name: String, window: NSWindow, target: NSSize,
                              open: () -> Void, isOpen: () -> Bool, close: () -> Void) {
        let wasOpen = isOpen()
        if !wasOpen { open() }
        window.setContentSize(target)
        window.layoutIfNeeded()
        let reached = window.contentRect(forFrameRect: window.frame).size
        ZettyLog.chrome.log("probe(\(name)): reached=\(Int(reached.width))x\(Int(reached.height)) "
            + "-> \(Int(reached.width) <= Int(target.width) ? "OK" : "BLOCKED")")
        if !wasOpen { close() }
    }

    /// Proves the Sessions window's data path end to end: activate the
    /// sampler, let two probe ticks land, and report what a row would say.
    ///
    /// Worth its own pass because every failure here is silent — an empty
    /// `lastSessionPIDs`, a sampler that never ingests, or a CPU column stuck
    /// on nil all render as a window that merely looks quiet.
    private func probeSessionRows() {
        sessionSampler.isActive = true
        // Two ticks of the 3s foreground probe: one to seed, one to difference.
        DispatchQueue.main.asyncAfter(deadline: .now() + 7) { [weak self] in
            guard let self else { return }
            let rows = self.taskRows()
            let rated = rows.filter { $0.load.cpuPercent != nil }.count
            let top = rows.first.map { row -> String in
                let cpu = row.load.cpuPercent.map { String(format: "%.1f", $0) } ?? "nil"
                return "\(row.running)@\(row.paneLabel ?? "orphan") cpu=\(cpu) "
                    + "rss=\(ByteFormat.short(row.load.rssBytes))"
            } ?? "none"
            // `active` and `cachedPIDs` are the difference between "the data
            // path is broken" and "the foreground probe never ticked because
            // Zetty was not the active app", which look identical at rows=0.
            ZettyLog.chrome.log("probe(sessions): rows=\(rows.count) rated=\(rated) "
                + "orphans=\(rows.filter(\.isOrphan).count) "
                + "active=\(NSApp.isActive) cachedPIDs=\(self.lastSessionPIDs.count) "
                + "owned=\(self.sessionOwnerSurfaceIDs.count) top=[\(top)]")
            self.sessionSampler.isActive = false
        }
    }

    /// The file viewer's own pass. It reads and highlights off-main, so the
    /// panel does not exist until a later run-loop turn; everything else in the
    /// probe is synchronous. A real file is used rather than a synthetic one so
    /// the measurement covers the header, the footer pill and the highlighter's
    /// output, which is where the unbounded labels would be.
    private func probeFileViewer(window: NSWindow, target: NSSize, original: NSRect) {
        let sample = Bundle.main.bundlePath + "/Contents/Info.plist"
        guard FileManager.default.isReadableFile(atPath: sample),
              presentFileViewer(path: sample, line: 1, column: nil) == nil else {
            ZettyLog.chrome.log("probe(file viewer): skipped — no readable sample")
            window.setFrame(original, display: true)
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
            guard let self else { return }
            window.setContentSize(target)
            window.layoutIfNeeded()
            let reached = window.contentRect(forFrameRect: window.frame).size
            let shown = self.fileViewerOverlay != nil
            ZettyLog.chrome.log("probe(file viewer): shown=\(shown) "
                + "reached=\(Int(reached.width))x\(Int(reached.height)) "
                + "-> \(Int(reached.width) <= Int(target.width) ? "OK" : "BLOCKED")")
            self.dismissFileViewer()
            window.setFrame(original, display: true)
        }
    }

    // MARK: - Sidebar collapse

    /// ⌘B, cycling three states rather than two: pinned → collapsed → drawer.
    ///
    /// From pinned it slides the sidebar away and the content widens, as it
    /// always has. From collapsed it floats the sidebar back OVER the content
    /// instead of pushing it aside — at a narrow window there is nothing to
    /// push aside, and the drawer is the only way the sidebar fits at all.
    @objc func toggleSidebar(_ sender: Any?) {
        if sidebarDrawerOpen { closeSidebarDrawer(); return }
        if sidebarCollapsed { openSidebarDrawer(); return }
        setSidebarCollapsed(true)
    }

    private func setSidebarCollapsed(_ collapsed: Bool) {
        guard let edge = sidebarEdgeConstraint else { return }
        sidebarCollapsed = collapsed
        sidebarResizeHandle?.isHidden = collapsed
        animateSidebar {
            edge.animator().constant = collapsed ? self.collapsedEdgeConstant : 0
            self.separatorView?.animator().alphaValue = collapsed ? 0 : 1
        }
        onWorkspaceDidChange?()
    }

    private func animateSidebar(_ body: @escaping () -> Void,
                                completion: (() -> Void)? = nil) {
        NSAnimationContext.runAnimationGroup({ ctx in
            ctx.duration = 0.22
            ctx.allowsImplicitAnimation = true
            body()
        }, completionHandler: completion)
    }

    // MARK: - Sidebar drawer

    /// Floats the collapsed sidebar over the content, behind a scrim.
    ///
    /// The live `SidebarView` is reused, never a second instance: two of them
    /// would each rebuild their outline on every chrome refresh, which is the
    /// cost the whole coalescing design exists to avoid.
    private func openSidebarDrawer() {
        guard sidebarCollapsed, !sidebarDrawerOpen,
              let sidebar = sidebarView, let container = contentContainer else { return }

        sidebarDrawerOpen = true
        installDrawerChrome(over: container, raising: sidebar)
        // Re-pin the container to the view, then put the sidebar back
        // off-screen and force a layout so the slide starts from the edge
        // rather than jumping to its open position.
        applySidebarLayout()
        sidebarEdgeConstraint?.constant = collapsedEdgeConstant
        sidebarScrim?.alphaValue = 0
        view.layoutSubtreeIfNeeded()

        animateSidebar {
            self.sidebarEdgeConstraint?.animator().constant = 0
            self.sidebarScrim?.animator().alphaValue = 1
            self.sidebarPinButton?.animator().alphaValue = 1
        }
        installDrawerKeyMonitor()
    }

    /// Slides the drawer away and restores the ordinary collapsed layout.
    func closeSidebarDrawer() {
        guard sidebarDrawerOpen else { return }
        removeDrawerKeyMonitor()
        animateSidebar({
            self.sidebarEdgeConstraint?.animator().constant = self.collapsedEdgeConstant
            self.sidebarScrim?.animator().alphaValue = 0
            self.sidebarPinButton?.animator().alphaValue = 0
        }, completion: { [weak self] in
            guard let self, self.sidebarDrawerOpen else { return }
            self.sidebarDrawerOpen = false
            self.removeDrawerChrome()
            self.applySidebarLayout()
        })
    }

    /// The drawer's pin button: keeps the sidebar where it is and goes back to
    /// pushing the content aside. Without this there is no route from a drawer
    /// back to a pinned sidebar.
    @objc private func pinSidebarFromDrawer() {
        guard sidebarDrawerOpen else { return }
        removeDrawerKeyMonitor()
        sidebarDrawerOpen = false
        sidebarCollapsed = false
        removeDrawerChrome()
        applySidebarLayout()
        animateSidebar { self.view.layoutSubtreeIfNeeded() }
        onWorkspaceDidChange?()
    }

    private func installDrawerChrome(over container: NSView, raising sidebar: NSView) {
        let scrim = SidebarScrimView()
        scrim.onClick = { [weak self] in self?.closeSidebarDrawer() }
        view.addSubview(scrim, positioned: .above, relativeTo: container)
        // The sidebar is added BELOW the content in `setupSidebarAndContent`,
        // which is right for a push layout and wrong for an overlay.
        view.addSubview(sidebar, positioned: .above, relativeTo: scrim)

        let pin = SidebarPinButton.make(target: self, action: #selector(pinSidebarFromDrawer))
        pin.alphaValue = 0
        view.addSubview(pin, positioned: .above, relativeTo: scrim)

        sidebarScrim = scrim
        sidebarPinButton = pin
        NSLayoutConstraint.activate([
            scrim.topAnchor.constraint(equalTo: view.topAnchor),
            scrim.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            scrim.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scrim.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            pin.widthAnchor.constraint(equalToConstant: SidebarPinButton.size),
            pin.heightAnchor.constraint(equalToConstant: SidebarPinButton.size),
            pin.topAnchor.constraint(equalTo: view.topAnchor, constant: SidebarPinButton.edgeGap),
        ])
        layoutDrawerChrome()
    }

    /// Pins the drawer's pin button just outside whichever edge the sidebar
    /// occupies. Re-run whenever the layout is rebuilt, since `sidebarPosition`
    /// may have flipped.
    private func layoutDrawerChrome() {
        guard let pin = sidebarPinButton, let sidebar = sidebarView else { return }
        sidebarPinEdgeConstraint?.isActive = false
        let edge: NSLayoutConstraint = sidebarPosition == .left
            ? pin.leadingAnchor.constraint(equalTo: sidebar.trailingAnchor,
                                           constant: SidebarPinButton.edgeGap)
            : pin.trailingAnchor.constraint(equalTo: sidebar.leadingAnchor,
                                            constant: -SidebarPinButton.edgeGap)
        edge.isActive = true
        sidebarPinEdgeConstraint = edge
    }

    private func removeDrawerChrome() {
        sidebarPinEdgeConstraint?.isActive = false
        sidebarPinEdgeConstraint = nil
        sidebarScrim?.removeFromSuperview()
        sidebarPinButton?.removeFromSuperview()
        sidebarScrim = nil
        sidebarPinButton = nil
    }

    private func installDrawerKeyMonitor() {
        guard sidebarDrawerKeyMonitor == nil else { return }
        sidebarDrawerKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.sidebarDrawerOpen, event.keyCode == 53,
                  event.window === self.view.window else { return event }
            self.closeSidebarDrawer()
            return nil
        }
    }

    private func removeDrawerKeyMonitor() {
        if let monitor = sidebarDrawerKeyMonitor { NSEvent.removeMonitor(monitor) }
        sidebarDrawerKeyMonitor = nil
    }

    // MARK: - Command palette

    /// Opens the ⌘K command palette, or closes it if already open.
    @objc func toggleCommandPalette(_ sender: Any?) {
        if commandPaletteView != nil {
            dismissCommandPalette()
        } else {
            presentCommandPalette()
        }
    }

    private func presentCommandPalette() {
        guard commandPaletteView == nil else { return }
        let palette = CommandPaletteView(
            commands: buildCommands(),
            onClose: { [weak self] in self?.dismissCommandPalette() }
        )
        view.addSubview(palette)
        NSLayoutConstraint.activate([
            palette.topAnchor.constraint(equalTo: view.topAnchor),
            palette.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            palette.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            palette.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        commandPaletteView = palette
    }

    private func dismissCommandPalette() {
        commandPaletteView?.removeFromSuperview()
        commandPaletteView = nil
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    // MARK: - File viewer

    /// Peeks a file in the read-only overlay, scrolled to `line`. Returns nil
    /// on success or a message describing why it couldn't be shown. The single
    /// entry point for ⌘-click and `zetty view` alike.
    @discardableResult
    func presentFileViewer(path: String, line: Int?, column: Int?) -> String? {
        var isDirectory: ObjCBool = false
        // Both early returns log: the CLI shows its message to the caller, but
        // ⌘-click and the file tree discard it, so without this a peek that
        // never opened would leave no trace at all.
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) else {
            ZettyLog.viewer.error("peek: no such file \(path)")
            return "no such file: \(path)"
        }
        guard !isDirectory.boolValue else {
            ZettyLog.viewer.error("peek: not a file \(path)")
            return "not a file: \(path)"
        }

        let settings = viewerSettingsProvider?()
        let root = workspace.activeProject.rootPath
        fileViewerRequest += 1
        let request = fileViewerRequest
        // A blank peek is only ever reported as a screenshot of an empty panel,
        // so every step from here to the rendered glyphs narrates itself.
        ZettyLog.viewer.log("""
            peek #\(request) path=\(path) \
            line=\(line ?? -1) \
            scheme=\(ZTheme.scheme.rawValue) \
            isDark=\(ZTheme.current.isDark) \
            bg1=#\(ZTheme.current.bg1) fg=#\(ZTheme.current.fg) \
            highlight='\(settings?.highlightCommand ?? "")' \
            os=\(ProcessInfo.processInfo.operatingSystemVersionString)
            """)
        // The overlay is created only once the file is known to be text, so a
        // PDF or an image never flashes an empty panel on its way to Preview.
        FileViewerLoader.load(path: path, line: line,
                              highlightCommand: settings?.highlightCommand ?? "",
                              maxBytes: settings?.maxBytes ?? AppConfig.defaultViewerMaxBytes,
                              isDarkScheme: ZTheme.current.isDark) { [weak self] loaded in
            guard let self else { return }
            guard request == self.fileViewerRequest else {
                ZettyLog.viewer.log("""
                    peek #\(request) superseded by \
                    #\(self.fileViewerRequest) — dropped
                    """)
                return
            }
            if let action = loaded.externalAction {
                // Not text: hand it off. Any existing peek is left alone — this
                // was a different file.
                let url = URL(fileURLWithPath: loaded.path)
                switch action {
                case .openWithDefaultApp:
                    // Nothing claims this type → reveal rather than fail silently.
                    if !NSWorkspace.shared.open(url) {
                        NSWorkspace.shared.activateFileViewerSelecting([url])
                    }
                case .revealInFinder:
                    // Launching would install or execute something, and the path
                    // came from untrusted terminal output. Show it instead.
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                }
                return
            }
            self.showFileViewer(loaded, projectRoot: root)
        }
        return nil
    }

    /// Presents (or reuses) the overlay for a loaded text file. At most one peek
    /// exists per window, so a second click replaces the content rather than
    /// stacking panels.
    private func showFileViewer(_ loaded: FileViewerLoader.Loaded, projectRoot: String) {
        let overlay: FileViewerOverlay
        let reused = fileViewerOverlay != nil
        if let existing = fileViewerOverlay {
            overlay = existing
        } else {
            overlay = FileViewerOverlay(onClose: { [weak self] in self?.dismissFileViewer() })
            view.addSubview(overlay)
            NSLayoutConstraint.activate([
                overlay.topAnchor.constraint(equalTo: view.topAnchor),
                overlay.leadingAnchor.constraint(equalTo: view.leadingAnchor),
                overlay.trailingAnchor.constraint(equalTo: view.trailingAnchor),
                overlay.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            ])
            fileViewerOverlay = overlay
        }
        ZettyLog.viewer.log("""
            present: overlay=\(reused ? "reused" : "new") \
            inWindow=\(overlay.window != nil) \
            hostSize=\(NSStringFromSize(self.view.bounds.size))
            """)
        overlay.show(loaded, projectRoot: projectRoot)
    }

    func dismissFileViewer() {
        fileViewerOverlay?.removeFromSuperview()
        fileViewerOverlay = nil
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// The palette's command set, mapped to the controller's existing actions.
    /// Grouped by builder rather than one flat array: the project/tab/Space
    /// groups scale with the workspace, so the list runs to a few hundred
    /// entries on a large one (the palette view renders only the first 50 and
    /// tells you how many more matched). The frequently-used groups come first
    /// so an empty query shows them before the per-project entries, which are
    /// the ones that grow with the workspace.
    private func buildCommands() -> [PaletteCommand] {
        if let remote = shownRemoteProject {
            return remoteCommands(remote)
                + viewCommands()
                + appCommands()
                + appearanceCommands()
                + projectCommands()
                + spaceCommands()
        }
        return paneCommands()
            + tabCommands()
            + viewCommands()
            + appCommands()
            + appearanceCommands()
            + projectCommands()
            + spaceCommands()
            + accountCommands()
    }

    /// Another Mac's project replaces the pane, tab and account verbs, which
    /// would act on the hidden local project, with its own navigation.
    private func remoteCommands(_ remote: RemoteProjectController) -> [PaletteCommand] {
        RemoteModeBindings.paletteEntries(tabTitles: remote.tabTitles, selectedTab: remote.selectedTabIndex,
                                          canEdit: remote.machine?.takesCommands ?? false)
            .map { entry in
                PaletteCommand(glyph: entry.glyph, label: entry.label, kbd: entry.kbd) { [weak self] in
                    self?.performRemote(entry.effect)
                }
            }
    }

    /// One entry per configured account. Opens a NEW tab stamped with the
    /// account and starts its agent there — so unlike `zetty run`, no override
    /// is involved and the chip is correct by construction. Deliberately
    /// independent of Project Settings' enabled agents: addressing an account
    /// by name is the whole point.
    private func accountCommands() -> [PaletteCommand] {
        (accountsProvider?() ?? []).compactMap { account in
            guard let agent = SpawnableAgent.byID(account.agentID) else { return nil }
            return PaletteCommand(glyph: "◉",
                                  label: "Run Account: \(account.name)",
                                  kbd: "") { [weak self] in
                self?.performNewTab(startupCommand: agent.defaultCommand,
                                    accountID: account.id)
            }
        }
    }

    /// Pane lifecycle, directional focus, zoom, copy mode. The focus/zoom/copy
    /// entries are otherwise reachable only through the ⌃B prefix layer.
    private func paneCommands() -> [PaletteCommand] {
        // Listed in BOTH modes now that the chords work in both — named for
        // what they actually divide, since "Split Pane" in a grid with no pane
        // tree on screen would be a lie.
        let what = tileMode ? "Slot" : "Pane"
        let splits: [PaletteCommand] = [
            PaletteCommand(glyph: "▮", label: "Split \(what) Right", kbd: "⌘D") { [weak self] in self?.splitVertical(nil) },
            PaletteCommand(glyph: "▬", label: "Split \(what) Down", kbd: "⇧⌘D") { [weak self] in self?.splitHorizontal(nil) },
        ]
        return [
            PaletteCommand(glyph: "+", label: "New Tab", kbd: "⌘T") { [weak self] in self?.newTab(nil) },
        ] + splits + [
            PaletteCommand(glyph: "←", label: "Focus Pane Left", kbd: "⌃B h") { [weak self] in self?.focusPane(.left) },
            PaletteCommand(glyph: "→", label: "Focus Pane Right", kbd: "⌃B l") { [weak self] in self?.focusPane(.right) },
            PaletteCommand(glyph: "↑", label: "Focus Pane Up", kbd: "⌃B k") { [weak self] in self?.focusPane(.up) },
            PaletteCommand(glyph: "↓", label: "Focus Pane Down", kbd: "⌃B j") { [weak self] in self?.focusPane(.down) },
            PaletteCommand(glyph: "↺", label: "Cycle Pane Focus", kbd: "⌃B o") { [weak self] in self?.cyclePaneFocus(nil) },
            PaletteCommand(glyph: "⤢", label: "Zoom Pane", kbd: "⌃B z") { [weak self] in self?.zoomPane(nil) },
            PaletteCommand(glyph: "⌗", label: "Enter Copy Mode", kbd: "⌃B [") { [weak self] in _ = self?.enterCopyMode() },
            PaletteCommand(glyph: "⇤", label: "Resize Pane Left", kbd: "⌥⌘←") { [weak self] in self?.resizePaneLeft(nil) },
            PaletteCommand(glyph: "⇥", label: "Resize Pane Right", kbd: "⌥⌘→") { [weak self] in self?.resizePaneRight(nil) },
            PaletteCommand(glyph: "⤒", label: "Resize Pane Up", kbd: "⌥⌘↑") { [weak self] in self?.resizePaneUp(nil) },
            PaletteCommand(glyph: "⤓", label: "Resize Pane Down", kbd: "⌥⌘↓") { [weak self] in self?.resizePaneDown(nil) },
            PaletteCommand(glyph: "×", label: "Close Pane", kbd: "⌘W") { [weak self] in self?.closePane(nil) },
            PaletteCommand(glyph: "↗", label: "Break Pane into Tab", kbd: "⌥⌘T") { [weak self] in self?.breakPaneIntoTab(nil) },
        ]
    }

    /// Tab verbs plus one "Go to Tab" entry per tab of the ACTIVE project —
    /// other projects' tabs are reachable through their "Go to Project" entry,
    /// which would otherwise multiply this list by the whole workspace.
    private func tabCommands() -> [PaletteCommand] {
        let tabList = workspace.activeTabList
        var commands: [PaletteCommand] = [
            PaletteCommand(glyph: "⊗", label: "Close Tab", kbd: "⇧⌘W") { [weak self] in self?.closeTab(nil) },
            PaletteCommand(glyph: "→", label: "Next Tab", kbd: "⌘}") { [weak self] in self?.selectNextTab(nil) },
            PaletteCommand(glyph: "←", label: "Previous Tab", kbd: "⌘{") { [weak self] in self?.selectPreviousTab(nil) },
            PaletteCommand(glyph: "✎", label: "Rename Tab…", kbd: "⌃B ,") { [weak self] in self?.beginRenameActiveTab() },
        ]
        for (index, tree) in tabList.trees.enumerated() where index != tabList.activeIndex {
            let title = tabDisplayTitle(for: tree, at: index)
            // Anchored to one of the tab's panes rather than to its index, for
            // the reason `liveIndex(of:)` gives: a tab closed or opened while
            // the palette is up would shift every index after it. (If that pane
            // is itself closed or broken out meanwhile, the entry follows the
            // pane, or no-ops — both fail closed.)
            guard let anchor = tree.layout.surfaces.first?.id else { continue }
            commands.append(PaletteCommand(glyph: "▸", label: "Go to Tab: \(title)", kbd: "") { [weak self] in
                guard let self, let found = self.location(ofSurface: anchor),
                      // Still the active project: selecting an index into a
                      // project that is no longer active would show the wrong
                      // project's tab.
                      found.projectIndex == self.workspace.activeIndex
                else { return }
                self.selectTab(at: found.tabIndex)
            })
        }
        return commands
    }

    /// Chrome toggles, the terminal's own view verbs, and broadcast scopes.
    private func viewCommands() -> [PaletteCommand] {
        // The file tree, scroll and broadcast entries act on this Mac's panes.
        let localPanes: [PaletteCommand] = isShowingRemoteProject ? [] : [
            PaletteCommand(glyph: "▤", label: "Toggle File Tree", kbd: "⇧⌘F") { [weak self] in self?.toggleFileTree(nil) },
            PaletteCommand(glyph: "⤓", label: "Scroll to Bottom", kbd: "⌘↓") { [weak self] in self?.scrollToBottom(nil) },
        ]
        let broadcast: [PaletteCommand] = isShowingRemoteProject ? [] : [
            PaletteCommand(glyph: "⇉", label: "Broadcast: Tab", kbd: "") { [weak self] in self?.setBroadcast(.currentTab) },
            PaletteCommand(glyph: "⇉", label: "Broadcast: Project", kbd: "") { [weak self] in self?.setBroadcast(.project) },
            PaletteCommand(glyph: "⇉", label: "Broadcast: Agents", kbd: "") { [weak self] in self?.setBroadcast(.agents) },
            PaletteCommand(glyph: "⇉", label: "Broadcast: Workspace", kbd: "") { [weak self] in self?.setBroadcast(.workspace) },
            PaletteCommand(glyph: "⇥", label: "Broadcast: Cycle Scope", kbd: "⇧⌘B") { [weak self] in self?.cycleBroadcast() },
            PaletteCommand(glyph: "○", label: "Broadcast: Off", kbd: "") { [weak self] in self?.setBroadcast(.off) },
        ]
        return [
            PaletteCommand(glyph: "⛶", label: "Toggle Sidebar", kbd: "⌘B") { [weak self] in self?.toggleSidebar(nil) },
        ] + localPanes + [
            PaletteCommand(glyph: "▦", label: "Tile Running Sessions", kbd: "⇧⌘G") { [weak self] in self?.toggleTileMode() },
            PaletteCommand(glyph: "▦", label: "New Tile View", kbd: "") { [weak self] in self?.setTileMode(true); self?.newTileView() },
            PaletteCommand(glyph: "✎", label: "Rename Tile View…", kbd: "") { [weak self] in self?.configureActiveTileView() },
            PaletteCommand(glyph: "▦", label: "Manage Tile Views…", kbd: "⇧⌘J") { [weak self] in self?.onShowTileManager?() },
        ] + broadcast
    }

    /// App-level verbs. Settings gets one entry per pane as well as the plain
    /// one, so "accounts" or "hooks" finds its way there without two steps.
    private func appCommands() -> [PaletteCommand] {
        var commands: [PaletteCommand] = [
            PaletteCommand(glyph: "◎", label: "Clear All Notifications", kbd: "") { [weak self] in self?.clearAllNotifications(nil) },
            PaletteCommand(glyph: "⚙", label: "Settings…", kbd: "⌘,") { [weak self] in self?.onOpenSettings?() },
            PaletteCommand(glyph: "◱", label: "Sessions…", kbd: "⌘J") { [weak self] in self?.onShowTaskManager?() },
        ]
        for tab in SettingsWindowController.Tab.allCases {
            commands.append(PaletteCommand(glyph: "⚙", label: "Settings: \(tab.rawValue)", kbd: "") { [weak self] in
                self?.onOpenSettingsTab?(tab)
            })
        }
        commands += [
            PaletteCommand(glyph: "↻", label: "Reload Configuration", kbd: "⇧⌘,") { [weak self] in self?.onReloadConfig?() },
            PaletteCommand(glyph: "⇩", label: "Check for Updates…", kbd: "") { [weak self] in self?.onCheckForUpdates?() },
            PaletteCommand(glyph: "⊠", label: "Close Window", kbd: "⌘H") { [weak self] in
                self?.view.window?.performClose(nil)
            },
            PaletteCommand(glyph: "⏻", label: "Quit Zetty", kbd: "⌘Q") { [weak self] in self?.onQuitApp?() },
            PaletteCommand(glyph: "⏻", label: "Shutdown Zetty (end all sessions)…", kbd: "") { [weak self] in
                self?.onShutdownApp?()
            },
        ]
        return commands
    }

    /// Scheme/appearance switching, including one entry per scheme. These are
    /// static, so they belong ahead of the per-project groups — appended after
    /// them they would fall past the palette's render cap on a large workspace.
    private func appearanceCommands() -> [PaletteCommand] {
        var commands: [PaletteCommand] = [
            PaletteCommand(glyph: "◐", label: "Cycle Color Scheme", kbd: "⇧⌘T") { [weak self] in self?.onCycleScheme?() },
            PaletteCommand(glyph: "◑", label: "Cycle Appearance", kbd: "⇧⌘A") { [weak self] in self?.onCycleAppearance?() },
            PaletteCommand(glyph: "◑", label: "Appearance: System", kbd: "") { [weak self] in self?.onSetAppearance?(.system) },
            PaletteCommand(glyph: "●", label: "Appearance: Dark", kbd: "") { [weak self] in self?.onSetAppearance?(.dark) },
            PaletteCommand(glyph: "○", label: "Appearance: Light", kbd: "") { [weak self] in self?.onSetAppearance?(.light) },
        ]
        // Scoped to the current axis, so a pick never flips dark↔light.
        let scoped = ZTheme.current.isDark ? ZColorScheme.darkSchemes : ZColorScheme.lightSchemes
        commands += scoped.map { scheme in
            PaletteCommand(glyph: "◐", label: "Scheme: \(scheme.displayName)", kbd: "") { [weak self] in
                self?.onSelectScheme?(scheme)
            }
        }
        return commands
    }

    /// A project's index RIGHT NOW, by identity. The palette's commands are
    /// built when it opens and run after it closes, and an agent driving the
    /// control CLI can add, remove, hibernate or reorder projects in between —
    /// an index captured at build time would then act on whichever project had
    /// taken that slot, which for clone or merge means the wrong repository.
    private func liveIndex(of project: ProjectRuntime) -> Int? {
        workspace.projects.firstIndex { $0 === project }
    }

    /// Workspace verbs, then per-project ones. Eligibility mirrors the sidebar
    /// context menu exactly (scratch has no settings or hibernation; home and
    /// clones can't be cloned; only clones merge back) — an entry the model
    /// would refuse is omitted rather than shown and ignored.
    private func projectCommands() -> [PaletteCommand] {
        // "Current project" would be the hidden local one behind another
        // Mac's project, and a scratch terminal opens over it.
        let current: [PaletteCommand] = isShowingRemoteProject ? [] : [
            PaletteCommand(glyph: "⧉", label: "New Scratch Terminal", kbd: "⌃⌘N") { [weak self] in self?.newScratchTerminal() },
        ]
        var commands: [PaletteCommand] = [
            PaletteCommand(glyph: "＋", label: "Add Project…", kbd: "⌘O") { [weak self] in self?.addProject(nil) },
        ] + current + [
            PaletteCommand(glyph: "⌦", label: "Close All Scratch Terminals", kbd: "") { [weak self] in self?.closeAllScratchTerminals() },
            // One entry, worded for what it will do (zetty-sidebar-hibernating).
            PaletteCommand(glyph: "☾",
                           label: showsHibernatingInSidebar ? "Hide Hibernating in Sidebar" : "Show Hibernating in Sidebar",
                           kbd: "") { [weak self] in
                guard let self else { return }
                self.onSetHibernatingInSidebar?(!self.showsHibernatingInSidebar)
            },
        ] + (isShowingRemoteProject ? [] : [
            PaletteCommand(glyph: "−", label: "Remove Current Project…", kbd: "") { [weak self] in self?.removeProject(nil) },
        ])

        for project in workspace.projects {
            let name = project.name
            let isClone = project.cloneSource != nil

            // Jump to it (waking first when dormant). Home is the exception:
            // it is the sidebar's guaranteed floor, so the palette offers no
            // lifecycle verb for it at all — neither hibernate nor wake — and
            // its entry only ever selects it.
            if project.isHome {
                commands.append(PaletteCommand(glyph: "◆", label: "Go to Project: \(name)", kbd: "") { [weak self] in
                    guard let self, let index = self.liveIndex(of: project) else { return }
                    self.selectProject(at: index)
                })
            } else {
                commands.append(PaletteCommand(
                    glyph: project.isHibernated ? "☾" : "◆",
                    label: project.isHibernated ? "Wake Project: \(name)" : "Go to Project: \(name)",
                    kbd: ""
                ) { [weak self] in
                    guard let self else { return }
                    // Re-read the flag too: it can flip while the palette is open.
                    if project.isHibernated {
                        self.wakeFromUI(project)
                    } else if let index = self.liveIndex(of: project) {
                        self.selectProject(at: index)
                    }
                })
            }

            commands.append(PaletteCommand(glyph: "✎", label: "Rename Project: \(name)…", kbd: "") { [weak self] in
                self?.onRenameProject?(project)
            })

            guard !project.isScratch else { continue }

            // Only awake projects can hibernate; the dormant ones already
            // offer "Wake Project" above. Home never appears here (see above).
            if !project.isHibernated, !project.isHome {
                commands.append(PaletteCommand(glyph: "☾", label: "Hibernate Project: \(name)", kbd: "") { [weak self] in
                    self?.hibernateProject(project)
                })
            }
            // One decision, not three: a clone merges back and has no settings
            // of its own (it inherits the source's); anything else has settings
            // and — unless it is Home — can be cloned.
            if isClone {
                commands.append(PaletteCommand(glyph: "⤵", label: "Merge to Source: \(name)…", kbd: "") { [weak self] in
                    guard let self, let index = self.liveIndex(of: project) else { return }
                    self.confirmMergeToSource(at: index)
                })
            } else {
                commands.append(PaletteCommand(glyph: "⚙", label: "Project Settings: \(name)…", kbd: "") { [weak self] in
                    self?.onOpenProjectSettings?(project)
                })
                if !project.isHome {
                    commands.append(PaletteCommand(glyph: "⎇", label: "Clone Project: \(name)…", kbd: "") { [weak self] in
                        guard let self, let index = self.liveIndex(of: project) else { return }
                        self.promptCloneProject(at: index)
                    })
                }
            }
        }
        return commands
    }

    /// Space verbs. "Move to Space" targets the ACTIVE project only — one entry
    /// per project × Space would multiply the list by the workspace twice over.
    private func spaceCommands() -> [PaletteCommand] {
        var commands: [PaletteCommand] = [
            PaletteCommand(glyph: "▦", label: "New Space…", kbd: "") { [weak self] in
                self?.promptNewSpace(assigning: nil)
            },
        ]

        // Home, scratch terminals and clones are never Space members (a clone
        // follows its source), so the move entries are omitted for them —
        // the same rule `WorkspaceModel.assign` enforces.
        let active = workspace.activeProject
        if !active.isHome, !active.isScratch, active.cloneSource == nil {
            // By identity, not `workspace.activeIndex` — see `liveIndex(of:)`.
            if active.spaceID != nil {
                commands.append(PaletteCommand(glyph: "▦", label: "Move \(active.name) to Space: None", kbd: "") { [weak self] in
                    guard let self, let index = self.liveIndex(of: active) else { return }
                    self.assignProject(at: index, to: nil)
                })
            }
            for space in workspace.spaces where space.id != active.spaceID {
                commands.append(PaletteCommand(glyph: "▦", label: "Move \(active.name) to Space: \(space.name)", kbd: "") { [weak self] in
                    guard let self, let index = self.liveIndex(of: active) else { return }
                    self.assignProject(at: index, to: space.id)
                })
            }
        }

        for space in workspace.spaces {
            let name = space.name
            commands.append(PaletteCommand(glyph: "☾", label: "Hibernate All in Space: \(name)", kbd: "") { [weak self] in
                _ = self?.hibernateSpaceNamed(name, force: true)   // a deliberate pick
            })
            commands.append(PaletteCommand(glyph: "☀", label: "Wake All in Space: \(name)", kbd: "") { [weak self] in
                _ = self?.wakeSpaceNamed(name)
            })
        }
        return commands
    }

    // MARK: - Control socket (Zetty CLI)

    /// The display name of a pane's account, or nil when it runs on the default
    /// login (or names an account that no longer exists).
    func accountDisplayName(for surface: Surface) -> String? {
        guard let id = effectiveAccountID(for: surface),
              id != AgentAccountSupport.defaultID else { return nil }
        return accountsProvider?().first { $0.id == id }?.name
    }

    /// Snapshot of the whole workspace for `Zetty status` / target resolution.
    func statusSnapshot() -> StatusSnapshot {
        // Space.id is a UUID minted at creation and never user-editable, so
        // `workspace.spaces` can't hold two entries sharing one — safe to build
        // with the trapping initializer. (A clone's own spaceID resolution,
        // which DOES need to tolerate a hand-edited/duplicated rootPath, lives
        // in `WorkspaceModel.effectiveSpaceID(of:)` below.)
        let spaceNames = Dictionary(uniqueKeysWithValues: workspace.spaces.map { ($0.id, $0.name) })
        // While the grid is up, typing goes to the focused TILE, so that is the
        // pane `isFocused` names — and therefore the default CLI target. With no
        // tile focused (the chooser) it falls back to the ordinary rule rather
        // than naming nothing, which would send the default target to whatever
        // pane happened to be listed first.
        let tileFocus = tileMode ? tileFocusedSurfaceID : nil
        let projects = workspace.projects.enumerated().map { pIdx, project -> StatusSnapshot.Project in
            let isActiveProject = pIdx == workspace.activeIndex
            let tabs = project.tabList.trees.enumerated().map { tIdx, tree -> StatusSnapshot.Tab in
                let isActiveTab = isActiveProject && tIdx == project.tabList.activeIndex
                let panes = tree.layout.surfaces.map { surface -> StatusSnapshot.Pane in
                    StatusSnapshot.Pane(
                        id: SessionPersistence.shortID(for: surface.id),
                        title: displayTitle(for: surface),
                        cwd: cachedDirectory(for: surface),
                        tool: foregroundBySurface[surface.id].flatMap { $0.isEmpty ? nil : $0 },
                        agentStatus: displayedStatus(for: surface.id)?.rawValue,
                        isFocused: tileFocus.map { $0 == surface.id }
                            ?? (isActiveTab && surface.id == tree.focusedSurfaceID),
                        live: ServerProjectScope.isLive(surface, in: project,
                                                        terminal: registry.isLive(surface.id)),
                        // Named, not id'd — and only when it isn't the default
                        // login, so the field stays absent for anyone who
                        // doesn't use accounts.
                        account: accountDisplayName(for: surface),
                        // Two stat-sized reads, for hibernated projects only.
                        handoff: handoffState(for: surface.id, in: project),
                        // Only for a pane still waiting to move onto the bundled zmx.
                        zmx: staleZmxVersion(for: surface.id)
                    )
                }
                let title = TabTitle.display(
                    manualTitle: tree.manualTitle,
                    agentName: agentDisplayName(for: tree.focusedSurface),
                    focusedSurfaceTitle: displayTitle(for: tree.focusedSurface),
                    workingDir: tree.focusedSurface?.currentDirectory ?? tree.focusedSurface?.workingDir,
                    index: tIdx
                )
                return StatusSnapshot.Tab(title: title, isActive: isActiveTab, panes: panes,
                                          layout: PaneLayout(tree.layout.root))
            }
            let effectiveSpaceID = workspace.effectiveSpaceID(of: project)
            return StatusSnapshot.Project(name: project.name, isActive: isActiveProject,
                                         hibernated: project.isHibernated,
                                         space: effectiveSpaceID.flatMap { spaceNames[$0] },
                                         cloneOf: project.cloneSource,
                                         id: project.id.uuidString, tabs: tabs,
                                         movedTo: project.moved.flatMap { $0.state == .moved ? $0.machine : nil },
                                         movedAt: project.moved.flatMap {
                                             $0.state == .moved ? ISO8601DateFormatter().string(from: $0.at) : nil
                                         })
        }
        return StatusSnapshot(projects: projects,
                               spaces: workspace.spaces.map { .init(name: $0.name, collapsed: $0.isCollapsed) },
                               tiles: tileStatus())
    }

    /// Injects text/keys into the targeted pane (CLI `send`). Returns an error
    /// message, or nil on success.
    func sendInput(target: PaneSelector, text: String?, enter: Bool, keys: [String]) -> String? {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let location = locate(shortID: pane.id),
                  let surface = surface(withShortID: pane.id) else {
                return "pane \(pane.id) not found"
            }
            // Validate the payload BEFORE anything with side effects, so a typo'd
            // key name can't wake a project on its way to an error.
            var payload = text ?? ""
            for key in keys {
                guard let sequence = KeyNotation.encode(key) else { return "unknown key \"\(key)\"" }
                payload += sequence
            }
            if enter { payload += "\r" }
            guard !payload.isEmpty else { return "nothing to send" }

            switch ensurePaneIsLive(at: location) {
            case .alreadyLive:
                guard registry.sendText(payload, to: surface) else {
                    // `alreadyLive` means a surface existed a moment ago, so
                    // this is not the old "a view nobody showed" case — say
                    // which of the two it was rather than one vague message.
                    return registry.isLive(surface.id)
                        ? "pane \(pane.id)'s terminal did not accept the input"
                        : "pane \(pane.id) lost its terminal while sending"
                }
            case .spawned:
                // The shell was just created and isn't reading its pty yet, so an
                // immediate write is swallowed. Deliver on the same grace period
                // startup commands use — exit 0 here means "queued".
                deliverAfterSpawn(payload, to: surface.id, after: Self.spawnGracePeriod)
            case .unavailable:
                return "pane \(pane.id) could not be made live"
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Opens a new tab (CLI `new-tab`) in the named project (case-insensitive,
    /// nil → active project), makes it visible so its pane spawns, and returns
    /// the new pane's short id — or an error message.
    func openNewTab(inProject name: String?, focus: Bool = false,
                    accountID: String? = nil) -> Result<String, ControlError> {
        let targetIndex: Int
        if let name {
            guard let idx = workspace.projects.firstIndex(where: {
                $0.name.lowercased() == name.lowercased()
            }) else {
                return .failure(.noSuchPane("no project named \"\(name)\""))
            }
            targetIndex = idx
        } else {
            targetIndex = workspace.activeIndex
        }
        let project = workspace.projects[targetIndex]
        let wasHibernated = project.isHibernated
        let tabList = project.tabList
        let newPaneID = tabList.newBackgroundTab()
        let newTabIndex = tabList.trees.count - 1
        // Before any reveal/rebuild below: the surface environment is read once,
        // when the pane spawns.
        tabList.updateSurface(newPaneID) {
            $0.accountID = self.resolvedAccountID(explicit: accountID, project: project)
        }

        if focus, tileMode {
            // The grid is up, so "switch to it" means its tile: the ordinary
            // path below would select a tab behind the grid, and the pane would
            // get a view that is never on screen and so never a terminal.
            // `focusPaneInTiles` wakes a dormant project itself.
            refreshTabBar()
            refreshSidebar()
            focusPaneInTiles(at: (targetIndex, newTabIndex, newPaneID))
        } else if focus {
            tabList.select(index: newTabIndex)
            if wasHibernated || targetIndex != workspace.activeIndex {
                revealProject(at: targetIndex)          // wakes or selects; either rebuilds
            } else {
                refreshTabBar()
                rebuildSurfaceNodeView()
                refreshSidebar()
                if let focused = focusedTerminalView() {
                    view.window?.makeFirstResponder(focused)
                }
            }
        } else {
            // Background: the tab exists and shows in the bar, but the visible
            // tab and keyboard focus are unchanged.
            refreshTabBar()
            refreshSidebar()
            spawnPaneInBackground((targetIndex, newTabIndex, newPaneID))
        }
        onWorkspaceDidChange?()
        return .success(SessionPersistence.shortID(for: newPaneID))
    }

    /// Opens a new **Home** tab running `command` as a one-shot startup command
    /// (used by the ssh:// URL handover). Wakes Home first if it is hibernated,
    /// switches to it if it is not active, and focuses the new tab. The command
    /// is injected via the usual `pendingStartupCommands` path once the pane
    /// spawns, so it works whether or not Home preserves sessions.
    func openSSHSession(command: String) {
        guard let homeIndex = workspace.projects.firstIndex(where: { $0.isHome }) else { return }
        let home = workspace.projects[homeIndex]

        let tabList = home.tabList
        let newPaneID = tabList.newBackgroundTab()
        tabList.select(index: tabList.trees.count - 1)
        pendingStartupCommands[newPaneID] = command

        if home.isHibernated {
            wakeProject(home)                     // selects + rebuilds → new pane spawns
        } else if homeIndex != workspace.activeIndex {
            selectProject(at: homeIndex)          // selects + rebuilds
        } else {
            refreshTabBar()
            rebuildSurfaceNodeView()
            refreshSidebar()
            if let focused = focusedTerminalView() {
                view.window?.makeFirstResponder(focused)
            }
        }
        onWorkspaceDidChange?()
    }

    /// Adds the directory at `path` as a new project (CLI `add-project`),
    /// makes it active so its first pane spawns, and returns that pane's
    /// short id — or an error message.
    func addProject(path: String, name: String?, space: String?, focus: Bool = false) -> Result<String, ControlError> {
        let root = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL.path
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: root, isDirectory: &isDirectory),
              isDirectory.boolValue else {
            return .failure(.protocolError("no such directory: \(root)"))
        }
        if let index = workspace.projectIndex(forRoot: root) {
            let existing = workspace.projects[index]
            return .failure(.protocolError("project \"\(existing.name)\" already uses \(root)"))
        }
        var spaceID: UUID?
        if let space {
            guard let found = workspace.space(named: space) else {
                return .failure(.protocolError("no Space named \"\(space)\""))
            }
            spaceID = found.id
        }
        let trimmed = name?.trimmingCharacters(in: .whitespaces)
        let project = addProjectFromURL(
            URL(fileURLWithPath: root), name: (trimmed?.isEmpty ?? true) ? nil : trimmed, activate: focus)
        if let spaceID, let index = workspace.projects.firstIndex(where: { $0.id == project.id }) {
            // Discard is safe: `space` was already resolved to a real Space above,
            // and `project` was just created as an ordinary project (never Home,
            // scratch, or a clone), so `assign` cannot refuse it here.
            _ = workspace.assign(projectAt: index, to: spaceID)
        }
        guard let surface = project.tabList.activeTree.focusedSurface
                ?? project.tabList.activeTree.layout.surfaces.first else {
            return .failure(.noSuchPane("project added but no pane found"))
        }
        // A background add still brings its panes up: an orchestrator that adds
        // a project expects its shells (and any layout-template startup
        // command) to be running, not parked until someone clicks the row.
        if !focus, let index = workspace.projects.firstIndex(where: { $0.id == project.id }) {
            spawnPanesInBackground(ofProjectAt: index)
        }
        return .success(SessionPersistence.shortID(for: surface.id))
    }

    // MARK: - Clone Project (copy-on-write fork)

    /// Plans a clone of the named project (nil → the active project). Main
    /// thread — reads workspace state and does FS existence checks only; the
    /// copy itself runs in `CloneRunner` off-main.
    func planClone(projectName: String?, cloneName: String?) -> Result<ClonePlan, ControlError> {
        let source: ProjectRuntime
        if let projectName {
            let matches = workspace.projects.filter {
                $0.name.lowercased() == projectName.lowercased()
            }
            guard let match = matches.first else {
                return .failure(.protocolError("no project named \"\(projectName)\""))
            }
            guard matches.count == 1 else {
                return .failure(.protocolError("\(matches.count) projects named \"\(projectName)\""))
            }
            source = match
        } else {
            source = workspace.activeProject
        }
        guard !source.isScratch else {
            return .failure(.protocolError("scratch terminals can't be cloned"))
        }
        guard !source.isHome else {
            return .failure(.protocolError("Home can't be cloned"))
        }
        guard source.cloneSource == nil else {
            return .failure(.protocolError("\"\(source.name)\" is already a clone — clone the original instead"))
        }
        // Legacy pre-Home workspaces can have ORDINARY projects rooted at ~ —
        // the isHome flag alone doesn't catch those, and cloning the home
        // directory copies the whole account (TCC-protected ~/Library, GBs).
        guard CloneSupport.isCloneableSource(path: source.rootPath, home: NSHomeDirectory()) else {
            return .failure(.protocolError(
                "\"\(source.name)\" is rooted at your home directory — cloning it would copy your entire account. Clone a project folder instead."))
        }
        // Bare clone names already taken for this source ("src/fork-1" → "fork-1").
        let taken = Set(workspace.clones(of: source).map {
            String($0.name.dropFirst(source.name.count + 1))
        })
        switch CloneSupport.plan(sourceName: source.name, sourceRootPath: source.rootPath,
                                 cloneName: cloneName, takenCloneNames: taken,
                                 home: NSHomeDirectory()) {
        case .failure(let error):
            return .failure(.protocolError(error.localizedDescription))
        case .success(let plan):
            guard !FileManager.default.fileExists(atPath: plan.targetPath) else {
                return .failure(.protocolError("a directory already exists at \(plan.targetPath)"))
            }
            return .success(plan)
        }
    }

    /// Registers a finished clone copy as a workspace project (main thread) and
    /// returns its first pane's short id. Background by default; `focus`
    /// switches to it and spawns its pane. Layout templates deliberately do
    /// NOT apply — the clone carries the source's real files. `startupCommand`
    /// (the clone sheet's "Open with" agent) injects into the first pane once
    /// it spawns, via the same path the new-pane agent chooser uses.
    func registerClone(plan: ClonePlan, outcome: CloneRunner.Outcome, focus: Bool,
                       startupCommand: String? = nil) -> Result<String, ControlError> {
        let project = workspace.addCloneProject(
            name: plan.projectName, rootPath: plan.targetPath,
            cloneSource: plan.sourceRootPath, makeActive: focus)
        // Resolve the first pane BEFORE the rebuild spawns it, so the agent
        // command is pending by the time the surface appears.
        let firstSurface = project.tabList.activeTree.focusedSurface
            ?? project.tabList.activeTree.layout.surfaces.first
        if let startupCommand, let firstSurface {
            pendingStartupCommands[firstSurface.id] = startupCommand
        }
        // A clone inherits its source's account (resolvedSettings falls back to
        // the source), so this stamps the inherited value rather than @default.
        stampAccounts(in: project)
        refreshTabBar()
        refreshSidebar()
        if focus {
            onActiveProjectChanged?()
            rebuildSurfaceNodeView()   // spawns the pane + autosaves
            if let focused = focusedTerminalView() {
                view.window?.makeFirstResponder(focused)
            }
        } else {
            onWorkspaceDidChange?()     // persist the added clone
            // Same contract as a background add-project: the clone's panes run
            // (including the agent chosen in the sheet) without being clicked.
            if let index = workspace.projects.firstIndex(where: { $0.id == project.id }) {
                spawnPanesInBackground(ofProjectAt: index)
            }
        }
        if let branchError = outcome.branchError {
            presentNotice(
                title: "Clone created, but it's still on the source's branch",
                detail: "git switch -c \(plan.branchName) failed:\n\(branchError)"
                    + "\n\nThe clone is usable. Create the branch yourself to keep its"
                    + " commits separate from the source.")
        } else if !outcome.usedCoW {
            // Spec: the fallback is labeled honestly — the user should know this
            // was a full byte copy (slow, real disk), not an instant CoW clone.
            presentNotice(
                title: "Clone created as a full copy",
                detail: "This volume doesn't support copy-on-write, so every file was"
                    + " copied. The clone works the same — it just took longer and uses"
                    + " real disk space.",
                style: .informational)
        }
        guard let firstSurface else {
            return .failure(.noSuchPane("clone added but no pane found"))
        }
        return .success(SessionPersistence.shortID(for: firstSurface.id))
    }

    /// Sheet asking for a clone name (pre-filled with the next free "fork-N")
    /// plus, when the source project has agents set, an "Open with" picker
    /// (defaulting to the first agent) that launches the pick in the clone's
    /// first pane. Clones in the background and focuses the result.
    /// Interactive entry — agents use `zetty clone` instead.
    func promptCloneProject(at index: Int) {
        guard workspace.projects.indices.contains(index) else { return }
        let source = workspace.projects[index]
        guard !source.isScratch, !source.isHome, source.cloneSource == nil else { return }
        let taken = Set(workspace.clones(of: source).map {
            String($0.name.dropFirst(source.name.count + 1))
        })

        let alert = NSAlert()
        alert.messageText = "Clone \u{201c}\(source.name)\u{201d}"
        alert.informativeText = "Creates an instant copy-on-write copy under ~/.zetty/clones"
            + " on its own git branch. Everything comes along — untracked files, deps, caches."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 240, height: 24))
        field.stringValue = CloneSupport.defaultCloneName(existing: taken)

        // "Open with" picker — only when the source project has agents set
        // (Project Settings → Agents; the clone inherits those settings).
        // Defaults to the first agent: cloning for a parallel agent is the
        // primary flow, so plain Enter clones AND launches it.
        let agents = (agentsProvider?(source) ?? .disabled).agents
        var openPicker: NSPopUpButton?
        if agents.isEmpty {
            alert.accessoryView = field
        } else {
            let picker = NSPopUpButton(frame: .zero, pullsDown: false)
            for resolved in agents {
                picker.addItem(withTitle: "Open with \(resolved.agent.displayName)")
            }
            picker.addItem(withTitle: "Standard session")
            picker.selectItem(at: 0)
            openPicker = picker
            let stack = NSStackView(views: [field, picker])
            stack.orientation = .vertical
            stack.alignment = .leading
            stack.spacing = 8
            stack.translatesAutoresizingMaskIntoConstraints = false
            field.translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                field.widthAnchor.constraint(equalToConstant: 240),
                picker.widthAnchor.constraint(equalToConstant: 240),
            ])
            stack.setFrameSize(stack.fittingSize)
            alert.accessoryView = stack
        }
        alert.window.initialFirstResponder = field
        alert.addButton(withTitle: "Clone")
        alert.addButton(withTitle: "Cancel")

        let sourceID = source.id
        let complete: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            // Re-resolve by identity — indices can shift while the sheet is up.
            guard let current = self.workspace.projects.first(where: { $0.id == sourceID }) else { return }
            let name = field.stringValue.trimmingCharacters(in: .whitespaces)
            switch self.planClone(projectName: current.name, cloneName: name.isEmpty ? nil : name) {
            case .failure(let error):
                self.presentCloneError(error.localizedDescription)
            case .success(let plan):
                // Last picker item is "Standard session" → no command.
                let startupCommand: String? = openPicker.flatMap { picker in
                    let index = picker.indexOfSelectedItem
                    return agents.indices.contains(index) ? agents[index].command : nil
                }
                // Show a "Cloning…" spinner row under the source while the copy
                // runs off-main (it can be slow on a big tree / non-APFS copy).
                let pendingToken = self.beginPendingClone(plan: plan)
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    let result = CloneRunner.clone(plan)
                    DispatchQueue.main.async {
                        guard let self else { return }
                        self.endPendingClone(pendingToken)
                        switch result {
                        case .failure(let failure):
                            self.presentCloneError(failure.message)
                        case .success(let outcome):
                            _ = self.registerClone(plan: plan, outcome: outcome, focus: true,
                                                   startupCommand: startupCommand)
                        }
                    }
                }
            }
        }
        if let window = view.window {
            alert.beginSheetModal(for: window, completionHandler: complete)
        } else {
            complete(alert.runModal())
        }
    }

    private func presentCloneError(_ text: String, title: String = "Clone failed") {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = text
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    // MARK: - Create Project (new folder on disk)

    enum GitInitOutcome: Equatable {
        case notRequested
        case succeeded
        case failed(String)
    }

    /// Creates a new directory at `path` (which must not already exist) and,
    /// when `gitInit` is set, runs `git init` in it. Directory creation is a
    /// hard failure; a failed `git init` is soft (the folder still exists).
    func createProjectDirectory(atPath path: String, gitInit: Bool) -> Result<GitInitOutcome, ControlError> {
        let target = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL.path
        if FileManager.default.fileExists(atPath: target) {
            return .failure(.protocolError("a file or folder already exists at \(target)"))
        }
        do {
            try FileManager.default.createDirectory(
                atPath: target, withIntermediateDirectories: false)
        } catch {
            return .failure(.protocolError("could not create \(target): \(error.localizedDescription)"))
        }
        guard gitInit else { return .success(.notRequested) }
        if let message = runGitInit(atPath: target) {
            return .success(.failed(message))
        }
        return .success(.succeeded)
    }

    /// Runs `git init` in `path`; returns an error message on failure, nil on success.
    private func runGitInit(atPath path: String) -> String? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = ["git", "init"]
        process.currentDirectoryURL = URL(fileURLWithPath: path)
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        do {
            try process.run()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                let text = String(data: data, encoding: .utf8)?
                    .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                return text.isEmpty ? "git init exited \(process.terminationStatus)" : text
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Creates a new project folder then adds it (CLI `new-project`). Returns
    /// the first pane's short id. A failed `git init` is non-fatal: the project
    /// is still created and its pane id returned.
    func newProject(path: String, name: String?, gitInit: Bool, focus: Bool = false) -> Result<String, ControlError> {
        switch createProjectDirectory(atPath: path, gitInit: gitInit) {
        case .failure(let error):
            return .failure(error)
        case .success:
            return addProject(path: path, name: name, space: nil, focus: focus)
        }
    }

    /// Outcome of planning a CLI `remove-project` (see `planRemoveProject`):
    /// either resolved immediately on main (an ordinary project is removed
    /// right there, or the request is invalid), or a clone that needs
    /// off-main git work before it can be removed — see
    /// `AppDelegate.startControlSocket`'s `.removeProject` case, which does
    /// that work on the socket queue so a slow `git fetch` can't beachball
    /// the app.
    enum RemoveProjectPlan {
        case failed(String)
        case completed
        case clonePending(cloneID: UUID, cloneRoot: String, sourceRoot: String)
    }

    /// Phase 1 of CLI `remove-project` (case-insensitive), main thread only:
    /// resolves + validates the target against workspace state. An ordinary
    /// project is removed here and now — closing all of its tabs/panes and
    /// ending their zmx sessions, no confirmation dialog (the CLI call IS the
    /// confirmation). A clone target defers its git work to phase 2/3 instead
    /// of running it here, off-main.
    func planRemoveProject(name: String, fetch: Bool, discard: Bool, force: Bool) -> RemoveProjectPlan {
        let matches = workspace.projects.enumerated().filter {
            $0.element.name.lowercased() == name.lowercased()
        }
        guard let match = matches.first else {
            return .failed("no project named \"\(name)\"")
        }
        guard matches.count == 1 else {
            return .failed("\(matches.count) projects named \"\(name)\" — remove it via the sidebar")
        }
        guard !match.element.isHome else {
            return .failed("Home can't be removed")
        }
        let surfaces = match.element.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        if let refusal = cliRefusal(closing: surfaces, force: force) { return .failed(refusal) }

        guard let sourceRoot = match.element.cloneSource else {
            // Ordinary project — the clone flags don't apply.
            guard !fetch, !discard else {
                return .failed("\"\(name)\" is not a clone — --fetch/--discard don't apply")
            }
            performRemoveProject(at: match.offset)
            return .completed
        }
        return .clonePending(cloneID: match.element.id, cloneRoot: match.element.rootPath,
                              sourceRoot: sourceRoot)
    }

    /// Phase 3 of CLI `remove-project` for a clone, main thread only: called
    /// after phase 2's off-main state/flag policy check has passed (and any
    /// requested fetch-back has succeeded). Re-resolves the clone BY ID —
    /// it may have moved or been removed entirely while phase 2 ran — then
    /// removes it and deletes its directory. Returns an error message, or
    /// nil on success.
    func completeRemoveClone(cloneID: UUID, cloneRoot: String) -> String? {
        guard let index = workspace.projects.firstIndex(where: { $0.id == cloneID }) else {
            return "the clone was already removed"
        }
        performRemoveProject(at: index)
        if let error = CloneRunner.deleteCloneDirectory(at: cloneRoot) {
            return "clone removed from zetty, but its directory couldn't be deleted: \(error)"
        }
        return nil
    }

    enum UpdateClonePlan {
        case ready(cloneRoot: String, sourceRoot: String)
        case failed(String)
    }

    /// Main-thread planning for `update-clone`: resolve the named clone and
    /// confirm it is a clone whose source directory still exists.
    func planUpdateClone(name: String) -> UpdateClonePlan {
        let needle = name.lowercased()
        let matches = workspace.projects.filter { $0.name.lowercased() == needle }
        guard let clone = matches.first else {
            return .failed("no project named \"\(name)\"")
        }
        guard matches.count == 1 else {
            return .failed("\(matches.count) projects named \"\(name)\" — update it via the sidebar")
        }
        guard let sourceRoot = clone.cloneSource else {
            return .failed("\"\(clone.name)\" is not a clone")
        }
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: sourceRoot, isDirectory: &isDir), isDir.boolValue else {
            return .failed("the source directory is gone (\(sourceRoot))")
        }
        return .ready(cloneRoot: clone.rootPath, sourceRoot: sourceRoot)
    }

    /// Closes the targeted pane (CLI `close`): the pane collapses into its
    /// split; a tab's last pane — or `wholeTab` — closes the tab. Nothing
    /// selected moves: only the tab on screen closes through the GUI path;
    /// one anywhere else closes in the model (control-cli.md). Returns an
    /// error message, or nil on success.
    func closePane(target: PaneSelector, wholeTab: Bool, force: Bool) -> String? {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let location = locate(shortID: pane.id) else { return "pane \(pane.id) not found" }
            // Refuse before anything moves: what closes is the pane, or its
            // whole tab when asked for or when it is the tab's last pane.
            let tab = workspace.projects[location.projectIndex].tabList.trees[location.tabIndex]
            let tabSurfaces = tab.layout.surfaces.map(\.id)
            let closing = wholeTab || tabSurfaces.count == 1 ? tabSurfaces : [location.surfaceID]
            if let refusal = cliRefusal(closing: closing, force: force) { return refusal }
            let tabList = workspace.projects[location.projectIndex].tabList
            let closesTab = wholeTab || tabSurfaces.count == 1
            if closesTab, tabList.trees.count < 2 { return "cannot close the project's only tab" }
            // Only the tab on screen closes through the GUI's own path. One
            // anywhere else closes in the model, and nothing selected moves:
            // not the project, not the tab, not keyboard focus. Selecting the
            // target first (as this once did) jumped the window to it, which
            // another Mac editing this one from its window must never do.
            let onScreen = location.projectIndex == workspace.activeIndex
                && tabList.activeIndex == location.tabIndex
            if onScreen, closesTab {
                closeTab(atIndex: location.tabIndex, confirmIfBusy: false)
            } else if onScreen {
                closePane(surfaceID: location.surfaceID, confirmIfBusy: false)
                // Same reasoning as closeTab: prune misses never-spawned panes.
                onSurfacesClosed?([location.surfaceID])
            } else if closesTab {
                tabList.closeTab(at: location.tabIndex)
                onSurfacesClosed?(tabSurfaces)
                // Nothing on screen changed, so no rebuild runs: free what the
                // layout no longer keeps through the teardown-safe prune.
                pruneRegistry()
            } else {
                var tree = tabList.trees[location.tabIndex]
                let keep = tree.focusedSurfaceID
                tree.focus(location.surfaceID)
                tree.closeFocused()
                if let keep, keep != location.surfaceID { tree.focus(keep) }
                tabList.replaceTree(at: location.tabIndex, with: tree)
                onSurfacesClosed?([location.surfaceID])
                pruneRegistry()
            }
            refreshTabBar()
            refreshSidebar()
            // A tile showing the closed pane now shows its tab's next one, or
            // reads as missing when the whole tab went.
            refreshTilesAfterWorkspaceEdit()
            onWorkspaceDidChange?()
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Splits the targeted pane (CLI `split`) and returns the new pane's id.
    func splitPane(target: PaneSelector, vertical: Bool, focus: Bool = false,
                   accountID: String? = nil) -> Result<String, ControlError> {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let location = locate(shortID: pane.id) else {
                return .failure(.noSuchPane("pane \(pane.id) not found"))
            }
            let tabList = workspace.projects[location.projectIndex].tabList
            // Where the pane is now, not where it was spawned.
            let workingDir = currentDirectory(for: tabList.trees[location.tabIndex].layout.surfaces
                .first(where: { $0.id == location.surfaceID }))
            // Stamped from the target project's default, not the active one —
            // a background split must not inherit whatever project is on screen.
            let newSurface = Surface(
                workingDir: workingDir,
                accountID: resolvedAccountID(
                    explicit: accountID,
                    project: workspace.projects[location.projectIndex]))
            guard let newID = tabList.splitPane(
                inTreeAt: location.tabIndex, paneID: location.surfaceID,
                direction: vertical ? .vertical : .horizontal, newSurface: newSurface
            ) else {
                return .failure(.noSuchPane("split failed"))
            }

            if tileMode {
                // No pane tree is on screen, so the split lands in the model
                // and the grid re-resolves. The tile keeps showing whichever
                // pane its tab focuses — the original, unless `--focus` moved it.
                if focus {
                    focusPaneInTiles(at: (location.projectIndex, location.tabIndex, newID))
                } else {
                    refreshTilesAfterWorkspaceEdit()
                }
                refreshSidebar()
            } else if focus {
                focusPane(at: (location.projectIndex, location.tabIndex, newID))
            } else if location.projectIndex == workspace.activeIndex,
                      tabList.activeIndex == location.tabIndex {
                // Visible tree: show the new split, keep the caret on the user's
                // pane (splitPane restored focus to the original in-model).
                rebuildSurfaceNodeView()
                refreshSidebar()
                if let focused = focusedTerminalView() {
                    view.window?.makeFirstResponder(focused)
                }
            } else {
                refreshSidebar()
            }
            // A split in a dormant project exists only in the model, so spawn the
            // new pane before returning its id. A no-op when the `focus` branch
            // above already woke the project.
            spawnPaneInBackground((location.projectIndex, location.tabIndex, newID))
            onWorkspaceDidChange?()
            return .success(SessionPersistence.shortID(for: newID))
        } catch {
            return .failure(.noSuchPane(error.localizedDescription))
        }
    }

    /// Break the targeted pane into a new adjacent tab (CLI `break`), returning
    /// the moved pane's short id. Fails when the pane's tab has a single pane.
    func breakPaneToTab(target: PaneSelector, focus: Bool = false) -> Result<String, ControlError> {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let location = locate(shortID: pane.id) else {
                return .failure(.noSuchPane("pane \(pane.id) not found"))
            }
            let tabList = workspace.projects[location.projectIndex].tabList
            guard let movedID = tabList.breakPaneToNewTab(
                inTreeAt: location.tabIndex, paneID: location.surfaceID
            ) else {
                return .failure(.noSuchPane("pane \(pane.id) is the only pane in its tab"))
            }
            let newTabIndex = location.tabIndex + 1

            if tileMode {
                // Switching tabs behind the grid would change the active project,
                // which tile mode never does. `--focus` shows the new tab in the
                // grid instead.
                refreshSidebar()
                if focus {
                    focusPaneInTiles(at: (location.projectIndex, newTabIndex, movedID))
                } else {
                    refreshTilesAfterWorkspaceEdit()
                    spawnPaneInBackground((location.projectIndex, newTabIndex, movedID))
                }
            } else if focus {
                tabList.select(index: newTabIndex)
                revealProject(at: location.projectIndex)
                refreshTabBar()
                rebuildSurfaceNodeView()
                refreshSidebar()
                if let focused = focusedTerminalView() {
                    view.window?.makeFirstResponder(focused)
                }
            } else {
                refreshTabBar()
                refreshSidebar()
                if location.projectIndex == workspace.activeIndex {
                    // The pane left the visible tab — re-render and keep focus on
                    // whatever pane the visible tab now focuses.
                    rebuildSurfaceNodeView()
                    if let focused = focusedTerminalView() {
                        view.window?.makeFirstResponder(focused)
                    }
                }
                // Dormant project: spawn the moved pane so its id is usable.
                spawnPaneInBackground((location.projectIndex, newTabIndex, movedID))
            }
            onWorkspaceDidChange?()
            return .success(SessionPersistence.shortID(for: movedID))
        } catch {
            return .failure(.noSuchPane(error.localizedDescription))
        }
    }

    /// Focuses the targeted pane (CLI `focus`), selecting its project and tab.
    /// Returns an error message, or nil on success.
    func focusPane(target: PaneSelector) -> String? {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let location = locate(shortID: pane.id) else { return "pane \(pane.id) not found" }
            if tileMode {
                focusPaneInTiles(at: location)
            } else {
                focusPane(at: location)
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Everything the control socket's queue needs to run a blocking
    /// `zmx history` for CLI `capture` without touching main-thread state.
    struct CaptureSource {
        let session: String
        let zmxPath: String
        let paneID: String
        /// For a server pane: reads its screen from the server instead of
        /// `zmx history` (blocking; call off main).
        var read: (@Sendable () -> String?)? = nil
    }

    /// Resolves the target pane to its preserved zmx session (CLI `capture`).
    /// Main-thread only (reads UI/workspace state); the caller runs the
    /// blocking `zmx history` subprocess OFF main with the returned source,
    /// so a slow/hung zmx can't freeze the UI.
    func captureSource(target: PaneSelector) -> Result<CaptureSource, ControlError> {
        do {
            let pane = try target.resolve(in: statusSnapshot().panes)
            guard let surface = surface(withShortID: pane.id) else {
                return .failure(.noSuchPane("pane \(pane.id) not found"))
            }
            // The only verb that refuses a dormant pane instead of waking it:
            // hibernating killed the zmx session this reads from, so waking would
            // spawn a fresh shell with empty history — a side effect in exchange
            // for nothing. Say that, rather than let zmx fail obscurely.
            if let project = workspace.project(containing: surface.id), project.isHibernated {
                return .failure(.noSuchPane(
                    "project \"\(project.name)\" is hibernated — its sessions were freed, "
                    + "so there is no captured output; `zetty wake \"\(project.name)\"` starts fresh shells"))
            }
            if let host = serverPanes,
               ServerProjectScope.readsFromServer(surface, built: host.contains(surface.id)) {
                let socket = host.socket, name = ServerPanes.sessionName(for: surface.id)
                return .success(CaptureSource(
                    session: name, zmxPath: "", paneID: pane.id,
                    read: { try? ServerPane.capture(socket: socket, name: name, vt: false) }))
            }
            guard let zmx = ZmxRunner.locate() else {
                return .failure(.noSuchPane("Zetty's zmx is missing; reinstall Zetty"))
            }
            return .success(CaptureSource(
                session: SessionPersistence.sessionName(for: surface.id),
                zmxPath: zmx,
                paneID: pane.id
            ))
        } catch {
            return .failure(.noSuchPane(error.localizedDescription))
        }
    }

    /// Whether a pane could be made live, and at what cost to the caller.
    enum PaneLiveness {
        /// The pane already had a terminal behind it; nothing was disturbed.
        case alreadyLive
        /// A terminal was created — a brand-new shell that isn't reading its pty
        /// yet, so input must wait out `spawnGracePeriod`.
        case spawned
        /// No terminal could be created (the pane or its tab went away).
        case unavailable
    }

    /// Brings the project at `index` on screen, waking it first when dormant.
    /// The single expression of "showing a project means showing a *live* one" —
    /// `selectProject` alone renders a hibernated project's placeholder, which is
    /// what used to make `focus` on a dormant pane a no-op.
    private func revealProject(at index: Int, movesView: Bool = true) {
        guard workspace.projects.indices.contains(index) else { return }
        let project = workspace.projects[index]
        if project.isHibernated {
            // Selects + rebuilds — unless the wake has to wait out a teardown,
            // when `movesView` decides whether it may switch to it later.
            wakeProject(project, movesView: movesView)
        } else if index != workspace.activeIndex {
            selectProject(at: index)
        }
    }

    /// Spawns `location`'s pane without moving the user's view, so a pane a CLI
    /// verb just created is genuinely running by the time the verb returns.
    ///
    /// Every id a background verb hands back therefore names a live pane. That
    /// matters for orchestration, where one session creates and drives panes
    /// across many projects: its startup command runs, its agent starts, and
    /// `capture` has something to read — none of which happens for a pane that
    /// is still waiting to be clicked. `send` alone was not enough, because it
    /// only materialises a pane when something is being typed into it.
    ///
    /// Hibernated projects are woken by `ensurePaneIsLive` (the verb targeted
    /// them explicitly), and an already-live pane costs nothing here.
    private func spawnPaneInBackground(_ location: (projectIndex: Int, tabIndex: Int, surfaceID: UUID)) {
        guard workspace.projects.indices.contains(location.projectIndex) else { return }
        ensurePaneIsLive(at: location)
    }

    /// Spawns every tab of the project at `index`, one pane per tab — a rebuild
    /// spawns all panes of the tab it makes visible, so a layout template's
    /// splits come up together.
    private func spawnPanesInBackground(ofProjectAt index: Int) {
        guard workspace.projects.indices.contains(index) else { return }
        let project = workspace.projects[index]
        for (tabIndex, tree) in project.tabList.trees.enumerated() {
            guard let first = tree.layout.surfaces.first, !registry.isLive(first.id) else { continue }
            spawnPaneInBackground((index, tabIndex, first.id))
        }
    }

    /// Makes the pane at `location` live so it can accept input, without
    /// permanently disturbing what the user is looking at.
    ///
    /// A pane has no terminal behind it in two cases: its project is hibernated
    /// (panes deliberately freed), or its tab has never been viewed (shells
    /// spawn lazily on first view). Both need the same remedy, because a surface
    /// is only ever created while its project *and* tab are the visible ones —
    /// so this wakes the project when needed, transiently reveals the pane, then
    /// restores the caller's previous selection.
    ///
    /// Switching away does not undo the spawn: once created, a pair survives in
    /// the registry because `allSurfaceIDs` covers every awake project, so
    /// `prune` spares it. That is what lets a CLI verb hand back a pane that is
    /// genuinely live without yanking the user's view — the same
    /// select-then-restore shape `closePane` uses.
    ///
    /// **Not while the tile grid is up.** The rebuild then draws the grid, so
    /// selecting the pane's tab shows nothing and creates no surface — and the
    /// restore's `focusedTerminalView()` would take the keyboard from the
    /// focused tile. There the pane is woken in place and its view handed to
    /// `spawnOffscreen` instead. Normal mode keeps select-then-restore, and
    /// falls back to `spawnOffscreen` if that still left the pane dead.
    @discardableResult
    private func ensurePaneIsLive(at location: (projectIndex: Int, tabIndex: Int, surfaceID: UUID)) -> PaneLiveness {
        if registry.isLive(location.surfaceID) { return .alreadyLive }
        guard workspace.projects.indices.contains(location.projectIndex) else { return .unavailable }
        let project = workspace.projects[location.projectIndex]
        guard project.tabList.trees.indices.contains(location.tabIndex) else { return .unavailable }

        if tileMode {
            // Wakes IN PLACE in tile mode; a wake that has to wait out a
            // teardown leaves it dormant, and the pane is not available yet.
            if project.isHibernated { wakeProject(project, movesView: false, keeps: false) }
            guard !project.isHibernated else { return .unavailable }
            return spawnOffscreen(location.surfaceID) ? .spawned : .unavailable
        }

        let previousProjectID = workspace.activeProject.id
        let previousTabIndex = project.tabList.activeIndex

        // A queued wake (the project is mid-teardown) must not switch to it
        // later: this path promises never to move the user's view.
        revealProject(at: location.projectIndex, movesView: false)
        if project.tabList.activeIndex != location.tabIndex {
            project.tabList.select(index: location.tabIndex)
            refreshTabBar()
            rebuildSurfaceNodeView()                    // creates the pane's terminal view
        }
        var liveness: PaneLiveness = registry.isLive(location.surfaceID) ? .spawned : .unavailable

        // Put back what the user was looking at. The surface just created stays
        // live across the switch (see above).
        if project.tabList.activeIndex != previousTabIndex,
           project.tabList.trees.indices.contains(previousTabIndex) {
            project.tabList.select(index: previousTabIndex)
        }
        if let back = workspace.projects.firstIndex(where: { $0.id == previousProjectID }),
           back != workspace.activeIndex {
            selectProject(at: back)                     // rebuilds + restores first responder
        } else {
            refreshTabBar()
            rebuildSurfaceNodeView()
            if let focused = focusedTerminalView() { view.window?.makeFirstResponder(focused) }
        }
        refreshSidebar()
        if liveness == .unavailable, !project.isHibernated, spawnOffscreen(location.surfaceID) {
            liveness = .spawned
        }
        return liveness
    }

    /// A hidden view in the window that a pane's terminal view visits just long
    /// enough for libghostty to create its surface. Created lazily, kept for
    /// the window's life, and never holds a view between calls.
    private var spawnHost: NSView?

    /// Gives the pane a surface without showing it, and reports whether it is
    /// now live.
    ///
    /// libghostty creates a surface when the view lands in a window with a
    /// non-zero size (`viewDidMoveToWindow` → `rebuildIfReady`), synchronously,
    /// and the surface then outlives the view leaving the window — the same
    /// thing that keeps a background tab's shell running. So the view is put
    /// in a hidden host and taken straight back out: the user sees nothing,
    /// the pane is live, and wherever it is shown later simply re-parents it.
    /// A view already in the window is left where it is.
    private func spawnOffscreen(_ surfaceID: UUID) -> Bool {
        guard let surface = workspace.surface(with: surfaceID),
              let container = contentContainer, container.window != nil else { return false }
        let terminal = registry.terminalView(for: surface)
        guard registry.hasTerminalView(surfaceID) else { return false }
        guard terminal.window == nil else { return registry.isLive(surfaceID) }

        let host: NSView
        if let existing = spawnHost, existing.superview === container {
            host = existing
        } else {
            host = NSView(frame: .zero)
            host.isHidden = true
            container.addSubview(host, positioned: .below, relativeTo: nil)
            spawnHost = host
        }
        // libghostty builds no surface for a view without a size: a new one
        // has none (`SurfaceRegistry.newTerminalFrame`), and one laid out at
        // zero and then dropped keeps that frame.
        if terminal.frame.width <= 0 || terminal.frame.height <= 0 {
            terminal.setFrameSize(container.bounds.size)
        }
        host.addSubview(terminal)
        terminal.removeFromSuperview()
        let live = registry.isLive(surfaceID)
        ZettyLog.lifecycle.log("spawn offscreen: \(SessionPersistence.shortID(for: surfaceID)) live=\(live)")
        return live
    }

    /// Gets a pane ready for another Mac to open (`RemoteTerminalHost`): it must
    /// exist, be awake, keep a zmx session or run on Zetty's own server, and
    /// be live. Never moves this Mac's
    /// view: a dead pane is spawned offscreen, never by selecting its tab.
    /// `pane` is an exact 8-hex short id. Main only.
    func prepareRemoteAttach(pane: String, machine: String) -> RemoteAttachPreparation {
        guard let location = locate(shortID: pane) else {
            return .refused("that pane is gone on \(machine)")
        }
        let project = workspace.projects[location.projectIndex]
        if project.isHibernated {
            return .refused("\(project.name) is hibernated on \(machine)")
        }
        // A server pane is opened through the server's own attach.
        if let host = serverPanes, host.contains(location.surfaceID) {
            if !registry.isLive(location.surfaceID), !spawnOffscreen(location.surfaceID) {
                return .refused("couldn't start that pane on \(machine)")
            }
            return .readyOnServer(session: ServerPanes.sessionName(for: location.surfaceID))
        }
        guard sessionCommandProvider?(location.surfaceID) != nil else {
            return .refused("\(project.name) on \(machine) doesn't keep sessions, so it can't be opened from "
                            + "another Mac. Turn on Keep sessions for it on \(machine).")
        }
        if !registry.isLive(location.surfaceID), !spawnOffscreen(location.surfaceID) {
            return .refused("couldn't start that pane on \(machine)")
        }
        return .ready(surfaceID: location.surfaceID)
    }

    /// Makes the pane at `location` the focused pane of the visible tab. Wakes a
    /// hibernated project first — unlike the background verbs, `focus` exists to
    /// switch the view, so it wakes and *stays* rather than restoring.
    private func focusPane(at location: (projectIndex: Int, tabIndex: Int, surfaceID: UUID)) {
        let project = workspace.projects[location.projectIndex]
        if project.isHibernated {
            // Continue from the wake, which may wait out the project's
            // teardown — acting now would focus a tab of whichever project is
            // active. Re-located because waking re-sorts projects.
            wakeProject(project) { [weak self] in
                guard let self, !project.isHibernated,
                      let fresh = self.location(ofSurface: location.surfaceID) else { return }
                self.focusPane(at: fresh)
            }
            return
        }
        revealProject(at: location.projectIndex)
        let tabList = workspace.activeTabList
        if tabList.activeIndex != location.tabIndex {
            tabList.select(index: location.tabIndex)
        }
        paneTree.focus(location.surfaceID)
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focusedView = focusedTerminalView() {
            view.window?.makeFirstResponder(focusedView)
        }
    }

    private func locate(shortID: String) -> (projectIndex: Int, tabIndex: Int, surfaceID: UUID)? {
        for pIdx in workspace.projects.indices {
            let trees = workspace.projects[pIdx].tabList.trees
            for tIdx in trees.indices {
                if let surface = trees[tIdx].layout.surfaces.first(where: {
                    SessionPersistence.shortID(for: $0.id) == shortID
                }) {
                    return (pIdx, tIdx, surface.id)
                }
            }
        }
        return nil
    }

    func surface(withShortID shortID: String) -> Surface? {
        for project in workspace.projects {
            for tree in project.tabList.trees {
                if let surface = tree.layout.surfaces.first(where: {
                    SessionPersistence.shortID(for: $0.id) == shortID
                }) {
                    return surface
                }
            }
        }
        return nil
    }

    // MARK: - Open in editor (per pane)

    /// One pane's working directory. Every Open button is per pane, and the
    /// distinction is the whole point: a button must open ITS pane, not
    /// whichever pane happens to hold focus.
    private func directoryURL(for surfaceID: UUID?) -> URL {
        // The pane's current folder, as the status bar reads it
        // (`currentDirectory(for:)`).
        URL(fileURLWithPath: currentDirectory(for: surfaceID.flatMap { workspace.surface(with: $0) }),
            isDirectory: true)
    }

    /// The "Open" picker for one pane: installed editors + Reveal in Finder.
    /// Nothing happens until an item is selected. Drops DOWN from the button,
    /// which sits in the pane's gutter or the tile's header.
    func showEditorMenu(from anchor: NSView, forSurface surfaceID: UUID) {
        editorMenu(for: directoryURL(for: surfaceID))
            .popUp(positioning: nil, at: NSPoint(x: 0, y: anchor.bounds.height + 4), in: anchor)
    }

    /// What an editor item carries: the app to open with (nil = Finder) and
    /// the directory to open. The DIRECTORY has to travel with the item —
    /// re-reading focus when the item fires is what made every tile's button
    /// open the focused tile's pane instead of its own.
    private struct EditorTarget {
        let app: URL?
        let directory: URL
    }

    private func editorMenu(for directory: URL) -> NSMenu {
        // This is built on EVERY click, so it logs what it cost. The editor
        // roster and its icons are LaunchServices/IconServices round trips
        // (measured at ~148 ms cold, 138 ms of it icons) and `EditorCatalog`
        // caches both — a line reading in the tens of milliseconds twice in a
        // row means that cache stopped working, which is otherwise invisible.
        let startedAt = DispatchTime.now().uptimeNanoseconds
        defer {
            let ms = Double(DispatchTime.now().uptimeNanoseconds - startedAt) / 1_000_000
            ZettyLog.chrome.log(String(format: "editorMenu: build=%.1fms", ms))
        }
        let menu = NSMenu()
        for app in EditorCatalog.installed() {
            let item = NSMenuItem(title: EditorCatalog.displayName(of: app),
                                  action: #selector(editorMenuPicked(_:)), keyEquivalent: "")
            item.target = self
            item.image = EditorCatalog.icon(for: app, size: 16)
            item.representedObject = EditorTarget(app: app, directory: directory)
            menu.addItem(item)
        }
        menu.addItem(.separator())
        let finder = NSMenuItem(title: "Finder",
                                action: #selector(editorMenuPicked(_:)), keyEquivalent: "")
        finder.target = self
        finder.representedObject = EditorTarget(app: nil, directory: directory)
        if let finderApp = EditorCatalog.finderApp() {
            finder.image = EditorCatalog.icon(for: finderApp, size: 16)
        }
        menu.addItem(finder)
        return menu
    }

    /// CLI `edit`: opens the pane's PROJECT root (a scratch pane's working
    /// directory, since a scratch's root is just home) in the configured
    /// `editor`, Finder without one. No menu: the caller asked for the
    /// default, and a menu is no answer to a socket request.
    func openProjectInEditor(target: PaneSelector) -> Result<String, ControlError> {
        let pane: StatusSnapshot.Pane
        do { pane = try target.resolve(in: statusSnapshot().panes) } catch let error as ControlError {
            return .failure(error)
        } catch {
            return .failure(.protocolError(error.localizedDescription))
        }
        guard let surface = surface(withShortID: pane.id) else {
            return .failure(.noSuchPane("pane \(pane.id) not found"))
        }
        let directory: URL
        if let project = workspace.project(containing: surface.id), !project.isScratch {
            directory = URL(fileURLWithPath: project.rootPath, isDirectory: true)
        } else {
            directory = directoryURL(for: surface.id)
        }

        let configured = editorProvider?()?.trimmingCharacters(in: .whitespaces) ?? ""
        guard !configured.isEmpty, let editor = EditorCatalog.resolve(configured) else {
            NSWorkspace.shared.activateFileViewerSelecting([directory])
            return .success("Revealed \(directory.path) in Finder (no editor is set in the config).")
        }
        NSWorkspace.shared.open([directory], withApplicationAt: editor,
                                configuration: NSWorkspace.OpenConfiguration())
        return .success("Opened \(directory.path) in \(EditorCatalog.displayName(of: editor)).")
    }

    @objc private func editorMenuPicked(_ sender: NSMenuItem) {
        guard let target = sender.representedObject as? EditorTarget else { return }
        guard let app = target.app else {
            return NSWorkspace.shared.activateFileViewerSelecting([target.directory])
        }
        NSWorkspace.shared.open([target.directory], withApplicationAt: app,
                                configuration: NSWorkspace.OpenConfiguration())
    }

    /// Surfaces already given their post-reattach repaint nudge.
    private var nudgedSurfaces: Set<UUID> = []

    private var reattachNudgeScheduled = false

    /// Repaint nudge for preserved panes. A zmx reattach replays the screen,
    /// but a running TUI paints only deltas on top of what it believes is on
    /// screen — the pane stays half-drawn until a size change forces a full
    /// redraw (user-confirmed: resizing the WINDOW fixes it). Resizing the pane
    /// view directly doesn't work: it's Auto-Layout-pinned, so the constraint
    /// system reverts the frame before libghostty registers a real resize. So
    /// we nudge the window by 1pt and restore it, exactly like the manual fix —
    /// which repaints every reattached pane at once. Debounced so simultaneous
    /// reattaches trigger a single nudge.
    private func nudgeAfterReattach(_ surfaceID: UUID) {
        guard sessionCommandProvider != nil, !nudgedSurfaces.contains(surfaceID) else { return }
        nudgedSurfaces.insert(surfaceID)
        guard !reattachNudgeScheduled else { return }
        reattachNudgeScheduled = true
        // Fire after reattach/scrollback replay has settled, else the repaint
        // races the still-arriving output.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
            guard let self else { return }
            self.reattachNudgeScheduled = false
            guard let window = self.view.window else { return }
            let frame = window.frame
            var shrunk = frame
            shrunk.size.height -= 1
            window.setFrame(shrunk, display: true)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
                window.setFrame(frame, display: true)
            }
        }
    }

    /// The model surface with `id`, wherever it lives in the workspace.
    private func surface(with id: UUID) -> Surface? {
        for project in workspace.projects {
            for tree in project.tabList.trees {
                if let surface = tree.layout.surfaces.first(where: { $0.id == id }) {
                    return surface
                }
            }
        }
        return nil
    }

    /// Panes whose last emitted title outlived the tool that emitted it (the
    /// probe saw them go idle). Their titles are suppressed — the tab shows
    /// the directory instead — until the terminal emits a fresh title.
    private var staleTitleSurfaces: Set<UUID> = []
    /// The live title each stale pane still holds (Ghostty never resets a
    /// title): ignored until the terminal emits a different one.
    private var suppressedLiveTitles: [UUID: String] = [:]

    private func markTitleStale(_ surfaceID: UUID) {
        staleTitleSurfaces.insert(surfaceID)
        if let surface = surface(with: surfaceID), let live = registry.title(for: surface) {
            suppressedLiveTitles[surfaceID] = live
        }
        // Clear the persisted copy too, or a relaunch would reseed the stale
        // name (the probe would re-mark it, but only after the first poll).
        for project in workspace.projects
        where project.tabList.updateSurface(surfaceID, { $0.lastTitle = nil }) {
            break
        }
    }

    /// The pane's display title: live terminal title, falling back to the
    /// persisted one — unless the title is known-stale (tool exited).
    /// In an agent pane, a leading status glyph (spinner frame, ✳) is
    /// dropped: the dot shows the status, and a frame persisted in `lastTitle`
    /// would freeze mid-spin after a relaunch.
    func displayTitle(for surface: Surface?) -> String? {
        guard let surface else { return nil }
        let title = staleTitleSurfaces.contains(surface.id)
            ? liveTitle(for: surface)   // only a FRESH live title counts
            : liveTitle(for: surface) ?? surface.lastTitle
        return title.map { agentTitle($0, for: surface) }
    }

    /// The terminal's title, unless it is the stale one `markTitleStale` saw.
    private func liveTitle(for surface: Surface) -> String? {
        guard let live = registry.title(for: surface), live != suppressedLiveTitles[surface.id] else { return nil }
        return live
    }

    private func agentTitle(_ title: String, for surface: Surface) -> String {
        agentIdentity(for: surface) != nil ? TabTitle.strippingStatusGlyph(title) : title
    }

    /// Writes the live terminal title through to the persisted model, so tab
    /// names survive relaunch (a zmx reattach doesn't re-emit the title escape
    /// sequence). No save is scheduled — the debounced structural autosaves and
    /// the quit-time save carry it to disk.
    private func persistTitle(for surfaceID: UUID) {
        for project in workspace.projects {
            let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces }
            guard let surface = surfaces.first(where: { $0.id == surfaceID }) else { continue }
            // A pane that isn't live (its project unopened since launch) has
            // only the persisted title; drop a glyph saved before this build.
            guard let source = liveTitle(for: surface) ?? surface.lastTitle, !source.isEmpty else { return }
            let title = agentTitle(source, for: surface)
            guard title != surface.lastTitle else { return }
            project.tabList.updateSurface(surfaceID) { $0.lastTitle = title }
            return
        }
    }

    // MARK: - Task manager

    /// The docked Sessions view, when `zetty-sessions-view = drawer`. Held so
    /// `rebuildSurfaceNodeView` can re-slot the same instance rather than
    /// rebuilding its table on every structural change.
    private var sessionsDrawer: SessionsView?
    // MARK: - Tile mode

    /// Not part of the workspace MODEL (a zoom is, and this is not), but it IS
    /// persisted beside it as `Workspace.tileModeActive`: quitting while the
    /// grid is up comes back to the grid, with the views that were open.
    private(set) var tileMode = false
    /// Set by `restoreTileMode` before the view loads; entered in `viewDidLoad`.
    private var pendingTileMode = false
    private var tileFocusedSurfaceID: UUID?
    private var tileGridView: TileGridView?
    private var tileChooserView: TileChooserView?
    /// Surfaces the grid asked for that had no pair yet, and why a spawn
    /// failed when one did.
    private var tileSpawnQueue: [UUID] = []
    private var tileSpawnTimer: Timer?
    private var tileSpawnFailures: [UUID: String] = [:]

    /// One attach per tick. Each costs a GPU surface and a scrollback replay,
    /// and eleven at once took the reference machine past load 35 during
    /// restart recovery — the same spacing, for the same reason.
    private static let tileSpawnInterval: TimeInterval = 2

    /// The profile library, loaded once by `AppDelegate`.
    var tileProfileStore: TileProfileStore?
    private var tileLibrary = TileProfileFile()
    /// Open views, in strip order. These ARE profiles — see
    /// `mutateActiveTileProfile`.
    private(set) var openTileViews: [TileProfile] = []
    private(set) var activeTileViewIndex = 0

    var activeTileProfile: TileProfile? {
        openTileViews.indices.contains(activeTileViewIndex)
            ? openTileViews[activeTileViewIndex] : nil
    }

    var tileLibraryProfiles: [TileProfile] { tileLibrary.profiles }

    /// Fed into `Workspace` on save.
    var openTileViewIDs: [UUID] { openTileViews.map(\.id) }

    /// The ONLY place an open view is edited. Every attach path, the grid
    /// resize, the rename and the detach funnel through here, so the library on
    /// disk can never disagree with what is on screen.
    /// - Parameter persist: false while a gesture is still running — a
    ///   divider drag would otherwise write the library to disk and rebuild the
    ///   tab bar on every mouse-move, which is the per-event churn the chrome
    ///   rules exist to prevent. The gesture's end calls again with true.
    func mutateActiveTileProfile(persist: Bool = true,
                                 _ change: (inout TileProfile) -> Void) {
        guard openTileViews.indices.contains(activeTileViewIndex) else { return }
        change(&openTileViews[activeTileViewIndex])
        let profile = openTileViews[activeTileViewIndex]
        if let index = tileLibrary.profiles.firstIndex(where: { $0.id == profile.id }) {
            tileLibrary.profiles[index] = profile
        } else {
            tileLibrary.profiles.append(profile)
        }
        guard persist else {
            // Mid-gesture: move the tiles, touch nothing else.
            tileGridView?.needsLayout = true
            return
        }
        persistTileLibrary()
        refreshTileGrid()
        refreshTabBar()
    }

    /// Empties the slots of scratch terminals that no longer exist, in every
    /// saved view and every open one. Scratch is never persisted and closes for
    /// good, so without this its tile would sit there as a permanent "missing"
    /// cell offering a Reattach that can never work.
    ///
    /// Persists only. Both callers rebuild straight after, and refreshing the
    /// grid here — before that rebuild, with focus still on the dead tile —
    /// asked AppKit to focus a view that had just left the window.
    private func detachDeadScratchTileSlots() {
        let changed = detachDeadScratchSlots(in: &tileLibrary.profiles)
        _ = detachDeadScratchSlots(in: &openTileViews)
        if let focused = tileFocusedSurfaceID, !tileFocusableIDs.contains(focused) {
            tileFocusedSurfaceID = tileFocusableIDs.first
        }
        if changed { persistTileLibrary() }
    }

    private func detachDeadScratchSlots(in profiles: inout [TileProfile]) -> Bool {
        let live = Set(workspace.projects.filter(\.isScratch)
            .flatMap { $0.tabList.trees.map(\.id) })
        var changed = false
        for index in profiles.indices where profiles[index].detachScratchSlots(keeping: live) {
            changed = true
        }
        return changed
    }

    private func persistTileLibrary() {
        do { try tileProfileStore?.save(tileLibrary) }
        catch { ZettyLog.chrome.log("tiles: profile save failed — \(error)") }
        tileManagerView?.reload()
    }

    /// The manager window's table, while it exists. Weak: the window
    /// controller owns it, and a closed window is not worth reloading.
    weak var tileManagerView: TileManagerView?

    /// Loads the library and restores the views that were open. Seeds All
    /// Running once, so the first ⇧⌘G is never an empty grid.
    func loadTileLibrary(openIDs: [UUID], activeIndex: Int) {
        tileLibrary = tileProfileStore?.load() ?? TileProfileFile()
        var seeded = false
        // An "All Running" profile from before the picker replaced it. It was a
        // computed view with no slots of its own, so there is nothing to keep.
        let before = tileLibrary.profiles.count
        tileLibrary.profiles.removeAll { $0.name == "All Running" && $0.slots.allSatisfy { $0 == nil } }
        if tileLibrary.profiles.count != before { seeded = true }
        // By name, not "is it empty": a built-in added in a later build has to
        // reach a library that already has layouts in it, and one the user
        // deleted must stay deleted.
        // Scratch terminals are never restored, so a slot naming one is dead
        // the moment the app relaunches.
        if detachDeadScratchSlots(in: &tileLibrary.profiles) { seeded = true }
        if seeded { persistTileLibrary() }
        // Only what was actually open. Toggling into tile mode opens the
        // CHOOSER, not whatever happened to be first — All Running used to
        // arrive uninvited that way.
        openTileViews = openIDs.compactMap { id in
            tileLibrary.profiles.first { $0.id == id }
        }
        activeTileViewIndex = min(max(activeIndex, 0), max(0, openTileViews.count - 1))
    }

    /// Attaches a slot, focuses the pane it names, and queues its spawn.
    ///
    /// All four attach paths (picker, new session, sidebar drop, pane menu) did
    /// these steps by hand and none of them focused, so an attach left the
    /// keyboard on whatever tile was selected before. Folding them together is
    /// the same reason `restartPresenter` exists: a sequence copied four times
    /// is a sequence three of the copies will eventually stop matching.
    ///
    /// Focus is set from the resolution AFTER the mutation, since that is what
    /// turns a slot into a surface id — and it is set even though the pane has
    /// no pty yet, because `focusTileFirstResponder` claims first responder
    /// once the spawn queue brings it up.
    private func attachAndFocus(_ slot: TileSlot, at index: Int) {
        mutateActiveTileProfile { $0.attach(slot, at: index) }
        let resolved = tileResolution()
        if resolved.indices.contains(index),
           case .pane(_, _, let surfaceID) = resolved[index] {
            tileFocusedSurfaceID = surfaceID
            refreshTileGrid()
        }
        enqueueMissingTileSurfaces()
    }

    /// Where an attach lands: the slot that asked (picker row, empty cell), or
    /// wherever `TilePlacement` puts it (⌘O / sidebar `+`).
    private enum TileTarget {
        /// Slot `index` of view `view`, which held `holding` when it was aimed
        /// at. An attach that arrives after a modal step re-checks all three
        /// (`TileProfile.isStillTarget`) and falls back to `.placed` if a
        /// script reshaped or switched the view meanwhile.
        case slot(Int, view: UUID?, holding: TileSlot?)
        case placed
    }

    /// Aims at slot `index` of the view showing now, remembering what it holds.
    private func tileSlotTarget(_ index: Int) -> TileTarget {
        let profile = activeTileProfile
        let held = profile.flatMap { $0.slots.indices.contains(index) ? $0.slots[index] : nil }
        return .slot(index, view: profile?.id, holding: held)
    }

    /// Attaches `slot` (showing `surfaceID`) at `target` and focuses it.
    ///
    /// `.placed` is the `focusPaneInTiles` shape: with the chooser up there is
    /// no view to attach into, so one is made first. If the tab is already in
    /// the view, both targets just focus its tile — a `.slot` request must not
    /// show the same tab twice.
    private func attachTab(_ slot: TileSlot, showing surfaceID: UUID, target: TileTarget) {
        if let profile = activeTileProfile,
           case .existing = TilePlacement.place(tabID: slot.tabID, in: profile,
                                                focusedSlot: tileFocusedSlot) {
            focusTile(surfaceID)
            return
        }
        if case .slot(let index, let viewID, let held) = target,
           let profile = activeTileProfile, profile.id == viewID,
           profile.isStillTarget(index, holding: held) {
            attachAndFocus(slot, at: index)
            return
        }
        // `.placed`, or a `.slot` whose view or slot changed while a sheet was up.
        if activeTileProfile == nil {
            selectTileView(at: createTileView(named: nil))
        }
        let focused = tileFocusedSlot
        mutateActiveTileProfile { $0.place(slot, focusedSlot: focused) }
        enqueueMissingTileSurfaces()
        focusTile(surfaceID)
    }

    /// The tail every chooser-then-attach path shares: stamp the pane's account
    /// and startup command, then attach the tab that holds it.
    ///
    /// Both stamps MUST land before anything can spawn the pane — the surface
    /// environment is read once, when libghostty creates it — and the spawn
    /// belongs to the tile queue (`attachAndFocus` / `enqueueMissingTileSurfaces`),
    /// never `spawnPaneInBackground`, so it is staggered with the rest of the grid.
    private func stampAndAttach(paneID: UUID, in project: ProjectRuntime,
                                command: String?, accountID: String?,
                                target: TileTarget) {
        let tabList = project.tabList
        tabList.updateSurface(paneID) {
            $0.accountID = self.resolvedAccountID(explicit: accountID, project: project)
        }
        if let command { pendingStartupCommands[paneID] = command }
        guard let tabIndex = tabList.trees.firstIndex(where: {
            $0.layout.surfaces.contains { $0.id == paneID }
        }) else { return }
        let tree = tabList.trees[tabIndex]
        let tileSlot = TileSlot(
            projectRoot: project.rootPath, tabID: tree.id,
            label: "\(project.name) / \(tabDisplayTitle(for: tree, at: tabIndex))",
            scratch: project.isScratch)
        if tileMode {
            attachTab(tileSlot, showing: tree.focusedSurfaceID ?? paneID, target: target)
        } else if activeTileProfile != nil {
            // The grid closed while a sheet was up (a script, the tile manager).
            // Still place the tab — in the background, the way `zetty tiles
            // attach` does with the grid down — so the project is waiting in
            // the view next time rather than stranded. Nothing spawns or
            // takes focus: the grid is not on screen.
            let noFocus: Int? = nil
            mutateActiveTileProfile { $0.place(tileSlot, focusedSlot: noFocus) }
        }
        refreshSidebar()
        onWorkspaceDidChange?()
    }

    // MARK: Tile control — shared by `zetty tiles` and the manager window

    /// A slot naming the tab at `projectIndex`/`tabIndex`, labelled the way
    /// every attach path labels it.
    private func tileSlot(forTabAt projectIndex: Int, _ tabIndex: Int) -> TileSlot? {
        guard workspace.projects.indices.contains(projectIndex) else { return nil }
        let project = workspace.projects[projectIndex]
        guard project.tabList.trees.indices.contains(tabIndex) else { return nil }
        let tree = project.tabList.trees[tabIndex]
        return TileSlot(projectRoot: project.rootPath, tabID: tree.id,
                        label: "\(project.name) / \(tabDisplayTitle(for: tree, at: tabIndex))",
                        scratch: project.isScratch)
    }

    /// Makes `surfaceID` the pane its tab focuses. A tile shows its TAB's
    /// focused pane, so this is what makes a tile show one particular pane of a
    /// split tab — without selecting the tab, which would change the active
    /// project behind the grid.
    private func setTabFocus(_ location: (projectIndex: Int, tabIndex: Int, surfaceID: UUID)) {
        guard workspace.projects.indices.contains(location.projectIndex) else { return }
        let tabList = workspace.projects[location.projectIndex].tabList
        guard tabList.trees.indices.contains(location.tabIndex) else { return }
        var tree = tabList.trees[location.tabIndex]
        guard tree.focusedSurfaceID != location.surfaceID else { return }
        tree.focus(location.surfaceID)
        tabList.replaceTree(at: location.tabIndex, with: tree)
    }

    /// `zetty focus` while the grid is up: focus the pane's TILE, attaching its
    /// tab to the shown view first when it is not there (`TilePlacement`: the
    /// first hole, else a split of the focused tile). Never leaves the grid and
    /// never changes the active project — a script driving the grid must not
    /// knock you out of it.
    private func focusPaneInTiles(at location: (projectIndex: Int, tabIndex: Int, surfaceID: UUID)) {
        guard let slot = tileSlot(forTabAt: location.projectIndex, location.tabIndex) else { return }
        // `focus` wakes a dormant project everywhere else; in the grid the
        // tile would otherwise just show its hibernated placeholder. Continue
        // from the wake (re-located: waking re-sorts projects), since it may
        // have to wait out the project's teardown.
        let project = workspace.projects[location.projectIndex]
        if project.isHibernated {
            wakeProject(project) { [weak self] in
                guard let self, !project.isHibernated,
                      let fresh = self.location(ofSurface: location.surfaceID) else { return }
                self.focusPaneInTiles(at: fresh)
            }
            return
        }
        setTabFocus(location)
        if activeTileProfile == nil {
            // The chooser is up: there is no view to attach into, so make one.
            selectTileView(at: createTileView(named: nil))
        }
        let focused = tileFocusedSlot
        mutateActiveTileProfile { $0.place(slot, focusedSlot: focused) }
        enqueueMissingTileSurfaces()
        refreshSidebar()
        focusTile(location.surfaceID)
        onWorkspaceDidChange?()
    }

    /// A sidebar click while the grid is up: focus the tile showing that tab
    /// (`tabIndex`), or for a project row the tile of its active tab, else its
    /// first tile in slot order. Returns false, changing nothing, when the grid
    /// is down or no such tile is in the showing view. The caller then leaves
    /// the grid (`leaveTileModeForSidebarClick`) and selects what was clicked.
    ///
    /// Without it a click selected the project BEHIND the grid: invisible,
    /// and `selectProject`'s `makeFirstResponder(focusedTerminalView())` pulled
    /// the keyboard off the focused tile.
    private func focusAttachedTile(projectIndex: Int, tabIndex: Int?) -> Bool {
        guard tileMode else { return false }
        let attached: [(tab: Int, id: UUID)] = tileResolution().compactMap {
            // A hibernated project's tile is a placeholder with nothing to
            // focus; the caller then leaves the grid and selects (and wakes).
            guard case .pane(let p, let t, let id) = $0, p == projectIndex,
                  !workspace.projects[p].isHibernated else { return nil }
            return (t, id)
        }
        let target: UUID?
        if let tabIndex {
            target = attached.first { $0.tab == tabIndex }?.id
        } else {
            let activeTab = workspace.projects.indices.contains(projectIndex)
                ? workspace.projects[projectIndex].tabList.activeIndex : -1
            target = (attached.first { $0.tab == activeTab } ?? attached.first)?.id
        }
        guard let target else { return false }
        focusTile(target)
        // An explicit request for this pane, so it takes the keyboard even
        // from the sidebar's filter field, which `focusTileFirstResponder`
        // deliberately leaves alone. The sidebar highlight goes back to the
        // active project, because tile mode never changes it.
        if let terminal = registry.appTerminalView(for: target) {
            view.window?.makeFirstResponder(terminal)
        }
        refreshSidebar()
        return true
    }

    /// A sidebar click for something the grid does not show leaves the grid,
    /// so the `selectProject` that follows is visible instead of happening
    /// behind it. Tile focus is dropped first: exiting normally lands on the
    /// focused tile's pane, which would flash that pane on the way to the one
    /// that was clicked.
    private func leaveTileModeForSidebarClick() {
        guard tileMode else { return }
        tileFocusedSurfaceID = nil
        setTileMode(false)
    }

    /// Re-resolves the grid after the workspace changed underneath it — a pane
    /// split, closed or broken out by the CLI. A tile follows its TAB, so the
    /// grid only has to look again; focus moves on only if its pane is gone.
    private func refreshTilesAfterWorkspaceEdit() {
        guard tileMode else { return }
        let focusable = tileFocusableIDs
        if let id = tileFocusedSurfaceID, !focusable.contains(id) {
            tileFocusedSurfaceID = focusable.first
        }
        rebuildSurfaceNodeView()
        enqueueMissingTileSurfaces()
    }

    /// The focused tile's slot, or nil when no tile is focused.
    private var tileFocusedSlot: Int? {
        guard let id = tileFocusedSurfaceID else { return nil }
        return tileResolution().firstIndex {
            if case .pane(_, _, let slotID) = $0 { return slotID == id }
            return false
        }
    }

    /// Adds a view to the library and the strip, returning its strip index.
    /// Selecting it is the caller's call: the CLI edits views the grid is not
    /// showing, and a rebuild for a grid nobody is looking at is churn.
    @discardableResult
    private func createTileView(named name: String?) -> Int {
        let resolved = name.flatMap { try? tileLibrary.validatedName($0) }
            ?? tileLibrary.nextDefaultName()
        let profile = TileProfile(name: resolved, root: .slot)
        tileLibrary.profiles.append(profile)
        persistTileLibrary()
        openTileViews.append(profile)
        return openTileViews.count - 1
    }

    /// Selects a strip view — through the full `selectTileView` while the grid
    /// is up, or by moving the index alone while it is down.
    private func showTileView(at index: Int) {
        if tileMode {
            selectTileView(at: index)
        } else if openTileViews.indices.contains(index) {
            activeTileViewIndex = index
        }
    }

    /// The view a CLI slot verb edits: the named one (opened if it was not),
    /// else the active one — or a fresh one when none is open and the verb can
    /// build from nothing.
    private func activateTileView(named name: String?, createIfNone: Bool) throws {
        if let name {
            let profile = try tileLibrary.requireProfile(named: name)
            if let open = openTileViews.firstIndex(where: { $0.id == profile.id }) {
                if open != activeTileViewIndex { showTileView(at: open) }
            } else {
                openTileViews.append(profile)
                showTileView(at: openTileViews.count - 1)
            }
            return
        }
        guard activeTileProfile == nil else { return }
        guard createIfNone else {
            throw TileCommandFailure("no tile view is open — pass --view <name>, or zetty tiles new")
        }
        showTileView(at: createTileView(named: nil))
    }

    /// A 1-based CLI slot number as an index into the active view, checked
    /// against its layout. nil → the focused tile, then `fallbackToLast`.
    private func tileSlotIndex(_ slot: Int?, fallbackToLast: Bool) throws -> Int {
        guard let profile = activeTileProfile else {
            throw TileCommandFailure("no tile view is open")
        }
        if let slot {
            guard (1...max(1, profile.capacity)).contains(slot), profile.capacity > 0 else {
                throw TileCommandFailure("'\(profile.name)' has \(profile.capacity) slot"
                    + (profile.capacity == 1 ? "" : "s") + " — no slot \(slot)")
            }
            return slot - 1
        }
        if let focused = tileFocusedSlot { return focused }
        guard fallbackToLast else {
            throw TileCommandFailure("no tile is focused — pass --slot <n>")
        }
        return max(0, profile.capacity - 1)
    }

    /// Moves tile focus on when the focused pane is no longer in the view.
    private func reseedTileFocusIfGone() {
        guard let id = tileFocusedSurfaceID, !tileFocusableIDs.contains(id) else { return }
        tileFocusedSurfaceID = tileFocusableIDs.first
        refreshTileGrid()
    }

    func renameTileProfile(id: UUID, to name: String) throws {
        guard let renamed = try tileLibrary.rename(id: id, to: name) else { return }
        for index in openTileViews.indices where openTileViews[index].id == id {
            openTileViews[index].name = renamed.name
        }
        persistTileLibrary()
        refreshTabBar()
    }

    @discardableResult
    func duplicateTileProfile(id: UUID, name: String? = nil) throws -> TileProfile {
        guard let copy = try tileLibrary.duplicate(id: id, name: name) else {
            throw TileCommandFailure("that tile view no longer exists")
        }
        persistTileLibrary()
        return copy
    }

    /// Deletes a view from the library, closing it first if it is open. The
    /// panes it showed are untouched — a view only ever pointed at them.
    func deleteTileProfile(id: UUID) {
        guard tileLibrary.delete(id: id) != nil else { return }
        if let open = openTileViews.firstIndex(where: { $0.id == id }) {
            let wasActive = open == activeTileViewIndex
            openTileViews.remove(at: open)
            // Closing another view must not switch the one on screen.
            if open < activeTileViewIndex { activeTileViewIndex -= 1 }
            activeTileViewIndex = min(max(0, activeTileViewIndex), max(0, openTileViews.count - 1))
            if tileMode {
                if wasActive, !openTileViews.isEmpty {
                    selectTileView(at: activeTileViewIndex)
                } else {
                    if wasActive { tileFocusedSurfaceID = nil }
                    rebuildSurfaceNodeView()
                    refreshTabBar()
                }
            }
        }
        persistTileLibrary()
        onWorkspaceDidChange?()
    }

    /// Opens a saved view and brings the grid up — the manager's Open.
    func openTileProfile(_ id: UUID) {
        setTileMode(true)
        openTileView(profileID: id)
        view.window?.makeKeyAndOrderFront(nil)
    }

    /// Makes a fresh view, opens it, and returns its id — the manager's New.
    @discardableResult
    func newTileViewFromManager() -> UUID? {
        newTileView()
        return activeTileProfile?.id
    }

    /// What the manager window lists, in library order.
    var tileManagerRows: [TileManagerRow] {
        tileLibrary.profiles.map { profile in
            TileManagerRow(
                id: profile.id, name: profile.name, root: profile.root,
                capacity: profile.capacity,
                attached: profile.slots.prefix(profile.capacity).compactMap { $0 }.count,
                isOpen: openTileViews.contains { $0.id == profile.id },
                isShowing: tileMode && activeTileProfile?.id == profile.id)
        }
    }

    /// The `tiles` block of `zetty status`. Slots are reported up to the
    /// layout's capacity only — that is what the grid draws, and what slot
    /// numbers index.
    private func tileStatus() -> StatusSnapshot.Tiles {
        var slots: [StatusSnapshot.Tiles.Slot] = []
        if let profile = activeTileProfile {
            for (index, resolved) in tileResolution().prefix(profile.capacity).enumerated() {
                switch resolved {
                case .empty:
                    slots.append(.init(slot: index + 1, state: "empty"))
                case .missing(let label):
                    slots.append(.init(slot: index + 1, state: "missing", label: label))
                case .pane(_, _, let id):
                    slots.append(.init(
                        slot: index + 1, state: "pane",
                        pane: SessionPersistence.shortID(for: id),
                        label: paneLabel(for: id),
                        isFocused: tileMode && id == tileFocusedSurfaceID))
                }
            }
        }
        let views = tileLibrary.profiles.map { profile in
            StatusSnapshot.Tiles.View(
                name: profile.name,
                isOpen: openTileViews.contains { $0.id == profile.id },
                isActive: activeTileProfile?.id == profile.id,
                slots: profile.capacity,
                attached: profile.slots.prefix(profile.capacity).compactMap { $0 }.count)
        }
        return StatusSnapshot.Tiles(active: tileMode, view: activeTileProfile?.name,
                                    slots: slots, views: views)
    }

    /// Every `zetty tiles …` verb past the toggle. Main thread, like the
    /// rest of `handleOnMain`; errors come back as `.error` with the message
    /// the CLI prints.
    func handleTileRequest(_ request: ControlRequest) -> ControlResponse {
        let response = performTileRequest(request)
        // Any of them can change which views are open, which `Workspace`
        // persists beside the layout.
        if case .error = response {} else { onWorkspaceDidChange?() }
        return response
    }

    private func performTileRequest(_ request: ControlRequest) -> ControlResponse {
        do {
            switch request {
            case .tileNew(let name):
                if let name { _ = try tileLibrary.validatedName(name) }
                let index = createTileView(named: name)
                setTileMode(true)
                selectTileView(at: index)
                return .text(openTileViews[index].name)

            case .tileRename(let name, let newName):
                try renameTileProfile(id: try tileLibrary.requireProfile(named: name).id, to: newName)
                return .ok

            case .tileDelete(let name):
                deleteTileProfile(id: try tileLibrary.requireProfile(named: name).id)
                return .ok

            case .tileDuplicate(let name, let newName):
                let source = try tileLibrary.requireProfile(named: name)
                return .text(try duplicateTileProfile(id: source.id, name: newName).name)

            case .tileAttach(let target, let slot, let view):
                let pane = try target.resolve(in: statusSnapshot().panes)
                guard let location = locate(shortID: pane.id),
                      let tileSlot = tileSlot(forTabAt: location.projectIndex, location.tabIndex)
                else { throw TileCommandFailure("pane \(pane.id) not found") }
                try activateTileView(named: view, createIfNone: true)
                // Show the pane that was named — unless its tab is the one on
                // screen outside the grid, where moving its focus would move
                // the caret out from under whoever is typing.
                let onScreen = !tileMode
                    && location.projectIndex == workspace.activeIndex
                    && workspace.activeTabList.activeIndex == location.tabIndex
                if !onScreen { setTabFocus(location) }
                var landed = 0
                if let slot {
                    let index = try tileSlotIndex(slot, fallbackToLast: false)
                    mutateActiveTileProfile { $0.attach(tileSlot, at: index) }
                    landed = index
                } else {
                    let focused = tileFocusedSlot
                    mutateActiveTileProfile { landed = $0.place(tileSlot, focusedSlot: focused).slot }
                }
                // Background, like every other CLI verb: the tile appears, focus
                // stays where it was.
                reseedTileFocusIfGone()
                enqueueMissingTileSurfaces()
                return .text("\(landed + 1)")

            case .tileDetach(let slot, let collapse, let view):
                try activateTileView(named: view, createIfNone: false)
                let index = try tileSlotIndex(slot, fallbackToLast: false)
                guard let profile = activeTileProfile else { return .ok }
                if collapse {
                    guard profile.capacity > 1 else {
                        throw TileCommandFailure("slot \(index + 1) is the only slot in '\(profile.name)'")
                    }
                    mutateActiveTileProfile { $0.close(at: index) }
                } else {
                    guard profile.slots.indices.contains(index), profile.slots[index] != nil else {
                        throw TileCommandFailure("slot \(index + 1) is already empty — --collapse removes it")
                    }
                    mutateActiveTileProfile { $0.detach(at: index) }
                }
                reseedTileFocusIfGone()
                return .ok

            case .tileSplit(let slot, let vertical, let view):
                try activateTileView(named: view, createIfNone: true)
                let index = try tileSlotIndex(slot, fallbackToLast: true)
                mutateActiveTileProfile { $0.split(at: index, direction: vertical ? .vertical : .horizontal) }
                return .text("\(index + 2)")

            default:
                return .error("internal: not a tile verb")
            }
        } catch {
            return .error(error.localizedDescription)
        }
    }

    /// Where each slot of the active view currently points.
    func tileResolution() -> [ResolvedSlot] {
        guard let profile = activeTileProfile else { return [] }
        return TileResolution.resolve(profile: profile, projects: workspace.projects)
    }

    /// Surface ids of the attached panes, in slot order — the focus ring.
    ///
    /// Panes of HIBERNATED projects are left out, and that is load-bearing:
    /// this list is also what the spawn queue attaches and what
    /// `retainedSurfaceIDs` keeps, so including them made a tile spawn a
    /// dormant project's session (at launch, unasked) and keep it alive. Their
    /// slots render `.hibernated` with a Wake button instead.
    private var tileFocusableIDs: [UUID] {
        tileResolution().compactMap {
            guard case .pane(let projectIndex, _, let id) = $0,
                  !workspace.projects[projectIndex].isHibernated else { return nil }
            return id
        }
    }

    private var tileAttachPicker: TileAttachPicker?

    var isTileAttachPickerOpen: Bool { tileAttachPicker != nil }

    /// Every pane in the workspace as an attach candidate — what it is called,
    /// what it is running, and the durable key that identifies it — each
    /// project's tabs followed by a row that mints a fresh one.
    ///
    /// The new-session row sits with its own project rather than in a block of
    /// its own because `CommandSearch.rank` breaks ties on the original index:
    /// keeping it here is what puts it under that project's tabs for a query
    /// naming the project, instead of far below them.
    private func tileAttachCandidates() -> [TileAttachPicker.Candidate] {
        let panes = workspace.projects.enumerated().flatMap { projectIndex, project in
            project.tabList.trees.enumerated().map { index, tree in
                let label = "\(project.name) / \(tabDisplayTitle(for: tree, at: index))"
                let surfaceID = tree.focusedSurfaceID ?? tree.layout.surfaces.first?.id
                let detail = surfaceID
                    .flatMap { foregroundBySurface[$0] }
                    .flatMap { $0.isEmpty ? nil : $0 } ?? "shell"
                return TileAttachPicker.Candidate(
                    label: label, detail: detail,
                    action: .attach(TileSlot(projectRoot: project.rootPath,
                                             tabID: tree.id, label: label,
                                             scratch: project.isScratch)))
            } + [
                TileAttachPicker.Candidate(
                    label: "\(project.name) / New session",
                    detail: "new tab",
                    action: .newSession(projectIndex: projectIndex)),
            ]
        }
        // Last, so a query naming a project still lists its tabs first.
        return panes + [
            TileAttachPicker.Candidate(label: "Add Project\u{2026}",
                                       detail: "choose a folder",
                                       action: .addProject),
        ]
    }

    func presentTileAttachPicker(slot index: Int) {
        guard tileMode, let container = contentContainer, tileAttachPicker == nil else { return }
        let picker = TileAttachPicker(candidates: tileAttachCandidates()) { [weak self] chosen in
            guard let self else { return }
            self.tileAttachPicker = nil
            switch chosen {
            case nil:
                return
            case .attach(let slot):
                self.attachAndFocus(slot, at: index)
            case .newSession(let projectIndex):
                self.attachNewTileSession(projectIndex: projectIndex, slot: index)
            case .addProject:
                self.presentAddProjectPanelForTile(slot: index)
            }
        }
        tileAttachPicker = picker
        picker.present(in: container)
    }

    /// Mints a fresh tab in `projectIndex` and attaches it to `slot`.
    ///
    /// The agent chooser runs against the TARGET project, not the active one —
    /// tile mode never changes the active project, so reading it would offer
    /// the wrong project's agents. Cancel creates no tab and leaves the slot
    /// empty, which is `chooseAgentThenSpawn`'s existing contract.
    private func attachNewTileSession(projectIndex: Int, slot: Int) {
        guard workspace.projects.indices.contains(projectIndex) else { return }
        let project = workspace.projects[projectIndex]
        let target = tileSlotTarget(slot)
        chooseAgentThenSpawn(in: project) { [weak self] command, accountID in
            guard let self, self.tileMode else { return }
            let paneID = project.tabList.newBackgroundTab()
            self.stampAndAttach(paneID: paneID, in: project, command: command,
                                accountID: accountID, target: target)
        }
    }

    /// Opens the add-project panel for tile slot `slot` — the picker's
    /// "Add Project…" row and the empty cell's "Add Project" row.
    func presentAddProjectPanelForTile(slot: Int) {
        // Aimed now, before the panel: `attachTab` re-checks it afterwards.
        presentAddProjectPanel(tileTarget: tileSlotTarget(slot))
    }

    /// Adds `url` as a project in the BACKGROUND and attaches its pane to a
    /// tile, focused, without leaving the grid or changing the active project.
    ///
    /// - A folder that is already a project is not added again: its active tab
    ///   is attached (or its tile focused) exactly as if picked from the picker.
    /// - A layout template skips the agent chooser; the template already says
    ///   what its panes run.
    /// - Cancelling the chooser still attaches, as a plain shell. Unlike "New
    ///   session", the folder panel has already committed a project here, and
    ///   leaving it unattached would strand what the user just asked to see.
    private func addProjectToTile(_ url: URL, target: TileTarget) {
        guard tileMode else { return }
        if let index = workspace.projectIndex(forRoot: url.path) {
            let tabList = workspace.projects[index].tabList
            let tree = tabList.activeTree
            guard let paneID = tree.focusedSurfaceID ?? tree.layout.surfaces.first?.id,
                  let slot = tileSlot(forTabAt: index, tabList.activeIndex) else { return }
            attachTab(slot, showing: paneID, target: target)
            refreshSidebar()
            return
        }

        let (project, usedTemplate) = insertProject(url, name: nil, activate: false)
        let tree = project.tabList.activeTree
        guard let paneID = tree.focusedSurfaceID ?? tree.layout.surfaces.first?.id else { return }
        // No `tileMode` guard: if the grid closed while the chooser was up,
        // `stampAndAttach` still stamps the pane and parks the tab in the view.
        let attach: (String?, String?) -> Void = { [weak self] command, accountID in
            self?.stampAndAttach(paneID: paneID, in: project, command: command,
                                 accountID: accountID, target: target)
        }
        if usedTemplate {
            attach(nil, nil)
        } else {
            chooseAgentThenSpawn(in: project, onCancel: { attach(nil, nil) }, attach)
        }
    }

    func dismissTileAttachPicker() {
        tileAttachPicker?.close(nil)
        tileAttachPicker = nil
    }

    // MARK: Tile views

    /// The profile library, as a menu off `+`.
    private func showTileLibraryMenu(from anchor: NSView) {
        let menu = NSMenu()
        for profile in tileLibrary.profiles {
            let item = NSMenuItem(title: profile.name,
                                  action: #selector(openTileViewFromMenu(_:)),
                                  keyEquivalent: "")
            item.target = self
            item.representedObject = profile.id
            // A view already open is shown ticked rather than hidden — it is
            // still the thing you meant to click.
            item.state = openTileViews.contains { $0.id == profile.id } ? .on : .off
            menu.addItem(item)
        }
        if !tileLibrary.profiles.isEmpty { menu.addItem(.separator()) }
        let new = NSMenuItem(title: "New View\u{2026}",
                             action: #selector(newTileViewFromMenu),
                             keyEquivalent: "")
        new.target = self
        menu.addItem(new)
        let manage = NSMenuItem(title: "Manage Views\u{2026}",
                                action: #selector(manageTileViewsFromMenu),
                                keyEquivalent: "")
        manage.target = self
        menu.addItem(manage)

        menu.popUp(positioning: nil,
                   at: NSPoint(x: 0, y: anchor.bounds.height), in: anchor)
    }

    @objc private func openTileViewFromMenu(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? UUID else { return }
        openTileView(profileID: id)
    }

    @objc private func newTileViewFromMenu() { newTileView() }

    @objc private func manageTileViewsFromMenu() { onShowTileManager?() }

    @objc private func configureTileViewFromMenu() { configureActiveTileView() }

    /// A sidebar tab row dropped on a slot. Goes through the SAME mutation the
    /// picker and the pane menu use, so three entry points cannot drift into
    /// three behaviours.
    @discardableResult
    func attachSidebarTabToTile(projectIndex: Int, tabIndex: Int, slot: Int) -> Bool {
        guard tileMode, let tileSlot = tileSlot(forTabAt: projectIndex, tabIndex) else { return false }
        attachAndFocus(tileSlot, at: slot)
        return true
    }

    /// Views a pane can be sent to, plus New View. Manual only — the computed
    /// profile has no slots to write into.
    func tileViewMenuEntries() -> [(title: String, profileID: UUID?)] {
        tileLibrary.profiles.map { ($0.name, $0.id) }
            + [("New View\u{2026}", nil)]
    }

    /// Attaches a pane's TAB to a view, opening the grid on it. Lands in the
    /// first hole, or appended past the end — `attach(_:at:)` grows the list.
    func addSurfaceToTileView(_ surfaceID: UUID, profileID: UUID?) {
        guard let found = location(ofSurface: surfaceID),
              let slot = tileSlot(forTabAt: found.projectIndex, found.tabIndex) else { return }

        setTileMode(true)
        guard let profileID else {
            // New View is a SHEET now, so the attach has to wait for it —
            // running straight on would land the pane in the old profile.
            newTileView { [weak self] in self?.attachToActiveTileView(slot) }
            return
        }
        openTileView(profileID: profileID)
        attachToActiveTileView(slot)
    }

    /// Fills the first hole of the active view, or appends past the end —
    /// `attach(_:at:)` grows the list.
    private func attachToActiveTileView(_ slot: TileSlot) {
        let index = activeTileProfile?.slots.firstIndex(where: { $0 == nil })
            ?? (activeTileProfile?.slots.count ?? 0)
        attachAndFocus(slot, at: index)
    }

    func openTileView(profileID: UUID) {
        if let existing = openTileViews.firstIndex(where: { $0.id == profileID }) {
            selectTileView(at: existing)
            return
        }
        guard let profile = tileLibrary.profiles.first(where: { $0.id == profileID })
        else { return }
        openTileViews.append(profile)
        selectTileView(at: openTileViews.count - 1)
    }

    /// Every new view is ONE slot you split into what you need.
    ///
    /// No sheet, and no shape to choose: a tile splits and removes from its own
    /// face now, so asking for columns and rows up front was asking a question
    /// whose answer the first two clicks would change anyway. The name is
    /// generated and editable afterwards from `Rename View\u{2026}`.
    func newTileView(then completion: (() -> Void)? = nil) {
        let index = createTileView(named: nil)
        setTileMode(true)
        selectTileView(at: index)
        completion?()
    }

    /// Renames the open view. All that is left of the old configure sheet:
    /// the shape is edited by splitting the tiles themselves.
    func configureActiveTileView() {
        guard let active = activeTileProfile, let window = view.window else { return }
        let alert = NSAlert()
        alert.messageText = "Rename View"
        alert.addButton(withTitle: "Rename")
        alert.addButton(withTitle: "Cancel")
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 220, height: 24))
        field.stringValue = active.name
        alert.accessoryView = field
        alert.beginSheetModal(for: window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            guard let self else { return }
            do { try self.renameTileProfile(id: active.id, to: field.stringValue) }
            catch { self.presentTileRenameError(error) }
        }
    }

    /// Closes the TAB. The profile stays in the library — a closed tab must not
    /// destroy an arrangement; deleting is separate and confirmed.
    func closeTileView(at index: Int) {
        guard openTileViews.indices.contains(index) else { return }
        openTileViews.remove(at: index)
        if openTileViews.isEmpty {
            // Back to the chooser rather than out of tile mode — closing your
            // last view is a reason to pick another, not to leave.
            activeTileViewIndex = 0
            rebuildSurfaceNodeView()
            refreshTabBar()
            tileManagerView?.reload()
            return
        }
        selectTileView(at: min(index, openTileViews.count - 1))
    }

    func selectTileView(at index: Int) {
        guard openTileViews.indices.contains(index) else { return }
        activeTileViewIndex = index
        tileFocusedSurfaceID = tileFocusableIDs.first
        enqueueMissingTileSurfaces()
        rebuildSurfaceNodeView()
        refreshTabBar()
        tileManagerView?.reload()
    }

    /// The strip's inline rename (double-click a view's pill, or prefix + ,).
    /// It renames the view at `index` in place, without selecting it: a view
    /// name is not a reason to switch the grid. A blank name is a cancel, not
    /// an error; a normal tab reverts to its automatic name there, and a view
    /// has none. A clash is refused, because two views with one name could not
    /// be told apart by `zetty tiles`.
    func renameTileView(at index: Int, to name: String) {
        defer { focusTileFirstResponder() }
        guard openTileViews.indices.contains(index) else { return }
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            refreshTabBar()
            return
        }
        do { try renameTileProfile(id: openTileViews[index].id, to: name) }
        catch {
            refreshTabBar()
            presentTileRenameError(error)
        }
    }

    func presentTileRenameError(_ error: Error) {
        guard let window = view.window else { return }
        let alert = NSAlert()
        alert.messageText = "Couldn\u{2019}t rename the view"
        alert.informativeText = error.localizedDescription.prefix(1).uppercased()
            + error.localizedDescription.dropFirst() + "."
        alert.beginSheetModal(for: window)
    }

    func moveTileView(from source: Int, to destination: Int) {
        guard openTileViews.indices.contains(source),
              destination >= 0, destination <= openTileViews.count else { return }
        let profile = openTileViews.remove(at: source)
        openTileViews.insert(profile, at: min(destination, openTileViews.count))
        activeTileViewIndex = openTileViews.firstIndex(where: { $0.id == profile.id }) ?? 0
        refreshTabBar()
    }

    var isTileModeActive: Bool { tileMode }

    func toggleTileMode() { setTileMode(!tileMode) }

    func setTileMode(_ on: Bool) {
        guard tileMode != on else { return }
        if on { dropRemoteProject() }
        tileMode = on
        defer { tileManagerView?.reload() }
        // The location cluster leaves the bar while the grid is up; each tile
        // carries its own footer.
        statusBarView?.isTileMode = on
        // The bar stopped probing while the grid was up, so its git state is
        // as old as the grid session. Forget the directory so the refresh on
        // the way out probes again even when the cwd is the same.
        if !on {
            lastGitProbeDirectory = nil
            tileGitProber.reset()
            tileDirectories.reset()
            tileDirectoryRetry?.cancel()
            tileDirectoryRetry = nil
        }
        // The strip's contents change with the mode, and `refreshTabBar`
        // branches on it — without this the pills stay on the old set.
        defer { refreshTabBar() }
        if on {
            // Seed focus from wherever you already were, so entering the grid
            // does not move you.
            let current = paneTree.focusedSurfaceID
            let attached = tileFocusableIDs
            tileFocusedSurfaceID = current.flatMap { attached.contains($0) ? $0 : nil }
                ?? attached.first
            rebuildSurfaceNodeView()
            enqueueMissingTileSurfaces()
        } else {
            stopTileSpawnQueue()
            statusBarView?.setTiles(running: nil, idle: 0)
            let landing = tileFocusedSurfaceID
            tileGridView?.removeFromSuperview()
            tileGridView = nil
            tileFocusedSurfaceID = nil
            // Exiting ALWAYS lands on the focused tile's pane. Touch nothing
            // and that is exactly where you started; answer three agents and
            // you exit into the last one. This is the only exit rule.
            if let landing, let found = location(ofSurface: landing) {
                focusPane(at: found)
            } else {
                rebuildSurfaceNodeView()
            }
        }
    }

    /// Why the grid has nothing to show, or nil when it has tiles. A blank
    /// panel is indistinguishable from a broken one — the file viewer's
    /// lesson, applied here.
    private func tileEmptyMessage() -> String? {
        if openTileViews.isEmpty { return "No tile views. Press + to make one." }
        // A view with holes is not empty — the holes ARE the affordance.
        return nil
    }

    private func tileDescriptors() -> [TileDescriptor] {
        let resolution = tileResolution()
        // Footers drawn at build time, not blank until the next refresh tick.
        let lines = tileMode ? tileStatusLines(for: resolution.compactMap {
            if case .pane(_, _, let id) = $0 { return id } else { return nil }
        }) : [:]
        // One split to collapse means at least two leaves; `TileNode.close`
        // refuses the last one.
        let canRemove = (activeTileProfile?.capacity ?? 0) > 1
        return resolution.enumerated().map { index, slot in
            switch slot {
            case .empty:
                return TileDescriptor(slotIndex: index, surfaceID: nil, label: "",
                                      icon: nil, status: .idle, content: .empty,
                                      canRemove: canRemove, canRefresh: false)
            case .missing(let label):
                return TileDescriptor(slotIndex: index, surfaceID: nil, label: label,
                                      icon: nil, status: .idle, content: .missing(label),
                                      canRemove: canRemove, canRefresh: false)
            case .pane(let projectIndex, _, let id):
                let surface = workspace.surface(with: id)
                let project = workspace.projects[projectIndex]
                let content: TileContent
                if project.isHibernated {
                    content = .hibernated(project.name)
                } else if let reason = tileSpawnFailures[id] {
                    content = .failed(reason)
                } else if let surface, registry.hasTerminalView(id) {
                    // The view, not a live surface: showing it in the grid is
                    // what creates the surface.
                    content = .terminal(registry.terminalView(for: surface))
                } else {
                    content = .attaching
                }
                let status = tileStatus(for: id)
                return TileDescriptor(slotIndex: index, surfaceID: id,
                                      label: paneLabel(for: id) ?? "pane",
                                      icon: surface.flatMap { agentIcon(for: $0) },
                                      status: status, content: content,
                                      canRemove: canRemove,
                                      canRefresh: canRefreshAgent(surfaceID: id),
                                      endAction: tileEndAction(for: id),
                                      statusLine: lines[id])
            }
        }
    }

    private func refreshTileGrid() {
        guard tileMode, let grid = tileGridView else { return }
        grid.update(tiles: tileDescriptors(),
                    focused: tileFocusedSurfaceID,
                    emptyMessage: tileEmptyMessage())
        focusTileFirstResponder()
    }

    private func focusTileFirstResponder() {
        guard tileMode,
              let id = tileFocusedSurfaceID,
              let terminal = registry.appTerminalView(for: id) else { return }
        // Never take the keyboard from a text field being edited: a view's
        // inline rename, the tile manager's rename, the command palette. The
        // grid calls this on every refresh, including the spawn queue's
        // 2-second ticks, so without this guard a rename field lost focus, and
        // with it committed, moments after it opened.
        if let editor = view.window?.firstResponder as? NSTextView, editor.isFieldEditor {
            return
        }
        view.window?.makeFirstResponder(terminal)
    }

    func focusTile(_ id: UUID) {
        guard tileMode, tileFocusableIDs.contains(id) else { return }
        // Visiting a needs-attention pane marks it read, exactly as focusing an
        // ordinary pane does.
        acknowledgeAttention(for: id)
        if tileFocusedSurfaceID != id {
            tileFocusedSurfaceID = id
            tileGridView?.setFocused(id)
            refreshStatusBar()
        }
        // A click that landed IN the pane has already made its terminal first
        // responder, and this is reached through the first-responder KVO — so
        // re-asserting it would re-enter that observation for no gain.
        if let responder = view.window?.firstResponder as? NSView,
           registry.surfaceID(containing: responder) == id { return }
        focusTileFirstResponder()
    }

    /// Directional movement across the grid, using the same column count the
    /// view laid out with so navigation matches what is on screen.
    func moveTileFocus(_ direction: FocusDirection) {
        guard tileMode else { return }
        let ids = tileFocusableIDs
        guard !ids.isEmpty else { return }
        let current = tileFocusedSurfaceID.flatMap { ids.firstIndex(of: $0) } ?? 0
        let bounds = tileGridView?.bounds.size ?? .zero
        let columns = max(1, TileGrid.layout(count: ids.count,
                                             width: Double(bounds.width),
                                             height: Double(bounds.height)).columns)
        let target: Int
        switch direction {
        case .left:  target = current - 1
        case .right: target = current + 1
        case .up:    target = current - columns
        case .down:  target = current + columns
        }
        guard ids.indices.contains(target) else { return }
        focusTile(ids[target])
    }

    func cycleTileFocus() {
        guard tileMode else { return }
        let ids = tileFocusableIDs
        guard !ids.isEmpty else { return }
        let current = tileFocusedSurfaceID.flatMap { ids.firstIndex(of: $0) } ?? -1
        focusTile(ids[(current + 1) % ids.count])
    }

    /// With a pane attached this DETACHES it — the pane keeps running and the
    /// slot stays. On an ALREADY EMPTY slot it removes the slot and collapses
    /// its split. Two presses to fully remove a filled slot, so the
    /// destructive-looking one is never the first press.
    func removeTileSlot(at index: Int) {
        guard tileMode else { return }
        let filled = activeTileProfile?.slots.indices.contains(index) == true
            && activeTileProfile?.slots[index] != nil
        mutateActiveTileProfile {
            if filled { $0.detach(at: index) } else { $0.close(at: index) }
        }
        tileFocusedSurfaceID = tileFocusableIDs.first
    }

    /// What ending the session of the pane a tile shows would do — see
    /// `TileEndAction`. nil when the pane is gone or nothing can be offered.
    private func tileEndAction(for surfaceID: UUID) -> TileEndAction? {
        guard let project = workspace.project(containing: surfaceID),
              let tree = project.tabList.trees.first(where: {
                  $0.layout.surfaces.contains { $0.id == surfaceID }
              }) else { return nil }
        return TileEndAction.resolve(
            panesInTab: tree.layout.surfaces.count,
            tabsInProject: project.tabList.trees.count,
            canHibernate: !project.isHome && !project.isScratch && !project.isHibernated)
    }

    /// The tile header's end-session button. Ending a session is closing its
    /// pane — the same rule the Sessions view follows — and a project's only
    /// pane cannot be closed, so there the project hibernates instead.
    ///
    /// Resolved again HERE rather than trusted from the button: a tab added or
    /// closed since the tile was drawn changes what the press should do.
    func endTileSession(surfaceID: UUID, slot: Int) {
        guard tileMode, let action = tileEndAction(for: surfaceID),
              let project = workspace.project(containing: surfaceID) else { return }
        let closing: [UUID]
        switch action {
        case .closePane:
            closing = [surfaceID]
        case .closeTab:
            closing = project.tabList.trees
                .first { $0.layout.surfaces.contains { $0.id == surfaceID } }?
                .layout.surfaces.map(\.id) ?? [surfaceID]
        case .hibernateProject:
            let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
            let quiet = panesHandingOffQuietly(panes, of: project, handoffs: .manual, reading: nil)
            closing = panes.filter { !quiet.contains($0) }
        }
        // One dialog, here, naming what is still running; the paths below are
        // told not to ask again.
        guard confirmClosingBusyPanes(closing, what: action.confirmationSubject) else { return }

        if action == .hibernateProject {
            // Detach FIRST: a pane attached to a tile is retained through
            // hibernation (`retainedSurfaceIDs`), so the tile would respawn a
            // fresh shell the moment its session ended.
            mutateActiveTileProfile { $0.detach(at: slot) }
            hibernateProject(project, confirmIfBusy: false)
            reseedTileFocusIfGone()
            return
        }
        // Confirmed above, in the user's own dialog.
        if let error = closePane(target: .pane(SessionPersistence.shortID(for: surfaceID)),
                                 wholeTab: action == .closeTab, force: true) {
            ZettyLog.lifecycle.log("tiles: end session failed: \(error)")
            return
        }
        // A closed pane leaves the tile on its TAB's next one. A closed tab
        // leaves a slot that would read as missing, with a Reattach button,
        // for something just ended on purpose — so it is emptied instead.
        guard action == .closeTab else { return }
        mutateActiveTileProfile { $0.detach(at: slot) }
        reseedTileFocusIfGone()
    }

    /// A tile's header dropped on another tile: the two trade places, and the
    /// layout keeps its shape. Focus follows the pane that was dragged, since
    /// that is the one in hand.
    func swapTileSlots(_ source: Int, _ target: Int) {
        guard tileMode else { return }
        let moved = tileGridView?.surfaceID(atSlot: source)
        mutateActiveTileProfile { $0.swapSlots(source, target) }
        if let moved { focusTile(moved) }
    }

    /// The header's Remove Split: detach the pane (it keeps running) and
    /// collapse the split in one press — what × then × on the emptied slot
    /// does in two. `TileProfile.close` drops the attachment with the leaf.
    func collapseTileSlot(at index: Int) {
        guard tileMode, (activeTileProfile?.capacity ?? 0) > 1 else { return }
        mutateActiveTileProfile { $0.close(at: index) }
        reseedTileFocusIfGone()
    }

    /// ⌘W and prefix `x` in tile mode.
    func detachFocusedTileSlot() {
        guard tileMode else { return }
        guard let index = focusedTileSlotIndex else { return }
        removeTileSlot(at: index)
    }

    /// Splits the focused slot — prefix `%` / `"`, which were dead keys here.
    func splitFocusedTileSlot(_ direction: SplitDirection) {
        guard tileMode, let index = focusedTileSlotIndex else { return }
        mutateActiveTileProfile { $0.split(at: index, direction: direction) }
    }

    /// The slot the focus ring is on, or the first empty one when nothing is
    /// focused — so splitting works in a view you have not typed into yet.
    private var focusedTileSlotIndex: Int? {
        tileFocusedSlot ?? tileResolution().indices.first
    }

    func beginRenameActiveTileView() {
        guard tileMode else { return }
        tabBarView?.beginRenameProgrammatically(at: activeTileViewIndex)
    }

    /// Queues every tiled pane that has no terminal view yet. Already-attached
    /// panes are untouched — only the missing ones cost anything.
    private func enqueueMissingTileSurfaces() {
        let missing = tileFocusableIDs
            .filter { !registry.hasTerminalView($0) && tileSpawnFailures[$0] == nil }
        for id in missing where !tileSpawnQueue.contains(id) {
            tileSpawnQueue.append(id)
        }
        if !tileSpawnQueue.isEmpty { startTileSpawnQueue() }
    }

    private func startTileSpawnQueue() {
        guard tileMode, tileSpawnTimer == nil, !tileSpawnQueue.isEmpty else { return }
        // Attach the first one immediately; the rest follow on the interval.
        attachNextTileSurface()
        guard !tileSpawnQueue.isEmpty else { return }
        tileSpawnTimer = Timer.scheduledTimer(
            withTimeInterval: Self.tileSpawnInterval, repeats: true
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.attachNextTileSurface() }
        }
    }

    private func stopTileSpawnQueue() {
        tileSpawnTimer?.invalidate()
        tileSpawnTimer = nil
        tileSpawnQueue = []
        tileSpawnFailures = [:]
    }

    /// Attaches one queued pane. `pair(for:)` creates the controller and the
    /// terminal VIEW; the grid then shows that view, and being put in a window
    /// is what makes libghostty create the surface and its pty. (A pair alone
    /// is not a pty — see `SurfaceRegistry.isLive`.) It is deliberately NOT
    /// `ensurePaneIsLive`: the grid is the one that shows the pane here, and
    /// spawning it elsewhere first would only be undone by the next refresh.
    private func attachNextTileSurface() {
        guard tileMode else { return stopTileSpawnQueue() }
        guard !tileSpawnQueue.isEmpty else {
            tileSpawnTimer?.invalidate()
            tileSpawnTimer = nil
            return
        }
        let id = tileSpawnQueue.removeFirst()
        guard tileFocusableIDs.contains(id) else { return }
        guard let surface = workspace.surface(with: id) else {
            tileSpawnFailures[id] = "pane is gone"
            refreshTileGrid()
            return
        }
        _ = registry.terminalView(for: surface)
        if !registry.hasTerminalView(id) {
            // The pair exists but is not an AppTerminalView, so no surface can
            // ever come of it. Say so rather than spinning on "attaching"
            // forever. Not `isLive`: the surface only exists once the grid has
            // shown the view, which is the refresh below.
            tileSpawnFailures[id] = "could not attach"
        }
        refreshTileGrid()
        ZettyLog.chrome.log("tiles: attached=\(id.uuidString.prefix(8)) "
            + "live=\(registry.isLive(id)) queued=\(tileSpawnQueue.count)")
    }

    private var sessionsDrawerVisible = false
    /// Flips `zetty-sessions-view` and moves the view; AppDelegate owns both.
    var onToggleSessionsMode: (() -> Void)?

    /// The tile manager's content, for either host. The controller keeps a
    /// weak reference so every library change reloads it; only one host exists
    /// at a time, because switching form tears the other down.
    func makeTileManagerView(mode: SessionsViewMode) -> TileManagerView {
        let manager = TileManagerView(
            mode: mode,
            rows: { [weak self] in self?.tileManagerRows ?? [] },
            onOpen: { [weak self] id in self?.openTileProfile(id) },
            onRename: { [weak self] id, name in try self?.renameTileProfile(id: id, to: name) },
            onDuplicate: { [weak self] id in try self?.duplicateTileProfile(id: id).id },
            onDelete: { [weak self] id in self?.deleteTileProfile(id: id) },
            onNew: { [weak self] in self?.newTileViewFromManager() },
            onToggleMode: { [weak self] in self?.onToggleTileManagerMode?() },
            onClose: mode == .drawer
                ? { [weak self] in self?.setTileManagerDrawer(visible: false) }
                : nil)
        tileManagerView = manager
        return manager
    }

    /// The docked tile manager, when `zetty-tile-manager-view = drawer`. Held so
    /// `rebuildSurfaceNodeView` re-slots the same instance.
    private var tileManagerDrawer: TileManagerView?
    /// Flips `zetty-tile-manager-view` and moves the view; AppDelegate owns both.
    var onToggleTileManagerMode: (() -> Void)?

    var isTileManagerDrawerVisible: Bool { tileManagerDrawer != nil }

    /// Shows or hides the docked tile manager. It and the Sessions drawer
    /// share the strip above the status bar and are never open together: each
    /// takes up to 45% of the window, and two would leave no terminal.
    func setTileManagerDrawer(visible: Bool) {
        guard isTileManagerDrawerVisible != visible else { return }
        if visible {
            if sessionsDrawerVisible {
                setSessionsDrawer(visible: false)
                refreshStatusBarSessions()
            }
            tileManagerDrawer = makeTileManagerView(mode: .drawer)
        } else {
            tileManagerDrawer?.removeFromSuperview()
            tileManagerDrawer = nil
        }
        rebuildSurfaceNodeView()
    }

    /// Builds a Sessions view wired to this controller's data and actions.
    /// Both hosts use it, so the drawer and the window cannot diverge.
    func makeSessionsView(mode: SessionsViewMode) -> SessionsView {
        SessionsView(
            mode: mode,
            sampler: sessionSampler,
            groupsProvider: { [weak self] in self?.taskGroups() ?? [] },
            footprintProvider: { ProcessFootprint.current() },
            onReveal: { [weak self] row in self?.revealPane(row) },
            onInterrupt: { [weak self] row in self?.interruptSession(row) },
            onKill: { [weak self] row in self?.killSession(row) },
            onProjectAction: { [weak self] id in self?.performSessionsProjectAction(id) },
            onToggleMode: { [weak self] in self?.onToggleSessionsMode?() },
            onClose: { [weak self] in
                self?.setSessionsDrawer(visible: false)
                self?.refreshStatusBarSessions()
            }
        )
    }

    /// Shows or hides the docked Sessions drawer.
    func setSessionsDrawer(visible: Bool) {
        guard sessionsDrawerVisible != visible else { return }
        sessionsDrawerVisible = visible
        // The tile manager's drawer shares the strip — see setTileManagerDrawer.
        if visible, tileManagerDrawer != nil {
            tileManagerDrawer?.removeFromSuperview()
            tileManagerDrawer = nil
        }
        if visible {
            let view = sessionsDrawer ?? makeSessionsView(mode: .drawer)
            view.onTick = { [weak self] in self?.refreshStatusBarSessions() }
            sessionsDrawer = view
            view.setActive(true)
        } else {
            sessionsDrawer?.setActive(false)
            sessionsDrawer?.removeFromSuperview()
            sessionsDrawer = nil
        }
        rebuildSurfaceNodeView()
    }

    var isSessionsDrawerVisible: Bool { sessionsDrawerVisible }

    /// Repaints the status bar's Sessions pill. Called when the view opens,
    /// closes or changes form, and on each sampler tick so the load dot tracks
    /// the busiest session.
    func refreshStatusBarSessions() {
        statusBarView?.setSessions(open: sessionsDrawerVisible || sessionsWindowOpen,
                                   peakCPU: sessionsDrawer?.peakCPU ?? detachedPeakCPU?())
    }

    /// Supplied by AppDelegate, which owns the detached window.
    var sessionsWindowOpen = false
    var detachedPeakCPU: (() -> Double?)?

    /// Raised by the palette and the Window menu; AppDelegate owns the window.
    var onShowTaskManager: (() -> Void)?
    /// Opens the tile manager window (AppDelegate owns it, like Sessions).
    var onShowTileManager: (() -> Void)?

    /// The task manager's rows, assembled here because everything they need is
    /// private or main-only: `location(ofSurface:)`, the workspace, and the
    /// sampler's cache. The window is a renderer and reaches for none of it.
    /// "Project / Tab" for a pane — the label both the Sessions table and the
    /// tile grid show. One implementation, so the two cannot disagree.
    func paneLabel(for surfaceID: UUID) -> String? {
        guard let found = location(ofSurface: surfaceID),
              workspace.projects.indices.contains(found.projectIndex) else { return nil }
        let project = workspace.projects[found.projectIndex]
        guard project.tabList.trees.indices.contains(found.tabIndex) else { return nil }
        let tab = tabDisplayTitle(for: project.tabList.trees[found.tabIndex],
                                  at: found.tabIndex)
        return "\(project.name) / \(tab)"
    }

    func taskRows() -> [TaskRow] {
        var labels: [UUID: String] = [:]
        for id in sessionOwnerSurfaceIDs {
            labels[id] = paneLabel(for: id)
        }

        // `foregroundBySurface` is keyed by surface id; TaskInventory keys by
        // session name, so translate rather than probing a second time.
        var running: [String: String] = [:]
        for (id, command) in foregroundBySurface {
            running[SessionPersistence.sessionName(for: id)] = command
        }

        return TaskInventory.rows(sessions: lastSessionPIDs,
                                  owned: sessionOwnerSurfaceIDs,
                                  paneLabels: labels,
                                  running: running,
                                  loads: sessionSampler.loads)
    }

    /// The task manager's rows grouped under their projects, in sidebar order.
    func taskGroups() -> [TaskGroup] {
        let projects = workspace.projects.map { project in
            TaskProjectRef(
                id: project.id, name: project.name,
                surfaceIDs: Set(project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }),
                canHibernate: !project.isHome && !project.isScratch,
                isHibernated: project.isHibernated)
        }
        return TaskInventory.groups(rows: taskRows(), projects: projects)
    }

    /// The Sessions view's per-project moon. The action is resolved AGAIN on
    /// the click rather than read from the button, which was drawn up to a
    /// sampler tick ago.
    func performSessionsProjectAction(_ id: UUID) {
        guard let project = workspace.projects.first(where: { $0.id == id }),
              let group = taskGroups().first(where: { $0.owner == .project(id) }),
              group.action == .hibernate else { return }
        hibernateProject(project)     // asks first if busy
    }

    /// Focuses the pane a session belongs to, so triage can start by looking
    /// at the thing rather than by acting on it.
    func revealPane(_ row: TaskRow) {
        guard let id = row.surfaceID, let found = location(ofSurface: id) else { return }
        // The same reveal the CLI's `focus` verb uses: project, tab, then the
        // pane itself, with first responder moved so it is genuinely focused.
        // With the grid up that means the pane's TILE (attaching its tab when
        // the view lacks it) — `focusPane(at:)` would select the project
        // behind the grid, which changes nothing on screen.
        if tileMode {
            focusPaneInTiles(at: found)
        } else {
            focusPane(at: found)
        }
        view.window?.makeKeyAndOrderFront(nil)
    }

    /// Ctrl-C for a session, by whichever route cannot misfire.
    ///
    /// A live pane gets ETX written into its pty: that is exactly what Ctrl-C
    /// does, it respects the shell's job control, and it SIGNALS NOTHING, so it
    /// cannot reach the wrong process. Only a pane with no pty — never viewed,
    /// hibernated, or an orphan — falls back to signalling.
    func interruptSession(_ row: TaskRow) {
        if let id = row.surfaceID, registry.isLive(id),
           let surface = workspace.surface(with: id) {
            _ = registry.sendText("\u{03}", to: surface)
            return
        }
        signalForegroundGroup(ofSession: row.session, signal: SIGINT)
    }

    /// SIGINT to a session's foreground process group, re-resolved first.
    ///
    /// The pid in the row was sampled up to three seconds ago and may have been
    /// reused since, so nothing here trusts it. Every step bails rather than
    /// guessing: refusing to act is always correct, signalling the wrong group
    /// is not.
    private func signalForegroundGroup(ofSession session: String, signal: Int32) {
        // A server pane's pid comes from its holder: no zmx needed.
        let zmx = ZmxRunner.locate()
        DispatchQueue.global(qos: .userInitiated).async {
            let pids = ZmxRunner.sessionPIDs(zmxPath: zmx)
            guard let rootPID = pids[session],
                  let ps = ZmxRunner.psSnapshot() else { return }
            let table = ProcessTable(psOutput: ps)
            guard let root = table.samples[rootPID],
                  !root.tty.isEmpty, root.tty != "??" else { return }
            // The foreground group on the session's own TTY — the same rule
            // `ForegroundProcess` uses to decide what a pane is running.
            let foreground = table.samples.values.filter {
                $0.tty == root.tty && $0.stat.contains("+")
            }
            guard let leader = foreground.first(where: { $0.pid == $0.pgid }),
                  leader.pgid > 0 else { return }
            _ = kill(-leader.pgid, signal)
        }
    }

    /// For an owned row this CLOSES THE PANE rather than killing the session.
    ///
    /// Killing the session directly leaves the pane attached to a corpse that
    /// nothing respawns, because the model still owns the surface — and it
    /// would create a second path for session lifetime when the rule is that
    /// lifetime follows model ownership, with reconcileSessions sweeping the
    /// rest. An orphan has no pane, so it is killed directly.
    func killSession(_ row: TaskRow) {
        guard let id = row.surfaceID else {
            guard let zmx = ZmxRunner.locate() else { return }
            ZmxRunner.kill(sessions: [row.session], zmxPath: zmx)
            return
        }
        // `confirmIfBusy: false` because the task manager already confirmed,
        // naming the pane; a second dialog for one click is noise.
        closePane(surfaceID: id, confirmIfBusy: false)
    }

    /// Title shared by the tab bar, sidebar tab rows, and hidden-window menu.
    private func tabDisplayTitle(for tree: PaneTree, at index: Int) -> String {
        let focusedSurface = tree.focusedSurface
        // The persisted folder (kept current by title events and the 3 s
        // poll), not `currentDirectory(for:)`: this runs for every tab on
        // every chrome refresh, and that reads the cwd file.
        let workingDir = focusedSurface?.currentDirectory
            ?? focusedSurface.flatMap { registry.workingDirectory(for: $0) }
            ?? focusedSurface?.workingDir
        let icon = agentIcon(for: focusedSurface)
        return TabTitle.display(
            manualTitle: tree.manualTitle,
            agentName: icon == nil ? agentDisplayName(for: focusedSurface) : nil,
            focusedSurfaceTitle: displayTitle(for: focusedSurface),
            workingDir: workingDir,
            index: index
        )
    }

    /// Current awake workspace destinations for the menu-bar handoff. Built on
    /// demand because the control CLI can change projects and tabs while the
    /// main window is hidden.
    func menuBarSnapshot() -> [MenuBarProjectSnapshot] {
        workspace.projects.enumerated().compactMap { projectIndex, project -> MenuBarProjectSnapshot? in
            guard !project.isHibernated else { return nil }
            let isActiveProject = projectIndex == workspace.activeIndex
            let tabs = project.tabList.trees.enumerated().map { tabIndex, tree in
                let status = tree.focusedSurface.flatMap { displayedStatus(for: $0.id) }
                return MenuBarTabSnapshot(
                    index: tabIndex,
                    title: tabDisplayTitle(for: tree, at: tabIndex),
                    status: status,
                    isActive: isActiveProject && tabIndex == project.tabList.activeIndex
                )
            }
            let status = tabs.compactMap(\.status).max {
                Self.severity($0) < Self.severity($1)
            }
            return MenuBarProjectSnapshot(
                id: project.id,
                title: project.name,
                tabs: tabs,
                status: status,
                isActive: isActiveProject
            )
        }
    }

    /// Syncs the tab bar UI state with the active project's TabList.
    ///
    /// For each tab, computes its display title via `TabTitle.display` using:
    /// - the tab's manual title (if set),
    /// - the live terminal title of the tab's focused surface (from the registry),
    /// - the live working directory of that surface (registry first, then the
    ///   static `Surface.workingDir` as a fallback),
    /// - and a positional fallback ("Tab N").
    func refreshTabBar() {
        // Another Mac's tabs: titles and selection only.
        tabBarView?.isReadOnly = shownRemoteProject != nil
        if let remote = shownRemoteProject {
            tabBarView?.update(titles: remote.tabTitles, selectedIndex: remote.selectedTabIndex)
            refreshStatusBar()
            return
        }
        // The strip shows tile views while the grid is up. `alwaysShowClose`
        // because a single view still wants closing — unlike a lone tab.
        if tileMode {
            tabBarView?.update(titles: openTileViews.map(\.name),
                               icons: [],
                               accountColorIDs: [],
                               selectedIndex: activeTileViewIndex,
                               alwaysShowClose: true)
            return
        }
        let tabList = workspace.activeTabList
        var icons: [NSImage?] = []
        var accountColorIDs: [String?] = []
        let accounts = accountsProvider?() ?? []
        let titles: [String] = tabList.trees.indices.map { idx in
            let tree = tabList.trees[idx]
            icons.append(agentIcon(for: tree.focusedSurface))
            // Only non-default accounts get a dot — it marks the exception.
            accountColorIDs.append(tree.focusedSurface.flatMap { surface in
                effectiveAccountID(for: surface).flatMap { id in
                    accounts.first { $0.id == id }?.colorID
                }
            })
            return tabDisplayTitle(for: tree, at: idx)
        }
        // Scratch terminals are disposable: every tab is closable (closing the
        // last one closes the scratch project), so always show the × there.
        tabBarView?.update(titles: titles, icons: icons, accountColorIDs: accountColorIDs,
                           selectedIndex: tabList.activeIndex,
                           alwaysShowClose: workspace.activeProject.isScratch)
        // The status bar tracks the same focused-pane / active-tab state.
        refreshStatusBar()
    }

    /// Syncs the sidebar UI state with the workspace.
    func refreshSidebar() {
        let sidebarAccounts = accountsProvider?() ?? []
        var sidebarProjects: [SidebarProject] = workspace.projects.map { project in
            let trees = project.tabList.trees
            // Agent status per tab (from the tab's focused surface).
            let statuses: [AgentStatus?] = trees.map { tree in
                tree.focusedSurface.flatMap { displayedStatus(for: $0.id) }
            }
            let rollup = statuses.compactMap { $0 }.max { Self.severity($0) < Self.severity($1) }

            // Only provide tab titles when there are 2+ tabs (single-tab projects are plain rows).
            let tabTitles: [String]
            let tabStatuses: [AgentStatus?]
            var tabIcons: [NSImage?] = []
            if trees.count >= 2 {
                tabTitles = trees.indices.map { idx in
                    let tree = trees[idx]
                    // Same rule as the tab bar: a logo replaces the name prefix.
                    let icon = agentIcon(for: tree.focusedSurface)
                    tabIcons.append(icon)
                    return tabDisplayTitle(for: tree, at: idx)
                }
                tabStatuses = statuses
            } else {
                tabTitles = []
                tabStatuses = []
            }
            // Single-tab projects carry their pane's tool logo on the row
            // itself (there are no tab child rows to show it on).
            let projectIcon = trees.count == 1 ? agentIcon(for: trees[0].focusedSurface) : nil
            let identity = projectIdentity?(project)
            // The project's DEFAULT account — what a new pane here would get.
            let projectAccount = projectAccountProvider?(project).flatMap { id in
                sidebarAccounts.first { $0.id == id }
            }
            return SidebarProject(
                name: project.name,
                tabTitles: tabTitles,
                tabStatuses: tabStatuses,
                tabIcons: tabIcons,
                icon: projectIcon,
                status: rollup,
                projectColor: identity?.color,
                customGlyph: identity?.glyph,
                isHibernated: project.isHibernated,
                isWritingHandoffs: hibernationsInProgress[project.id] != nil,
                handoffFailed: handoffFailures[project.id] != nil,
                isScratch: project.isScratch,
                isHome: project.isHome,
                isClone: project.cloneSource != nil,
                cloneSourceIndex: project.cloneSource.flatMap { src in
                    workspace.projects.firstIndex { $0.rootPath == src && $0.cloneSource == nil }
                },
                isPendingClone: false,
                spaceID: project.spaceID,
                spaceName: project.spaceID.flatMap { id in
                    workspace.spaces.first { $0.id == id }?.name
                },
                accountColor: ZTheme.projectColor(id: projectAccount?.colorID),
                accountName: projectAccount?.name,
                tabAccountColors: trees.count >= 2 ? trees.map { tree in
                    tree.focusedSurface.flatMap { surface in
                        effectiveAccountID(for: surface).flatMap { id in
                            sidebarAccounts.first { $0.id == id }
                        }
                    }.flatMap { ZTheme.projectColor(id: $0.colorID) }
                } : [],
                moveTag: ProjectMove.rowTag(project.moved, movingTo: projectsMoving[project.id]),
                moveTooltip: project.moved.flatMap { mark in
                    mark.state == .moved ? Self.movedWarning(mark) : nil
                },
                canResumeMove: project.moved.map { $0.state != .moved } ?? false
            )
        }
        // Splice in "Cloning…" placeholder rows: each nests under its source via
        // cloneSourceIndex (falls back to a standalone row when the source isn't
        // a visible top-level project, same as an orphan clone).
        for pending in pendingClones {
            let sourceIndex = workspace.projects.firstIndex {
                $0.rootPath == pending.sourceRootPath && $0.cloneSource == nil
            }
            sidebarProjects.append(SidebarProject(
                name: pending.displayName,
                tabTitles: [], tabStatuses: [], tabIcons: [],
                icon: nil, status: nil, projectColor: nil, customGlyph: nil,
                isHibernated: false, isWritingHandoffs: false, handoffFailed: false,
                isScratch: false, isHome: false,
                isClone: true, cloneSourceIndex: sourceIndex, isPendingClone: true,
                spaceID: nil, spaceName: nil,
                accountColor: nil, accountName: nil, tabAccountColors: []
            ))
        }
        // Identity + appearance only — counts are NOT computed here. They must
        // reflect the sidebar's own (possibly filtered) view of the member
        // list, which only SidebarView.rebuildOutline() has; carrying a second,
        // unfiltered count on SidebarSpace is what let a Space header show
        // stale numbers under a filter.
        let sidebarSpaces: [SidebarSpace] = workspace.spaces.map { space in
            SidebarSpace(
                id: space.id,
                name: space.name,
                color: ZTheme.projectColor(id: space.colorID),
                glyph: space.glyph,
                isCollapsed: space.isCollapsed
            )
        }
        sidebarView?.moveTargets = ProjectMove.moveMenu(remoteMachines)
        sidebarView?.update(
            projects: sidebarProjects,
            spaces: sidebarSpaces,
            machines: sidebarMachines(),
            activeProject: workspace.activeIndex,
            activeTab: workspace.activeTabList.activeIndex,
            activeRemote: shownRemoteProject.flatMap { remote in
                remote.machine.flatMap { machine in remote.projectID.map { (machine.stableID, $0) } }
            }
        )
        refreshActive()
        publishSnapshotIfChanged()
    }

    // MARK: - Active section

    /// Picks and orders the sidebar's Active rows.
    private let activeSessions = ActiveSessions()

    /// Feeds every agent session — each pane of each awake project here, and
    /// each online Mac's snapshot — to `activeSessions`, and shows its rows.
    /// Rides `refreshSidebar`, so it is coalesced like the rest of the chrome.
    private func refreshActive() {
        guard let sidebarView else { return }
        var sessions: [ActiveSession] = []
        for project in workspace.projects where !project.isHibernated {
            for (tabIndex, tree) in project.tabList.trees.enumerated() {
                var tabTitle: String?   // only worked out for a tab with an agent
                for surface in tree.layout.surfaces {
                    guard let status = displayedStatus(for: surface.id) else { continue }
                    let title = tabTitle ?? tabDisplayTitle(for: tree, at: tabIndex)
                    tabTitle = title
                    sessions.append(ActiveSession(
                        id: surface.id.uuidString, status: status, machine: nil,
                        project: project.name, tool: agentIdentity(for: surface), tabTitle: title,
                        target: .local(projectID: project.id, tabIndex: tabIndex, surfaceID: surface.id)))
                }
            }
        }
        // An offline Mac's snapshot is stale, and its rows already drop their dots.
        for machine in remoteMachines where machine.state == .online {
            guard let snapshot = machine.workspace else { continue }
            sessions += ActiveSessions.remoteSessions(machineID: machine.stableID,
                                                      machineName: machine.name, snapshot: snapshot)
        }
        sidebarView.updateActive(activeSessions.update(sessions, now: Date()))
    }

    /// An Active row was clicked: a local one shows its project, tab and pane;
    /// another Mac's opens that project, on that tab.
    private func selectActiveSession(_ target: ActiveSession.Target) {
        switch target {
        case .local(_, _, let surfaceID):
            guard let location = location(ofSurface: surfaceID) else { return }
            if !focusAttachedTile(projectIndex: location.projectIndex, tabIndex: location.tabIndex) {
                leaveTileModeForSidebarClick()
                selectProject(at: location.projectIndex, tabIndex: location.tabIndex)
                focusPane(at: location)
            }
        case .remote(let machineID, let projectID, let tabIndex, _):
            leaveTileModeForSidebarClick()
            // A Mac that left the list since the row was drawn shows nothing,
            // and the tab must not change on whatever remote project is up.
            guard showRemoteProject(machineID: machineID, projectID: projectID) else { break }
            // The remote view selects tabs, not panes, so the pane is left to
            // the user.
            remoteProject?.selectTab(at: tabIndex)
            refreshTabBar()
        }
        closeSidebarDrawer()
    }

    /// Stores the other Macs and refreshes the sidebar on the coalesced path:
    /// a remote feed can tick as fast as a local title.
    func setRemoteMachines(_ machines: [RemoteMachine]) {
        guard machines != remoteMachines else { return }
        remoteMachines = machines
        if let remote = shownRemoteProject, let id = remote.machine?.stableID {
            if let machine = machines.first(where: { $0.stableID == id }) {
                remote.update(machine)
            } else {
                leaveRemoteProject()
            }
        }
        // After leaving, so a project whose Mac just went is freed too.
        remoteProject?.noteMachines(machines)
        setNeedsChromeRefresh(sidebar: true)
    }

    /// One sidebar group per other Mac: its summary and its projects, awake
    /// first, then hibernated ones (dimmed, so they can be woken; phase 4).
    private func sidebarMachines() -> [SidebarMachine] {
        let now = Date()
        return remoteMachines.map { machine in
            let all = machine.workspace?.projects ?? []
            let ordered = all.filter { !$0.hibernated } + all.filter(\.hibernated)
            let projects = ordered.map { project in
                let statuses = project.tabs.flatMap(\.panes).compactMap { $0.agentStatus.flatMap(AgentStatus.init(rawValue:)) }
                return SidebarProject(
                    name: project.name,
                    tabTitles: [], tabStatuses: [], tabIcons: [], icon: nil,
                    status: statuses.max { Self.severity($0) < Self.severity($1) },
                    projectColor: Self.remoteProjectColor(id: project.id ?? project.name),
                    customGlyph: nil, isHibernated: project.hibernated, isWritingHandoffs: false, handoffFailed: false,
                    isScratch: false, isHome: false, isClone: false, cloneSourceIndex: nil,
                    isPendingClone: false, spaceID: nil, spaceName: nil,
                    accountColor: nil, accountName: nil, tabAccountColors: [])
            }
            let ids = ordered.map { $0.id ?? $0.name }
            return SidebarMachine(id: machine.stableID, name: machine.name,
                                  summary: RemoteMachineSummary.text(for: machine, now: now),
                                  online: machine.state == .online, projects: projects, projectIDs: ids)
        }
    }

    /// A palette color picked from the project's id, so a remote project keeps
    /// the same color across launches (snapshots carry no colors yet). FNV-1a,
    /// because `hashValue` is reseeded every launch.
    private static func remoteProjectColor(id: String) -> NSColor? {
        let palette = ZTheme.projectPalette
        guard !palette.isEmpty else { return nil }
        let hash = id.utf8.reduce(UInt64(14_695_981_039_346_656_037)) { ($0 ^ UInt64($1)) &* 1_099_511_628_211 }
        return ZTheme.projectColor(id: palette[Int(hash % UInt64(palette.count))].id)
    }

    /// Hands the workspace to the remote server when it changed. Runs with
    /// every sidebar refresh, paced by `snapshotThrottle`: a running agent
    /// refreshes the sidebar ~10 times a second, and the snapshot (a file
    /// read per pane) is built only when one is actually sent.
    private func publishSnapshotIfChanged() {
        guard onSnapshotChanged != nil else { return }
        switch snapshotThrottle.offer(at: Date()) {
        case .sendNow:
            sendSnapshotIfChanged()
        case .sendAfter(let delay):
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                guard let self else { return }
                self.snapshotThrottle.sent(at: Date())
                self.sendSnapshotIfChanged()
            }
        case .alreadyPending:
            break
        }
    }

    private func sendSnapshotIfChanged() {
        guard let onSnapshotChanged else { return }
        let snapshot = statusSnapshot()
        guard snapshot != lastPublishedSnapshot else { return }
        lastPublishedSnapshot = snapshot
        onSnapshotChanged(snapshot)
    }

    /// Severity ranking for rolling up multiple tab statuses to a project glyph.
    private static func severity(_ status: AgentStatus) -> Int {
        switch status {
        case .needsAttention: return 4
        case .errored:        return 3
        case .running:        return 2
        case .idle:           return 1
        }
    }

    // MARK: - Add Project via NSOpenPanel

    private var addProjectGitCheckbox: NSButton?

    /// Presents a directory picker to choose — or, via macOS's built-in New
    /// Folder button, create — a folder, then adds it as a project. A single
    /// "Initialize git repository" checkbox git-inits the chosen folder. This is
    /// the one unified entry point (sidebar "+", ⌘O, ⇧⌘N, palette all land here).
    ///
    /// While the grid is up the new project is attached into it instead
    /// (`TilePlacement`: the first hole, else a split of the focused tile) —
    /// activating it would switch the project BEHIND the grid, invisibly.
    /// Tile mode is read when the folder is CHOSEN, not when the panel opened.
    @objc func addProject(_ sender: Any?) {
        // A picker left open would point at a slot the add may split away.
        if isTileAttachPickerOpen { dismissTileAttachPicker() }
        presentAddProjectPanel(tileTarget: .placed)
    }

    /// The panel, routed when the folder is CHOSEN: into the grid at
    /// `tileTarget` while it is up, otherwise the ordinary add. If the grid
    /// closed while the panel was up the folder was still chosen, so it is
    /// added the ordinary way rather than dropped.
    private func presentAddProjectPanel(tileTarget: TileTarget) {
        presentAddProjectPanel { [weak self] url in
            guard let self else { return }
            if self.tileMode {
                self.addProjectToTile(url, target: tileTarget)
            } else {
                self.addProjectFromURL(url)
            }
        }
    }

    /// The panel itself. `onChosen` receives the folder after any git-init, so
    /// every caller — the ordinary add and the tile paths — shares one panel.
    private func presentAddProjectPanel(onChosen: @escaping (URL) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = "Add Project"
        panel.message = "Choose or create a folder to add as a project"

        // Accessory: a single "Initialize git repository" checkbox.
        let accessory = NSView(frame: NSRect(x: 0, y: 0, width: 420, height: 32))
        let gitCheck = NSButton(checkboxWithTitle: "Initialize git repository", target: nil, action: nil)
        gitCheck.state = .off
        gitCheck.contentTintColor = ZTheme.current.fg2Color
        gitCheck.translatesAutoresizingMaskIntoConstraints = false
        accessory.addSubview(gitCheck)
        NSLayoutConstraint.activate([
            gitCheck.leadingAnchor.constraint(equalTo: accessory.leadingAnchor, constant: 16),
            gitCheck.centerYAnchor.constraint(equalTo: accessory.centerYAnchor),
        ])
        panel.accessoryView = accessory
        panel.isAccessoryViewDisclosed = true
        addProjectGitCheckbox = gitCheck

        let finish: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self else { return }
            defer { self.addProjectGitCheckbox = nil }
            guard response == .OK, let url = panel.url else { return }
            if gitCheck.state == .on { self.gitInitIfNeeded(atPath: url.path) }
            onChosen(url)
        }

        if let window = view.window {
            panel.beginSheetModal(for: window, completionHandler: finish)
        } else {
            finish(panel.runModal())
        }
    }

    /// Adds the directory as a project and returns it. `activate` (default true)
    /// switches to the new project and focuses its pane; pass false to add it in
    /// the background without disturbing the current view (its pane spawns lazily
    /// when the project is later opened).
    @discardableResult
    private func addProjectFromURL(_ url: URL, name: String? = nil, activate: Bool = true) -> ProjectRuntime {
        insertProject(url, name: name, activate: activate).project
    }

    /// `addProjectFromURL`, also reporting whether a layout template replaced
    /// the default seed. Adding into a tile needs to know: a template already
    /// declares what its panes run, so the agent chooser is skipped.
    private func insertProject(_ url: URL, name: String?, activate: Bool)
        -> (project: ProjectRuntime, usedTemplate: Bool) {
        let project = workspace.addProject(
            name: name ?? url.lastPathComponent, rootPath: url.path, makeActive: activate)
        // A resolved layout template replaces the default single-pane seed
        // (fresh project → nothing to confirm-discard).
        var usedTemplate = false
        if let resolved = layoutTemplateProvider?(project),
           let built = resolved.layout.template.tabList(rootPath: project.rootPath) {
            project.tabList.replaceTrees(from: built.tabList)
            queueTemplateCommands(built.commands, from: resolved, for: project)
            usedTemplate = true
        }
        stampAccounts(in: project)
        refreshTabBar()
        refreshSidebar()
        if activate {
            onActiveProjectChanged?()
            rebuildSurfaceNodeView()   // spawns the pane + autosaves
            if let focused = focusedTerminalView() {
                view.window?.makeFirstResponder(focused)
            }
        } else {
            onWorkspaceDidChange?()     // persist the added project
        }
        return (project, usedTemplate)
    }

    /// Interactive entry (⌃⌘N / palette / menu): always switches to the new
    /// scratch terminal. Scratch projects live only in the Scratch sidebar
    /// section and are never persisted.
    /// With the server on, zettyd makes the pane, asked off main.
    @objc func newScratchTerminal(_ sender: Any? = nil) {
        guard let make = makeServerScratch else {
            _ = newScratchTerminal(focus: true)
            return
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let made = make()
            DispatchQueue.main.async { [weak self] in _ = self?.newScratchTerminal(focus: true, onServer: made) }
        }
    }

    /// Creates a project-less, ephemeral scratch terminal rooted at home. When
    /// `focus` is true it becomes active and spawns immediately — or, with the
    /// tile grid up, takes the focused tile; when false it is added to the
    /// Scratch section without stealing the current view and spawned in the
    /// background. Returns the new pane's short id.
    ///
    /// `accountID` + `startupCommand` are how an account signs in: a throwaway
    /// pane carrying that account's environment, running its login command.
    /// Scratch is the right host — never persisted, and its zmx session is
    /// killed on close AND on quit, so no session captures the login
    /// environment and outlives the pane.
    ///
    /// `onServer` is a pane zettyd made for this app (`makeServerScratch`):
    /// the pane attaches to it, and it ends when closed, or once the app has
    /// been gone a while.
    @discardableResult
    func newScratchTerminal(focus: Bool, accountID: String? = nil, startupCommand: String? = nil,
                            onServer: (project: UUID, pane: UUID)? = nil) -> String {
        // With the grid up, focusing it means giving it the focused tile —
        // tile mode never changes the active project, and a scratch made
        // active behind the grid was only ever an invisible view: its pane
        // had no terminal, and every `send` to it failed.
        let intoTile = focus && tileMode
        let project = workspace.addScratchProject(makeActive: focus && !intoTile, onServer: onServer)
        // Before the rebuild below — the surface environment is read once, when
        // the pane spawns. A scratch pane has no project default to inherit
        // (`projectAccountProvider` refuses scratch), so this is @default unless
        // a sign-in supplied one.
        if let surface = project.tabList.activeTree.layout.surfaces.first {
            project.tabList.updateSurface(surface.id) {
                $0.accountID = accountID ?? AgentAccountSupport.defaultID
            }
            if let startupCommand { pendingStartupCommands[surface.id] = startupCommand }
        }
        refreshTabBar()
        refreshSidebar()
        if intoTile {
            onWorkspaceDidChange?()
            if let surface = project.tabList.activeTree.layout.surfaces.first,
               let location = location(ofSurface: surface.id) {
                focusPaneInTiles(at: location)   // attaches, focuses, spawns
            }
        } else if focus {
            onActiveProjectChanged?()
            rebuildSurfaceNodeView()   // spawns the pane
            if let focused = focusedTerminalView() {
                view.window?.makeFirstResponder(focused)
            }
        } else {
            onWorkspaceDidChange?()     // persist without switching
            if let index = workspace.projects.firstIndex(where: { $0.id == project.id }) {
                spawnPanesInBackground(ofProjectAt: index)
            }
        }
        let surface = project.tabList.activeTree.focusedSurface
            ?? project.tabList.activeTree.layout.surfaces[0]
        return SessionPersistence.shortID(for: surface.id)
    }

    /// Closes and clears every scratch terminal at once (palette / CLI), killing
    /// their shells and returning focus to the first project. No-op when
    /// there are no scratch terminals.
    @objc func closeAllScratchTerminals(_ sender: Any? = nil) {
        let surfaces = scratchSurfaceIDs
        guard !surfaces.isEmpty else { return }
        guard confirmClosingBusyPanes(surfaces, what: "scratch terminals") else { return }
        removeAllScratchTerminals(surfaces)
    }

    /// CLI `scratch-clear`: never a dialog. Busy scratch terminals are refused
    /// unless `force`. Returns an error message, or nil once cleared.
    func clearScratchTerminals(force: Bool) -> String? {
        let surfaces = scratchSurfaceIDs
        guard !surfaces.isEmpty else { return nil }
        if let refusal = cliRefusal(closing: surfaces, force: force) { return refusal }
        removeAllScratchTerminals(surfaces)
        return nil
    }

    private var scratchSurfaceIDs: [UUID] {
        workspace.projects.filter(\.isScratch)
            .flatMap { $0.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) } }
    }

    private func removeAllScratchTerminals(_ surfaces: [UUID]) {
        workspace.removeScratchProjects()
        detachDeadScratchTileSlots()
        onActiveProjectChanged?()
        onSurfacesClosed?(surfaces)   // kill sessions + drop cwd files
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        onWorkspaceDidChange?()
        // Under the grid the keyboard belongs to the focused tile, which the
        // rebuild already claims; the active tab's pane is not on screen.
        if !tileMode, let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// Runs `git init` on `path` unless it is already a git repository. A failed
    /// init is surfaced as a non-blocking warning — the project is still added.
    private func gitInitIfNeeded(atPath path: String) {
        let gitDir = (path as NSString).appendingPathComponent(".git")
        guard !FileManager.default.fileExists(atPath: gitDir) else { return }
        if let message = runGitInit(atPath: path) {
            presentNotice(title: "Project added, but git init failed",
                          detail: "\(message)\n\nThe folder is a project either way — it"
                              + " just isn't a git repository yet.")
        }
    }

    /// A post-hoc notice: the operation finished, but something about it needs
    /// saying. The title carries the outcome — callers must NOT restate it in
    /// `detail`, and must not reuse one title for unrelated operations (this
    /// said "Project added" for clone failures until it was caught).
    private func presentNotice(title: String, detail: String,
                               style: NSAlert.Style = .warning) {
        let alert = NSAlert()
        alert.alertStyle = style
        alert.messageText = title
        alert.informativeText = detail
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    // MARK: - Remove Project

    /// Removes the active project after confirmation.  Menu: Project → Remove Project…
    @objc func removeProject(_ sender: Any?) {
        guard !isShowingRemoteProject else { NSSound.beep(); return }
        confirmRemoveProject(at: workspace.activeIndex)
    }

    /// Asks for confirmation, then removes the project at `index`, closing all
    /// of its tabs/panes (which ends their zmx sessions).  The last remaining
    /// project can't be removed.
    private func confirmRemoveProject(at index: Int) {
        guard workspace.projects.count > 1,
              workspace.projects.indices.contains(index) else { return }
        if workspace.projects[index].cloneSource != nil {
            return confirmRemoveClone(at: index)
        }
        let project = workspace.projects[index]
        let tabCount = project.tabList.trees.count

        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Remove project “\(project.name)”?"
        alert.informativeText = "This closes its \(tabCount) tab\(tabCount == 1 ? "" : "s")"
            + " and ends their sessions. The directory on disk is not affected."
        alert.addButton(withTitle: "Remove").hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel")

        // Re-resolve by identity on confirm — indices can shift while the
        // sheet is up (e.g. a CLI-driven workspace change).
        let projectID = project.id
        let confirm: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .alertFirstButtonReturn, let self,
                  let current = self.workspace.projects.firstIndex(where: { $0.id == projectID })
            else { return }
            self.performRemoveProject(at: current)
        }
        if let window = view.window {
            alert.beginSheetModal(for: window, completionHandler: confirm)
        } else {
            confirm(alert.runModal())
        }
    }

    private func performRemoveProject(at index: Int) {
        let wasScratch = workspace.projects[index].isScratch
        let wasActive = index == workspace.activeIndex
        let closingSurfaces = workspace.projects[index].tabList.trees
            .flatMap { $0.layout.surfaces.map(\.id) }
        let countBefore = workspace.projects.count
        workspace.removeProject(at: index)
        guard workspace.projects.count != countBefore else { return }   // last project — no-op
        if wasScratch { detachDeadScratchTileSlots() }
        // Closing the last scratch terminal while looking at it returns focus to
        // the first project, rather than whichever neighbour `removeProject` happened to land on.
        // One you were not looking at — any scratch under the tile grid —
        // leaves the active project alone.
        if wasScratch, wasActive, !workspace.projects.contains(where: \.isScratch) {
            workspace.select(index: 0)
        }
        onActiveProjectChanged?()   // removal can shift which project is active
        // Same reasoning as closeTab: report the closed surfaces explicitly so
        // never-spawned panes' zmx sessions are killed too.
        onSurfacesClosed?(closingSurfaces)
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        onWorkspaceDidChange?()
        if !tileMode, let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    // MARK: - Remove Clone (fetch-back + guarded delete)

    /// Probes the clone's git state off-main, then offers: fetch the clone's
    /// branch back into the original repo and delete (default) · delete without
    /// fetching · cancel. Fetch failure ABORTS — nothing is deleted.
    private func confirmRemoveClone(at index: Int) {
        guard workspace.projects.indices.contains(index) else { return }
        let clone = workspace.projects[index]
        guard let sourcePath = clone.cloneSource else { return }
        let cloneID = clone.id
        let cloneRoot = clone.rootPath
        // The fetch target must still exist as a real directory (orphaned clones
        // degrade to delete-with-warning).
        var isDir: ObjCBool = false
        let sourceExists = FileManager.default.fileExists(atPath: sourcePath, isDirectory: &isDir)
            && isDir.boolValue
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let state = CloneRunner.probeWorkState(cloneRoot: cloneRoot, sourceRoot: sourcePath)
            DispatchQueue.main.async {
                self?.presentRemoveCloneDialog(cloneID: cloneID, state: state,
                                               sourceExists: sourceExists)
            }
        }
    }

    private func presentRemoveCloneDialog(cloneID: UUID, state: CloneWorkState, sourceExists: Bool) {
        guard let index = workspace.projects.firstIndex(where: { $0.id == cloneID }) else { return }
        let clone = workspace.projects[index]
        let offerFetch: Bool
        switch state {
        case .clean:                 offerFetch = false
        case .unfetched:             offerFetch = sourceExists
        case .dirty(let unfetched):  offerFetch = sourceExists && unfetched
        }

        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Remove clone “\(clone.name)”?"
        var lines = ["This closes its tabs, ends their sessions, and deletes \(clone.rootPath)."]
        if case .dirty = state {
            lines.append("⚠ The clone has UNCOMMITTED changes that will be lost.")
        }
        if offerFetch {
            lines.append("“Fetch & Delete” first lands its branch in the original repo"
                + " so its commits survive; merge with your normal tools.")
        } else if case .unfetched = state {
            lines.append("⚠ The clone has commits the original never fetched, and the"
                + " original directory is gone — deleting loses them.")
        }
        alert.informativeText = lines.joined(separator: "\n")
        if offerFetch {
            alert.addButton(withTitle: "Fetch & Delete")
            alert.addButton(withTitle: "Delete").hasDestructiveAction = true
            alert.addButton(withTitle: "Cancel")
        } else {
            alert.addButton(withTitle: "Delete").hasDestructiveAction = true
            alert.addButton(withTitle: "Cancel")
        }

        let complete: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self,
                  let current = self.workspace.projects.firstIndex(where: { $0.id == cloneID })
            else { return }
            let cloneRoot = self.workspace.projects[current].rootPath
            let sourceRoot = self.workspace.projects[current].cloneSource
            let fetchChosen = offerFetch && response == .alertFirstButtonReturn
            let deleteChosen = fetchChosen
                || (offerFetch && response == .alertSecondButtonReturn)
                || (!offerFetch && response == .alertFirstButtonReturn)
            guard deleteChosen else { return }
            if fetchChosen, let sourceRoot {
                // The clone repo's CURRENT branch carries the work — robust
                // against project renames (never derived from the display name).
                guard let branch = CloneRunner.currentBranch(in: cloneRoot) else {
                    self.presentCloneError("Fetch-back failed — the clone has no current"
                        + " branch (detached HEAD?). Nothing was deleted.",
                        title: "Remove clone failed")
                    return
                }
                if let error = CloneRunner.fetchBack(sourceRoot: sourceRoot,
                                                     clonePath: cloneRoot, branch: branch) {
                    self.presentCloneError("Fetch-back failed — nothing was deleted:\n\(error)",
                        title: "Remove clone failed")
                    return
                }
            }
            self.performRemoveProject(at: current)
            if let error = CloneRunner.deleteCloneDirectory(at: cloneRoot) {
                self.presentCloneError("The clone was removed from zetty, but its directory"
                    + " couldn't be deleted:\n\(error)", title: "Remove clone failed")
            }
        }
        if let window = view.window {
            alert.beginSheetModal(for: window, completionHandler: complete)
        } else {
            complete(alert.runModal())
        }
    }

    // MARK: - Merge Clone to Source

    /// Probes the source's git/remote state off-main, then presents the
    /// "Merge to Source…" chooser (Merge updates / Push to branch, per
    /// availability) and runs the chosen strategy off-main. Nothing is deleted.
    private func confirmMergeToSource(at index: Int) {
        guard workspace.projects.indices.contains(index) else { return }
        let clone = workspace.projects[index]
        guard let sourceRoot = clone.cloneSource else { return }
        let cloneRoot = clone.rootPath
        let cloneName = clone.name
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let options = CloneSupport.mergeToSourceOptions(
                isCloneGit: CloneRunner.isGitWorkTree(in: cloneRoot),
                isSourceGit: CloneRunner.isGitWorkTree(in: sourceRoot),
                hasRemote: CloneRunner.hasRemote(in: cloneRoot))
            DispatchQueue.main.async {
                self?.presentMergeToSourceChooser(options: options, cloneRoot: cloneRoot,
                                                  sourceRoot: sourceRoot, cloneName: cloneName)
            }
        }
    }

    private func presentMergeToSourceChooser(options: CloneSupport.MergeToSourceOptions,
                                             cloneRoot: String, sourceRoot: String, cloneName: String) {
        guard options.canMergeUpdates else {
            // Non-git source → the file copy-back diff modal.
            guard let window = view.window else { return }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let changes = FileCopyBackRunner.changes(sourceRoot: sourceRoot, cloneRoot: cloneRoot)
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    guard !changes.isEmpty else {
                        let alert = NSAlert()
                        alert.alertStyle = .informational
                        alert.messageText = "Nothing to bring back"
                        alert.informativeText = "“\(cloneName)” has no changes its source doesn't already have."
                        alert.addButton(withTitle: "OK")
                        alert.beginSheetModal(for: window, completionHandler: nil)
                        return
                    }
                    FileCopyBackSheet.present(cloneName: cloneName, sourceRoot: sourceRoot,
                                              cloneRoot: cloneRoot, changes: changes, on: window) { [weak self] decisions in
                        guard !decisions.isEmpty else { return }
                        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                            let result = FileCopyBackRunner.apply(sourceRoot: sourceRoot,
                                                                  cloneRoot: cloneRoot, decisions: decisions)
                            DispatchQueue.main.async {
                                self?.presentCopyBackResult(result, cloneName: cloneName)
                            }
                        }
                    }
                }
            }
            return
        }

        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Merge “\(cloneName)” to its source?"
        alert.informativeText = "First updates this clone from the source (resolve any conflicts "
            + "in the clone, then re-run). Then:\n• Merge updates — merges the clone's work into "
            + "the source locally.\n• Push to branch — pushes the clone's branch to the remote so "
            + "you can open a PR."
        alert.addButton(withTitle: "Merge updates")
        if options.canPushToBranch { alert.addButton(withTitle: "Push to branch") }
        alert.addButton(withTitle: "Cancel")

        let run: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self else { return }
            if response == .alertFirstButtonReturn {
                DispatchQueue.global(qos: .userInitiated).async {
                    let outcome = CloneRunner.mergeUpdates(cloneRoot: cloneRoot, sourceRoot: sourceRoot)
                    DispatchQueue.main.async { self.presentMergeBackOutcome(outcome, cloneName: cloneName) }
                }
            } else if options.canPushToBranch && response == .alertSecondButtonReturn {
                DispatchQueue.global(qos: .userInitiated).async {
                    let outcome = CloneRunner.pushBranch(cloneRoot: cloneRoot, sourceRoot: sourceRoot)
                    DispatchQueue.main.async { self.presentPushOutcome(outcome, cloneName: cloneName) }
                }
            }
            // otherwise Cancel — no-op
        }
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: run) }
        else { run(alert.runModal()) }
    }

    private func presentCopyBackResult(_ result: FileCopyBackRunner.ApplyResult, cloneName: String) {
        let alert = NSAlert()
        if result.errors.isEmpty {
            alert.alertStyle = .informational
            alert.messageText = "Brought \(result.applied) file\(result.applied == 1 ? "" : "s") to the source"
            alert.informativeText = "Copied from “\(cloneName)” into its source directory."
        } else {
            alert.alertStyle = .warning
            alert.messageText = "Brought \(result.applied) file\(result.applied == 1 ? "" : "s"); \(result.errors.count) failed"
            alert.informativeText = result.errors.joined(separator: "\n")
        }
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    private func presentMergeBackOutcome(_ outcome: CloneRunner.MergeBackOutcome, cloneName: String) {
        let alert = NSAlert()
        switch outcome {
        case .merged(let summary):
            alert.alertStyle = .informational
            alert.messageText = "Merged “\(cloneName)” into its source"
            alert.informativeText = summary
        case .syncConflicts(let files):
            alert.alertStyle = .warning
            alert.messageText = "Resolve conflicts in the clone first"
            alert.informativeText = "Updating the clone from the source left conflicts. Resolve "
                + "these in the clone and commit, then run Merge to Source again:\n"
                + files.joined(separator: "\n")
        case .sourceConflict(let files):
            alert.alertStyle = .warning
            alert.messageText = "Merge conflict in the source — nothing changed"
            alert.informativeText = "The source repo is untouched. Resolve manually. Conflicting "
                + "files:\n" + files.joined(separator: "\n")
        case .refused(let message):
            alert.alertStyle = .warning
            alert.messageText = "Nothing merged"
            alert.informativeText = message
        case .failed(let message):
            alert.alertStyle = .critical
            alert.messageText = "Merge failed"
            alert.informativeText = message
        }
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    private func presentPushOutcome(_ outcome: CloneRunner.PushOutcome, cloneName: String) {
        let alert = NSAlert()
        switch outcome {
        case .pushed(let summary):
            alert.alertStyle = .informational
            alert.messageText = "Pushed “\(cloneName)” to its remote"
            alert.informativeText = summary + "\n\nOpen a pull request to land it in the source."
        case .syncConflicts(let files):
            alert.alertStyle = .warning
            alert.messageText = "Resolve conflicts in the clone first"
            alert.informativeText = "Updating the clone from the source left conflicts. Resolve "
                + "these in the clone and commit, then run Merge to Source again:\n"
                + files.joined(separator: "\n")
        case .refused(let message):
            alert.alertStyle = .warning
            alert.messageText = "Nothing pushed"
            alert.informativeText = message
        case .failed(let message):
            alert.alertStyle = .critical
            alert.messageText = "Push failed"
            alert.informativeText = message
        }
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    // MARK: - Tab actions (responder-chain targets)

    /// Open a new tab and focus its single fresh pane.  Key equivalent: ⌘T.
    @objc func newTab(_ sender: Any?) {
        if isShowingRemoteProject { return performRemote(command: .newTab) }
        chooseAgentThenSpawn { [weak self] command, accountID in
            self?.performNewTab(startupCommand: command, accountID: accountID)
        }
    }

    /// Close the active tab.  No-op if it is the only tab.  Key equivalent: ⇧⌘W.
    @objc func closeTab(_ sender: Any?) {
        if isShowingRemoteProject { return closeRemoteTab(at: shownRemoteProject?.selectedTabIndex ?? 0) }
        // ⇧⌘W closes the tile VIEW while the grid is up — the strip is showing
        // views, so that is what "tab" means there.
        if tileMode { closeTileView(at: activeTileViewIndex); return }
        closeTab(atIndex: workspace.activeTabList.activeIndex)
    }

    /// Asks before closing panes that are still running something. The
    /// zmx/ps foreground probe is the source of truth ("" or no entry =
    /// idle shell → no prompt). Returns true when it's OK to close.
    func confirmClosingBusyPanes(_ surfaceIDs: [UUID], what: String) -> Bool {
        let running = surfaceIDs.compactMap { id -> String? in
            guard let command = foregroundBySurface[id], !command.isEmpty else { return nil }
            return command
        }
        guard !running.isEmpty else { return true }
        // A modal here, mid control request, blocks the socket — and with it
        // every zetty command — until someone clicks. CLI paths refuse busy
        // panes through `cliRefusal` before they get this far; this is the
        // backstop if a new one forgets: treated as Cancel, never shown.
        guard !isServingControlRequest else {
            ZettyLog.lifecycle.log("refused a confirmation dialog during a control request: \(what)")
            return false
        }
        // Pluralize off the DEDUPED names actually shown, not `running` — two
        // panes on the same command list once but counted twice, so the old
        // `running.count` read "node. Closing kills the sessions."
        let names = Set(running).sorted()
        let alert = NSAlert()
        alert.messageText = "Close \(what)?"
        alert.informativeText = "Still running: \(names.joined(separator: ", ")). "
            + "Closing stops \(names.count == 1 ? "it" : "them") and discards the output."
        alert.addButton(withTitle: "Close")
        alert.addButton(withTitle: "Cancel")
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// Set by `AppDelegate` while it handles a control-socket request on the
    /// main thread, so nothing on that path can put up a modal.
    var isServingControlRequest = false

    /// The CLI's answer to destructive work on `surfaceIDs`: nil to go ahead,
    /// or an error naming the busy panes (anything but a bare shell in front,
    /// the same rule the GUI's dialog uses). `force` skips the check.
    ///
    /// Reads `cliForegroundReading` first: `foregroundBySurface` stops
    /// updating while Zetty is in the background, which is when the CLI is
    /// usually called.
    func cliRefusal(closing surfaceIDs: [UUID], force: Bool) -> String? {
        guard !force, !surfaceIDs.isEmpty else { return nil }
        if cliForegroundReading == .failed { return BusyPaneGate.unreadable }
        let busy = surfaceIDs.compactMap { id -> BusyPaneGate.BusyPane? in
            guard let command = BusyPaneGate.command(session: SessionPersistence.sessionName(for: id),
                                                     reading: cliForegroundReading,
                                                     cached: foregroundBySurface[id]),
                  !command.isEmpty else { return nil }
            return .init(pane: SessionPersistence.shortID(for: id), command: command)
        }
        return BusyPaneGate.refusal(busy: busy, force: force)
    }

    /// What ran in each pane when the control request being served arrived,
    /// read off-main by `AppDelegate` for requests that may end busy panes
    /// (`ControlRequest.refusesBusyPanes`); nil otherwise.
    var cliForegroundReading: BusyPaneGate.Reading?

    /// Close the tab at an explicit index (called by the tab bar × button).
    /// No-op if it is the only tab. `confirmIfBusy: false` (the CLI path)
    /// skips the busy-pane prompt — `zetty close` is documented as
    /// no-confirmation, and a modal would block the control socket.
    func closeTab(atIndex index: Int, confirmIfBusy: Bool = true) {
        let tabList = workspace.activeTabList
        guard tabList.trees.indices.contains(index) else { return }

        // A scratch terminal's last tab closes the whole (ephemeral) scratch
        // project; a normal project keeps its last tab (no-op).
        if tabList.trees.count == 1 {
            guard workspace.activeProject.isScratch else { return }
            let closing = tabList.trees[index].layout.surfaces.map(\.id)
            if confirmIfBusy {
                guard confirmClosingBusyPanes(closing, what: "Terminal") else { return }
            }
            performRemoveProject(at: workspace.activeIndex)
            return
        }

        let closingSurfaces = tabList.trees[index].layout.surfaces.map(\.id)
        if confirmIfBusy {
            guard confirmClosingBusyPanes(closingSurfaces, what: "Tab") else { return }
        }
        let countBefore = tabList.trees.count
        tabList.closeTab(at: index)
        guard tabList.trees.count != countBefore else { return }   // only tab — no-op
        // Registry pruning only reports panes that actually spawned; report the
        // closed surfaces explicitly so never-spawned panes' zmx sessions are
        // killed too (a duplicate kill of a live pair is harmless).
        onSurfacesClosed?(closingSurfaces)
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// Switch to the next tab, wrapping.  Key equivalent: ⌘}.
    @objc func selectNextTab(_ sender: Any?) {
        if tileMode { cycleTileView(by: 1); return }
        if let remote = shownRemoteProject { remote.perform(.nextTab); refreshTabBar(); return }
        workspace.activeTabList.selectNext()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// Switch to the previous tab, wrapping.  Key equivalent: ⌘{.
    @objc func selectPreviousTab(_ sender: Any?) {
        if tileMode { cycleTileView(by: -1); return }
        if let remote = shownRemoteProject { remote.perform(.previousTab); refreshTabBar(); return }
        workspace.activeTabList.selectPrevious()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    // MARK: - Tab rename

    /// Applies a manual title to the tab at `index`.  An empty / whitespace-only
    /// `name` clears `manualTitle`, reverting the tab to its auto-computed name.
    private func renameTab(at index: Int, to name: String) {
        let tabList = workspace.activeTabList
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        tabList.setManualTitle(trimmed.isEmpty ? nil : trimmed, at: index)
        refreshTabBar()
        refreshSidebar()
        onWorkspaceDidChange?()
    }

    // MARK: - Private helper

    /// ⌘1…⌘9 — jump to tab N in the active project. The menu item's tag
    /// carries the zero-based tab index; out-of-range numbers are no-ops.
    ///
    /// While the grid is up the strip holds tile VIEWS, so ⌘N picks view N —
    /// the same thing prefix + N already did there. Selecting a project tab
    /// instead switched it behind the grid and pulled the keyboard off the
    /// focused tile through `focusedTerminalView()`.
    @objc func selectTabByNumber(_ sender: Any?) {
        guard let index = (sender as? NSMenuItem)?.tag else { return }
        if tileMode {
            selectTileViewIfDifferent(at: index)
            return
        }
        if let remote = shownRemoteProject {
            remote.perform(.selectTab(index + 1))
            refreshTabBar()
            return
        }
        guard workspace.activeTabList.trees.indices.contains(index) else { return }
        selectTab(at: index)
    }

    /// Selects strip view `index`, and does nothing when it is already the one
    /// showing — `selectTileView` resets tile focus to the first tile, which a
    /// press of the current view's number must not do.
    func selectTileViewIfDifferent(at index: Int) {
        guard tileMode, openTileViews.indices.contains(index),
              index != activeTileViewIndex else { return }
        selectTileView(at: index)
    }

    /// ⌘} / ⌘{ and prefix n / p in tile mode: the next or previous view, wrapping.
    func cycleTileView(by offset: Int) {
        guard tileMode, openTileViews.count > 1 else { return }
        let count = openTileViews.count
        selectTileView(at: ((activeTileViewIndex + offset) % count + count) % count)
    }

    private func selectTab(at index: Int) {
        dropRemoteProject()
        workspace.activeTabList.select(index: index)
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    /// Reapplies ghostty config overrides to all live panes (called on reload).
    func reloadGhosttyConfiguration(_ config: TerminalConfiguration?) {
        ghosttyConfiguration = config
        registry.reapplyTerminalConfiguration(config)
        remoteProject?.reloadConfiguration(config)
    }

    /// Switches to the project at `index`, optionally selects one of its tabs,
    /// and focuses the resulting active pane.
    @discardableResult
    func selectProject(at index: Int, tabIndex: Int? = nil) -> Bool {
        guard workspace.projects.indices.contains(index) else { return false }
        if let tabIndex,
           !workspace.projects[index].tabList.trees.indices.contains(tabIndex) {
            return false
        }
        dropRemoteProject()
        workspace.select(index: index)
        if let tabIndex { workspace.activeTabList.select(index: tabIndex) }
        // Stamp on activation, not just on the 60s tick: a project visited
        // between ticks would otherwise keep no timestamp at all, and
        // `idleFor` would read as 0 forever — so its surfaces would never
        // become eligible for release.
        if workspace.projects.indices.contains(index) {
            workspace.projects[index].lastUsedAt = Date()
        }
        onActiveProjectChanged?()
        refreshTabBar()
        rebuildSurfaceNodeView()
        refreshSidebar()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
        return true
    }

    /// Resolves a menu destination by stable project identity. If a CLI action
    /// hibernated or removed it while the menu was open, the click is ignored.
    @discardableResult
    func selectAwakeProject(id: UUID, tabIndex: Int?) -> Bool {
        guard let index = workspace.projects.firstIndex(where: { $0.id == id }),
              !workspace.projects[index].isHibernated else { return false }
        return selectProject(at: index, tabIndex: tabIndex)
    }

    // MARK: - Hibernation

    /// Global timeout (seconds, 0 = off) + per-project opt-out, wired from AppDelegate.
    var autoHibernateAfter: (() -> TimeInterval)?
    var autoHibernateDisabled: ((ProjectRuntime) -> Bool)?
    /// Whether hibernating this project writes handoffs: the config switch is
    /// on AND its panes run in preserved sessions, which is what gives Zetty
    /// the probe, the session ids and a screen to read.
    var handoffsEnabled: ((ProjectRuntime) -> Bool)?

    private var hibernationTimer: Timer?
    /// When the off-main half of a `hibernate-after` pass started; nil when
    /// none is in flight. A pass that never comes back is given up on.
    var autoHibernationPassStartedAt: Date?
    /// Projects asked to hibernate whose agents are still compacting, in the
    /// core's run. Still awake; see `prepareHibernation`.
    var hibernationsInProgress: [UUID: HibernationInProgress] = [:]
    /// Runs called off here, by the core's name for their project, with
    /// when each started: what one saves after all is discarded.
    var abandonedHibernations: [String: Date] = [:]
    /// A read of the core's runs is out (`pollHibernationStates`).
    var hibernationStatePolling = false
    /// Every handoff record, as the core last said (`refreshHandoffRecords`):
    /// the hibernated screen, the chooser and `zetty status` read it on main.
    var handoffRecords: [HandoffRecord] = []
    /// Panes whose wake line the core is still planning: a spawn meanwhile
    /// waits for it (`releaseWakePlanHold`).
    var wakePlanHolds: Set<UUID> = []
    /// Projects left awake because a pane could not hand off. Until
    /// dismissed or tried again; not persisted.
    var handoffFailures: [UUID: HandoffFailure] = [:]
    /// Panes whose queued startup command resumes a compacted conversation.
    /// The record goes once that agent is back; see `consumeHandoff`.
    var handoffWakeSurfaces: Set<UUID> = []
    /// How each pane was picked to come back, for the wake about to happen:
    /// set by whoever asks for it (the hibernated screen, `zetty wake
    /// --fresh`) and read once by `queueHandoffWakes`. A pane not named
    /// resumes. Kept here rather than passed along because a wake can be
    /// deferred behind a teardown, or happen in place.
    var handoffWakeChoices: [UUID: HandoffWakeChoice] = [:]
    /// Projects being woken as one pane, whose start is already queued:
    /// `queueHandoffWakes` leaves them alone. Beside the wake for the same
    /// reason the choices are.
    var singlePaneWakes: Set<UUID> = []
    /// zettyd took Server Projects' hibernation over (`OwnHibernation`):
    /// it runs and times them, and the app follows its feed
    /// (`+ServerHibernation`). Off, the app's core runs them as any other.
    var serverOwnsHibernation = false
    /// Each Server Project pane's handoff state, from zettyd's feed.
    var serverHandoffStates: [UUID: String] = [:]
    /// Each hibernated Server Project's records, from zettyd.
    var serverHandoffRecords: [UUID: [HandoffRecord]] = [:]
    /// Server Projects zettyd is being asked to wake: its feed saying awake
    /// meanwhile is that wake, not another.
    var serverWakesInFlight: Set<UUID> = []
    /// Server Projects zettyd has woken: the next `wakeProject` brings them
    /// back here without asking it again.
    var serverWoken: Set<UUID> = []
    /// Server Projects typed into since the last use report, and when that was.
    var serverUsedSinceReport: Set<UUID> = []
    var lastServerUseReport: Date?
    /// Sends zettyd what is on screen and used (zettyd ids), and whether
    /// this is the minute's report. Wired by AppDelegate.
    var onServerUse: (([String], [String], Bool) -> Void)?
    /// Each Server Project as zettyd's feed last showed it.
    var lastServerStates: [UUID: ServerProjectState] = [:]

    /// Frees a project's sessions, processes, and panes; keeps its layout.
    /// Never hibernates the active project (switches away first), and never
    /// Home — it is the sidebar's guaranteed floor and no surface offers a
    /// hibernate verb for it, so a hibernated Home would have nothing to wake
    /// it. The rule lives here, in the funnel every path goes through; the
    /// checks at the call sites are what keep a dead verb off the screen.
    ///
    /// `handoffs`: each Claude or Codex pane compacts its conversation into
    /// a handoff unless this is `.none`. That happens FIRST, in the core:
    /// with any agent to ask, this only starts the attempt, and the project
    /// is put away when every one has compacted, or left awake if one cannot.
    func hibernateProject(_ project: ProjectRuntime, confirmIfBusy: Bool = true,
                          handoffs: HandoffRequest = .manual) {
        guard let ticket = startHibernating(project, confirmIfBusy: confirmIfBusy, handoffs: handoffs,
                                            compactingItself: nil) else { return }
        runHibernation(ticket)
    }

    /// `hibernateProject`'s checks and start, for a caller that asks the
    /// core itself (the CLI, whose `--self` pane waits on the answer).
    private func startHibernating(_ project: ProjectRuntime, confirmIfBusy: Bool,
                                  handoffs: HandoffRequest, compactingItself asker: UUID?) -> HibernationTicket? {
        guard workspace.projects.contains(where: { $0.id == project.id }),
              !project.isHome, !project.isHibernated,
              hibernationsInProgress[project.id] == nil else { return nil }
        let surfaceIDs = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        if confirmIfBusy {
            let quiet = panesHandingOffQuietly(surfaceIDs, of: project, handoffs: handoffs, reading: nil)
            guard confirmClosingBusyPanes(surfaceIDs.filter { !quiet.contains($0) },
                                          what: "project “\(project.name)”") else { return nil }
        }
        handoffFailures.removeValue(forKey: project.id)     // a new attempt
        return prepareHibernation(of: project, panes: surfaceIDs, request: handoffs, compactingItself: asker)
    }

    /// The hibernation itself: marks the project, ends its sessions and frees
    /// its panes. Its agents have compacted by now, and their records are
    /// already on disk.
    /// `sessionsEnded`: zettyd put it away and ended them itself; the
    /// surfaces only let go.
    func putAway(_ project: ProjectRuntime, surfaceIDs: [UUID], sessionsEnded: Bool = false) {
        guard let index = workspace.projects.firstIndex(where: { $0.id == project.id }),
              !project.isHome, !project.isHibernated else { return }
        if index == workspace.activeIndex {
            // Switch to another awake project if one exists; otherwise stay put
            // and let the dormant placeholder render (full dormancy is allowed —
            // Home guarantees the workspace is never gone, only dormant).
            if let target = workspace.projects.indices.first(where: {
                $0 != index && !workspace.projects[$0].isHibernated
            }) {
                workspace.select(index: target)
            }
        }
        project.isHibernated = true
        onProjectPutAway?(project, surfaceIDs)
        // Its waiting panes stop counting now, not at the next visible tick
        // (`pruneClosedPaneState` waits for the window to show; review of
        // 70c34a5).
        publishAttentionCount()
        // A Space orders its members awake-before-dormant, so hibernating one
        // has to re-sort its Space. WorkspaceModel doesn't own this write.
        workspace.reapplyOrdering()
        if sessionsEnded {
            onSurfacesClosed?(surfaceIDs)
        } else {
            endSessionsForHibernation(of: project, surfaceIDs: surfaceIDs)
        }
        // These panes are now gone, and the poll that would say so stops
        // while Zetty is in the background. A wake line is only typed into a
        // pane the probe does not show an agent in.
        var neverTyped: [String] = []
        for id in surfaceIDs {
            wakePlanHolds.remove(id)
            foregroundBySurface.removeValue(forKey: id)
            // The agent that comes back is a new conversation; a session
            // remembered from the store would have the next hibernation fork
            // the old one.
            lookedUpResumeSessions.removeValue(forKey: id)
            resumeLookupRetryAt.removeValue(forKey: id)
            // Woken with its whole layout, in a tab nobody opened: its wake
            // line was never typed, so its handoff is waiting again, not on
            // its way back. Left marked, it would be missing from the list
            // it is picked from, and its stale line would be typed into
            // whatever this pane is woken as next.
            guard handoffWakeSurfaces.remove(id) != nil else { continue }
            pendingStartupCommands.removeValue(forKey: id)
            guardedResumeSurfaces.remove(id)
            handoffBootSurfaces.removeValue(forKey: id)
            neverTyped.append(id.uuidString)
        }
        if !neverTyped.isEmpty {
            agentCore?.callAsync(.unmarkWake(panes: neverTyped)) { [weak self] _ in
                DispatchQueue.main.async { self?.refreshHandoffRecords() }
            }
        }
        onActiveProjectChanged?()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()               // prune tears down its surfaces
        onWorkspaceDidChange?()
        if let focused = focusedTerminalView() { view.window?.makeFirstResponder(focused) }
    }

    /// Ends a hibernated project's sessions. With zmx, idle shells are asked
    /// to `exit` first and the panes' surfaces are held until every session is
    /// gone; the project is already marked hibernated, so the sidebar, the CLI
    /// and `zetty status` agree from the first moment.
    private func endSessionsForHibernation(of project: ProjectRuntime, surfaceIDs: [UUID]) {
        guard let teardown = onSurfacesHibernating else {
            onSurfacesClosed?(surfaceIDs)
            return
        }
        runTeardown(teardown, asks: teardownAsks(surfaceIDs), exits: true, panes: surfaceIDs, of: project)
    }

    /// Frees the registry's surfaces the layout no longer keeps, except those
    /// whose session must end first (`SurfaceTeardownGate`): those are held,
    /// still drained, while the session is killed, then freed. Freeing a
    /// preserved surface whose `zmx attach` client is mid-write joins a thread
    /// that never returns, on the main thread — the 2026-10-06 freeze closing a
    /// busy Claude pane. Every prune goes through here, so every close path
    /// gets the safe order hibernation always had.
    private func pruneRegistry() {
        let held = SurfaceTeardownGate.held(
            live: registry.liveIDs, retained: retainedSurfaceIDs,
            released: surfacesReleasedFromTeardown, canEndSessions: onSurfacesHibernating != nil)
        if let teardown = onSurfacesHibernating, !held.isEmpty {
            let panes = Array(held)
            surfacesAwaitingTeardown.formUnion(panes)
            // No grace: these panes were closed, so everything is killed now.
            ZettyLog.lifecycle.log("teardown: holding \(panes.count) closed pane(s) until their sessions end")
            teardown(teardownAsks(panes), false) { [weak self] in self?.drainThenRelease(panes) }
        }
        // One last drain right before the free: the join starts with the
        // queue empty, so no push from the freed surface's threads can block.
        registry.drainMailboxes(of: surfacesReleasedFromTeardown)
        registry.prune(keeping: retainedSurfaceIDs)
        // Each released surface is now freed, or kept again by the layout
        // (no longer ours); either way the next close of it must hold again.
        surfacesReleasedFromTeardown.removeAll()
    }

    /// A closed pane's session has ended: keep draining its mailbox for a
    /// moment, then release it. Its threads' last pushes land while the main
    /// thread is still running, instead of during the join.
    private func drainThenRelease(_ panes: [UUID]) {
        let ids = Set(panes)
        let ticks = Int(SurfaceTeardownGate.drainDuration / SurfaceTeardownGate.drainInterval)
        func step(_ remaining: Int) {
            registry.drainMailboxes(of: ids)
            guard remaining > 0 else { releaseAfterTeardown(panes); return }
            DispatchQueue.main.asyncAfter(deadline: .now() + SurfaceTeardownGate.drainInterval) { [weak self] in
                guard self != nil else { return }
                MainActor.assumeIsolated { step(remaining - 1) }
            }
        }
        step(ticks)
    }

    /// A teardown finished: its surfaces may be freed, and the rebuild that
    /// frees them must not hold them again.
    private func releaseAfterTeardown(_ panes: [UUID]) {
        surfacesAwaitingTeardown.subtract(panes)
        surfacesReleasedFromTeardown.formUnion(panes)
        rebuildSurfaceNodeView()
    }

    /// Holds `panes`' surfaces until the plan's sessions are gone, then lets
    /// prune free them and honours a wake that arrived meanwhile.
    private func runTeardown(_ teardown: ([AgentCore.TeardownAsk], Bool,
                                          @escaping @MainActor () -> Void) -> Void,
                             asks: [AgentCore.TeardownAsk], exits: Bool, panes: [UUID],
                             of project: ProjectRuntime) {
        surfacesAwaitingTeardown.formUnion(panes)
        teardown(asks, exits) { [weak self] in
            guard let self else { return }
            releaseAfterTeardown(panes)            // now prune may free them
            if let pending = wakeAfterTeardown.removeValue(forKey: project.id) {
                // The continuations ride the wake rather than running beside
                // it, so they fire only once the project is truly awake — even
                // if it has to wait out yet another teardown.
                let movesView = pending.movesView
                    && workspace.activeProject.id == pending.activeAtRequest
                wakeProject(project, movesView: movesView) { pending.then.forEach { $0() } }
            }
        }
    }

    /// Wakes a hibernated project: fresh shells at each pane's cwd, layout intact.
    ///
    /// - Parameters:
    ///   - movesView: false wakes it without selecting it — background verbs.
    ///   - then: runs once the project is awake — at once normally, or when a
    ///     teardown it had to wait for finishes. A caller that goes on to act
    ///     on the project (`focus`) must continue here, not after the call, or
    ///     it acts on whatever project happens to be active.
    ///   - keeps: a wake somebody asked for keeps the project from
    ///     `hibernate-after` until it is typed into. False for a background
    ///     CLI verb waking it for its own purposes: nobody would ever type
    ///     into it, and it would never be put away again.
    func wakeProject(_ project: ProjectRuntime, movesView: Bool = true, keeps: Bool = true,
                     then: (() -> Void)? = nil) {
        guard project.isHibernated,
              let index = workspace.projects.firstIndex(where: { $0.id == project.id })
        else { then?(); return }
        let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        if panes.contains(where: surfacesAwaitingTeardown.contains) {
            // Its sessions are still ending, and the retained surfaces are
            // attached to them — waking now would show dead panes. Seconds at
            // most; the teardown's completion wakes it.
            var pending = wakeAfterTeardown[project.id]
                ?? PendingWake(activeAtRequest: workspace.activeProject.id, movesView: movesView)
            if let then { pending.then.append(then) }
            wakeAfterTeardown[project.id] = pending
            return
        }
        // A Server Project is woken by zettyd first; this runs again once
        // it has (`serverWoken`).
        if let socket = hibernationServer(for: project) {
            guard serverWoken.remove(project.id) != nil else {
                requestServerWake(project, socket: socket, movesView: movesView, keeps: keeps, then: then)
                return
            }
            // Back from zettyd, its sessions running there again: the host
            // knows them shown or not, as at launch (the hibernate let them
            // go). Without it a pane woken in the background was captured
            // from zmx ("no preserved session") until it was shown.
            serverPanes?.register(project.tabList.trees.flatMap {
                $0.layout.surfaces.filter(\.onServer).map(\.id)
            })
        }
        if tileMode || !movesView {
            // Tile mode never changes the active project: wake IN PLACE, and
            // let the grid's spawn queue bring the panes up in its tiles.
            wakeInPlace(project, keeps: keeps)
            then?()
            return
        }
        queueHandoffWakes(for: project)
        project.isHibernated = false
        workspace.reapplyOrdering()   // waking lifts it back above its Space's dormant members
        project.lastUsedAt = Date()
        project.keptAwake = keeps
        // Re-resolve: reapplyOrdering() moved the project, so the index captured
        // in the guard above is stale and would select a different row.
        workspace.select(index: workspace.projects.firstIndex { $0.id == project.id } ?? index)
        onActiveProjectChanged?()
        refreshTabBar()
        refreshSidebar()
        rebuildSurfaceNodeView()               // re-creates surfaces → fresh shells
        onWorkspaceDidChange?()
        if let focused = focusedTerminalView() { view.window?.makeFirstResponder(focused) }
        then?()
    }

    /// Wakes `project` without selecting it: tile mode (which never changes
    /// the active project), and a deferred wake the user has moved on from.
    /// Its panes spawn when shown, like any background project's.
    private func wakeInPlace(_ project: ProjectRuntime, keeps: Bool) {
        guard project.isHibernated else { return }
        queueHandoffWakes(for: project)
        project.isHibernated = false
        workspace.reapplyOrdering()
        project.lastUsedAt = Date()
        project.keptAwake = keeps
        refreshSidebar()
        // Outside the grid the woken project isn't on screen: a rebuild would
        // only drop copy mode and the path hover there, which a wake from
        // another Mac (`wake --background`) must never do.
        if tileMode || project === workspace.activeProject {
            rebuildSurfaceNodeView()
        }
        if tileMode { enqueueMissingTileSurfaces() }
        onWorkspaceDidChange?()
    }

    /// Hibernate the named project (CLI, case-insensitive). No confirmation —
    /// the CLI call IS the confirmation. Returns an error message or nil.
    func hibernateProjectNamed(_ name: String, force: Bool, handoff: Bool = true) -> String? {
        switch hibernateProjectNamed(name, force: force, handoff: handoff, asker: nil) {
        case .success(let ticket):
            if let ticket { runHibernation(ticket) }
            return nil
        case .failure(let error): return error.localizedDescription
        }
    }

    /// `hibernateProjectNamed`, for a request that may come from one of the
    /// project's own panes (`asker`, `--self`): that pane is not refused as
    /// busy, nothing is typed into it, and its agent compacts itself when the
    /// core's answer says so. The ticket, when the core has to be asked, is
    /// the caller's to ask off main (`HibernationTicket.ask`).
    func hibernateProjectNamed(_ name: String, force: Bool, handoff: Bool,
                               asker: String?) -> Result<HibernationTicket?, ControlError> {
        func refuse(_ message: String) -> Result<HibernationTicket?, ControlError> {
            .failure(.protocolError(message))
        }
        // The asking pane picks its own project out of several of one name.
        let matches = workspace.projects(named: name, containingPane: asker)
        guard let project = matches.first else { return refuse("no project named \"\(name)\"") }
        guard matches.count == 1 else { return refuse("\(matches.count) projects named \"\(name)\" — use the sidebar") }
        // Before the count check, so a Home-only workspace gives the real
        // reason. Same rule as `remove-project Home`.
        guard !project.isHome else { return refuse("Home can't be hibernated") }
        guard workspace.projects.count > 1 else { return refuse("cannot hibernate the only project") }
        guard !project.isHibernated else { return refuse("project \"\(project.name)\" is already hibernated") }
        guard hibernationsInProgress[project.id] == nil else {
            return refuse("project \"\(project.name)\" is already being hibernated; its handoffs are being written")
        }
        let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        var asking: UUID?
        if let asker {
            let prefix = asker.lowercased()
            let found = surfaces.filter { SessionPersistence.shortID(for: $0).hasPrefix(prefix) }
            guard found.count == 1, !prefix.isEmpty else {
                return refuse("pane \(asker) is not one of project \"\(project.name)\"'s panes")
            }
            asking = found[0]
        }
        let handoffs: HandoffRequest = handoff ? .manual : .none
        // The asking pane is busy running the command that asked, and a
        // resting Claude is handed off rather than ended.
        let quiet = force ? [] : panesHandingOffQuietly(surfaces, of: project, handoffs: handoffs,
                                                        reading: cliForegroundReading)
        if let refusal = cliRefusal(closing: surfaces.filter { $0 != asking && !quiet.contains($0) },
                                    force: force) { return refuse(refusal) }
        return .success(startHibernating(project, confirmIfBusy: false, handoffs: handoffs,
                                         compactingItself: asking))
    }

    /// Parks a project that moved to another Mac: hibernated with no
    /// handoffs, found by identity, since another project may share its
    /// name. An error, or nil.
    func parkMoved(_ project: ProjectRuntime) -> String? {
        guard workspace.projects.contains(where: { $0.id == project.id }) else { return "it is no longer here" }
        guard !project.isHome else { return "Home can't be hibernated" }
        guard !project.isHibernated, hibernationsInProgress[project.id] == nil else { return nil }
        if let ticket = startHibernating(project, confirmIfBusy: false, handoffs: .none, compactingItself: nil) {
            runHibernation(ticket)
        }
        return nil
    }

    /// Wake the named project (CLI, case-insensitive). Returns an error or nil.
    /// `movesView` false wakes it without selecting it (another Mac's window
    /// asking, phase 4): this Mac's screen stays where it is.
    func wakeProjectNamed(_ name: String, handoffs: HandoffWakeChoice = .resume,
                          movesView: Bool = true) -> String? {
        let matches = workspace.projects.filter { $0.name.lowercased() == name.lowercased() }
        guard let project = matches.first else { return "no project named \"\(name)\"" }
        guard matches.count == 1 else { return "\(matches.count) projects named \"\(name)\" — use the sidebar" }
        // Not put away yet: waking it is calling the hibernation off.
        if hibernationsInProgress[project.id] != nil {
            cancelHibernation(of: project.id, why: "woken from the CLI")
            return nil
        }
        guard project.isHibernated else { return "project \"\(project.name)\" is not hibernated" }
        guard movesView else {
            let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
            handoffWakeChoices.merge(Dictionary(uniqueKeysWithValues: panes.map { ($0, handoffs) })) { _, new in new }
            wakeProject(project, movesView: false)
            return nil
        }
        wakeProject(project, choosing: handoffs)
        return nil
    }

    /// Wakes a project with every pane's handoff coming back the same way.
    func wakeProject(_ project: ProjectRuntime, choosing choice: HandoffWakeChoice) {
        let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        wakeProject(project, choosing: Dictionary(uniqueKeysWithValues: panes.map { ($0, choice) }))
    }

    /// Wakes a project with each pane's handoff coming back as picked.
    private func wakeProject(_ project: ProjectRuntime, choosing choices: [UUID: HandoffWakeChoice]) {
        handoffWakeChoices.merge(choices) { _, new in new }
        wakeProject(project)
    }

    /// A wake somebody asked for in the GUI, away from the hibernated
    /// project's own screen (the sidebar, the palette). With handoffs to
    /// pick from it shows that screen instead of deciding for them.
    func wakeFromUI(_ project: ProjectRuntime, warned: Bool = false) {
        // Moved to another Mac: waking it here is allowed, said first. The
        // mark stays: the row keeps saying where the other copy is.
        if !warned, let mark = project.moved, mark.state == .moved, project.isHibernated,
           let window = view.window {
            let alert = NSAlert()
            alert.messageText = "Wake \(project.name) here?"
            alert.informativeText = Self.movedWarning(mark)
            alert.addButton(withTitle: "Wake Here")
            alert.addButton(withTitle: "Cancel")
            alert.beginSheetModal(for: window) { [weak self] response in
                guard response == .alertFirstButtonReturn, let self else { return }
                self.wakeFromUI(project, warned: true)
            }
            return
        }
        guard project.isHibernated, !tileMode,
              let index = workspace.projects.firstIndex(where: { $0.id == project.id }),
              !waitingHandoffs(for: project).isEmpty else {
            wakeProject(project)
            return
        }
        if index != workspace.activeIndex { selectProject(at: index) }
    }

    /// What waking a project moved to another Mac means, with its time.
    static func movedWarning(_ mark: ProjectMoveMark) -> String {
        ProjectMove.wakeWarning(machine: mark.machine,
                                time: DateFormatter.localizedString(from: mark.at, dateStyle: .medium, timeStyle: .short))
    }

    /// Toggles hibernate/wake for the project at `index` (sidebar menu).
    func toggleHibernation(at index: Int) {
        guard workspace.projects.indices.contains(index) else { return }
        let project = workspace.projects[index]
        if hibernationsInProgress[project.id] != nil {
            cancelHibernation(of: project.id, why: "toggled back from the sidebar")
        } else if project.isHibernated {
            wakeFromUI(project)
        } else {
            hibernateProject(project)
        }
    }

    /// Starts the auto-hibernation timer (safe to call repeatedly, e.g. on reload).
    func startHibernationTimer() {
        hibernationTimer?.invalidate()
        hibernationTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            self?.evaluateAutoHibernation()
        }
    }

    /// Projects with a pane on screen now: the active one and, while the grid
    /// is up, every project a tile shows. They are in use by definition.
    var projectsOnScreen: Set<UUID> {
        var ids: Set<UUID> = [workspace.activeProject.id]
        if tileMode {
            for id in tileFocusableIDs {
                if let project = workspace.project(containing: id) { ids.insert(project.id) }
            }
        }
        return ids
    }

    /// The project the keyboard is typing into: the focused tile's while the
    /// grid is up, the active one otherwise.
    var keyboardProject: ProjectRuntime? {
        if tileMode, let id = tileFocusedSurfaceID { return workspace.project(containing: id) }
        return workspace.activeProject
    }

    // MARK: - Spaces

    /// Creates a Space. Returns an error message, or nil on success.
    func createSpaceNamed(_ name: String, colorID: String?, glyph: String?) -> String? {
        guard workspace.createSpace(name: name, colorID: colorID, glyph: glyph) != nil else {
            return "a Space named \"\(name)\" already exists (or the name is blank)"
        }
        refreshSidebar()
        onWorkspaceDidChange?()
        return nil
    }

    func renameSpaceNamed(_ name: String, to newName: String) -> String? {
        guard let space = workspace.space(named: name) else {
            return "no Space named \"\(name)\""
        }
        guard workspace.renameSpace(id: space.id, to: newName) else {
            return "a Space named \"\(newName)\" already exists (or the name is blank)"
        }
        refreshSidebar()
        onWorkspaceDidChange?()
        return nil
    }

    func removeSpaceNamed(_ name: String) -> String? {
        guard let space = workspace.space(named: name) else {
            return "no Space named \"\(name)\""
        }
        workspace.removeSpace(id: space.id)
        rebuildSurfaceNodeView()
        refreshSidebar()
        onWorkspaceDidChange?()
        return nil
    }

    /// Moves a project into a Space, or out of every Space when `space` is nil.
    func moveProjectNamed(_ project: String, toSpace space: String?) -> String? {
        let matches = workspace.projects.filter { $0.name.lowercased() == project.lowercased() }
        guard let match = matches.first else { return "no project named \"\(project)\"" }
        guard matches.count == 1 else { return "\(matches.count) projects named \"\(project)\" — use the sidebar" }
        guard let index = workspace.projects.firstIndex(where: { $0 === match }) else {
            return "no project named \"\(project)\""
        }
        var spaceID: UUID?
        if let space {
            guard let found = workspace.space(named: space) else {
                return "no Space named \"\(space)\""
            }
            spaceID = found.id
        }
        guard workspace.assign(projectAt: index, to: spaceID) else {
            return "\"\(project)\" can't belong to a Space (Home, scratch terminals, "
                + "and clones are never members — a clone follows its source)"
        }
        rebuildSurfaceNodeView()
        refreshSidebar()
        onWorkspaceDidChange?()
        return nil
    }

    /// Hibernate every awake project in a Space (CLI `hibernate-space`). Reuses
    /// the existing per-project hibernate entry point, so session teardown and
    /// `reconcileSessions()` keep their usual behavior.
    func hibernateSpaceNamed(_ name: String, force: Bool, handoff: Bool = true) -> String? {
        guard let space = workspace.space(named: name) else {
            return "no Space named \"\(name)\""
        }
        let awake = workspace.projects(inSpace: space.id).filter { !$0.isHibernated }
        let handoffs: HandoffRequest = handoff ? .manual : .none
        let surfaces = awake.flatMap { project in
            let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
            let quiet = force ? [] : panesHandingOffQuietly(panes, of: project, handoffs: handoffs,
                                                            reading: cliForegroundReading)
            return panes.filter { !quiet.contains($0) }
        }
        // All or nothing: a Space half-hibernated by a refusal is worse than none.
        if let refusal = cliRefusal(closing: surfaces, force: force) { return refusal }
        for project in awake {
            hibernateProject(project, confirmIfBusy: false, handoffs: handoffs)
        }
        return nil
    }

    /// Wake every hibernated project in a Space (CLI `wake-space`).
    func wakeSpaceNamed(_ name: String, handoffs: HandoffWakeChoice = .resume) -> String? {
        guard let space = workspace.space(named: name) else {
            return "no Space named \"\(name)\""
        }
        for project in workspace.projects(inSpace: space.id) {
            cancelHibernation(of: project.id, why: "its Space was woken from the CLI")
            if project.isHibernated { wakeProject(project, choosing: handoffs) }
        }
        return nil
    }

    /// Sidebar drag/menu path: assign a project to a Space (nil = ungroup).
    func assignProject(at index: Int, to spaceID: UUID?) {
        guard workspace.assign(projectAt: index, to: spaceID) else { return }
        rebuildSurfaceNodeView()
        refreshSidebar()
        onWorkspaceDidChange?()
    }

    /// Sidebar header drag: reorder the Spaces themselves.
    func moveSpace(from: Int, to: Int) {
        workspace.moveSpace(from: from, to: to)
        rebuildSurfaceNodeView()
        refreshSidebar()
        onWorkspaceDidChange?()
    }

    /// Fold/unfold a Space. Persisted, so it goes through the model rather than
    /// living in the view like the Hibernating section's collapse state.
    func setSpaceCollapsed(_ id: UUID, _ collapsed: Bool) {
        workspace.setSpaceCollapsed(id: id, collapsed)
        refreshSidebar()
        onWorkspaceDidChange?()
    }

    /// "New Space…" from a project row's "Move to Space ▸" submenu — presents
    /// `SpaceSheet` with an empty name, creates the Space on save, and when
    /// `project` was passed (always true for this menu path) files that
    /// project into the new Space in the same step. A duplicate/blank name
    /// surfaces an alert rather than failing silently.
    ///
    /// Takes the `ProjectRuntime` itself rather than an index: the sheet is
    /// async, and control-socket handlers run on main and aren't blocked by a
    /// sheet-modal, so the workspace can be restructured while it's open (a
    /// background clone landing, `zetty remove-project`, a re-pin). An index
    /// captured before the sheet opened could silently name a different
    /// project by the time the completion handler runs; identity can't.
    func promptNewSpace(assigning project: ProjectRuntime?) {
        guard let window = view.window else { return }
        SpaceSheet.present(over: window, name: "", colorID: nil, glyph: nil) { [weak self] name, colorID, glyph in
            guard let self else { return }
            if let error = self.createSpaceNamed(name, colorID: colorID, glyph: glyph) {
                self.presentSpaceError(error, title: "Couldn\u{2019}t create Space")
                return
            }
            // Re-resolve the project's CURRENT index by identity — it may have
            // moved (or vanished) while the sheet was open. If it's gone,
            // still create the Space; just skip filing the wrong project.
            if let project, let projectIndex = self.workspace.projects.firstIndex(where: { $0 === project }),
               let space = self.workspace.space(named: name) {
                self.assignProject(at: projectIndex, to: space.id)
            }
        }
    }

    /// "Rename…" and "Edit Space…" both land here — the sheet's name field
    /// covers renaming, so there is only one editor. A duplicate/blank name
    /// surfaces an alert and leaves the Space untouched (including its color
    /// and glyph, so a rejected rename never silently applies the rest).
    func promptEditSpace(_ id: UUID) {
        guard let window = view.window,
              let space = workspace.spaces.first(where: { $0.id == id }) else { return }
        SpaceSheet.present(over: window, name: space.name, colorID: space.colorID, glyph: space.glyph) {
            [weak self] name, colorID, glyph in
            guard let self else { return }
            if name != space.name, let error = self.renameSpaceNamed(space.name, to: name) {
                self.presentSpaceError(error, title: "Couldn\u{2019}t rename Space")
                return
            }
            self.workspace.updateSpace(id: id, colorID: colorID, glyph: glyph)
            self.refreshSidebar()
            self.onWorkspaceDidChange?()
        }
    }

    /// "Delete Space…" — confirms first, stating plainly that member projects
    /// are KEPT and only the grouping is removed (the model's actual
    /// behavior, per `WorkspaceModel.removeSpace`).
    func confirmDeleteSpace(_ id: UUID) {
        guard let window = view.window,
              let space = workspace.spaces.first(where: { $0.id == id }) else { return }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Delete Space \u{201c}\(space.name)\u{201d}?"
        alert.informativeText = "Its projects are kept — only the Space grouping is removed;"
            + " they fall back to Projects."
        alert.addButton(withTitle: "Delete").hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel")
        let spaceName = space.name
        let confirm: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            _ = self?.removeSpaceNamed(spaceName)
        }
        alert.beginSheetModal(for: window, completionHandler: confirm)
    }

    private func presentSpaceError(_ text: String, title: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = text
        alert.addButton(withTitle: "OK")
        if let window = view.window { alert.beginSheetModal(for: window, completionHandler: nil) }
        else { alert.runModal() }
    }

    // MARK: - First-responder observation

    /// Starts (or restarts) KVO on `window.firstResponder`.
    ///
    /// When the first responder changes we walk its superview chain looking for
    /// a terminal view we recognise from the registry.  Finding one means the
    /// user clicked into that pane, so we update `paneTree.focusedSurfaceID`
    /// and redraw the focus highlights.
    private func startObservingFirstResponder() {
        guard let window = view.window else { return }
        firstResponderObservation = window.observe(
            \.firstResponder,
            options: [.new]
        ) { [weak self] _, _ in
            // observe is called on whatever thread AppKit uses; bounce to main.
            DispatchQueue.main.async {
                self?.handleFirstResponderChange()
            }
        }
    }

    private func handleFirstResponderChange() {
        guard let responder = view.window?.firstResponder as? NSView else { return }
        remoteSizeHandoff.engage(responder, typing: false)
        if let remoteProject, remoteProject.noteFirstResponder(responder) { return }
        // Walk the superview chain of the new first responder to find which
        // registry view it belongs to (the terminal view itself, or a child of it).
        if let surfaceID = registry.surfaceID(containing: responder) {
            // In tile mode a tile's body IS the pane's terminal view, and it
            // consumes its own mouse events — `TileView.mouseDown` never fires
            // for a click inside a sibling, so this observation is the only
            // signal that focus moved. Without it the accent border stayed on
            // the previously active tile while typing went to the new one.
            if tileMode {
                focusTile(surfaceID)
            } else {
                focusChanged(surfaceID: surfaceID)
            }
        }
    }

    // MARK: - Tree rendering

    /// Replaces the root content view with a freshly-built `SurfaceNodeView`
    /// derived from `paneTree.layout.root`.
    ///
    /// After building, prunes the registry to the UNION of surface IDs across
    /// ALL projects' ALL tabs — background tabs and projects keep their live
    /// PTY sessions alive.
    ///
    /// Declared `internal` so the `PaneActions` extension (same module) can call it.
    func rebuildSurfaceNodeView() {
        guard let container = contentContainer else { return }

        // Every structural change funnels through here, which makes it the one
        // reliable place to notice that a pane (and therefore a session) is
        // gone. Debounced, so a burst costs one `zmx list`. Wiring it here
        // rather than at each close site is deliberate: the two GUI close paths
        // were the ones that forgot, and left rogue shells behind.
        setNeedsSessionReconcile()
        // Any layout/tab change invalidates an active copy-mode session (its
        // selection and viewport-relative cursor no longer mean anything).
        exitCopyModeIfActive()
        // Same reasoning for the hover underline, which is parented to a
        // surface view that's about to be torn down.
        pathHover.reset()
        // File trees are recreated per rebuild; their FSEvents streams must not
        // outlive the views that own them.
        for leaf in rootContentView?.leafContainers() ?? [] { leaf.stopFileTreeWatching() }

        rootContentView?.removeFromSuperview()
        rootContentView = nil
        placeholderView?.removeFromSuperview()
        placeholderView = nil
        cloneWarningBanner?.removeFromSuperview()
        cloneWarningBanner = nil
        handoffBanner?.removeFromSuperview()
        handoffBanner = nil
        // The tile views belong in this teardown for the same reason as the
        // rest: this function owns everything it puts in the container. Leaving
        // them attached stranded a full-size view over the panes AND kept the
        // registry's terminal views parented inside it, which is what broke
        // normal mode.
        tileChooserView?.removeFromSuperview()
        tileChooserView = nil
        tileGridView?.removeFromSuperview()
        let remoteHadKeyboard = remoteProject.map { remote in
            (view.window?.firstResponder as? NSView)?.isDescendant(of: remote.view) == true
        } ?? false
        remoteProject?.view.removeFromSuperview()

        // Pin below the tab bar (28 pt), or to the top if there is no tab bar yet;
        // and above the status bar (if present), else to the container bottom.
        // The PILLS belong to the ACTIVE project and tile mode spans every
        // project, so a strip of one project's tabs above a grid of sixteen
        // unrelated panes names the wrong thing — they and `+` fold away. The
        // bar itself stays, because it carries the sidebar toggle and the tile
        // toggle, and hiding it took both with it.
        tabBarView?.isTileMode = tileMode
        var topGuide: NSLayoutYAxisAnchor = tabBarView?.bottomAnchor ?? container.topAnchor
        var bottomGuide = statusBarView?.topAnchor ?? container.bottomAnchor

        // The docked drawer — Sessions or the tile manager, never both —
        // mirroring how CloneWarningBanner slots in below
        // the top guide: above the status bar, below the terminal, and it
        // appears and disappears with the rebuild that every structural change
        // already funnels through.
        let dockedDrawer: NSView? = sessionsDrawerVisible ? sessionsDrawer : tileManagerDrawer
        if let drawer = dockedDrawer {
            drawer.removeFromSuperview()
            container.addSubview(drawer)
            // Its height is a PREFERENCE, capped against the container. A
            // required constant here becomes a window minimum — the trap this
            // window's 320pt floor has already been broken by three times —
            // and a 200pt drawer in a 320pt-tall window leaves no terminal.
            let preferred = drawer.heightAnchor.constraint(equalToConstant: 220)
            preferred.priority = .defaultLow
            NSLayoutConstraint.activate([
                drawer.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                drawer.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                drawer.bottomAnchor.constraint(equalTo: bottomGuide),
                preferred,
                drawer.heightAnchor.constraint(lessThanOrEqualTo: container.heightAnchor,
                                               multiplier: 0.45),
                // Small enough never to bind at the minimum window height.
                drawer.heightAnchor.constraint(greaterThanOrEqualToConstant: 80),
            ])
            bottomGuide = drawer.topAnchor
        }

        // Another Mac's project takes the pane area. The local panes stay
        // alive behind it, exactly as a background project's do.
        if let remote = shownRemoteProject {
            container.addSubview(remote.view)
            NSLayoutConstraint.activate([
                remote.view.topAnchor.constraint(equalTo: topGuide),
                remote.view.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                remote.view.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                remote.view.bottomAnchor.constraint(equalTo: bottomGuide),
            ])
            if remoteHadKeyboard, let terminal = remote.focusedTerminalView {
                view.window?.makeFirstResponder(terminal)
            }
            return
        }

        // A clone's working copy is disposable — slot a caution strip below the
        // tab bar and push the content (terminal OR hibernation placeholder)
        // down beneath it.
        if workspace.activeProject.cloneSource != nil {
            let clone = workspace.activeProject
            // Git clones expose the merge-guide button; non-git clones don't.
            let cloneGitDir = (clone.rootPath as NSString).appendingPathComponent(".git")
            let isGitClone = FileManager.default.fileExists(atPath: cloneGitDir)
            // Cheap, display-derived fallback only — the real branch is
            // resolved from the repo lazily when the popover opens (a
            // synchronous git spawn here would run on every chrome rebuild).
            let fallbackBranch = isGitClone
                ? (clone.name.split(separator: "/").last.map(String.init) ?? clone.name)
                : nil
            let banner = CloneWarningBanner(
                fallbackBranch: fallbackBranch,
                clonePath: isGitClone ? clone.rootPath : nil,
                sourcePath: isGitClone ? clone.cloneSource : nil)
            banner.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(banner)
            NSLayoutConstraint.activate([
                banner.topAnchor.constraint(equalTo: topGuide),
                banner.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                banner.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                banner.heightAnchor.constraint(equalToConstant: CloneWarningBanner.height),
            ])
            cloneWarningBanner = banner
            topGuide = banner.bottomAnchor
        }

        // The active project is on its way to being hibernated, or was left
        // awake because a handoff could not be written. Not in tile mode,
        // where the pane area belongs to every project at once; the sidebar
        // row says the same there.
        if !tileMode, let banner = makeHandoffBanner() {
            banner.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(banner)
            NSLayoutConstraint.activate([
                banner.topAnchor.constraint(equalTo: topGuide),
                banner.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                banner.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                banner.heightAnchor.constraint(equalToConstant: HandoffBanner.height),
            ])
            handoffBanner = banner
            topGuide = banner.bottomAnchor
        }

        // One decision, tested in ZettyCore: tile mode outranks the active
        // project, whose hibernation placeholder once replaced the grid and
        // stranded every tile pane outside the window.
        let paneArea = PaneAreaContent.resolve(
            tileMode: tileMode, hasOpenTileViews: !openTileViews.isEmpty,
            activeProjectHibernated: workspace.activeProject.isHibernated)

        // Active project hibernated → render a dormant placeholder (status +
        // Wake button) instead of terminal panes. Viewing never wakes it; the
        // button (or context menu / palette / CLI) is the intentional wake.
        if paneArea == .hibernationPlaceholder {
            let project = workspace.activeProject
            let placeholder = HibernationPlaceholderView(
                projectName: project.name,
                tabCount: project.tabList.trees.count,
                handoffs: waitingHandoffs(for: project),
                onWake: { [weak self] in self?.wakeProject(project) },
                onStart: { [weak self] start in self?.wakeProject(project, startingWith: start) },
                onDelete: { [weak self] handoff in self?.deleteHandoff(handoff) })
            placeholder.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(placeholder)
            NSLayoutConstraint.activate([
                placeholder.topAnchor.constraint(equalTo: topGuide),
                placeholder.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                placeholder.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                placeholder.bottomAnchor.constraint(equalTo: bottomGuide),
            ])
            placeholderView = placeholder
            pruneRegistry() // free the frozen surfaces
            onWorkspaceDidChange?()
            return
        }

        // Tile mode replaces the pane area, exactly where the hibernation
        // placeholder substitutes itself. Pruning needs no change: the
        // surfaces the grid shows are ones `allSurfaceIDs` already retains.
        if paneArea == .tileChooser {
            let chooser = TileChooserView(
                profiles: tileLibrary.profiles,
                onPickProfile: { [weak self] profile in
                    self?.openTileView(profileID: profile.id)
                },
                onCustom: { [weak self] in self?.newTileView() })
            tileGridView?.removeFromSuperview()
            tileGridView = nil
            container.addSubview(chooser)
            NSLayoutConstraint.activate([
                chooser.topAnchor.constraint(equalTo: topGuide),
                chooser.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                chooser.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                chooser.bottomAnchor.constraint(equalTo: bottomGuide),
            ])
            tileChooserView = chooser
            statusBarView?.setTiles(running: nil, idle: 0)
            pruneRegistry()
            onWorkspaceDidChange?()
            return
        }

        if paneArea == .tileGrid {
            let grid = tileGridView ?? TileGridView(
                // The ACTIVE PROFILE's grid, not the global key — that one is
                // only the default a new view is seeded with.
                rootProvider: { [weak self] in self?.activeTileProfile?.root ?? .slot },
                onCounts: { [weak self] running, idle in
                    self?.statusBarView?.setTiles(running: running, idle: idle)
                },
                onActivate: { [weak self] id in self?.focusTile(id) },
                onGoToPane: { [weak self] id in
                    self?.tileFocusedSurfaceID = id
                    self?.setTileMode(false)
                },
                onOpen: { [weak self] id, anchor in
                    self?.showEditorMenu(from: anchor, forSurface: id)
                },
                onRefresh: { [weak self] id in self?.refreshAgentPane(surfaceID: id) },
                onAttach: { [weak self] index in self?.presentTileAttachPicker(slot: index) },
                onDetach: { [weak self] index in
                    self?.removeTileSlot(at: index)
                },
                onSplit: { [weak self] index, direction in
                    self?.mutateActiveTileProfile { $0.split(at: index, direction: direction) }
                },
                onRemoveSplit: { [weak self] index in self?.collapseTileSlot(at: index) })
            grid.onEnd = { [weak self] id, index in self?.endTileSession(surfaceID: id, slot: index) }
            grid.onSetRatio = { [weak self] divider, ratio, isFinal in
                self?.mutateActiveTileProfile(persist: isFinal) {
                    $0.setRatio(atDivider: divider, to: ratio)
                }
            }
            grid.onAddProject = { [weak self] index in
                self?.presentAddProjectPanelForTile(slot: index)
            }
            grid.onWake = { [weak self] id in
                guard let self, let found = location(ofSurface: id) else { return }
                wakeProject(workspace.projects[found.projectIndex])
            }
            grid.onAccountClicked = { [weak self] _ in self?.onOpenAccountSettings?() }
            grid.onSwapSlots = { [weak self] source, target in
                self?.swapTileSlots(source, target)
            }
            grid.onDropSidebarTab = { [weak self] projectIndex, tabIndex, slot in
                self?.attachSidebarTabToTile(projectIndex: projectIndex,
                                             tabIndex: tabIndex, slot: slot) ?? false
            }
            tileGridView = grid
            container.addSubview(grid)
            NSLayoutConstraint.activate([
                grid.topAnchor.constraint(equalTo: topGuide),
                grid.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                grid.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                grid.bottomAnchor.constraint(equalTo: bottomGuide),
            ])
            grid.update(tiles: tileDescriptors(),
                        focused: tileFocusedSurfaceID,
                        emptyMessage: tileEmptyMessage())
            // New panes start their command at their real size, not later
            // (`SurfaceRegistry.newTerminalFrame`).
            container.layoutSubtreeIfNeeded()
            pruneRegistry()
            refreshFileTreeRoots()
            onWorkspaceDidChange?()
            DispatchQueue.main.async { [weak self] in self?.focusTileFirstResponder() }
            return
        }

        // A zoomed pane renders alone (tmux prefix+z). Background panes stay
        // alive — pruning uses the union of ALL surfaces, not the rendered node.
        let renderedNode: SurfaceNode
        if let zoomedID = paneTree.zoomedSurfaceID,
           let zoomed = paneTree.layout.surfaces.first(where: { $0.id == zoomedID }) {
            renderedNode = .leaf(zoomed)
        } else {
            renderedNode = paneTree.layout.root
        }

        let showsClose = paneTree.layout.surfaces.count > 1
        let newRoot = SurfaceNodeView(
            node: renderedNode,
            registry: registry,
            focusedSurfaceID: paneTree.focusedSurfaceID,
            showsClose: showsClose,
            paneActions: PaneActionWiring(
                onClose: { [weak self] id in self?.closePane(surfaceID: id) },
                onBreak: { [weak self] id in self?.breakPane(surfaceID: id) },
                onSplit: { [weak self] id, direction in
                    self?.splitPane(surfaceID: id, direction: direction)
                },
                onScrollToBottom: { [weak self] id in self?.scrollToBottom(surfaceID: id) },
                accountMenu: { [weak self] id in self?.accountMenuEntries(for: id) ?? [] },
                onSetAccount: { [weak self] id, accountID in
                    self?.respawnPane(surfaceID: id, accountID: accountID)
                },
                tileViewMenu: { [weak self] in self?.tileViewMenuEntries() ?? [] },
                onAddToTileView: { [weak self] surfaceID, profileID in
                    self?.addSurfaceToTileView(surfaceID, profileID: profileID)
                },
                canRefreshAgent: { [weak self] id in self?.canRefreshAgent(surfaceID: id) ?? false },
                onRefreshAgent: { [weak self] id in self?.refreshAgentPane(surfaceID: id) },
                canHandOffAgent: { [weak self] id in self?.canHandOffAgent(surfaceID: id) ?? false },
                handoffMenu: { [weak self] id in self?.agentHandoffMenu(for: id) ?? [] },
                onHandOff: { [weak self] id, name in self?.handOffAgentPane(surfaceID: id, to: name) },
                onOpen: { [weak self] id, anchor in
                    self?.showEditorMenu(from: anchor, forSurface: id)
                },
                canHibernate: { [weak self] id in
                    self?.workspace.project(containing: id).map { !$0.isHome } ?? false
                },
                onHibernate: { [weak self] id in
                    guard let self, let project = self.workspace.project(containing: id) else { return }
                    self.hibernateProject(project)
                }
            ),
            onRatioChange: { [weak self] path, ratio in
                // Write the dragged divider position back to the model (no
                // rebuild — the view already shows it) and autosave.
                guard let self else { return }
                if self.paneTree.layout.setRatio(at: path, to: ratio) {
                    self.onWorkspaceDidChange?()
                }
            },
            fileTree: FileTreeWiring(
                settings: { [weak self] in
                    self?.fileTreeSettingsProvider?() ?? FileTreeSettings()
                },
                onToggle: { [weak self] id in self?.toggleFileTree(for: id) },
                onWidthChange: { [weak self] id, width in
                    self?.setFileTreeWidth(width, for: id)
                },
                onPeek: { [weak self] path in
                    _ = self?.presentFileViewer(path: path, line: nil, column: nil)
                },
                onOpenInEditor: { [weak self] path in self?.openInConfiguredEditor(path) }
            )
        )
        newRoot.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(newRoot)

        NSLayoutConstraint.activate([
            newRoot.topAnchor.constraint(equalTo: topGuide),
            newRoot.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            newRoot.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            newRoot.bottomAnchor.constraint(equalTo: bottomGuide),
        ])
        rootContentView = newRoot
        // A new pane's view has no size until layout, and libghostty builds
        // its surface, starting the pane's command, at the first real one
        // (`SurfaceRegistry.newTerminalFrame`). Laying out now does that at
        // the pane's own size before this returns, which callers that check
        // `registry.isLive` straight after (`ensurePaneIsLive`) rely on.
        container.layoutSubtreeIfNeeded()

        // Keep any live surface owned by an awake project so background sessions
        // survive project/tab switches. Hibernated projects' surfaces are freed
        // because allSurfaceIDs excludes them.
        pruneRegistry()

        // Trees are recreated per rebuild; root them at their panes' cwds now
        // rather than waiting for the debounce, and let the expansion cache
        // restore whatever the user had open.
        refreshFileTreeRoots()

        // Any structural change (tab add/close, split/close, project add, switch)
        // funnels through here — autosave so disk reflects the current layout.
        onWorkspaceDidChange?()
        DispatchQueue.main.async { [weak self] in self?.logRenderedGeometry("rebuild") }
        // Panes left the screen or came onto it: a tab or project switch,
        // a split, tile mode.
        setNeedsPaneVisibility()
    }

    // MARK: - File tree

    /// Resolved `zetty-file-tree-*` settings, supplied by `AppDelegate`.
    var fileTreeSettingsProvider: (() -> FileTreeSettings)?

    /// Expansion memory, keyed by absolute root path so `cd`-ing back into a
    /// directory restores the shape the user had open.
    private var fileTreeExpansion = FileTreeExpansionCache()
    private var fileTreeRootWorkItem: DispatchWorkItem?

    /// How long a pane's cwd must settle before its tree re-roots. Agents `cd`
    /// several times a second; a tree that follows every hop is worse than no
    /// tree at all.
    private static let fileTreeRootDebounce: TimeInterval = 0.5

    /// Menu / ⌘↓ action: jumps the focused pane back to the live tail.
    ///
    /// Scrolling up in a long build log and then wanting "back to now" is
    /// otherwise a mouse gesture or a copy-mode round trip. Uses libghostty's
    /// own `scroll_to_bottom` — the same action copy mode calls on exit — so the
    /// viewport rejoins the tail exactly as it does there.
    @objc func scrollToBottom(_ sender: Any?) {
        if let remote = shownRemoteProject { return remote.scrollToBottom() }
        guard let id = paneTree.focusedSurfaceID else { return }
        scrollToBottom(surfaceID: id)
    }

    /// Surface-addressed variant used by a pane's gutter. Deliberately avoids
    /// changing the first responder, so scrolling an unfocused pane does not
    /// move keyboard focus away from the pane where the user is typing.
    private func scrollToBottom(surfaceID: UUID) {
        guard let view = registry.appTerminalView(for: surfaceID) else { return }
        view.performBindingAction("scroll_to_bottom")
    }

    /// Menu / ⇧⌘F action: toggles the focused pane's file tree.
    ///
    /// A native key equivalent rather than a prefix binding because the engine
    /// has no direct-binding table — in normal mode it only tests for the prefix
    /// chord and passes everything else through. `Ctrl+B e` remains the
    /// rebindable route.
    @objc func toggleFileTree(_ sender: Any?) {
        guard let id = paneTree.focusedSurfaceID else { return }
        toggleFileTree(for: id)
    }

    /// Shows or hides a pane's file tree, persisting the choice.
    ///
    /// Routes through `rebuildSurfaceNodeView()` — the established path for a
    /// structural change — after banking the outgoing tree's expansion state, so
    /// toggling off and on again doesn't lose the user's place.
    func toggleFileTree(for surfaceID: UUID) {
        if let leaf = rootContentView?.leafContainers().first(where: { $0.surfaceID == surfaceID }),
           let root = leaf.fileTreeCurrentRoot {
            fileTreeExpansion.record(root: root, expanded: leaf.fileTreeExpandedDirectories)
        }
        guard paneTree.layout.update(surfaceID: surfaceID, { $0.fileTreeVisible.toggle() })
        else { return }
        rebuildSurfaceNodeView()
    }

    /// Records a dragged width. Deliberately does NOT rebuild — a resize is not a
    /// structural change, and rebuilding mid-drag would fight the gesture.
    func setFileTreeWidth(_ width: Double, for surfaceID: UUID) {
        guard paneTree.layout.update(surfaceID: surfaceID, { $0.fileTreeWidth = width })
        else { return }
        onWorkspaceDidChange?()
    }

    /// Re-roots every visible tree at its pane's current cwd, debounced by
    /// `fileTreeRootDebounce`.
    func setNeedsFileTreeRootRefresh() {
        fileTreeRootWorkItem?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.refreshFileTreeRoots() }
        fileTreeRootWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.fileTreeRootDebounce,
                                      execute: work)
    }

    func refreshFileTreeRoots() {
        for leaf in rootContentView?.leafContainers() ?? [] where leaf.hasFileTree {
            guard let surface = paneTree.layout.surfaces.first(where: { $0.id == leaf.surfaceID })
            else { continue }
            let root = currentDirectory(for: surface)
            guard root != leaf.fileTreeCurrentRoot else { continue }
            // Bank what was open under the OLD root before moving.
            if let previous = leaf.fileTreeCurrentRoot {
                fileTreeExpansion.record(root: previous,
                                         expanded: leaf.fileTreeExpandedDirectories)
            }
            leaf.setFileTreeRoot(root, expanding: fileTreeExpansion.expanded(for: root))
        }
    }

    /// Opens `path` in the configured editor, falling back to the system default
    /// when no editor is configured or it has no line-addressing scheme.
    func openInConfiguredEditor(_ path: String) {
        let url = URL(fileURLWithPath: path)
        let configured = editorProvider?()?.trimmingCharacters(in: .whitespaces)
        guard let name = configured, !name.isEmpty, let editor = EditorCatalog.resolve(name) else {
            if !NSWorkspace.shared.open(url) {
                NSWorkspace.shared.activateFileViewerSelecting([url])
            }
            return
        }
        if let deepLink = EditorCatalog.openURL(for: editor, file: path, line: nil, column: nil) {
            NSWorkspace.shared.open(deepLink)
        } else {
            NSWorkspace.shared.open([url], withApplicationAt: editor,
                                    configuration: NSWorkspace.OpenConfiguration())
        }
    }

    // MARK: - Helpers

    /// Returns the `NSView` for the currently focused surface, if any.
    /// Declared `internal` so the `PaneActions` extension (same module) can call it.
    func focusedTerminalView() -> NSView? {
        if let remote = shownRemoteProject { return remote.focusedTerminalView }
        guard let surface = paneTree.focusedSurface else { return nil }
        return registry.terminalView(for: surface)
    }

    /// Returns the `NSView` for `surfaceID` if that surface is still in the
    /// active tab. Declared `internal` for the `PaneActions` extension.
    func terminalView(forSurface surfaceID: UUID) -> NSView? {
        guard let surface = paneTree.layout.surfaces.first(where: { $0.id == surfaceID })
        else { return nil }
        return registry.terminalView(for: surface)
    }

    // MARK: - Focus tracking

    /// Called whenever the KVO observer detects a first-responder change to a
    /// known terminal view.
    ///
    /// Updates `paneTree.focusedSurfaceID` and re-renders so the focus
    /// highlight moves to the newly focused leaf.
    private func focusChanged(surfaceID: UUID) {
        // Visiting a needs-attention pane marks it read — even when the pane
        // was already this tab's focused surface (early return below).
        acknowledgeAttention(for: surfaceID)
        guard paneTree.focusedSurfaceID != surfaceID else { return }
        // Focus moving to a different pane abandons an active copy-mode session.
        if copyMode.activeSurfaceID != nil, copyMode.activeSurfaceID != surfaceID {
            exitCopyModeIfActive()
        }
        paneTree.focus(surfaceID)
        // Update the highlight IN PLACE — do NOT rebuild. Rebuilding re-parents the
        // live terminal views, which resigns the clicked pane's first responder so
        // it never actually takes keyboard focus (highlight without an active cursor).
        rootContentView?.updateFocus(paneTree.focusedSurfaceID)
        // The active tab's name follows its focused pane's title.
        refreshTabBar()
        refreshSidebar()
    }
}

// MARK: - NSMenuItemValidation

extension TerminalViewController: NSMenuItemValidation {
    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        // Another Mac's project answers for itself before any check below,
        // which reads the hidden local workspace: a wired edit greyed by the
        // local tab would let its chord fall through to the remote terminal.
        if isShowingRemoteProject, let action = menuItem.action {
            if isUnavailableWhileRemote(action) { return false }
            if isRemoteEditSelector(action) { return true }
        }
        if menuItem.action == #selector(removeProject(_:)) {
            return workspace.projects.count > 1
        }
        if menuItem.action == #selector(breakPaneIntoTab(_:)) {
            return workspace.activeTabList.activeTree.layout.surfaces.count > 1
        }
        // ⌘1…⌘9 and ⌘{ / ⌘} act on tile views while the grid is up, so the
        // menu says so rather than promising a tab.
        if menuItem.action == #selector(selectTabByNumber(_:)) {
            menuItem.title = tileMode ? "Select Tile View \(menuItem.tag + 1)"
                                      : "Select Tab \(menuItem.tag + 1)"
            return tileMode ? openTileViews.indices.contains(menuItem.tag) : true
        }
        if menuItem.action == #selector(selectNextTab(_:)) {
            menuItem.title = tileMode ? "Select Next Tile View" : "Select Next Tab"
        }
        if menuItem.action == #selector(selectPreviousTab(_:)) {
            menuItem.title = tileMode ? "Select Previous Tile View" : "Select Previous Tab"
        }
        return true
    }
}


/// A `zetty tiles` refusal, carrying the message the CLI prints.
struct TileCommandFailure: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}
