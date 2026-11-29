import Foundation

/// Sends the window's edits of another Mac's project, one at a time per Mac
/// and in the order made: a close then a new tab must arrive in that order.
///
/// `runner` dials and waits (up to `RemoteCommandExchange.worstCase`), so it
/// runs on a serial queue of that Mac's own, never main; `done` hops back to
/// main with `async`.
public final class RemoteEditSender: @unchecked Sendable {
    public typealias Runner = @Sendable (_ machineID: String, _ request: ControlRequest) -> ControlResponse

    private let lock = NSLock()
    private var queues: [String: DispatchQueue] = [:]
    /// Edits sent to each Mac and not yet answered, the running one included.
    private var inFlight: [String: Int] = [:]

    public init() {}

    /// Returns how many earlier edits to that Mac are still ahead of this
    /// one: one whose link dropped holds the rest back until its answer
    /// times out, and the window says so rather than only dimming.
    @discardableResult
    public func send(_ request: ControlRequest, to machineID: String, runner: @escaping Runner,
                     done: @escaping @MainActor (ControlResponse) -> Void) -> Int {
        let (queue, ahead) = lock.withLock { () -> (DispatchQueue, Int) in
            let ahead = inFlight[machineID, default: 0]
            inFlight[machineID] = ahead + 1
            return (serialQueue(for: machineID), ahead)
        }
        queue.async { [self] in
            let response = runner(machineID, request)
            lock.withLock { inFlight[machineID] = max(0, inFlight[machineID, default: 1] - 1) }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(response) } }
        }
        return ahead
    }

    /// Edits to that Mac sent and not yet answered.
    public func pending(for machineID: String) -> Int {
        lock.withLock { inFlight[machineID, default: 0] }
    }

    /// Called with `lock` held.
    private func serialQueue(for machineID: String) -> DispatchQueue {
        if let queue = queues[machineID] { return queue }
        let queue = DispatchQueue(label: "co.webteractive.zetty.remote-edit.\(machineID)", qos: .userInitiated)
        queues[machineID] = queue
        return queue
    }
}
