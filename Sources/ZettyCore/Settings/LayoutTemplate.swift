import Foundation

/// A saved tab/split arrangement: each pane carries a working directory
/// relative to the project root (`"."` = the root; out-of-root cwds stay
/// absolute) and an optional startup command. One template per project (in
/// `.zetty/project.json`) or one global default — not a named catalog; see
/// `docs/plans/2026-07-04-layout-templates-design.md`.
public struct LayoutTemplate: Codable, Sendable, Equatable {
    public var schemaVersion: Int
    public var tabs: [TemplateTab]

    public init(schemaVersion: Int = 1, tabs: [TemplateTab]) {
        self.schemaVersion = schemaVersion
        self.tabs = tabs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        schemaVersion = try c.decodeIfPresent(Int.self, forKey: .schemaVersion) ?? 1
        tabs = try c.decodeIfPresent([TemplateTab].self, forKey: .tabs) ?? []
    }
}

public struct TemplateTab: Codable, Sendable, Equatable {
    public var root: TemplateNode

    public init(root: TemplateNode) {
        self.root = root
    }
}

/// A pane or a split — mirrors `SurfaceNode`, but panes carry root-relative
/// cwds + commands instead of live `Surface`s. Coded with an explicit `type`
/// discriminator ("pane"/"split") so hand-authored JSON stays readable.
public indirect enum TemplateNode: Codable, Sendable, Equatable {
    case pane(workingDir: String, command: String?)
    case split(direction: SplitDirection, ratio: Double, first: TemplateNode, second: TemplateNode)

    private enum CodingKeys: String, CodingKey {
        case type, workingDir, command, direction, ratio, first, second
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "pane":
            self = .pane(
                workingDir: try c.decodeIfPresent(String.self, forKey: .workingDir) ?? ".",
                command: try c.decodeIfPresent(String.self, forKey: .command))
        case "split":
            self = .split(
                direction: try c.decode(SplitDirection.self, forKey: .direction),
                ratio: try c.decodeIfPresent(Double.self, forKey: .ratio) ?? 0.5,
                first: try c.decode(TemplateNode.self, forKey: .first),
                second: try c.decode(TemplateNode.self, forKey: .second))
        case let other:
            throw DecodingError.dataCorruptedError(
                forKey: .type, in: c, debugDescription: "unknown node type \"\(other)\"")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .pane(let workingDir, let command):
            try c.encode("pane", forKey: .type)
            try c.encode(workingDir, forKey: .workingDir)
            try c.encodeIfPresent(command, forKey: .command)
        case .split(let direction, let ratio, let first, let second):
            try c.encode("split", forKey: .type)
            try c.encode(direction, forKey: .direction)
            try c.encode(ratio, forKey: .ratio)
            try c.encode(first, forKey: .first)
            try c.encode(second, forKey: .second)
        }
    }
}
