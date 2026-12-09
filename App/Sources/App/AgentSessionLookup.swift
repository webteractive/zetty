import Foundation
import ZettyCore

/// Filesystem side of the restart-recovery fallback: finds the session id of a
/// pane whose hooks never reported one, by reading the harness's own session
/// store. Pure parsing and the assignment policy live in `AgentSessionStore`.
///
/// Runs inside the power-off budget, so every scan is bounded and nothing here
/// touches the main thread.
enum AgentSessionLookup {

    /// A pane that needs a session id: where it is, and what it is running.
    struct Target {
        let surface: UUID
        let cwd: String
        let agent: AgentKind
        /// The harness's config dir for the login this pane runs — an account's
        /// `CLAUDE_CONFIG_DIR` / `CODEX_HOME`. nil is the default login
        /// (`~/.claude`, `~/.codex`). Each dir keeps its own transcripts, so
        /// scanning the wrong one finds nothing, or another login's session.
        var configDirectory: String? = nil
    }

    /// How many transcript lines to read while confirming a slug guess. The
    /// `cwd` appears within the first handful of entries; 40 is slack.
    private static let cwdProbeLines = 40

    /// How many Codex rollouts to open, newest first, before giving up. Its
    /// store holds hundreds of files and the path doesn't encode the working
    /// directory, so matching means reading first lines — bounded so a large
    /// history can't eat the shutdown budget.
    private static let codexScanLimit = 250

    /// Session ids for `targets`, read from each harness's own store.
    /// `claimed` are ids already known from hooks, which must not be handed to
    /// a different pane as a guess.
    static func fallbackSessions(for targets: [Target], claimed: Set<String>) -> [UUID: AgentSession] {
        guard !targets.isEmpty else { return [:] }
        var result: [UUID: AgentSession] = [:]

        // Grouped by directory: that is the granularity both stores offer, and
        // the granularity the ambiguity policy is written against.
        // ...and by config dir first, because each login has its own store.
        let claudeByStore = Dictionary(grouping: targets.filter { $0.agent == .claude },
                                       by: { configRoot($0, defaultName: ".claude") })
        for (root, storeTargets) in claudeByStore {
            for (cwd, panes) in Dictionary(grouping: storeTargets, by: \.cwd) {
                let ids = claudeSessionIDs(forCwd: cwd, root: root, limit: panes.count)
                for (surface, id) in AgentSessionStore.assign(
                    panes: panes.map(\.surface), candidates: ids, excluding: claimed) {
                    result[surface] = AgentSession(id: id, cwd: cwd)
                }
            }
        }

        let codexByStore = Dictionary(grouping: targets.filter { $0.agent == .codex },
                                      by: { configRoot($0, defaultName: ".codex") })
        for (root, storeTargets) in codexByStore {
            let codexByCwd = Dictionary(grouping: storeTargets, by: \.cwd)
            // How many ids each directory actually needs, so the scan can stop
            // as soon as every pane is covered instead of reading to its limit.
            let needed = codexByCwd.mapValues(\.count)
            // A rollout records the physical path; map it back to the pane's.
            var paneCwd: [String: String] = [:]
            for cwd in codexByCwd.keys {
                for recorded in AgentSessionStore.recordedCwdCandidates(
                    forPaneCwd: cwd, physical: PhysicalPath.resolve(cwd)) where paneCwd[recorded] == nil {
                    paneCwd[recorded] = cwd
                }
            }
            let idsByCwd = codexSessionIDs(root: root, needed: needed, paneCwd: paneCwd)
            for (cwd, panes) in codexByCwd {
                for (surface, id) in AgentSessionStore.assign(
                    panes: panes.map(\.surface), candidates: idsByCwd[cwd] ?? [], excluding: claimed) {
                    result[surface] = AgentSession(id: id, cwd: cwd)
                }
            }
        }

        ZettyLog.lifecycle.log(
            "session store: \(result.count) of \(targets.count) pane(s) matched a stored session")
        return result
    }

    // MARK: - Claude Code

    /// Newest-first session ids recorded for `cwd`, each CONFIRMED to belong to
    /// that directory by the `cwd` inside the transcript — so a change to
    /// Claude's undocumented slug rule yields no fallback rather than a wrong
    /// resume.
    ///
    /// A symlinked `cwd` (`/tmp/w`) is also looked for under its physical
    /// path (`/private/tmp/w`), which is what Claude records and files by.
    private static func claudeSessionIDs(forCwd cwd: String, root: URL, limit: Int) -> [String] {
        let accepted = AgentSessionStore.recordedCwdCandidates(
            forPaneCwd: cwd, physical: PhysicalPath.resolve(cwd))
        let directories = Set(accepted.map(AgentSessionStore.claudeProjectSlug(forCwd:))).map {
            root.appendingPathComponent("projects/\($0)", isDirectory: true)
        }
        var found: [String] = []
        for url in newestFirst(in: directories) {
            guard let id = AgentSessionStore.sessionID(fromTranscriptFileName: url.lastPathComponent) else {
                continue
            }
            guard let recorded = recordedCwd(inTranscript: url), accepted.contains(recorded) else { continue }
            found.append(id)
            if found.count >= limit { break }
        }
        return found
    }

    /// The `cwd` a transcript claims, read from its first lines. nil when the
    /// file is unreadable or records none — which fails the confirmation.
    private static func recordedCwd(inTranscript url: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        // 64 KB covers far more than `cwdProbeLines` entries without reading a
        // multi-megabyte transcript to answer a one-field question.
        guard let data = try? handle.read(upToCount: 64 * 1024) else { return nil }
        for line in AgentSessionStore.lines(inSlice: data, limit: cwdProbeLines) {
            if let cwd = AgentSessionStore.cwd(fromTranscriptLine: line) { return cwd }
        }
        return nil
    }

    // MARK: - Codex

    /// Newest-first session ids per requested directory, from Codex's rollout
    /// store. One pass, newest file first, stopping as soon as every directory
    /// in `needed` has that many ids — or the scan limit is reached.
    /// `paneCwd` maps each directory a rollout may record to the pane
    /// directory it stands for (see `recordedCwdCandidates`).
    private static func codexSessionIDs(root: URL, needed: [String: Int],
                                        paneCwd: [String: String]) -> [String: [String]] {
        let root = root.appendingPathComponent("sessions", isDirectory: true)
        // Rollout names start with an ISO timestamp, and the tree is
        // <yyyy>/<mm>/<dd>, so a reverse lexicographic sort of the full paths
        // is chronological without a single stat call.
        guard let walker = FileManager.default.enumerator(
            at: root, includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { return [:] }
        let files = walker
            .compactMap { $0 as? URL }
            .filter { $0.pathExtension == "jsonl" }
            .sorted { $0.path > $1.path }

        var result: [String: [String]] = [:]
        var opened = 0
        for url in files {
            guard opened < codexScanLimit else { break }
            // Satisfied when every directory has as many ids as it has panes.
            if needed.allSatisfy({ (result[$0.key]?.count ?? 0) >= $0.value }) { break }
            opened += 1
            guard let line = firstLine(of: url),
                  let rollout = AgentSessionStore.codexRollout(fromFirstLine: line),
                  let cwd = paneCwd[rollout.cwd],
                  let want = needed[cwd] else { continue }
            var ids = result[cwd] ?? []
            guard ids.count < want, !ids.contains(rollout.id) else { continue }
            ids.append(rollout.id)
            result[cwd] = ids
        }
        return result
    }

    private static func firstLine(of url: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        // A rollout's first line is its metadata record; it can be long
        // (instructions are inlined), so allow a generous slice.
        guard let data = try? handle.read(upToCount: 256 * 1024) else { return nil }
        return AgentSessionStore.lines(inSlice: data, limit: 1).first
    }

    // MARK: - Is the conversation still there

    /// Whether any of `roots` (each a harness config dir) still holds
    /// conversation `sessionID`. False only when every store was read and none
    /// has it; a store that could not be read counts as "may have it", so a
    /// failed look never throws a handoff away.
    static func conversationExists(agent: AgentKind, sessionID: String, roots: [URL]) -> Bool {
        let fm = FileManager.default
        var unreadable = false
        for root in roots {
            switch agent {
            case .claude:
                // <root>/projects/<slug>/<id>.jsonl, in whichever project
                // directory it was filed.
                let projects = root.appendingPathComponent("projects", isDirectory: true)
                guard fm.fileExists(atPath: projects.path) else { continue }
                guard let slugs = try? fm.contentsOfDirectory(atPath: projects.path) else {
                    unreadable = true; continue
                }
                for slug in slugs where fm.fileExists(
                    atPath: projects.appendingPathComponent(slug).appendingPathComponent("\(sessionID).jsonl").path) {
                    return true
                }
            case .codex:
                let sessions = root.appendingPathComponent("sessions", isDirectory: true)
                guard fm.fileExists(atPath: sessions.path) else { continue }
                guard let walker = fm.enumerator(atPath: sessions.path) else { unreadable = true; continue }
                for case let path as String in walker where AgentSessionStore.isConversationFile(
                    (path as NSString).lastPathComponent, agent: .codex, sessionID: sessionID) {
                    return true
                }
            default:
                return true
            }
        }
        return unreadable
    }

    // MARK: - Shared

    /// The harness's config dir for `target`: its account's, or the default
    /// login's `~/<defaultName>`.
    private static func configRoot(_ target: Target, defaultName: String) -> URL {
        if let dir = target.configDirectory {
            return URL(fileURLWithPath: dir, isDirectory: true)
        }
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(defaultName, isDirectory: true)
    }

    /// The directories' contents together, newest modification first; a
    /// missing directory contributes nothing.
    private static func newestFirst(in directories: [URL]) -> [URL] {
        let urls = directories.flatMap { directory in
            (try? FileManager.default.contentsOfDirectory(
                at: directory, includingPropertiesForKeys: [.contentModificationDateKey],
                options: [.skipsHiddenFiles])) ?? []
        }
        return urls.sorted { a, b in
            let da = (try? a.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
            let db = (try? b.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
            return (da ?? .distantPast) > (db ?? .distantPast)
        }
    }
}
