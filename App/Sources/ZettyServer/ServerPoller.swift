import Foundation

/// Polls something the server knows, off the main thread, and hands what
/// changed to `onChange` on main (7n's other servers). Switching off
/// (`apply(socket: nil)`) shows `empty` at once, and an answer from before
/// a switch is never shown. Call `apply` on the main thread.
public final class ServerPoller<Value>: @unchecked Sendable {
    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-poller", qos: .utility)
    private let interval: TimeInterval
    private let empty: Value
    private let same: (Value, Value) -> Bool
    private let poll: @Sendable (String) -> Value?
    private let onChange: (Value) -> Void

    private var timer: DispatchSourceTimer?  // queue only
    private var socket: String?              // main only
    private var generation = 0               // main only
    private var shown: Value                 // main only

    /// `poll` runs on a background queue, one at a time; nil means no
    /// change. `same` says when an answer is not news.
    public init(interval: TimeInterval, empty: Value, same: @escaping (Value, Value) -> Bool,
                poll: @escaping @Sendable (String) -> Value?, onChange: @escaping (Value) -> Void) {
        self.interval = interval
        self.empty = empty
        self.same = same
        self.poll = poll
        self.onChange = onChange
        shown = empty
    }

    deinit { timer?.cancel() }

    /// Polls the server at `socket` now and every `interval`, or stops on nil.
    public func apply(socket: String?) {
        dispatchPrecondition(condition: .onQueue(.main))
        guard socket != self.socket else { return }
        self.socket = socket
        generation += 1
        let current = generation
        if socket == nil { show(empty) }
        queue.async { [weak self] in
            guard let self else { return }
            self.timer?.cancel()
            self.timer = nil
            guard let socket else { return }
            let timer = DispatchSource.makeTimerSource(queue: self.queue)
            timer.schedule(deadline: .now(), repeating: self.interval, leeway: .milliseconds(100))
            timer.setEventHandler { [weak self] in
                guard let self, let value = self.poll(socket) else { return }
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.generation == current else { return }
                    self.show(value)
                }
            }
            self.timer = timer
            timer.resume()
        }
    }

    private func show(_ value: Value) {
        guard !same(value, shown) else { return }
        shown = value
        onChange(value)
    }
}
