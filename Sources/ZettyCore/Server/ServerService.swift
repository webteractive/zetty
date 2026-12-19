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
        return installedBin == nil ? .none : .uninstall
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
}
