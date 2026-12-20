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

    /// `zmx list` → session name to root shell pid (empty on any failure).
    /// Blocking — call off-main, or with a `timeout` where that cannot be
    /// helped: a hung zmx otherwise holds the caller for good.
    static func sessionPIDs(zmxPath: String, timeout: TimeInterval? = nil) -> [String: Int32] {
        let onServer = servers.sessionPIDs()
        guard let output = run(zmxPath, ["list"], timeout: timeout) else { return onServer }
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
            stopCodexTerminals(in: all, zmxPath: zmxPath)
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

    /// Ends a hibernating project's sessions gracefully: types `exit` into the
    /// idle shells, waits up to the grace period for them to go, then kills
    /// whatever is still listed. `completion` runs on main once nothing of the
    /// plan is left alive — only then may the caller free the panes' surfaces,
    /// since freeing a live preserved surface can block the main thread.
    static func endSessions(_ plan: HibernationTeardown.Plan, zmxPath: String,
                            completion: @escaping @MainActor () -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            // Every call is bounded: a hung zmx must delay a hibernate, never
            // pin its panes (and any queued wake) for good. A send that times
            // out means zmx is not answering, so the rest are not tried.
            let timeout = teardownCallTimeout
            stopCodexTerminals(in: plan.all, zmxPath: zmxPath)
            for session in plan.exit {
                let started = Date()
                let sent = send(session: session, text: HibernationTeardown.exitInput,
                                zmxPath: zmxPath, timeout: timeout)
                // Only a TIMEOUT means zmx is hung. An ordinary failure (that
                // shell already gone) must not cost the others their `exit`.
                if !sent, Date().timeIntervalSince(started) >= timeout { break }
            }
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
            let deadline = Date() + HibernationTeardown.gracePeriod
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

    /// Has every Codex among `sessions` stop what it has running, before the
    /// caller ends them. Blocking — off-main only.
    ///
    /// Which sessions hold Codex is read here, at this moment, and both calls
    /// are bounded like the rest of the teardown. The hibernation plan used
    /// to name them from the probe's map, which a closed pane's plan does not
    /// carry and which runs up to three seconds behind.
    ///
    /// `together` stops them all at once rather than one after another, for
    /// the quit path, where nothing else is ending sessions and the wait is
    /// the user's. Each Codex with something running costs a few seconds.
    static func stopCodexTerminals(in sessions: [String], zmxPath: String, together: Bool = false) {
        let timeout = teardownCallTimeout
        guard !sessions.isEmpty else { return }
        let pids = sessionPIDs(zmxPath: zmxPath, timeout: timeout)
        guard !pids.isEmpty, let ps = psSnapshot(timeout: timeout) else { return }
        let codex = HibernationTeardown.codexSessions(among: sessions, pids: pids, psOutput: ps)
        if together {
            DispatchQueue.concurrentPerform(iterations: codex.count) { index in
                stopCodexTerminals(session: codex[index], zmxPath: zmxPath, timeout: timeout)
            }
            return
        }
        for session in codex {
            // One at a time. Closing a pane ends its session by two routes
            // at once (`kill` and `endSessions`), and both typing `/stop`
            // would put `/stop/stop` in the composer. The second in line
            // reads the screen afresh and finds nothing left to do.
            codexStopLock.lock()
            stopCodexTerminals(session: session, zmxPath: zmxPath, timeout: timeout)
            codexStopLock.unlock()
        }
    }

    private static let codexStopLock = NSLock()

    /// Has a Codex pane stop what it has running before its session is ended.
    ///
    /// Codex's commands run under its shared daemon, not under the pane, so
    /// killing the session does not reach them: a `sleep` Codex had started
    /// outlived its project's hibernation. The screen is read first and only
    /// what it calls for is typed (`PromptBox.codexStopStep`): Escape if a
    /// turn is running, then `/stop` if a terminal is. The Enter goes in a
    /// write of its own, because Codex reads text and Enter arriving together
    /// as a paste and keeps the Enter as a newline.
    private static func stopCodexTerminals(session: String, zmxPath: String, timeout: TimeInterval) {
        // Codex turns on the kitty keyboard protocol, under which Escape
        // arrives as `CSI 27 u` and a bare ESC byte is ignored: the first
        // version sent the bare byte, and a working Codex's command outlived
        // the hibernate. The bare byte is the second try, for a Codex that
        // has the protocol off.
        var escapes = [kittyEscape, "\u{1B}"]
        for _ in 0..<3 {   // at most: interrupt, interrupt the other way, stop
            guard let history = historyVT(session: session, zmxPath: zmxPath, timeout: timeout)
            else { return }
            switch PromptBox.codexStopStep(vtScreen: PromptBox.tail(of: history)) {
            case .nothing:
                return
            case .interrupt:
                guard !escapes.isEmpty,
                      send(session: session, text: escapes.removeFirst(), zmxPath: zmxPath, timeout: timeout)
                else { return }
                Thread.sleep(forTimeInterval: interruptSettle)
            case .stop:
                guard send(session: session, text: "/stop", zmxPath: zmxPath, timeout: timeout)
                else { return }
                Thread.sleep(forTimeInterval: enterDelay)
                send(session: session, text: "\r", zmxPath: zmxPath, timeout: timeout)
                Thread.sleep(forTimeInterval: interruptSettle)
                ZettyLog.lifecycle.log("teardown: asked codex in \(session) to stop its terminals")
                return
            }
        }
    }

    /// Types `line` (Codex's `/quit`) into a composer cleared first, the
    /// screen read before every key (`CodexBoxClearer`): Escape for a running
    /// turn or a question, Ctrl+U a line at a time for a draft. Typed after a
    /// draft, the quit line was submitted WITH it as a prompt and Codex kept
    /// running. False, with nothing typed, when the screen cannot be read or
    /// the composer will not clear. Blocking.
    static func typeCodexQuit(_ line: String, session: String, zmxPath: String) -> Bool {
        var clearer = CodexBoxClearer()
        var escapes = 0
        for _ in 0..<codexClearPresses {
            guard let history = historyVT(session: session, zmxPath: zmxPath, timeout: teardownCallTimeout)
            else { return false }
            switch clearer.next(vtScreen: PromptBox.tail(of: history)) {
            case .typeQuit:
                sendLine(line, session: session, zmxPath: zmxPath)
                return true
            case .interrupt, .dismiss:
                guard escapes < codexClearEscapes else { return false }
                // The bare byte every other try, for a Codex with the
                // keyboard protocol off (as `stopCodexTerminals`).
                let escape = escapes.isMultiple(of: 2) ? kittyEscape : "\u{1B}"
                escapes += 1
                guard send(session: session, text: escape, zmxPath: zmxPath, timeout: teardownCallTimeout)
                else { return false }
                Thread.sleep(forTimeInterval: interruptSettle)
            case .clearLine:
                guard send(session: session, text: "\u{15}", zmxPath: zmxPath, timeout: teardownCallTimeout)
                else { return false }
                Thread.sleep(forTimeInterval: enterDelay)
            }
        }
        return false
    }

    /// Ctrl+U presses (one per draft line) and screen reads a Codex quit
    /// may spend, and how many of them may be Escape.
    private static let codexClearPresses = 60
    private static let codexClearEscapes = 4

    /// Escape as the kitty keyboard protocol encodes it. Claude and Codex
    /// both turn the protocol on, and neither acts on a bare ESC byte then.
    private static let kittyEscape = "\u{1B}[27u"
    /// The gap between a line and its Enter. Arriving together they are read
    /// as a paste, and the Enter is kept as a newline.
    private static let enterDelay: TimeInterval = 0.3
    /// How long a harness is given to act on a key before it is looked at
    /// again.
    private static let interruptSettle: TimeInterval = 1.5

    /// Ctrl+C in the same encoding. It clears a prompt box that holds text,
    /// and a raw 0x03 did nothing to either harness.
    private static let kittyControlC = "\u{1B}[99;5u"
    /// Enter in the same encoding, the second try when a bare CR was kept
    /// as a newline.
    private static let kittyEnter = "\u{1B}[13u"

    /// Has the agent in `session` compact its conversation, in its own chat,
    /// and waits for the harness to say it has. Nil when cancelled. Blocking
    /// for up to `HandoffCompaction.timeout` — off-main only.
    ///
    /// The request is typed by `submit`, which never types over a draft or a
    /// question.
    static func compact(session: String, agent: AgentKind, midTurn: Bool, transcript: URL,
                        zmxPath: String, isCancelled: () -> Bool) -> HandoffCompaction.Result? {
        guard let line = HandoffCompaction.line(for: agent) else { return .failed("its harness cannot compact") }
        let timeout = teardownCallTimeout
        func screen() -> String? {
            historyVT(session: session, zmxPath: zmxPath, timeout: timeout).map { PromptBox.tail(of: $0) }
        }
        let sizeBefore = fileSize(transcript)
        switch submit(line, session: session, agent: agent, midTurn: midTurn, zmxPath: zmxPath,
                      isCancelled: isCancelled) {
        case .cancelled: return nil
        case .failed(let reason): return .failed(reason)
        case .submitted: break
        }
        ZettyLog.lifecycle.log("handoff: asked \(session) to compact")

        // The transcript is the answer; the screen only tells a compaction
        // still running from a harness that has stopped without doing one.
        let deadline = Date().addingTimeInterval(HandoffCompaction.timeout)
        var seconds = 0
        var restingReads = 0
        while Date() < deadline {
            Thread.sleep(forTimeInterval: 1)
            if isCancelled() { return nil }
            if HandoffCompaction.hasCompacted(agent: agent, appended: read(transcript, from: sizeBefore)) {
                return .compacted
            }
            seconds += 1
            guard seconds.isMultiple(of: compactionScreenInterval), let now = screen() else { continue }
            // Shown as compacted is the transcript catching up, not a rest.
            let resting = !PromptBox.isCompacting(vtScreen: now)
                && !PromptBox.showsCompacted(vtScreen: now)
                && PromptBox.readiness(vtScreen: now, agent: agent) == .ready
            restingReads = resting ? restingReads + 1 : 0
            // It answered that there is nothing to compact: already a handoff.
            if resting, PromptBox.saysNothingToCompact(vtScreen: now) { return .compacted }
            if restingReads >= compactionRestingReads { return .failed("it did not compact") }
        }
        return .failed("compacting took over \(Int(HandoffCompaction.timeout / 60)) minutes")
    }

    /// Types `line` and then, in a write of its own, Enter: arriving together
    /// they are read as a paste, and the Enter kept as a newline. Blocking.
    static func sendLine(_ line: String, session: String, zmxPath: String) {
        send(session: session, text: line, zmxPath: zmxPath, timeout: teardownCallTimeout)
        Thread.sleep(forTimeInterval: enterDelay)
        send(session: session, text: "\r", zmxPath: zmxPath, timeout: teardownCallTimeout)
    }

    /// Enter in the kitty keyboard encoding: a key press, never pasted text.
    /// For a line `sendLine` left sitting in an agent's box. Blocking.
    static func pressEnterKey(session: String, zmxPath: String) {
        send(session: session, text: kittyEnter, zmxPath: zmxPath, timeout: teardownCallTimeout)
    }

    /// How typing a request into an agent's prompt box went.
    enum Submission: Equatable {
        case submitted
        case failed(String)
        case cancelled
    }

    /// Types `line` into the agent's prompt box in `session` and submits it.
    /// Blocking — off-main only.
    ///
    /// A box that holds a draft or a question is left exactly as it is, and
    /// is a failure: the line would join the draft or answer the question,
    /// and neither is ours to throw away. Only then is a turn in progress
    /// stopped (`midTurn` is Claude's hooks saying so; a working Codex shows
    /// on its screen). Claude puts an interrupted prompt back in its box, so
    /// a box that was empty before the interrupt and is not after it holds
    /// only that, and is cleared.
    ///
    /// The Enter goes in a write of its own: both harnesses read text and
    /// Enter arriving together as a paste and keep the Enter as a newline.
    static func submit(_ line: String, session: String, agent: AgentKind, midTurn: Bool,
                       zmxPath: String, isCancelled: () -> Bool) -> Submission {
        let timeout = teardownCallTimeout
        func screen() -> String? {
            historyVT(session: session, zmxPath: zmxPath, timeout: timeout).map { PromptBox.tail(of: $0) }
        }
        func press(_ key: String) -> PromptBox.Readiness? {
            guard send(session: session, text: key, zmxPath: zmxPath, timeout: timeout) else { return nil }
            Thread.sleep(forTimeInterval: interruptSettle)
            return screen().map { PromptBox.readiness(vtScreen: $0, agent: agent) }
        }
        let unreadable = Submission.failed("its screen could not be read")

        guard let first = screen() else { return unreadable }
        guard PromptBox.boxIsEmpty(vtScreen: first, agent: agent) else {
            return .failed("its prompt box holds a draft or a question")
        }
        var state = PromptBox.readiness(vtScreen: first, agent: agent)
        if midTurn || state == .working {
            // The bare byte is the second try, for a harness with the
            // keyboard protocol off.
            for escape in [kittyEscape, "\u{1B}"] {
                guard let after = press(escape) else { return unreadable }
                state = after
                if state != .working { break }
            }
            if state == .blocked {
                guard let cleared = press(kittyControlC) else { return unreadable }
                state = cleared
            }
            guard state == .ready else { return .failed("its turn could not be stopped") }
        }
        guard state == .ready else { return .failed("its prompt box holds a draft or a question") }
        if isCancelled() { return .cancelled }

        guard send(session: session, text: line, zmxPath: zmxPath, timeout: timeout) else {
            return .failed("the request could not be typed")
        }
        Thread.sleep(forTimeInterval: enterDelay)
        guard press("\r") != nil else { return .failed("the request could not be submitted") }
        // An unreadable screen is taken as submitted: no key is pressed blind.
        func boxIsEmpty() -> Bool {
            screen().map { PromptBox.boxIsEmpty(vtScreen: $0, agent: agent) } ?? true
        }
        if !boxIsEmpty() {
            // The Enter was kept as a newline and the line sits in the box
            // unsent: a hibernate from the pane gutter on claude 2.1.302
            // waited out its 5 minutes on it, the app busy with the click.
            // Enter in the kitty encoding is a key press, never pasted text.
            ZettyLog.lifecycle.log("submit: \(session) kept the Enter as a newline; pressing it again")
            guard press(kittyEnter) != nil else { return unreadable }
            if !boxIsEmpty() {
                // Ours, typed into a box that was empty: take it back out.
                _ = press(kittyControlC)
                return .failed("the request sat in its prompt box unsent")
            }
        }
        return .submitted
    }

    /// How often the screen is read while a compaction is awaited, in
    /// seconds, and how many readings in a row of a harness at rest, with no
    /// compaction in its transcript, are taken to mean there will be none.
    private static let compactionScreenInterval = 5
    private static let compactionRestingReads = 3

    private static func fileSize(_ url: URL) -> UInt64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.uint64Value ?? 0
    }

    /// What a file gained past `offset`, as text.
    private static func read(_ url: URL, from offset: UInt64) -> String {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return "" }
        defer { try? handle.close() }
        guard (try? handle.seek(toOffset: offset)) != nil,
              let data = try? handle.readToEnd() else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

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
        stopCodexTerminals(in: sessions, zmxPath: zmxPath, together: true)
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
