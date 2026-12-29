import Foundation

/// What the app does about the bundled server's LaunchAgent
/// (`zetty-server`, zetty-server.md).
public enum ServerServiceAction: Equatable, Sendable {
    case none
    case install
    case uninstall
    /// A new supervisor on the installed binary; the holders stay.
    case restart
}

/// What the app does about a LaunchAgent that already runs this app's
/// helpers (`ServerService.upkeep`).
public enum ServerUpkeep: Equatable, Sendable {
    case none
    /// Loaded again: its plist is on disk, its job is not.
    case install
    /// A new supervisor on the installed binary; the holders stay.
    case restart
}

/// What the running server said about its build.
public enum RunningServerVersion: Equatable, Sendable {
    /// No answer (not started yet, stopped by hand): launchd's to start.
    case unreachable
    /// Answered, but too old to know `GetVersion`, or refused the hello
    /// for its protocol (one the update dropped): restarted onto the
    /// bundled build.
    case tooOld
    /// Answered `GetVersion` with another error: left alone.
    case failed
    case build(String)

    /// A server that answered `GetVersion` with an error: only one that
    /// does not know the request (`unsupported`) is too old. Any other
    /// would restart the server at every launch for nothing.
    public init(errorCode: String?) {
        self = errorCode == "unsupported" ? .tooOld : .failed
    }
}

public enum ServerService {
    /// `zettyd serving`'s arguments: what this Mac serves its tailnet peers
    /// (the server protocol with `zetty-server`, Other Macs callers with
    /// `zetty-serve`), written where zettyd reads it at its start.
    public static func servingArguments(server: Bool, app: Bool) -> [String] {
        ["serving", "--server", server ? "on" : "off", "--app", app ? "on" : "off"]
    }

    /// `zettyd setup`'s arguments, or none: the agents in the panes zettyd
    /// starts itself (a wake, a reboot, a move) report back through its
    /// hooks, Codex's notify and the mod, so it is on while server panes
    /// are (`zetty-server`), and taken out once they are off, where the
    /// service was ever touched (`serviceTouched`); a Mac that never ran
    /// the server gets nothing written.
    public static func setupArguments(serverPanes: Bool, serviceTouched: Bool) -> [String]? {
        if serverPanes { return ["setup"] }
        return serviceTouched ? ["setup", "--off"] : nil
    }

    /// Installs when the setting is on and the LaunchAgent is missing or
    /// runs another copy's helpers (the app moved, or an older install);
    /// removes it when the setting is off; otherwise leaves it alone, so a
    /// launch with the setting off and nothing installed runs nothing.
    public static func action(enabled: Bool, installedBin: String?, bundledBin: String) -> ServerServiceAction {
        if enabled {
            return installedBin == bundledBin ? .none : .install
        }
        // Only a unit that runs an app's helpers is the app's to remove: one
        // installed by hand (`zettyd service install`) stays.
        guard let installedBin, installedBin.hasSuffix(".app/Contents/Helpers") else { return .none }
        return .uninstall
    }

    /// The folder whose `zettyd` a LaunchAgent written by
    /// `zettyd service install` runs, or nil when `plist` is not one.
    public static func installedBin(plist: String) -> String? {
        guard let object = try? PropertyListSerialization.propertyList(from: Data(plist.utf8), format: nil),
              let dict = object as? [String: Any],
              let args = dict["ProgramArguments"] as? [String],
              let daemon = args.first
        else { return nil }
        return (daemon as NSString).deletingLastPathComponent
    }

    /// The real server's launchd label.
    public static let defaultLabel = "co.webteractive.zetty.server"

    /// Which server this app copy installs. `ZETTY_SERVICE_LABEL` names it
    /// outright (with `ZETTY_SERVER_DIR` / `ZETTY_STATE_DIR` as given). Run
    /// under another home than the account's (the isolated test app's
    /// `CFFIXED_USER_HOME`), it gets a label and folders of its own derived
    /// from that home, so it can never replace the real server, whose unit a
    /// LaunchAgent would otherwise share by label. `environment` holds what
    /// zettyd needs on top of the app's own (pinned into the unit). Under
    /// another home it includes `ZETTY_APP_HOME`: launchd starts zettyd with
    /// the account's `HOME`, and the app files it reads (handoffs,
    /// `agent-accounts.json`) are this copy's.
    public static func identity(home: String, accountHome: String, environment: [String: String]) -> ServerServiceIdentity {
        let keys = ["ZETTY_SERVER_DIR", "ZETTY_STATE_DIR"]
        if let label = environment["ZETTY_SERVICE_LABEL"], !label.isEmpty {
            var env = environment.filter { keys.contains($0.key) && !$0.value.isEmpty }
            env["ZETTY_SERVICE_LABEL"] = label
            if home != accountHome { env.merge(movedHome(home)) { _, moved in moved } }
            return ServerServiceIdentity(label: label, environment: env)
        }
        if home == accountHome {
            return ServerServiceIdentity(label: defaultLabel, environment: [:])
        }
        let label = defaultLabel + ".home-" + fnv1a(home)
        return ServerServiceIdentity(label: label, environment: [
            "ZETTY_SERVICE_LABEL": label,
            // Short: the socket path must fit sun_path.
            "ZETTY_SERVER_DIR": home + "/zs",
            "ZETTY_STATE_DIR": home + "/zs-state",
        ].merging(movedHome(home)) { _, moved in moved })
    }

    /// What a zettyd started with the account's HOME needs to read a moved
    /// home's files: the app files under it, its config file and the app's
    /// support folder (where the app's own `NSHomeDirectory()` puts them).
    private static func movedHome(_ home: String) -> [String: String] {
        [
            "ZETTY_APP_HOME": home,
            "ZETTY_CONFIG_FILE": home + "/.config/zetty/config",
            "ZETTY_APP_SUPPORT_DIR": ZettyPaths.applicationSupportDirectory(home: home).path,
        ]
    }

    /// 32-bit FNV-1a, as 8 hex digits: stable across launches, unlike
    /// `hashValue`.
    private static func fnv1a(_ s: String) -> String {
        var hash: UInt32 = 0x811c_9dc5
        for byte in s.utf8 {
            hash ^= UInt32(byte)
            hash = hash &* 0x0100_0193
        }
        return String(format: "%08x", hash)
    }

    /// With the LaunchAgent already running this app's helpers: a plist on
    /// disk whose job is not loaded is installed again, and a server whose
    /// build is not the bundled one (an update replaced the binary under a
    /// running supervisor) is restarted, only while the job itself runs:
    /// another zettyd on the socket (run by hand) is not the job's to fix.
    /// Anything unknown is left alone. The endings read are zettyd's
    /// `service status` words, pinned on its side by
    /// `status_ends_with_the_words_the_app_reads`.
    public static func upkeep(status: String, running: RunningServerVersion, bundled: String?) -> ServerUpkeep {
        if status.hasSuffix("not loaded") { return .install }
        guard status.hasSuffix(", running") else { return .none }
        switch running {
        case .unreachable, .failed: return .none
        case .tooOld: return .restart
        case .build(let build):
            guard let bundled else { return .none }
            return build == bundled ? .none : .restart
        }
    }

    /// The build in `zettyd --version`'s output (`zettyd <build>`).
    public static func bundledVersion(fromVersionOutput output: String) -> String? {
        let line = output.split(separator: "\n").first.map(String.init) ?? ""
        guard line.hasPrefix("zettyd ") else { return nil }
        let build = line.dropFirst("zettyd ".count).trimmingCharacters(in: .whitespaces)
        return build.isEmpty ? nil : build
    }
}

/// The label the bundled server is installed under, and the variables
/// zettyd is run with for it.
public struct ServerServiceIdentity: Equatable, Sendable {
    public let label: String
    public let environment: [String: String]
}
