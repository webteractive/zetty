import Foundation

/// Which zmx binary and version each live Zetty session runs, as found at
/// launch (session-preservation.md, "The bundled zmx").
///
/// Since zmx 1.0 a daemon only talks to clients of its own version, so every
/// per-session call goes through the binary its daemon runs. A session the
/// ledger doesn't know is new since launch and runs the bundled copy.
///
/// Entries only ever leave: once a session's daemon is gone its name belongs
/// to the bundled zmx (a pane re-created on it must not start on the old
/// binary), and a version whose last session went has its store copy deleted
/// (`retired`). The bundled version is never retired.
public struct ZmxSessionLedger: Equatable, Sendable {
    public struct Entry: Equatable, Sendable {
        /// The store copy of the binary the session's daemon runs.
        public let binary: String
        public let version: String
        /// The daemon's pid, to tell when it has ended.
        public let daemonPID: Int32

        public init(binary: String, version: String, daemonPID: Int32) {
            self.binary = binary
            self.version = version
            self.daemonPID = daemonPID
        }
    }

    /// The version of the zmx that ships in the app, nil when its helper is
    /// missing or broken (nothing is then stale: there is nowhere to move to).
    public let bundledVersion: String?
    public private(set) var entries: [String: Entry]

    public init(bundledVersion: String?, entries: [String: Entry] = [:]) {
        self.bundledVersion = bundledVersion
        self.entries = entries
    }

    public func entry(for session: String) -> Entry? {
        entries[session]
    }

    /// The version `session` runs, or nil when the ledger doesn't know it.
    public func version(for session: String) -> String? {
        entries[session]?.version
    }

    /// Whether `session` runs a zmx other than the bundled one, and so should
    /// move onto it.
    public func isStale(_ session: String) -> Bool {
        guard let bundledVersion, let entry = entries[session] else { return false }
        return entry.version != bundledVersion
    }

    /// Every stale session, sorted.
    public var staleSessions: [String] {
        entries.keys.filter(isStale).sorted()
    }

    /// Drops the sessions `isGone` says have ended. Returns them, and the
    /// versions no remaining session runs (never the bundled one), both
    /// sorted: the caller deletes those versions' store copies.
    public mutating func dropEnded(where isGone: (String, Entry) -> Bool) -> (dropped: [String], retired: [String]) {
        let gone = entries.filter { isGone($0.key, $0.value) }.keys.sorted()
        return (gone, drop(gone))
    }

    /// Drops `sessions` and returns the versions that no longer have one.
    @discardableResult
    public mutating func drop(_ sessions: some Sequence<String>) -> [String] {
        var touched: Set<String> = []
        for session in sessions {
            guard let removed = entries.removeValue(forKey: session) else { continue }
            touched.insert(removed.version)
        }
        let inUse = Set(entries.values.map(\.version))
        return touched.filter { !inUse.contains($0) && $0 != bundledVersion }.sorted()
    }
}
