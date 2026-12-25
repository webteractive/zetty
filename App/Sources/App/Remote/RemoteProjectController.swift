import AppKit
import ZettyCore
import ZettyGhostty

/// Shows one of another Mac's projects in this window: the active tab's
/// splits, each pane a `zetty attach` relay to that Mac.
///
/// It owns a registry of its own, so a remote pane never enters the
/// workspace, the session reconcile or zmx: nothing here can end a session on
/// the other Mac, only the relays. The tab strip is the window's own, fed
/// `tabTitles` and `selectedTabIndex` read-only.
///
/// What the viewer looks at — tab and focused pane — is remembered per
/// project, in memory, and never sent: the other Mac's window doesn't move.
///
/// A project left behind keeps its panes connected for a while
/// (`RemotePaneRetention`), so coming back shows them as they are instead of
/// dialling every pane again and replaying its scrollback.
@MainActor
final class RemoteProjectController {
    let view = NSView()

    /// The window refreshes its tab strip and status bar on this: the tab
    /// titles, the selection or the focused pane changed.
    var onChange: (() -> Void)?

    private let registry = SurfaceRegistry()
    private let zettyExecutable: String
    /// The bundled `zetty-rs`, beside the app's binary: a server pane's relay.
    private var zettyRsExecutable: String {
        URL(fileURLWithPath: zettyExecutable).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Helpers/zetty-rs").path
    }
    private var ids = RemoteSurfaceIDs()

    private(set) var machine: RemoteMachine?
    private(set) var projectID: String?
    /// The project's name as last seen, for the "isn't open" placeholder.
    private var projectName: String?

    private struct ViewerState {
        var tab: Int
        var pane: String?
        /// The pane zoomed in this window only, never sent (phase 4).
        var zoomed: String? = nil
    }
    private var viewerStates: [String: ViewerState] = [:]

    /// What the pane view was built from; an update rebuilds it only when
    /// this changes, so a title tick never re-parents a terminal.
    private struct Shown: Equatable {
        let machine: String
        let project: String
        let tab: Int
        let layout: PaneLayout?
        let panes: [String]
        let zoomed: String?
        /// That Mac takes commands, so the pane buttons edit it (phase 4).
        let editable: Bool
    }
    private var shown: Shown?
    private var tree: Layout?
    /// The shown tab's whole layout, which `tree` is not while zoomed.
    private var fullTree: Layout?
    private var nodeView: SurfaceNodeView?
    private var placeholder: NSView?

    /// Remote pane per local surface, for the relay command and the status bar.
    private var paneBySurface: [UUID: StatusSnapshot.Pane] = [:]
    /// What each surface's relay was started with; teardown kills by this.
    private var relayTargets = RelayTargets()
    /// When each surface's relay command was built (`announceFocus`).
    private var startedAt: [UUID: Date] = [:]
    /// Until the relay sets raw mode, the pane's tty is cooked and echoes a
    /// focus marker as `^[_zetty-focus^[\`. A refusal leaves that on screen.
    /// A new relay's first attach takes the size by itself anyway.
    private static let focusQuietPeriod: TimeInterval = 2
    /// What each surface's relay was last told: on screen or not
    /// (`updateVisibility`). A new relay starts out shown.
    private var toldShown: [UUID: Bool] = [:]
    private var focusedSurfaceID: UUID?
    /// Surfaces whose relay is being ended; freed after the drain.
    private var awaitingTeardown: Set<UUID> = []

    /// Projects left recently whose panes are still connected, out of view.
    private var kept: [RemotePaneRetention.Kept] = []
    private var keptIDs: Set<UUID> { Set(kept.flatMap(\.surfaces.values)) }
    /// The other Macs as last reported, which decide what stays kept.
    private var machines: [RemoteMachine] = []
    private var pruneTimer: Timer?

    private(set) var tabTitles: [String] = []
    private(set) var selectedTabIndex = 0

    /// Set by the view controller, which owns the sending: an edit made from
    /// a pane's own buttons or menu (phase 4).
    var onEdit: ((RemoteViewAction) -> Void)?
    /// Set by the view controller: a pane's scroll-to-bottom button.
    var onScrollToBottom: (() -> Void)?
    /// Pending edits per `machineStableID/projectID`, each kept until that
    /// Mac's snapshot shows the result (`RemoteEditTracker`).
    private var trackers: [String: RemoteEditTracker] = [:]
    private var expiryTimer: Timer?
    private weak var notice: NSView?
    private var noticeTimer: Timer?

    init(zettyExecutable: String, terminalConfiguration: TerminalConfiguration?) {
        self.zettyExecutable = zettyExecutable
        view.wantsLayer = true
        view.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        view.translatesAutoresizingMaskIntoConstraints = false
        registry.terminalTheme = ZTheme.current.terminalTheme()
        registry.terminalConfiguration = terminalConfiguration
        // Never nil: a surface with no command gets this Mac's login shell.
        registry.surfaceCommand = { [weak self] surface in self?.command(for: surface) ?? "/usr/bin/false" }
        registry.surfaceEnvironment = { [weak self] _ in
            // The relay dials this app's port, moved or not, even if the
            // pane's login shell would not pass the variable on.
            self?.machine.map {
                var env = ["ZETTY_REMOTE_MACHINE": $0.name, RemoteProtocol.portVariable: String(RemoteProtocol.port)]
                // A server pane's relay (zetty-rs) finds this Mac's server
                // where the app does.
                if ServerPeerMachines.peer(of: $0) != nil, let dir = ServerServiceRunner.serverDir {
                    env["ZETTY_SERVER_DIR"] = dir
                }
                return env
            }
        }
        // `onSurfacesRemoved` stays nil: freeing a remote surface ends only
        // its relay, never a session.
    }

    /// The command line can't quote, so the machine's name (which may have
    /// spaces) travels in the environment and only the target is an argument.
    private func command(for surface: Surface) -> String? {
        if let machine, ServerPeerMachines.peer(of: machine) != nil, let peer = machine.address,
           let pane = paneBySurface[surface.id] {
            // Another machine's server (7n): through this Mac's, by name.
            relayTargets.record(surface.id, address: peer, pane: pane.id)
            startedAt[surface.id] = Date()
            toldShown[surface.id] = nil
            return RemoteAttachTarget.serverRelayCommand(executable: zettyRsExecutable, peer: peer, pane: pane.id)
                ?? "/usr/bin/false"
        }
        guard let address = machine?.address, let pane = paneBySurface[surface.id] else { return nil }
        relayTargets.record(surface.id, address: address, pane: pane.id)
        startedAt[surface.id] = Date()
        toldShown[surface.id] = nil
        return RemoteAttachTarget.paneCommand(executable: zettyExecutable, address: address, pane: pane.id)
    }

    var focusedPane: StatusSnapshot.Pane? {
        focusedSurfaceID.flatMap { paneBySurface[$0] }
    }

    /// What `zetty remote list` says about this view, nil when nothing shows.
    var report: RemoteMachinesReport.Shown? {
        guard let machine, let projectID else { return nil }
        let project = machine.workspace?.projects.first { ($0.id ?? $0.name) == projectID }
        let message = placeholder?.subviews.compactMap { $0 as? NSTextField }.first?.stringValue
        return .init(machineID: machine.stableID, machine: machine.name, projectID: projectID,
                     project: project?.name ?? projectName, tab: selectedTabIndex,
                     panes: message == nil ? shown?.panes ?? [] : [], placeholder: message)
    }

    // MARK: - Showing

    func show(_ machine: RemoteMachine, projectID: String) {
        if self.machine?.stableID != machine.stableID || self.projectID != projectID {
            // Take the project being returned to out of `kept` BEFORE keeping
            // the one being left: `keepShown` prunes to the surface cap,
            // most recently left first, and would free the very project about
            // to be shown, which then reconnected from scratch (bug hunt,
            // 2026-11-13).
            // Out of `kept`, its panes would look unowned to `keepShown`,
            // which frees what no project holds: after `close()` nothing
            // shows, so it freed exactly these (85cc88c, caught by
            // remote-e2e's "coming back" check). Spare them.
            let back = kept.firstIndex(where: { $0.machine == machine.stableID && $0.project == projectID })
                .map { kept.remove(at: $0) }
            keepShown(sparing: back.map { Set($0.surfaces.values) } ?? [])
            projectName = nil
            if let back {
                // Its relays can't follow the Mac to a new address.
                if back.address != machine.address { release(Set(back.surfaces.values)) }
                schedulePrune()
            }
        }
        self.machine = machine
        self.projectID = projectID
        render()
    }

    func update(_ machine: RemoteMachine) {
        guard machine.stableID == self.machine?.stableID, machine != self.machine else { return }
        self.machine = machine
        noteSnapshot(of: machine)
        render()
        applyPending()
    }

    /// Leaves the view. Its panes stay connected out of view while
    /// `RemotePaneRetention` allows; remembered tabs and focus stay too.
    func close() {
        keepShown()
        machine = nil
        projectID = nil
        projectName = nil
        tabTitles = []
    }

    /// The other Macs changed: drops kept panes they no longer allow.
    func noteMachines(_ machines: [RemoteMachine]) {
        self.machines = machines
        prune()
    }

    private var stateKey: String? {
        guard let machine, let projectID else { return nil }
        return "\(machine.stableID)/\(projectID)"
    }

    private func render() {
        guard let machine, let projectID else { return }
        // Only while its feed is live: the address is the one that feed
        // reached, so a relay never dials a stale one.
        guard machine.state == .online, machine.address != nil else {
            showPlaceholder("\(machine.name) is offline. Its panes open here when it's back.")
            return
        }
        // A server whose name can't go into a relay line: say so here,
        // rather than build panes whose relay never starts.
        if ServerPeerMachines.peer(of: machine) != nil, let peer = machine.address,
           !RemoteAttachTarget.isUsableServerPeer(peer) {
            showPlaceholder("\(machine.name)'s panes can't be opened here: Zetty takes a server's name only "
                + "as letters, digits and dashes")
            return
        }
        let project = machine.workspace?.projects.first { ($0.id ?? $0.name) == projectID }
        if let project { projectName = project.name }
        if let project, project.hibernated {
            // Listed since phase 4, so it can be woken from here.
            let reason = RemoteViewEdit.unavailableReason(.wake, machine: machine, project: project.name)
            showPlaceholder("\(project.name) is hibernated on \(machine.name)", wake: .init(unavailable: reason))
            return
        }
        guard let project, !project.tabs.isEmpty else {
            showPlaceholder("\(projectName ?? "That project") isn't open on \(machine.name) any more")
            return
        }

        let key = "\(machine.stableID)/\(projectID)"
        var state = viewerStates[key]
            ?? ViewerState(tab: project.tabs.firstIndex(where: \.isActive) ?? 0, pane: nil)
        state.tab = min(max(state.tab, 0), project.tabs.count - 1)
        viewerStates[key] = state
        let tab = project.tabs[state.tab]

        tabTitles = project.tabs.map(\.title)
        selectedTabIndex = state.tab
        // Broadcast follows its tab's panes and ends with that tab, so it
        // never comes back on in a tab that later takes that tab's place.
        if let binding = broadcastBinding, binding.project == key {
            broadcastBinding = binding.following(project)
        }

        // Every pane of the project keeps its relay while the project shows,
        // so switching back to a tab doesn't replay its scrollback.
        var keep: Set<UUID> = []
        for each in project.tabs {
            for pane in each.panes {
                let id = ids.id(machine: machine.stableID, pane: pane.id)
                paneBySurface[id] = pane
                keep.insert(id)
            }
        }
        release(registry.liveIDs.subtracting(keep).subtracting(keptIDs))

        // A zoomed pane that left the tab unzooms.
        if let zoomed = state.zoomed, !tab.panes.contains(where: { $0.id == zoomed }) {
            state.zoomed = nil
            viewerStates[key] = state
        }
        let next = Shown(machine: machine.stableID, project: projectID, tab: state.tab,
                         layout: tab.layout, panes: tab.panes.map(\.id), zoomed: state.zoomed,
                         editable: machine.takesCommands)
        if next != shown || nodeView == nil {
            rebuild(tab: tab, state: state, shown: next)
        } else {
            // Same panes; only titles or directories moved. The tab strip and
            // status bar no-op on unchanged input.
            onChange?()
        }
    }

    private func rebuild(tab: StatusSnapshot.Tab, state: ViewerState, shown next: Shown) {
        guard let machine,
              let root = PaneLayout.surfaceTree(for: tab, ids: &ids, machine: machine.stableID) else {
            showPlaceholder("\(projectName ?? "That project") isn't open on \(machine?.name ?? "that Mac") any more")
            return
        }
        let full = Layout(root: root)
        let zoomedSurface = state.zoomed.flatMap { pane in
            full.surfaces.first { $0.id == ids.id(machine: machine.stableID, pane: pane) }
        }
        let layout = zoomedSurface.map { Layout(root: .leaf($0)) } ?? full
        let shownRoot = zoomedSurface.map { SurfaceNode.leaf($0) } ?? root
        let surfaces = layout.surfaces.map(\.id)
        let remembered = state.pane.map { ids.id(machine: machine.stableID, pane: $0) }
        let theirs = tab.panes.first(where: \.isFocused).map { ids.id(machine: machine.stableID, pane: $0.id) }
        focusedSurfaceID = [remembered, theirs].compactMap { $0 }.first(where: surfaces.contains) ?? surfaces.first

        clearContent()
        let node = SurfaceNodeView(node: shownRoot, registry: registry, focusedSurfaceID: focusedSurfaceID,
                                   showsClose: next.editable && tab.panes.count > 1,
                                   paneActions: next.editable ? paneActionWiring() : nil)
        pin(node)
        nodeView = node
        tree = layout
        fullTree = full
        shown = next
        rememberFocus()
        onChange?()
        focusTerminal()
        applyPending()
        DispatchQueue.main.async { [weak self] in
            self?.updateVisibility(isOnScreen: TerminalViewController.isOnScreen)
        }
    }

    /// A hibernated project's Wake button; `unavailable` disables it with
    /// that hint as its tooltip.
    struct WakeButton: Equatable {
        let unavailable: String?
    }
    private var placeholderWake: WakeButton?
    private lazy var wakeAction = ButtonAction { [weak self] in self?.onEdit?(.wake) }

    private func showPlaceholder(_ message: String, wake: WakeButton? = nil) {
        if let label = placeholder?.subviews.compactMap({ $0 as? NSTextField }).first,
           label.stringValue == message, placeholderWake == wake {
            return
        }
        releaseAll()
        tabTitles = []
        placeholderWake = wake
        let placeholder = Self.makePlaceholder(message, wake: wake, target: wakeAction)
        pin(placeholder)
        self.placeholder = placeholder
        onChange?()
    }

    private func clearContent() {
        nodeView?.removeFromSuperview()
        nodeView = nil
        placeholder?.removeFromSuperview()
        placeholder = nil
        placeholderWake = nil
        shown = nil
        tree = nil
        fullTree = nil
    }

    private func pin(_ content: NSView) {
        content.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(content)
        NSLayoutConstraint.activate([
            content.topAnchor.constraint(equalTo: view.topAnchor),
            content.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            content.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
    }

    /// Centred like the hibernation placeholder, from `ZTheme` only. A
    /// hibernated project gets a Wake button under the message.
    private static func makePlaceholder(_ message: String, wake: WakeButton?,
                                        target: ButtonAction) -> NSView {
        let box = NSView()
        let label = NSTextField(wrappingLabelWithString: message)
        label.font = ZTheme.chromeFont(size: 14, weight: .semibold)
        label.textColor = ZTheme.current.fg3Color
        label.alignment = .center
        label.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: box.centerXAnchor),
            label.centerYAnchor.constraint(equalTo: box.centerYAnchor),
            label.leadingAnchor.constraint(greaterThanOrEqualTo: box.leadingAnchor, constant: 24),
            label.trailingAnchor.constraint(lessThanOrEqualTo: box.trailingAnchor, constant: -24),
        ])
        if let wake {
            let button = NSButton(title: "Wake", target: target, action: #selector(ButtonAction.fire))
            button.bezelStyle = .rounded
            button.font = ZTheme.chromeFont(size: 13, weight: .medium)
            button.isEnabled = wake.unavailable == nil
            button.toolTip = wake.unavailable
            button.translatesAutoresizingMaskIntoConstraints = false
            box.addSubview(button)
            NSLayoutConstraint.activate([
                button.centerXAnchor.constraint(equalTo: box.centerXAnchor),
                button.topAnchor.constraint(equalTo: label.bottomAnchor, constant: 12),
            ])
        }
        return box
    }


    // MARK: - Focus and navigation

    /// The terminal that should take the keyboard, if a pane view is up.
    var focusedTerminalView: NSView? {
        guard nodeView != nil, let id = focusedSurfaceID,
              let surface = tree?.surfaces.first(where: { $0.id == id }) else { return nil }
        return registry.terminalView(for: surface)
    }

    private func focusTerminal() {
        guard let terminal = focusedTerminalView else { return }
        view.window?.makeFirstResponder(terminal)
    }

    /// A click moved the window's first responder. True when it landed in one
    /// of these panes, which then takes the focus.
    func noteFirstResponder(_ responder: NSView) -> Bool {
        guard let id = registry.surfaceID(containing: responder) else { return false }
        guard tree?.surfaces.contains(where: { $0.id == id }) == true else { return true }
        if id != focusedSurfaceID { setFocus(id, moveResponder: false) }
        return true
    }

    func isRemoteSurface(_ responder: NSView) -> Bool {
        registry.surfaceID(containing: responder) != nil
    }

    /// Tells each pane's relay whether its view is on screen, when that
    /// changed: a server pane's session takes the smallest size among the
    /// views shown. A relay younger than `focusQuietPeriod` waits for a later
    /// pass (the 3s poll), since its tty may still echo the marker.
    func updateVisibility(isOnScreen: (NSView) -> Bool) {
        let now = Date()
        for (id, started) in startedAt {
            let onScreen = registry.existingView(id).map(isOnScreen) ?? false
            guard onScreen != (toldShown[id] ?? true),
                  now.timeIntervalSince(started) >= Self.focusQuietPeriod,
                  let surface = fullTree?.surfaces.first(where: { $0.id == id }) else { continue }
            let marker = onScreen ? RemoteSizeHandoff.shownMarker : RemoteSizeHandoff.hiddenMarker
            if registry.sendText(marker, to: surface) { toldShown[id] = onScreen }
        }
    }

    /// Tells the relay in the pane holding `responder` that the user came to
    /// it, so it takes the session's size (`RelaySizeDriver`).
    func announceFocus(_ responder: NSView) {
        guard let id = registry.surfaceID(containing: responder),
              let surface = tree?.surfaces.first(where: { $0.id == id }),
              startedAt[id].map({ Date().timeIntervalSince($0) >= Self.focusQuietPeriod }) ?? true
        else { return }
        registry.sendText(RemoteSizeHandoff.focusMarker, to: surface)
    }

    private func setFocus(_ id: UUID, moveResponder: Bool) {
        focusedSurfaceID = id
        nodeView?.updateFocus(id)
        rememberFocus()
        if moveResponder { focusTerminal() }
        onChange?()
    }

    private func rememberFocus() {
        guard let key = stateKey else { return }
        viewerStates[key]?.pane = focusedPane?.id
    }

    func selectTab(at index: Int) {
        guard let key = stateKey, tabTitles.indices.contains(index), index != selectedTabIndex else { return }
        viewerStates[key]?.tab = index
        viewerStates[key]?.pane = nil
        viewerStates[key]?.zoomed = nil
        render()
    }

    func perform(_ effect: RemoteModeBindings.Effect) {
        switch effect {
        case .focus(let direction):
            guard let tree, let current = focusedSurfaceID,
                  let next = tree.neighbor(of: current, direction: direction) else { return }
            setFocus(next, moveResponder: true)
        case .cycleFocus:
            guard let surfaces = tree?.surfaces.map(\.id), surfaces.count > 1,
                  let current = focusedSurfaceID, let at = surfaces.firstIndex(of: current) else { return }
            setFocus(surfaces[(at + 1) % surfaces.count], moveResponder: true)
        case .nextTab:
            guard !tabTitles.isEmpty else { return }
            selectTab(at: (selectedTabIndex + 1) % tabTitles.count)
        case .previousTab:
            guard !tabTitles.isEmpty else { return }
            selectTab(at: (selectedTabIndex - 1 + tabTitles.count) % tabTitles.count)
        case .selectTab(let number):
            selectTab(at: number - 1)
        case .passThrough, .unavailable:
            break
        // Handled by the view controller, which owns the sending (phase 4).
        case .edit, .zoom, .broadcastTab:
            break
        }
    }

    /// Types `text` into the focused remote pane, as if typed there.
    func sendText(_ text: String) {
        guard let id = focusedSurfaceID, let surface = tree?.surfaces.first(where: { $0.id == id }) else { return }
        registry.sendText(text, to: surface)
    }

    // MARK: - Editing that Mac's project (phase 4)

    /// The shown project as that Mac's last snapshot has it, hibernated or not.
    var shownProject: StatusSnapshot.Project? {
        guard let machine, let projectID else { return nil }
        return machine.workspace?.projects.first { ($0.id ?? $0.name) == projectID }
    }

    /// The tab this window shows of it.
    var shownTab: StatusSnapshot.Tab? {
        guard let tabs = shownProject?.tabs, tabs.indices.contains(selectedTabIndex) else { return nil }
        return tabs[selectedTabIndex]
    }

    /// The shown project as an edit's target, captured when the edit is made.
    var shownTarget: RemoteEditTarget? {
        guard let machine, let projectID, let project = shownProject else { return nil }
        return RemoteEditTarget(machineID: machine.stableID, machineName: machine.name,
                                projectKey: projectID, projectName: project.name)
    }

    /// Marks the edit pending in that project (`key`, as `RemoteEditTarget`
    /// names it); nil when that mark is already pending (the caller beeps and
    /// sends nothing). The key and mark come back with the answer, which may
    /// arrive after the view moved on.
    func beginEdit(_ action: RemoteViewAction, key: String,
                   project: StatusSnapshot.Project) -> (key: String, mark: RemoteEditTracker.Mark)? {
        var tracker = trackers[key] ?? RemoteEditTracker()
        let mark = tracker.mark(for: action, in: project)
        guard tracker.begin(action, mark: mark, project: project, now: Date()) else { return nil }
        trackers[key] = tracker
        applyPending()
        return (key, mark)
    }

    func editAnswered(key: String, mark: RemoteEditTracker.Mark, response: ControlResponse) {
        // The snapshot holding a new pane often beats its answer, and none
        // need follow soon: the answer then follows the pane itself.
        if let followed = trackers[key]?.answered(mark, response, now: Date()) {
            follow(followed, key: key)
        }
        applyPending()
    }

    /// Makes `pane` this window's selected tab and focused pane in that project.
    private func follow(_ pane: String, key: String) {
        guard let machine, key.hasPrefix(machine.stableID + "/") else { return }
        let projectID = String(key.dropFirst(machine.stableID.count + 1))
        guard let project = machine.workspace?.projects.first(where: { ($0.id ?? $0.name) == projectID }),
              let tab = project.tabs.firstIndex(where: { $0.panes.contains { $0.id == pane } }) else { return }
        viewerStates[key] = ViewerState(tab: tab, pane: pane)
        guard key == stateKey else { return }
        // The snapshot that brought the pane may have drawn it already: the
        // view is then unchanged, so a render alone would keep the old focus.
        if shown?.tab == tab, let surface = tree?.surfaces.first(where: { paneBySurface[$0.id]?.id == pane }) {
            setFocus(surface.id, moveResponder: true)
        } else {
            render()
        }
    }

    /// Feeds each pending project of that Mac its new snapshot. A pane an
    /// edit created (new tab, split, break) becomes this window's selected
    /// tab and focused pane once the snapshot has it.
    private func noteSnapshot(of machine: RemoteMachine) {
        let prefix = machine.stableID + "/"
        for key in trackers.keys where key.hasPrefix(prefix) {
            let projectID = String(key.dropFirst(prefix.count))
            let project = machine.workspace?.projects.first { ($0.id ?? $0.name) == projectID }
            guard let followed = trackers[key]?.saw(project, now: Date()), let project,
                  let tab = project.tabs.firstIndex(where: { $0.panes.contains { $0.id == followed } }) else { continue }
            viewerStates[key] = ViewerState(tab: tab, pane: followed)
        }
    }

    /// Dims what is pending in the shown tab, and keeps the expiry ticking
    /// while anything anywhere is pending.
    private func applyPending() {
        let pending = stateKey.flatMap { trackers[$0]?.pending } ?? []
        let tabPending = shownTab?.panes.first.map { pending.contains(.tab($0.id)) } ?? false
        for leaf in nodeView?.leafContainers() ?? [] {
            let pane = paneBySurface[leaf.surfaceID]?.id
            let dim = tabPending || pane.map { pending.contains(.pane($0)) } ?? false
            leaf.alphaValue = dim ? Self.pendingAlpha : 1
        }
        let any = trackers.values.contains { !$0.pending.isEmpty }
        if any, expiryTimer == nil {
            expiryTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.expireEdits() }
            }
        } else if !any {
            expiryTimer?.invalidate()
            expiryTimer = nil
        }
    }

    private static let pendingAlpha: CGFloat = 0.5

    private func expireEdits() {
        let now = Date()
        for key in trackers.keys { trackers[key]?.expire(now: now) }
        trackers = trackers.filter { !$0.value.pending.isEmpty }
        applyPending()
    }

    /// One line at the foot of the focused pane, gone after a few seconds:
    /// why an edit didn't happen. Never a modal. Parented onto the terminal
    /// view, as the restart cover is, because a Metal-backed surface draws
    /// over a view that is merely beside it.
    /// `host` puts it elsewhere: an answer that comes back after the window
    /// left this view shows on what the window shows now, never lost.
    func showNotice(_ text: String, on host: NSView? = nil) {
        hideNotice()
        let host = host ?? focusedTerminalView ?? view
        let box = NSView()
        box.wantsLayer = true
        box.layer?.cornerRadius = 8
        box.layer?.backgroundColor = ZTheme.current.bg3Color.cgColor
        box.layer?.borderColor = ZTheme.current.borderColor.cgColor
        box.layer?.borderWidth = 1
        box.translatesAutoresizingMaskIntoConstraints = false
        let label = NSTextField(wrappingLabelWithString: text)
        label.font = ZTheme.chromeFont(size: 12, weight: .medium)
        label.textColor = ZTheme.current.fgColor
        label.maximumNumberOfLines = 3
        label.lineBreakMode = .byTruncatingTail
        label.translatesAutoresizingMaskIntoConstraints = false
        // Never a floor for the window (chrome-layout.md): the label gives way
        // to any width, and nothing here is wider than the pane allows.
        label.setContentCompressionResistancePriority(.init(249), for: .horizontal)
        label.setContentHuggingPriority(.init(249), for: .horizontal)
        box.addSubview(label)
        host.addSubview(box)
        let preferred = box.widthAnchor.constraint(equalToConstant: 520)
        preferred.priority = .init(250)
        NSLayoutConstraint.activate([
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 8),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -8),
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 12),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -12),
            box.centerXAnchor.constraint(equalTo: host.centerXAnchor),
            box.bottomAnchor.constraint(equalTo: host.bottomAnchor, constant: -16),
            box.widthAnchor.constraint(lessThanOrEqualTo: host.widthAnchor, constant: -32),
            preferred,
        ])
        notice = box
        noticeTimer = Timer.scheduledTimer(withTimeInterval: Self.noticeDuration, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.hideNotice() }
        }
    }

    private static let noticeDuration: TimeInterval = 6

    var isShowingNotice: Bool { notice != nil }

    func hideNotice() {
        noticeTimer?.invalidate()
        noticeTimer = nil
        notice?.removeFromSuperview()
        notice = nil
    }

    /// The pane buttons and menu, sending to that Mac. What only makes sense
    /// on this Mac (accounts, tile views, handoff, hibernate from a pane,
    /// opening the folder) stays off.
    private func paneActionWiring() -> PaneActionWiring {
        let pane: (UUID) -> String? = { [weak self] in self?.paneBySurface[$0]?.id }
        let edit: (RemoteViewAction) -> Void = { [weak self] in self?.onEdit?($0) }
        return PaneActionWiring(
            onClose: { id in pane(id).map { edit(.closePane(pane: $0)) } },
            onBreak: { id in pane(id).map { edit(.breakPane(pane: $0)) } },
            onSplit: { id, direction in pane(id).map { edit(.split(pane: $0, vertical: direction == .vertical)) } },
            onScrollToBottom: { [weak self] id in
                guard let self else { return }
                if id != self.focusedSurfaceID { self.setFocus(id, moveResponder: true) }
                self.onScrollToBottom?()
            },
            accountMenu: { _ in [] },
            onSetAccount: { _, _ in },
            tileViewMenu: { [] },
            onAddToTileView: { _, _ in },
            canRefreshAgent: { [weak self] id in
                guard let self, self.machine?.takesCommands == true,
                      let tool = self.paneBySurface[id]?.tool?.lowercased() else { return false }
                return tool == "claude" || tool == "codex"
            },
            onRefreshAgent: { id in pane(id).map { edit(.restartAgent(pane: $0)) } },
            canHandOffAgent: { _ in false },
            handoffMenu: { _ in [] },
            onHandOff: { _, _ in },
            onOpen: { _, _ in },
            canHibernate: { _ in false },
            onHibernate: { _ in })
    }

    // MARK: - This window's view only (phase 4)

    /// Zooms the focused pane in this window, or unzooms it; that Mac's
    /// layout never changes. False when there is nothing to zoom.
    @discardableResult
    func toggleZoom() -> Bool {
        guard let key = stateKey, let pane = focusedPane?.id, (shownTab?.panes.count ?? 0) > 1 else { return false }
        let current = viewerStates[key]?.zoomed
        viewerStates[key]?.zoomed = current == pane ? nil : pane
        render()
        return true
    }

    var isZoomed: Bool { stateKey.flatMap { viewerStates[$0]?.zoomed } != nil }

    /// The focused pane's terminal scrolls to its newest line, here only.
    func scrollToBottom() {
        guard let id = focusedSurfaceID, let view = registry.appTerminalView(for: id) else { return }
        view.performBindingAction("scroll_to_bottom")
    }

    /// Typing goes to every pane of the shown tab (the Tab scope), through
    /// each pane's relay. Bound to the tab it was turned on in: on any other
    /// tab or project it reads as off, so no keystroke is swallowed there.
    /// The tab itself, never its position (`RemoteBroadcastBinding`).
    var isBroadcasting: Bool {
        guard let binding = broadcastBinding, let key = stateKey else { return false }
        return binding.covers(project: key, tab: shownTab)
    }
    private var broadcastBinding: RemoteBroadcastBinding?

    func setBroadcasting(_ on: Bool) {
        guard on, let key = stateKey, let tab = shownTab else {
            broadcastBinding = nil
            onChange?()
            return
        }
        broadcastBinding = RemoteBroadcastBinding(project: key, tab: tab)
        onChange?()
    }

    /// Sends `text` to every pane of the shown tab, zoomed or not.
    func broadcast(_ text: String) {
        guard isBroadcasting else { return }
        for surface in fullTree?.surfaces ?? tree?.surfaces ?? [] { _ = registry.sendText(text, to: surface) }
    }

    // MARK: - Theme and configuration

    func applyTheme() {
        view.layer?.backgroundColor = ZTheme.current.bg1Color.cgColor
        registry.reapplyTerminalTheme(ZTheme.current.terminalTheme())
        if let label = placeholder?.subviews.compactMap({ $0 as? NSTextField }).first {
            label.textColor = ZTheme.current.fg3Color
        }
    }

    func reloadConfiguration(_ config: TerminalConfiguration?) {
        registry.reapplyTerminalConfiguration(config)
    }

    // MARK: - Teardown

    /// Frees the shown project's relays; kept projects stay.
    private func releaseAll() {
        clearContent()
        focusedSurfaceID = nil
        release(registry.liveIDs.subtracting(keptIDs))
    }

    /// Takes the shown project out of view with its panes still connected.
    /// `spared` are panes about to be shown again, never freed here.
    private func keepShown(sparing spared: Set<UUID> = []) {
        let shownIDs = registry.liveIDs.subtracting(keptIDs).subtracting(awaitingTeardown)
            .subtracting(spared)
        clearContent()
        focusedSurfaceID = nil
        guard let machine, let projectID, let address = machine.address else {
            release(shownIDs)
            return
        }
        var surfaces: [String: UUID] = [:]
        for id in shownIDs {
            if let pane = paneBySurface[id] { surfaces[pane.id] = id }
        }
        release(shownIDs.subtracting(surfaces.values))
        if !surfaces.isEmpty {
            kept.append(.init(machine: machine.stableID, project: projectID, address: address,
                              leftAt: Date(), surfaces: surfaces))
        }
        prune()
    }

    private func prune() {
        let result = RemotePaneRetention.prune(kept, machines: machines, now: Date())
        kept = result.kept
        release(result.free)
        schedulePrune()
    }

    /// Ages kept projects out while there are any.
    private func schedulePrune() {
        guard !kept.isEmpty else {
            pruneTimer?.invalidate()
            pruneTimer = nil
            return
        }
        guard pruneTimer == nil else { return }
        pruneTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.prune() }
        }
    }

    /// Ends each surface's relay, drains its mailbox, then frees it — the
    /// order `surfaces-and-memory.md` requires, since freeing a surface whose
    /// child is still writing joins its io thread on main for good.
    private func release(_ gone: Set<UUID>) {
        let gone = gone.subtracting(awaitingTeardown)
        guard !gone.isEmpty else { return }
        awaitingTeardown.formUnion(gone)
        let targets = relayTargets.take(gone)
        for id in gone {
            startedAt[id] = nil
            toldShown[id] = nil
        }
        let root = getpid()
        DispatchQueue.global(qos: .utility).async { [weak self] in
            for pid in RelayProcesses.pids(relaying: targets, under: root, psOutput: ZmxRunner.psSnapshot(timeout: 2) ?? "") {
                kill(pid, SIGTERM)
            }
            DispatchQueue.main.async {
                self?.drainThenFree(gone, until: Date().addingTimeInterval(SurfaceTeardownGate.drainDuration))
            }
        }
    }

    private func drainThenFree(_ ids: Set<UUID>, until deadline: Date) {
        registry.drainMailboxes(of: ids)
        guard Date() >= deadline else {
            DispatchQueue.main.asyncAfter(deadline: .now() + SurfaceTeardownGate.drainInterval) { [weak self] in
                self?.drainThenFree(ids, until: deadline)
            }
            return
        }
        awaitingTeardown.subtract(ids)
        registry.prune(keeping: registry.liveIDs.subtracting(ids))
        // A pane that came back on screen during the drain was showing its
        // dying relay; build it again on a fresh one.
        if let tree, !ids.isDisjoint(with: Set(tree.surfaces.map(\.id))) {
            shown = nil
            render()
        }
    }
}

/// An `NSButton` target for a controller that isn't an `NSObject`.
final class ButtonAction: NSObject {
    private let run: () -> Void
    init(_ run: @escaping () -> Void) { self.run = run }
    @objc func fire() { run() }
}
