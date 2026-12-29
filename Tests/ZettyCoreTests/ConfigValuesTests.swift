import Foundation
import Testing
@testable import ZettyCore

// The two Ghostty-line helpers the app keeps on its copy of the config: the
// font a Settings change applies before the core's save comes back, and the
// font read off the lines. The core has the same rules (app_config.rs).

@Test func ghosttyValueReadsLastWins() {
    let c = AppConfig(ghostty: [
        GhosttyDirective(key: "font-size", value: "12"),
        GhosttyDirective(key: "cursor-style", value: "bar"),
        GhosttyDirective(key: "font-size", value: "16"),
    ])
    #expect(c.ghosttyValue("font-size") == "16")
    #expect(c.ghosttyValue("cursor-style") == "bar")
    #expect(c.ghosttyValue("font-family") == nil)
}

@Test func ghosttyValueMatchesKeysCaseInsensitively() {
    let c = AppConfig(ghostty: [GhosttyDirective(key: "Font-Family", value: "Fira Code")])
    #expect(c.ghosttyValue("font-family") == "Fira Code")
    #expect(c.ghosttyValue("FONT-FAMILY") == "Fira Code")
}

@Test func settingGhosttyAppendsWhenAbsent() {
    let c = AppConfig(ghostty: [GhosttyDirective(key: "cursor-style", value: "bar")])
        .settingGhostty(key: "font-size", value: "15")
    #expect(c.ghostty == [
        GhosttyDirective(key: "cursor-style", value: "bar"),
        GhosttyDirective(key: "font-size", value: "15"),
    ])
}

@Test func settingGhosttyReplacesLastInPlaceAndCollapsesDuplicates() {
    let c = AppConfig(ghostty: [
        GhosttyDirective(key: "font-size", value: "12"),
        GhosttyDirective(key: "cursor-style", value: "bar"),
        GhosttyDirective(key: "font-size", value: "16"),
    ]).settingGhostty(key: "font-size", value: "18")
    // The surviving directive keeps the LAST occurrence's position (last wins),
    // earlier duplicates are dropped, and other directives keep their order.
    #expect(c.ghostty == [
        GhosttyDirective(key: "cursor-style", value: "bar"),
        GhosttyDirective(key: "font-size", value: "18"),
    ])
}

@Test func settingGhosttyNilRemovesAllOccurrences() {
    let c = AppConfig(ghostty: [
        GhosttyDirective(key: "font-size", value: "12"),
        GhosttyDirective(key: "cursor-style", value: "bar"),
        GhosttyDirective(key: "font-size", value: "16"),
    ]).settingGhostty(key: "font-size", value: nil)
    #expect(c.ghostty == [GhosttyDirective(key: "cursor-style", value: "bar")])
    // Removing an absent key is a no-op.
    #expect(c.settingGhostty(key: "font-family", value: nil).ghostty == c.ghostty)
}
