import Foundation
import Testing
@testable import ZettyCore

/// The config core's JSON, as the Rust side's samples write it
/// (`Server/crates/zetty-config/samples`): every message decodes into its
/// Swift type and encodes back the same.
@Suite struct ConfigBridgeTests {
    static let samples = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .appendingPathComponent("../../Server/crates/zetty-config/samples")
        .standardizedFileURL

    static let variants: [String: [String]] = [
        "config-request": [
            "describe", "report_config", "resolve_project", "report_project", "plan_project_edit",
            "home_path_value", "capture_layout", "sanitize_env", "ghostty_lines", "load_config",
            "plan_config_edit",
            "commit_config", "set_values", "load_project_settings", "save_project_settings",
            "resolve_layout", "resolve_template", "write_repo_layout", "approve_commands",
            "window_answer",
        ],
        "config-reply": [
            "descriptors", "report", "resolved_project", "project_planned", "home_path", "layout",
            "env", "ghostty_lines", "config", "config_planned", "refused", "stale", "project_settings",
            "layout_resolved", "approval", "done", "error",
        ],
        "config-event": ["config_changed"],
        "window-request": ["trust_commands"],
        "window-answer": ["trust"],
    ]

    @Test func everyConfigVariantHasASample() throws {
        let have = try FileManager.default.contentsOfDirectory(atPath: Self.samples.path)
            .filter { $0.hasSuffix(".json") }.sorted()
        let want = Self.variants.flatMap { kind, vs in vs.map { "\(kind)-\($0).json" } }.sorted()
        #expect(have == want)
    }

    /// The JSON with every `null` member left out: Swift writes an absent
    /// optional as no member, and serde reads a missing `Option` as `None`.
    private func normalized(_ data: Data) throws -> NSObject? {
        func strip(_ v: Any) -> Any {
            if let d = v as? [String: Any] {
                return d.filter { !($0.value is NSNull) }.mapValues(strip)
            }
            if let a = v as? [Any] { return a.map(strip) }
            return v
        }
        return strip(try JSONSerialization.jsonObject(with: data, options: .fragmentsAllowed)) as? NSObject
    }

    /// Decoded as `T`, encoded back, and the same JSON.
    private func roundTrips<T: Codable>(_: T.Type, _ kind: String) throws {
        for v in Self.variants[kind] ?? [] {
            let data = try Data(contentsOf: Self.samples.appendingPathComponent("\(kind)-\(v).json"))
            let decoded = try JSONDecoder().decode(T.self, from: data)
            let again = try JSONEncoder().encode(decoded)
            let a = try normalized(data)
            let b = try normalized(again)
            #expect(a != nil && a == b, "\(kind)-\(v): \(String(decoding: again, as: UTF8.self))")
        }
    }

    @Test func everyConfigSampleDecodesAndReencodes() throws {
        try roundTrips(ConfigRequest.self, "config-request")
        try roundTrips(ConfigReply.self, "config-reply")
        try roundTrips(ConfigEvent.self, "config-event")
        try roundTrips(WindowRequest.self, "window-request")
        try roundTrips(WindowAnswer.self, "window-answer")
    }

    /// The eight pure requests, as the core's `is_pure` names them.
    @Test func thePureRequestsAreTheCoresPureOnes() throws {
        var pure: [String] = []
        for v in Self.variants["config-request"] ?? [] {
            let data = try Data(contentsOf: Self.samples.appendingPathComponent("config-request-\(v).json"))
            if try JSONDecoder().decode(ConfigRequest.self, from: data).isPure { pure.append(v) }
        }
        #expect(pure.sorted() == ConfigRequest.pureTypes.sorted())
        #expect(pure.sorted() == [
            "capture_layout", "describe", "ghostty_lines", "home_path_value", "plan_project_edit",
            "report_config", "report_project", "resolve_project", "sanitize_env",
        ])
    }

    /// The snapshot's config builds the key layer from its lines.
    @Test func aSnapshotCarriesItsKeyLayer() throws {
        let data = try Data(contentsOf: Self.samples.appendingPathComponent("config-reply-config.json"))
        guard case .config(let snapshot) = try JSONDecoder().decode(ConfigReply.self, from: data) else {
            Issue.record("not a config reply")
            return
        }
        #expect(snapshot.config.keybindings == KeyBindingConfiguration(
            lines: snapshot.config.keyLines, passthrough: snapshot.config.tmuxPassthrough))
        #expect(snapshot.config.hibernateAfter == 900)
    }
}

/// The panes' Ghostty lines are the core's list as sent: Zetty's two
/// defaults first, so the user's lines after them win.
@Test func theDirectiveListIsWhatTheCoreReturned() throws {
    let data = try Data(contentsOf: ConfigBridgeTests.samples.appendingPathComponent("config-reply-config.json"))
    guard case .config(let snapshot) = try JSONDecoder().decode(ConfigReply.self, from: data) else {
        Issue.record("not a config reply")
        return
    }
    #expect(Array(snapshot.derived.ghosttyDirectives.prefix(2)) == [
        GhosttyDirective(key: "shell-integration", value: "zsh"),
        GhosttyDirective(key: "shell-integration-features", value: "ssh-env,ssh-terminfo"),
    ])
}
