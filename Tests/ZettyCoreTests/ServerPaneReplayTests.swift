import Foundation
import Testing
@testable import ZettyCore

/// A pane `zetty migrate` moved onto the server prints the screen it was
/// moved from, under a divider, before its shell starts.

private func run(_ command: [String]) throws -> (out: String, status: Int32) {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: command[0])
    process.arguments = Array(command.dropFirst())
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return (String(decoding: data, as: UTF8.self), process.terminationStatus)
}

private func tempPath() -> String {
    FileManager.default.temporaryDirectory.appendingPathComponent("replay-\(UUID().uuidString)").path
}

@Test func aReplayingLaunchPrintsTheScreenThenRunsTheCommand() throws {
    let path = tempPath()
    try "old screen\r\n".write(toFile: path, atomically: true, encoding: .utf8)
    let launch = ServerPanes.replaying((["/bin/echo", "after"], [:]), snapshotPath: path)
    let (out, status) = try run(launch.command)
    #expect(status == 0)
    let screen = try #require(out.range(of: "old screen"))
    let divider = try #require(out.range(of: SessionPersistence.serverMovedDivider))
    let after = try #require(out.range(of: "after"))
    #expect(screen.upperBound <= divider.lowerBound && divider.upperBound <= after.lowerBound)
    #expect(out.contains("\u{1B}[2m" + SessionPersistence.serverMovedDivider + "\u{1B}[0m"))
    #expect(!FileManager.default.fileExists(atPath: path))
}

@Test func aMissingScreenStillRunsTheCommand() throws {
    let launch = ServerPanes.replaying((["/bin/echo", "after"], [:]), snapshotPath: tempPath())
    let (out, status) = try run(launch.command)
    #expect(status == 0)
    #expect(out.hasSuffix("after\n"))
}

@Test func aReplayingLaunchKeepsTheEnvironmentAndAPathWithSpaces() throws {
    let env = ["ZDOTDIR": "/x", "TERM": "xterm-ghostty"]
    let path = tempPath() + " with space"
    try "kept\n".write(toFile: path, atomically: true, encoding: .utf8)
    let launch = ServerPanes.replaying((["/bin/echo", "a b"], env), snapshotPath: path)
    #expect(launch.env == env)
    let (out, _) = try run(launch.command)
    #expect(out.contains("kept") && out.hasSuffix("a b\n"))
    #expect(!FileManager.default.fileExists(atPath: path))
}
