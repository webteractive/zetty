import Testing
@testable import ZettyCore

/// Which snapshot of the config core the app takes, and how: they reach
/// main from different threads, so they can come out of order.
struct ConfigSnapshotOrderTests {
    private func config(hibernateAfter: Double) -> AppConfig {
        var c = AppConfig()
        c.hibernateAfter = hibernateAfter
        return c
    }

    @Test func anOlderSnapshotIsIgnored() {
        #expect(ConfigSnapshotOrder.decide(seq: 4, config: config(hibernateAfter: 60),
                                           heldSeq: 5, held: config(hibernateAfter: 120)) == .ignore)
    }

    @Test func aNewerSnapshotLikeTheHeldConfigIsOnlyKept() {
        #expect(ConfigSnapshotOrder.decide(seq: 6, config: config(hibernateAfter: 60),
                                           heldSeq: 5, held: config(hibernateAfter: 60)) == .keep)
    }

    /// The app's own save that came back with an outside edit folded in
    /// (planned again after it went stale) is applied, not just kept.
    @Test func aNewerSnapshotThatDiffersIsApplied() {
        #expect(ConfigSnapshotOrder.decide(seq: 6, config: config(hibernateAfter: 60),
                                           heldSeq: 5, held: config(hibernateAfter: 120)) == .apply)
    }

    @Test func theFirstSnapshotIsApplied() {
        #expect(ConfigSnapshotOrder.decide(seq: 1, config: config(hibernateAfter: 60),
                                           heldSeq: nil, held: config(hibernateAfter: 60)) == .apply)
    }
}
