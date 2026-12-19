import Foundation
import Testing
@testable import ZettyCore

private let sh = URL(fileURLWithPath: "/bin/sh")

@Test func aChattyCommandIsReadInFull() {
    let r = CommandCapture.run(sh, arguments: ["-c", "head -c 200000 /dev/zero | tr '\\\\0' a; echo err >&2"],
                               limit: 10)
    #expect(r.status == 0)
    #expect(r.out.count == 200_000)
    #expect(r.err == "err\n")
    #expect(!r.timedOut)
}

@Test func aFailingCommandReportsItsStatus() {
    let r = CommandCapture.run(sh, arguments: ["-c", "echo no >&2; exit 3"], limit: 10)
    #expect(r.status == 3)
    #expect(r.err == "no\n")
}

/// A command past its limit is ended, and the caller is let go.
@Test func aCommandPastItsLimitIsEnded() {
    let started = Date()
    let r = CommandCapture.run(sh, arguments: ["-c", "exec sleep 20"], limit: 0.5, grace: 1)
    #expect(r.timedOut)
    #expect(Date().timeIntervalSince(started) < 4)
}

/// A child left holding the output open never holds the caller past the
/// limit (the review's hang: waiting for the end of the output for good).
@Test func aChildHoldingTheOutputDoesNotHoldTheCaller() {
    let started = Date()
    let r = CommandCapture.run(sh, arguments: ["-c", "sleep 6 & echo hi"], limit: 1, grace: 1)
    #expect(r.out == "hi\n")
    #expect(r.status == 0)
    #expect(Date().timeIntervalSince(started) < 4)
}
