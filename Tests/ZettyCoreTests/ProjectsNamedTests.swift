import Foundation
import Testing
@testable import ZettyCore

private func shortID(_ project: ProjectRuntime) -> String {
    SessionPersistence.shortID(for: project.tabList.trees[0].layout.surfaces[0].id)
}

@Test func aNameMatchesEveryProjectOfThatNameWhateverItsCase() {
    let ws = WorkspaceModel()
    let a = ws.addProject(name: "bunker", rootPath: "/Users/me/bunker")
    _ = ws.addProject(name: "other", rootPath: "/Users/me/other")
    #expect(ws.projects(named: "Bunker").map(\.id) == [a.id])
    #expect(ws.projects(named: "nope").isEmpty)
}

// `/z-hibernate` in one of two projects named "bunker" was refused with
// "2 projects named "bunker" — use the sidebar" (Glen, 2026-12-09). The pane
// asking is in exactly one of them, so that one is meant.
@Test func twoProjectsOfOneNameAreToldApartByThePaneAsking() {
    let ws = WorkspaceModel()
    let first = ws.addProject(name: "bunker", rootPath: "/Users/me/bunker")
    let second = ws.addProject(name: "bunker", rootPath: "/Users/me/bunker-clone")
    #expect(ws.projects(named: "bunker").count == 2)
    #expect(ws.projects(named: "bunker", containingPane: shortID(second)).map(\.id) == [second.id])
    #expect(ws.projects(named: "bunker", containingPane: shortID(first)).map(\.id) == [first.id])
    // A pane in neither leaves both, so the caller still refuses.
    #expect(ws.projects(named: "bunker", containingPane: "ffffffff").count == 2)
    // One match is never narrowed away: the caller reports a stray pane itself.
    _ = ws.addProject(name: "solo", rootPath: "/Users/me/solo")
    #expect(ws.projects(named: "solo", containingPane: shortID(first)).count == 1)
}
