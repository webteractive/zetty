import AppKit
import ZettyCore

/// What the zmx move keeps between passes (`TerminalViewController.zmxMigration`).
/// Main thread only.
final class ZmxMigrationState {
    /// When a key last reached each pane: the focused pane is not moved
    /// while it is being typed in.
    var lastKeyInput: [UUID: Date] = [:]
    /// The pane being moved now. One at a time, so a failure can't cascade
    /// and the screen never churns.
    var inFlight: UUID?
    /// Where `inFlight` is going.
    var inFlightTarget: ZmxMigrationPolicy.Target = .bundledZmx
    /// A pass is reading the panes (off main).
    var passRunning = false
    var passScheduled = false
    /// Sessions the automatic pass leaves alone until then: their move failed
    /// or their agent had no conversation to resume.
    var backoffUntil: [String: Date] = [:]
    /// Moves `zetty zmx migrate` and `zetty migrate` asked for, run before
    /// the automatic pass.
    var queued: [(surface: UUID, mode: ZmxMigrationPolicy.Mode, target: ZmxMigrationPolicy.Target)] = []
    /// The slow pass, while any pane still runs an older zmx.
    var timer: Timer?
    /// Launch has settled (the first pass's delay is over): until then
    /// nothing but that first pass starts a move.
    var settled = false
    /// The screen each replacement pane replays, taken by its spawn
    /// (`takeZmxMigrationSnapshot`).
    var snapshots: [UUID: String] = [:]
}

/// The answer to `zetty zmx migrate`, handed from main to the socket queue.
/// The semaphore the socket queue waits on orders the write before the read.
final class ZmxMigrationAnswer: @unchecked Sendable {
    var result: Result<ZmxMigrationReport, ControlError>?
}

/// The answer to `zetty migrate`, handed over the same way.
final class ServerMigrationAnswer: @unchecked Sendable {
    var result: Result<ServerMigrationReport, ControlError>?
}

/// Moving panes whose session runs an older zmx onto the bundled one (spec
/// `docs/superpowers/specs/2026-12-09-zmx-auto-migration-design.md`; the
/// rules are in `.hydra/rules/session-preservation.md`, "The bundled zmx").
///
/// A move is `respawnPane`'s shape: a new `Surface` in the same slot, whose
/// new id is a new session name, so it starts on the bundled zmx by
/// construction. The old screen is captured first with the old session's own
/// binary and replayed into the new pane; an agent is resumed on its
/// conversation; then the old session is ended through the routed kill.
///
/// `zetty migrate` uses the same move with target `.server`: the replacement
/// is a server pane (`ServerPanes.backend` picks the server for a new pane
/// of a project with Server Panes on), replaying the old screen through
/// `ServerPanes.replaying`.
extension TerminalViewController {

    /// One pane on an older zmx, with what main knows about it. The probe,
    /// the conversation and the verdict come from `decideZmxMigration`.
    struct ZmxMigrationCandidate {
        let surfaceID: UUID
        let session: String
        let version: String
        var facts: ZmxMigrationPolicy.Pane
    }

    struct ZmxMigrationDecision {
        let candidate: ZmxMigrationCandidate
        let verdict: ZmxMigrationPolicy.Verdict
        /// The agent's resume line, when it has a conversation.
        let resumeLine: String?
        let conversation: (kind: AgentKind, session: AgentSession)?
    }

    /// The first automatic pass waits for launch recovery and the first
    /// rebuilds to settle.
    private static let zmxMigrationLaunchSettle: TimeInterval = 20
    /// Coalesces the idle events that ask for a pass.
    private static let zmxMigrationPassDelay: TimeInterval = 2
    /// Between two moves, so they never come as a burst.
    private static let zmxMigrationSpacing: TimeInterval = 3
    /// What covers a moved agent pane until its agent is back.
    static let zmxMovingMessage = "Moving to the bundled zmx…"
    static let serverMovingMessage = "Moving to Zetty's server…"

    // MARK: - Scheduling

    /// Called once at launch: when `ZmxBinaries.prepare()` found sessions on
    /// an older zmx, the slow pass starts and a first pass is scheduled once
    /// launch has settled. Nothing runs otherwise: no session can start on
    /// an older zmx after launch.
    func startZmxMigration() {
        // Settles whatever is found: `zetty migrate` queues moves on a Mac
        // with no older zmx too, and they wait for this like the rest.
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.zmxMigrationLaunchSettle) { [weak self] in
            self?.zmxMigration.settled = true
            self?.runZmxMigrationPass()
        }
        let stale = ZmxBinaries.staleSessions
        guard !stale.isEmpty, zmxMigration.timer == nil else { return }
        ZettyLog.lifecycle.log("zmx: \(stale.count) session(s) on an older zmx; moving them once at rest")
        zmxMigration.timer = Timer.scheduledTimer(withTimeInterval: ZmxMigrationPolicy.fallbackInterval,
                                                  repeats: true) { [weak self] _ in
            // A scheduled Timer fires on the main run loop.
            MainActor.assumeIsolated { self?.zmxMigrationTick() }
        }
    }

    /// The slow pass: drops sessions whose daemon ended (retiring their
    /// version's copy when it was the last), stops once none is left, and
    /// otherwise runs a pass in case an idle event was missed.
    private func zmxMigrationTick() {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            ZmxBinaries.sweepEndedSessions()
            DispatchQueue.main.async {
                guard let self else { return }
                if ZmxBinaries.staleSessions.isEmpty, self.zmxMigration.inFlight == nil,
                   self.zmxMigration.queued.isEmpty {
                    self.zmxMigration.timer?.invalidate()
                    self.zmxMigration.timer = nil
                    self.zmxMigration.backoffUntil = [:]
                    ZettyLog.lifecycle.log("zmx: every session runs the bundled zmx")
                    return
                }
                self.runZmxMigrationPass()
            }
        }
    }

    /// A pane may have come to rest (the foreground probe changed, an agent
    /// reported). Coalesced; free while no pane runs an older zmx.
    func setNeedsZmxMigrationPass() {
        guard zmxMigration.timer != nil, !zmxMigration.passScheduled else { return }
        zmxMigration.passScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.zmxMigrationPassDelay) { [weak self] in
            guard let self else { return }
            self.zmxMigration.passScheduled = false
            self.runZmxMigrationPass()
        }
    }

    /// Starts the next move: one `zetty zmx migrate` asked for, else the
    /// first pane the automatic rule lets go. Nothing while one is in flight.
    private func runZmxMigrationPass() {
        // `zetty zmx migrate` before launch settles is answered, and its
        // moves wait for the first pass like everything else.
        guard zmxMigration.settled, zmxMigration.inFlight == nil, !zmxMigration.passRunning else { return }
        if !zmxMigration.queued.isEmpty {
            let job = zmxMigration.queued.removeFirst()
            startZmxMove(job.surface, mode: job.mode, target: job.target)
            return
        }
        guard zmxAutoMigrate?() ?? true else { return }
        let live = Set(workspace.sessionOwnerSurfaceIDs)
        zmxMigration.lastKeyInput = zmxMigration.lastKeyInput.filter { live.contains($0.key) }
        guard case .success(let candidates) = zmxMigrationCandidates(matching: nil), !candidates.isEmpty else { return }
        zmxMigration.passRunning = true
        decideZmxMigration(candidates, mode: .automatic, target: .bundledZmx) { [weak self] decisions in
            guard let self else { return }
            self.zmxMigration.passRunning = false
            for decision in decisions {
                guard case .wait(let reason) = decision.verdict else { continue }
                // Not worth a store scan and a probe every pass.
                if reason == .noConversation || reason == .unprobed { self.backOffZmxMove(decision.candidate.session) }
            }
            guard zmxMigration.inFlight == nil,
                  let next = decisions.first(where: { if case .move = $0.verdict { return true }; return false })
            else { return }
            self.zmxMigration.inFlight = next.candidate.surfaceID
            self.zmxMigration.inFlightTarget = .bundledZmx
            self.captureAndMove(next, mode: .automatic, target: .bundledZmx)
        }
    }

    // MARK: - zetty zmx migrate

    /// `zetty zmx migrate`: decides every named pane now and queues the ones
    /// that may move; the answer comes before they do. Calls back on main.
    func requestZmxMigration(pane: String?, force: Bool,
                             completion: @escaping (Result<ZmxMigrationReport, ControlError>) -> Void) {
        let candidates: [ZmxMigrationCandidate]
        switch zmxMigrationCandidates(matching: pane) {
        case .failure(let error): return completion(.failure(error))
        case .success(let found): candidates = found
        }
        let mode: ZmxMigrationPolicy.Mode = force ? .forced : .manual
        decideZmxMigration(candidates, mode: mode, target: .bundledZmx) { [weak self] decisions in
            guard let self else { return }
            var moving: [ZmxMigrationReport.Pane] = []
            var left: [ZmxMigrationReport.Pane] = []
            for decision in decisions {
                let id = SessionPersistence.shortID(for: decision.candidate.surfaceID)
                switch decision.verdict {
                case .current:
                    continue
                case .move:
                    moving.append(.init(pane: id, version: decision.candidate.version))
                    if self.zmxMigration.inFlight != decision.candidate.surfaceID,
                       !self.zmxMigration.queued.contains(where: { $0.surface == decision.candidate.surfaceID }) {
                        self.zmxMigration.queued.append((decision.candidate.surfaceID, mode, .bundledZmx))
                    }
                case .wait(let reason):
                    var why = reason.description
                    if case .busy = reason, !force { why += "; --force moves it anyway" }
                    left.append(.init(pane: id, version: decision.candidate.version, reason: why))
                }
            }
            completion(.success(ZmxMigrationReport(bundledVersion: ZmxBinaries.version,
                                                   moving: moving, left: left)))
            if !moving.isEmpty {
                DispatchQueue.main.async { [weak self] in self?.runZmxMigrationPass() }
            }
        }
    }

    // MARK: - Deciding

    /// The panes on an older zmx, with what main knows about each: every one,
    /// or the one whose short id starts with `prefix` (an error when none or
    /// several do; empty when that pane already runs the bundled zmx).
    func zmxMigrationCandidates(matching prefix: String?) -> Result<[ZmxMigrationCandidate], ControlError> {
        let bundled = ZmxBinaries.version
        let now = Date()
        var named: [UUID] = []
        var found: [ZmxMigrationCandidate] = []
        for project in workspace.projects {
            for tree in project.tabList.trees {
                for surface in tree.layout.surfaces {
                    let id = surface.id
                    if let prefix {
                        guard SessionPersistence.shortID(for: id).hasPrefix(prefix.lowercased()) else { continue }
                        named.append(id)
                    }
                    let session = SessionPersistence.sessionName(for: id)
                    guard let version = ZmxBinaries.version(for: session),
                          !ZmxBinaries.isOnBundledVersion(session) else { continue }
                    found.append(migrationCandidate(for: id, in: project, version: version, bundled: bundled, now: now))
                }
            }
        }
        if let prefix {
            guard !named.isEmpty else { return .failure(.noSuchPane("no pane matches id \"\(prefix)\"")) }
            guard named.count == 1 else {
                return .failure(.ambiguous("id \"\(prefix)\" matches \(named.count) panes"))
            }
        }
        return .success(found)
    }

    /// What main knows about one pane, for the move policy.
    private func migrationCandidate(for id: UUID, in project: ProjectRuntime, version: String,
                                    bundled: String?, now: Date) -> ZmxMigrationCandidate {
        let session = SessionPersistence.sessionName(for: id)
        let facts = ZmxMigrationPolicy.Pane(
            sessionVersion: version, bundledVersion: bundled, foreground: nil,
            agentStatus: agentDetector.state(for: id).status,
            isFocused: keyboardSurfaceID == id,
            sinceKeyInput: zmxMigration.lastKeyInput[id].map { now.timeIntervalSince($0) },
            remoteViewer: isSessionViewedRemotely?(session) ?? false,
            projectHibernated: project.isHibernated,
            scratch: project.isScratch,
            unreachable: ZmxBinaries.isUnreachable(session),
            jobInFlight: zmxJobInFlight(id, in: project),
            backingOff: zmxMigration.backoffUntil[session].map { $0 > now } ?? false)
        return ZmxMigrationCandidate(surfaceID: id, session: session, version: version, facts: facts)
    }

    /// The panes among `ids` that may still move onto the server: in the
    /// workspace, not on it already, in an awake project that isn't scratch.
    func serverMigrationCandidates(_ ids: Set<UUID>) -> [ZmxMigrationCandidate] {
        let bundled = ZmxBinaries.version
        let now = Date()
        var found: [ZmxMigrationCandidate] = []
        for project in workspace.projects where !project.isHibernated && !project.isScratch {
            for tree in project.tabList.trees {
                for surface in tree.layout.surfaces where ids.contains(surface.id) && !surface.onServer {
                    let session = SessionPersistence.sessionName(for: surface.id)
                    let version = ZmxBinaries.version(for: session) ?? bundled ?? ""
                    found.append(migrationCandidate(for: surface.id, in: project, version: version,
                                                    bundled: bundled, now: now))
                }
            }
        }
        return found
    }

    /// The candidate for one pane as it stands now, for `target`.
    private func freshMigrationCandidate(_ id: UUID, target: ZmxMigrationPolicy.Target) -> ZmxMigrationCandidate? {
        switch target {
        case .bundledZmx:
            guard case .success(let candidates) = zmxMigrationCandidates(matching: nil) else { return nil }
            return candidates.first { $0.surfaceID == id }
        case .server:
            return serverMigrationCandidates([id]).first
        }
    }

    /// `zetty migrate`'s moves: decides each pane in `panes` for the server
    /// now and, unless `dryRun`, queues those that may move. A pane already
    /// moving is reported as moving; one gone, or on the server already, is
    /// in neither list. Calls back on main, before the panes move.
    func requestServerMoves(_ panes: [UUID], force: Bool, dryRun: Bool,
                            completion: @escaping (_ moving: [ServerMigrationReport.Pane],
                                                   _ left: [ServerMigrationReport.Pane]) -> Void) {
        let mode: ZmxMigrationPolicy.Mode = force ? .forced : .manual
        decideZmxMigration(serverMigrationCandidates(Set(panes)), mode: mode, target: .server) { [weak self] decisions in
            guard let self else { return }
            var moving: [ServerMigrationReport.Pane] = []
            var left: [ServerMigrationReport.Pane] = []
            for decision in decisions {
                let id = decision.candidate.surfaceID
                // Moved while this was decided (a run still going): neither
                // moving nor left, it is done.
                guard self.workspace.surface(with: id).map({ !$0.onServer }) ?? false else { continue }
                let entry = { (reason: String?) in
                    ServerMigrationReport.Pane(pane: SessionPersistence.shortID(for: id),
                                               project: self.workspace.project(containing: id)?.name ?? "",
                                               reason: reason)
                }
                let queued = self.zmxMigration.queued.first { $0.surface == id }?.target
                if let already = self.zmxMigration.inFlight == id ? self.zmxMigration.inFlightTarget : queued {
                    if already == .server {
                        moving.append(entry(nil))
                    } else {
                        left.append(entry("it is moving onto the bundled zmx now; run zetty migrate again after"))
                    }
                    continue
                }
                switch decision.verdict {
                case .current:
                    continue
                case .move, .wait(.typing):
                    // One being typed in moves once it has been quiet a while.
                    moving.append(entry(nil))
                    if !dryRun { self.zmxMigration.queued.append((id, mode, .server)) }
                case .wait(let reason):
                    var why = reason.description
                    if case .busy = reason, !force { why += "; --force moves it anyway" }
                    left.append(entry(why))
                }
            }
            completion(moving, left)
            if !dryRun, !moving.isEmpty {
                DispatchQueue.main.async { [weak self] in self?.runZmxMigrationPass() }
            }
        }
    }

    /// Something else is working on the pane: a restart, a handoff, a wake
    /// from one, a start still to be typed, or its project's hibernation.
    private func zmxJobInFlight(_ id: UUID, in project: ProjectRuntime) -> Bool {
        agentRestartJobs[id] != nil || agentHandoffs[id] != nil || pendingBriefs[id] != nil
            || handoffBootSurfaces[id] != nil || handoffWakeSurfaces.contains(id)
            || hasPendingStartupCommand(for: id) || hibernationsInProgress[project.id] != nil
    }

    /// Reads each candidate's foreground (off main), finds an agent's
    /// conversation (its store off main, when hooks and the mod named none),
    /// and decides each with `ZmxMigrationPolicy`. Calls back on main.
    func decideZmxMigration(_ candidates: [ZmxMigrationCandidate], mode: ZmxMigrationPolicy.Mode,
                            target: ZmxMigrationPolicy.Target,
                            completion: @escaping ([ZmxMigrationDecision]) -> Void) {
        guard !candidates.isEmpty else { return completion([]) }
        guard let zmx = ZmxRunner.locate() else {
            return completion(candidates.map {
                ZmxMigrationDecision(candidate: $0, verdict: ZmxMigrationPolicy.decide($0.facts, mode: mode, target: target),
                                     resumeLine: nil, conversation: nil)
            })
        }
        let ids = candidates.map(\.surfaceID)
        DispatchQueue.global(qos: .utility).async { [weak self] in
            // Its own reading: the probe's map stops while no Zetty window is
            // on screen, which is when panes come to rest.
            let probed = Self.probePanes(ids, zmxPath: zmx)
            // An agent's prompt box, read from its screen: a draft or a
            // question's menu keeps it where it is.
            var boxEmpty: [UUID: Bool] = [:]
            for id in ids {
                guard let command = probed?.foreground[id], let agent = AgentKind(rawValue: command),
                      let candidate = candidates.first(where: { $0.surfaceID == id }),
                      let history = ZmxRunner.historyVT(session: candidate.session, zmxPath: zmx,
                                                        timeout: ZmxRunner.teardownCallTimeout)
                else { continue }
                boxEmpty[id] = PromptBox.boxIsEmpty(vtScreen: PromptBox.tail(of: history), agent: agent)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                // A pane whose foreground could not be read is not an idle
                // shell: left out, it waits as unprobed.
                let foreground = (probed?.foreground ?? [:]).filter { !(probed?.unreadable.contains($0.key) ?? false) }
                var targets: [AgentSessionLookup.Target] = []
                for id in ids {
                    guard let command = foreground[id], AgentRegistry.match(command: command) != nil,
                          self.knownResumableSession(for: id, using: foreground) == nil,
                          let target = self.resumeLookupTarget(for: id, using: foreground) else { continue }
                    targets.append(target)
                }
                let finish: ([UUID: AgentSession]) -> Void = { found in
                    for target in targets {
                        if let session = found[target.surface] {
                            self.rememberLookedUpSession(session, kind: target.agent, for: target.surface)
                        }
                    }
                    completion(candidates.map { candidate in
                        let id = candidate.surfaceID
                        var facts = candidate.facts
                        facts.foreground = foreground[id]
                        facts.hasBackgroundWork = probed?.backgroundWork.contains(id) ?? false
                        facts.shellHasJobs = probed?.shellJobs.contains(id) ?? false
                        facts.promptBoxEmpty = boxEmpty[id]
                        let conversation = facts.foreground.flatMap { AgentRegistry.match(command: $0) } != nil
                            ? self.knownResumableSession(for: id, using: foreground) : nil
                        let line = conversation != nil ? self.agentResumeCommand(for: id, using: foreground) : nil
                        facts.resumable = line != nil
                        return ZmxMigrationDecision(candidate: candidate,
                                                    verdict: ZmxMigrationPolicy.decide(facts, mode: mode, target: target),
                                                    resumeLine: line, conversation: conversation)
                    })
                }
                guard !targets.isEmpty else { return finish([:]) }
                DispatchQueue.global(qos: .utility).async {
                    let found = AgentSessionLookup.fallbackSessions(for: targets, claimed: [])
                    DispatchQueue.main.async { finish(found) }
                }
            }
        }
    }

    // MARK: - Moving

    /// Decides the one pane again and moves it if it still may.
    private func startZmxMove(_ surfaceID: UUID, mode: ZmxMigrationPolicy.Mode, target: ZmxMigrationPolicy.Target) {
        guard let candidate = freshMigrationCandidate(surfaceID, target: target) else {
            return continueZmxMigration()
        }
        zmxMigration.inFlight = surfaceID
        zmxMigration.inFlightTarget = target
        decideZmxMigration([candidate], mode: mode, target: target) { [weak self] decisions in
            guard let self else { return }
            guard let decision = decisions.first, case .move = decision.verdict else {
                if let decision = decisions.first, case .wait(let reason) = decision.verdict {
                    if target == .server, reason == .typing { self.requeueTypedServerMove(surfaceID, mode: mode) }
                    ZettyLog.lifecycle.log("\(Self.logPrefix(target)): left \(candidate.session) (\(candidate.version)): \(reason.description)")
                }
                return self.finishZmxMove()
            }
            self.captureAndMove(decision, mode: mode, target: target)
        }
    }

    /// Captures the old screen with the old session's own binary (off main),
    /// decides once more on a fresh reading, and moves. `inFlight` is set.
    private func captureAndMove(_ decision: ZmxMigrationDecision, mode: ZmxMigrationPolicy.Mode,
                                target: ZmxMigrationPolicy.Target) {
        let candidate = decision.candidate
        let newID = UUID()
        let path = RestartRecoveryRunner.snapshotPath(for: newID)
        let zmx = ZmxRunner.locate()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let captured = zmx.map { Self.captureZmxScreen(session: candidate.session, zmxPath: $0, to: path) } ?? false
            DispatchQueue.main.async {
                guard let self else { return }
                func leave(_ why: String) {
                    if captured { try? FileManager.default.removeItem(atPath: path) }
                    ZettyLog.lifecycle.log("\(Self.logPrefix(target)): left \(candidate.session) (\(candidate.version)): \(why)")
                    if mode == .automatic { self.backOffZmxMove(candidate.session) }
                    self.finishZmxMove()
                }
                // Right before acting: closed, hibernating, or busy since?
                guard let fresh = self.freshMigrationCandidate(candidate.surfaceID, target: target) else {
                    return leave("it closed, or its session ended")
                }
                self.decideZmxMigration([fresh], mode: mode, target: target) { [weak self] decisions in
                    guard let self else { return }
                    guard let now = decisions.first, now.verdict == decision.verdict else {
                        if case .wait(let reason) = decisions.first?.verdict {
                            if target == .server, reason == .typing {
                                self.requeueTypedServerMove(candidate.surfaceID, mode: mode)
                            }
                            return leave(reason.description)
                        }
                        return leave("it changed while its screen was read")
                    }
                    if self.completeZmxMove(now, newID: newID, snapshot: captured ? path : nil, target: target) {
                        self.finishZmxMove()
                    } else {
                        leave("it could not be replaced")
                    }
                }
            }
        }
    }

    /// The old session's screen, sanitized like a restart snapshot, written
    /// to `path`. `zmx history --vt` with the session's own binary (routed
    /// by `ZmxRunner`; another version's would hang), else plain history.
    /// False when there was nothing to write: the move goes on without it.
    nonisolated private static func captureZmxScreen(session: String, zmxPath: String, to path: String) -> Bool {
        let timeout = ZmxRunner.teardownCallTimeout
        var data = ZmxRunner.historyVT(session: session, zmxPath: zmxPath, timeout: timeout) ?? Data()
        if data.isEmpty, let plain = ZmxRunner.history(session: session, zmxPath: zmxPath, timeout: timeout) {
            data = Data(plain.utf8)
        }
        guard !data.isEmpty else { return false }
        // Owner-only and durable, like a restart snapshot: a screen can hold
        // anything, and `~/.zetty` is readable by other accounts. A plain
        // atomic write left it 0644 (pre-release review, 2026-12-09).
        return RestartRecoveryRunner.writeSnapshot(SnapshotSanitizer.sanitized(snapshot: data), to: path)
    }

    /// Puts the replacement in the pane's slot, queues what it starts with,
    /// and ends the old session through the routed kill. False, with nothing
    /// changed, when the pane is gone, its project is going away, or another
    /// job has started on it since it was decided.
    private func completeZmxMove(_ decision: ZmxMigrationDecision, newID: UUID, snapshot: String?,
                                 target: ZmxMigrationPolicy.Target) -> Bool {
        let oldID = decision.candidate.surfaceID
        guard case .move(let resume) = decision.verdict,
              let old = workspace.surface(with: oldID),
              let project = workspace.project(containing: oldID),
              !project.isHibernated, hibernationsInProgress[project.id] == nil,
              // A server move needs the project's new panes on the server,
              // and the server on, else the replacement would start in zmx.
              target == .bundledZmx || (project.newPanesOnServer && serverPanes?.serverEnabled == true),
              // A restart or handoff the person started while the screen
              // was read and the pane decided again owns the session now.
              !zmxJobInFlight(oldID, in: project)
        else { return false }
        // Where keys went: kept there, never moved to the new pane unless the
        // old one had them.
        let responder = (view.window?.firstResponder as? NSView).flatMap { localSurface(containing: $0)?.id }
        let directory = currentDirectory(for: old)
        // The last title comes along so the tab doesn't flash an empty name;
        // the new process can still announce itself.
        let replacement = Surface(id: newID, workingDir: directory, lastTitle: old.lastTitle,
                                  fileTreeVisible: old.fileTreeVisible, fileTreeWidth: old.fileTreeWidth,
                                  accountID: old.accountID, currentDirectory: directory)
        guard swapPaneSurface(oldID, with: replacement) else { return false }
        // A zmx move's replacement keeps zmx (`ServerPanes.ExistingPanes`); a
        // server move's is a new pane, so the server takes it.
        if target == .bundledZmx { onPaneReplaced?(oldID, newID) }
        if let snapshot { zmxMigration.snapshots[newID] = snapshot }
        if let stamp = zmxMigration.lastKeyInput.removeValue(forKey: oldID) { zmxMigration.lastKeyInput[newID] = stamp }
        if resume, let line = decision.resumeLine {
            // Covered while the agent comes back, as a handoff wake is.
            handoffBootSurfaces[newID] = target == .server ? Self.serverMovingMessage : Self.zmxMovingMessage
            queueStartupCommands([newID: line], asAgentResume: true)
            // The line carries the login it ran as; the chip keeps saying so
            // until the agent is seen.
            if let running = old.runningAccountID {
                holdRunningAccountForResume(surfaceID: newID, accountID: running)
            }
            if let conversation = decision.conversation {
                rememberLookedUpSession(conversation.session, kind: conversation.kind, for: newID)
            }
        }
        // The routed kill: the old session's own binary ends it.
        onSurfacesClosed?([oldID])
        refreshTabBar()
        refreshSidebar()
        if projectsOnScreen.contains(project.id) { rebuildSurfaceNodeView() }
        if !isSurfaceLive(newID) { spawnPaneOffscreen(newID) }
        if responder == oldID, let terminal = terminalView(forSurface: newID) {
            view.window?.makeFirstResponder(terminal)
        } else if let responder, let terminal = terminalView(forSurface: responder),
                  view.window?.firstResponder !== terminal {
            view.window?.makeFirstResponder(terminal)
        }
        onWorkspaceDidChange?()
        switch target {
        case .bundledZmx:
            ZettyLog.lifecycle.log("zmx: moved \(decision.candidate.session) (\(decision.candidate.version)) to "
                + "\(SessionPersistence.sessionName(for: newID)) (\(ZmxBinaries.version ?? "bundled"))")
        case .server:
            ZettyLog.lifecycle.log("migrate: moved \(decision.candidate.session) to \(ServerPanes.sessionName(for: newID))")
        }
        return true
    }

    /// A server move held back by typing goes back in the queue once the
    /// pane could be quiet, rather than being dropped.
    private func requeueTypedServerMove(_ id: UUID, mode: ZmxMigrationPolicy.Mode) {
        DispatchQueue.main.asyncAfter(deadline: .now() + ZmxMigrationPolicy.typingQuietPeriod) { [weak self] in
            guard let self, self.workspace.surface(with: id).map({ !$0.onServer }) ?? false,
                  !self.zmxMigration.queued.contains(where: { $0.surface == id }) else { return }
            self.zmxMigration.queued.append((id, mode, .server))
            self.runZmxMigrationPass()
        }
    }

    private static func logPrefix(_ target: ZmxMigrationPolicy.Target) -> String {
        target == .server ? "migrate" : "zmx"
    }

    private func backOffZmxMove(_ session: String) {
        zmxMigration.backoffUntil[session] = Date().addingTimeInterval(ZmxMigrationPolicy.backoff)
    }

    /// The move in flight is over, moved or not: the next one waits a moment.
    private func finishZmxMove() {
        zmxMigration.inFlight = nil
        continueZmxMigration()
    }

    private func continueZmxMigration() {
        guard !zmxMigration.queued.isEmpty || zmxMigration.timer != nil else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.zmxMigrationSpacing) { [weak self] in
            self?.runZmxMigrationPass()
        }
    }

    /// The screen file a replacement pane replays, once: its spawn takes it.
    func takeZmxMigrationSnapshot(for surfaceID: UUID) -> String? {
        zmxMigration.snapshots.removeValue(forKey: surfaceID)
    }

    /// The zmx version a pane's session runs, when it isn't the bundled one.
    func staleZmxVersion(for surfaceID: UUID) -> String? {
        let session = SessionPersistence.sessionName(for: surfaceID)
        return ZmxBinaries.isOnBundledVersion(session) ? nil : ZmxBinaries.version(for: session)
    }
}
