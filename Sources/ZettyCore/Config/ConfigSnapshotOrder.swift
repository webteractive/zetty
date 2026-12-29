/// How the app takes a snapshot of the config core. Snapshots reach main
/// from different threads (the watch's events, save and reload replies), so
/// an older one can land after a newer one: it is ignored rather than
/// winding the app back.
public enum ConfigSnapshotOrder {
    public enum Decision: Equatable, Sendable {
        /// Older than the one held.
        case ignore
        /// Newer, and what the app already holds: remembered only.
        case keep
        /// Newer and different (an outside edit in it), or the first one:
        /// applied to every part of the app.
        case apply
    }

    public static func decide(seq: UInt64, config: AppConfig,
                              heldSeq: UInt64?, held: AppConfig) -> Decision {
        guard let heldSeq else { return .apply }
        if seq < heldSeq { return .ignore }
        return config == held ? .keep : .apply
    }
}
