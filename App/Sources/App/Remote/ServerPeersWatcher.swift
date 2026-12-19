import Foundation
import ZettyCore
import ZettyServer

/// Other machines' Zetty servers as sidebar machines (7n), while
/// `zetty-server` and `zetty-remote-machines` are both on: every 10 s, off
/// the main thread, it asks this Mac's server for its peers and each
/// admitted, online server peer for its status (dialled through this Mac's
/// server, which checks who it is). `onChange` runs on main.
final class ServerPeersWatcher {
    private static let interval: TimeInterval = 10
    private static let timeout: TimeInterval = 5

    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-peers", qos: .utility)
    private var timer: DispatchSourceTimer?  // queue only
    private var socket: String?              // queue only
    private var shown: [RemoteMachine] = []  // main only
    private let onChange: ([RemoteMachine]) -> Void

    init(onChange: @escaping ([RemoteMachine]) -> Void) {
        self.onChange = onChange
    }

    deinit { timer?.cancel() }

    /// Watches the server at `socket`, or stops (and empties the list) on nil.
    func apply(socket: String?) {
        queue.async { [weak self] in
            guard let self, socket != self.socket else { return }
            self.socket = socket
            self.timer?.cancel()
            self.timer = nil
            guard let socket else { return self.deliver([]) }
            let timer = DispatchSource.makeTimerSource(queue: self.queue)
            timer.schedule(deadline: .now(), repeating: Self.interval, leeway: .seconds(1))
            timer.setEventHandler { [weak self] in
                guard let self, self.socket == socket else { return }
                self.deliver(Self.machines(socket: socket))
            }
            self.timer = timer
            timer.resume()
        }
    }

    private static func machines(socket: String) -> [RemoteMachine] {
        let peers = (try? ServerPeers.list(socket: socket, timeout: timeout)) ?? []
        return peers.filter { ServerPeerMachines.isServer(name: $0.name) }.map { peer in
            let status = peer.admitted && peer.online
                ? try? ServerPeers.status(socket: socket, peer: peer.name, timeout: timeout) : nil
            return ServerPeerMachines.machine(peer: peer.name, online: peer.online, admitted: peer.admitted,
                                              refusal: peer.refusal, status: status, now: Date())
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Hands a changed list to main; a poll that only moves "last seen"
    /// is not a change (the sidebar would redraw every 10 s).
    private func deliver(_ machines: [RemoteMachine]) {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            func seenless(_ list: [RemoteMachine]) -> [RemoteMachine] {
                list.map { var m = $0; m.lastSeen = nil; return m }
            }
            guard seenless(machines) != seenless(self.shown) else { return }
            self.shown = machines
            self.onChange(machines)
        }
    }
}
