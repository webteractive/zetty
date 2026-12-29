import AppKit
import ZettyCore
import ZettyGhostty
import ZettyServer

/// The app's config through the config core (zetty-config): read at launch,
/// watched by the core, and written as values or as a planned edit the app
/// checks first (Ghostty lines, key bindings) and then commits.
extension AppDelegate {
    /// The one read on main, before the window (it needs the theme): the
    /// core's snapshot, or the Swift reader while the core is not open.
    func loadConfigAtLaunch() -> AppConfig {
        guard let core = agentCore else { return configStore.load() }
        do {
            guard case .config(let snapshot) = try core.configWaiting(.loadConfig) else {
                throw ServerError(message: "the core did not answer with the config")
            }
            configSnapshot = snapshot
            return AppConfig(snapshot.config)
        } catch {
            ZettyLog.lifecycle.error("config: launch read failed: \(String(describing: error))")
            return configStore.load()
        }
    }

    /// The panes' Ghostty lines: the core's list (Zetty's defaults first,
    /// then the user's), or the same built here while the core is not open.
    var ghosttyDirectives: [GhosttyDirective] {
        configSnapshot?.derived.ghosttyDirectives ?? (Self.directivesWithoutCore + appConfig.ghostty)
    }

    /// What only the app knows for checking a value.
    func configContext() -> ConfigMirror.Context {
        ConfigMirror.Context(
            app: true,
            darkSchemes: ZColorScheme.darkSchemes.map(\.displayName),
            lightSchemes: ZColorScheme.lightSchemes.map(\.displayName),
            palette: ZTheme.projectPalette.map(\.id),
            accounts: agentAccounts.accounts.map { ConfigMirror.Account(id: $0.id, name: $0.name) },
            agentIDs: SpawnableAgent.catalog.map(\.id))
    }

    /// Saves settings the app has already applied (`appConfig` set first),
    /// e.g. the scheme switcher's pick. The core's snapshot is kept; the app
    /// is not reloaded, it already shows the change.
    func persistConfig(_ values: [(key: String, value: String)]) {
        guard let core = agentCore else { return configStore.save(appConfig) }
        let target = CoreTarget(app: self)
        let keys = values.map(\.key)
        core.config(.setValues(values: values, context: configContext())) { result in
            DispatchQueue.main.async { target.app?.keep(result, doing: "save \(keys)") }
        }
    }

    /// Saves one Ghostty line the app has already applied (a font change):
    /// planned, checked by libghostty, then committed, off main.
    func persistGhostty(key: String, value: String?) {
        guard let core = agentCore else { return configStore.save(appConfig) }
        let command = ConfigMirror.ConfigCommand(action: value == nil ? .unset : .set,
                                                 key: "ghostty.\(key)", value: value)
        let context = configContext()
        let target = CoreTarget(app: self)
        DispatchQueue.global(qos: .userInitiated).async {
            let outcome = Result { () throws(SettingRefusal) in
                try Self.planAndCommit(command, core: core, context: context, current: nil)
            }
            DispatchQueue.main.async {
                switch outcome {
                case .success(let done):
                    if let snapshot = done.snapshot {
                        target.app?.keep(.success(.config(snapshot)), doing: "save ghostty.\(key)")
                    }
                case .failure(let refusal):
                    ZettyLog.lifecycle.error("config: ghostty.\(key) not saved: \(refusal.message)")
                }
            }
        }
    }

    /// A snapshot newer than the one held is kept; a refusal is logged.
    fileprivate func keep(_ result: Result<ConfigReply, ServerError>, doing what: String) {
        switch result {
        case .success(.config(let snapshot)):
            if snapshot.seq >= (configSnapshot?.seq ?? 0) { configSnapshot = snapshot }
        case .success(.refused(let message)), .success(.error(let message)):
            ZettyLog.lifecycle.error("config: \(what) refused: \(message)")
        case .success(let other):
            ZettyLog.lifecycle.error("config: \(what) answered \(String(describing: other))")
        case .failure(let error):
            ZettyLog.lifecycle.error("config: \(what) failed: \(error.message)")
        }
    }

    /// An edit the app checks before it is written: planned against the
    /// file, its Ghostty lines put to libghostty and its key lines to the
    /// key layer, then committed; planned once more if the file changed in
    /// between. `snapshot` is nil when nothing changed (`current` equals the
    /// plan), and nothing is written. Waits for the core: never call it on
    /// main except where main already waited for its files (the socket).
    nonisolated static func planAndCommit(_ command: ConfigMirror.ConfigCommand, core: AgentCore,
                                          context: ConfigMirror.Context,
                                          current: ConfigMirror.AppConfig?)
        throws(SettingRefusal) -> (snapshot: ConfigSnapshot?, message: String) {
        func ask(_ request: ConfigRequest) throws(SettingRefusal) -> ConfigReply {
            do { return try core.configWaiting(request) } catch {
                throw SettingRefusal("the config core did not answer: \(error)")
            }
        }
        let key = command.key ?? ""
        for _ in 0..<2 {
            let planned: ConfigMirror.Planned
            let seq: UInt64
            switch try ask(.planConfigEdit(command: command, context: context)) {
            case .configPlanned(let p, let s): planned = p; seq = s
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("\(key): the config core answered \(String(describing: other))")
            }
            if let lines = planned.checks.ghostty, let issue = GhosttyConfigCheck.issue(for: lines) {
                throw SettingRefusal("\(key.isEmpty ? "ghostty" : key): Ghostty refused it: \(issue)")
            }
            if let lines = planned.checks.keyLines,
               let issue = KeyBindingConfiguration(lines: lines, passthrough: planned.config.tmuxPassthrough).issues.first {
                throw SettingRefusal("\(key): \(issue)")
            }
            if let current, current == planned.config { return (nil, planned.message) }
            switch try ask(.commitConfig(config: planned.config, seq: seq)) {
            case .config(let snapshot): return (snapshot, planned.message)
            case .stale: continue
            case .refused(let message), .error(let message): throw SettingRefusal(message)
            case let other: throw SettingRefusal("\(key): the config core answered \(String(describing: other))")
            }
        }
        throw SettingRefusal("\(key): the config file kept changing while it was saved; try again")
    }

    /// Zetty's own Ghostty lines, for a launch where the core did not open.
    static let directivesWithoutCore = [
        GhosttyDirective(key: "shell-integration", value: "zsh"),
        GhosttyDirective(key: "shell-integration-features", value: "ssh-env,ssh-terminfo"),
    ]
}

/// One value as the other side's type, through JSON: the socket's config
/// types and the core's are the same JSON until the cut-over makes them one.
func bridged<T: Encodable, U: Decodable>(_ value: T, as _: U.Type = U.self) throws -> U {
    try JSONDecoder().decode(U.self, from: JSONEncoder().encode(value))
}

/// Where the core's events go: the app and its view controller, held
/// weakly. The core opens before the view controller exists (it reads the
/// config the window needs), so `tvc` is set once there is one. Weak
/// references are safe to read from the core's threads.
final class CoreTarget: @unchecked Sendable {
    weak var app: AppDelegate?
    weak var tvc: TerminalViewController?
    init(app: AppDelegate? = nil) { self.app = app }
}
