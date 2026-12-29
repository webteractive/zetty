import Foundation
import Testing
@testable import ZettyServer

/// The bridge's JSON, as the Rust side's samples write it: every message
/// decodes into its Swift enum and encodes back the same.
@Suite struct AgentCoreTests {
    static let samples = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .appendingPathComponent("../../../Server/crates/zetty-agent-core/samples")
        .standardizedFileURL

    static let variants: [String: [String]] = [
        "core-request": [
            "apply_report", "observe_foreground", "busy", "restart", "handoff", "cancel_handoff",
            "observe_hook", "targets", "sweep_briefs", "hibernate", "cancel_hibernate",
            "hibernation_state", "plan_wake", "plan_pane_wake", "consume_on_event",
            "auto_candidates", "should_hibernate", "note_input", "records", "delete_record",
            "prune", "note_finished", "box_empty", "read_rests", "teardown", "unmark_wake",
        ],
        "core-reply": [
            "done", "applied", "observed", "busy_panes", "started", "asked", "refused", "declined",
            "cancelled", "targets", "hibernating", "hibernation_state", "wake_lines", "pane_wake",
            "consumed", "candidates", "decision", "noted", "records", "finish_noted", "box", "rests", "teardown", "error",
        ],
        "core-event": ["job_started", "job_finished", "agent_status", "hibernation_finished"],
        "host-request": ["process_table", "session_pid", "screen", "send", "kill"],
        "host-reply": ["ps", "pid", "screen", "sent", "killed"],
    ]

    @Test func everyVariantHasASample() throws {
        let have = try FileManager.default.contentsOfDirectory(atPath: Self.samples.path)
            .filter { $0.hasSuffix(".json") }.sorted()
        let want = Self.variants.flatMap { kind, vs in vs.map { "\(kind)-\($0).json" } }.sorted()
        #expect(have == want)
    }

    /// Decoded as `T`, encoded back, and the same JSON.
    private func roundTrips<T: Codable>(_: T.Type, _ kind: String) throws {
        for v in Self.variants[kind] ?? [] {
            let data = try Data(contentsOf: Self.samples.appendingPathComponent("\(kind)-\(v).json"))
            let decoded = try JSONDecoder().decode(T.self, from: data)
            let again = try JSONEncoder().encode(decoded)
            let a = try JSONSerialization.jsonObject(with: data) as? NSDictionary
            let b = try JSONSerialization.jsonObject(with: again) as? NSDictionary
            #expect(a != nil && a == b, "\(kind)-\(v): \(String(decoding: again, as: UTF8.self))")
        }
    }

    @Test func everySampleDecodesAndReencodes() throws {
        try roundTrips(CoreRequest.self, "core-request")
        try roundTrips(CoreReply.self, "core-reply")
        try roundTrips(CoreEvent.self, "core-event")
        try roundTrips(HostRequest.self, "host-request")
        try roundTrips(HostReply.self, "host-reply")
    }

    @Test func aBoardReportGoesThroughTheRealLibrary() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("agent-core-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let config = AgentCore.Config(
            home: dir.path,
            handoffsDir: dir.appendingPathComponent("handoffs").path,
            transfersDir: dir.appendingPathComponent("transfers").path,
            appAccounts: dir.appendingPathComponent("agent-accounts.json").path,
            serverAccounts: dir.appendingPathComponent("accounts.json").path)
        let events = CoreEventLog()
        let core = try AgentCore(config: config, host: { _ in .ps(output: "") }, onEvent: { events.add($0) })
        let pane = "1A2B3C4D-0000-4000-8000-000000000001"
        let report = JSONValue.object([
            "pane": .string(pane), "harness": .string("claude"),
            "state": .string("running"), "at": .number(1),
        ])
        let reply = try await Task.detached { try core.call(.applyReport(report: report, replay: false)) }.value
        guard case .applied(let accepted, _, let state, _, _, _) = reply else {
            Issue.record("not applied: \(reply)")
            return
        }
        #expect(accepted)
        #expect(state == .running)
        core.close()
        #expect(events.all.contains { if case .agentStatus(pane, _, .running, _, _, _) = $0 { true } else { false } })
    }
}

/// The quit path stops Codex through the core from the main thread
/// (final review, Critical 1): a call there must never trap.
@Suite(.serialized) struct AgentCoreMainThreadTests {
    private func core() throws -> (AgentCore, URL) {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("agent-core-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let config = AgentCore.Config(
            home: dir.path,
            handoffsDir: dir.appendingPathComponent("handoffs").path,
            transfersDir: dir.appendingPathComponent("transfers").path,
            appAccounts: dir.appendingPathComponent("agent-accounts.json").path,
            serverAccounts: dir.appendingPathComponent("accounts.json").path)
        return (try AgentCore(config: config, host: { _ in .ps(output: "") }, onEvent: { _ in }), dir)
    }

    private let report = JSONValue.object([
        "pane": .string("1A2B3C4D-0000-4000-8000-000000000002"), "harness": .string("claude"),
        "state": .string("running"), "at": .number(1),
    ])

    @MainActor @Test func aCallOnMainThrowsRatherThanTrapping() throws {
        let (core, dir) = try core()
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        #expect(throws: ServerError.self) { try core.call(.applyReport(report: report, replay: false)) }
    }

    @MainActor @Test func callWaitingOnMainAnswers() throws {
        let (core, dir) = try core()
        defer { core.close(); try? FileManager.default.removeItem(at: dir) }
        let reply = try core.callWaiting(.applyReport(report: report, replay: false))
        guard case .applied(let accepted, _, _, _, _, _) = reply else {
            Issue.record("not applied: \(reply)")
            return
        }
        #expect(accepted)
    }
}

private final class CoreEventLog: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [CoreEvent] = []
    func add(_ e: CoreEvent) { lock.lock(); seen.append(e); lock.unlock() }
    var all: [CoreEvent] { lock.lock(); defer { lock.unlock() }; return seen }
}

@Suite struct JSONValueTests {
    @Test func foundationValuesKeepTheirKinds() {
        let v = JSONValue(any: ["one": 1, "half": 0.5, "yes": true, "no": false, "s": "x",
                                "list": [1, "a"], "none": NSNull()] as [String: Any])
        #expect(v == .object(["one": .number(1), "half": .number(0.5), "yes": .bool(true), "no": .bool(false),
                              "s": .string("x"), "list": .array([.number(1), .string("a")]), "none": .null]))
    }
}
