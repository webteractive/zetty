import Foundation
import Testing
@testable import ZettyCore

/// Which session runs which zmx, and when an old version's copy can go
/// (spec 2026-12-09-zmx-auto-migration-design.md, sections 1 and 4).

private func entry(_ version: String, pid: Int32) -> ZmxSessionLedger.Entry {
    .init(binary: "/Users/me/.zetty/zmx/\(version)/zmx", version: version, daemonPID: pid)
}

private func ledger(bundled: String? = "1.0.2", _ entries: [String: ZmxSessionLedger.Entry]) -> ZmxSessionLedger {
    ZmxSessionLedger(bundledVersion: bundled, entries: entries)
}

@Test func aSessionOnAnotherVersionIsStale() {
    let map = ledger(["zetty-old": entry("0.6.0", pid: 10), "zetty-new": entry("1.0.2", pid: 11)])
    #expect(map.isStale("zetty-old"))
    #expect(!map.isStale("zetty-new"))
    #expect(map.version(for: "zetty-old") == "0.6.0")
    #expect(map.version(for: "zetty-new") == "1.0.2")
    #expect(map.staleSessions == ["zetty-old"])
}

@Test func aSessionTheLedgerDoesNotKnowIsNotStale() {
    // New since launch: it runs the bundled copy.
    let map = ledger(["zetty-old": entry("0.6.0", pid: 10)])
    #expect(!map.isStale("zetty-unknown"))
    #expect(map.version(for: "zetty-unknown") == nil)
    #expect(map.entry(for: "zetty-unknown") == nil)
}

@Test func withNoBundledVersionNothingIsStale() {
    // The helper is missing: there is nothing to move to.
    let map = ledger(bundled: nil, ["zetty-old": entry("0.6.0", pid: 10)])
    #expect(!map.isStale("zetty-old"))
    #expect(map.staleSessions.isEmpty)
}

@Test func aBumpOfTheBundledVersionMakesEveryOlderOneStale() {
    // 1.0.2 -> 1.0.3 must work exactly like 0.6.0 -> 1.0.2.
    let map = ledger(bundled: "1.0.3", ["zetty-a": entry("1.0.2", pid: 10), "zetty-b": entry("1.0.3", pid: 11)])
    #expect(map.staleSessions == ["zetty-a"])
}

@Test func endingOneOfTwoSessionsOfAVersionRetiresNothing() {
    var map = ledger(["zetty-a": entry("0.6.0", pid: 10), "zetty-b": entry("0.6.0", pid: 11)])
    let result = map.dropEnded { name, _ in name == "zetty-a" }
    #expect(result.dropped == ["zetty-a"])
    #expect(result.retired.isEmpty)
    #expect(map.entry(for: "zetty-a") == nil)
    #expect(map.isStale("zetty-b"))
}

@Test func endingTheLastSessionOfAVersionRetiresIt() {
    var map = ledger(["zetty-a": entry("0.6.0", pid: 10), "zetty-b": entry("0.8.1", pid: 11),
                      "zetty-c": entry("1.0.2", pid: 12)])
    let result = map.dropEnded { name, _ in name != "zetty-c" }
    #expect(result.dropped == ["zetty-a", "zetty-b"])
    #expect(result.retired == ["0.6.0", "0.8.1"])
    #expect(map.staleSessions.isEmpty)
}

@Test func theBundledVersionIsNeverRetired() {
    var map = ledger(["zetty-c": entry("1.0.2", pid: 12)])
    let result = map.dropEnded { _, _ in true }
    #expect(result.dropped == ["zetty-c"])
    #expect(result.retired.isEmpty)
}

@Test func theGoneTestSeesEachEntry() {
    var map = ledger(["zetty-a": entry("0.6.0", pid: 10), "zetty-b": entry("0.6.0", pid: 11)])
    let result = map.dropEnded { _, entry in entry.daemonPID == 11 }
    #expect(result.dropped == ["zetty-b"])
    #expect(result.retired.isEmpty)
}

@Test func droppingByNameRetiresLikeEnding() {
    var map = ledger(["zetty-a": entry("0.6.0", pid: 10)])
    #expect(map.drop(["zetty-a", "zetty-unknown"]) == ["0.6.0"])
    #expect(map.drop(["zetty-a"]).isEmpty)
}
