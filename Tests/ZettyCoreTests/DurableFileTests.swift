import Foundation
import Testing
@testable import ZettyCore

private func freshDirectory() throws -> URL {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("durable-file-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    return dir
}

@Test func durableWriteCreatesNewFile() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let target = dir.appendingPathComponent("a.json")
    try DurableFile.write(Data("one".utf8), to: target)
    #expect(try Data(contentsOf: target) == Data("one".utf8))
}

@Test func durableWriteReplacesExistingFile() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let target = dir.appendingPathComponent("a.json")
    try DurableFile.write(Data("one".utf8), to: target)
    try DurableFile.write(Data("two".utf8), to: target)
    #expect(try Data(contentsOf: target) == Data("two".utf8))
}

@Test func durableWriteLeavesNoTempFiles() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let target = dir.appendingPathComponent("a.json")
    try DurableFile.write(Data("one".utf8), to: target)
    try DurableFile.write(Data("two".utf8), to: target)
    #expect(try FileManager.default.contentsOfDirectory(atPath: dir.path) == ["a.json"])
}

@Test func durableWriteThrowsWhenDirectoryMissing() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("durable-missing-\(UUID().uuidString)", isDirectory: true)
    #expect(throws: (any Error).self) {
        try DurableFile.write(Data("x".utf8), to: dir.appendingPathComponent("a.json"))
    }
}

@Test func durableWriteIsOwnerOnly() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let target = dir.appendingPathComponent("a.json")
    try DurableFile.write(Data("one".utf8), to: target)
    let mode = try FileManager.default.attributesOfItem(atPath: target.path)[.posixPermissions] as? Int
    #expect(mode == 0o600)
}

private func age(_ url: URL, by seconds: TimeInterval) throws {
    try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(-seconds)],
                                          ofItemAtPath: url.path)
}

@Test func orphanedTempsFromAnInterruptedWriteAreRemoved() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let orphan = dir.appendingPathComponent(".a.json.\(UUID().uuidString).tmp")
    try Data("half".utf8).write(to: orphan)
    try age(orphan, by: 120)
    try Data("kept".utf8).write(to: dir.appendingPathComponent("a.json"))
    #expect(DurableFile.removeOrphanedTemps(in: dir) == 1)
    #expect(try FileManager.default.contentsOfDirectory(atPath: dir.path) == ["a.json"])
}

@Test func aTempStillBeingWrittenIsLeftAlone() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let fresh = dir.appendingPathComponent(".a.json.\(UUID().uuidString).tmp")
    try Data("now".utf8).write(to: fresh)
    #expect(DurableFile.removeOrphanedTemps(in: dir) == 0)
    #expect(FileManager.default.fileExists(atPath: fresh.path))
}

@Test func onlyDurableFileTempsAreRemoved() throws {
    let dir = try freshDirectory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let others = [".hidden", "notes.tmp", ".a.json.not-a-uuid.tmp", ".zmx-\(UUID().uuidString)"]
    for name in others {
        let url = dir.appendingPathComponent(name)
        try Data("x".utf8).write(to: url)
        try age(url, by: 3600)
    }
    #expect(DurableFile.removeOrphanedTemps(in: dir) == 0)
    #expect(Set(try FileManager.default.contentsOfDirectory(atPath: dir.path)) == Set(others))
}

@Test func sweepingAMissingDirectoryRemovesNothing() {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("durable-none-\(UUID().uuidString)")
    #expect(DurableFile.removeOrphanedTemps(in: dir) == 0)
}
