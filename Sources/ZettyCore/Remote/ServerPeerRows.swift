import Foundation

/// The server rows the sidebar shows: the last poll's machines, filtered
/// by the settings now in force. Kept whole, so a setting widened again
/// (a host put back, Other Macs turned on) shows its rows at once, though
/// the next poll brings nothing new.
public struct ServerPeerRows {
    public private(set) var tailnet = false
    public private(set) var sshHosts: [String] = []
    private var latest: [RemoteMachine] = []

    public init() {}

    public var shown: [RemoteMachine] {
        latest.filter { machine in
            guard let peer = ServerPeerMachines.peer(of: machine) else { return false }
            if peer.hasPrefix("ssh:") { return sshHosts.contains(String(peer.dropFirst("ssh:".count))) }
            return tailnet
        }
    }

    public mutating func received(_ machines: [RemoteMachine]) {
        latest = machines
    }

    public mutating func set(tailnet: Bool, sshHosts: [String]) {
        self.tailnet = tailnet
        self.sshHosts = sshHosts
    }
}
