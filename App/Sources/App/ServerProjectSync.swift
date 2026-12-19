import Foundation
import ZettyCore
import ZettyServer

/// Keeps the server's copy of each switched project (`Project.serverOwned`,
/// 7j) in step with the app's. The app keeps editing its own layout; after
/// each save it sends every switched project that changed since the last
/// send (`ReplaceProject`), and releases one that is gone. All server calls
/// run on one serial queue, off main.
final class ServerProjectSync: @unchecked Sendable {
    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-projects")
    /// Queue only: what each switched project last sent, as sent.
    private var sent: [UUID: Data] = [:]
    private static let timeout: TimeInterval = 3

    /// A project as the server reads it: the app's `workspace.json` shape.
    private static func encoded(_ project: Project) -> (data: Data, json: [String: Any])? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        guard let data = try? encoder.encode(project),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return (data, json)
    }

    /// Switches `project` over (`ImportProject`); `done` runs on main with
    /// nil on success or what went wrong.
    func switchOn(socket: String, project: Project, elsewhere: [String: [String: String]],
                  done: @escaping @MainActor (Error?) -> Void) {
        queue.async { [self] in
            var failure: Error?
            if let payload = Self.encoded(project) {
                do {
                    try ServerProjects.importProject(socket: socket, project: payload.json,
                                                     elsewhere: elsewhere, timeout: Self.timeout)
                    sent[project.id] = payload.data
                } catch { failure = error }
            } else {
                failure = ServerError(message: "the project could not be encoded")
            }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(failure) } }
        }
    }

    /// Takes `project` back from the server (`ExportProject` with release),
    /// every session still running. A server without it is done already.
    func switchOff(socket: String, project: UUID, done: @escaping @MainActor (Error?) -> Void) {
        queue.async { [self] in
            var failure: Error?
            do {
                _ = try ServerProjects.release(socket: socket, project: project, timeout: Self.timeout)
            } catch let error as ServerError where Self.isUnknownProject(error) {
            } catch { failure = error }
            if failure == nil { sent[project] = nil }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(failure) } }
        }
    }

    /// Sends each switched project that changed since its last send, and
    /// releases each one sent before that is no longer switched (removed, or
    /// switched back elsewhere). A failure is logged and tried again at the
    /// next save; the app keeps working on its own copy meanwhile.
    func sync(socket: String, switched: [Project], marks: [UUID: [String: [String: String]]]) {
        let payloads = switched.compactMap { p in Self.encoded(p).map { (p.id, $0) } }
        queue.async { [self] in
            let current = Set(payloads.map(\.0))
            for gone in sent.keys where !current.contains(gone) {
                do {
                    _ = try ServerProjects.release(socket: socket, project: gone, timeout: Self.timeout)
                    sent[gone] = nil
                } catch let error as ServerError where Self.isUnknownProject(error) {
                    sent[gone] = nil
                } catch {
                    ZettyLog.lifecycle.log("server: could not release project \(gone): \(error)")
                }
            }
            for (id, payload) in payloads where sent[id] != payload.data {
                do {
                    do {
                        try ServerProjects.replace(socket: socket, project: payload.json,
                                                   elsewhere: marks[id] ?? [:], timeout: Self.timeout)
                    } catch let error as ServerError where Self.isUnknownProject(error) {
                        // The server lost it (its workspace set aside): import it again.
                        try ServerProjects.importProject(socket: socket, project: payload.json,
                                                         elsewhere: marks[id] ?? [:], timeout: Self.timeout)
                    }
                    sent[id] = payload.data
                } catch {
                    ZettyLog.lifecycle.log("server: could not send project \(id): \(error)")
                }
            }
        }
    }

    /// The server does not have the project.
    private static func isUnknownProject(_ error: ServerError) -> Bool {
        error.code == "not_found"
    }
}
