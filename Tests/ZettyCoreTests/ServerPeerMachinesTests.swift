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

/// The tailnet also lists the Macs' app devices (`zetty-<mac>`), which speak
/// Other Macs' protocol on the same port: only server devices are dialled.
@Test func onlyServerDevicesAreServers() {
    #expect(ServerPeerMachines.isServer(name: "zetty-beam-server"))
    #expect(!ServerPeerMachines.isServer(name: "zetty-mini"))
    #expect(!ServerPeerMachines.isServer(name: "zetty--server"))
    #expect(!ServerPeerMachines.isServer(name: "beam-server"))
}
