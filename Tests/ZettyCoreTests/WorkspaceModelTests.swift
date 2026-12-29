import Testing
import Foundation
@testable import ZettyCore

@Test func seedsOneActiveProject() {
    let ws = WorkspaceModel()
    #expect(ws.projects.count == 1)
    #expect(ws.activeIndex == 0)
}

@Test func addProjectAppendsAndActivates() {
    let ws = WorkspaceModel()
    let p = ws.addProject(name: "web", rootPath: "/tmp/web")
    #expect(ws.projects.count == 2)
    #expect(ws.activeIndex == 1)
    #expect(ws.activeProject.id == p.id)
    #expect(ws.activeProject.rootPath == "/tmp/web")
}

@Test func eachProjectHasOwnTabList() {
    let ws = WorkspaceModel()
    let a = ws.activeProject.tabList
    _ = ws.addProject(name: "b", rootPath: "/tmp/b")
    let b = ws.activeProject.tabList
    #expect(a !== b)  // distinct TabList instances
}

@Test func removingProjectBeforeActiveStepsBack() {
    // Sorted order is [a, b, c]; active = c at index 2.
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "a", rootPath: "/a"),
        ProjectRuntime(name: "b", rootPath: "/b"),
        ProjectRuntime(name: "c", rootPath: "/c"),
    ], activeIndex: 2)!
    ws.removeProject(at: 0)                         // remove "a" (before active)
    #expect(ws.projects.count == 2)
    #expect(ws.activeIndex == 1)                    // c slid from 2 → 1
}

@Test func restorePreservesManualOrderWithoutAlphabetizing() {
    // Order is manual: restore keeps the given order verbatim (no name sort).
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "Zeta", rootPath: "/z"),
        ProjectRuntime(name: "alpha", rootPath: "/a"),
        ProjectRuntime(name: "Beta", rootPath: "/b"),
    ], activeIndex: 0)!
    #expect(ws.projects.map(\.name) == ["Zeta", "alpha", "Beta"])
}

@Test func addProjectAppendsToEndOfGroupAndStaysActive() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "alpha", rootPath: "/a"),
        ProjectRuntime(name: "zeta", rootPath: "/z"),
    ], activeIndex: 0)!
    let m = ws.addProject(name: "mike", rootPath: "/m")
    #expect(ws.projects.map(\.name) == ["alpha", "zeta", "mike"])  // appended, not sorted
    #expect(ws.activeProject.id == m.id)             // active follows the new project
    #expect(ws.activeIndex == 2)
}

@Test func addProjectInBackgroundKeepsActiveProject() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "alpha", rootPath: "/a"),
        ProjectRuntime(name: "zeta", rootPath: "/z"),
    ], activeIndex: 0)!
    let activeBefore = ws.activeProject.id
    let m = ws.addProject(name: "mike", rootPath: "/m", makeActive: false)
    #expect(ws.projects.map(\.name) == ["alpha", "zeta", "mike"])  // appended to end
    #expect(ws.activeProject.id == activeBefore)                    // active did NOT switch
    #expect(ws.projects.contains { $0.id == m.id })
}

@Test func moveProjectReordersWithinGroupPreservingActive() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "a", rootPath: "/a"),
        ProjectRuntime(name: "b", rootPath: "/b"),
        ProjectRuntime(name: "c", rootPath: "/c"),
    ], activeIndex: 1)!                              // active = b
    ws.moveProject(from: 0, to: 2)                   // a moves to the end
    #expect(ws.projects.map(\.name) == ["b", "c", "a"])
    #expect(ws.activeProject.name == "b")            // active preserved by identity
}

@Test func moveProjectRejectsCrossSpaceMove() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "loose", rootPath: "/l"),
        ProjectRuntime(name: "member", rootPath: "/m"),
    ], activeIndex: 0)!
    let space = ws.createSpace(name: "Work")!
    ws.assign(projectAt: ws.projects.firstIndex { $0.name == "member" }!, to: space.id)
    let from = ws.projects.firstIndex { $0.name == "member" }!
    let to = ws.projects.firstIndex { $0.name == "loose" }!
    ws.moveProject(from: from, to: to)               // out of its Space: rejected
    #expect(ws.projects.map(\.name).suffix(2) == ["loose", "member"])
}

@Test func removingLastRemainingProjectIsNoOp() {
    let ws = WorkspaceModel()
    ws.removeProject(at: 0)
    #expect(ws.projects.count == 1)
}

@Test func workspaceSelectIgnoresOutOfRange() {
    let ws = WorkspaceModel()
    ws.select(index: 5)
    #expect(ws.activeIndex == 0)
}

@Test func removingActiveMiddleProjectLandsOnNext() {
    let ws = WorkspaceModel()
    _ = ws.addProject(name: "b", rootPath: "/b")
    _ = ws.addProject(name: "c", rootPath: "/c")   // 3 projects, active = 2
    ws.select(index: 1)                              // make the middle project active
    ws.removeProject(at: 1)                          // remove the active (non-last) project
    #expect(ws.projects.count == 2)
    #expect(ws.activeIndex == 1)                     // next project slid into place
}

@Test func removingActiveLastProjectClamps() {
    let ws = WorkspaceModel()
    _ = ws.addProject(name: "b", rootPath: "/b")     // 2 projects, active = 1 (last)
    ws.removeProject(at: 1)
    #expect(ws.projects.count == 1)
    #expect(ws.activeIndex == 0)
}

@Test func restoringClampsActiveIndex() {
    let trees = [ProjectRuntime(name: "a", rootPath: "/a"),
                 ProjectRuntime(name: "b", rootPath: "/b")]
    let high = WorkspaceModel(restoring: trees, activeIndex: 99)
    #expect(high?.activeIndex == 1)                  // clamped to last
    let low = WorkspaceModel(restoring: trees, activeIndex: -5)
    #expect(low?.activeIndex == 0)                   // clamped to first
    #expect(WorkspaceModel(restoring: []) == nil)    // nil on empty
}

@Test func projectContainingSurfaceFindsOwner() {
    let model = WorkspaceModel()
    let second = model.addProject(name: "beta", rootPath: "/tmp/beta")
    let surfaceID = second.tabList.trees[0].layout.surfaces[0].id
    #expect(model.project(containing: surfaceID) === second)
    #expect(model.project(containing: UUID()) == nil)
}

@Test func addScratchProjectIsHomeRootedAndActive() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "a", rootPath: "/a"),
    ], activeIndex: 0)!
    let s = ws.addScratchProject()
    #expect(s.isScratch)
    #expect(s.rootPath == NSHomeDirectory())
    #expect(s.name == "scratch")
    #expect(ws.activeProject.id == s.id)          // switches to it
    #expect(ws.projects.map(\.isScratch) == [false, true])  // lands after the regular project
}

@Test func scratchNamesIncrementUniquely() {
    let ws = WorkspaceModel()
    let a = ws.addScratchProject()
    let b = ws.addScratchProject()
    let c = ws.addScratchProject()
    #expect(a.name == "scratch")
    #expect(b.name == "scratch 2")
    #expect(c.name == "scratch 3")
}

@Test func removeScratchProjectsClearsAllAndFocusesFirstProject() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "pin", rootPath: "/p"),
        ProjectRuntime(name: "web", rootPath: "/w"),
    ], activeIndex: 0)!
    ws.addScratchProject()   // active = scratch
    ws.addScratchProject()   // active = scratch 2
    #expect(ws.projects.filter(\.isScratch).count == 2)
    ws.removeScratchProjects()
    #expect(ws.projects.map(\.name) == ["pin", "web"])   // both scratch gone
    #expect(ws.activeProject.name == "pin")               // first project focused
}

@Test func removeScratchProjectsIsNoOpWithoutScratch() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "a", rootPath: "/a"),
    ], activeIndex: 0)!
    ws.removeScratchProjects()
    #expect(ws.projects.map(\.name) == ["a"])
}

@Test func renameDoesNotMoveProject() {
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "zebra", rootPath: "/z"),
        ProjectRuntime(name: "alpha", rootPath: "/a"),
    ], activeIndex: 1)!                              // active = alpha
    // Manual order: renaming zebra → "aaa" must NOT move it (old behavior sorted).
    ws.rename(projectAt: 0, to: "aaa")
    #expect(ws.projects.map(\.name) == ["aaa", "alpha"])   // position unchanged
    #expect(ws.activeProject.name == "alpha")               // active preserved
    // Out-of-range index is a no-op.
    ws.rename(projectAt: 99, to: "nope")
}

// MARK: - Home project

@Test func defaultInitSeedsHome() {
    let ws = WorkspaceModel()
    #expect(ws.projects.count == 1)
    #expect(ws.projects[0].isHome)
    #expect(ws.projects[0].name == "Home")
}

@Test func restoredInjectsHomeWhenAbsent() {
    // Existing users: persisted projects have no isHome → Home is prepended,
    // and the saved active index is remapped past it.
    let ws = WorkspaceModel.restored(from: [
        ProjectRuntime(name: "Homedir", rootPath: "/Users/x"),
        ProjectRuntime(name: "api", rootPath: "/Users/x/api"),
    ], activeIndex: 1)!
    #expect(ws.projects.first!.isHome)
    #expect(ws.projects.count == 3)
    #expect(ws.activeProject.name == "api")
}

@Test func restoredKeepsExistingHome() {
    let ws = WorkspaceModel.restored(from: [
        ProjectRuntime(name: "Home", rootPath: "/Users/x", isHome: true),
        ProjectRuntime(name: "api", rootPath: "/Users/x/api"),
    ], activeIndex: 0)!
    #expect(ws.projects.filter(\.isHome).count == 1)   // no duplicate injected
    #expect(ws.projects.count == 2)
}

@Test func removeProjectRejectsHome() {
    let ws = WorkspaceModel()                     // just Home
    _ = ws.addProject(name: "api", rootPath: "/a")
    let homeIndex = ws.projects.firstIndex(where: \.isHome)!
    ws.removeProject(at: homeIndex)
    #expect(ws.projects.contains { $0.isHome })   // still there
}

@Test func removeProjectAllowsLastNonHome() {
    let ws = WorkspaceModel()                     // Home
    _ = ws.addProject(name: "api", rootPath: "/a")
    let apiIndex = ws.projects.firstIndex { $0.name == "api" }!
    ws.removeProject(at: apiIndex)                // removing the only non-home project
    #expect(ws.projects.count == 1)
    #expect(ws.projects[0].isHome)
}

@Test func homeSortsFirst() {
    let ws = WorkspaceModel()
    _ = ws.addProject(name: "api", rootPath: "/p")
    #expect(ws.projects[0].isHome)                // Home ahead of every project
}

@Test func removeScratchProjectsKeepsAnActiveProjectThatSurvives() {
    // Clearing scratch from the tile grid, where a scratch is never made
    // active, used to jump to the first (pinned) project anyway — and when that
    // one was hibernated the rebuild swapped the grid for its placeholder.
    let ws = WorkspaceModel(restoring: [
        ProjectRuntime(name: "pin", rootPath: "/p"),
        ProjectRuntime(name: "web", rootPath: "/w"),
    ], activeIndex: 1)!
    ws.addScratchProject(makeActive: false)
    ws.removeScratchProjects()
    #expect(ws.projects.map(\.name) == ["pin", "web"])
    #expect(ws.activeProject.name == "web")
}

// MARK: - Finding a project by name or id (zetty config --project)

@Test func ambiguousNameListsIds() {
    let model = WorkspaceModel(homeRoot: "/Users/me")
    let a = model.addProject(name: "web", rootPath: "/Users/me/a")
    let b = model.addProject(name: "Web", rootPath: "/Users/me/b")
    guard case .failure(let refusal) = model.project(matching: "web") else {
        Issue.record("an ambiguous name picked a project"); return
    }
    #expect(refusal.message.contains(String(a.id.uuidString.lowercased().prefix(8))))
    #expect(refusal.message.contains(String(b.id.uuidString.lowercased().prefix(8))))
}

@Test func idPrefixPicksOne() throws {
    let model = WorkspaceModel(homeRoot: "/Users/me")
    _ = model.addProject(name: "web", rootPath: "/Users/me/a")
    let b = model.addProject(name: "web", rootPath: "/Users/me/b")
    let prefix = String(b.id.uuidString.lowercased().prefix(8))
    #expect(try model.project(matching: prefix).get() === b)
}
