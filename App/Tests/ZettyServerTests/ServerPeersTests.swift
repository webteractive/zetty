import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerPeersTests {
    /// The test server runs no Tailscale node: it knows no peers.
    @Test func aServerWithNoNodeListsNoPeers() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(try ServerPeers.list(socket: s.serverSocket, timeout: 5).isEmpty)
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

    @Test func aPeerEntryReadsTheServersFields() {
        let peer = ServerPeer(json: ["name": "zetty-beam-server", "address": "192.0.2.15", "os": "linux",
                                     "online": true, "admitted": false, "refusal": "another user's"])
        #expect(peer == ServerPeer(name: "zetty-beam-server", online: true, admitted: false,
                                   refusal: "another user's"))
        #expect(ServerPeer(json: ["online": true]) == nil)
    }
}
