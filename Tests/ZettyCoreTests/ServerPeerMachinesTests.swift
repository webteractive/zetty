import Foundation
import Testing
@testable import ZettyCore

private var snapshot: [String: Any] { ["projects": [[String: Any]]()] }

@Test func anAdmittedPeerWithItsStatusIsOnline() throws {
    let m = ServerPeerMachines.machine(peer: "zetty-beam-server", online: true, admitted: true, refusal: nil,
                                       status: snapshot, now: Date(timeIntervalSince1970: 100))
    #expect(m.state == .online)
    #expect(m.name == "zetty-beam-server")
    #expect(m.workspace != nil)
    #expect(m.lastSeen == Date(timeIntervalSince1970: 100))
    // What the relay dials while its feed is live: the peer, by name.
    #expect(m.address == "zetty-beam-server")
}

@Test func aRefusedPeerKeepsTheWords() {
    let m = ServerPeerMachines.machine(peer: "zetty-x-server", online: true, admitted: false,
                                       refusal: "zetty-x-server belongs to another user", status: nil, now: Date())
    #expect(m.state == .refused("zetty-x-server belongs to another user"))
}

@Test func anUnreachablePeerIsOffline() {
    let offline = ServerPeerMachines.machine(peer: "zetty-a-server", online: false, admitted: true, refusal: nil,
                                             status: nil, now: Date())
    #expect(offline.state == .offline)
    let silent = ServerPeerMachines.machine(peer: "zetty-a-server", online: true, admitted: true, refusal: nil,
                                            status: nil, now: Date())
    #expect(silent.state == .offline)
    #expect(silent.workspace == nil)
    #expect(silent.address == nil)
}

/// The same Mac can show twice, by its app's device and its server's: the
/// keys never collide, and only a server machine names a peer.
@Test func serverMachinesAreKeyedApartFromTheAppsDevices() {
    let m = ServerPeerMachines.machine(peer: "zetty-mini-server", online: false, admitted: true, refusal: nil,
                                       status: nil, now: Date())
    #expect(m.stableID == "server:zetty-mini-server")
    #expect(ServerPeerMachines.peer(of: m) == "zetty-mini-server")
    let appDevice = RemoteMachine(stableID: "abc123", name: "mini", state: .online, lastSeen: nil, workspace: nil)
    #expect(ServerPeerMachines.peer(of: appDevice) == nil)
}

/// zetty-rs inside the app hands a plain `attach` to the app, so a server
/// pane's relay names the peer with `--server`; it runs through a shell, so
/// only a plain `zetty-` name and a hex pane id are let in.
@Test func aServerPanesRelayGoesThroughZettyRs() {
    let rs = "/Applications/zetty.app/Contents/Helpers/zetty-rs"
    #expect(RemoteAttachTarget.serverRelayCommand(executable: rs, peer: "zetty-beam-server", pane: "ab12cd34")
        == "\(rs) --server zetty-beam-server attach --pane ab12cd34")
    for peer in ["beam", "zetty-a;rm", "zetty-a b", "zetty-$(x)", ""] {
        #expect(RemoteAttachTarget.serverRelayCommand(executable: rs, peer: peer, pane: "ab12cd34") == nil, "\(peer)")
    }
    #expect(RemoteAttachTarget.serverRelayCommand(executable: rs, peer: "zetty-a", pane: "zz;") == nil)
    #expect(RemoteAttachTarget.serverRelayCommand(executable: "/a b/zetty-rs", peer: "zetty-a", pane: "ab12cd34") == nil)
}

/// A server row keeps its tailnet node, which one-row-per-machine matches.
@Test func aServerRowKeepsItsNode() {
    let m = ServerPeerMachines.machine(peer: "zetty-beam", node: "n9", online: true, admitted: true,
                                       refusal: nil, status: snapshot, now: Date())
    #expect(m.node == "n9")
}

/// A peer on another protocol version shows as needing an update, not as
/// offline (Other Macs does the same).
@Test func aPeerOnAnotherProtocolNeedsAnUpdate() {
    let m = ServerPeerMachines.machine(peer: "zetty-old-server", online: true, admitted: true, refusal: nil,
                                       status: nil, theirs: 51, now: Date())
    #expect(m.state == .needsUpdate(theirs: 51))
    #expect(m.address == nil)
}

private func online(_ name: String) -> RemoteMachine {
    ServerPeerMachines.machine(peer: name, online: true, admitted: true, refusal: nil,
                               status: ["projects": [[String: Any]]()], now: Date(timeIntervalSince1970: 1))
}

private func offline(_ name: String) -> RemoteMachine {
    ServerPeerMachines.machine(peer: name, online: false, admitted: true, refusal: nil, status: nil, now: Date())
}

/// One poll that times out over a slow path must not close a view the
/// user is typing into: an online server stays online through two missed
/// polls, and goes offline on the third.
@Test func aServerRidesOutTwoMissedPolls() {
    var tracker = ServerPeerTracker()
    #expect(tracker.update([online("zetty-a-server")]).map(\.state) == [.online])
    #expect(tracker.update([offline("zetty-a-server")]).map(\.state) == [.online])
    let kept = tracker.update([offline("zetty-a-server")])
    #expect(kept.map(\.state) == [.online])
    #expect(kept.first?.address == "zetty-a-server")
    #expect(tracker.update([offline("zetty-a-server")]).map(\.state) == [.offline])
    // A good poll starts the count again.
    _ = tracker.update([online("zetty-a-server")])
    #expect(tracker.update([offline("zetty-a-server")]).map(\.state) == [.online])
}

/// While this Mac's server restarts its list cannot be read: nothing
/// changes, rather than every server vanishing.
@Test func anUnreadableListChangesNothing() {
    var tracker = ServerPeerTracker()
    _ = tracker.update([online("zetty-a-server")])
    #expect(tracker.update(nil).map(\.name) == ["zetty-a-server"])
}

/// A server gone from the list is kept the same two polls, then dropped;
/// one never seen online is not kept at all.
@Test func aServerLeavingTheListIsKeptBriefly() {
    var tracker = ServerPeerTracker()
    _ = tracker.update([online("zetty-a-server"), offline("zetty-b-server")])
    #expect(tracker.update([]).map(\.name) == ["zetty-a-server"])
    #expect(tracker.update([]).map(\.name) == ["zetty-a-server"])
    #expect(tracker.update([]).isEmpty)
}

/// A refusal or a version mismatch is news, not a missed poll.
@Test func aRefusalShowsAtOnce() {
    var tracker = ServerPeerTracker()
    _ = tracker.update([online("zetty-a-server")])
    let refused = ServerPeerMachines.machine(peer: "zetty-a-server", online: true, admitted: false,
                                             refusal: "not yours", status: nil, now: Date())
    #expect(tracker.update([refused]).map(\.state) == [.refused("not yours")])
}

/// An offline server row says when it was last seen, as an app's own
/// device row does: the time comes from its last online poll.
@Test func anOfflineServerKeepsWhenItWasLastSeen() {
    var tracker = ServerPeerTracker()
    _ = tracker.update([online("zetty-a-server")])
    for _ in 0..<ServerPeerTracker.allowedMisses { _ = tracker.update([offline("zetty-a-server")]) }
    let gone = tracker.update([offline("zetty-a-server")])
    #expect(gone.map(\.state) == [.offline])
    #expect(gone.first?.lastSeen == Date(timeIntervalSince1970: 1))
    // Still so at the polls after.
    #expect(tracker.update([offline("zetty-a-server")]).first?.lastSeen == Date(timeIntervalSince1970: 1))
}

/// A server whose name can't go into a relay line gets a placeholder that
/// says so, not panes that die at once: the view asks before it builds.
@Test func aServerNameThatCannotBeRelayedIsKnownBeforehand() {
    for peer in ["zetty-box-server", "ssh:me@box"] {
        #expect(RemoteAttachTarget.isUsableServerPeer(peer), "\(peer)")
    }
    for peer in ["zetty-a b-server", "zetty-a;x", "ssh:-oProxy", "box"] {
        #expect(!RemoteAttachTarget.isUsableServerPeer(peer), "\(peer)")
        #expect(RemoteAttachTarget.serverRelayCommand(executable: "/x/zetty-rs", peer: peer, pane: "ab12cd34") == nil)
    }
}

@Test func aRelayedPeerSaysSoInItsSummaryAndReport() {
    let m = ServerPeerMachines.machine(peer: "zetty-mini", online: true, admitted: true, refusal: nil,
                                       status: snapshot, relay: "hkg", now: Date())
    #expect(m.relay == "hkg")
    #expect(RemoteMachineSummary.text(for: m, now: Date()) == "0 · via relay")
    #expect(RemoteMachinesReport.Machine(m, now: Date()).relay == "hkg")
    let direct = ServerPeerMachines.machine(peer: "zetty-mini", online: true, admitted: true, refusal: nil,
                                            status: snapshot, now: Date())
    #expect(RemoteMachineSummary.text(for: direct, now: Date()) == "0")
}
