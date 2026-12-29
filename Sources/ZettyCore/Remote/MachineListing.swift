import Foundation

/// The sidebar's other machines, one row each. A Mac's app and its server
/// share one tailnet device, so Other Macs (the app's rows) and the server's
/// peer list (server rows) both list it: matched by that device's node, an
/// online app row wins (its window shows more), else an online server row
/// (Zetty closed there, or a machine with no app), else the app row. The
/// app row keeps the server row's `relay`: only the server pings.
public enum MachineListing {
    public static func oneRowPerMachine(app: [RemoteMachine], servers: [RemoteMachine]) -> [RemoteMachine] {
        var serverByNode: [String: RemoteMachine] = [:]
        for server in servers {
            if let node = server.node { serverByNode[node] = server }
        }
        let appNodes = Set(app.compactMap(\.node))
        let appRows: [RemoteMachine] = app.map { row in
            guard let node = row.node, let server = serverByNode[node] else { return row }
            if row.state != .online && server.state == .online { return server }
            var kept = row
            kept.relay = kept.relay ?? server.relay
            return kept
        }
        let otherServers = servers.filter { server in server.node.map { !appNodes.contains($0) } ?? true }
        return appRows + otherServers
    }
}
