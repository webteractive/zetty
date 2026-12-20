import Foundation
import ZettyCore
import ZettyServer

/// Keeps the server's copy of each switched project (`Project.serverOwned`,
/// 7j) in step with the app's. The app keeps editing its own layout; after
/// each save it sends every switched project that changed since the last
/// send (`ReplaceProject`), and releases each one it handed over that is no
/// longer switched, this run's or an earlier one's (`ServerProjectRecord`).
/// All server calls run on one serial queue, off main.
final class ServerProjectSync: @unchecked Sendable {
    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-projects")
    private let record: ServerProjectRecord
    /// Queue only: every project handed to the server and not yet released,
    /// as on disk.
    private var known: Set<UUID>
    /// Queue only: what each switched project last sent, as sent, with its
    /// panes' marks (a pane's mark changes once the app opens it).
    private var sent: [UUID: Data] = [:]
    /// Queue only: projects being switched on or back, until main has
    /// marked them (`settle`); a sync leaves them alone meanwhile.
    private var switching: Set<UUID> = []
    private static let timeout: TimeInterval = 3

    init(directory: URL) {
        record = ServerProjectRecord(directory: directory)
        known = record.load()
    }

    /// A project as the server reads it: the app's `workspace.json` shape.
    private static func encoded(_ project: Project) -> (data: Data, json: [String: Any])? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        guard let data = try? encoder.encode(project),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return (data, json)
    }

    /// What `sent` keeps for a send: the project and its marks.
    private static func sentKey(_ data: Data, _ marks: [String: [String: String]]) -> Data {
        data + ((try? JSONSerialization.data(withJSONObject: marks, options: .sortedKeys)) ?? Data())
    }

    private func remember(_ id: UUID) {
        if known.insert(id).inserted { record.save(known) }
    }

    private func released(_ id: UUID) {
        sent[id] = nil
        if known.remove(id) != nil { record.save(known) }
    }

    /// Switches `project` over (`ImportProject`); `done` runs on main with
    /// nil on success or what went wrong, and must end with `settle`.
    func switchOn(socket: String, project: Project, elsewhere: [String: [String: String]],
                  done: @escaping @MainActor (Error?) -> Void) {
        let payload = Self.encoded(project)
        queue.async { [self] in
            switching.insert(project.id)
            var failure: Error?
            if let payload {
                do {
                    try ServerProjectRecord.switchOn(
                        remember: { remember(project.id) }, forget: { released(project.id) },
                        importProject: {
                            try ServerProjects.importProject(socket: socket, project: payload.json,
                                                             elsewhere: elsewhere, timeout: Self.timeout)
                        },
                        replace: {
                            try ServerProjects.replace(socket: socket, project: payload.json,
                                                       elsewhere: elsewhere, timeout: Self.timeout)
                        },
                        refusal: { ($0 as? ServerError)?.code })
                    sent[project.id] = Self.sentKey(payload.data, elsewhere)
                } catch { failure = error }
            } else {
                failure = ServerError(message: "the project could not be encoded")
            }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(failure) } }
        }
    }

    /// Takes `project` back from the server (`ExportProject` with release),
    /// every session still running. A server without it is done already.
    /// `done` as `switchOn`.
    func switchOff(socket: String, project: UUID, done: @escaping @MainActor (Error?) -> Void) {
        queue.async { [self] in
            switching.insert(project)
            var failure: Error?
            do {
                _ = try ServerProjects.release(socket: socket, project: project, timeout: Self.timeout)
                released(project)
            } catch let error as ServerError where Self.isUnknownProject(error) {
                released(project)
            } catch { failure = error }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(failure) } }
        }
    }

    /// Main has marked `project` after a switch: syncs see it again.
    func settle(_ project: UUID) {
        queue.async { [self] in _ = switching.remove(project) }
    }

    /// Sends each switched project that changed since its last send, and
    /// releases each known one no longer switched (removed, or switched back
    /// in a run whose release never reached the server). A failure is logged
    /// and tried again at the next save; the app keeps working on its own
    /// copy meanwhile. The projects are encoded on the queue, never on main;
    /// the server skips a replace that leaves its copy as it was.
    func sync(socket: String, switched: [Project], marks: [UUID: [String: [String: String]]]) {
        queue.async { [self] in
            let payloads = switched.compactMap { p in Self.encoded(p).map { (p.id, $0) } }
            let releases = ServerProjectRecord.releases(known: known, switched: Set(payloads.map(\.0)),
                                                        switching: switching)
            for gone in releases {
                do {
                    _ = try ServerProjects.release(socket: socket, project: gone, timeout: Self.timeout)
                    released(gone)
                } catch let error as ServerError where Self.isUnknownProject(error) {
                    released(gone)
                } catch {
                    ZettyLog.lifecycle.log("server: could not release project \(gone): \(error)")
                }
            }
            let changed = payloads.filter {
                !switching.contains($0.0) && sent[$0.0] != Self.sentKey($0.1.data, marks[$0.0] ?? [:])
            }
            let byID = Dictionary(changed, uniquingKeysWith: { first, _ in first })
            // A pane moved between two switched projects: the one taking it
            // is refused (`exists`) until the one giving it up is sent, so
            // it goes again after the rest.
            let failed = ServerProjectRecord.sendAll(changed.map(\.0), retryable: {
                ($0 as? ServerError)?.code == "exists"
            }) { id in
                guard let payload = byID[id] else { return }
                do {
                    try ServerProjects.replace(socket: socket, project: payload.json,
                                               elsewhere: marks[id] ?? [:], timeout: Self.timeout)
                } catch let error as ServerError where Self.isUnknownProject(error) {
                    // The server lost it (its workspace set aside): import it again.
                    try ServerProjects.importProject(socket: socket, project: payload.json,
                                                     elsewhere: marks[id] ?? [:], timeout: Self.timeout)
                }
                remember(id)
                sent[id] = Self.sentKey(payload.data, marks[id] ?? [:])
            }
            for (id, error) in failed {
                ZettyLog.lifecycle.log("server: could not send project \(id): \(error)")
            }
        }
    }

    /// The server does not have the project.
    private static func isUnknownProject(_ error: ServerError) -> Bool {
        error.code == "not_found"
    }
}
