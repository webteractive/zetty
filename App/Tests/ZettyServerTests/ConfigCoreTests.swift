import Foundation
import Testing
@testable import ZettyServer

/// The config core through the real library, as JSON: pure calls answer on
/// main, file calls never run there, and a change to the file reaches the app.
@Suite(.serialized) struct ConfigCoreTests {
    /// A core whose config file and support folder are in a fresh folder.
    private func open(config text: String?, events: ConfigEventLog = ConfigEventLog()) throws -> (AgentCore, URL) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("config-core-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let file = dir.appendingPathComponent("config")
        if let text { try text.write(to: file, atomically: true, encoding: .utf8) }
        let config = AgentCore.Config(
            home: dir.path,
            handoffsDir: dir.appendingPathComponent("handoffs").path,
            transfersDir: dir.appendingPathComponent("transfers").path,
            appAccounts: dir.appendingPathComponent("agent-accounts.json").path,
            serverAccounts: dir.appendingPathComponent("accounts.json").path,
            configFile: file.path,
            appSupport: dir.appendingPathComponent("support").path)
        let core = try AgentCore(config: config, host: { _ in .ps(output: "") }, onEvent: { _ in },
                                 onConfigEvent: { events.add($0) })
        return (core, dir)
    }

    private func json(_ data: Data) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }

    private func request(_ type: String) -> Data { Data(#"{"type":"\#(type)"}"#.utf8) }

    @MainActor @Test func aPureCallRunsOnMain() throws {
        let (core, dir) = try open(config: nil)
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        let reply = json(try core.configPure(request("describe")))
        #expect(reply["type"] as? String == "descriptors")
        #expect(((reply["app"] as? [Any])?.count ?? 0) > 20)
    }

    @MainActor @Test func aServiceCallOnMainIsRefused() throws {
        let (core, dir) = try open(config: nil)
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        #expect(throws: ServerError.self) { try core.configCall(request("load_config")) }
        // Nor may a file call pass itself off as pure.
        #expect(throws: ServerError.self) { try core.configPure(request("load_config")) }
    }

    @Test func loadConfigGoesThroughTheRealLibrary() async throws {
        let (core, dir) = try open(config: "hibernate-after = 2h\n")
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        let data = try await Task.detached { try core.configCall(self.request("load_config")) }.value
        let reply = json(data)
        let snapshot = reply["snapshot"] as? [String: Any]
        let config = snapshot?["config"] as? [String: Any]
        #expect(reply["type"] as? String == "config")
        #expect(config?["hibernate_after"] as? Double == 7200)
    }

    @Test func anAsyncCallAnswersOnACoreThread() async throws {
        let (core, dir) = try open(config: "hibernate-after = 30m\n")
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        let data: Data = try await withCheckedThrowingContinuation { done in
            core.configCallAsync(request("load_config")) { done.resume(with: $0.mapError { $0 as Error }) }
        }
        #expect(json(data)["type"] as? String == "config")
    }

    @Test func aChangedFileReachesTheApp() async throws {
        let events = ConfigEventLog()
        let (core, dir) = try open(config: "hibernate-after = 2h\n", events: events)
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        _ = try await Task.detached { try core.configCall(self.request("load_config")) }.value
        try "hibernate-after = 1h\n".write(to: dir.appendingPathComponent("config"), atomically: true, encoding: .utf8)
        for _ in 0..<40 where events.all.isEmpty { try await Task.sleep(for: .milliseconds(100)) }
        let event = events.all.first.map(json)
        #expect(event?["type"] as? String == "config_changed")
        let config = (event?["snapshot"] as? [String: Any])?["config"] as? [String: Any]
        #expect(config?["hibernate_after"] as? Double == 3600)
    }
}

final class ConfigEventLog: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [Data] = []
    func add(_ e: Data) { lock.lock(); events.append(e); lock.unlock() }
    var all: [Data] { lock.lock(); defer { lock.unlock() }; return events }
}
