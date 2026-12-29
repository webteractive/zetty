import Foundation
import ZettyGhostty
import ZettyServer

/// Thin process wrapper around the `zmx` binary (session persistence daemon).
///
/// GUI apps don't inherit the shell's PATH, so zmx is located via the standard
/// install directories. All calls are best-effort: a missing binary or failed
/// invocation degrades gracefully (a leftover session is just an orphan the
/// Settings window can clean up).
enum ZmxRunner {

    /// The app's server panes (`Surface.onServer`), by the name their zmx
    /// session would have: the per-session calls below answer those from
    /// Zetty's server instead (zetty-server.md, "Server panes"). Empty until
    /// `ServerPaneHost` registers a pane, so with none everything below runs
    /// exactly as it always has.
    static let servers = ServerSessionRoute()

    /// The zmx for new sessions: the versioned copy of the bundled helper
    /// (`ZmxBinaries`), or nil when the bundle's helper is missing or broken.
    /// Calls that name sessions are routed to each session's own binary
    /// inside `run`, whatever path the caller passes.
    static func locate() -> String? {
        ZmxBinaries.forNewSessions
    }

    /// Full `zmx list` → Zetty session names, both prefixes (empty on any
    /// failure), without the unreachable ones.
    static func listZettySessions(zmxPath: String) -> [String] {
        // The full list, not --short: zmx 1.0's --short leaves out sessions
        // whose daemon runs another version, and they are still ours. Those
        // whose zmx is gone are left out: every caller (the orphan reap,
        // Settings' orphan kill, the hibernated-leftover sweep) means to end
        // them, and no zmx can, so they would only be retried forever.
        guard let output = run(zmxPath, ["list"]) else { return [] }
        let unreachable = ZmxBinaries.unreachable
        return SessionPersistence.sessionNames(fromList: output).filter { !unreachable.contains($0) }
    }

    /// `zmx list` → session name to root shell pid (empty on any failure),
    /// with the server panes' (`servers`). No zmx (`zmxPath` nil): the
    /// server panes' alone. Blocking — call off-main, or with a `timeout`
    /// where that cannot be helped: a hung zmx otherwise holds the caller
    /// for good.
    static func sessionPIDs(zmxPath: String?, timeout: TimeInterval? = nil) -> [String: Int32] {
        let onServer = servers.sessionPIDs()
        guard let zmxPath, let output = run(zmxPath, ["list"], timeout: timeout) else { return onServer }
        var pids = SessionPersistence.sessionPIDs(fromList: output)
        // A session of another zmx version lists as unreachable, without a
        // pid; its shell is its daemon's child in the process table.
        let unreachable = SessionPersistence.unreachableSessions(fromList: output)
        if !unreachable.isEmpty, let ps = psSnapshot(timeout: timeout) {
            let daemons = ZmxDaemons.daemons(psOutput: ps)
            for session in unreachable {
                if let shell = daemons[session]?.shellPID { pids[session] = shell }
            }
        }
        return pids.merging(onServer) { zmx, _ in zmx }
    }

    /// `zmx list` → session name to root shell pid for the sessions it can
    /// reach, or nil when the call failed or outran `timeout` (the probe then
    /// tells "no answer" from "no sessions", `[:]`). Sessions it can't reach
    /// are the caller's to fill from the process table
    /// (`SessionPersistence.sessionPIDs(listed:daemons:wanted:)`).
    static func sessionPIDsIfListed(zmxPath: String, timeout: TimeInterval) -> [String: Int32]? {
        guard let output = run(zmxPath, ["list"], timeout: timeout) else { return nil }
        return SessionPersistence.sessionPIDs(fromList: output).merging(servers.sessionPIDs()) { zmx, _ in zmx }
    }

    /// One process-table snapshot, feeding BOTH foreground resolution and the
    /// task manager's session load (nil on failure). Blocking — call off-main.
    ///
    /// One sweep, deliberately: a second polling loop is the mistake the git
    /// pill and synchronous chrome refresh already made here.
    static func psSnapshot(timeout: TimeInterval? = nil) -> String? {
        run("/bin/ps", ["-axo", ProcessTable.psFormat], timeout: timeout)
    }

    /// `zmx history <session>` — the session's retained scrollback as plain
    /// text (nil when the session doesn't exist). Blocking.
    static func history(session: String, zmxPath: String, timeout: TimeInterval? = nil) -> String? {
        if servers.owns(session) {
            return servers.history(session, vt: false, timeout: timeout).map { String(decoding: $0, as: UTF8.self) }
        }
        return run(zmxPath, ["history", session], timeout: timeout)
    }

    /// `zmx history <session> --vt` — the session's scrollback WITH attributes,
    /// as raw bytes (nil when the session doesn't exist or zmx fails). Bytes,
    /// not String: escape sequences must round-trip untouched into the pane.
    /// Blocking. `timeout` bounds it for a caller that polls: without one a
    /// hung zmx holds its thread for good.
    static func historyVT(session: String, zmxPath: String, timeout: TimeInterval? = nil) -> Data? {
        if servers.owns(session) { return servers.history(session, vt: true, timeout: timeout) }
        return runData(zmxPath, ["history", session, "--vt"], timeout: timeout)
    }

    /// Kills the given sessions in the background (fire-and-forget).
    static func kill(sessions all: [String], zmxPath: String) {
        guard !all.isEmpty else { return }
        let onServer = all.filter(servers.owns)
        let sessions = all.filter { !onServer.contains($0) }
        DispatchQueue.global(qos: .utility).async {
            // A closed pane comes through here, and a Codex among them, on
            // zmx or the server (typed through the route, still registered),
            // would otherwise leave its commands running under its daemon.
            stopCodexTerminals(in: all)
            // Server panes end through the server, never `zmx kill`.
            servers.end(onServer)
            guard !sessions.isEmpty else { return }
            _ = run(zmxPath, ["kill"] + sessions)
            // The last session of an older zmx may just have ended: its store
            // copy goes in the same run.
            ZmxBinaries.sweepAfterEnding(sessions)
        }
    }

    /// The bound on each zmx call inside `endSessions`. Generous — they
    /// normally take milliseconds — so it only ever trips on a hung zmx.
    static let teardownCallTimeout: TimeInterval = 5

    /// Ends a hibernating project's sessions gracefully: the core has already
    /// typed `exit` into the idle shells and had each Codex stop its
    /// terminals (`teardown`); this waits up to the grace period for them to
    /// go, then kills whatever is still listed. `completion` runs on main
    /// once nothing of the plan is left alive — only then may the caller free
    /// the panes' surfaces, since freeing a live preserved surface can block
    /// the main thread.
    static func endSessions(_ plan: Teardown, zmxPath: String,
                            completion: @escaping @MainActor () -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            // Every call is bounded: a hung zmx must delay a hibernate, never
            // pin its panes (and any queued wake) for good.
            let timeout = teardownCallTimeout
            // nil when `zmx list` itself failed — which proves nothing, unlike
            // `listZettySessions`'s empty answer, which would read as "every
            // session is gone" and let the caller free live surfaces.
            //
            // The full list, not --short: zmx 1.0's --short leaves out every
            // session of another zmx version, which would read as "already
            // gone" and free live surfaces. An unreachable session is left
            // out instead: no zmx can end it, so waiting on it only stalls.
            // A server pane's session counts while its holder lives, so its
            // shell gets the same grace to take its `exit`.
            func list() -> Set<String>? {
                run(zmxPath, ["list"], timeout: timeout).map {
                    Set(SessionPersistence.sessionNames(fromList: $0)).subtracting(ZmxBinaries.unreachable)
                        .union(servers.sessionPIDs().keys)
                }
            }
            var listed = list()
            let deadline = Date() + teardownGracePeriod
            while !(listed.map { plan.exitsFinished(listed: $0) } ?? false), Date() < deadline {
                Thread.sleep(forTimeInterval: 0.2)
                listed = list()
            }
            let remaining = listed.map { plan.remaining(listed: $0) } ?? plan.all
            // Server panes are ended through the server, and waited for: a
            // wake right after must not attach to the session being ended.
            let onServer = remaining.filter(servers.owns)
            servers.killAndWait(onServer, timeout: timeout)
            let toKill = remaining.filter { !onServer.contains($0) }
            if !toKill.isEmpty { _ = run(zmxPath, ["kill"] + toKill, timeout: timeout) }
            // `zmx kill` exiting is not the sessions being gone, and the caller
            // frees their surfaces next: confirm, and force what is left.
            if let after = list(), case let left = plan.remaining(listed: after).filter({ !servers.owns($0) }),
               !left.isEmpty {
                _ = run(zmxPath, ["kill"] + left + ["--force"], timeout: timeout)
            }
            DispatchQueue.main.async { MainActor.assumeIsolated { completion() } }
            // After the caller hears back: a hibernated pane may have been the
            // last session of an older zmx, whose store copy then goes.
            ZmxBinaries.sweepAfterEnding(plan.all)
        }
    }

    /// Has every Codex among `sessions` stop what it has running before the
    /// caller ends them: the core reads which sessions hold Codex and types
    /// what each screen calls for (`codex_stop`), one at a time unless
    /// `together` (the quit path, where the wait is the user's). Codex's
    /// commands run under its shared daemon, and killing the session does
    /// not reach them. Set by `AppDelegate` once the core is open; blocking,
    /// off-main only.
    nonisolated(unsafe) static var codexStopper: (@Sendable (_ sessions: [String], _ together: Bool) -> Void)?

    static func stopCodexTerminals(in sessions: [String], together: Bool = false) {
        guard !sessions.isEmpty else { return }
        codexStopper?(sessions, together)
    }

    /// A teardown, as the core planned it: the sessions typed `exit`
    /// (`exit`, idle shells) and every session to end (`all`).
    struct Teardown: Sendable {
        var exit: [String]
        var all: [String]

        /// Every session typed `exit` has gone.
        func exitsFinished(listed: Set<String>) -> Bool { !exit.contains(where: listed.contains) }

        /// What is still alive and must be killed.
        func remaining(listed: Set<String>) -> [String] { all.filter(listed.contains) }
    }

    /// How long idle shells typed `exit` get to go (their logout hooks run)
    /// before whatever is left is killed.
    static let teardownGracePeriod: TimeInterval = 3

    /// Kills the given sessions and waits for zmx to finish — for the quit
    /// path, where an async kill could race app termination.
    static func killAndWait(sessions all: [String], zmxPath: String) {
        let onServer = all.filter(servers.owns)
        let sessions = all.filter { !onServer.contains($0) }
        defer { servers.killAndWait(onServer, timeout: teardownCallTimeout) }
        guard !sessions.isEmpty else { return }
        // A full shutdown ends every session, and a Codex among them would
        // leave its commands running under its daemon with no pane left to
        // stop them from. All at once: the quit is waiting on this.
        stopCodexTerminals(in: sessions, together: true)
        _ = run(zmxPath, ["kill"] + sessions)
    }

    /// `zmx send <session> <text>` — raw input into the session's PTY.
    ///
    /// Works whether or not a client is attached, which is what lets a pane be
    /// hidden behind a placeholder while its agent is quit and resumed: nothing
    /// has to be detached, and crucially nothing has to be FREED. Tearing a
    /// live preserved surface down is `ghostty_surface_free`, the call that
    /// disabled `free-background-panes-after` because it can block the main
    /// thread — see that section. Driving the session from outside sidesteps
    /// the whole question.
    ///
    /// Blocking — call off-main.
    @discardableResult
    static func send(session: String, text: String, zmxPath: String,
                     timeout: TimeInterval? = nil) -> Bool {
        if servers.owns(session) { return servers.send(session, text: text, timeout: timeout) }
        return run(zmxPath, ["send", session, text], timeout: timeout) != nil
    }

    // MARK: - Private

    /// Runs a binary, returning stdout on exit 0 (nil otherwise). Blocking —
    /// call off-main for anything slow.
    @discardableResult
    private static func run(_ path: String, _ args: [String],
                            timeout: TimeInterval? = nil) -> String? {
        runData(path, args, timeout: timeout).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// `run` without routing, for a binary chosen on purpose (`ZmxBinaries`
    /// reading a binary's version, and non-zmx tools).
    static func runDirect(_ path: String, _ args: [String], timeout: TimeInterval? = nil) -> String? {
        runProcess(path, args, timeout: timeout).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// Routes a zmx call to the binary of the sessions it names
    /// (`ZmxBinaries`), since a client of another zmx version hangs against a
    /// daemon instead of failing. A `kill` naming sessions of several versions
    /// runs once per binary; an unreachable session is left out, and a call
    /// naming only unreachable sessions doesn't run at all (nil). Anything
    /// that isn't zmx, or names no session, runs as asked.
    private static func runData(_ path: String, _ args: [String],
                                timeout: TimeInterval? = nil) -> Data? {
        guard (path as NSString).lastPathComponent == "zmx",
              let runs = ZmxCommand.route(args, binaryFor: ZmxBinaries.binary(for:)) else {
            return runProcess(path, args, timeout: timeout)
        }
        guard !runs.isEmpty else { return nil }
        var output = Data()
        var failed = false
        for run in runs {
            if let data = runProcess(run.binary, run.arguments, timeout: timeout) {
                output.append(data)
            } else {
                failed = true
            }
        }
        return failed ? nil : output
    }

    /// Raw stdout, so callers that must not lose bytes (VT scrollback) don't
    /// go through a lossy String conversion.
    /// - Parameter timeout: when set, the process is terminated (then killed)
    ///   once it runs that long, and the call answers nil — a failure, never a
    ///   partial result. Only the hibernation teardown sets it: a hung zmx
    ///   there would otherwise hold the project's panes forever.
    private static func runProcess(_ path: String, _ args: [String],
                                   timeout: TimeInterval? = nil) -> Data? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = args
        // Never run zmx "inside" a session: an inherited ZMX_SESSION (Zetty
        // launched from a zmx-backed terminal) changes attach/kill semantics.
        var environment = ProcessInfo.processInfo.environment
        environment.removeValue(forKey: "ZMX_SESSION")
        process.environment = environment
        let stdout = Pipe()
        process.standardOutput = stdout
        process.standardError = FileHandle.nullDevice
        // Installed BEFORE launch, so an exit can never beat it.
        let exited = DispatchSemaphore(value: 0)
        if timeout != nil { process.terminationHandler = { _ in exited.signal() } }
        do {
            try process.run()
        } catch {
            return nil
        }
        guard let timeout else {
            let data = stdout.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { return nil }
            return data
        }
        // Read on a worker and WAIT with the deadline: a read blocks until
        // every holder of the pipe exits, and a child the process spawned can
        // outlive a SIGKILL of the process itself — measured, a TERM-ignoring
        // shell held the caller for its child's full 30 s. On timeout the
        // worker is abandoned (it ends when the pipe finally closes).
        //
        // ONE deadline covers the read AND the exit: a process can close its
        // stdout and keep running, so a bare `waitUntilExit` after the read
        // would be the unbounded wait all over again.
        let deadline = DispatchTime.now() + timeout
        let output = OutputBox()
        let read = DispatchSemaphore(value: 0)
        DispatchQueue.global(qos: .utility).async {
            output.data = stdout.fileHandleForReading.readDataToEndOfFile()
            read.signal()
        }
        guard read.wait(timeout: deadline) == .success,
              exited.wait(timeout: deadline) == .success
        else {
            process.terminate()
            let pid = process.processIdentifier
            DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 1) {
                if process.isRunning { _ = Darwin.kill(pid, SIGKILL) }
            }
            return nil
        }
        // Reap so the status below is final — never blocks now, it has exited.
        process.waitUntilExit()
        guard process.terminationReason == .exit, process.terminationStatus == 0 else { return nil }
        return output.data
    }
}

/// The timed `runData` read's result, handed from its worker to the caller.
/// The semaphore orders the write before the read.
private final class OutputBox: @unchecked Sendable {
    var data = Data()
}
