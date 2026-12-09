import Foundation
import Testing
@testable import ZettyCore

/// `zetty zmx migrate`, `zetty-zmx-auto-migrate`, the zmx version in
/// `status`, and the divider a moved pane's screen is replayed with (spec
/// 2026-12-09-zmx-auto-migration-design.md, sections 3 and 5).

// MARK: - The verb

@Test func zmxMigrateCarriesItsTargetAndForce() {
    let cases: [([String], ControlRequest)] = [
        (["zmx", "migrate", "ab12"], .zmxMigrate(pane: "ab12", force: false)),
        (["zmx", "migrate", "--all"], .zmxMigrate(pane: nil, force: false)),
        (["zmx", "migrate", "--all", "--force"], .zmxMigrate(pane: nil, force: true)),
        (["zmx", "migrate", "--force", "ab12", "--json"], .zmxMigrate(pane: "ab12", force: true)),
    ]
    for (arguments, expected) in cases {
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

/// Moving whatever holds focus, or every pane, is not something to do by
/// accident: a target is required, and only one.
@Test func zmxMigrateRefusesToGuessItsTarget() {
    for arguments in [["zmx", "migrate"], ["zmx", "migrate", "--force"], ["zmx", "migrate", "ab12", "--all"],
                      ["zmx", "migrate", "ab12", "cd34"], ["zmx", "migrate", "--all", "--bogus"]] {
        let (exit, recorder) = runIsolated(arguments)
        #expect(recorder.requests.isEmpty, "\(arguments) sent \(recorder.requests)")
        #expect(exit == 2, "\(arguments)")
    }
}

@Test func zmxMigrateHelpNeverReachesTheApp() {
    for form in [["zmx", "migrate", "--help"], ["zmx", "migrate", "--all", "--force", "--help"],
                 ["zmx", "migrate", "ab12", "-h"]] {
        let (exit, recorder) = runIsolated(form)
        #expect(recorder.requests.isEmpty, "\(form) sent \(recorder.requests)")
        #expect(exit == 0)
        #expect(recorder.output.contains("zetty zmx migrate"))
        #expect(recorder.output.contains("DESTRUCTIVE"))
    }
}

@Test func zmxMigrateRoundTripsOnTheWire() throws {
    let request = ControlRequest.zmxMigrate(pane: "ab12", force: true)
    #expect(try ControlWire.decodeRequest(ControlWire.encodeLine(request)) == request)
    // An older CLI's silence means not forced.
    let bare = try ControlWire.decodeRequest(#"{"command":"zmx-migrate"}"#)
    #expect(bare == .zmxMigrate(pane: nil, force: false))
    #expect(!request.refusesBusyPanes)
}

@Test func theReportRoundTripsAndReadsInWords() throws {
    let report = ZmxMigrationReport(bundledVersion: "1.0.2",
                                    moving: [.init(pane: "ab12cd34", version: "0.6.0")],
                                    left: [.init(pane: "ef56ab78", version: "0.6.0", reason: "busy (sleep)")])
    let response = ControlResponse.zmxMigration(report)
    #expect(try ControlWire.decodeResponse(ControlWire.encodeLine(response)) == response)

    let lines = ControlCLI.zmxMigrationLines(report)
    #expect(lines.contains { $0.contains("ab12cd34") && $0.contains("0.6.0") && $0.contains("1.0.2") })
    #expect(lines.contains { $0.contains("ef56ab78") && $0.contains("busy (sleep)") })

    let nothing = ControlCLI.zmxMigrationLines(ZmxMigrationReport(bundledVersion: "1.0.2", moving: [], left: []))
    #expect(nothing == ["every pane already runs zmx 1.0.2"])
}

// MARK: - status

@Test func statusShowsTheZmxVersionOnlyWhenItIsNotTheBundledOne() throws {
    let old = StatusSnapshot.Pane(id: "ab12cd34", title: nil, cwd: "/Users/me", tool: nil, agentStatus: nil,
                                  isFocused: false, live: true, zmx: "0.6.0")
    let current = StatusSnapshot.Pane(id: "ef56ab78", title: nil, cwd: "/Users/me", tool: nil, agentStatus: nil,
                                      isFocused: false, live: true)
    let snapshot = StatusSnapshot(projects: [
        .init(name: "work", isActive: true, hibernated: false,
              tabs: [.init(title: "zsh", isActive: true, panes: [old, current])]),
    ])
    let lines = ControlCLI.statusLines(snapshot)
    #expect(lines.contains { $0.contains("ab12cd34") && $0.contains("‹zmx 0.6.0›") })
    #expect(lines.contains { $0.contains("ef56ab78") && !$0.contains("zmx") })

    // Absent from the JSON for a current pane, and an older payload decodes.
    let json = String(decoding: try JSONEncoder().encode(current), as: UTF8.self)
    #expect(!json.contains("zmx"))
    let decoded = try JSONDecoder().decode(StatusSnapshot.Pane.self, from: try JSONEncoder().encode(old))
    #expect(decoded.zmx == "0.6.0")
}

// MARK: - Config

@Test func autoMigrateDefaultsOnAndRoundTrips() {
    #expect(AppConfig.parse("").zmxAutoMigrate == true)
    #expect(AppConfig.parse("zetty-zmx-auto-migrate = false").zmxAutoMigrate == false)
    #expect(AppConfig.parse("zetty-zmx-auto-migrate = off").zmxAutoMigrate == false)
    #expect(AppConfig(zmxAutoMigrate: false).rendered().contains("zetty-zmx-auto-migrate = false"))
    #expect(AppConfig().rendered().contains("zetty-zmx-auto-migrate = true"))
    // Zetty's own key: never forwarded to ghostty.
    #expect(AppConfig.parse("zetty-zmx-auto-migrate = true").ghostty.isEmpty)
}

// MARK: - The replayed screen

@Test func aMovedPaneSaysSoInsteadOfRestart() {
    let moved = SessionPersistence.attachCommand(
        zmxPath: "/z/zmx", surfaceID: UUID(uuidString: "ABCDEF01-0000-0000-0000-000000000000")!,
        restoreScriptPath: "/Users/me/.zetty/scrollback-restore.sh",
        snapshotPath: "/Users/me/.zetty/snapshots/zetty-abcdef01.vt", snapshotKind: .moved)
    #expect(moved.hasSuffix(" /Users/me/.zetty/snapshots/zetty-abcdef01.vt moved"))
    // A restart snapshot renders as before.
    let restart = SessionPersistence.attachCommand(
        zmxPath: "/z/zmx", surfaceID: UUID(uuidString: "ABCDEF01-0000-0000-0000-000000000000")!,
        restoreScriptPath: "/s.sh", snapshotPath: "/x.vt")
    #expect(restart == "/bin/sh /s.sh /z/zmx zetty-abcdef01 /x.vt")
}

/// Runs the generated wrapper with a stub zmx whose `attach` prints CLEAR
/// (zmx 1.0.2 sends ESC[2J ESC[H when it creates a session) and then runs
/// `$SHELL`, as zmx does for a new session. Returns what reached the pane.
private func runWrapper(kind: String, sessionShell: Bool) throws -> (output: String, snapshotLeft: Bool) {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("zetty-moved-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let scriptURL = dir.appendingPathComponent(SessionPersistence.restoreScriptName)
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)
    let shellURL = dir.appendingPathComponent(SessionPersistence.sessionShellName)
    try SessionPersistence.sessionShellContents.write(to: shellURL, atomically: true, encoding: .utf8)
    let stubURL = dir.appendingPathComponent("zmx")
    try "#!/bin/sh\n[ \"$1\" = attach ] || exit 1\necho CLEAR\nexec /bin/sh \"$SHELL\" </dev/null\n"
        .write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)
    let snapshotURL = dir.appendingPathComponent("zetty-test1234.vt")
    try "OLD SCREEN\n".write(to: snapshotURL, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234", snapshotURL.path] + (kind.isEmpty ? [] : [kind])
    // Without the session shell, zmx's own shell (here one that reads no input).
    var environment = ["PATH": "/usr/bin:/bin", "SHELL": "/usr/bin/true"]
    if sessionShell {
        environment["SHELL"] = shellURL.path
        environment["ZETTY_SESSION_SHELL"] = "/usr/bin/true"
    }
    process.environment = environment
    let stdout = Pipe()
    process.standardOutput = stdout
    try process.run()
    let output = String(decoding: stdout.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()
    return (output, FileManager.default.fileExists(atPath: snapshotURL.path))
}

/// zmx 1.0.2 clears the screen when `attach` creates a session, so a moved
/// pane's screen replayed only BEFORE the attach was wiped (seen in the
/// isolated test app, 2026-12-09). The new session's shell replays it again
/// after the clear, as it does a restart snapshot; the copy printed before
/// stays for scrollback.
@Test func aMovedScreenIsReplayedInsideTheNewSessionAfterItsClear() throws {
    let run = try runWrapper(kind: "moved", sessionShell: true)
    let clear = try #require(run.output.range(of: "CLEAR\n"))
    let afterClear = run.output[clear.upperBound...]
    #expect(afterClear.contains("OLD SCREEN\n"))
    #expect(afterClear.contains(SessionPersistence.movedDivider))
    #expect(!run.output.contains(SessionPersistence.restoreDivider))
    #expect(!run.snapshotLeft)
}

@Test func withoutTheSessionShellTheWrapperStillReplaysAMovedScreen() throws {
    let run = try runWrapper(kind: "moved", sessionShell: false)
    #expect(run.output.hasPrefix("OLD SCREEN\n"))
    #expect(run.output.contains(SessionPersistence.movedDivider))
    #expect(!run.snapshotLeft)
}

@Test func aRestartSnapshotIsStillReplayedByTheWrapper() throws {
    let run = try runWrapper(kind: "", sessionShell: true)
    #expect(run.output.hasPrefix("OLD SCREEN\n"))
    #expect(run.output.contains(SessionPersistence.restoreDivider))
    #expect(!run.output.contains(SessionPersistence.movedDivider))
}
