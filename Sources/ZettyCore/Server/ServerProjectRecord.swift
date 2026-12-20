import Foundation

/// The projects this app has handed to Zetty's server (7j), kept beside
/// `workspace.json` so one removed before its release reached the server (a
/// quit, the server down) is still released at a later sync.
public struct ServerProjectRecord: Sendable {
    private let fileURL: URL

    public init(directory: URL) {
        fileURL = directory.appendingPathComponent("server-projects.json")
    }

    public func load() -> Set<UUID> {
        guard let data = try? Data(contentsOf: fileURL),
              let ids = try? JSONDecoder().decode([UUID].self, from: data) else { return [] }
        return Set(ids)
    }

    public func save(_ ids: Set<UUID>) {
        guard let data = try? JSONEncoder().encode(ids.sorted { $0.uuidString < $1.uuidString }) else { return }
        try? data.write(to: fileURL, options: .atomic)
    }

    /// The known projects a sync releases: no longer switched, and not in
    /// the middle of being switched on or back.
    public static func releases(known: Set<UUID>, switched: Set<UUID>, switching: Set<UUID>) -> Set<UUID> {
        known.subtracting(switched).subtracting(switching)
    }

    /// Sends each project in turn. One refused with a `retryable` error (the
    /// server's `exists`: a pane moved in from another switched project that
    /// the server still holds there) is sent once more after the rest, by
    /// when the project that gave the pane up has been sent. Returns what
    /// still failed.
    public static func sendAll<ID>(_ ids: [ID], retryable: (Error) -> Bool,
                                   send: (ID) throws -> Void) -> [(ID, Error)] {
        var again: [ID] = []
        var failed: [(ID, Error)] = []
        for id in ids {
            do { try send(id) } catch where retryable(error) { again.append(id) } catch { failed.append((id, error)) }
        }
        for id in again {
            do { try send(id) } catch { failed.append((id, error)) }
        }
        return failed
    }
}
