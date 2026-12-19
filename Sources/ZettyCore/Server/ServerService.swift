import Foundation

/// What the app does about the bundled server's LaunchAgent
/// (`zetty-server`, zetty-server.md).
public enum ServerServiceAction: Equatable, Sendable {
    case none
    case install
    case uninstall
}

public enum ServerService {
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
    /// zettyd needs on top of the app's own (pinned into the unit).
    public static func identity(home: String, accountHome: String, environment: [String: String]) -> ServerServiceIdentity {
        let keys = ["ZETTY_SERVER_DIR", "ZETTY_STATE_DIR"]
        if let label = environment["ZETTY_SERVICE_LABEL"], !label.isEmpty {
            var env = environment.filter { keys.contains($0.key) && !$0.value.isEmpty }
            env["ZETTY_SERVICE_LABEL"] = label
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
        ])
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
}

/// The label the bundled server is installed under, and the variables
/// zettyd is run with for it.
public struct ServerServiceIdentity: Equatable, Sendable {
    public let label: String
    public let environment: [String: String]
}
