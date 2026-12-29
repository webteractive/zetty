import Foundation

/// A value read and written from any thread.
final class LockedValue<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value

    init(_ value: Value) { stored = value }

    var value: Value {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }

    /// Changes the value under the lock, returning what `change` returns.
    @discardableResult
    func mutate<T>(_ change: (inout Value) -> T) -> T {
        lock.withLock { change(&stored) }
    }
}

/// A reference read and written from any thread.
final class LockedBox<Value: AnyObject>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value?

    var value: Value? {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}
