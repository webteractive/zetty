import Foundation
import Testing
@testable import ZettyServer

private final class Seen: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [[String]] = []
    private var polls = 0
    func append(_ v: [String]) { lock.withLock { values.append(v) } }
    var all: [[String]] { lock.withLock { values } }
    func nextPoll() -> Int { lock.withLock { polls += 1; return polls } }
}

private func waitFor(_ seconds: Double, until done: () -> Bool) async throws {
    let end = Date().addingTimeInterval(seconds)
    while !done(), Date() < end { try await Task.sleep(nanoseconds: 20_000_000) }
}

/// Switching off empties the list at once, not after a poll in flight, and
/// that poll's late answer is never shown.
@Test func switchingOffEmptiesAtOnceAndDropsALatePoll() async throws {
    let seen = Seen()
    let poller = ServerPoller<[String]>(interval: 0.2, empty: [], same: ==, poll: { _ in
        if seen.nextPoll() == 1 { return ["first"] }
        Thread.sleep(forTimeInterval: 1)
        return ["late"]
    }, onChange: { seen.append($0) })
    await MainActor.run { poller.apply(socket: "s") }
    try await waitFor(2) { seen.all == [["first"]] }
    #expect(seen.all == [["first"]])
    try await Task.sleep(nanoseconds: 400_000_000) // the second poll is in flight
    await MainActor.run { poller.apply(socket: nil) }
    try await waitFor(0.3) { seen.all.last == [] }
    #expect(seen.all.last == [])
    try await Task.sleep(nanoseconds: 1_500_000_000)
    #expect(!seen.all.contains(["late"]), "\(seen.all)")
}

/// A poll that answers nil changes nothing; one equal by `same` is not
/// shown again.
@Test func nilOrTheSameIsNoChange() async throws {
    let seen = Seen()
    let poller = ServerPoller<[String]>(interval: 0.1, empty: [], same: { $0.count == $1.count }, poll: { _ in
        switch seen.nextPoll() {
        case 1: ["a"]
        case 2: nil
        default: ["b"]
        }
    }, onChange: { seen.append($0) })
    await MainActor.run { poller.apply(socket: "s") }
    try await Task.sleep(nanoseconds: 600_000_000)
    await MainActor.run { poller.apply(socket: nil) }
    #expect(seen.all == [["a"], []])
}
