import Foundation
import Testing
@testable import ZettyServer

/// The holder identity's grants through the server. No test asks for a real
/// grant: that would prompt on the machine running them.
@Suite(.serialized) struct ServerPermissionsTests {
    @Test func permissionsReportNamesThreeGrants() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let report = try ServerPermissions.report(socket: s.serverSocket, timeout: 5)
        let grants = try #require(report["grants"] as? [[String: Any]])
        #expect(grants.compactMap { $0["kind"] as? String } == ["full_disk", "accessibility", "screen_recording"])
    }

    @Test func permissionsFromAStoppedServerThrowsWithinItsTimeout() throws {
        let s = try ServerFixture(); defer { kill(s.process.processIdentifier, SIGCONT); s.stop() }
        kill(s.process.processIdentifier, SIGSTOP)
        let start = Date()
        #expect(throws: (any Error).self) { try ServerPermissions.report(socket: s.serverSocket, timeout: 0.5) }
        #expect(Date().timeIntervalSince(start) < 1.5)
    }

    @Test func requestOfAnUnknownKindThrows() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect(throws: ServerError.self) {
            try ServerPermissions.request(socket: s.serverSocket, kind: "bogus", timeout: 5)
        }
    }

    /// No server listening is "unreachable", told apart from a server that
    /// answers with an error (an older one, a missing holder).
    @Test func aStoppedServerIsUnreachable() throws {
        let s = try ServerFixture()
        let socket = s.serverSocket
        s.stop()
        #expect(throws: ServerPermissions.Unreachable.self) {
            try ServerPermissions.report(socket: socket, timeout: 1)
        }
    }

    @Test func aRefusalIsTheServersOwnError() throws {
        let s = try ServerFixture(); defer { s.stop() }
        do {
            _ = try ServerPermissions.request(socket: s.serverSocket, kind: "bogus", timeout: 5)
            Issue.record("no error")
        } catch let error as ServerError {
            #expect(error.message.contains("not a grant"))
        }
    }
}
