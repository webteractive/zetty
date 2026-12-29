import Foundation
import Testing
@testable import ZettyCore

/// `zetty migrate`: what it switches and moves, and its answer (spec
/// 2026-12-28-zetty-migrate-design.md).

private typealias Facts = ServerMigration.ProjectFacts
private typealias PaneFacts = ServerMigration.PaneFacts

private func project(_ name: String, home: Bool = false, scratch: Bool = false, hibernated: Bool = false,
                     preserves: Bool = true, owned: Bool = false, newPanes: Bool = false,
                     panes: [PaneFacts] = []) -> Facts {
    Facts(id: UUID(), name: name, isHome: home, isScratch: scratch, isHibernated: hibernated,
          preserves: preserves, serverOwned: owned, newPanesOnServer: newPanes, panes: panes)
}

private func pane(onServer: Bool = false) -> PaneFacts { PaneFacts(id: UUID(), onServer: onServer) }

private func plan(_ projects: [Facts], _ scope: ServerMigration.Scope = .all,
                  asker: UUID? = nil) -> Result<ServerMigration.Plan, ControlError> {
    ServerMigration.plan(projects, scope: scope, asker: asker) { query in
        if let found = projects.first(where: { $0.name == query }) { return .success(found.id) }
        return .failure(SettingRefusal("no project named \"\(query)\""))
    }
}

private func short(_ id: UUID) -> String { SessionPersistence.shortID(for: id) }

@Test func planSwitchesAwakeAndHibernatedProjectsButNotScratch() throws {
    let a = project("a", panes: [pane()])
    let b = project("b", hibernated: true, panes: [pane()])
    let s = project("s", scratch: true, panes: [pane()])
    let result = try plan([a, b, s]).get()
    #expect(result.switchOn == [a.id, b.id])
    #expect(result.panes == [a.panes[0].id: a.id])
    #expect(result.left.isEmpty)
    #expect(result.serverPanesOn.isEmpty)
}

/// Home is a Server Project like any other once the server is on (spec
/// 2026-12-29, "Who drives what"), so zettyd drives it whole; a scratch
/// project is still never switched.
@Test func planSwitchesHomeWholeButNeverScratch() throws {
    let home = project("Home", home: true, panes: [pane()])
    let s = project("s", scratch: true, panes: [pane()])
    let result = try plan([home, s]).get()
    #expect(result.switchOn == [home.id])
    #expect(result.serverPanesOn.isEmpty)
    #expect(result.panes == [home.panes[0].id: home.id])
    let already = project("Home", home: true, owned: true, newPanes: true, panes: [pane()])
    #expect(try plan([already]).get().switchOn.isEmpty)
}

@Test func alreadySwitchedProjectsAndServerPanesAreSkipped() throws {
    let x = pane(onServer: true), y = pane()
    let p = project("p", owned: true, newPanes: true, panes: [x, y])
    let result = try plan([p]).get()
    #expect(result.switchOn.isEmpty)
    #expect(result.panes == [y.id: p.id])
}

/// A Server Project whose Server Panes was unticked would start the moved
/// panes in zmx again: it gets Server Panes back.
@Test func aServerProjectWithServerPanesOffGetsThemOn() throws {
    let p = project("p", owned: true, newPanes: false, panes: [pane()])
    let result = try plan([p]).get()
    #expect(result.switchOn.isEmpty)
    #expect(result.serverPanesOn == [p.id])
    #expect(result.panes == [p.panes[0].id: p.id])
}

/// The pane running `zetty migrate` is never moved, whatever the probe saw.
@Test func theAskingPaneIsLeft() throws {
    let asking = pane(), other = pane()
    let p = project("p", panes: [asking, other])
    let result = try plan([p], asker: asking.id).get()
    #expect(result.panes == [other.id: p.id])
    #expect(result.left == [ServerMigrationReport.Pane(
        pane: short(asking.id), project: "p", reason: ServerMigration.askingPane)])
}

@Test func unpreservedPanesAreLeft() throws {
    let p = project("p", preserves: false, panes: [pane()])
    let result = try plan([p]).get()
    #expect(result.panes.isEmpty)
    #expect(result.left == [ServerMigrationReport.Pane(
        pane: short(p.panes[0].id), project: "p", reason: "it isn't preserved, so it has no session to move")])
}

@Test func aNamedPanePlansOnlyItsProject() throws {
    let a = project("a", panes: [pane()])
    let b = project("b", panes: [pane(), pane()])
    let target = b.panes[1].id
    let result = try plan([a, b], .pane(String(short(target).prefix(6)))).get()
    #expect(result.switchOn == [b.id])
    #expect(result.panes == [target: b.id])
}

@Test func aNamedProjectPlansOnlyItself() throws {
    let a = project("a", panes: [pane()])
    let b = project("b", panes: [pane()])
    let result = try plan([a, b], .project("b")).get()
    #expect(result.switchOn == [b.id])
    #expect(result.panes == [b.panes[0].id: b.id])
}

@Test func anUnknownProjectOrPaneIsAnError() {
    let a = project("a", panes: [pane()])
    #expect(throws: ControlError.self) { try plan([a], .project("nope")).get() }
    #expect(throws: ControlError.self) { try plan([a], .pane("zzzz")).get() }
    // A scratch pane is not one to name.
    let s = project("s", scratch: true, panes: [pane()])
    #expect(throws: ControlError.self) { try plan([s], .pane(short(s.panes[0].id))).get() }
}

@Test func panesComeOnlyFromProjectsOnTheServer() throws {
    let a = project("a", panes: [pane()])
    let b = project("b", panes: [pane()])
    let result = try plan([a, b]).get()
    #expect(ServerMigration.panesToMove(result, refused: [b.id]) == [a.panes[0].id])
}

@Test func reportLinesSayWhatHappened() {
    let report = ServerMigrationReport(
        dryRun: false, serverTurnedOn: true, switched: ["web"], serverPanes: ["Home"],
        refused: [.init(project: "api", reason: "the server refused it")],
        moving: [.init(pane: "ab12cd34", project: "web")],
        left: [.init(pane: "ef56ab78", project: "web", reason: "busy (npm)")])
    #expect(ControlCLI.serverMigrationLines(report) == [
        "turned on Zetty's server",
        "switched web to Zetty's server",
        "Home: new panes start on Zetty's server",
        "couldn't switch api: the server refused it; its panes stay in zmx",
        "moving ab12cd34 (web) to Zetty's server",
        "left ef56ab78 (web): busy (npm)",
        "run zetty migrate again to move the ones left",
    ])
    var dry = report
    dry.dryRun = true
    #expect(ControlCLI.serverMigrationLines(dry) == [
        "would turn on Zetty's server",
        "would switch web to Zetty's server",
        "Home: new panes would start on Zetty's server",
        "couldn't switch api: the server refused it; its panes stay in zmx",
        "would move ab12cd34 (web) to Zetty's server",
        "left ef56ab78 (web): busy (npm)",
    ])
    #expect(ControlCLI.serverMigrationLines(ServerMigrationReport()) == ["every pane already runs on Zetty's server"])
}

@Test func aReportFromAnOlderPeerDecodes() throws {
    let report = try JSONDecoder().decode(ServerMigrationReport.self, from: Data("{}".utf8))
    #expect(report == ServerMigrationReport())
    let response = try ControlWire.decodeResponse(
        try ControlWire.encodeLine(.serverMigration(ServerMigrationReport(switched: ["web"]))))
    #expect(response == .serverMigration(ServerMigrationReport(switched: ["web"])))
}

/// "Run it again" only when a rerun can move something: not for a pane that
/// has no session, nor the one that asked.
@Test func theHintIsOnlyForPanesARerunCanMove() {
    let permanent = ServerMigrationReport(left: [
        .init(pane: "ab12cd34", project: "p", reason: ServerMigration.notPreserved),
        .init(pane: "ef56ab78", project: "p", reason: ServerMigration.askingPane)])
    #expect(!ControlCLI.serverMigrationLines(permanent).contains("run zetty migrate again to move the ones left"))
}

/// What a failed `zetty migrate` says on stderr (and so through zetty-rs,
/// which carries only that): a named pane left, or a project refused.
@Test func aFailureSaysWhy() {
    let left = ServerMigrationReport(left: [.init(pane: "ab12cd34", project: "web", reason: "busy (npm)")])
    #expect(ControlCLI.serverMigrationFailure(left, namedPane: true) == "left ab12cd34 (web): busy (npm)")
    #expect(ControlCLI.serverMigrationFailure(left, namedPane: false) == nil)
    let refused = ServerMigrationReport(refused: [.init(project: "api", reason: "the server refused it")])
    #expect(ControlCLI.serverMigrationFailure(refused, namedPane: false)
        == "couldn't switch api: the server refused it; its panes stay in zmx")
    #expect(ControlCLI.serverMigrationFailure(ServerMigrationReport(), namedPane: true) == nil)
}
