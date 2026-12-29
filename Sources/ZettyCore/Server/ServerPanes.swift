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

    /// Whether `name` is a server session's (`sessionName(for:)`'s shape),
    /// not a zmx one's.
    public static func isSessionName(_ name: String) -> Bool {
        guard name.hasPrefix("p-") else { return false }
        let hex = name.dropFirst(2)
        return hex.count == 12 && hex.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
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

    /// A server pane's launch that first prints the screen the pane was
    /// moved from (`zetty migrate`): the file at `snapshotPath` (sanitized
    /// when it was captured, owner-only), deleted once read, then the faint
    /// `serverMovedDivider`, then the pane's own command in its place. A
    /// missing file prints nothing and the command still runs. Paths and
    /// arguments are passed as positional parameters, never into the script.
    public static func replaying(_ launch: (command: [String], env: [String: String]),
                                 snapshotPath: String) -> (command: [String], env: [String: String]) {
        let script = "cat -- \"$1\" 2>/dev/null; rm -f -- \"$1\"; "
            + "printf '\\033[2m%s\\033[0m\\n' \"$2\"; shift 2; exec \"$@\""
        return (["/bin/sh", "-c", script, "zetty-moved", snapshotPath, SessionPersistence.serverMovedDivider]
            + launch.command, launch.env)
    }

    /// The server's socket: `ZETTY_SERVER_DIR`'s, else zettyd's default
    /// (`/tmp/zetty-<uid>`, `dirs.rs`).
    public static func socketPath(serverDir: String?, uid: UInt32) -> String {
        if let serverDir, !serverDir.isEmpty { return serverDir + "/zettyd.sock" }
        return "/tmp/zetty-\(uid)/zettyd.sock"
    }

    /// Ghostty's shell-integration features and their defaults
    /// (`Config.ShellIntegrationFeatures`), sorted as it writes them.
    private static let shellFeatureDefaults: [(name: String, on: Bool)] = [
        ("cursor", true), ("path", true), ("ssh-env", false),
        ("ssh-terminfo", false), ("sudo", false), ("title", true),
    ]

    /// `GHOSTTY_SHELL_FEATURES` as libghostty sets it for a pane it spawns
    /// (`shell_integration.setupFeatures`): the enabled features, sorted,
    /// `cursor` with `:blink` or `:steady`. `config` is the effective
    /// `shell-integration-features` (`no-` turns one off; `true`/`false` all;
    /// a value Ghostty refuses keeps the defaults), `cursorBlink` the
    /// `cursor-style-blink` setting (unset blinks).
    public static func shellFeatures(config: String?, cursorBlink: Bool?) -> String {
        var on = Dictionary(uniqueKeysWithValues: shellFeatureDefaults.map { ($0.name, $0.on) })
        if let config {
            let value = config.trimmingCharacters(in: .whitespaces)
            if ["1", "t", "T", "true"].contains(value) {
                on.keys.forEach { on[$0] = true }
            } else if ["0", "f", "F", "false"].contains(value) {
                on.keys.forEach { on[$0] = false }
            } else {
                var parsed = on
                for part in value.split(separator: ",", omittingEmptySubsequences: false) {
                    let token = part.trimmingCharacters(in: .whitespaces)
                    let (name, enabled) = token.hasPrefix("no-") ? (String(token.dropFirst(3)), false) : (token, true)
                    guard parsed[name] != nil else { parsed = on; break }
                    parsed[name] = enabled
                }
                on = parsed
            }
        }
        return shellFeatureDefaults.compactMap { feature in
            guard on[feature.name] == true else { return nil }
            return feature.name == "cursor" ? "cursor:" + (cursorBlink ?? true ? "blink" : "steady") : feature.name
        }.joined(separator: ",")
    }

    /// A server pane's program and environment: the app's login shell, with
    /// the surface's own variables plus what libghostty gives a pane it
    /// spawns itself, since the server's holder spawns this one: the app's
    /// terminfo (`TERM=xterm-ghostty`) and Ghostty's shell integration (OSC 7
    /// cwd, titles, the `ssh` wrapper) for zsh, bash, fish, elvish and
    /// nushell, set up as Ghostty's `shell_integration.zig` does: skipped
    /// when its files are missing (`exists`), and the user's own startup
    /// variables read from the pane's variables first, then the app's.
    /// `integration` false is the config's `shell-integration = none`;
    /// `features` is `shellFeatures`'s; `isDarwin` says whether `/bin/bash`
    /// is Apple's, which cannot be injected.
    public static func launch(
        surface: [String: String], app: [String: String], shell: String,
        integration: Bool, features: String, isDarwin: Bool,
        exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }
    ) -> (command: [String], env: [String: String]) {
        var env = surface
        for key in ["TERMINFO_DIRS", "GHOSTTY_RESOURCES_DIR"] {
            if let value = app[key], !value.isEmpty { env[key] = value }
        }
        env["GHOSTTY_SHELL_FEATURES"] = features
        let plain = [shell, "-l"]
        guard integration, let resources = app["GHOSTTY_RESOURCES_DIR"], !resources.isEmpty else {
            return (plain, env)
        }
        // What the shell would start with: the pane's own value, else the app's.
        func user(_ key: String) -> String? {
            (surface[key] ?? app[key]).flatMap { $0.isEmpty ? nil : $0 }
        }
        let integrationDir = resources + "/shell-integration"
        // fish, elvish and nushell load it from the data dirs.
        func dataDirs() -> Bool {
            guard exists(integrationDir) else { return false }
            env["GHOSTTY_SHELL_INTEGRATION_XDG_DIR"] = integrationDir
            env["XDG_DATA_DIRS"] = integrationDir + ":" + (user("XDG_DATA_DIRS") ?? "/usr/local/share:/usr/share")
            return true
        }
        switch (shell as NSString).lastPathComponent {
        case "zsh":
            guard exists(integrationDir + "/zsh") else { return (plain, env) }
            env["ZDOTDIR"] = integrationDir + "/zsh"
            if let own = user("ZDOTDIR") { env["GHOSTTY_ZSH_ZDOTDIR"] = own }
            return (plain, env)
        case "bash":
            // Apple's bash 3.2 has the ENV startup path patched out.
            if isDarwin, shell == "/bin/bash" { return (plain, env) }
            let script = integrationDir + "/bash/ghostty.bash"
            guard exists(script) else { return (plain, env) }
            if let own = user("ENV") { env["GHOSTTY_BASH_ENV"] = own }
            env["ENV"] = script
            env["GHOSTTY_BASH_INJECT"] = "1"
            // POSIX mode keeps history in ~/.sh_history; point it back.
            if user("HISTFILE") == nil, let home = user("HOME") {
                env["HISTFILE"] = home + "/.bash_history"
                env["GHOSTTY_BASH_UNEXPORT_HISTFILE"] = "1"
            }
            return ([shell, "--posix", "-l"], env)
        case "fish", "elvish":
            _ = dataDirs()
            return (plain, env)
        case "nu":
            guard dataDirs() else { return (plain, env) }
            return ([shell, "--execute", "use ghostty *", "-l"], env)
        default:
            return (plain, env)
        }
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

    /// A hibernated project's panes whose session still runs: in zmx's
    /// listing (`zetty-…` names) or on the server (`p-…`, a live holder).
    /// `onServer` are the latter, which go back on the server route before
    /// their teardown so it ends them through the server.
    public static func leftovers(panes: [UUID], zmxListed: Set<String>,
                                 serverLive: Set<String>) -> (alive: [UUID], onServer: [UUID]) {
        let onServer = panes.filter { serverLive.contains(sessionName(for: $0)) }
        let alive = panes.filter {
            zmxListed.contains(SessionPersistence.sessionName(for: $0)) || onServer.contains($0)
        }
        return (alive, onServer)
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

    /// The panes in the workspace before this run decided anything about the
    /// server: each keeps the path it had (its zmx session or a plain shell).
    /// A pane the zmx migration replaces in place counts as the one it
    /// replaced, so it stays on zmx with the snapshot its move took.
    public struct ExistingPanes: Sendable {
        private var ids: Set<UUID>

        public init(_ ids: Set<UUID>) { self.ids = ids }

        public mutating func replaced(_ old: UUID, by new: UUID) {
            if ids.contains(old) { ids.insert(new) }
        }

        public func contains(_ id: UUID) -> Bool { ids.contains(id) }

        /// Panes put away (a switched project hibernating): they come back
        /// as new panes, on the server.
        public mutating func forget(_ gone: [UUID]) { ids.subtract(gone) }
    }

    /// Whether a switched project's pane that is not on the server is in
    /// zmx (`backend`'s rule): there since launch, opened off the server in
    /// this run (`startedOffServer`: it keeps that path when Server Panes is
    /// turned on later, as switching over does), or to start while the
    /// project's Server Panes is unticked. (Its binary still decides, and an
    /// unpreserved project has none.)
    public static func inZmx(_ id: UUID, existing: ExistingPanes,
                             startedOffServer: Set<UUID> = [], newPanesOnServer: Bool) -> Bool {
        existing.contains(id) || startedOffServer.contains(id) || !newPanesOnServer
    }

    /// Where each pane of a switched project lives, for `ImportProject` and
    /// `ReplaceProject`'s `elsewhere` (keys are the surface UUIDs as the app
    /// writes them). A server pane is the server's own and is left out; a
    /// preserving project's pane in zmx (`zmx` answers its binary) stays
    /// there; any other pane is the app's, so the server starts nothing for it.
    /// So is a server pane with no holder yet (`held` false: not opened
    /// since it was made), which the app opens with its own command and
    /// environment, not the server's shell. Not while `wokenByServer`: a
    /// hibernated project whose hibernation zettyd runs has no holders
    /// because zettyd put it away (clearing its marks), and zettyd's wake
    /// starts every pane and types each agent back in.
    public static func elsewhere(of project: Project, zmx: (UUID) -> String?,
                                 held: (UUID) -> Bool = { _ in true },
                                 wokenByServer: Bool = false) -> [String: [String: String]] {
        var marks: [String: [String: String]] = [:]
        for surface in project.sessions.flatMap(\.tabs).flatMap(\.layout.surfaces) {
            if surface.onServer {
                if !wokenByServer, !held(surface.id) { marks[surface.id.uuidString] = ["kind": "app"] }
                continue
            }
            if project.preserveSessions, let binary = zmx(surface.id) {
                marks[surface.id.uuidString] = ["kind": "zmx", "binary": binary,
                                                "session": SessionPersistence.sessionName(for: surface.id)]
            } else {
                marks[surface.id.uuidString] = ["kind": "app"]
            }
        }
        return marks
    }

    /// A switched project's panes the server rebuilt while their zmx
    /// sessions were gone (a reboot): the app attaches them on the server
    /// rather than start a zmx session beside each. Nothing without a launch
    /// scan of zmx (`zmxLive` nil), when a live session cannot be told apart.
    public static func adoptedAfterRestart(_ surfaces: [Surface], zmxLive: Set<String>?,
                                           serverLive: Set<String>) -> [UUID] {
        guard let zmxLive else { return [] }
        return surfaces.filter {
            !$0.onServer && !zmxLive.contains(SessionPersistence.sessionName(for: $0.id))
                && serverLive.contains(sessionName(for: $0.id))
        }.map(\.id)
    }
}
