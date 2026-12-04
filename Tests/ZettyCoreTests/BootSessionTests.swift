import Foundation
import Testing
@testable import ZettyCore

@Test func currentBootSessionIsAStableUUID() throws {
    let first = try #require(BootSession.current())
    #expect(UUID(uuidString: first) != nil)
    #expect(BootSession.current() == first)
}
