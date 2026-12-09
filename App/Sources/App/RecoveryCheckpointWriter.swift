import Foundation
import ZettyCore

/// Keeps `~/.zetty/recovery-checkpoint.json` current while Zetty runs, so a
/// power cut, panic or forced logout — none of which asks Zetty to quit — can
/// still be recovered at the next launch (`RecoveryCheckpoint.decide`).
///
/// - Agent records: every `RecoveryCheckpoint.recordsInterval`, and (debounced)
///   when a pane reports a new session or the layout changes.
/// - Scrollback: first with the first pass (one records interval in), then
///   every `snapshotInterval`, captured serially at utility QoS, written only
///   when it changed (`SnapshotDeduper`).
///
/// While the writer runs, every file mutation is on one serial queue, in order,
/// so `discard()` always wins over a pass that was already under way, and the
/// quit path's synchronous write comes after it. Main waits on that queue only
/// briefly: `stop()` advances `generation`, and a pass checks its token before
/// each capture (each bounded by `RecoveryCheckpoint.captureTimeout`) and
/// before writing, so it gives up within one capture. Main-thread owned, like
/// `AppDelegate`.
final class RecoveryCheckpointWriter {

    private weak var tvc: TerminalViewController?
    /// Panes the checkpoint covers: awake, non-scratch projects.
    private let candidates: () -> [UUID]
    /// Of those, the panes whose project preserves sessions (scrollback).
    private let snapshotCandidates: () -> [UUID]

    private let queue = DispatchQueue(label: "co.webteractive.zetty.recovery-checkpoint", qos: .utility)
    private var recordsTimer: Timer?
    private var snapshotTimer: Timer?
    private var startWork: DispatchWorkItem?
    private var debounce: DispatchWorkItem?

    /// True between `start()` taking effect and `stop()`/`discard()`.
    private(set) var isRunning = false
    /// True while `start()` waits out its initial delay.
    var isStarting: Bool { startWork != nil }
    private var passInFlight = false
    private var rerunRecords = false
    private var rerunCapture = false

    /// The checkpoint captures currently on disk, per pane.
    private var snapshotPaths: [UUID: String] = [:]
    /// Sessions found in a harness's own store, per pane, with the agent kind
    /// the probe saw then. Looked up again only when that kind changes.
    private var lookupCache: [UUID: (kind: AgentKind, session: AgentSession)] = [:]
    /// Panes whose last lookup found nothing wait before the next
    /// (`LookupBackoff`): a miss can be permanent, and each look reads files.
    private var lookupBackoff = LookupBackoff()
    /// Touched only on `queue`.
    private var deduper = SnapshotDeduper()
    /// Advanced by `stop()`: a pass whose token is stale stops early and
    /// writes nothing.
    private let generation = CheckpointGeneration()
    /// After a recovery, the applied manifest is written back no sooner than
    /// this, so the visible panes' sessions are up: a crash in between would
    /// otherwise recover the same entries again.
    static let recoveredWriteBackDelay: TimeInterval = 5

    init(terminalViewController: TerminalViewController,
         candidates: @escaping () -> [UUID],
         snapshotCandidates: @escaping () -> [UUID]) {
        self.tvc = terminalViewController
        self.candidates = candidates
        self.snapshotCandidates = snapshotCandidates
    }

    /// What a launch hands the writer to start from.
    enum Inherited {
        /// The manifest this launch just applied, its captures renamed for
        /// replay.
        case recovered(RestartRecovery.Manifest)
        /// The last run's checkpoint, on an ordinary launch
        /// (`RecoveryCheckpoint.carriedOver`).
        case previous(RestartRecovery.Manifest)

        var manifest: RestartRecovery.Manifest {
            switch self { case .recovered(let m), .previous(let m): return m }
        }
    }

    /// Starts the timers after `initialDelay`. No pass runs before the first
    /// records interval has passed: a pass at launch would replace the last
    /// run's checkpoint before the foreground probe and hooks have seen any
    /// agent, and a recovery's panes are still waiting for their resumes.
    /// That first pass also captures, so screens are in the checkpoint from
    /// the first minute on rather than the fifth.
    ///
    /// `inherited` is written back at once, under this boot and time, when
    /// the delay ends, and its captures stay referenced until each pane is
    /// captured afresh:
    /// - after a recovery (delay at least `recoveredWriteBackDelay`), the
    ///   recovery's panes are up by then, so a crash sees their sessions alive
    ///   and takes the ordinary path, while another power cut before the
    ///   first pass still recovers. `applyLaunchRecovery` already wrote the
    ///   same manifest under this boot when it applied it, for a launch that
    ///   dies before this delay ends;
    /// - on an ordinary launch, the last run's entries are restamped, so a
    ///   layout save in the first minute does not make them read as stale,
    ///   and screens a recovery left waiting stay referenced.
    func start(initialDelay: TimeInterval = 0, inherited: Inherited? = nil) {
        stop()
        if let inherited {
            // Set now: a quit during the delay records them too.
            var paths: [UUID: String] = [:]
            for entry in inherited.manifest.entries {
                if let path = entry.snapshot { paths[entry.surface] = path }
            }
            snapshotPaths = paths
        }
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.startWork = nil
            self.isRunning = true
            if let inherited {
                let restamped = inherited.manifest.restamped(now: Date(), bootSession: BootSession.current())
                let what: String
                if case .recovered = inherited { what = "recovered entries" } else { what = "last run's entries" }
                let token = self.generation.current
                self.queue.async { [weak self] in
                    guard let self, self.generation.isCurrent(token) else { return }
                    RestartRecoveryRunner.writeCheckpoint(restamped)
                    ZettyLog.lifecycle.log("checkpoint: \(what) written back (\(restamped.entries.count))")
                }
            }
            let records = RecoveryCheckpoint.recordsInterval
            // The first pass (one records interval in) is a capture; records
            // passes start an interval after it.
            self.snapshotTimer = self.repeating(RecoveryCheckpoint.snapshotInterval, firstAfter: records) {
                $0.runPass(capture: true)
            }
            self.recordsTimer = self.repeating(records, firstAfter: 2 * records) { $0.runPass(capture: false) }
            ZettyLog.lifecycle.log("checkpoint: started")
        }
        startWork = work
        var delay = initialDelay
        if case .recovered = inherited { delay = max(delay, Self.recoveredWriteBackDelay) }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    /// Stops writing; the checkpoint on disk stays (an ordinary quit, or a
    /// power-off path about to write the manifest).
    func stop() {
        generation.advance()
        startWork?.cancel(); startWork = nil
        debounce?.cancel(); debounce = nil
        recordsTimer?.invalidate(); recordsTimer = nil
        snapshotTimer?.invalidate(); snapshotTimer = nil
        isRunning = false
        rerunRecords = false
        rerunCapture = false
    }

    /// Stops and deletes the checkpoint and its captures: the sessions were
    /// ended on purpose (Shut Down Zetty, `--kill-sessions`) or recovery was
    /// turned off. Waits for any pass under way, so nothing is rewritten after.
    func discard() {
        stop()
        snapshotPaths = [:]
        lookupCache = [:]
        lookupBackoff = LookupBackoff()
        queue.sync {
            RestartRecoveryRunner.deleteCheckpoint()
            RestartRecoveryRunner.deleteCheckpointSnapshots(except: [])
            deduper.forget(except: [])
        }
        ZettyLog.lifecycle.log("checkpoint: discarded")
    }

    /// A pane reported a new session, or the layout changed.
    func setNeedsRecordsPass() {
        guard isRunning else { return }
        debounce?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.runPass(capture: false) }
        debounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + RecoveryCheckpoint.sessionChangeDebounce, execute: work)
    }

    /// The ordinary quit's last word: records only, no harness-store lookups
    /// (the cache stands in), written before returning. After ⌘Q the sessions
    /// live on, and a reboot before the next launch must still find them.
    func writeFinalRecords() {
        // Also while still starting: a quit in the first minute has given the
        // probe and hooks seconds to see the agents, which beats leaving the
        // last run's checkpoint standing.
        guard isRunning || isStarting, let tvc else { stop(); return }
        let surfaces = candidates()
        let tally = RecoveryTally.gather(from: tvc, surfaces: surfaces)
        let manifest = tally.manifest(
            snapshots: currentPaths(for: surfaces), lookedUp: cachedSessions(for: tally),
            now: Date(), bootSession: BootSession.current(),
            unpreserved: Set(surfaces).subtracting(snapshotCandidates()), logChoices: false)
        stop()
        queue.sync { _ = RestartRecoveryRunner.writeCheckpoint(manifest) }
        ZettyLog.lifecycle.log("checkpoint: final records written (\(manifest.entries.count) entries)")
    }

    // MARK: - Passes

    private func runPass(capture: Bool) {
        guard isRunning, let tvc else { return }
        guard !passInFlight else {
            if capture { rerunCapture = true } else { rerunRecords = true }
            return
        }
        let surfaces = candidates()
        let tally = RecoveryTally.gather(from: tvc, surfaces: surfaces)
        let now = Date()
        let toLookUp = tally.lookupTargets.filter {
            lookupCache[$0.surface]?.kind != $0.agent
                && lookupBackoff.isDue($0.surface, key: Self.lookupKey($0), now: now)
        }
        let cached = cachedSessions(for: tally)
        let paths = currentPaths(for: surfaces)
        let preserving = snapshotCandidates()
        let unpreserved = Set(surfaces).subtracting(preserving)
        let captureTargets = capture ? preserving : []
        let zmx = capture ? ZmxRunner.locate() : nil
        let bootSession = BootSession.current()
        let token = generation.current
        passInFlight = true

        queue.async { [weak self] in
            guard let self else { return }
            var looked: [UUID: AgentSession] = [:]
            var snapshots = paths
            if self.generation.isCurrent(token) {
                looked = tally.lookUpSessions(toLookUp)
                if capture {
                    snapshots = self.capture(captureTargets, zmxPath: zmx, keeping: paths, token: token)
                }
                let manifest = tally.manifest(
                    snapshots: snapshots, lookedUp: cached.merging(looked) { _, new in new },
                    now: Date(), bootSession: bootSession, unpreserved: unpreserved, logChoices: false)
                // A stop() during the pass: the quit path or discard() owns the file now.
                if self.generation.isCurrent(token) { RestartRecoveryRunner.writeCheckpoint(manifest) }
            }
            DispatchQueue.main.async {
                self.finishPass(snapshots: snapshots, looked: looked, lookedFor: toLookUp,
                                at: now, tally: tally, token: token)
            }
        }
    }

    /// Runs on `queue`. Captures each target in turn and returns the capture
    /// paths to record: a pane whose capture is unchanged keeps its file, a
    /// pane no longer a target loses it.
    /// Stops early, keeping the previous paths of the panes not reached, once
    /// `token` goes stale.
    private func capture(_ targets: [UUID], zmxPath: String?,
                         keeping previous: [UUID: String], token: Int) -> [UUID: String] {
        let targetSet = Set(targets)
        RestartRecoveryRunner.deleteCheckpointSnapshots(except: targetSet)
        deduper.forget(except: targetSet)
        guard let zmxPath else { return previous.filter { targetSet.contains($0.key) } }
        var paths: [UUID: String] = [:]
        var written = 0
        for id in targets {
            guard generation.isCurrent(token) else {
                if let old = previous[id] { paths[id] = old }
                continue
            }
            let path = RestartRecoveryRunner.checkpointSnapshotPath(for: id)
            guard let data = RestartRecoveryRunner.sanitizedHistory(
                for: id, zmxPath: zmxPath, timeout: RecoveryCheckpoint.captureTimeout) else {
                // No capture (no session yet, or zmx timed out): keep what the
                // pane had, which after a recovery may be its pending replay.
                if let old = previous[id] { paths[id] = old }
                continue
            }
            if deduper.needsWrite(data, for: id) {
                if RestartRecoveryRunner.writeSnapshot(data, to: path) {
                    paths[id] = path
                    written += 1
                } else {
                    // Not on disk after all: let the next pass try again.
                    deduper.forget(except: targetSet.subtracting([id]))
                    if let old = previous[id] { paths[id] = old }
                }
            } else if FileManager.default.fileExists(atPath: path) {
                paths[id] = path
            }
        }
        ZettyLog.lifecycle.log("checkpoint: captured \(targets.count) pane(s), \(written) changed")
        return paths
    }

    private func finishPass(snapshots: [UUID: String], looked: [UUID: AgentSession],
                            lookedFor: [AgentSessionLookup.Target], at passStart: Date,
                            tally: RecoveryTally, token: Int) {
        passInFlight = false
        guard isRunning, generation.isCurrent(token) else { return }
        snapshotPaths = snapshots
        // Cache what was found under the kind the probe saw; drop panes gone
        // from the tally's lookup targets (closed, or a hook named them since).
        let targetKinds = Dictionary(tally.lookupTargets.map { ($0.surface, $0.agent) },
                                     uniquingKeysWith: { first, _ in first })
        lookupCache = lookupCache.filter { targetKinds[$0.key] == $0.value.kind }
        for (surface, session) in looked {
            if let kind = targetKinds[surface] { lookupCache[surface] = (kind, session) }
        }
        // Misses wait (`LookupBackoff`); a pane found or no longer looked for
        // has nothing to wait for. Timed from the pass's start, so a wait of
        // one records interval lands on the next pass instead of just after it.
        lookupBackoff.forget(except: Set(targetKinds.keys))
        for target in lookedFor {
            if looked[target.surface] == nil {
                lookupBackoff.recordMiss(target.surface, key: Self.lookupKey(target), now: passStart)
            } else {
                lookupBackoff.clear(target.surface)
            }
        }
        if rerunCapture {
            rerunCapture = false
            rerunRecords = false
            runPass(capture: true)
        } else if rerunRecords {
            rerunRecords = false
            runPass(capture: false)
        }
    }

    // MARK: - Helpers

    private func cachedSessions(for tally: RecoveryTally) -> [UUID: AgentSession] {
        var result: [UUID: AgentSession] = [:]
        for target in tally.lookupTargets {
            if let hit = lookupCache[target.surface], hit.kind == target.agent {
                result[target.surface] = hit.session
            }
        }
        return result
    }

    private func currentPaths(for surfaces: [UUID]) -> [UUID: String] {
        let set = Set(surfaces)
        return snapshotPaths.filter { set.contains($0.key) }
    }

    /// What a lookup asks: a different agent, directory or login is a new
    /// question, so not held back by an earlier miss.
    private static func lookupKey(_ target: AgentSessionLookup.Target) -> String {
        [target.agent.rawValue, target.cwd, target.configDirectory ?? ""].joined(separator: "\u{0}")
    }

    private func repeating(_ interval: TimeInterval, firstAfter first: TimeInterval? = nil,
                           _ body: @escaping (RecoveryCheckpointWriter) -> Void) -> Timer {
        let timer = Timer(fire: Date().addingTimeInterval(first ?? interval), interval: interval,
                          repeats: true) { [weak self] _ in
            guard let self else { return }
            body(self)
        }
        timer.tolerance = interval / 10
        RunLoop.main.add(timer, forMode: .common)
        return timer
    }
}
