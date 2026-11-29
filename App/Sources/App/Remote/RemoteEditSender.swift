import Foundation
import ZettyCore

/// Sends the window's edits of another Mac's project, one at a time per Mac
/// and in the order made: a close then a new tab must arrive in that order.
///
/// `runner` dials and waits (up to `RemoteCommandExchange.worstCase`), so it
/// runs on a serial queue of that Mac's own, never main; `done` hops back to
/// main with `async`.
final class RemoteEditSender: @unchecked Sendable {
    typealias Runner = (_ machineID: String, _ request: ControlRequest) -> ControlResponse

    private let lock = NSLock()
    private var queues: [String: DispatchQueue] = [:]

    func send(_ request: ControlRequest, to machineID: String, runner: @escaping Runner,
              done: @escaping @MainActor (ControlResponse) -> Void) {
        queue(for: machineID).async {
            let response = runner(machineID, request)
            DispatchQueue.main.async { MainActor.assumeIsolated { done(response) } }
        }
    }

    private func queue(for machineID: String) -> DispatchQueue {
        lock.withLock {
            if let queue = queues[machineID] { return queue }
            let queue = DispatchQueue(label: "co.webteractive.zetty.remote-edit.\(machineID)", qos: .userInitiated)
            queues[machineID] = queue
            return queue
        }
    }
}
