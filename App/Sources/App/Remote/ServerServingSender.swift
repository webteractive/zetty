import Foundation
import ZettyServer

/// Tells zettyd what this Mac serves its tailnet peers (`SetServing`): the
/// server protocol only while `zetty-server` is on, Other Macs callers only
/// while `zetty-serve` is. zettyd keeps the choice, and until it has one it
/// serves both (as a headless server must), so this keeps trying while
/// zettyd is starting, and nothing else is handed to zettyd (the old
/// sign-in) before it has answered. Off main; `onSent` runs on its queue.
final class ServerServingSender: @unchecked Sendable {
    private let queue = DispatchQueue(label: "co.webteractive.zetty.serving", qos: .utility)
    // Confined to `queue`.
    private var generation = 0
    /// After each choice zettyd took, with its socket.
    var onSent: (@Sendable (String) -> Void)?

    /// Sends the choice to `socket` (nil: zettyd isn't wanted, nothing to
    /// send); a newer call replaces one still trying.
    func apply(socket: String?, server: Bool, app: Bool) {
        queue.async { [self] in
            generation += 1
            guard let socket else { return }
            attempt(socket, server: server, app: app, generation: generation, tries: 0)
        }
    }

    /// On `queue`: every second at first, then every 5 s, for as long as
    /// this choice is the latest.
    private func attempt(_ socket: String, server: Bool, app: Bool, generation: Int, tries: Int) {
        guard generation == self.generation else { return }
        do {
            try ServerTailnet.setServing(socket: socket, server: server, app: app, timeout: 5)
            onSent?(socket)
        } catch {
            if tries == 30 {
                ZettyLog.remote.error("server: zettyd hasn't taken what this Mac serves yet: \(String(describing: error))")
            }
            queue.asyncAfter(deadline: .now() + (tries < 30 ? 1 : 5)) { [self] in
                attempt(socket, server: server, app: app, generation: generation, tries: tries + 1)
            }
        }
    }
}
