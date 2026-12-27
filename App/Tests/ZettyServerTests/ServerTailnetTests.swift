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

    /// A rename with no node running is kept for its start, and says the
    /// node is off; a name that is not Zetty's is the server's refusal.
    @Test func renameIsSentAndReadBack() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(try ServerTailnet.rename(socket: s.serverSocket, name: "zetty-test-desk", timeout: 5).isOff)
        let saved = try String(contentsOfFile: s.dir + "/server/state/tailnet-name", encoding: .utf8)
        #expect(saved == "zetty-test-desk")
        #expect(throws: ServerError.self) {
            try ServerTailnet.rename(socket: s.serverSocket, name: "desk", timeout: 5)
        }
    }

    /// What this machine serves its peers is kept by zettyd for its next
    /// starts, the app closed or not.
    @Test func servingIsSetAndKept() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try ServerTailnet.setServing(socket: s.serverSocket, server: false, app: true, timeout: 5)
        let data = try #require(FileManager.default.contents(atPath: s.dir + "/server/state/serving.json"))
        let kept = try JSONSerialization.jsonObject(with: data) as? [String: Bool]
        #expect(kept == ["server": false, "app": true])
    }

    /// With no node there is no status to read.
    @Test func aFullStatusWithNoNodeIsNil() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(try ServerTailnet.fullStatus(socket: s.serverSocket, timeout: 5) == nil)
    }

    /// A name zettyd refuses never touches the sign-in (tests never write
    /// the Keychain: only the refusal is exercised here).
    /// After an adoption the old zettyd exits: the wait ends once the
    /// connection to it does, so its last moments never read as "back up".
    @Test func theWaitEndsWhenTheServerGoes() throws {
        let s = try ServerFixture()
        let conn = try ServerConnection(socket: s.serverSocket, client: "test", timeout: 5)
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.3) { s.stop() }
        #expect(ServerTailnet.waitUntilGone(conn, within: 5))
    }

    @Test func aServerThatStaysIsNotGone() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try ServerConnection(socket: s.serverSocket, client: "test", timeout: 5)
        #expect(!ServerTailnet.waitUntilGone(conn, within: 0.5))
    }

    @Test func adoptingUnderANameThatIsNotZettysIsRefused() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(throws: ServerError.self) {
            try ServerTailnet.adopt(socket: s.serverSocket, state: Data([1, 2]), name: "desk", timeout: 5)
        }
    }

    @Test func anAdoptionReplySaysWhetherTheOldDeviceWasLeft() {
        #expect(ServerTailnet.adopted(["type": "adopted", "restarting": true, "old_device_left": true])
                == ServerTailnet.Adopted(restarting: true, oldDeviceLeft: true))
        // An older zettyd says nothing about it.
        #expect(ServerTailnet.adopted(["type": "adopted", "restarting": false])
                == ServerTailnet.Adopted(restarting: false, oldDeviceLeft: false))
    }

    @Test func anUnreachableSocketThrows() {
        #expect(throws: (any Error).self) {
            try ServerTailnet.fullStatus(socket: "/tmp/zetty-no-such.sock", timeout: 1)
        }
        #expect(throws: (any Error).self) {
            try ServerTailnet.rename(socket: "/tmp/zetty-no-such.sock", name: "zetty-x", timeout: 1)
        }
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
