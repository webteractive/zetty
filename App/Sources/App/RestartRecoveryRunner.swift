import Foundation
import ZettyCore

/// Process and file IO for restart recovery (planning is the pure
/// `RestartRecovery`). `captureSnapshots` blocks and must run off-main;
/// `consumeManifest` and `sweepSnapshots` are small file operations the launch
/// path calls directly.
enum RestartRecoveryRunner {

    private static var zettyDirectory: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".zetty", isDirectory: true)
    }

    /// `~/.zetty/restart-recovery.json` — exists only between a power-off quit
    /// and the next launch.
    static var manifestURL: URL { zettyDirectory.appendingPathComponent("restart-recovery.json") }

    /// `~/.zetty/snapshots/` — one `<session>.vt` per captured pane.
    static var snapshotsDirectory: URL {
        zettyDirectory.appendingPathComponent("snapshots", isDirectory: true)
    }

    static func snapshotPath(for surfaceID: UUID) -> String {
        snapshotsDirectory.appendingPathComponent(RestartRecovery.snapshotFileName(for: surfaceID)).path
    }

    /// `~/.zetty/recovery-checkpoint.json` — the rolling checkpoint the running
    /// app keeps current (`RecoveryCheckpointWriter`), read at launch.
    static var checkpointURL: URL { zettyDirectory.appendingPathComponent("recovery-checkpoint.json") }

    /// `~/.zetty/snapshots/<session>.ckpt.vt` — the checkpoint's capture.
    static func checkpointSnapshotPath(for surfaceID: UUID) -> String {
        snapshotsDirectory.appendingPathComponent(RestartRecovery.checkpointSnapshotFileName(for: surfaceID)).path
    }

    /// The checkpoint, without deleting it. nil when absent or unreadable (a
    /// file torn by the power cut reads as no checkpoint).
    static func readCheckpoint() -> RestartRecovery.Manifest? {
        guard let data = try? Data(contentsOf: checkpointURL) else { return nil }
        guard let manifest = RestartRecovery.Manifest.decode(data) else {
            ZettyLog.lifecycle.error("checkpoint: unreadable or unsupported version; ignored")
            return nil
        }
        return manifest
    }

    @discardableResult
    static func writeCheckpoint(_ manifest: RestartRecovery.Manifest) -> Bool {
        guard let data = manifest.encoded() else { return false }
        do {
            try FileManager.default.createDirectory(at: zettyDirectory, withIntermediateDirectories: true)
            try DurableFile.write(data, to: checkpointURL)
            return true
        } catch {
            ZettyLog.lifecycle.error("checkpoint: write failed: \(error)")
            return false
        }
    }

    static func deleteCheckpoint() {
        try? FileManager.default.removeItem(at: checkpointURL)
    }

    /// Deletes every checkpoint capture (`*.ckpt.vt`) whose pane is not in
    /// `keeping` — all of them when `keeping` is empty.
    static func deleteCheckpointSnapshots(except keeping: Set<UUID>) {
        let keep = Set(keeping.map(RestartRecovery.checkpointSnapshotFileName(for:)))
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: snapshotsDirectory.path) else {
            return
        }
        for name in names where name.hasSuffix(".ckpt.vt") && !keep.contains(name) {
            try? FileManager.default.removeItem(at: snapshotsDirectory.appendingPathComponent(name))
        }
    }

    /// Renames a checkpoint capture an applied entry names to its recovery
    /// name (`RecoveryCheckpoint.recoveryFileName`), so the writer's next
    /// capture can neither replace nor delete it before its pane replays it,
    /// and the replay (which deletes the file) leaves nothing the writer
    /// thinks it still has. Any other entry, or a failed move, is returned
    /// as it was.
    static func prepareForReplay(_ entry: RestartRecovery.Entry) -> RestartRecovery.Entry {
        guard let path = entry.snapshot else { return entry }
        let source = URL(fileURLWithPath: path)
        guard let name = RecoveryCheckpoint.recoveryFileName(forCheckpointFile: source.lastPathComponent),
              FileManager.default.fileExists(atPath: path) else { return entry }
        let destination = source.deletingLastPathComponent().appendingPathComponent(name)
        try? FileManager.default.removeItem(at: destination)
        do {
            try FileManager.default.moveItem(at: source, to: destination)
            return entry.replacingSnapshot(destination.path)
        } catch {
            ZettyLog.lifecycle.error("snapshot: \(name) rename for replay failed: \(error)")
            return entry
        }
    }

    /// One pane's `zmx history --vt`, sanitized for replay (see
    /// `SnapshotSanitizer`). nil when the session has no history, or when it
    /// took longer than `timeout`. Blocking.
    static func sanitizedHistory(for surfaceID: UUID, zmxPath: String, timeout: TimeInterval? = nil) -> Data? {
        let session = SessionPersistence.sessionName(for: surfaceID)
        guard let data = ZmxRunner.historyVT(session: session, zmxPath: zmxPath, timeout: timeout),
              !data.isEmpty else {
            return nil
        }
        // Replaying the raw stream would re-apply the dead agent's terminal
        // modes (alt screen, mouse reporting) into a fresh shell.
        return SnapshotSanitizer.sanitized(snapshot: data)
    }

    /// Durable write of one snapshot file (whole file or nothing, flushed).
    static func writeSnapshot(_ data: Data, to path: String) -> Bool {
        do {
            try FileManager.default.createDirectory(at: snapshotsDirectory, withIntermediateDirectories: true)
            try DurableFile.write(data, to: URL(fileURLWithPath: path))
            return true
        } catch {
            ZettyLog.lifecycle.error("snapshot: \((path as NSString).lastPathComponent) write failed: \(error)")
            return false
        }
    }

    /// Captures `zmx history --vt` for each surface's session, concurrently,
    /// and returns the snapshot paths written within `budget`.
    ///
    /// Each file is written atomically once its own capture completes, so a
    /// capture still running when the budget elapses is simply absent from the
    /// result — it can never leave a partial file. If it finishes later it
    /// leaves a whole file nothing references, which the next launch sweeps.
    static func captureSnapshots(for surfaceIDs: [UUID], zmxPath: String, budget: TimeInterval) -> [UUID: String] {
        guard !surfaceIDs.isEmpty else { return [:] }
        try? FileManager.default.createDirectory(at: snapshotsDirectory, withIntermediateDirectories: true)

        let lock = NSLock()
        var written: [UUID: String] = [:]
        let group = DispatchGroup()
        for id in surfaceIDs {
            group.enter()
            DispatchQueue.global(qos: .userInitiated).async {
                defer { group.leave() }
                let session = SessionPersistence.sessionName(for: id)
                guard let safe = sanitizedHistory(for: id, zmxPath: zmxPath) else {
                    ZettyLog.lifecycle.log("snapshot: \(session) skipped (no history)")
                    return
                }
                let path = snapshotPath(for: id)
                guard writeSnapshot(safe, to: path) else { return }
                lock.lock()
                written[id] = path
                lock.unlock()
                ZettyLog.lifecycle.log("snapshot: \(session) \(safe.count) bytes sanitized")
            }
        }
        if group.wait(timeout: .now() + budget) == .timedOut {
            ZettyLog.lifecycle.error(
                "snapshot: budget of \(Int(budget))s elapsed; writing manifest with what finished")
        }
        lock.lock(); defer { lock.unlock() }
        return written
    }

    /// Durable write (`DurableFile`: flushed temp file, then rename). False on failure — the
    /// caller logs and quits anyway; the next launch is then an ordinary one.
    static func write(_ manifest: RestartRecovery.Manifest) -> Bool {
        guard let data = manifest.encoded() else { return false }
        do {
            try FileManager.default.createDirectory(at: zettyDirectory, withIntermediateDirectories: true)
            try DurableFile.write(data, to: manifestURL)
            ZettyLog.lifecycle.log("manifest: written with \(manifest.entries.count) entries")
            return true
        } catch {
            ZettyLog.lifecycle.error("manifest: write failed: \(error.localizedDescription)")
            return false
        }
    }

    /// Reads and IMMEDIATELY deletes the manifest, so a crash mid-recovery can
    /// never replay it twice. nil when absent, unreadable, or the wrong version
    /// (deleted in those cases too).
    static func consumeManifest() -> RestartRecovery.Manifest? {
        let url = manifestURL
        guard let data = try? Data(contentsOf: url) else { return nil }
        try? FileManager.default.removeItem(at: url)
        guard let manifest = RestartRecovery.Manifest.decode(data) else {
            ZettyLog.lifecycle.error("manifest: unreadable or unsupported version; ignored")
            return nil
        }
        ZettyLog.lifecycle.log(
            "manifest: consumed, \(manifest.entries.count) entries, written \(manifest.writtenAt)")
        return manifest
    }

    /// Removes the temp files an interrupted durable write left (see
    /// `DurableFile.removeOrphanedTemps`) in `~/.zetty`, its snapshots
    /// directory, and `others`.
    static func removeOrphanedTemps(alsoIn others: [URL]) {
        let removed = ([zettyDirectory, snapshotsDirectory] + others)
            .reduce(0) { $0 + DurableFile.removeOrphanedTemps(in: $1) }
        if removed > 0 { ZettyLog.lifecycle.log("durable writes: removed \(removed) orphaned temp file(s)") }
    }

    /// Deletes every file in the snapshots directory not in `keeping` —
    /// snapshots of panes the manifest dropped, and late finishers from the
    /// power-off capture.
    static func sweepSnapshots(keeping: Set<String>) {
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: snapshotsDirectory.path) else {
            return
        }
        var swept = 0
        for name in names {
            let path = snapshotsDirectory.appendingPathComponent(name).path
            guard !keeping.contains(path) else { continue }
            try? FileManager.default.removeItem(atPath: path)
            swept += 1
        }
        if swept > 0 { ZettyLog.lifecycle.log("snapshots: swept \(swept) unreferenced file(s)") }
    }
}
