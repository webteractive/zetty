import Foundation
import Testing
@testable import ZettyCore

/// Every app setting the core describes has a control in Settings (⌘,), or
/// a written reason it has none; and Settings writes no key the core does
/// not describe. The descriptors are the Rust side's sample, which its own
/// test keeps current.
struct SettingsControlKeysTests {
    private func appDescriptors() throws -> [ConfigMirror.DescriptorInfo] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("../../Server/crates/zetty-config/samples/config-reply-descriptors.json")
        let reply = try JSONDecoder().decode(ConfigReply.self, from: Data(contentsOf: url))
        guard case .descriptors(let app, _) = reply else { throw CocoaError(.coderReadCorrupt) }
        return app
    }

    @Test func everyDescriptorHasASettingsControl() throws {
        let app = try appDescriptors()
        let described = Set(app.map(\.key))
        let covered = Set(SettingsControlKeys.shown).union(SettingsControlKeys.withoutControl.keys)
        #expect(described.subtracting(covered).sorted() == [])
        #expect(Set(SettingsControlKeys.shown).subtracting(described).sorted() == [])
        #expect(Set(SettingsControlKeys.shown).isDisjoint(with: SettingsControlKeys.withoutControl.keys))
    }

    /// Settings' popups list the Swift enums' cases, in order: the same
    /// choices, in the same order, as the core describes.
    @Test func thePopupsOfferTheCoresChoices() throws {
        let choices = Dictionary(uniqueKeysWithValues: try appDescriptors().map { ($0.key, $0.choices) })
        #expect(choices["appearance"] == AppearanceMode.allCases.map(\.rawValue))
        #expect(choices["sidebar-position"] == SidebarPosition.allCases.map(\.rawValue))
        #expect(choices["zetty-sessions-view"] == SessionsViewMode.allCases.map(\.rawValue))
        #expect(choices["zetty-tile-manager-view"] == SessionsViewMode.allCases.map(\.rawValue))
    }
}
