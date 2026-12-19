import Foundation

/// Other machines' Zetty servers, as the sidebar's remote machines (7n):
/// each peer this Mac's server lists (`Peers`) becomes a `RemoteMachine`
/// keyed `server:<peer name>`, apart from any app device of the same Mac,
/// fed by the peer's `GetStatus` (the app's `StatusSnapshot`).
public enum ServerPeerMachines {
    private static let prefix = "server:"

    /// `status` is the peer's `GetStatus` answer (`status`), nil when it
    /// could not be read; `refusal` is the server's words for a peer it
    /// does not admit.
    public static func machine(peer: String, online: Bool, admitted: Bool, refusal: String?,
                               status: [String: Any]?, now: Date) -> RemoteMachine {
        let workspace = status.flatMap(snapshot)
        let state: RemoteMachine.State = if !admitted {
            .refused(refusal ?? "\(peer) is not admitted")
        } else if online, workspace != nil {
            .online
        } else {
            .offline
        }
        // `address` is what a relay dials while the feed is live: for a
        // server, the peer's name (this Mac's server dials it).
        return RemoteMachine(stableID: prefix + peer, name: peer, state: state,
                             lastSeen: state == .online ? now : nil, workspace: workspace,
                             address: state == .online ? peer : nil)
    }

    /// Whether a tailnet device is a Zetty server (`zetty-<machine>-server`)
    /// rather than a Mac's app device (`zetty-<mac>`), which speaks Other
    /// Macs' protocol on the same port.
    public static func isServer(name: String) -> Bool {
        name.hasPrefix("zetty-") && name.hasSuffix("-server") && name.count > "zetty--server".count
    }

    /// The peer a server machine names; nil for an app's own device.
    public static func peer(of machine: RemoteMachine) -> String? {
        machine.stableID.hasPrefix(prefix) ? String(machine.stableID.dropFirst(prefix.count)) : nil
    }

    private static func snapshot(_ status: [String: Any]) -> StatusSnapshot? {
        guard let data = try? JSONSerialization.data(withJSONObject: status) else { return nil }
        return try? JSONDecoder().decode(StatusSnapshot.self, from: data)
    }
}
