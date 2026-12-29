import Foundation

/// A project's move to another Mac (`zetty move`): what travels beside its
/// files (layout, briefs, shell screens), how it opens on the target, how
/// the source marks it, and what the command answers.

/// What the source app sends with a move, carried unread by both zettyds.
public struct MoveManifest: Codable, Equatable, Sendable {
    public var version: Int
    public var id: String
    public var name: String
    public var color: String?
    public var icon: String?
    /// The Space's name, recreated (or matched) on the target.
    public var space: String?
    public var layout: LayoutTemplate
    public var agents: [MoveAgent]
    public var screens: [MoveScreen]

    public init(version: Int = 1, id: String, name: String, color: String? = nil, icon: String? = nil,
                space: String? = nil, layout: LayoutTemplate, agents: [MoveAgent], screens: [MoveScreen] = []) {
        self.version = version
        self.id = id
        self.name = name
        self.color = color
        self.icon = icon
        self.space = space
        self.layout = layout
        self.agents = agents
        self.screens = screens
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = try c.decodeIfPresent(Int.self, forKey: .version) ?? 1
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        color = try c.decodeIfPresent(String.self, forKey: .color)
        icon = try c.decodeIfPresent(String.self, forKey: .icon)
        space = try c.decodeIfPresent(String.self, forKey: .space)
        layout = try c.decode(LayoutTemplate.self, forKey: .layout)
        agents = try c.decodeIfPresent([MoveAgent].self, forKey: .agents) ?? []
        screens = try c.decodeIfPresent([MoveScreen].self, forKey: .screens) ?? []
    }
}

/// An agent pane: where it sits (tab, depth-first leaf in that tab's
/// `TemplateNode`), what ran, under which account, and its brief.
public struct MoveAgent: Codable, Equatable, Sendable {
    public var tab: Int
    public var leaf: Int
    public var harness: AgentKind
    /// The account's handle (its name); nil for the default login.
    public var account: String?
    public var brief: String
    /// Where the target's zettyd wrote `brief` (`GetMove`'s manifest only).
    public var briefPath: String?

    public init(tab: Int, leaf: Int, harness: AgentKind, account: String?, brief: String,
                briefPath: String? = nil) {
        self.tab = tab
        self.leaf = leaf
        self.harness = harness
        self.account = account
        self.brief = brief
        self.briefPath = briefPath
    }

    private enum CodingKeys: String, CodingKey {
        case tab, leaf, harness, account, brief
        case briefPath = "brief_path"
    }
}

/// A shell pane's last screen, shown above its prompt on the target.
public struct MoveScreen: Codable, Equatable, Sendable {
    public var tab: Int
    public var leaf: Int
    public var text: String

    public init(tab: Int, leaf: Int, text: String) {
        self.tab = tab
        self.leaf = leaf
        self.text = text
    }
}

/// How the source keeps a project it handed away (or tried to).
public struct ProjectMoveMark: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable {
        /// Landed and resumed on `machine`; parked here.
        case moved
        /// Did not move; the agents restarted here from their briefs.
        case failed
        /// May have moved: the target went quiet after the files landed.
        case uncertain
    }

    public var state: State
    public var machine: String
    public var machineID: String
    public var at: Date
    public var id: String
    /// The briefs kept for `zetty move --resume` (a failed or uncertain move).
    public var briefs: [PaneBrief]

    public init(state: State, machine: String, machineID: String, at: Date, id: String,
                briefs: [PaneBrief] = []) {
        self.state = state
        self.machine = machine
        self.machineID = machineID
        self.at = at
        self.id = id
        self.briefs = briefs
    }

    private enum CodingKeys: String, CodingKey { case state, machine, machineID, at, id, briefs }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        state = try c.decode(State.self, forKey: .state)
        machine = try c.decode(String.self, forKey: .machine)
        machineID = try c.decodeIfPresent(String.self, forKey: .machineID) ?? ""
        at = try c.decode(Date.self, forKey: .at)
        id = try c.decode(String.self, forKey: .id)
        briefs = try c.decodeIfPresent([PaneBrief].self, forKey: .briefs) ?? []
    }
}

/// An agent pane's brief, written for a move: where it is, and what to
/// start on it again here (`zetty move --resume`).
public struct PaneBrief: Codable, Equatable, Sendable {
    /// The pane's surface id.
    public var pane: String
    public var tab: Int
    public var leaf: Int
    public var harness: AgentKind
    public var account: String?
    public var path: String

    public init(pane: String, tab: Int, leaf: Int, harness: AgentKind, account: String?, path: String) {
        self.pane = pane
        self.tab = tab
        self.leaf = leaf
        self.harness = harness
        self.account = account
        self.path = path
    }
}

/// What `zetty move --json` answers: one object, for agents.
public struct MoveOutcome: Codable, Equatable, Sendable {
    public struct PaneResult: Codable, Equatable, Sendable {
        public var tab: Int
        public var leaf: Int
        /// `agent` or `shell`.
        public var kind: String
        /// What became of it: `resumed`, `opened`, `relocated`, or why not.
        public var result: String

        public init(tab: Int, leaf: Int, kind: String, result: String) {
            self.tab = tab
            self.leaf = leaf
            self.kind = kind
            self.result = result
        }
    }

    public struct Sent: Codable, Equatable, Sendable {
        public var mode: String
        public var bytes: UInt64
        public var files: UInt64
        /// What the landing did to the copy there (`ProjectMove.landingNotes`).
        public var there: [String]?
        /// How long the send took, and what went on the wire (less when it
        /// went compressed).
        public var seconds: Double?
        public var wireBytes: UInt64?
        /// The link, in words, when it is not direct (`ProjectMove.linkNote`).
        public var link: String?

        public init(mode: String, bytes: UInt64, files: UInt64, there: [String]? = nil,
                    seconds: Double? = nil, wireBytes: UInt64? = nil, link: String? = nil) {
            self.mode = mode
            self.bytes = bytes
            self.files = files
            self.there = there
            self.seconds = seconds
            self.wireBytes = wireBytes
            self.link = link
        }
    }

    /// `moved`, `refused`, `failed`, `uncertain` or `planned`.
    public var outcome: String
    public var project: String
    public var from: String
    public var to: String
    public var path: String?
    public var panes: [PaneResult]
    public var sent: Sent?
    public var notMoved: [String]
    public var reason: String?
    /// The exact command that fixes or retries a refusal.
    public var next: String?

    public init(outcome: String, project: String, from: String, to: String, path: String? = nil,
                panes: [PaneResult] = [], sent: Sent? = nil, notMoved: [String] = [],
                reason: String? = nil, next: String? = nil) {
        self.outcome = outcome
        self.project = project
        self.from = from
        self.to = to
        self.path = path
        self.panes = panes
        self.sent = sent
        self.notMoved = notMoved
        self.reason = reason
        self.next = next
    }

    /// 0 moved, planned or resumed (`--resume`); 1 refused or failed, the source still holding
    /// the work; 3 uncertain ("may have moved"). Usage errors are 2.
    public static func exitCode(_ outcome: String) -> Int32 {
        switch outcome {
        case "moved", "planned", "resumed": return 0
        case "uncertain": return 3
        default: return 1
        }
    }
}

public enum ProjectMove {
    /// How long the source waits for zettyd's plan, and the target for the
    /// move that landed.
    public static let planWait: TimeInterval = 120
    /// How long a hibernated project's agents get to come back before
    /// writing their briefs.
    public static let wakeWait: TimeInterval = 120
    /// How long the agents get to write their briefs, all at once.
    public static let briefWait: TimeInterval = 600
    /// How long `zetty move` may take to answer: it answers once the move has
    /// landed or failed. zettyd's `MOVE_CALL_TIMEOUT` is the same hour.
    public static let callLimit: TimeInterval = 3600

    /// The largest `--brief` file the CLI sends.
    public static let briefLimit = 1 << 20

    /// How long to wait for `request`'s answer: `callLimit` for a move, else
    /// `otherwise`.
    public static func answerLimit(for request: ControlRequest, otherwise: TimeInterval) -> TimeInterval {
        switch request {
        case .moveProject, .moveResume, .moveIn: return callLimit
        case .remoteRun(_, let inner): return answerLimit(for: inner, otherwise: otherwise)
        default: return otherwise
        }
    }

    /// Why a project can't be moved at all, before any Mac is asked.
    public static func refusal(rootPath: String, isHome: Bool, isScratch: Bool, isClone: Bool) -> String? {
        if isHome { return "Home can't be moved" }
        if isScratch { return "a scratch pane has no project to move" }
        if isClone { return "a Zetty clone can't be moved: merge it back into its project first" }
        return nil
    }

    public static func manifest(id: String, name: String, color: String?, icon: String?, space: String?,
                                layout: LayoutTemplate, agents: [MoveAgent],
                                screens: [MoveScreen] = []) -> MoveManifest {
        MoveManifest(id: id, name: name, color: color, icon: icon, space: space,
                     layout: layout, agents: agents, screens: screens)
    }

    /// One Mac in a project's "Move to ▸" menu.
    public struct MoveMenuEntry: Equatable, Sendable {
        public var name: String
        public var enabled: Bool
        /// What to do there first, for a Mac shown disabled.
        public var note: String?

        public init(name: String, enabled: Bool, note: String?) {
            self.name = name
            self.enabled = enabled
            self.note = note
        }

        public var title: String { note.map { "\(name) — \($0)" } ?? name }
    }

    /// "Move to ▸": the online Macs by name, each disabled with what to turn
    /// on there when it can't take a move. Whether its server is on is
    /// learned when the move checks it.
    public static func moveMenu(_ machines: [RemoteMachine]) -> [MoveMenuEntry] {
        machines.filter { $0.state == .online }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            .map { machine in
                if !machine.takesCommands {
                    return MoveMenuEntry(name: machine.name, enabled: false, note: "turn on zetty-serve there")
                }
                if !machine.takesMoves {
                    return MoveMenuEntry(name: machine.name, enabled: false, note: "update Zetty there")
                }
                return MoveMenuEntry(name: machine.name, enabled: true, note: nil)
            }
    }

    /// Keeps the asking agent's own brief for `zetty move --resume`, as
    /// `~/.zetty/transfers/move-<id>-asker.md`: the folder 0700, the file
    /// 0600 from the moment it exists. Returns its path.
    public static func keepBrief(_ text: String, id: String, home: String) throws -> String {
        let dir = URL(fileURLWithPath: home).appendingPathComponent(".zetty/transfers")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        let file = dir.appendingPathComponent("move-\(id)-asker.md")
        try DurableFile.write(Data(text.utf8), to: file)
        return file.path
    }

    /// Shown when a project moved away is woken here anyway.
    /// What a plan leaves behind, in words: what git ignores, and the
    /// special files zettyd skipped (it names them).
    public static func notMoved(mode: String, skipped: Any?) -> [String] {
        var left: [String] = []
        if mode == "git" { left.append("files git ignores (the copy there keeps its own)") }
        let names = (skipped as? [Any])?.compactMap { $0 as? String } ?? []
        if !names.isEmpty {
            let shown = names.prefix(5).joined(separator: ", ") + (names.count > 5 ? ", …" : "")
            left.append("\(names.count) special files (sockets, pipes, devices): \(shown)")
        }
        return left
    }

    /// zettyd's `link` in words when it goes through a relay; nil when it is
    /// direct or the ping did not tell. Relayed, a move ran at 0.7 MB/s
    /// between two Macs whose router kept them apart (2026-12-29).
    public static func linkNote(_ link: Any?, to: String) -> String? {
        guard let link = link as? [String: Any], (link["direct"] as? Bool) == false else { return nil }
        let relay = link["relay"] as? String ?? "a relay"
        let via = relay == "a peer relay" ? "a peer relay" : "Tailscale's relay in \(relay)"
        let ms = (link["latency_ms"] as? NSNumber)?.intValue ?? 0
        return "through \(via) (\(ms) ms): this Mac can't reach \(to) directly, often because the network "
            + "keeps its devices apart (a router's client isolation), so the copy is slow; it goes compressed"
    }

    /// `9s`, `2m 40s`, `1h 2m`.
    public static func durationText(_ seconds: Double) -> String {
        let s = Int(seconds.rounded(.down))
        if s >= 3600 { return "\(s / 3600)h \(s % 3600 / 60)m" }
        if s >= 60 { return "\(s / 60)m \(s % 60)s" }
        return "\(s)s"
    }

    /// What the landing did to the copy there, from zettyd's summary:
    /// changes it saved first, refs it left, files a sync deleted.
    public static func landingNotes(_ summary: [String: Any]) -> [String] {
        var notes: [String] = []
        let saved = summary["saved"] as? String
        switch summary["landing"] as? String {
        case "Stash":
            notes.append("the copy there had changes: stashed as \"\(saved ?? "zetty move")\" (git stash list)")
        case "CommitThenCheckOut":
            notes.append("the copy there had changes: committed on its branch as \(saved.map { String($0.prefix(8)) } ?? "a new commit")")
        default: break
        }
        let left = ((summary["not_updated"] as? [Any]) ?? []).compactMap { $0 as? String }.map { name in
            name.hasPrefix("heads/") ? String(name.dropFirst(6)) : name
        }
        if !left.isEmpty {
            notes.append("left as they were there (they had moved on): " + left.joined(separator: ", "))
        }
        if let deleted = (summary["deleted"] as? NSNumber)?.intValue ?? summary["deleted"] as? Int, deleted > 0 {
            notes.append("\(deleted) files deleted there, as they were here")
        }
        return notes
    }

    /// What zettyd dials for the Mac `--to` names: its Zetty's tailnet
    /// address. Its display name is the Mac's own Tailscale device too,
    /// which zettyd rightly refuses as "not a Zetty" (two-Mac run,
    /// 2026-12-29). Same matching as `remote run`.
    public static func serverPeer(for to: String, in machines: [RemoteMachine],
                                  now: Date) -> Result<String, RemoteRunRefusal> {
        RemoteRunPolicy.target(matching: to, in: machines, now: now).map(\.address)
    }

    public static func wakeWarning(machine: String, time: String) -> String {
        "Moved to \(machine) at \(time). Working here is fine: moving it back from \(machine) commits or "
            + "stashes this copy's changes (git) or refuses (no git)."
    }

    /// A project row's move tag; `attention` for a move to look at.
    public struct RowTag: Equatable, Sendable {
        public var text: String
        public var attention: Bool

        public init(text: String, attention: Bool) {
            self.text = text
            self.attention = attention
        }
    }

    public static func rowTag(_ mark: ProjectMoveMark?, movingTo: String?) -> RowTag? {
        if let movingTo { return RowTag(text: "Moving to \(movingTo)\u{2026}", attention: false) }
        guard let mark else { return nil }
        switch mark.state {
        case .moved: return RowTag(text: "Moved to \(mark.machine)", attention: false)
        case .uncertain: return RowTag(text: "May be on \(mark.machine)", attention: true)
        case .failed: return RowTag(text: "Move failed", attention: true)
        }
    }

    /// What an agent moving its own project is told to do first, as the
    /// agent core's `lines::write_prompt` words a handoff's request.
    public static func writePrompt(briefPath: String) -> String {
        "Write a handoff brief to \(briefPath) for a fresh session that will take over this work in this "
            + "directory. It starts with nothing but that file, so make it self-contained: the goal, what is "
            + "done and what is verified, decisions made and why, the files involved, anything uncommitted "
            + "or half-done, open questions, and the exact next step. Markdown, as long as it needs and no "
            + "longer. Write the file and stop there: this session ends once it exists."
    }

    /// The prompt a moved agent starts on, worded as the agent core's
    /// `lines::read_prompt`, so a move reads like any handoff.
    public static func readPrompt(briefPath: String) -> String {
        "Read the handoff brief at \(briefPath): a previous session working here wrote it for you. "
            + "Say in a few lines where things stand, then continue with its next step."
    }

    /// The line that starts a moved agent on its brief, as the agent core's
    /// `lines::launch_line` builds it (the pane already starts in its folder):
    /// the account's variable when the target has the same-named account,
    /// nothing (the target's default login) otherwise. nil for a harness
    /// that can't take a handoff or a path that can't be typed.
    public static func launchLine(harness: AgentKind, account: String?, briefPath: String,
                                  accounts: [AgentAccount], home: String) -> String? {
        let command: String
        switch harness {
        case .claude: command = "claude"
        case .codex: command = "codex"
        default: return nil
        }
        guard ShellQuote.isTypeable(briefPath), !briefPath.contains("\\") else { return nil }
        var prefix = ""
        if let handle = account?.lowercased(),
           let match = accounts.first(where: {
               $0.agentID == harness.rawValue && ($0.name.lowercased() == handle || $0.id == handle)
           }) {
            for (key, value) in AgentAccountResolver.resolution(for: match, home: home).env.sorted(by: { $0.key < $1.key })
            where ShellQuote.isTypeable(value) {
                prefix += "\(key)=\(ShellQuote.singleQuoted(value)) "
            }
        }
        return prefix + command + " " + ShellQuote.singleQuoted(readPrompt(briefPath: briefPath))
    }

    /// The layout the project opens with on the target: agent panes start
    /// their harness on their brief; panes outside the project open at its
    /// root (`relocatedPanes` lists them); shell panes start nothing (a
    /// command they ran, a dev server, is not restarted on another Mac).
    public static func targetLayout(_ m: MoveManifest, briefPaths: [Int: [Int: String]],
                                    accounts: [AgentAccount], home: String) -> LayoutTemplate {
        var out = m.layout
        for t in out.tabs.indices {
            var leaf = 0
            out.tabs[t].root = rewrite(out.tabs[t].root, leaf: &leaf) { index, workingDir in
                let dir = workingDir.hasPrefix("/") ? "." : workingDir
                guard let agent = m.agents.first(where: { $0.tab == t && $0.leaf == index }),
                      let path = briefPaths[t]?[index] else {
                    return .pane(workingDir: dir, command: nil)
                }
                let line = launchLine(harness: agent.harness, account: agent.account, briefPath: path,
                                      accounts: accounts, home: home)
                return .pane(workingDir: dir, command: line)
            }
        }
        return out
    }

    /// Panes whose folder is outside the project: they open at its root on
    /// the target.
    public static func relocatedPanes(_ layout: LayoutTemplate) -> [(tab: Int, leaf: Int, workingDir: String)] {
        var found: [(tab: Int, leaf: Int, workingDir: String)] = []
        for (t, tab) in layout.tabs.enumerated() {
            var leaf = 0
            _ = rewrite(tab.root, leaf: &leaf) { index, workingDir in
                if workingDir.hasPrefix("/") { found.append((t, index, workingDir)) }
                return .pane(workingDir: workingDir, command: nil)
            }
        }
        return found
    }

    /// Each pane, depth first, replaced by `pane(leafIndex, workingDir)`.
    private static func rewrite(_ node: TemplateNode, leaf: inout Int,
                                _ pane: (Int, String) -> TemplateNode) -> TemplateNode {
        switch node {
        case .pane(let workingDir, _):
            defer { leaf += 1 }
            return pane(leaf, workingDir)
        case .split(let direction, let ratio, let first, let second):
            let a = rewrite(first, leaf: &leaf, pane)
            let b = rewrite(second, leaf: &leaf, pane)
            return .split(direction: direction, ratio: ratio, first: a, second: b)
        }
    }
}
