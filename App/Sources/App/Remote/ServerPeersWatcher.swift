import Foundation
import ZettyCore
import ZettyServer

/// Other machines' Zetty servers as sidebar machines (7n), while
/// `zetty-server` and `zetty-remote-machines` are both on: every 10 s, off
/// the main thread, it asks this Mac's server for its peers and every
/// admitted, online server peer for its status at once (each dialled
/// through this Mac's server, which checks who it is). A missed poll does
/// not take a server offline (`ServerPeerTracker`). `onChange` runs on main.
final class ServerPeersWatcher {
    private static let timeout: TimeInterval = 5

    private let poller: ServerPoller<[RemoteMachine]>

    init(onChange: @escaping ([RemoteMachine]) -> Void) {
        let state = TrackerBox()
        poller = ServerPoller(
            interval: 10, empty: [],
            // A poll that only moves "last seen" is not news: the sidebar
            // would redraw every 10 s.
            same: { Self.seenless($0) == Self.seenless($1) },
            poll: { socket in state.poll(socket: socket) },
            onChange: onChange)
    }

    /// Watches the server at `socket`, or stops (and empties the list at
    /// once) on nil. Main thread.
    func apply(socket: String?) {
        poller.apply(socket: socket)
    }

    private static func seenless(_ list: [RemoteMachine]) -> [RemoteMachine] {
        list.map { var m = $0; m.lastSeen = nil; return m }
    }

    /// The tracker, touched only on the poller's queue (one poll at a time).
    private final class TrackerBox: @unchecked Sendable {
        private var tracker = ServerPeerTracker()
        private var socket: String?

        func poll(socket: String) -> [RemoteMachine]? {
            if socket != self.socket {
                self.socket = socket
                tracker = ServerPeerTracker()
            }
            // Unreadable (this Mac's server restarting): no change.
            guard let peers = try? ServerPeers.list(socket: socket, timeout: ServerPeersWatcher.timeout) else {
                return nil
            }
            let servers = peers.filter { ServerPeerMachines.isServer(name: $0.name) }
            let reachable = servers.filter { $0.admitted && $0.online }.map(\.name)
            let found = ServerPeers.statuses(of: reachable) {
                ServerPeers.ask(socket: socket, peer: $0, timeout: ServerPeersWatcher.timeout)
            }
            let now = Date()
            return tracker.update(servers.map { peer in
                var status: [String: Any]?
                var theirs: Int?
                switch found[peer.name] {
                case .status(let s): status = s
                case .needsUpdate(let t): theirs = t
                case .unreachable, nil: break
                }
                return ServerPeerMachines.machine(peer: peer.name, online: peer.online, admitted: peer.admitted,
                                                  refusal: peer.refusal, status: status, theirs: theirs, now: now)
            })
        }
    }
}
