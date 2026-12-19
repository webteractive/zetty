import Foundation

/// Other machines' Zetty servers, as the sidebar's remote machines (7n):
/// each peer this Mac's server lists (`Peers`) becomes a `RemoteMachine`
/// keyed `server:<peer name>`, apart from any app device of the same Mac,
/// fed by the peer's `GetStatus` (the app's `StatusSnapshot`).
public enum ServerPeerMachines {
    private static let prefix = "server:"

    /// `status` is the peer's `GetStatus` answer (`status`), nil when it
    /// could not be read; `refusal` is the server's words for a peer it
    /// does not admit; `theirs`, the newest protocol a peer on another
    /// version speaks.
    public static func machine(peer: String, online: Bool, admitted: Bool, refusal: String?,
                               status: [String: Any]?, theirs: Int? = nil, now: Date) -> RemoteMachine {
        let workspace = status.flatMap(snapshot)
        let state: RemoteMachine.State = if !admitted {
            .refused(refusal ?? "\(peer) is not admitted")
        } else if let theirs {
            .needsUpdate(theirs: theirs)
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

/// Other servers as the sidebar shows them across polls (7n). A poll can
/// miss a healthy peer (a slow path, this Mac's server restarting), and
/// going offline closes its open view and ends the relays in it, so an
/// online server stays online through `allowedMisses` polls that miss it
/// before it shows offline (or, gone from the list, is dropped). A refusal
/// or a version mismatch shows at once.
public struct ServerPeerTracker: Sendable {
    public static let allowedMisses = 2

    private var last: [String: RemoteMachine] = [:]
    private var missed: [String: Int] = [:]

    public init() {}

    /// The machines to show after a poll; `polled` nil: the list could not
    /// be read, and nothing changes.
    public mutating func update(_ polled: [RemoteMachine]?) -> [RemoteMachine] {
        if let polled {
            var next: [String: RemoteMachine] = [:]
            for machine in polled {
                next[machine.stableID] = machine.state == .offline ? held(machine.stableID) ?? machine : release(machine)
            }
            for id in last.keys where next[id] == nil {
                if let kept = held(id) { next[id] = kept }
            }
            missed = missed.filter { next[$0.key] != nil }
            last = next
        }
        return last.values.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// The last online `id` while it has misses left, counting this one.
    private mutating func held(_ id: String) -> RemoteMachine? {
        guard let previous = last[id], previous.state == .online,
              missed[id, default: 0] < Self.allowedMisses else {
            missed[id] = nil
            return nil
        }
        missed[id, default: 0] += 1
        return previous
    }

    private mutating func release(_ machine: RemoteMachine) -> RemoteMachine {
        missed[machine.stableID] = nil
        return machine
    }
}
