import Foundation
import Testing
@testable import ZettyCore

private func app(_ name: String, node: String?, _ state: RemoteMachine.State) -> RemoteMachine {
    RemoteMachine(stableID: "machine-" + name, name: name, state: state, lastSeen: nil, workspace: nil,
                  address: state == .online ? "192.0.2.1" : nil, node: node)
}

private func server(_ name: String, node: String?, online: Bool) -> RemoteMachine {
    ServerPeerMachines.machine(peer: name, node: node, online: online, admitted: true, refusal: nil,
                               status: online ? ["projects": [[String: Any]]()] : nil, now: Date())
}

/// One Mac's app and server are one tailnet device: its open app is the row.
@Test func anOnlineAppRowHidesItsServerRow() {
    let rows = MachineListing.oneRowPerMachine(
        app: [app("mini", node: "n1", .online)], servers: [server("zetty-mini", node: "n1", online: true)])
    #expect(rows.map(\.stableID) == ["machine-mini"])
}

/// With Zetty closed on a Mac its server still answers: that row shows.
@Test func aClosedAppShowsItsServerRow() {
    let rows = MachineListing.oneRowPerMachine(
        app: [app("mini", node: "n1", .offline)], servers: [server("zetty-mini", node: "n1", online: true)])
    #expect(rows.map(\.stableID) == ["server:zetty-mini"])
}

/// A machine with no app (a Linux box) is its server row.
@Test func aLinuxBoxIsAServerRow() {
    let rows = MachineListing.oneRowPerMachine(
        app: [app("mini", node: "n1", .online)], servers: [server("zetty-box", node: "n2", online: true)])
    #expect(rows.map(\.stableID) == ["machine-mini", "server:zetty-box"])
}

/// Neither answering: the app's row stays, saying when it was last seen.
@Test func nothingOnlineKeepsTheAppRow() {
    let rows = MachineListing.oneRowPerMachine(
        app: [app("mini", node: "n1", .offline)], servers: [server("zetty-mini", node: "n1", online: false)])
    #expect(rows.map(\.stableID) == ["machine-mini"])
}

/// A row with no node known is never matched: both show.
@Test func rowsWithoutANodeAreKept() {
    let rows = MachineListing.oneRowPerMachine(
        app: [app("mini", node: nil, .online)], servers: [server("zetty-mini", node: nil, online: true)])
    #expect(rows.count == 2)
}

@Test func anOnlineAppRowKeepsItsServerRowsRelay() {
    var s = server("zetty-mini", node: "n1", online: true)
    s.relay = "hkg"
    let rows = MachineListing.oneRowPerMachine(app: [app("mini", node: "n1", .online)], servers: [s])
    #expect(rows.map(\.name) == ["mini"])
    #expect(rows.first?.relay == "hkg")
}
