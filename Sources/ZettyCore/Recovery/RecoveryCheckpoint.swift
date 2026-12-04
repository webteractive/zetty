import CryptoKit
import Foundation

/// The rolling recovery checkpoint: what a launch does with it.
///
/// The clean-restart manifest (`RestartRecovery`) is written only when macOS
/// asks Zetty to quit. A power cut, a panic or a forced logout never asks, so
/// while Zetty runs the App layer keeps the same manifest on disk — the
/// checkpoint — stamped with the boot session it was written in. At launch,
/// `decide` says whether it describes sessions that are now dead.
///
/// Spec: `docs/superpowers/specs/2026-12-02-power-loss-recovery-design.md`.
public enum RecoveryCheckpoint {

    /// Agent records are refreshed this often (and on session changes).
    public static let recordsInterval: TimeInterval = 60
    /// Scrollback is captured this often.
    public static let snapshotInterval: TimeInterval = 300
    /// A burst of hook events or structural changes costs one records pass.
    public static let sessionChangeDebounce: TimeInterval = 2
    /// A checkpoint that `workspace.json` outran by more than this was not
    /// kept up by the run that last changed the layout (an older build, or
    /// recovery switched off part-way), so it is not trusted.
    public static let stalenessMargin: TimeInterval = 300
    /// The bound on one pane's capture (`zmx history --vt`). A hung zmx must
    /// cost one pass a pane, never hold the writer's queue — which the quit
    /// path waits on from main — for good.
    public static let captureTimeout: TimeInterval = 5

    public enum Decision: Equatable, Sendable {
        /// Nothing to recover: the sessions may still be alive.
        case ordinary
        /// The boot changed: no zmx session survives a reboot.
        case uncleanReboot
        /// Same boot, but none of the checkpoint's sessions exist (a forced
        /// logout, a WindowServer crash, zmx killed).
        case sessionsDied
        /// The checkpoint is older than the layout it would apply to.
        case stale
    }

    /// `liveSessions` is the launch's session scan, nil when that scan was
    /// incomplete — an incomplete scan finds no sessions, and reading that as
    /// "all dead" would type resumes into live agents.
    public static func decide(checkpoint: RestartRecovery.Manifest?,
                              currentBootSession: String?,
                              liveSessions: Set<String>?,
                              workspaceModifiedAt: Date?) -> Decision {
        guard let checkpoint else { return .ordinary }
        if let modified = workspaceModifiedAt,
           modified > checkpoint.writtenAt.addingTimeInterval(stalenessMargin) {
            return .stale
        }
        if let written = checkpoint.bootSession, let current = currentBootSession, written != current {
            return .uncleanReboot
        }
        let named = sessionNames(in: checkpoint)
        if let live = liveSessions, !named.isEmpty, named.isDisjoint(with: live) {
            return .sessionsDied
        }
        return .ordinary
    }

    /// The name a recovery gives a checkpoint capture it is about to replay
    /// (`<session>.vt`, the clean-restart capture's name), so the writer's
    /// next capture to `<session>.ckpt.vt` can neither replace nor delete it.
    /// nil when `fileName` is not a checkpoint capture.
    public static func recoveryFileName(forCheckpointFile fileName: String) -> String? {
        guard fileName.hasSuffix(".ckpt.vt") else { return nil }
        return String(fileName.dropLast(".ckpt.vt".count)) + ".vt"
    }

    /// The last run's checkpoint as an ordinary launch takes it over: every
    /// entry kept, a snapshot path only while its file is still there. The
    /// writer seeds its captures from this and writes it back restamped, so
    /// the first minute's checkpoint keeps the last run's screens, and a
    /// layout save in that minute does not make it read as stale.
    public static func carriedOver(_ checkpoint: RestartRecovery.Manifest,
                                   fileExists: (String) -> Bool) -> RestartRecovery.Manifest {
        RestartRecovery.Manifest(
            version: checkpoint.version, writtenAt: checkpoint.writtenAt,
            entries: checkpoint.entries.map { entry in
                guard let path = entry.snapshot, !fileExists(path) else { return entry }
                return entry.replacingSnapshot(nil)
            },
            bootSession: checkpoint.bootSession)
    }

    /// Screens a recovery left waiting for panes that never came up before
    /// the next ordinary quit (a project not opened since): the recovery
    /// names (`<session>.vt`, see `recoveryFileName`) of panes whose session
    /// is not running, by pane. A pane that came up replayed and deleted its
    /// file. Empty when the session scan was incomplete (nil), which finds no
    /// sessions; unpreserved panes never had one, so are never waiting.
    public static func pendingReplays(in checkpoint: RestartRecovery.Manifest,
                                      liveSessions: Set<String>?,
                                      fileExists: (String) -> Bool) -> [UUID: String] {
        guard let live = liveSessions else { return [:] }
        var pending: [UUID: String] = [:]
        for entry in checkpoint.entries where entry.unpreserved != true {
            guard let path = entry.snapshot else { continue }
            let file = (path as NSString).lastPathComponent
            guard file == RestartRecovery.snapshotFileName(for: entry.surface),
                  !live.contains(SessionPersistence.sessionName(for: entry.surface)),
                  fileExists(path) else { continue }
            pending[entry.surface] = path
        }
        return pending
    }

    /// The zmx session name of every pane the checkpoint names that ran in a
    /// session. An unpreserved pane had none, so it is left out: counting it
    /// read an ordinary ⌘Q as "sessions died" and resumed its agent on every
    /// relaunch.
    public static func sessionNames(in checkpoint: RestartRecovery.Manifest) -> Set<String> {
        Set(checkpoint.entries.filter { $0.unpreserved != true }
            .map { SessionPersistence.sessionName(for: $0.surface) })
    }
}

/// Remembers the digest of each pane's last written checkpoint snapshot, so an
/// idle pane's capture is not rewritten every pass. In memory only: a relaunch
/// rewrites each pane once.
public struct SnapshotDeduper {
    private var digests: [UUID: SHA256.Digest] = [:]

    public init() {}

    /// True when `data` differs from what was last written for `surface`, and
    /// records it as written.
    public mutating func needsWrite(_ data: Data, for surface: UUID) -> Bool {
        let digest = SHA256.hash(data: data)
        guard digests[surface] != digest else { return false }
        digests[surface] = digest
        return true
    }

    /// Drops every pane not in `keeping` (closed panes, or all of them when the
    /// files are deleted).
    public mutating func forget(except keeping: Set<UUID>) {
        digests = digests.filter { keeping.contains($0.key) }
    }
}

/// Which checkpoint pass is current. A pass takes a token when it is queued and
/// checks it before each capture and before writing; `advance()` (stop,
/// discard) makes every older token stale, so a pass under way stops early
/// instead of the caller waiting out all of its captures. Thread-safe.
public final class CheckpointGeneration: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0

    public init() {}

    public var current: Int {
        lock.lock(); defer { lock.unlock() }
        return value
    }

    public func advance() {
        lock.lock(); value += 1; lock.unlock()
    }

    public func isCurrent(_ token: Int) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return token == value
    }
}

/// When the writer may next look a pane's session up in its harness's store,
/// after looking and finding nothing. A pane can miss for good (an agent that
/// never saved a conversation, a store Zetty cannot read), and each look reads
/// up to hundreds of files, so misses wait longer each time: 60 s, doubling,
/// at most 15 minutes. `key` names what was looked for (agent, directory,
/// login); a different key is a new question, due at once.
public struct LookupBackoff {
    public static let firstRetry: TimeInterval = 60
    public static let maxRetry: TimeInterval = 900

    private var misses: [UUID: (key: String, count: Int, due: Date)] = [:]

    public init() {}

    public func isDue(_ surface: UUID, key: String, now: Date) -> Bool {
        guard let miss = misses[surface], miss.key == key else { return true }
        return now >= miss.due
    }

    public mutating func recordMiss(_ surface: UUID, key: String, now: Date) {
        let count = misses[surface].map { $0.key == key ? $0.count + 1 : 1 } ?? 1
        let wait = min(Self.firstRetry * pow(2, Double(count - 1)), Self.maxRetry)
        misses[surface] = (key, count, now.addingTimeInterval(wait))
    }

    /// A pane found, closed, or named by a hook: nothing left to wait for.
    public mutating func forget(except keeping: Set<UUID>) {
        misses = misses.filter { keeping.contains($0.key) }
    }

    public mutating func clear(_ surface: UUID) {
        misses[surface] = nil
    }
}
