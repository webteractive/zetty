import Foundation
import Testing
@testable import ZettyCore

/// What `zetty remote run` may send, and what the serving Mac runs. Nobody on
/// the asking Mac knows what is focused or active on the other one, so a
/// remote command names its pane or project.

@Test func focusedAndShortTargetsAreRefused() {
    #expect(RemoteRunPolicy.refusal(.close(target: .focused, wholeTab: false), machine: "mini")?
        .hasPrefix("name the pane on mini") == true)
    #expect(RemoteRunPolicy.refusal(.send(target: .pane("ab12"), text: "x", enter: true, keys: []), machine: "mini")?
        .contains("full 8-character") == true)
    #expect(RemoteRunPolicy.refusal(.tileAttach(target: .focused, slot: nil, view: nil), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.capture(target: .cwd("work"), lines: nil), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.newTab(project: nil, focus: false, account: nil), machine: "mini")
            == "name the project on mini with --project")
    #expect(RemoteRunPolicy.refusal(.cloneProject(project: nil, name: nil, focus: false), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.close(target: .pane("ab12cd34"), wholeTab: false, force: true), machine: "mini") == nil)
    #expect(RemoteRunPolicy.refusal(.capture(target: .cwd("~/work"), lines: nil), machine: "mini") == nil)
    #expect(RemoteRunPolicy.refusal(.quit(killSessions: true, simulateRestart: false, force: true), machine: "mini") == nil)
}

@Test func anUppercaseOrNonHexIdIsRefused() {
    #expect(RemoteRunPolicy.refusal(.focus(target: .pane("AB12CD34")), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.focus(target: .pane("ab12cd3z")), machine: "mini") != nil)
}

@Test func policyRefusesHopAndInternalRequests() {
    let refused: [ControlRequest] = [
        .remoteRun(machine: "x", request: .status), .accountRunning(surface: "s", account: "a"),
        .remoteConnect(address: "100.1.2.3"), .remoteSignIn, .remoteList, .remoteClose,
        .remoteOpen(machine: "x", project: "p"),
        .hibernateProject(name: "p", asker: "ab12cd34"),
        .handoffAgent(target: .pane("ab12cd34"), asking: true),
        .zmxMigrate(pane: "ab12cd34", force: true), .zmxMigrate(pane: nil),
        .serverMigrate(pane: nil, project: nil), .serverMigrate(pane: "ab12cd34", project: nil, force: true),
    ]
    for request in refused { #expect(RemoteRunPolicy.refusal(request, machine: "mini") != nil) }
    #expect(RemoteRunPolicy.refusal(.hibernateProject(name: "p"), machine: "mini") == nil)
}

@Test func relativePathsAreRefused() {
    #expect(RemoteRunPolicy.refusal(.addProject(path: "x", name: nil, space: nil, focus: false), machine: "mini")
            == "a relative path means nothing on mini; give an absolute path or ~/…")
    #expect(RemoteRunPolicy.refusal(.viewFile(path: "a/b.txt", line: nil, column: nil), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.newProject(path: "/srv/new", name: nil, gitInit: false, focus: false), machine: "mini") == nil)
}

@Test func portableRewritesThisMacsHome() {
    let request = ControlRequest.addProject(path: "/Users/glen/Code/api", name: nil, space: nil, focus: false)
    #expect(RemoteRunPolicy.portable(request, localHome: "/Users/glen")
            == .addProject(path: "~/Code/api", name: nil, space: nil, focus: false))
    #expect(RemoteRunPolicy.portable(.capture(target: .cwd("/Users/glen"), lines: nil), localHome: "/Users/glen")
            == .capture(target: .cwd("~"), lines: nil))
    #expect(RemoteRunPolicy.portable(.viewFile(path: "/Users/glenn/x", line: nil, column: nil), localHome: "/Users/glen")
            == .viewFile(path: "/Users/glenn/x", line: nil, column: nil))
    #expect(RemoteRunPolicy.portable(.status, localHome: "/Users/glen") == .status)
}

@Test func prepareExpandsTildeAgainstTheServingHome() throws {
    let prepared = try RemoteRunPolicy.prepare(.addProject(path: "~/Code/api", name: nil, space: nil, focus: false),
                                               home: "/Users/me", machine: "mini").get()
    #expect(prepared == .addProject(path: "/Users/me/Code/api", name: nil, space: nil, focus: false))
    #expect(try RemoteRunPolicy.prepare(.capture(target: .cwd("~"), lines: 5), home: "/Users/me", machine: "mini").get()
            == .capture(target: .cwd("/Users/me"), lines: 5))
    #expect(throws: RemoteRunRefusal.self) {
        try RemoteRunPolicy.prepare(.addProject(path: "x", name: nil, space: nil, focus: false),
                                    home: "/h", machine: "mini").get()
    }
}

@Test func verbIsTheWireCommand() {
    #expect(RemoteRunPolicy.verb(of: .hibernateProject(name: "p")) == "hibernate")
    #expect(RemoteRunPolicy.verb(of: .close(target: .pane("ab12cd34"), wholeTab: false)) == "close")
}

// MARK: - Which Mac

@Test func commandTargetMatchesByIdThenNameAndNeedsItOnline() throws {
    var mini = RemoteMachine(stableID: "m-1", name: "Mac mini", state: .online, lastSeen: nil, workspace: nil)
    mini.address = "100.1.2.3"
    let laptop = RemoteMachine(stableID: "l-2", name: "Laptop", state: .offline, lastSeen: nil, workspace: nil)
    let machines = [mini, laptop]
    #expect(try RemoteRunPolicy.target(matching: "mac MINI", in: machines, now: Date()).get()
            == RemoteRunTarget(name: "Mac mini", address: "100.1.2.3"))
    #expect(try RemoteRunPolicy.target(matching: "m-1", in: machines, now: Date()).get().name == "Mac mini")
    #expect(RemoteRunPolicy.target(matching: "laptop", in: machines, now: Date())
            == .failure(RemoteRunRefusal(message: "Laptop isn't online (offline)")))
    #expect(RemoteRunPolicy.target(matching: "studio", in: machines, now: Date())
            == .failure(RemoteRunRefusal(message: "no other Mac named 'studio' — known: Laptop, Mac mini")))
    #expect(RemoteRunPolicy.target(matching: "studio", in: [], now: Date())
            == .failure(RemoteRunRefusal(message: "no other Mac named 'studio'")))
}

@Test func aNameTwoMacsShareIsRefusedWithTheirIds() throws {
    // Two MacBook Pros of one user both default to "Glen's MacBook Pro"; a
    // name match must never pick one of them in dictionary order.
    var one = RemoteMachine(stableID: "a-1", name: "MacBook Pro", state: .online, lastSeen: nil, workspace: nil)
    one.address = "100.1.2.3"
    var two = RemoteMachine(stableID: "b-2", name: "macbook pro", state: .online, lastSeen: nil, workspace: nil)
    two.address = "100.1.2.4"
    #expect(RemoteRunPolicy.target(matching: "MacBook Pro", in: [two, one], now: Date())
            == .failure(RemoteRunRefusal(
                message: "two other Macs are named 'MacBook Pro'; name one by its id: a-1, b-2")))
    // Its id still reaches it.
    #expect(try RemoteRunPolicy.target(matching: "b-2", in: [two, one], now: Date()).get().address == "100.1.2.4")
}

/// own, so a project added remotely matches the same folder added there.
@Test func prepareTidiesThePathItExpanded() throws {
    #expect(try RemoteRunPolicy.prepare(.addProject(path: "~/a/../b/./c", name: nil, space: nil, focus: false),
                                        home: "/Users/me", machine: "mini").get()
            == .addProject(path: "/Users/me/b/c", name: nil, space: nil, focus: false))
    #expect(try RemoteRunPolicy.prepare(.capture(target: .cwd("/srv/x/../y"), lines: nil),
                                        home: "/h", machine: "mini").get()
            == .capture(target: .cwd("/srv/y"), lines: nil))
}

/// Tile edits name their view (and slot) remotely: nothing here knows which
/// view is active or which tile is focused there.
@Test func tileEditsNameTheirViewAndSlot() {
    #expect(RemoteRunPolicy.refusal(.tileDetach(slot: 1, collapse: false, view: nil), machine: "mini")
            == "name the tile view on mini with --view")
    #expect(RemoteRunPolicy.refusal(.tileDetach(slot: nil, collapse: false, view: "grid"), machine: "mini")
            == "name the tile on mini with --slot")
    #expect(RemoteRunPolicy.refusal(.tileSplit(slot: nil, vertical: false, view: "grid"), machine: "mini") != nil)
    #expect(RemoteRunPolicy.refusal(.tileAttach(target: .pane("ab12cd34"), slot: nil, view: nil), machine: "mini")
            == "name the tile view on mini with --view")
    #expect(RemoteRunPolicy.refusal(.tileAttach(target: .pane("ab12cd34"), slot: nil, view: "grid"), machine: "mini") == nil)
    #expect(RemoteRunPolicy.refusal(.tileSplit(slot: 2, vertical: true, view: "grid"), machine: "mini") == nil)
}

/// `remote run` reaches other Macs' apps; a machine shown by its server
/// (its app closed, or a Linux box) is reached with `--server`, and naming
/// one says so instead of "no other Mac named".
@Test func aListedServerGetsAHint() {
    let refused = RemoteRunPolicy.target(matching: "zetty-box", in: [], servers: ["zetty-box"], now: Date())
    guard case .failure(let why) = refused else { Issue.record("matched"); return }
    #expect(why.message.contains("zetty --server zetty-box"), "\(why.message)")
}

@Test func anUnlistedNameGetsNone() {
    #expect(RemoteRunPolicy.serverHint(for: "zetty-laptop", servers: ["zetty-box"]) == nil)
    #expect(RemoteRunPolicy.serverHint(for: "laptop", servers: []) == nil)
}

@Test func sshAlwaysGetsAHint() {
    #expect(RemoteRunPolicy.serverHint(for: "ssh:me@box", servers: [])?.contains("zetty --server ssh:me@box") == true)
}
