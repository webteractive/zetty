import Testing
import Foundation
@testable import ZettyCore

private let idA = UUID(uuidString: "ABCDEF01-2345-6789-ABCD-EF0123456789")!
private let idB = UUID(uuidString: "11111111-2222-3333-4444-555555555555")!

@Test func sessionNameIsStableShortHexOfUUID() {
    #expect(SessionPersistence.sessionName(for: idA) == "zetty-abcdef01")
    // Deterministic: same UUID → same name (relaunch reattaches).
    #expect(SessionPersistence.sessionName(for: idA) == SessionPersistence.sessionName(for: idA))
}

@Test func attachCommandUsesZmxPathAndName() {
    let cmd = SessionPersistence.attachCommand(zmxPath: "/opt/homebrew/bin/zmx", surfaceID: idA)
    // ZMX_SESSION must be stripped: if Zetty was launched from inside a
    // zmx-backed terminal (e.g. Supacode), an inherited ZMX_SESSION makes
    // `zmx attach` kill that session instead of attaching ours.
    // ZMX_NO_DETACH_KEY: zmx detaches on Ctrl+\ otherwise, which ends the
    // pane's command and leaves "Process exited" over a live session.
    #expect(cmd == "/usr/bin/env -u ZMX_SESSION ZMX_NO_DETACH_KEY=1 /opt/homebrew/bin/zmx attach zetty-abcdef01")
}

/// The line that turns zmx's detach key off comes before the script's
/// first `attach`. Read from the text rather than run: these suites spawn
/// enough shells already, and more of them running in parallel made
/// `theSenderKeepsItsCopyUntilTheReceiverHasIt` drop its descriptor.
private func turnsDetachKeyOffBeforeAttaching(_ script: String) -> Bool {
    guard let off = script.range(of: "export ZMX_NO_DETACH_KEY=1\n"),
          let attach = script.range(of: "\"$1\" attach") else { return false }
    return off.upperBound <= attach.lowerBound
}

@Test func restoreScriptAttachesWithTheDetachKeyOff() {
    #expect(turnsDetachKeyOffBeforeAttaching(SessionPersistence.restoreScriptContents))
}

@Test func servedAttachRunsWithTheDetachKeyOff() {
    // A viewer's Ctrl+\ would otherwise end the served attach on this Mac.
    #expect(turnsDetachKeyOffBeforeAttaching(RemoteServedAttach.script))
}

@Test func attachCommandWithRestoreScriptWrapsAttach() {
    let cmd = SessionPersistence.attachCommand(
        zmxPath: "/opt/homebrew/bin/zmx",
        surfaceID: idA,
        restoreScriptPath: "/Users/g/.zetty/scrollback-restore.sh")
    // Plain space-separated tokens — ghostty's `command` parser can't be
    // relied on for quote grouping, so nothing here may need quoting.
    #expect(cmd == "/bin/sh /Users/g/.zetty/scrollback-restore.sh /opt/homebrew/bin/zmx zetty-abcdef01")
}

@Test func restoreScriptReplaysHistoryThenAttaches() {
    let script = SessionPersistence.restoreScriptContents
    #expect(script.hasPrefix("#!/bin/sh"))
    // ZMX_SESSION inherited from a zmx-backed terminal makes `zmx attach`
    // kill that session — the script must strip it for both invocations.
    #expect(script.contains("unset ZMX_SESSION"))
    let history = script.range(of: "\"$1\" history \"$2\" --vt 2>/dev/null")
    let attach = script.range(of: "  \"$1\" attach \"$2\"")
    #expect(history != nil)
    #expect(attach != nil)
    if let history, let attach {
        #expect(history.lowerBound < attach.lowerBound)   // replay BEFORE attach
    }
}

@Test func restoreScriptInvokesHistoryThenAttachWithoutZmxSession() throws {
    // Behavioral check with a stub zmx: history first, then attach, both with
    // the session name, both with ZMX_SESSION stripped even when inherited.
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-restore-test-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }

    let scriptURL = dir.appendingPathComponent("scrollback-restore.sh")
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)

    let logURL = dir.appendingPathComponent("calls.log")
    let stubURL = dir.appendingPathComponent("zmx")
    try """
    #!/bin/sh
    echo "$1 $2 ${ZMX_SESSION:-none}" >> "\(logURL.path)"
    """.write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234"]
    var env = ProcessInfo.processInfo.environment
    env["ZMX_SESSION"] = "inherited-parent-session"
    process.environment = env
    try process.run()
    process.waitUntilExit()

    let calls = try String(contentsOf: logURL, encoding: .utf8)
    #expect(calls == "history zetty-test1234 none\nattach zetty-test1234 none\n")
    #expect(process.terminationStatus == 0)
}

@Test func listParsingKeepsOnlyZettySessions() {
    let output = """
    zetty-abcdef01
    someone-elses-session
    zetty-11111111
    """
    #expect(SessionPersistence.zettySessions(fromList: output) == ["zetty-abcdef01", "zetty-11111111"])
}

@Test func orphanDiffingExcludesLiveSurfaces() {
    let existing = ["zetty-abcdef01", "zetty-11111111", "zetty-deadbeef"]
    let orphans = SessionPersistence.orphans(existing: existing, liveSurfaceIDs: [idA, idB])
    #expect(orphans == ["zetty-deadbeef"])
}

@Test func configParsesNotificationKeys() {
    #expect(AppConfig.parse("notify-sound = false").notifySound == false)
    #expect(AppConfig.parse("notify-badge = false").notifyBadge == false)
    #expect(AppConfig.parse("notify-system = false").notifySystem == false)
    #expect(AppConfig.parse("").notifySound == true)    // defaults on
    #expect(AppConfig.parse("").notifyBadge == true)
    #expect(AppConfig.parse("").notifySystem == true)
    // Reserved: must not leak into the ghostty passthrough.
    #expect(AppConfig.parse("notify-sound = false\nnotify-badge = false\nnotify-system = false").ghostty.isEmpty)
    // Round-trips through rendered().
    let config = AppConfig(notifySound: false, notifyBadge: false, notifySystem: false)
    #expect(AppConfig.parse(config.rendered()) == config)
}

@Test func configParsesPreserveSessions() {
    #expect(AppConfig.parse("preserve-sessions = true").preserveSessions == true)
    #expect(AppConfig.parse("preserve-sessions = false").preserveSessions == false)
    #expect(AppConfig.parse("").preserveSessions == true)    // default on since zmx ships inside
    // Reserved: must not leak into the ghostty passthrough.
    #expect(AppConfig.parse("preserve-sessions = true").ghostty.isEmpty)
    // Round-trips through rendered().
    let config = AppConfig(preserveSessions: true)
    #expect(AppConfig.parse(config.rendered()) == config)
}

@Test func configParsesRestoreScrollback() {
    #expect(AppConfig.parse("restore-scrollback = false").restoreScrollback == false)
    #expect(AppConfig.parse("restore-scrollback = true").restoreScrollback == true)
    #expect(AppConfig.parse("").restoreScrollback == true)   // default on
    // Reserved: must not leak into the ghostty passthrough.
    #expect(AppConfig.parse("restore-scrollback = false").ghostty.isEmpty)
    // Round-trips through rendered().
    let config = AppConfig(restoreScrollback: false)
    #expect(AppConfig.parse(config.rendered()) == config)
}

@Test func configParsesRestartRecovery() {
    #expect(AppConfig.parse("").restartRecovery == true)
    #expect(AppConfig.parse("zetty-restart-recovery = false").restartRecovery == false)
    #expect(AppConfig.parse("zetty-restart-recovery = off").restartRecovery == false)
    let rendered = AppConfig(restartRecovery: false).rendered()
    #expect(rendered.contains("zetty-restart-recovery = false"))
    // Reserved: must never reach ghostty (which would drop the whole config).
    #expect(AppConfig.parse("zetty-restart-recovery = true").ghostty.isEmpty)
}

// MARK: - Restart snapshots

@Test func attachCommandAppendsSnapshotPathAsFourthToken() {
    let cmd = SessionPersistence.attachCommand(
        zmxPath: "/opt/homebrew/bin/zmx",
        surfaceID: idA,
        restoreScriptPath: "/Users/g/.zetty/scrollback-restore.sh",
        snapshotPath: "/Users/g/.zetty/snapshots/zetty-abcdef01.vt")
    #expect(cmd == "/bin/sh /Users/g/.zetty/scrollback-restore.sh /opt/homebrew/bin/zmx zetty-abcdef01 /Users/g/.zetty/snapshots/zetty-abcdef01.vt")
    // Without the script there is nothing to replay the file; the bare form is unchanged.
    let bare = SessionPersistence.attachCommand(zmxPath: "/opt/homebrew/bin/zmx", surfaceID: idA,
                                                snapshotPath: "/x.vt")
    #expect(bare == "/usr/bin/env -u ZMX_SESSION ZMX_NO_DETACH_KEY=1 /opt/homebrew/bin/zmx attach zetty-abcdef01")
}

@Test func restoreScriptReplaysSnapshotFileInsteadOfHistoryAndDeletesIt() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-restore-snap-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }

    let scriptURL = dir.appendingPathComponent("scrollback-restore.sh")
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)
    let logURL = dir.appendingPathComponent("calls.log")
    let stubURL = dir.appendingPathComponent("zmx")
    try """
    #!/bin/sh
    echo "$1 $2" >> "\(logURL.path)"
    """.write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)
    let snapshotURL = dir.appendingPathComponent("zetty-test1234.vt")
    try "REPLAYED SCREEN\n".write(to: snapshotURL, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234", snapshotURL.path]
    process.environment = ["PATH": "/usr/bin:/bin"]   // no session shell: the wrapper replays it alone
    let stdout = Pipe()
    process.standardOutput = stdout
    try process.run()
    let output = String(data: stdout.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
    process.waitUntilExit()

    #expect(output.hasPrefix("REPLAYED SCREEN\n"))
    #expect(output.contains(SessionPersistence.restoreDivider))
    #expect(try String(contentsOf: logURL, encoding: .utf8) == "attach zetty-test1234\n")   // no history call
    #expect(!FileManager.default.fileExists(atPath: snapshotURL.path))                      // consumed
}

@Test func restoreScriptFallsBackToHistoryWhenSnapshotFileIsMissing() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-restore-nosnap-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let scriptURL = dir.appendingPathComponent("scrollback-restore.sh")
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)
    let logURL = dir.appendingPathComponent("calls.log")
    let stubURL = dir.appendingPathComponent("zmx")
    try "#!/bin/sh\necho \"$1 $2\" >> \"\(logURL.path)\"\n".write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234", dir.appendingPathComponent("gone.vt").path]
    try process.run()
    process.waitUntilExit()
    #expect(try String(contentsOf: logURL, encoding: .utf8) == "history zetty-test1234\nattach zetty-test1234\n")
}

/// Runs the restore wrapper against a stub zmx whose first attach ends as if
/// by the repaint signal and whose second ends normally. `history` prints
/// "SCREEN" and logs whether the clear was already printed when it ran;
/// after the repaint it fails when `alive` is false, as zmx does for a
/// session that has gone.
private func runRepaint(alive: Bool) throws -> (calls: String, printed: String, status: Int32) {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-repaint-test-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let scriptURL = dir.appendingPathComponent("scrollback-restore.sh")
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)
    let logURL = dir.appendingPathComponent("calls.log")
    let outURL = dir.appendingPathComponent("out")
    let flagURL = dir.appendingPathComponent("repainted")
    let stubURL = dir.appendingPathComponent("zmx")
    let listed = alive ? "printf 'name=%s\\tpid=1\\n' zetty-test1234" : ":"
    let gone = alive ? ":" : "[ -f \"\(flagURL.path)\" ] && exit 1"
    try """
    #!/bin/sh
    case "$1" in
      list) echo list >> "\(logURL.path)"; \(listed) ;;
      history)
        if grep -q 2J "\(outURL.path)"; then echo "history after clear" >> "\(logURL.path)"
        else echo history >> "\(logURL.path)"; fi
        \(gone)
        printf SCREEN ;;
      attach) echo attach >> "\(logURL.path)"
        [ -f "\(flagURL.path)" ] && exit 0; touch "\(flagURL.path)"; exit \(128 + SessionPersistence.repaintSignal) ;;
    esac
    """.write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)
    FileManager.default.createFile(atPath: outURL.path, contents: nil)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234"]
    process.standardOutput = try FileHandle(forWritingTo: outURL)
    try process.run()
    process.waitUntilExit()
    return (try String(contentsOf: logURL, encoding: .utf8),
            try String(contentsOf: outURL, encoding: .utf8), process.terminationStatus)
}

@Test func restoreScriptRepaintsAfterTheRepaintSignalOnly() throws {
    // The second attach ends normally, and so does the wrapper.
    let run = try runRepaint(alive: true)
    #expect(run.status == 0)
    #expect(run.printed == "SCREEN" + RemoteSizeHandoff.clearScreen + "SCREEN")
}

@Test func aRepaintFetchesTheScreenBeforeClearingIt() throws {
    // Clearing first left the pane blank while zmx answered, and `zmx list`
    // answered in 4s on the mini: one second for each session that runs
    // another zmx version (2026-11-17). A history that works already says
    // the session is there.
    #expect(try runRepaint(alive: true).calls == "history\nattach\nhistory\nattach\n")
}

@Test func aRepaintOfASessionThatHasGoneEndsTheWrapper() throws {
    // History fails for a session that has gone; the wrapper must not attach,
    // which would start a new one.
    let run = try runRepaint(alive: false)
    #expect(run.calls == "history\nattach\nhistory\nlist\n")
    #expect(run.status == 0)
}

// MARK: - Probe coverage: sessions `zmx list` misses

@Test func missingSessionTakesDaemonShellPID() {
    let daemons = ["zetty-aaaa": ZmxDaemon(pid: 10, executable: "/old/zmx", shellPID: 11)]
    #expect(SessionPersistence.sessionPIDs(listed: [:], daemons: daemons, wanted: ["zetty-aaaa"]) == ["zetty-aaaa": 11])
}

@Test func listedPIDWinsOverDaemon() {
    let daemons = ["zetty-aaaa": ZmxDaemon(pid: 10, executable: "/old/zmx", shellPID: 11)]
    #expect(SessionPersistence.sessionPIDs(listed: ["zetty-aaaa": 20], daemons: daemons, wanted: ["zetty-aaaa"])
            == ["zetty-aaaa": 20])
}

@Test func unwantedDaemonIsIgnored() {
    let daemons = ["zetty-bbbb": ZmxDaemon(pid: 10, executable: "/old/zmx", shellPID: 11),
                   "zetty-cccc": ZmxDaemon(pid: 12, executable: "/old/zmx", shellPID: nil)]
    #expect(SessionPersistence.sessionPIDs(listed: ["zetty-aaaa": 20], daemons: daemons,
                                           wanted: ["zetty-aaaa", "zetty-cccc"]) == ["zetty-aaaa": 20])
}

// MARK: - The session's shell

/// zmx starts a new session's shell with the attaching client's environment,
/// so the shell inherited ZMX_NO_DETACH_KEY and a zmx run inside the pane
/// lost its own detach key, in every shell (security review of
/// 9e58763..cb4df1b). The wrapper zmx starts as `$SHELL` drops it, puts the
/// real SHELL back, and execs the real login shell as a login shell.
@Test func theSessionShellDropsTheNoDetachKeyAndStartsTheRealLoginShell() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-session-shell-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let wrapper = dir.appendingPathComponent(SessionPersistence.sessionShellName)
    try SessionPersistence.sessionShellContents.write(to: wrapper, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [wrapper.path]
    process.environment = ["ZMX_NO_DETACH_KEY": "1", "ZETTY_SESSION_SHELL": "/bin/sh",
                           "SHELL": wrapper.path, "PATH": "/usr/bin:/bin"]
    let input = Pipe(), output = Pipe()
    process.standardInput = input
    process.standardOutput = output
    try process.run()
    input.fileHandleForWriting.write(Data("echo \"arg0=$0\"; env; exit\n".utf8))
    try input.fileHandleForWriting.close()
    let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()

    #expect(text.contains("arg0=-sh\n"))
    #expect(text.contains("SHELL=/bin/sh\n"))
    #expect(!text.contains("ZMX_NO_DETACH_KEY"))
    #expect(!text.contains("ZETTY_SESSION_SHELL"))
}

@Test func bothAttachCommandsStartANewSessionThroughTheSessionShell() {
    let shell = SessionPersistence.SessionShell(wrapperPath: "/Users/g/.zetty/session-shell.sh", loginShell: "/bin/bash")
    let bare = SessionPersistence.attachCommand(zmxPath: "/z/zmx", surfaceID: idA, sessionShell: shell)
    #expect(bare == "/usr/bin/env -u ZMX_SESSION ZMX_NO_DETACH_KEY=1 ZETTY_SESSION_SHELL=/bin/bash SHELL=/Users/g/.zetty/session-shell.sh /z/zmx attach zetty-abcdef01")
    let restore = SessionPersistence.attachCommand(zmxPath: "/z/zmx", surfaceID: idA,
                                                   restoreScriptPath: "/Users/g/.zetty/scrollback-restore.sh",
                                                   sessionShell: shell)
    #expect(restore == "/usr/bin/env ZETTY_SESSION_SHELL=/bin/bash SHELL=/Users/g/.zetty/session-shell.sh /bin/sh /Users/g/.zetty/scrollback-restore.sh /z/zmx zetty-abcdef01")
}

// MARK: - Restart snapshots replay inside the new session

/// A restart snapshot printed only by the wrapper was wiped the moment the
/// first attach drew the brand-new session (`ESC[2J ESC[H` over an empty
/// screen): every recovered pane came back blank. With the session shell in
/// play the wrapper prints it once for the surface's scrollback and hands the
/// file to the new session, whose shell prints it again, so zmx's own screen
/// (what the attach draws, and what history and capture read) holds it.
@Test func restoreScriptHandsTheSnapshotToTheNewSessionWhenTheSessionShellIsInPlay() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-restore-handoff-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let scriptURL = dir.appendingPathComponent("scrollback-restore.sh")
    try SessionPersistence.restoreScriptContents.write(to: scriptURL, atomically: true, encoding: .utf8)
    let logURL = dir.appendingPathComponent("calls.log")
    let stubURL = dir.appendingPathComponent("zmx")
    try """
    #!/bin/sh
    echo "$1 $2 snapshot=$ZETTY_RESTORE_SNAPSHOT" >> "\(logURL.path)"
    """.write(to: stubURL, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stubURL.path)
    let snapshotURL = dir.appendingPathComponent("zetty-test1234.vt")
    try "REPLAYED SCREEN\n".write(to: snapshotURL, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [scriptURL.path, stubURL.path, "zetty-test1234", snapshotURL.path]
    process.environment = ["ZETTY_SESSION_SHELL": "/bin/sh", "PATH": "/usr/bin:/bin"]
    let stdout = Pipe()
    process.standardOutput = stdout
    try process.run()
    let output = String(data: stdout.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
    process.waitUntilExit()

    #expect(output == "REPLAYED SCREEN\n")                         // once, for the scrollback; no divider yet
    #expect(try String(contentsOf: logURL, encoding: .utf8)
            == "attach zetty-test1234 snapshot=\(snapshotURL.path)\n")
    #expect(FileManager.default.fileExists(atPath: snapshotURL.path))  // the session shell consumes it
}

@Test func theSessionShellReplaysAHandedSnapshotThenDeletesIt() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-session-shell-snap-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let wrapper = dir.appendingPathComponent(SessionPersistence.sessionShellName)
    try SessionPersistence.sessionShellContents.write(to: wrapper, atomically: true, encoding: .utf8)
    let snapshotURL = dir.appendingPathComponent("zetty-test1234.ckpt.vt")
    try "REPLAYED SCREEN\n".write(to: snapshotURL, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [wrapper.path]
    process.environment = ["ZETTY_SESSION_SHELL": "/bin/sh", "ZETTY_RESTORE_SNAPSHOT": snapshotURL.path,
                           "SHELL": wrapper.path, "PATH": "/usr/bin:/bin"]
    let input = Pipe(), output = Pipe()
    process.standardInput = input
    process.standardOutput = output
    try process.run()
    input.fileHandleForWriting.write(Data("echo ENV-START; env; exit\n".utf8))
    try input.fileHandleForWriting.close()
    let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()

    #expect(text.hasPrefix("REPLAYED SCREEN\n"))
    #expect(text.contains(SessionPersistence.restoreDivider))
    #expect(!FileManager.default.fileExists(atPath: snapshotURL.path))
    #expect(!text.contains("ZETTY_RESTORE_SNAPSHOT"))               // never leaks into the real shell
}

@Test func theSessionShellPrintsNoDividerWithoutASnapshot() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("zetty-session-shell-nosnap-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let wrapper = dir.appendingPathComponent(SessionPersistence.sessionShellName)
    try SessionPersistence.sessionShellContents.write(to: wrapper, atomically: true, encoding: .utf8)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = [wrapper.path]
    process.environment = ["ZETTY_SESSION_SHELL": "/bin/sh",
                           "ZETTY_RESTORE_SNAPSHOT": dir.appendingPathComponent("gone.vt").path,
                           "SHELL": wrapper.path, "PATH": "/usr/bin:/bin"]
    let input = Pipe(), output = Pipe()
    process.standardInput = input
    process.standardOutput = output
    try process.run()
    input.fileHandleForWriting.write(Data("echo READY; exit\n".utf8))
    try input.fileHandleForWriting.close()
    let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()

    #expect(text == "READY\n")
}
