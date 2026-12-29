import Foundation

/// `zetty move`'s steps on the source Mac, as a pure step machine: the app
/// carries out each `Step` and reports what happened as an `Event`
/// (spec 2026-12-28-move-work-between-macs-design.md, "How a move goes").
///
/// check → (wake, if hibernated) → briefs → send → moveIn on the target →
/// answer → park. A refusal before the briefs changes nothing. A failure
/// after them restarts the agents here from their briefs. A move that may
/// have landed is parked with its briefs kept for `--resume`, never
/// restarted here: two live copies of the work is the one thing to avoid.
/// The CLI is answered before the source is parked, since the asking agent
/// may be one of the panes parking ends.
public struct MoveFlow: Sendable {
    public struct Ask: Equatable, Sendable {
        public var project: String
        public var to: String
        public var dryRun: Bool
        public var force: Bool
        /// The asking agent's own brief (`--brief`).
        public var brief: String?
        /// The asking pane's surface id.
        public var asker: String?

        public init(project: String, to: String, dryRun: Bool = false, force: Bool = false,
                    brief: String? = nil, asker: String? = nil) {
            self.project = project
            self.to = to
            self.dryRun = dryRun
            self.force = force
            self.brief = brief
            self.asker = asker
        }
    }

    /// An agent pane of the project.
    public struct AgentPane: Equatable, Sendable {
        public var pane: String
        public var tab: Int
        public var leaf: Int
        public var harness: AgentKind
        public var account: String?
        /// Mid-turn: moved only with `--force`.
        public var busy: Bool

        public init(pane: String, tab: Int, leaf: Int, harness: AgentKind, account: String?, busy: Bool) {
            self.pane = pane
            self.tab = tab
            self.leaf = leaf
            self.harness = harness
            self.account = account
            self.busy = busy
        }
    }

    /// What the source knows of the project when it checks.
    public struct Facts: Equatable, Sendable {
        public var name: String
        /// This Mac's name, as the other Mac knows it.
        public var from: String
        public var rootPath: String
        public var isHome: Bool
        public var isScratch: Bool
        public var isClone: Bool
        public var hibernated: Bool
        public var agents: [AgentPane]
        /// The asking pane, when it is one of the project's.
        public var asker: String?
        public var home: String

        public init(name: String, from: String, rootPath: String, isHome: Bool, isScratch: Bool, isClone: Bool,
                    hibernated: Bool, agents: [AgentPane], asker: String?, home: String) {
            self.name = name
            self.from = from
            self.rootPath = rootPath
            self.isHome = isHome
            self.isScratch = isScratch
            self.isClone = isClone
            self.hibernated = hibernated
            self.agents = agents
            self.asker = asker
            self.home = home
        }
    }

    /// zettyd's `MovePlan`: what would go, or why nothing can.
    public enum PlanAnswer: Equatable, Sendable {
        case plan(mode: String, bytes: UInt64, files: UInt64, notMoved: [String], link: String? = nil)
        case refused(String)
    }

    /// The target app's `moveIn(check: true)`.
    public enum TargetAnswer: Equatable, Sendable {
        case ready
        case refused(String)
    }

    public enum Step: Equatable, Sendable {
        /// Gather `Facts`, ask zettyd for a plan and the target app for a check.
        case check
        /// Wake the hibernated project, so its agents can write briefs.
        case wake
        /// Ask these agents for a brief only (`writeBriefOnly`, with the
        /// ask's `force`); the asking agent brings its own.
        case briefs([AgentPane])
        /// Pack and send the files, with the manifest.
        case send
        /// Ask the target app to open the project that landed at `path`.
        case moveIn(path: String)
        /// Start a fresh agent on each brief here: the move did not happen.
        case resumeHere([PaneBrief])
        /// Answer the CLI (or the menu).
        case answer(MoveOutcome)
        /// Hibernate the project here without handoffs, marked so.
        case park(ProjectMoveMark.State)
        /// Mark the project, which stays awake.
        case mark(ProjectMoveMark.State)
        /// Drop the mark written before the send: the move definitely
        /// failed and the agents are back here.
        case clearMark
        case finished
    }

    public enum Event: Equatable, Sendable {
        case started
        case checked(Facts, PlanAnswer, TargetAnswer)
        /// Woken, with the agents that came back.
        case woke([AgentPane])
        case wakeFailed(String)
        case briefsWritten([PaneBrief])
        /// A brief was not written; `written` are the ones that were (their
        /// agents have quit).
        case briefsFailed(String, written: [PaneBrief], declined: Bool = false)
        case sent(path: String, MoveOutcome.Sent)
        /// Refused or failed with nothing landed on the target.
        case sendFailed(String)
        /// Went quiet or dropped: the files may have landed.
        case sendDropped(String)
        case movedIn([MoveOutcome.PaneResult])
        case moveInRefused(String)
        /// No answer from the target app: it may have opened the project.
        case moveInUnanswered(String)
        /// Restarted here; `failures` names the panes that did not restart.
        case resumedHere(failures: [String])
        case answered
        case parked
        case parkFailed(String)
        case marked
        case cleared
    }

    public struct Refusal: Error, Equatable, Sendable {
        public let message: String
        public init(_ message: String) { self.message = message }
    }

    public let ask: Ask
    public private(set) var facts: Facts?
    /// The briefs written so far: restarted here after a failure, kept
    /// with an uncertain move.
    public private(set) var briefs: [PaneBrief] = []
    /// The asking pane's agent, which brings its own brief (`ask.brief`).
    public private(set) var askerAgent: AgentPane?
    private var path: String?
    private var sent: MoveOutcome.Sent?
    private var panes: [MoveOutcome.PaneResult] = []
    private var notMoved: [String] = []
    private var pending: MoveOutcome?
    private var afterAnswer: Step = .finished
    /// The step after `.marked`: the send, once its in-flight mark is down.
    private var afterMark: Step?
    /// An uncertain mark went down before the send.
    private var preMarked = false
    /// A brief was declined as mid-turn: the retry needs `--force`.
    private var needsForce = false

    public init(ask: Ask) {
        self.ask = ask
    }

    public mutating func next(after event: Event) -> Step {
        switch event {
        case .started:
            return .check
        case .checked(let facts, let plan, let target):
            self.facts = facts
            askerAgent = facts.agents.first { $0.pane == facts.asker }
            if case .plan(_, _, _, let left, _) = plan { notMoved = left }
            if let refusal = Self.refusal(ask: ask, facts: facts, plan: plan, target: target) {
                return answer(outcome("refused", reason: refusal.reason, next: refusal.next))
            }
            if ask.dryRun {
                if case .plan(let mode, let bytes, let files, _, let link) = plan {
                    sent = MoveOutcome.Sent(mode: mode, bytes: bytes, files: files, link: link)
                }
                let note = facts.hibernated ? "it is hibernated: the move wakes it first" : nil
                return answer(outcome("planned", reason: note))
            }
            return facts.hibernated ? .wake : briefsStep()
        case .woke(let agents):
            facts?.agents = agents
            return briefsStep()
        case .wakeFailed(let why):
            return answer(outcome("failed", reason: "it could not be woken to write its briefs: \(why)",
                                  next: retry))
        case .briefsWritten(let written):
            briefs = written
            return sendStep()
        case .briefsFailed(let why, let written, let declined):
            briefs = written
            needsForce = declined
            return failure(why)
        case .sent(let path, let sent):
            self.path = path
            self.sent = sent
            return .moveIn(path: path)
        case .sendFailed(let why):
            return failure(why)
        case .sendDropped(let why), .moveInUnanswered(let why):
            afterAnswer = .park(.uncertain)
            return answer(outcome("uncertain", reason: "may have moved; check \(ask.to) (\(why))",
                                  next: "check \(ask.to); if it did not move there, run: \(resumeCommand)"))
        case .movedIn(let results):
            panes = results
            afterAnswer = .park(.moved)
            return answer(outcome("moved"))
        case .moveInRefused(let why):
            return failure("the files landed on \(ask.to), but it did not open the project: \(why)")
        case .resumedHere(let failures):
            guard !failures.isEmpty, var failed = pending else {
                return preMarked ? .clearMark : answer(pending)
            }
            failed.reason = [failed.reason, "these did not restart here: " + failures.joined(separator: "; ")]
                .compactMap { $0 }.joined(separator: "; ")
            failed.next = resumeCommand
            pending = failed
            return .mark(.failed)
        case .marked:
            if let step = afterMark {
                afterMark = nil
                return step
            }
            return answer(pending)
        case .cleared:
            preMarked = false
            return answer(pending)
        case .answered:
            let step = afterAnswer
            afterAnswer = .finished
            return step
        case .parked, .parkFailed:
            return .finished
        }
    }

    // MARK: - Pure checks

    /// Why the move can't go, before anything changes: the project, the
    /// asking agent, busy agents, zettyd's plan, the target app.
    public static func refusal(ask: Ask, facts: Facts, plan: PlanAnswer,
                        target: TargetAnswer) -> (reason: String, next: String?)? {
        if let why = ProjectMove.refusal(rootPath: facts.rootPath, isHome: facts.isHome,
                                         isScratch: facts.isScratch, isClone: facts.isClone) {
            return (why, nil)
        }
        if let asker = facts.asker, facts.agents.contains(where: { $0.pane == asker }), ask.brief == nil {
            let path = (facts.home as NSString).appendingPathComponent(".zetty/transfers/move-\(asker.prefix(8).lowercased()).md")
            return ("this pane's agent must write its own brief",
                    ProjectMove.writePrompt(briefPath: path) + " Then run: "
                        + command(ask, extra: ["--brief", path]))
        }
        if !ask.force {
            let busy = facts.agents.filter { $0.busy && $0.pane != facts.asker }
            if !busy.isEmpty {
                let named = busy.map { "tab \($0.tab + 1) pane \($0.leaf + 1)" }.joined(separator: ", ")
                return ("an agent is mid-turn (\(named)); --force interrupts it", command(ask, extra: ["--force"]))
            }
        }
        if case .refused(let why) = plan { return (why, nil) }
        if case .refused(let why) = target { return (why, nil) }
        return nil
    }

    /// How a send error reads: zettyd's words for a link that dropped after
    /// the files went mean they may have landed.
    public static func sendFailure(_ message: String) -> Event {
        message.contains("after the files were sent") || message.contains("but this Mac's record was not kept")
            ? .sendDropped(message) : .sendFailed(message)
    }

    /// `zetty move --resume`: the briefs to start again here, or why not.
    public static func resume(project: String, mark: ProjectMoveMark?) -> Result<[PaneBrief], Refusal> {
        guard let mark else { return .failure(Refusal("\(project) was not moved")) }
        switch mark.state {
        case .moved: return .failure(Refusal("\(project) moved to \(mark.machine): move it back from there"))
        case .failed, .uncertain: return .success(mark.briefs)
        }
    }

    // MARK: - Pieces

    private mutating func briefsStep() -> Step {
        let others = (facts?.agents ?? []).filter { $0.pane != facts?.asker }
        return others.isEmpty ? sendStep() : .briefs(others)
    }

    /// The send, after an uncertain mark that a quit mid-move leaves
    /// behind (cleared on a definite failure, replaced at the end).
    private mutating func sendStep() -> Step {
        preMarked = true
        afterMark = .send
        return .mark(.uncertain)
    }

    private mutating func failure(_ why: String) -> Step {
        afterMark = nil
        pending = outcome("failed", reason: why, next: retry)
        return briefs.isEmpty ? answer(pending) : .resumeHere(briefs)
    }

    private mutating func answer(_ outcome: MoveOutcome?) -> Step {
        let given = outcome ?? self.outcome("failed", reason: "the move ended without an answer")
        pending = given
        return .answer(given)
    }

    private func outcome(_ kind: String, reason: String? = nil, next: String? = nil) -> MoveOutcome {
        MoveOutcome(outcome: kind, project: facts?.name ?? ask.project, from: facts?.from ?? "",
                    to: ask.to, path: path, panes: panes, sent: sent, notMoved: notMoved,
                    reason: reason, next: next)
    }

    private var retry: String { Self.command(ask, extra: ask.force || needsForce ? ["--force"] : []) }
    private var resumeCommand: String { "zetty move --resume \(Self.quoted(ask.project))" }

    static func command(_ ask: Ask, extra: [String]) -> String {
        (["zetty", "move", quoted(ask.project), "--to", quoted(ask.to)] + extra.map(quoted)).joined(separator: " ")
    }

    /// A word as a shell reads it back: bare when safe, else single-quoted.
    static func quoted(_ word: String) -> String {
        let safe = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-/~+:@=,")
        if !word.isEmpty, word.unicodeScalars.allSatisfy({ safe.contains($0) }) { return word }
        return "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
