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

/// A pane moved from one switched project to another in one save: sent in
/// the wrong order, the server still holds it in the first and refuses the
/// second (`exists`), which is sent again once the rest have gone.
@Test func aSendRefusedAsExistsIsTriedAgainAfterTheRest() {
    let giver = UUID(), taker = UUID()
    var serverHasPaneIn = giver
    var sends: [UUID] = []
    struct Refused: Error { let exists: Bool }
    let failed = ServerProjectRecord.sendAll([taker, giver], retryable: { ($0 as? Refused)?.exists == true }) { id in
        sends.append(id)
        if id == taker, serverHasPaneIn == giver { throw Refused(exists: true) }
        if id == giver { serverHasPaneIn = taker }
    }
    #expect(failed.isEmpty)
    #expect(sends == [taker, giver, taker])
    let other = ServerProjectRecord.sendAll([giver], retryable: { _ in false }) { _ in throw Refused(exists: false) }
    #expect(other.map(\.0) == [giver], "other failures are not retried")
}

/// What one switch-on did, for the tests below.
private final class SwitchOnLog {
    var known = false
    var calls: [String] = []
}

private struct Refused: Error { let code: String }
private struct NoAnswer: Error {}

private func switchOn(_ log: SwitchOnLog, importing: Error?, replacing: Error? = nil) throws {
    try ServerProjectRecord.switchOn(
        remember: { log.known = true; log.calls.append("remember") },
        forget: { log.known = false; log.calls.append("forget") },
        importProject: { log.calls.append("import"); if let importing { throw importing } },
        replace: { log.calls.append("replace"); if let replacing { throw replacing } },
        refusal: { ($0 as? Refused)?.code })
}

/// An import that timed out may have reached the server, which finishes an
/// edit it started: the project stays known, so a later sync releases it if
/// the app never takes it as switched.
@Test func aSwitchOnWithNoAnswerStaysKnown() {
    let log = SwitchOnLog()
    #expect(throws: NoAnswer.self) { try switchOn(log, importing: NoAnswer()) }
    #expect(log.known)
    #expect(log.calls == ["remember", "import"])
}

/// The server holds it already (an earlier switch whose answer never came):
/// the switch replaces its copy and succeeds.
@Test func aSwitchOnTheServerHasAlreadyIsAReplace() throws {
    let log = SwitchOnLog()
    try switchOn(log, importing: Refused(code: "exists"))
    #expect(log.known)
    #expect(log.calls == ["remember", "import", "replace"])
}

/// Refused outright (or `exists` over a pane of another project, which the
/// replace then cannot find): the server took nothing, so it is not known.
@Test func aRefusedSwitchOnIsForgotten() {
    let log = SwitchOnLog()
    #expect(throws: Refused.self) { try switchOn(log, importing: Refused(code: "bad_request")) }
    #expect(!log.known)
    let other = SwitchOnLog()
    #expect(throws: Refused.self) {
        try switchOn(other, importing: Refused(code: "exists"), replacing: Refused(code: "not_found"))
    }
    #expect(!other.known)
    #expect(other.calls == ["remember", "import", "replace", "forget"])
}
