import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerTailnetTests {
    /// The test server carries its Tailscale node (the bundled build) but
    /// was never signed in: it runs none.
    @Test func aServerWithNoNodeIsOff() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let info = try ServerTailnet.status(socket: s.serverSocket, timeout: 5)
        #expect(info.isOff)
        #expect(!info.isRunning)
    }

    /// Signing out a server that runs no node starts none (a sign-in would
    /// start a real node: the bundled zettyd has one, and tests never sign
    /// in to Tailscale).
    @Test func signingOutWithNoNodeStartsNone() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(try ServerTailnet.logout(socket: s.serverSocket, timeout: 5).isOff)
        #expect(try ServerTailnet.status(socket: s.serverSocket, timeout: 5).isOff)
    }

    @Test func infoReadsTheServersFields() {
        let info = ServerTailnetInfo(reply: [
            "type": "tailnet",
            "tailnet": ["state": "Running", "name": "zetty-mini-server", "address": "192.0.2.16"],
        ])
        #expect(info == ServerTailnetInfo(state: "Running", name: "zetty-mini-server", address: "192.0.2.16",
                                          authURL: nil, error: nil))
        #expect(info?.isRunning == true)
        let pending = ServerTailnetInfo(reply: [
            "type": "tailnet", "tailnet": ["state": "NeedsLogin", "auth_url": "https://login.example/a"],
        ])
        #expect(pending?.needsLogin == true)
        #expect(pending?.authURL == "https://login.example/a")
        #expect(ServerTailnetInfo(reply: ["type": "error", "message": "no"]) == nil)
    }
}
