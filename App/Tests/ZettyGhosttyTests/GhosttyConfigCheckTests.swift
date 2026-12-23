// GhosttyConfigCheckTests.swift — `zetty config set ghostty.<key>` asks
// libghostty about the lines before saving them: one line it rejects would
// otherwise drop the whole terminal config.
import XCTest
@testable import ZettyGhostty
import ZettyCore

final class GhosttyConfigCheckTests: XCTestCase {
    func testAcceptsAGoodLine() {
        XCTAssertNil(GhosttyConfigCheck.issue(for: [GhosttyDirective(key: "font-size", value: "14")]))
    }

    func testAcceptsNoLines() {
        XCTAssertNil(GhosttyConfigCheck.issue(for: []))
    }

    func testRejectsABadValue() {
        XCTAssertNotNil(GhosttyConfigCheck.issue(for: [GhosttyDirective(key: "font-size", value: "banana")]))
    }

    func testTheIssueNamesTheLineNotTheTemporaryFile() {
        let issue = GhosttyConfigCheck.issue(for: [GhosttyDirective(key: "font-size", value: "banana")]) ?? ""
        XCTAssertEqual(issue, "font-size: invalid value \"banana\"")
    }

    func testRejectsAnUnknownKey() {
        XCTAssertNotNil(GhosttyConfigCheck.issue(for: [GhosttyDirective(key: "no-such-key", value: "1")]))
    }
}
