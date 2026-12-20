import Foundation

/// Settings' line for the server's own Tailscale device (7m): what it says
/// and which button it offers, from the server's `TailnetInfo` state (nil:
/// the server did not answer).
public enum ServerTailnetLine {
    public enum Button: Equatable, Sendable {
        case signIn, signOut
    }

    /// `authURL`: the sign-in page, while one is under way. Tailscale says
    /// `NeedsLogin` after a sign-out too, with no page: that is signed out.
    /// `problem`: why the node last failed to start (an unreadable saved
    /// sign-in); the view shows it after the line.
    /// `failure`: what a Sign In… or Sign Out that failed said; it stays on
    /// the line through later polls until the device is on Tailscale.
    public static func text(state: String?, name: String?, address: String?, authURL: String?,
                            problem: String? = nil, failure: String? = nil) -> String {
        if let failure, state != "Running" { return failure }
        switch state {
        case nil: return "The server is not running"
        case "Off" where failed(problem): return "Could not start"
        case "Off", "Stopped": return "Not signed in"
        case "NeedsLogin": return authURL == nil ? "Not signed in" : "Waiting for you to sign in, in your browser"
        case "NeedsMachineAuth": return "Waiting for your tailnet's admin to approve this device"
        case "Starting": return "Starting…"
        case "Running":
            guard let name else { return "On Tailscale" }
            return address.map { "On Tailscale as \(name) (\($0))" } ?? "On Tailscale as \(name)"
        case let other?: return other
        }
    }

    /// A node that failed to start offers Sign Out: signing in again would
    /// trip on the same saved sign-in, and signing out forgets it. So does
    /// one waiting for the tailnet's admin: signed in already, it can only
    /// give up.
    public static func button(state: String?, problem: String? = nil) -> Button? {
        switch state {
        case nil, "Starting": return nil
        case "Running", "NeedsMachineAuth": return .signOut
        case "Off" where failed(problem): return .signOut
        default: return .signIn
        }
    }

    private static func failed(_ problem: String?) -> Bool {
        !(problem ?? "").isEmpty
    }
}
