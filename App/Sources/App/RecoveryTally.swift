import Foundation
import ZettyCore

/// What a recovery manifest is built from: read on main (the workspace and the
/// agent board are main-only), then turned into a manifest off main, where the
/// harness-store lookups run. Shared by the power-off quit
/// (`performPowerOffRecovery`) and the rolling checkpoint
/// (`RecoveryCheckpointWriter`), so both describe a pane the same way.
struct RecoveryTally {
    /// The panes considered, in order.
    let surfaces: [UUID]
    /// What hooks reported for each pane.
    let states: [UUID: AgentState]
    /// Agent panes the probe sees without a hook-reported session: hooks only
    /// fire once the agent acts, so a long-running Claude or a Codex pane that
    /// never finished a turn is looked up in its harness's own store.
    let lookupTargets: [AgentSessionLookup.Target]
    /// Session ids hooks already named, which a lookup must never hand out.
    let claimedSessions: Set<String>
    /// What the foreground probe says each pane is running.
    let probedAgents: [UUID: AgentKind]
    /// The account each candidate harness runs under. A resume must come back
    /// under that login, which after `zetty run` is not the spawn one.
    let harnessAccounts: [UUID: [AgentKind: String]]

    /// Main thread only (the workspace and agent board are main-only).
    static func gather(from tvc: TerminalViewController, surfaces: [UUID]) -> RecoveryTally {
        let considered = Set(surfaces)
        var states: [UUID: AgentState] = [:]
        for id in surfaces { states[id] = tvc.agentState(for: id) }
        let panes = tvc.agentPanes().filter { considered.contains($0.surface) }
        let lookupTargets = panes
            .filter { states[$0.surface]?.session == nil }
            .map { AgentSessionLookup.Target(
                surface: $0.surface, cwd: $0.cwd, agent: $0.agent,
                configDirectory: tvc.harnessConfigDirectory(for: $0.surface, kind: $0.agent)) }
        let probedAgents = Dictionary(
            panes.map { ($0.surface, $0.agent) }, uniquingKeysWith: { first, _ in first })
        var harnessAccounts: [UUID: [AgentKind: String]] = [:]
        for id in surfaces {
            for kind in Set([probedAgents[id], states[id]?.kind].compactMap { $0 }) {
                // The default login is recorded too: in a pane spawned on an
                // account it is a difference the resume has to carry.
                harnessAccounts[id, default: [:]][kind] = tvc.harnessAccount(for: id, kind: kind).accountID
            }
        }
        return RecoveryTally(
            surfaces: surfaces,
            states: states,
            lookupTargets: lookupTargets,
            claimedSessions: Set(states.values.compactMap { $0.session?.id }),
            probedAgents: probedAgents,
            harnessAccounts: harnessAccounts)
    }

    /// Looks `targets` (default: every lookup target) up in the harnesses'
    /// own stores. Blocking file IO: off main.
    func lookUpSessions(_ targets: [AgentSessionLookup.Target]? = nil) -> [UUID: AgentSession] {
        AgentSessionLookup.fallbackSessions(for: targets ?? lookupTargets, claimed: claimedSessions)
    }

    /// The manifest, with `lookedUp` sessions filling the panes hooks never
    /// named. Pure apart from the log line; safe off main.
    /// `logChoices` is off for the rolling checkpoint, which re-merges the same
    /// cached lookups every pass.
    /// `unpreserved`: panes whose project does not preserve sessions (see
    /// `RestartRecovery.Entry.unpreserved`).
    func manifest(snapshots: [UUID: String], lookedUp: [UUID: AgentSession],
                  now: Date, bootSession: String?, unpreserved: Set<UUID> = [],
                  logChoices: Bool = true) -> RestartRecovery.Manifest {
        var merged = states
        for (surface, session) in lookedUp where merged[surface]?.session == nil {
            var state = merged[surface] ?? AgentState()
            state.session = session
            // The PROBE is the authority on what a pane is running, not the
            // detector: a pane can carry a stale kind from the era when hook
            // events matched by directory and lit every pane in it, which
            // would label a Claude session `codex` and build a resume command
            // the other harness can't honour.
            state.kind = probedAgents[surface] ?? state.kind
            merged[surface] = state
            // Which source decided the harness matters: a wrong kind builds
            // a resume command the other harness cannot honour.
            guard logChoices else { continue }
            ZettyLog.lifecycle.log(
                "resume tally: \(SessionPersistence.shortID(for: surface))"
                + " probe=\(probedAgents[surface]?.rawValue ?? "none")"
                + " detector=\(states[surface]?.kind?.rawValue ?? "none")"
                + " chosen=\(state.kind?.rawValue ?? "none")")
        }
        var agentAccounts: [UUID: String] = [:]
        for (surface, state) in merged {
            if let kind = state.kind, let account = harnessAccounts[surface]?[kind] {
                agentAccounts[surface] = account
            }
        }
        return RestartRecovery.Manifest.make(
            surfaces: surfaces, snapshots: snapshots, agentStates: merged,
            agentAccounts: agentAccounts, now: now, bootSession: bootSession, unpreserved: unpreserved)
    }
}
