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
    #expect(binding?.isAlive(in: after) == false)
    #expect(binding?.isAlive(in: nil) == false)
    let still = StatusSnapshot.Project(name: "api", isActive: false, hibernated: false, id: "api",
                                       tabs: [tab(["bbbb0001"]), tab(["aaaa0001"])])
    #expect(binding?.isAlive(in: still) == true)
}

@Test func anEmptyTabCannotBeBroadcastTo() {
    #expect(RemoteBroadcastBinding(project: "mac/api", tab: tab([])) == nil)
}
