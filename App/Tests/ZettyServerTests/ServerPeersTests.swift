import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerPeersTests {
    /// The test server runs no Tailscale node: it knows no peers.
    @Test func aServerWithNoNodeListsNoPeers() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(try ServerPeers.list(socket: s.serverSocket, timeout: 5).isEmpty)
    }

    /// A peer's tailnet address and node (which the app matches a Mac's
    /// app row by) are read with it.
    @Test func aPeerCarriesItsAddressAndNode() {
        let peer = ServerPeer(json: ["name": "zetty-two", "address": "192.0.2.11", "node": "n2",
                                     "online": true, "admitted": true])
        #expect(peer?.address == "192.0.2.11")
        #expect(peer?.node == "n2")
        #expect(ServerPeer(json: ["name": "zetty-x"])?.node == nil)
    }

    /// zettyd's `link`, once its background ping has told: the relay's
    /// name when it is not direct.
    @Test func aPeerCarriesTheRelayItIsReachedThrough() {
        let relayed = ServerPeer(json: ["name": "zetty-two", "online": true, "admitted": true,
                                        "link": ["direct": false, "relay": "hkg", "latency_ms": 130]])
        #expect(relayed?.relay == "hkg")
        let direct = ServerPeer(json: ["name": "zetty-two", "link": ["direct": true, "latency_ms": 2]])
        #expect(direct?.relay == nil)
        #expect(ServerPeer(json: ["name": "zetty-two"])?.relay == nil)
    }

    @Test func aPeerItCannotReachIsAnErrorNamingIt() throws {
        let s = try ServerFixture(); defer { s.stop() }
        do {
            _ = try ServerPeers.status(socket: s.serverSocket, peer: "zetty-nowhere-server", timeout: 5)
            Issue.record("reached a peer that does not exist")
        } catch let error as ServerError {
            #expect(error.message.contains("zetty-nowhere-server"), "\(error.message)")
        }
    }

    /// 7p: an SSH server's name is checked before ssh is run, so it can
    /// never reach ssh as an option.
    @Test func anSSHHostThatReadsAsAnOptionIsRefused() {
        do {
            _ = try ServerConnection(sshHost: "-oProxyCommand=x", client: "t", timeout: 2)
            Issue.record("connected to an option")
        } catch let error as ServerError {
            #expect(error.message.contains("not an ssh host"), "\(error.message)")
        } catch {
            Issue.record("unexpected \(error)")
        }
    }

    @Test func aPeerEntryReadsTheServersFields() {
        let peer = ServerPeer(json: ["name": "zetty-beam-server", "address": "192.0.2.15", "os": "linux",
                                     "online": true, "admitted": false, "refusal": "another user's"])
        #expect(peer == ServerPeer(name: "zetty-beam-server", online: true, admitted: false,
                                   refusal: "another user's", address: "192.0.2.15"))
        #expect(ServerPeer(json: ["online": true]) == nil)
    }
}

/// One slow peer must not hold up the others: three peers that each take
/// a second are asked together.
@Test func peersAreAskedTogether() {
    let start = Date()
    let found = ServerPeers.statuses(of: ["zetty-a-server", "zetty-b-server", "zetty-c-server"]) { name in
        Thread.sleep(forTimeInterval: 1)
        return name == "zetty-b-server" ? .needsUpdate(theirs: 9) : .unreachable
    }
    #expect(Date().timeIntervalSince(start) < 2)
    #expect(found.count == 3)
    if case .needsUpdate(let theirs) = found["zetty-b-server"] { #expect(theirs == 9) } else {
        Issue.record("zetty-b-server: \(String(describing: found["zetty-b-server"]))")
    }
}
