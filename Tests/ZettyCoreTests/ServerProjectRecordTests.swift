import Foundation
import Testing
@testable import ZettyCore

/// A project handed to the server and since removed (the app quit before its
/// release ran, or the server was down) is released at a later sync.
@Test func aProjectSwitchedEarlierIsReleasedOnceGone() {
    let a = UUID(), b = UUID()
    #expect(ServerProjectRecord.releases(known: [a, b], switched: [b], switching: []) == [a])
}

/// A sync that runs while a project is being switched on or back leaves it
/// alone: the app has not yet marked it either way.
@Test func aProjectMidSwitchIsLeftAlone() {
    let a = UUID()
    #expect(ServerProjectRecord.releases(known: [a], switched: [], switching: [a]).isEmpty)
}

@Test func theRecordSurvivesARelaunch() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let record = ServerProjectRecord(directory: dir)
    #expect(record.load().isEmpty)
    let a = UUID()
    record.save([a])
    #expect(ServerProjectRecord(directory: dir).load() == [a])
}
