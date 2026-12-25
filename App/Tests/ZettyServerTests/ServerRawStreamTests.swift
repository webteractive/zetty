import Foundation
import Testing
@testable import ZettyServer

/// Raw connections zettyd hands the app: Other Macs callers it took on
/// 47391, and dials to another Mac's app. Taking one and reaching a peer
/// run on the stand-in tailnet only a debug zettyd has, and are proven
/// through the same C functions in zetty-client's tests (incoming.rs);
/// the bundled zettyd here runs no node, so these are its refusals.
@Suite(.serialized) struct ServerRawStreamTests {
    @Test func aCallerThatIsNotWaitingCannotBeTaken() throws {
        let s = try ServerFixture(); defer { s.stop() }
        do {
            _ = try ServerRawStream.takeIncoming(socket: s.serverSocket, id: 41)
            Issue.record("took a caller that never called")
        } catch let error as ServerError {
            #expect(error.message.contains("41"), "\(error.message)")
        }
    }

    @Test func dialAppWithNoNodeNamesThePeer() throws {
        let s = try ServerFixture(); defer { s.stop() }
        do {
            _ = try ServerRawStream.dialApp(socket: s.serverSocket, peer: "zetty-nowhere", timeout: 2)
            Issue.record("reached a peer with no node")
        } catch let error as ServerError {
            #expect(error.message.contains("zetty-nowhere"), "\(error.message)")
        }
    }

    @Test func anUnreachableSocketThrows() {
        #expect(throws: ServerError.self) {
            try ServerRawStream.takeIncoming(socket: "/tmp/zetty-no-such.sock", id: 1)
        }
        #expect(throws: ServerError.self) {
            try ServerRawStream.dialApp(socket: "/tmp/zetty-no-such.sock", peer: "zetty-x", timeout: 1)
        }
    }
}
