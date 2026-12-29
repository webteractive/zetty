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
            "resolve_layout", "write_repo_layout", "approve_commands", "window_answer",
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

/// Until the cut-over renames the core's config over the Swift one, the app
/// keeps reading `AppConfig`: every field the core sends lands in its own.
@Test func aCoreConfigBecomesTheAppsConfig() throws {
    let json = #"""
    {"appearance":"dark","theme_dark":"Ember","theme_light":"Paper","editor":"Zed",
     "preserve_sessions":false,"restore_scrollback":false,"restart_recovery":false,
     "zmx_auto_migrate":false,"server_enabled":true,"server_ssh_hosts":["beam"],
     "check_updates":false,"serve_remote":true,"show_remote_machines":true,
     "show_hibernating_in_sidebar":true,"hibernate_after":7200,"hibernate_handoffs":false,
     "free_background_panes_after":600,"notify_sound":false,"notify_badge":false,
     "notify_system":false,"claude_mod":false,"claude_tools":false,"sidebar_position":"right",
     "home_path":"~/work","sessions_view":"window","tile_manager_view":"window",
     "viewer_highlight_command":"cat","viewer_max_bytes":1024,
     "file_tree":{"show_hidden":false,"respect_gitignore":true,"extra_ignores":["dist"],"width":300},
     "ghostty":[{"key":"font-size","value":"15"}],
     "key_lines":[{"key":"prefix","value":"ctrl+a"}],"tmux_passthrough":false,
     "unsupported_keys":["bogus"]}
    """#
    let core = try JSONDecoder().decode(ConfigMirror.AppConfig.self, from: Data(json.utf8))
    let expected = AppConfig(
        appearance: .dark, themeDark: "Ember", themeLight: "Paper", editor: "Zed",
        preserveSessions: false, restoreScrollback: false, restartRecovery: false,
        zmxAutoMigrate: false, serverEnabled: true, serverSSHHosts: ["beam"], checkUpdates: false,
        serveRemote: true, showRemoteMachines: true, showHibernatingInSidebar: true,
        hibernateAfter: 7200, hibernateHandoffs: false, freeBackgroundPanesAfter: 600,
        notifySound: false, notifyBadge: false, notifySystem: false, claudeMod: false,
        claudeTools: false, sidebarPosition: .right, homePath: "~/work", sessionsView: .window,
        tileManagerView: .window, viewerHighlightCommand: "cat", viewerMaxBytes: 1024,
        fileTree: FileTreeSettings(showHidden: false, respectGitignore: true, extraIgnores: ["dist"], width: 300),
        ghostty: [GhosttyDirective(key: "font-size", value: "15")],
        keybindings: KeyBindingConfiguration(lines: [KeyLine(key: "prefix", value: "ctrl+a")], passthrough: false),
        unsupportedKeys: ["bogus"])
    #expect(AppConfig(core) == expected)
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
