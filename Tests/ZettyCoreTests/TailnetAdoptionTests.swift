import Foundation
import Testing
@testable import ZettyCore

@Test func anEmptyItemSendsNothing() {
    #expect(TailnetAdoption.step(for: .empty) == .nothing)
}

@Test func aBlobIsSent() {
    let blob = Data([1, 2, 3])
    #expect(TailnetAdoption.step(for: .blob(blob)) == .send(blob))
    #expect(TailnetAdoption.step(for: .blob(Data())) == .nothing)
}

/// An item that can't be read is never moved or deleted: an empty store in
/// zettyd would enroll another device in place of this one.
@Test func anUnreadableItemIsKept() {
    #expect(TailnetAdoption.step(for: .unreadable(-128))
        == .keep("Zetty's old Tailscale sign-in can't be read (-128); it stays where it is"))
}

/// The sign-in goes to zettyd as hex (the server reads hex, no base64).
@Test func theSignInIsSentAsHex() {
    #expect(TailnetAdoption.hex(Data([0, 0xAB, 0x10])) == "00ab10")
}

/// The app's old item is deleted only once zettyd took the sign-in and is
/// seen up again: anything less keeps it for the next launch.
private final class Calls {
    var log: [String] = []
}

private func run(_ load: TailnetAdoption.Load, reply: TailnetAdoption.Reply = .adopted(oldDeviceLeft: false), up: Bool = true,
                 calls: Calls) -> TailnetAdoption.Outcome {
    TailnetAdoption.run(load: load,
                        adopt: { _ in calls.log.append("adopt"); return reply },
                        waitUntilUp: { calls.log.append("wait"); return up },
                        delete: { calls.log.append("delete") })
}

@Test func theItemIsDeletedOnlyAfterZettydIsUp() {
    let calls = Calls()
    #expect(run(.blob(Data([1])), calls: calls) == .moved)
    #expect(calls.log == ["adopt", "wait", "delete"])
}

/// The old device could not be signed out (offline): the move still
/// stands, and its owner is told to remove the device left behind.
@Test func anOldDeviceLeftBehindIsSaid() {
    let calls = Calls()
    guard case .movedLeavingOld(let note) = run(.blob(Data([1])), reply: .adopted(oldDeviceLeft: true),
                                                calls: calls) else {
        Issue.record("not reported"); return
    }
    #expect(note.contains("admin console"))
    #expect(calls.log == ["adopt", "wait", "delete"])
}

@Test func aFailedAdoptKeepsTheItem() {
    let calls = Calls()
    guard case .failed(let why) = run(.blob(Data([1])), reply: .refused("no room"), calls: calls) else {
        Issue.record("not failed"); return
    }
    #expect(why.contains("no room"))
    #expect(calls.log == ["adopt"])
}

/// A connection that ended with no answer: whether zettyd took it is not
/// known, so the item stays; the next launch's try is safe (zettyd knows
/// a sign-in it adopted already).
@Test func anUnansweredAdoptKeepsTheItem() {
    let calls = Calls()
    guard case .failed = run(.blob(Data([1])), reply: .ended, calls: calls) else { Issue.record("not failed"); return }
    #expect(!calls.log.contains("delete"))
}

@Test func aServerThatNeverComesBackKeepsTheItem() {
    let calls = Calls()
    guard case .failed = run(.blob(Data([1])), up: false, calls: calls) else { Issue.record("not failed"); return }
    #expect(calls.log == ["adopt", "wait"])
}

@Test func anUnreadableItemIsNeverSent() {
    let calls = Calls()
    guard case .kept = run(.unreadable(-25308), calls: calls) else { Issue.record("not kept"); return }
    #expect(calls.log.isEmpty)
}

@Test func noItemDoesNothing() {
    let calls = Calls()
    #expect(run(.empty, calls: calls) == .nothing)
    #expect(calls.log.isEmpty)
}
