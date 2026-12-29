import Foundation
import Testing
@testable import ZettyCore

/// The Swift half of a layout template: the core resolves and relativizes
/// folders (`resolve_layout`, `capture_layout`); here the template becomes
/// tabs, and live tabs become a template, folders as given.
struct LayoutTemplateTabListTests {
    private let template = LayoutTemplate(schemaVersion: 1, tabs: [
        TemplateTab(root: .split(direction: .horizontal, ratio: 0.5,
                                 first: .pane(workingDir: "/Users/me/web", command: "claude"),
                                 second: .pane(workingDir: "/Users/me/web/api", command: nil))),
        TemplateTab(root: .pane(workingDir: "/elsewhere", command: "npm run dev")),
    ])

    @Test func aTemplateBuildsTabsWithNewIDsAndCommands() throws {
        let built = try #require(template.tabList(rootPath: "/Users/me/web"))
        #expect(built.tabList.trees.count == 2)
        let first = built.tabList.trees[0].layout.surfaces
        #expect(first.map(\.workingDir) == ["/Users/me/web", "/Users/me/web/api"])
        let second = built.tabList.trees[1].layout.surfaces
        #expect(second.map(\.workingDir) == ["/elsewhere"])   // as given: the core resolved it
        #expect(built.commands[first[0].id] == "claude")
        #expect(built.commands[first[1].id] == nil)
        #expect(built.commands[second[0].id] == "npm run dev")
        let again = try #require(template.tabList(rootPath: "/Users/me/web"))
        #expect(Set(again.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) })
            .isDisjoint(with: built.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }))
    }

    @Test func anEmptyTemplateBuildsNothing() {
        #expect(LayoutTemplate(schemaVersion: 1, tabs: []).tabList(rootPath: "/Users/me/web") == nil)
    }

    @Test func captureWalksTheTreeWithAbsoluteCwds() throws {
        let built = try #require(template.tabList(rootPath: "/Users/me/web"))
        let captured = LayoutTemplate.capture(from: built.tabList)
        #expect(captured == template)
    }
}
