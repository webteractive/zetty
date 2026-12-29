import Foundation
import ZettyCore
import ZettyServer

/// Other machines' Zetty servers as sidebar machines, while `zetty-server`
/// is on: every 10 s, off the main thread, it asks this Mac's server for
/// its tailnet peers (7n, with `zetty-remote-machines` on) and every
/// admitted, online server peer for its status, and each SSH server named
/// in `zetty-server-ssh-hosts` (7p) too, all at once. A peer is dialled
/// through this Mac's server, which checks who it is; an SSH server keeps
/// one connection (one ssh) between polls. A missed poll does not take a
/// server offline (`ServerPeerTracker`); a host taken off the list goes at
/// once, and one put back returns at once (`ServerPeerRows`). `onChange`
/// runs on main.
final class ServerPeersWatcher {
    private static let timeout: TimeInterval = 5

    private let state = TrackerBox()
    private var poller: ServerPoller<[RemoteMachine]>!
    private let onChange: ([RemoteMachine]) -> Void
    /// The last poll and the settings in force, so a change of settings
    /// shows at once, either way (main).
    private var rows = ServerPeerRows()

    init(onChange: @escaping ([RemoteMachine]) -> Void) {
        self.onChange = onChange
        let state = self.state
        poller = ServerPoller(
            interval: 10, empty: [],
            // A poll that only moves "last seen" is not news: the sidebar
            // would redraw every 10 s.
            same: { Self.seenless($0) == Self.seenless($1) },
            poll: { socket in state.poll(socket: socket) },
            onChange: { [weak self] machines in self?.received(machines) })
    }

    /// Watches the server at `socket` (its tailnet peers only with
    /// `tailnet`) and `sshHosts`, or stops on nil: the list empties at once
    /// and the SSH connections close. Main thread.
    func apply(socket: String?, tailnet: Bool, sshHosts: [String]) {
        let hosts = socket == nil ? [] : sshHosts
        state.set(tailnet: tailnet, sshHosts: hosts)
        poller.apply(socket: socket)
        // Rows the new settings rule out go now, and rows they let back in
        // come back now, not at the next poll that brings something new.
        let before = rows.shown
        rows.set(tailnet: tailnet, sshHosts: hosts)
        if rows.shown != before { onChange(rows.shown) }
    }

    private func received(_ machines: [RemoteMachine]) {
        rows.received(machines)
        onChange(rows.shown)
    }

    private static func seenless(_ list: [RemoteMachine]) -> [RemoteMachine] {
        list.map { var m = $0; m.lastSeen = nil; return m }
    }

    /// The tracker (touched only on the poller's queue, one poll at a
    /// time), and the settings and SSH connections (under `lock`: set on
    /// main, read by the poll and by each host's ask).
    private final class TrackerBox: @unchecked Sendable {
        private var tracker = ServerPeerTracker()
        private var socket: String?
        private let lock = NSLock()
        private var tailnet = false
        private var sshHosts: [String] = []
        private var connections: [String: ServerConnection] = [:]

        func set(tailnet: Bool, sshHosts: [String]) {
            lock.withLock {
                self.tailnet = tailnet
                self.sshHosts = sshHosts
            }
            // Freeing a connection ends its ssh (kill and reap), so the
            // unlisted ones are taken out of the cache off main, and main
            // never holds one that could be the last reference.
            DispatchQueue.global(qos: .utility).async { self.closeUnlisted() }
        }

        private func closeUnlisted() {
            let gone: [ServerConnection] = lock.withLock {
                let gone = connections.filter { !sshHosts.contains($0.key) }
                for host in gone.keys { connections[host] = nil }
                return Array(gone.values)
            }
            withExtendedLifetime(gone) {}
        }

        func settings() -> (tailnet: Bool, sshHosts: [String]) {
            lock.withLock { (tailnet, sshHosts) }
        }

        func poll(socket: String) -> [RemoteMachine]? {
            if socket != self.socket {
                self.socket = socket
                tracker = ServerPeerTracker()
            }
            let (tailnet, hosts) = settings()
            var servers: [ServerPeer] = []
            if tailnet {
                // Unreadable (this Mac's server restarting): no change.
                guard let peers = try? ServerPeers.list(socket: socket, timeout: ServerPeersWatcher.timeout) else {
                    return nil
                }
                // Every Zetty device: a Mac's app and server share one, so
                // a Mac's server row is matched to its app row by node.
                servers = peers
            }
            // Peer names start "zetty-", so an "ssh:" key is always a host.
            let asked = servers.filter { $0.admitted && $0.online }.map(\.name) + hosts.map { "ssh:" + $0 }
            let found = ServerPeers.statuses(of: asked) { name in
                name.hasPrefix("ssh:")
                    ? self.ask(sshHost: String(name.dropFirst("ssh:".count)))
                    : ServerPeers.ask(socket: socket, peer: name, timeout: ServerPeersWatcher.timeout)
            }
            let now = Date()
            func parts(_ key: String) -> (status: [String: Any]?, theirs: Int?) {
                switch found[key] {
                case .status(let s): (s, nil)
                case .needsUpdate(let t): (nil, t)
                case .unreachable, nil: (nil, nil)
                }
            }
            let peerMachines = servers.map { peer in
                let (status, theirs) = parts(peer.name)
                return ServerPeerMachines.machine(peer: peer.name, node: peer.node, online: peer.online,
                                                  admitted: peer.admitted,
                                                  refusal: peer.refusal, status: status, theirs: theirs,
                                                  relay: peer.relay, now: now)
            }
            let sshMachines = hosts.map { host in
                let (status, theirs) = parts("ssh:" + host)
                return ServerPeerMachines.machine(sshHost: host, status: status, theirs: theirs, now: now)
            }
            return tracker.update(peerMachines + sshMachines)
        }

        /// One SSH server's status, on its kept connection; a connection
        /// that fails is dropped and one fresh try made (the server may
        /// have restarted since the last poll).
        private func ask(sshHost host: String) -> ServerPeerStatus {
            let kept = lock.withLock { connections[host] }
            if let kept, let status = try? ServerPeers.status(over: kept) { return .status(status) }
            lock.withLock { if connections[host] === kept { connections[host] = nil } }
            do {
                let conn = try ServerPeers.connect(sshHost: host, timeout: ServerPeersWatcher.timeout)
                let status = try ServerPeers.status(over: conn)
                // Kept only while the host is still listed.
                lock.withLock { if sshHosts.contains(host) { connections[host] = conn } }
                return .status(status)
            } catch let mismatch as ServerVersionMismatch {
                return .needsUpdate(theirs: mismatch.theirs)
            } catch {
                return .unreachable
            }
        }
    }
}
