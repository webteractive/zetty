import Foundation
import Testing
@testable import ZettyCore

// Phase 7p: Zetty servers reached over SSH, named in
// `zetty-server-ssh-hosts`, as sidebar machines.

private var snapshot: [String: Any] { ["projects": [[String: Any]]()] }

@Test func sshHostsRoundTripThroughTheConfig() {
    let c = AppConfig.parse("zetty-server-ssh-hosts = box, me@vm.local\n")
    #expect(c.serverSSHHosts == ["box", "me@vm.local"])
    #expect(c.rendered().contains("zetty-server-ssh-hosts = box, me@vm.local"))
    #expect(AppConfig.parse(c.rendered()) == c)
    #expect(AppConfig.parse("").serverSSHHosts == [])
}

/// A name ssh could read as an option, or a shell as more than a word, is
/// dropped; a repeat shows once.
@Test func unusableSSHHostsAreDropped() {
    let c = AppConfig.parse("zetty-server-ssh-hosts = -oProxyCommand=x, a b, box, box ,ok_1, $(id)\n")
    #expect(c.serverSSHHosts == ["box", "ok_1"])
}

@Test func anSSHHostIsANameOrUserAtName() {
    for good in ["box", "me@box", "web1.example.com", "a-b_c.d", "_x"] {
        #expect(SSHServerHost.isValid(good), "\(good)")
    }
    for bad in ["", "-x", "@box", ".box", "a b", "box;id", "a/b", "box:22", "ssh://box", "\u{e9}", "a\nb",
                String(repeating: "a", count: 256)] {
        #expect(!SSHServerHost.isValid(bad), "\(bad)")
    }
}

@Test func anSSHHostWithItsStatusIsAnOnlineServer() {
    let m = ServerPeerMachines.machine(sshHost: "me@box", status: snapshot, now: Date(timeIntervalSince1970: 100))
    #expect(m.stableID == "server:ssh:me@box")
    #expect(m.name == "me@box")
    #expect(m.state == .online)
    #expect(m.lastSeen == Date(timeIntervalSince1970: 100))
    // The relay goes over ssh itself, not through this Mac's server.
    #expect(m.address == "ssh:me@box")
    #expect(ServerPeerMachines.peer(of: m) == "ssh:me@box")
}

@Test func anSSHHostThatDidNotAnswerIsOffline() {
    let m = ServerPeerMachines.machine(sshHost: "box", status: nil, now: Date())
    #expect(m.state == .offline)
    #expect(m.address == nil)
    let old = ServerPeerMachines.machine(sshHost: "box", status: nil, theirs: 9, now: Date())
    #expect(old.state == .needsUpdate(theirs: 9))
}

@Test func anSSHServersPaneRelaysOverSSH() {
    let rs = "/Applications/zetty.app/Contents/Helpers/zetty-rs"
    #expect(RemoteAttachTarget.serverRelayCommand(executable: rs, peer: "ssh:me@box", pane: "ab12cd34")
        == "\(rs) --server ssh:me@box attach --pane ab12cd34")
    for peer in ["ssh:", "ssh:-x", "ssh:a b", "ssh:box;id", "ssh:$(id)"] {
        #expect(RemoteAttachTarget.serverRelayCommand(executable: rs, peer: peer, pane: "ab12cd34") == nil, "\(peer)")
    }
    // The teardown finds it by the same target it was recorded with.
    #expect(RelayProcesses.target(of: [rs, "--server", "ssh:me@box", "attach", "--pane", "ab12cd34"])
        == "ssh:me@box:ab12cd34")
}

// The rows shown are the last poll's, filtered by the current settings: a
// host taken off and put back (a typo fixed) shows again at once, though
// the poll that follows brings nothing new.
@Test func aHostPutBackShowsAgainWithoutANewPoll() {
    let now = Date()
    var rows = ServerPeerRows()
    rows.set(tailnet: false, sshHosts: ["a", "b"])
    rows.received(["a", "b"].map { ServerPeerMachines.machine(sshHost: $0, status: snapshot, now: now) })
    #expect(rows.shown.map(\.name) == ["a", "b"])
    rows.set(tailnet: false, sshHosts: ["a"])
    #expect(rows.shown.map(\.name) == ["a"])
    rows.set(tailnet: false, sshHosts: ["a", "b"])
    #expect(rows.shown.map(\.name) == ["a", "b"])
}

@Test func tailnetServersComeBackWhenOtherMacsIsTurnedOnAgain() {
    let now = Date()
    var rows = ServerPeerRows()
    rows.set(tailnet: true, sshHosts: ["a"])
    rows.received([
        ServerPeerMachines.machine(peer: "zetty-one-server", online: true, admitted: true, refusal: nil,
                                   status: snapshot, now: now),
        ServerPeerMachines.machine(sshHost: "a", status: snapshot, now: now),
    ])
    rows.set(tailnet: false, sshHosts: ["a"])
    #expect(rows.shown.map(\.name) == ["a"])
    rows.set(tailnet: true, sshHosts: ["a"])
    #expect(rows.shown.count == 2)
}
