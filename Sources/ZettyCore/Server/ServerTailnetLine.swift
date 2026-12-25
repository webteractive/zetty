import Foundation

/// Settings' line, in the server's section, for this Mac's one Zetty device
/// (zettyd's, the one Other Macs signs in): what it says, from the server's
/// `TailnetInfo` state (nil: the server did not answer). Read only: the
/// device is signed in and out under Other Macs.
public enum ServerTailnetLine {
    /// `authURL`: the sign-in page, while one is under way. Tailscale says
    /// `NeedsLogin` after a sign-out too, with no page: that is signed out.
    /// `problem`: why the node last failed to start (an unreadable saved
    /// sign-in); the view shows it after the line.
    public static func text(state: String?, name: String?, address: String?, authURL: String?,
                            problem: String? = nil) -> String {
        switch state {
        case nil: return "The server is not running"
        case "Off" where !(problem ?? "").isEmpty: return "Could not start"
        case "Off", "Stopped": return signedOut
        case "NeedsLogin": return authURL == nil ? signedOut : "Waiting for you to sign in, in your browser"
        case "NeedsMachineAuth": return "Waiting for your tailnet's admin to approve this device"
        case "Starting": return "Starting…"
        case "KeychainLocked": return "Waiting for the login Keychain to be unlocked"
        case "Running":
            guard let name else { return "On Tailscale" }
            return address.map { "On Tailscale as \(name) (\($0))" } ?? "On Tailscale as \(name)"
        case let other?: return other
        }
    }

    private static let signedOut = "Not signed in; sign in under Other Macs"
}
