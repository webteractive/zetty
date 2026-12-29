import Foundation
import Testing
@testable import ZettyCore

/// The Swift copy of the project key (the core's `canonical_key` has the
/// same rule), kept for the workspace model's lookups until slice 3.
struct CanonicalPathTests {
    @Test func canonicalKeyNormalizesPaths() {
        let home = NSHomeDirectory()
        #expect(CanonicalPath.canonicalKey("~/AI/zetty") == "\(home)/AI/zetty")
        // Trailing slash and dot-segments normalize; Foundation does NOT
        // unify /tmp with /private/tmp here, and rootPaths come from
        // consistent sources (panel/CLI absolute paths), never mixed aliases.
        #expect(CanonicalPath.canonicalKey("/tmp/x/") == "/tmp/x")
        #expect(CanonicalPath.canonicalKey("/a/b/../c") == "/a/c")
    }

    @Test func homeSettingsKeyIsSentinelNotPath() {
        let home = ProjectRuntime(name: "Home", rootPath: NSHomeDirectory(), isHome: true)
        #expect(home.settingsKey == CanonicalPath.homeKey)
        // A normal project at ~ keys by its path, so it never collides with Home.
        let tildeProject = ProjectRuntime(name: "dotfiles", rootPath: NSHomeDirectory())
        #expect(tildeProject.settingsKey != CanonicalPath.homeKey)
        #expect(CanonicalPath.canonicalKey(home.settingsKey) == CanonicalPath.homeKey)
    }
}
