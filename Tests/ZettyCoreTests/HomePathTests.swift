import Foundation
import Testing
@testable import ZettyCore

// MARK: - Model

@Test func makeHomeTakesARootOverride() {
    let home = WorkspaceModel.makeHome(rootPath: "/Users/x/Projects")
    #expect(home.isHome)
    #expect(home.rootPath == "/Users/x/Projects")
}

@Test func homeRootSeedsWhereItsTabsOpen() {
    let ws = WorkspaceModel(homeRoot: "/Users/x/Projects")
    #expect(ws.projects[0].rootPath == "/Users/x/Projects")
    #expect(ws.projects[0].tabList.trees[0].layout.surfaces.first?.workingDir == "/Users/x/Projects")
}

/// The config is the single source of truth: a Home persisted at the old path
/// is re-rooted on restore rather than pinning the workspace to it forever.
@Test func restoredReRootsAPersistedHome() {
    let ws = WorkspaceModel.restored(from: [
        ProjectRuntime(name: "Home", rootPath: "/Users/x", isHome: true),
        ProjectRuntime(name: "api", rootPath: "/Users/x/api"),
    ], activeIndex: 0, homeRoot: "/Users/x/Projects")!
    #expect(ws.projects.filter(\.isHome).count == 1)
    #expect(ws.projects[0].rootPath == "/Users/x/Projects")
    #expect(ws.projects[1].rootPath == "/Users/x/api")   // other projects untouched
}

/// The same path back: dropping the override re-roots Home to the real home.
@Test func restoredReRootsHomeBackToTheDefault() {
    let ws = WorkspaceModel.restored(from: [
        ProjectRuntime(name: "Home", rootPath: "/Users/x/Projects", isHome: true),
    ], activeIndex: 0, homeRoot: "/Users/x")!
    #expect(ws.projects[0].rootPath == "/Users/x")
}

@Test func restoredInjectsHomeAtTheConfiguredRoot() {
    let ws = WorkspaceModel.restored(from: [
        ProjectRuntime(name: "api", rootPath: "/Users/x/api"),
    ], activeIndex: 0, homeRoot: "/Users/x/Projects")!
    #expect(ws.projects[0].isHome)
    #expect(ws.projects[0].rootPath == "/Users/x/Projects")
}

/// ⇧⌘, reload: the next tab must open in the new root. Re-rooting that forgot
/// the tab list's default working dir would leave new tabs in the old place —
/// the whole point of the feature.
@Test func setHomeRootMovesWhereTheNextTabOpens() {
    let ws = WorkspaceModel(homeRoot: "/Users/x")
    ws.setHomeRoot("/Users/x/Projects")
    #expect(ws.projects[0].rootPath == "/Users/x/Projects")
    ws.projects[0].tabList.newTab()
    #expect(ws.projects[0].tabList.trees.last?.layout.surfaces.first?.workingDir == "/Users/x/Projects")
}

/// Existing panes keep their own working dirs — a live shell's cwd is its own,
/// and a preserved session captured it at creation.
@Test func setHomeRootLeavesExistingPanesAlone() {
    let ws = WorkspaceModel(homeRoot: "/Users/x")
    ws.setHomeRoot("/Users/x/Projects")
    #expect(ws.projects[0].tabList.trees[0].layout.surfaces.first?.workingDir == "/Users/x")
}

@Test func setHomeRootIgnoresANonHomeProject() {
    let ws = WorkspaceModel(homeRoot: "/Users/x")
    let api = ws.addProject(name: "api", rootPath: "/Users/x/api")
    ws.setHomeRoot("/Users/x/Projects")
    #expect(api.rootPath == "/Users/x/api")
}

/// Home's settings live under the `@home` sentinel, so pointing Home at a
/// directory a user project also uses can't merge their settings.
@Test func aCustomHomeRootStillKeepsTheHomeSettingsKey() {
    let ws = WorkspaceModel(homeRoot: "/Users/x/Projects")
    #expect(ws.projects[0].settingsKey == CanonicalPath.homeKey)
}

// MARK: - Writing the value back (Home's Project Settings picker)
