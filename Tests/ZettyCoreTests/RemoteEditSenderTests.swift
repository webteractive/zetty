import Foundation
import Testing
@testable import ZettyCore

/// The window's edits of another Mac go one at a time per Mac. An edit whose
/// answer is slow (a link that dropped waits up to the answer timeout) holds
/// back every later one to that Mac, so the sender says how many are ahead
/// and the window can tell the person, rather than leave a dimmed pane that
/// only beeps for up to two minutes.

@Test func anEditToAMacWithNothingPendingHasNothingAhead() {
    let sender = RemoteEditSender()
    let ahead = sender.send(.status, to: "mac-a", runner: { _, _ in .ok }, done: { _ in })
    #expect(ahead == 0)
}

@Test func anEditBehindAnUnansweredOneIsToldItWaits() {
    let sender = RemoteEditSender()
    let release = DispatchSemaphore(value: 0)
    let started = DispatchSemaphore(value: 0)
    let finished = DispatchSemaphore(value: 0)
    let slow: RemoteEditSender.Runner = { _, _ in
        started.signal()
        release.wait()
        return .ok
    }
    let first = sender.send(.status, to: "mac-a", runner: slow, done: { _ in })
    started.wait()
    let second = sender.send(.status, to: "mac-a", runner: { _, _ in finished.signal(); return .ok }, done: { _ in })
    // Another Mac has its own queue, so nothing waits ahead of it.
    let elsewhere = sender.send(.status, to: "mac-b", runner: { _, _ in .ok }, done: { _ in })
    #expect(first == 0)
    #expect(second == 1)
    #expect(elsewhere == 0)

    release.signal()
    finished.wait()
    // Both answered: the next one has nothing ahead again. The count drops
    // right after the runner returns, a moment after `finished`.
    var after = 1
    for _ in 0..<200 where after != 0 {
        Thread.sleep(forTimeInterval: 0.005)
        after = sender.pending(for: "mac-a")
    }
    #expect(after == 0)
}
