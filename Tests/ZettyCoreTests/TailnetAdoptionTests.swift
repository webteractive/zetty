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
