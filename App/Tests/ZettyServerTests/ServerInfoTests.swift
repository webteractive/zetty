import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerInfoTests {
    @Test func versionNamesTheBuild() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let build = try ServerInfo.version(socket: s.serverSocket, timeout: 5)
        #expect(!build.isEmpty && build.contains("("), "\(build)")
    }

    @Test func versionFromAStoppedServerIsUnreachable() throws {
        let s = try ServerFixture()
        let socket = s.serverSocket
        s.stop()
        #expect(throws: ServerUnreachable.self) { try ServerInfo.version(socket: socket, timeout: 1) }
    }
}
