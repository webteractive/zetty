import Foundation
import Testing
@testable import ZettyCore

/// What the window sends when another Mac's project is edited from it: the
/// same requests `zetty remote run` would, never moving that Mac's window.

private func project(_ name: String, panes: [String] = ["ab12cd34"]) -> StatusSnapshot.Project {
    let tab = StatusSnapshot.Tab(title: "t", isActive: true, panes: panes.map {
        StatusSnapshot.Pane(id: $0, title: nil, cwd: nil, tool: nil, agentStatus: nil, isFocused: false, live: true)
    })
    return .init(name: name, isActive: false, hibernated: false, id: "id-\(name)", tabs: [tab])
}

private func mini(_ names: [String], takesCommands: Bool = true) -> RemoteMachine {
    var machine = RemoteMachine(stableID: "nMINI", name: "mini", state: .online, lastSeen: nil,
                                workspace: StatusSnapshot(projects: names.map { project($0) }))
    machine.takesCommands = takesCommands
    return machine
}

private let every: [RemoteViewAction] = [
    .closePane(pane: "ab12cd34"), .closeTab(pane: "ab12cd34"), .newTab, .split(pane: "ab12cd34", vertical: false),
    .breakPane(pane: "ab12cd34"), .restartAgent(pane: "ab12cd34"), .hibernate, .wake,
]

@Test func mapsEveryActionWithFocusFalse() {
    #expect(RemoteViewEdit.request(.closePane(pane: "ab12cd34"), project: "api", force: false)
            == .close(target: .pane("ab12cd34"), wholeTab: false, force: false))
    #expect(RemoteViewEdit.request(.closeTab(pane: "ab12cd34"), project: "api", force: true)
            == .close(target: .pane("ab12cd34"), wholeTab: true, force: true))
    #expect(RemoteViewEdit.request(.newTab, project: "api", force: false)
            == .newTab(project: "api", focus: false, account: nil))
    #expect(RemoteViewEdit.request(.split(pane: "ab12cd34", vertical: true), project: "api", force: false)
            == .split(target: .pane("ab12cd34"), vertical: true, focus: false, account: nil))
    #expect(RemoteViewEdit.request(.breakPane(pane: "ab12cd34"), project: "api", force: false)
            == .breakPane(target: .pane("ab12cd34"), focus: false))
    #expect(RemoteViewEdit.request(.restartAgent(pane: "ab12cd34"), project: "api", force: true)
            == .restartAgent(target: .pane("ab12cd34"), force: true))
    #expect(RemoteViewEdit.request(.hibernate, project: "api", force: false)
            == .hibernateProject(name: "api", force: false, handoff: true))
    #expect(RemoteViewEdit.request(.wake, project: "api", force: false)
            == .wakeProject(name: "api", background: true))
}

@Test func everyRequestPassesThePolicy() {
    for action in every {
        for force in [false, true] {
            let request = RemoteViewEdit.request(action, project: "api", force: force)
            #expect(RemoteRunPolicy.refusal(request, machine: "mini") == nil, "\(action)")
        }
    }
}

@Test func onlyProjectLevelActionsNameTheProject() {
    #expect(every.filter(RemoteViewEdit.needsProject) == [.newTab, .hibernate, .wake])
}

@Test func ambiguousNameIsCaseInsensitive() {
    let shared = StatusSnapshot(projects: [project("api"), project("API")])
    #expect(RemoteViewEdit.isAmbiguous(projectName: "Api", in: shared))
    let apart = StatusSnapshot(projects: [project("api"), project("web")])
    #expect(!RemoteViewEdit.isAmbiguous(projectName: "api", in: apart))
}

@Test func unavailableWhenTheMacTakesNoCommands() {
    let old = mini(["api"], takesCommands: false)
    for action in every {
        #expect(RemoteViewEdit.unavailableReason(action, machine: old, project: "api")
                == "update mini to change its projects from here", "\(action)")
    }
}

@Test func unavailableWhenTheNameIsShared() {
    let shared = mini(["api", "API"])
    #expect(RemoteViewEdit.unavailableReason(.newTab, machine: shared, project: "api")
            == "two projects on mini are named api")
    #expect(RemoteViewEdit.unavailableReason(.hibernate, machine: shared, project: "api")
            == "two projects on mini are named api")
    #expect(RemoteViewEdit.unavailableReason(.wake, machine: shared, project: "api")
            == "two projects on mini are named api")
    #expect(RemoteViewEdit.unavailableReason(.closePane(pane: "ab12cd34"), machine: shared, project: "api") == nil)
    #expect(RemoteViewEdit.unavailableReason(.newTab, machine: mini(["api", "web"]), project: "api") == nil)
}

/// A "do it anyway?" sheet resends to the Mac and project the person
/// confirmed, whatever the window shows by then.
@Test func aResendFindsTheConfirmedTargetAgain() throws {
    let target = RemoteEditTarget(machineID: "nMINI", machineName: "mini", projectKey: "id-api", projectName: "api")
    #expect(target.trackerKey == "nMINI/id-api")
    let (machine, found) = try RemoteViewEdit.current(target, in: [mini(["web", "api"])]).get()
    #expect(machine.stableID == "nMINI")
    #expect(found.name == "api")
}

@Test func aResendRefusesWhenTheTargetIsGone() {
    let target = RemoteEditTarget(machineID: "nMINI", machineName: "mini", projectKey: "id-api", projectName: "api")
    #expect(RemoteViewEdit.current(target, in: [mini(["web"])]).map(\.1.name)
            == .failure(RemoteRunRefusal(message: "api isn't on mini any more")))
    #expect(RemoteViewEdit.current(target, in: []).map(\.1.name)
            == .failure(RemoteRunRefusal(message: "mini isn't listed any more")))
}

/// An offline Mac's edits are off, with the reason, rather than failing
/// on the way out.
@Test func unavailableWhileTheMacIsOffline() {
    var away = mini(["api"])
    away.state = .offline
    #expect(RemoteViewEdit.unavailableReason(.wake, machine: away, project: "api") == "mini isn't online")
    #expect(RemoteViewEdit.unavailableReason(.closePane(pane: "ab12cd34"), machine: away, project: "api")
            == "mini isn't online")
}

/// A wake from another Mac's window wakes the project without selecting it
/// there: that Mac's screen never moves. A plain wake sends no such key, so
/// it stays exactly what older Macs read.
@Test func aWindowWakeRunsInTheBackground() throws {
    let background = ControlRequest.wakeProject(name: "api", background: true)
    let json = String(decoding: try JSONEncoder().encode(background), as: UTF8.self)
    #expect(json.contains("\"background\":true"))
    #expect(try ControlWire.decodeRequest(json) == background)
    let plain = String(decoding: try JSONEncoder().encode(ControlRequest.wakeProject(name: "api")), as: UTF8.self)
    #expect(!plain.contains("background"))
    #expect(try ControlWire.decodeRequest(plain) == .wakeProject(name: "api"))
}

/// A Zetty server's row (7n, 7p) is see-and-type only for now: updating it
/// would change nothing, so the hint says what it is instead.
@Test func aServerRowSaysItsProjectsCannotBeChangedFromHere() {
    let status: [String: Any] = ["projects": [[String: Any]]()]
    let rows = [
        ServerPeerMachines.machine(peer: "zetty-box-server", online: true, admitted: true, refusal: nil,
                                   status: status, now: Date()),
        ServerPeerMachines.machine(sshHost: "me@box", status: status, now: Date()),
    ]
    for server in rows {
        let reason = RemoteViewEdit.unavailableReason(.newTab, machine: server, project: "api")
        #expect(reason == "\(server.name) is a Zetty server: its projects can't be changed from here yet")
    }
}
