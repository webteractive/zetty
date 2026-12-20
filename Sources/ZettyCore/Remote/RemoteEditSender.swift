import Foundation

/// Sends the window's edits of another Mac's project, one at a time per Mac
/// and in the order made: a close then a new tab must arrive in that order.
///
/// `runner` dials and waits (up to `RemoteCommandExchange.worstCase`), so it
/// runs on a serial queue of that Mac's own, never main; `done` hops back to
/// main with `async`.
public final class RemoteEditSender: @unchecked Sendable {
    /// Runs one request on the Mac with that stable id, blocking. A struct, not
    /// a bare function type: the app, built in Swift 5 mode, drops `@Sendable`
    /// from a stored function type, and a struct keeps the Sendable promise
    /// made here.
    public struct Runner: Sendable {
        public let run: @Sendable (_ machineID: String, _ request: ControlRequest) -> ControlResponse
        public init(_ run: @escaping @Sendable (_ machineID: String, _ request: ControlRequest) -> ControlResponse) {
            self.run = run
        }
    }

    private let lock = NSLock()
    private var queues: [String: DispatchQueue] = [:]
    /// Edits sent to each Mac and not yet answered, the running one included.
    private var inFlight: [String: Int] = [:]

    public init() {}

    /// The returned ticket says how many earlier edits to that Mac were
    /// still ahead of this one, and whether it is still held back by them:
    /// one whose link dropped holds the rest back until its answer times
    /// out, and the window says so rather than only dimming.
    @discardableResult
    public func send(_ request: ControlRequest, to machineID: String, runner: Runner,
                     done: @escaping @MainActor (ControlResponse) -> Void) -> RemoteEditTicket {
        let (queue, ticket) = lock.withLock { () -> (DispatchQueue, RemoteEditTicket) in
            let ahead = inFlight[machineID, default: 0]
            inFlight[machineID] = ahead + 1
            return (serialQueue(for: machineID), RemoteEditTicket(ahead: ahead))
        }
        queue.async { [self] in
            // Its turn: from here a slow answer is its own, not an earlier one's.
            ticket.endWait()
            let response = runner.run(machineID, request)
            lock.withLock { inFlight[machineID] = max(0, inFlight[machineID, default: 1] - 1) }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(response) } }
        }
        return ticket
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

/// One edit handed to `RemoteEditSender.send`.
public final class RemoteEditTicket: @unchecked Sendable {
    /// Earlier edits to that Mac not yet answered when this one was sent.
    public let ahead: Int
    private let lock = NSLock()
    private var waiting = true

    init(ahead: Int) { self.ahead = ahead }

    /// Whether earlier edits still hold this one back: false once its own
    /// exchange with that Mac starts.
    public var isWaiting: Bool { lock.withLock { waiting } }

    func endWait() { lock.withLock { waiting = false } }
}
