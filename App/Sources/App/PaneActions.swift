import AppKit
import ZettyGhostty

// MARK: - PaneActions

/// Thin action methods that mutate `PaneTree` then rebuild the view hierarchy.
///
/// Each action is an `@IBAction`-compatible `@objc` method so AppKit's
/// responder chain can route menu-item messages here without the menu needing a
/// direct outlet to the view controller.
extension TerminalViewController {

    // MARK: - Split actions

    /// Split the focused pane vertically (left / right).  Key equivalent: ⌘D.
    ///
    /// Refused in tile mode: there is no pane tree on screen, so the split
    /// would silently reshape the active project's hidden layout. The menu
    /// items validate to disabled there too — this guard covers the command
    /// palette, which reaches the action directly.
    @objc func splitVertical(_ sender: Any?) {
        if isShowingRemoteProject { return performRemote(command: .splitVertical) }
        // In tile mode the same chord splits the focused SLOT. The reason these
        // were disabled there still holds — there is no pane tree on screen, so
        // splitting a PANE would reshape the active project's layout out of
        // sight — and splitting the slot is precisely the thing that does not.
        if isTileMode { return splitFocusedTileSlot(.vertical) }
        chooseAgentThenSpawn { [weak self] command, accountID in
            self?.performSplit(direction: .vertical, startupCommand: command, accountID: accountID)
        }
    }

    /// Split the focused pane horizontally (top / bottom).  Key equivalent: ⇧⌘D.
    @objc func splitHorizontal(_ sender: Any?) {
        if isShowingRemoteProject { return performRemote(command: .splitHorizontal) }
        if isTileMode { return splitFocusedTileSlot(.horizontal) }
        chooseAgentThenSpawn { [weak self] command, accountID in
            self?.performSplit(direction: .horizontal, startupCommand: command, accountID: accountID)
        }
    }

    /// Split the pane identified by `surfaceID` (called by the per-pane gutter
    /// buttons and the pane context menu), so the new pane lands next to the
    /// one whose button was clicked.
    ///
    /// Focus moves through the first-responder path rather than
    /// `paneTree.focus` alone: the agent chooser can defer `performSplit`
    /// indefinitely, and a cancelled chooser would otherwise leave the model
    /// focused on this pane while the highlight and keystrokes stayed on the
    /// old one.
    func splitPane(surfaceID: UUID, direction: SplitDirection) {
        if let target = terminalView(forSurface: surfaceID) {
            view.window?.makeFirstResponder(target)
        }
        paneTree.focus(surfaceID)
        chooseAgentThenSpawn { [weak self] command, accountID in
            self?.performSplit(direction: direction, startupCommand: command, accountID: accountID)
        }
    }

    // MARK: - Resize actions

    /// Keyboard pane resizing (⌥⌘ arrows): each press moves the divider of the
    /// nearest matching-orientation split of the focused pane by one step —
    /// left/right target a vertical split's divider, up/down a horizontal one.
    @objc func resizePaneLeft(_ sender: Any?)  { nudgeFocusedPane(direction: .vertical, delta: -Self.resizeStep) }
    @objc func resizePaneRight(_ sender: Any?) { nudgeFocusedPane(direction: .vertical, delta: Self.resizeStep) }
    @objc func resizePaneUp(_ sender: Any?)    { nudgeFocusedPane(direction: .horizontal, delta: -Self.resizeStep) }
    @objc func resizePaneDown(_ sender: Any?)  { nudgeFocusedPane(direction: .horizontal, delta: Self.resizeStep) }

    private static let resizeStep = 0.05

    private func nudgeFocusedPane(direction: SplitDirection, delta: Double) {
        guard let focusedID = paneTree.focusedSurfaceID,
              paneTree.layout.nudgeRatio(closestTo: focusedID, direction: direction, by: delta)
        else { return }
        rebuildAndFocus()
    }

    // MARK: - Focus actions (prefix-key layer)

    /// Move focus to the neighboring pane in a screen direction (prefix + h/j/k/l
    /// or arrows). No wrapping at the edges.
    func focusPane(_ direction: FocusDirection) {
        guard paneTree.focusNeighbor(direction) else { return }
        rebuildAndFocus()
    }

    /// Focus the next pane in tree order, wrapping (prefix + o).
    @objc func cyclePaneFocus(_ sender: Any?) {
        guard paneTree.cycleFocus() else { return }
        rebuildAndFocus()
    }

    /// Toggle zooming the focused pane to fill the tab (prefix + z). Zoom is
    /// transient — it never persists to `workspace.json`.
    @objc func zoomPane(_ sender: Any?) {
        // Another Mac's pane zooms in this window only (phase 4).
        if let remote = shownRemoteProject { remote.toggleZoom(); refreshStatusBar(); return }
        guard paneTree.toggleZoom() else { return }
        rebuildAndFocus()
        refreshStatusBar()
    }

    // MARK: - Broadcast (synchronized input)

    /// Set the active project's broadcast scope (menu / palette / live toggle).
    /// Persisted per-project by AppDelegate; updates the chip.
    func setBroadcast(_ scope: BroadcastScope) {
        // Another Mac's project has its own Tab-only switch (phase 4). The
        // hidden local project's stored scope never changes from here: the
        // chip once set it, and typing on the remote tab went nowhere.
        if let remote = shownRemoteProject {
            switch scope {
            case .off: remote.setBroadcasting(false)
            case .currentTab: remote.setBroadcasting(true)
            default: NSSound.beep(); return
            }
            refreshStatusBar()
            return
        }
        onSetBroadcastScope?(workspace.activeProject, scope)
        refreshStatusBar()
    }

    /// Toggle a specific scope on/off (per-scope bindable keys).
    func toggleBroadcast(_ scope: BroadcastScope) {
        setBroadcast(broadcastScope == scope ? .off : scope)
    }

    /// Advance one step: Off → Tab → Project → Agents → Workspace → Off.
    func cycleBroadcast() {
        if let remote = shownRemoteProject { return setBroadcast(remote.isBroadcasting ? .off : .currentTab) }
        setBroadcast(broadcastScope.next)
    }

    /// Menu/shortcut entry point for the cycle (⇧⌘B), mirroring Cycle
    /// Appearance / Cycle Color Scheme.
    @objc func broadcastCycle(_ sender: Any?) { cycleBroadcast() }

    @objc func broadcastOff(_ sender: Any?) { setBroadcast(.off) }
    @objc func broadcastTab(_ sender: Any?) { setBroadcast(.currentTab) }
    @objc func broadcastProject(_ sender: Any?) { setBroadcast(.project) }
    @objc func broadcastAgents(_ sender: Any?) { setBroadcast(.agents) }
    @objc func broadcastWorkspace(_ sender: Any?) { setBroadcast(.workspace) }

    // MARK: - Close action

    /// Close the focused pane, or its whole tab when it is the tab's only
    /// pane (so the project's last pane stays: `closeTab` keeps that tab).
    /// Asks first when something is still running in it.  Key equivalent: ⌘W.
    @objc func closePane(_ sender: Any?) {
        // Another Mac's pane closes on that Mac (phase 4), never here.
        if isShowingRemoteProject { return performRemote(command: .closePane) }
        // In the grid this detaches the focused slot instead. The pane keeps
        // running: closing the real thing from a grid of sixteen is too
        // expensive to sit on ⌘W, so it lives on the tile's own menu.
        if isTileModeActive { detachFocusedTileSlot(); return }
        guard let focusedID = paneTree.focusedSurfaceID else { return }
        // A tab's only pane: close the tab, as `zetty close` and other Mac
        // terminals do. It used to be a silent no-op, which read as ⌘W being
        // broken on every fresh tab (issue #2).
        guard paneTree.layout.surfaces.count > 1 else {
            closeTab(atIndex: workspace.activeTabList.activeIndex)
            return
        }
        guard confirmClosingBusyPanes([focusedID], what: "Pane") else { return }
        let closed = paneTree.closeFocused()
        guard closed else { return }
        rebuildAndFocus()
    }

    /// Close the pane identified by `surfaceID` (called by the per-pane × button).
    /// Asks first when something is still running in it; `confirmIfBusy: false`
    /// (the CLI path) skips the prompt.
    func closePane(surfaceID: UUID, confirmIfBusy: Bool = true) {
        guard paneTree.layout.surfaces.count > 1 else { return }
        if confirmIfBusy {
            guard confirmClosingBusyPanes([surfaceID], what: "Pane") else { return }
        }
        paneTree.focus(surfaceID)
        let closed = paneTree.closeFocused()
        guard closed else { return }
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }

    // MARK: - Break action

    /// Move the focused pane into a new tab right after the current one.
    /// No-op if it is the only pane in the tab. Prefix `!` · ⌥⌘T · palette · menu.
    @objc func breakPaneIntoTab(_ sender: Any?) {
        if isShowingRemoteProject { return performRemote(command: .breakPane) }
        guard workspace.activeTabList.breakFocusedPaneIntoNewTab() else { return }
        refreshTabBar()
        refreshSidebar()
        rebuildAndFocus()
    }

    /// Break the pane identified by `surfaceID` (called by the per-pane button
    /// and the pane context menu): focus it first, then break.
    func breakPane(surfaceID: UUID) {
        paneTree.focus(surfaceID)
        guard workspace.activeTabList.breakFocusedPaneIntoNewTab() else { return }
        refreshTabBar()
        refreshSidebar()
        rebuildAndFocus()
    }

    // MARK: - Helpers

    /// Rebuild the split-view hierarchy, prune stale registry entries, and
    /// move first-responder to the newly focused terminal.
    internal func rebuildAndFocus() {
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() {
            view.window?.makeFirstResponder(focused)
        }
    }
}
