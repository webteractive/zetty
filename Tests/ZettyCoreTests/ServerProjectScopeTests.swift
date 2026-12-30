import Foundation
import Testing
@testable import ZettyCore

/// A Server Project's `hibernate-after` is zettyd's: it keeps counting with
/// the app quit, and the app timing it too would put it away twice.
@Test func theAppNeverTimesAServerProject() {
    let home = ProjectRuntime(name: "Home", rootPath: "/Users/me", isHome: true)
    let local = ProjectRuntime(name: "local", rootPath: "/Users/me/code/local")
    let onServer = ProjectRuntime(name: "served", rootPath: "/Users/me/code/served")
    onServer.serverOwned = true

    let timed = ServerProjectScope.appTimed([home, local, onServer])

    #expect(timed.map(\.name) == ["Home", "local"])
}

/// zettyd's handoff words go writing → ready, and the hibernated flag lands
/// a moment later: nothing writing alone is not a hibernate called off.
@Test func aRunWhoseHandoffsAreReadyIsNotCalledOff() {
    var run = ServerHibernationRun()
    #expect(run.step(hibernated: false, handoffs: ["a": "writing"], recheck: false) == .waiting)
    #expect(run.step(hibernated: false, handoffs: ["a": "ready"], recheck: false) == .settling)
    #expect(run.step(hibernated: true, handoffs: ["a": "ready"], recheck: false) == .putAway)
}

/// Still nothing writing and still awake at the recheck: called off (typed
/// into, or cancelled from elsewhere).
@Test func aRunStillAwakeAtTheRecheckIsCalledOff() {
    var run = ServerHibernationRun()
    _ = run.step(hibernated: false, handoffs: ["a": "writing"], recheck: false)
    #expect(run.step(hibernated: false, handoffs: [:], recheck: false) == .settling)
    #expect(run.step(hibernated: false, handoffs: [:], recheck: true) == .calledOff)
}

/// A run never seen writing (nothing to hand off, or not yet begun) only
/// ends with the put-away or a failure.
@Test func aRunNeverSeenWritingWaits() {
    var run = ServerHibernationRun()
    #expect(run.step(hibernated: false, handoffs: [:], recheck: true) == .waiting)
    #expect(run.step(hibernated: false, handoffs: ["a": "failed"], recheck: false) == .failed(pane: "a"))
}

/// The copy a Server Project is sent as carries its `auto-hibernate`
/// override (kept in the project's settings file, not its workspace entry),
/// which zettyd's hibernate-after honors; no override sends nothing.
@Test func aServerProjectsCopyCarriesItsAutoHibernateOverride() throws {
    let project = Project(name: "p", rootPath: "/tmp")
    let off = try #require(ServerProjectScope.payload(project, autoHibernate: false))
    #expect(off.json["autoHibernate"] as? Bool == false)
    #expect(off.json["name"] as? String == "p")
    let unset = try #require(ServerProjectScope.payload(project, autoHibernate: nil))
    #expect(unset.json["autoHibernate"] == nil)
    #expect(off.data != unset.data, "a changed override is sent again")
}

/// The copy also carries the project's environment (Project Settings →
/// Environment), so the panes zettyd starts itself get it; none sends
/// nothing, and a changed one is sent again.
@Test func aServerProjectsCopyCarriesItsEnvironment() throws {
    let project = Project(name: "p", rootPath: "/tmp")
    let with = try #require(ServerProjectScope.payload(project, autoHibernate: nil,
                                                      env: ["API_BASE": "http://localhost:8000"]))
    #expect(with.json["env"] as? [String: String] == ["API_BASE": "http://localhost:8000"])
    let none = try #require(ServerProjectScope.payload(project, autoHibernate: nil, env: [:]))
    #expect(none.json["env"] == nil)
    #expect(with.data != none.data, "a changed environment is sent again")
}

/// Home switched over is Home on the server too (`AppProject.is_home`), so
/// zettyd refuses to hibernate it.
@Test func homesCopySaysItIsHome() throws {
    let home = Project(name: "Home", rootPath: "/Users/me", isHome: true)
    let copy = try #require(ServerProjectScope.payload(home, autoHibernate: nil))
    #expect(copy.json["isHome"] as? Bool == true)
}

/// Only a Server Project's server panes are in zettyd's workspace. A pane
/// Server Panes started in a project that is not switched (Home with Server
/// Panes on) is a session zettyd runs but does not hold: asked about it,
/// zettyd answers "no pane", so its agent jobs, reports and busy read are
/// the app's (2026-12-30: ⟳ on such a Home pane said "no pane …").
@Test func onlyAServerProjectsServerPaneIsZettyds() {
    let home = ProjectRuntime(name: "Home", rootPath: "/Users/me", isHome: true)
    let switched = ProjectRuntime(name: "served", rootPath: "/Users/me/code/served")
    switched.serverOwned = true
    var server = Surface(workingDir: "/Users/me")
    server.onServer = true
    let zmx = Surface(workingDir: "/Users/me")

    #expect(ServerProjectScope.zettydHolds(server, in: switched))
    #expect(!ServerProjectScope.zettydHolds(server, in: home))
    #expect(!ServerProjectScope.zettydHolds(zmx, in: switched))
    #expect(!ServerProjectScope.zettydHolds(server, in: nil))
}

/// The busy read asks zettyd only about panes it holds; it skips any other
/// id, which would read a working agent as idle. The rest are the app's.
@Test func theBusyReadAsksZettydOnlyAboutPanesItHolds() {
    let home = ProjectRuntime(name: "Home", rootPath: "/Users/me", isHome: true)
    let switched = ProjectRuntime(name: "served", rootPath: "/Users/me/code/served")
    switched.serverOwned = true
    var homeServer = Surface(workingDir: "/Users/me")
    homeServer.onServer = true
    var served = Surface(workingDir: "/Users/me/code/served")
    served.onServer = true
    let zmx = Surface(workingDir: "/Users/me")

    let split = ServerProjectScope.busySplit([(homeServer, home), (served, switched), (zmx, home)])

    #expect(split.zmx == [homeServer.id, zmx.id])
    #expect(split.server == [served.id])
}
