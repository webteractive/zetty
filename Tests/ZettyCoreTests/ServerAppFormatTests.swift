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

/// What the server's export writes for that fixture (`app_format::export`;
/// `the_exported_fixture_is_what_export_writes` in zetty-model keeps the
/// file equal to it). The app's own types must read a real export, not
/// only the hand-written project.
@Test func serverExportDecodesAsAProject() throws {
    let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .appendingPathComponent("Fixtures/app-format/exported.json")
    let project = try JSONDecoder().decode(Project.self, from: Data(contentsOf: url))
    #expect(project.id.uuidString == "6F1C2A90-3B4D-4E5F-8A7B-9C0D1E2F3A4B")
    #expect(project.name == "thing")
    #expect(project.preserveSessions)
    let session = try #require(project.sessions.first)
    #expect(session.tabs.map(\.id.uuidString) == [
        "11111111-2222-4333-8444-555555555555",
        "22222222-3333-4444-8555-666666666666",
    ])
    let surfaces = session.tabs[0].layout.surfaces
    #expect(surfaces.map(\.id.uuidString) == [
        "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE",
        "BBBBBBBB-CCCC-4DDD-8EEE-FFFFFFFFFFFF",
        "CCCCCCCC-DDDD-4EEE-8FFF-000000000000",
    ])
    #expect(surfaces[0].workingDir == "/Users/me/code/thing")
    #expect(surfaces[0].currentDirectory == "/Users/me/code/thing/src")
    #expect(surfaces[0].accountID == AgentAccountSupport.defaultID)
    #expect(surfaces[1].accountID == "claude-work")
    guard case let .split(direction, ratio, _, second) = session.tabs[0].layout.root,
          case let .split(inner, _, _, _) = second else {
        Issue.record("not two splits")
        return
    }
    #expect(direction == .vertical)
    #expect(ratio == 0.62)
    #expect(inner == .horizontal)
}
