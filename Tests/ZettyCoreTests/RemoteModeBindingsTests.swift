import Testing
@testable import ZettyCore

/// What still can't reach another Mac's project from the window: no verb
/// exists for it (rename), or it is this Mac's own (file tree, tiles, copy
/// mode, the wider broadcast scopes).
@Test func stillUnavailableRemotely() {
    let local: [BindingCommand] = [.renameTab, .toggleFileTree, .toggleTileMode, .enterCopyMode, .paste,
                                   .broadcastAgentsToggle, .copyYank]
    for command in local {
        #expect(RemoteModeBindings.effect(of: command) == .unavailable, "\(command)")
    }
}

/// Phase 4: the structural keys edit the other Mac's project; zoom and the
/// Tab broadcast toggle act on this window's view of it.
@Test func structuralBindingsBecomeRemoteEdits() {
    #expect(RemoteModeBindings.effect(of: .closePane) == .edit(.closePane))
    #expect(RemoteModeBindings.effect(of: .newTab) == .edit(.newTab))
    #expect(RemoteModeBindings.effect(of: .splitVertical) == .edit(.splitVertical))
    #expect(RemoteModeBindings.effect(of: .splitHorizontal) == .edit(.splitHorizontal))
    #expect(RemoteModeBindings.effect(of: .breakPane) == .edit(.breakPane))
    #expect(RemoteModeBindings.effect(of: .zoomPane) == .zoom)
    #expect(RemoteModeBindings.effect(of: .broadcastToggle) == .broadcastTab)
    // Another Mac's project has only the Tab scope, so cycling is on/off.
    #expect(RemoteModeBindings.effect(of: .broadcastCycle) == .broadcastTab)
}

@Test func navigationMapsToTheRemoteView() {
    #expect(RemoteModeBindings.effect(of: .focusLeft) == .focus(.left))
    #expect(RemoteModeBindings.effect(of: .focusRight) == .focus(.right))
    #expect(RemoteModeBindings.effect(of: .focusUp) == .focus(.up))
    #expect(RemoteModeBindings.effect(of: .focusDown) == .focus(.down))
    #expect(RemoteModeBindings.effect(of: .cyclePanes) == .cycleFocus)
    #expect(RemoteModeBindings.effect(of: .nextTab) == .nextTab)
    #expect(RemoteModeBindings.effect(of: .previousTab) == .previousTab)
    #expect(RemoteModeBindings.effect(of: .selectTab(3)) == .selectTab(3))
}

@Test func prefixControlPassesThrough() {
    #expect(RemoteModeBindings.effect(of: .cancelPrefix) == .passThrough)
    #expect(RemoteModeBindings.effect(of: .sendPrefixLiteral) == .passThrough)
}

@Test func remotePaletteOffersOnlyNavigationOfTheShownProject() {
    let entries = RemoteModeBindings.paletteEntries(tabTitles: ["api", "logs", "db"], selectedTab: 1)
    #expect(entries.map(\.label) == ["Next Tab", "Previous Tab", "Go to Tab: api", "Go to Tab: db",
                                     "Focus Pane Left", "Focus Pane Right", "Focus Pane Up", "Focus Pane Down",
                                     "Cycle Pane Focus", "Zoom Pane"])
    #expect(entries.first { $0.label == "Go to Tab: api" }?.effect == .selectTab(1))
    #expect(entries.first { $0.label == "Go to Tab: db" }?.effect == .selectTab(3))
    #expect(!entries.contains { $0.effect == .unavailable || $0.effect == .passThrough })
}

@Test func paletteOffersEditsOnlyWhenTheMacTakesCommands() {
    let edits = ["New Tab", "Split Right", "Split Down", "Close Pane", "Break Pane into Tab"]
    let off = RemoteModeBindings.paletteEntries(tabTitles: ["api"], selectedTab: 0, canEdit: false).map(\.label)
    #expect(edits.allSatisfy { !off.contains($0) })
    #expect(off.contains("Zoom Pane"))
    let on = RemoteModeBindings.paletteEntries(tabTitles: ["api"], selectedTab: 0, canEdit: true)
    #expect(edits.allSatisfy { label in on.contains { $0.label == label } })
    #expect(on.first { $0.label == "Close Pane" }?.effect == .edit(.closePane))
    #expect(on.first { $0.label == "Split Down" }?.effect == .edit(.splitHorizontal))
    #expect(on.first { $0.label == "Zoom Pane" }?.effect == .zoom)
}
