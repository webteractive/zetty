import Foundation

/// How a pane's terminal is fed.
public enum PaneBackend: Equatable, Sendable {
    /// A session on Zetty's own server, over host-managed IO.
    case server
    /// `zmx attach` (preserve-sessions).
    case zmx
    /// A plain shell, gone when the pane closes.
    case plain
}

/// Panes on Zetty's own server (zetty-server.md, "Server panes").
public enum ServerPanes {
    /// The pane's server session: `p-` and the first 12 hex digits of its id,
    /// the name the server's own import gives it (`app_format.rs`), so a
    /// later switch of the project adopts the running session.
    public static func sessionName(for id: UUID) -> String {
        let hex = id.uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        return "p-" + hex.prefix(12)
    }

    /// Which path a pane spawns on. A pane already on the server stays there
    /// even with the setting off (never silently a zmx pane); one whose zmx
    /// session is alive stays on zmx; otherwise an opted-in project's pane
    /// starts on the server while `zetty-server` is on.
    public static func backend(
        onServer: Bool, projectWantsServer: Bool, serverEnabled: Bool,
        zmxSessionLive: Bool, preserve: Bool
    ) -> PaneBackend {
        if onServer { return .server }
        if serverEnabled, projectWantsServer, !zmxSessionLive { return .server }
        return preserve ? .zmx : .plain
    }

    /// The server's socket: `ZETTY_SERVER_DIR`'s, else zettyd's default
    /// (`/tmp/zetty-<uid>`, `dirs.rs`).
    public static func socketPath(serverDir: String?, uid: UInt32) -> String {
        if let serverDir, !serverDir.isEmpty { return serverDir + "/zettyd.sock" }
        return "/tmp/zetty-\(uid)/zettyd.sock"
    }

    /// A server pane's environment: the surface's own, plus what libghostty
    /// gives a pane it spawns itself, since the server's holder spawns this
    /// one: the app's terminfo (`TERM=xterm-ghostty`) and, for zsh, Ghostty's
    /// shell integration (OSC 7 cwd, titles, the `ssh` wrapper).
    public static func environment(
        surface: [String: String], app: [String: String], shell: String, features: [String]
    ) -> [String: String] {
        var env = surface
        for key in ["TERMINFO_DIRS", "GHOSTTY_RESOURCES_DIR"] {
            if let value = app[key], !value.isEmpty { env[key] = value }
        }
        env["GHOSTTY_SHELL_FEATURES"] = (["cursor", "title"] + features).joined(separator: ",")
        if (shell as NSString).lastPathComponent == "zsh", let resources = app["GHOSTTY_RESOURCES_DIR"] {
            env["ZDOTDIR"] = resources + "/shell-integration/zsh"
            if let user = app["ZDOTDIR"], !user.isEmpty { env["GHOSTTY_ZSH_ZDOTDIR"] = user }
        }
        return env
    }

    /// Server sessions the app may end at launch: named like a pane's
    /// (`p-…`), owned by no app surface and no pane of the server's own
    /// workspace (a project the server owns).
    public static func orphans(serverSessions: [String], workspaceSessions: Set<String>, appSurfaces: [UUID]) -> [String] {
        let owned = Set(appSurfaces.map(sessionName(for:)))
        return serverSessions.filter {
            $0.hasPrefix("p-") && !owned.contains($0) && !workspaceSessions.contains($0)
        }
    }

    /// The server sessions alive right now, read from the holders' own
    /// files beside the socket (`holders/<name>.json` naming a running
    /// holder, and its socket present: zettyd's `registry.rs` rule). Local
    /// and quick, with no server call, so launch can ask it on main.
    public static func liveSessions(socket: String) -> Set<String> {
        let holders = (socket as NSString).deletingLastPathComponent + "/holders"
        let names = (try? FileManager.default.contentsOfDirectory(atPath: holders)) ?? []
        var live = Set<String>()
        for file in names where file.hasSuffix(".json") {
            let name = String(file.dropLast(5))
            guard FileManager.default.fileExists(atPath: "\(holders)/\(name).sock"),
                  let data = FileManager.default.contents(atPath: "\(holders)/\(file)"),
                  let info = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let pid = (info["holder_pid"] as? NSNumber)?.int32Value, pid > 0,
                  kill(pid, 0) == 0 || errno == EPERM
            else { continue }
            live.insert(name)
        }
        return live
    }

    /// Recovery's resumes minus those for server panes whose session is
    /// still alive: their agent never stopped, and a resume typed into it
    /// lands in its prompt.
    public static func resumes(_ resumes: [UUID: String], serverPanes: Set<UUID>, live: Set<String>) -> [UUID: String] {
        resumes.filter { !serverPanes.contains($0.key) || !live.contains(sessionName(for: $0.key)) }
    }

    /// The server panes among `among` whose zmx-shaped names (`zetty-<8 hex>`,
    /// as hibernation's teardown plan carries them) are in `names`.
    public static func panes(named names: [String], among: Set<UUID>) -> [UUID] {
        let wanted = Set(names)
        return among.filter { wanted.contains(SessionPersistence.sessionName(for: $0)) }
    }
}
