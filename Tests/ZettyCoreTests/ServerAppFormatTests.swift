import Foundation
import Testing
@testable import ZettyCore

/// Zetty's server reads and writes a project in the app's own format
/// (`Server/crates/zetty-model/src/app_format.rs`), and its tests use this
/// fixture. Decoding it with the app's types keeps the two in step.
@Test func serverAppFormatFixtureDecodesAsAProject() throws {
    let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .appendingPathComponent("Fixtures/app-format/project.json")
    let project = try JSONDecoder().decode(Project.self, from: Data(contentsOf: url))
    #expect(project.name == "thing")
    #expect(project.preserveSessions)
    let tabs = try #require(project.sessions.first).tabs
    #expect(tabs.count == 2)
    let surfaces = tabs[0].layout.surfaces
    #expect(surfaces.map(\.id.uuidString) == [
        "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE",
        "BBBBBBBB-CCCC-4DDD-8EEE-FFFFFFFFFFFF",
        "CCCCCCCC-DDDD-4EEE-8FFF-000000000000",
    ])
    #expect(surfaces[0].currentDirectory == "/Users/me/code/thing/src")
    guard case let .split(direction, ratio, _, second) = tabs[0].layout.root,
          case let .split(inner, _, _, _) = second else {
        Issue.record("not two splits")
        return
    }
    #expect(direction == .vertical)
    #expect(ratio == 0.62)
    #expect(inner == .horizontal)
}
