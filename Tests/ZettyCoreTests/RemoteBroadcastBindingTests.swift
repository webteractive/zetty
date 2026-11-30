import Foundation
import Testing
@testable import ZettyCore

/// Tab broadcast in a window showing another Mac's project is bound to the
/// tab it was turned on in, never to that tab's position: tabs before it can
/// close or open on that Mac, and typing must not move to another tab's panes.

private func pane(_ id: String) -> StatusSnapshot.Pane {
    StatusSnapshot.Pane(id: id, title: nil, cwd: nil, tool: nil, agentStatus: nil, isFocused: false, live: true)
}

private func tab(_ ids: [String]) -> StatusSnapshot.Tab {
    .init(title: "t", isActive: false, panes: ids.map(pane))
}

@Test func broadcastCoversTheTabItWasTurnedOnIn() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001", "aaaa0002"]))
    #expect(binding?.covers(project: "mac/api", tab: tab(["aaaa0001", "aaaa0002"])) == true)
}

@Test func broadcastDoesNotMoveToTheTabThatTakesItsPosition() {
    // Tabs [A, B], broadcast on in A; A closes on that Mac and B now sits at
    // index 0, where A was. B's panes must not get the typing.
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001"]))
    #expect(binding?.covers(project: "mac/api", tab: tab(["bbbb0001", "bbbb0002"])) == false)
}

@Test func broadcastKeepsItsTabWhenThatTabGainsAPane() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001"]))
    #expect(binding?.covers(project: "mac/api", tab: tab(["aaaa0001", "cccc0001"])) == true)
}

@Test func broadcastIsOffInAnotherProject() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001"]))
    #expect(binding?.covers(project: "mac/web", tab: tab(["aaaa0001"])) == false)
    #expect(binding?.covers(project: "mac/api", tab: nil) == false)
}

@Test func broadcastEndsWhenItsTabIsGoneFromTheProject() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001"]))
    let after = StatusSnapshot.Project(name: "api", isActive: false, hibernated: false, id: "api",
                                       tabs: [tab(["bbbb0001"])])
    #expect(binding?.following(after) == nil)
    #expect(binding?.following(nil) == nil)
    let still = StatusSnapshot.Project(name: "api", isActive: false, hibernated: false, id: "api",
                                       tabs: [tab(["bbbb0001"]), tab(["aaaa0001"])])
    #expect(binding?.following(still) != nil)
}

@Test func anEmptyTabCannotBeBroadcastTo() {
    #expect(RemoteBroadcastBinding(project: "mac/api", tab: tab([])) == nil)
}

private func project(_ tabs: [[String]]) -> StatusSnapshot.Project {
    .init(name: "api", isActive: false, hibernated: false, id: "api", tabs: tabs.map(tab))
}

/// Breaking a tab's first pane out to a tab of its own leaves broadcast in
/// the tab it was turned on in; it does not go with that pane (bug sweep of
/// f01adb5).
@Test func broadcastStaysInItsTabWhenItsFirstPaneIsBrokenOut() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001", "aaaa0002", "aaaa0003"]))
    let followed = binding?.following(project([["aaaa0002", "aaaa0003"], ["aaaa0001"]]))
    #expect(followed?.covers(project: "mac/api", tab: tab(["aaaa0002", "aaaa0003"])) == true)
    #expect(followed?.covers(project: "mac/api", tab: tab(["aaaa0001"])) == false)
}

/// Closing the tab's first pane is not closing the tab.
@Test func broadcastOutlivesItsFirstPane() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001", "aaaa0002"]))
    let followed = binding?.following(project([["aaaa0002"]]))
    #expect(followed?.covers(project: "mac/api", tab: tab(["aaaa0002"])) == true)
}

/// A pane split in later belongs to the tab, so it keeps broadcast there
/// once every pane the tab started with has closed.
@Test func broadcastFollowsPanesTheTabGainsLater() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001"]))
    let grown = binding?.following(project([["aaaa0001", "cccc0001"]]))
    let followed = grown?.following(project([["cccc0001"]]))
    #expect(followed?.covers(project: "mac/api", tab: tab(["cccc0001"])) == true)
}

/// A two-pane tab broken in two leaves two one-pane tabs and nothing to
/// tell which was the tab: broadcast ends rather than guess (a one-pane tab
/// has nothing to broadcast to anyway).
@Test func broadcastEndsWhenItsTabSplitsIntoEqualHalves() {
    let binding = RemoteBroadcastBinding(project: "mac/api", tab: tab(["aaaa0001", "aaaa0002"]))
    #expect(binding?.following(project([["aaaa0002"], ["aaaa0001"]])) == nil)
}
