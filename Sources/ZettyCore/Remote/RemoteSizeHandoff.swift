import Foundation

/// How a pane shown on two Macs gets the size of the screen in use.
///
/// zmx gives a session the size of the client that typed last, and sends the
/// same output to every client. A program draws for that one size, so the
/// other Mac's window, at another size, lays the output on the wrong rows and
/// columns. Taking the size back is two keys from the screen in use; a clean
/// view is a restart of that screen's attach, which clears it and replays
/// zmx's own copy, drawn at the new size. See `remote-machines.md`.
public enum RemoteSizeHandoff {
    /// Space, then Backspace. zmx 0.8.1 forwards only plain keys from a client
    /// that didn't type last (letters, space, Backspace, Tab, Enter) and drops
    /// escapes, control keys and focus reports, so this is the quietest input
    /// that switches the size. It cancels itself out in a prompt or a text
    /// field, and leaves Claude Code's permission menu where it was.
    public static let claim = " \u{7F}"

    /// How long the program gets to redraw at the new size before the screen
    /// is repainted from zmx's copy: at least `settle`, then until its output
    /// has been `quiet` that long, but never past `settleLimit`. Claude Code
    /// on a long conversation can still be redrawing at 0.4s, and a repaint
    /// then replays a half-drawn screen that stays until a key (2026-11-16).
    public static let settle: TimeInterval = 0.4
    public static let quiet: TimeInterval = 0.15
    public static let settleLimit: TimeInterval = 2.5

    /// Whether the pointer moving over a pane claims its size: only in the
    /// Zetty in use (frontmost, its window key). The terminal view tracks the
    /// pointer even when Zetty is in the background, so with Screen Sharing in
    /// front one pointer crossed both Macs' windows and flipped the pane
    /// between them, each time with a full repaint (2026-11-16).
    public static func pointerClaims(appActive: Bool, windowKey: Bool) -> Bool {
        appActive && windowKey
    }

    /// Clears the screen and its scrollback: what a repaint prints just
    /// before its replay (`SessionPersistence.clearScreenEscaped` is the same
    /// for a `printf` format).
    public static let clearScreen = "\u{1B}[H\u{1B}[2J\u{1B}[3J"

    /// What a viewing Mac's Zetty types into a remote pane's relay when the
    /// pane gains focus: an APC string, which no key produces. The relay
    /// strips it and never forwards it.
    public static let focusMarker = "\u{1B}_zetty-focus\u{1B}\\"

    /// Removes every focus marker from a chunk of the relay's input. `focused`
    /// says whether there was one.
    public static func splitFocus(_ chunk: Data) -> (input: Data, focused: Bool) {
        strip(focusMarker, from: chunk)
    }

    /// What a viewing Mac's Zetty types into a remote pane's relay as the
    /// pane goes off screen and back (a tab switched away, the window
    /// minimized or covered): APC strings, which no key produces. The relay
    /// strips them, and tells a serving Mac that offers
    /// `RemoteFeature.viewVisibility`: a server pane's session takes the
    /// smallest size among the views shown.
    public static let hiddenMarker = "\u{1B}_zetty-hidden\u{1B}\\"
    public static let shownMarker = "\u{1B}_zetty-shown\u{1B}\\"

    /// Removes every visibility marker from a chunk of the relay's input.
    /// `shown` is the last one's, nil without one.
    public static func splitVisibility(_ chunk: Data) -> (input: Data, shown: Bool?) {
        let hidden = Data(hiddenMarker.utf8), shown = Data(shownMarker.utf8)
        let lastHidden = chunk.range(of: hidden, options: .backwards)?.lowerBound
        let lastShown = chunk.range(of: shown, options: .backwards)?.lowerBound
        let state: Bool? = switch (lastHidden, lastShown) {
        case (nil, nil): nil
        case (nil, _): true
        case (_, nil): false
        case let (h?, s?): s > h
        }
        guard state != nil else { return (chunk, nil) }
        return (strip(shownMarker, from: strip(hiddenMarker, from: chunk).0).0, state)
    }

    /// What a server pane's `zetty-rs session attach` prints, when
    /// `sharedMarkerVariable` is set, once the holder says the session takes
    /// the smallest size among the views shown: the serving Mac then drops
    /// the take-over (`ServedViewSizing`). An older holder takes the size of
    /// the last attach or resize, and its attach prints nothing.
    public static let sharedMarker = "\u{1B}_zetty-shared\u{1B}\\"
    public static let sharedMarkerVariable = "ZETTY_MARK_SHARED"

    /// What the serving Mac prints just before its `zmx attach` starts, after
    /// any scrollback replay (`RemoteServedAttach`): an APC string, which a
    /// terminal ignores. The relay strips it and from then on counts output
    /// as the program's. A serving Mac that prints it says so in its hello
    /// (`RemoteFeature.attachMarker`).
    public static let attachMarker = "\u{1B}_zetty-attach\u{1B}\\"

    /// `attachMarker` for a `printf` format.
    static let attachMarkerEscaped = "\\033_zetty-attach\\033\\\\"

    /// How long a claim waits for the serving Mac's attach to start before
    /// settling as if no marker were coming: a replay of several MB over a
    /// slow path, or a marker split across two reads.
    public static let attachLimit: TimeInterval = 10

    /// Removes every attach marker from a chunk of the session's output.
    /// `started` says whether there was one.
    public static func splitAttach(_ chunk: Data) -> (output: Data, started: Bool) {
        strip(attachMarker, from: chunk)
    }

    static func strip(_ marker: String, from chunk: Data) -> (Data, Bool) {
        let marker = Data(marker.utf8)
        guard chunk.range(of: marker) != nil else { return (chunk, false) }
        var rest = chunk[...]
        var kept = Data()
        while let found = rest.range(of: marker) {
            kept.append(rest[rest.startIndex ..< found.lowerBound])
            rest = rest[found.upperBound...]
        }
        kept.append(rest)
        return (kept, true)
    }
}

/// A relay's side of the handoff: whether its screen drives the session's
/// size, and the frames that take it back. Pure, so the relay's loop only
/// sends what this returns.
public struct RelaySizeDriver: Sendable {
    /// This screen typed last since attaching, or since the server said the
    /// size moved.
    public private(set) var drives = false
    /// The serving Mac prints `RemoteSizeHandoff.attachMarker` as its attach
    /// starts (its hello said so). Set per connection.
    public var expectsAttachMarker = false
    /// The serving Mac takes `visibility` frames (`RemoteFeature.viewVisibility`).
    /// Set per connection.
    public var sendsVisibility = false
    /// Whether the view is on screen, as the viewing Zetty last said.
    private var shown = true
    /// When this screen claimed the size, while its repaint is pending.
    private var claimedAt: Date?
    private var lastOutput: Date?
    /// The serving Mac is replaying, its attach not started yet: after an
    /// attach and after each repaint, until the marker.
    private var awaitingAttach = false
    private var attachStartedAt: Date?

    public init() {}

    /// A first attach takes the size at once: the pane was just opened here.
    /// A reconnect waits for focus or a key, since the user may be at the
    /// other Mac.
    public mutating func attached(first: Bool, now: Date) -> [TerminalFrame] {
        drives = false
        claimedAt = nil
        // A marker in the bytes that came with `attached` already started it.
        awaitingAttach = expectsAttachMarker && attachStartedAt == nil
        // A new attach starts out shown there.
        let hidden: [TerminalFrame] = sendsVisibility && !shown ? [.visibility(shown: false)] : []
        return hidden + (first ? takeSize(now: now) : [])
    }

    /// A new connection, before any of its bytes: forgets the last one's
    /// attach. Separate from `attached`, which comes after the bytes that
    /// arrived with it, a marker among them (review of 70c34a5).
    public mutating func connectionStarted() {
        awaitingAttach = false
        attachStartedAt = nil
    }

    /// The serving Mac's attach started: a claim sent before now waited in
    /// its pty and has been read.
    public mutating func attachStarted(now: Date) {
        awaitingAttach = false
        attachStartedAt = now
    }

    /// Input from the pane, focus markers included. Focus, or a key typed
    /// while another screen drives, takes the size before the key goes out.
    public mutating func input(_ chunk: Data, now: Date) -> [TerminalFrame] {
        let (rest, visible) = RemoteSizeHandoff.splitVisibility(chunk)
        let (input, focused) = RemoteSizeHandoff.splitFocus(rest)
        var frames: [TerminalFrame] = []
        if let visible, visible != shown {
            shown = visible
            if sendsVisibility { frames.append(.visibility(shown: visible)) }
        }
        if !drives, focused || !input.isEmpty { frames += takeSize(now: now) }
        if !input.isEmpty { frames.append(.data(input)) }
        return frames
    }

    /// The server says another screen typed.
    public mutating func sizeMoved() {
        drives = false
    }

    /// Output from the session reached this screen.
    public mutating func output(now: Date) {
        lastOutput = now
    }

    /// The repaint, once the program has had time to redraw at this size:
    /// past `settle`, with output since the claim that has then been quiet
    /// for `quiet`, or at `settleLimit` regardless.
    ///
    /// Silence since the claim is not a redraw done: the serving Mac's
    /// attach may not have started, with the claim still unread in its pty.
    /// A repaint restarts that attach and the claim goes with it, so a
    /// repaint that never heard back sends the claim again after itself
    /// (Glen, laptop opening a mini pane, 2026-11-17). That claim gets no
    /// repaint of its own: against a server with no attach marker, its
    /// repaint's replay is still arriving when one would fire, and it would
    /// throw the claim away again (review of 70c34a5).
    ///
    /// A serving Mac that marks its attach takes the guessing out: output
    /// before the marker is the scrollback replay, never the program, and
    /// the times count from the marker when it came after the claim. A
    /// replay still arriving at the limit once counted as the answer, and
    /// its repaint threw away the unread claim (release review,
    /// 2026-11-20). Once the attach has started the claim has been read, so
    /// the repaint goes without a second one.
    public mutating func due(now: Date) -> [TerminalFrame] {
        guard let claimedAt else { return [] }
        var marked = expectsAttachMarker
        if awaitingAttach {
            guard now >= claimedAt.addingTimeInterval(RemoteSizeHandoff.attachLimit) else { return [] }
            awaitingAttach = false
            marked = false
        }
        let start = max(claimedAt, attachStartedAt ?? claimedAt)
        guard now >= start.addingTimeInterval(RemoteSizeHandoff.settle) else { return [] }
        let answer = lastOutput.flatMap { $0 >= start ? $0 : nil }
        let quiet = answer.map { now >= $0.addingTimeInterval(RemoteSizeHandoff.quiet) } ?? false
        guard quiet || now >= start.addingTimeInterval(RemoteSizeHandoff.settleLimit) else { return [] }
        self.claimedAt = nil
        // The repaint restarts the serving Mac's attach, replay first.
        awaitingAttach = expectsAttachMarker
        return answer == nil && !marked ? [.repaint, .data(Data(RemoteSizeHandoff.claim.utf8))] : [.repaint]
    }

    private mutating func takeSize(now: Date) -> [TerminalFrame] {
        drives = true
        claimedAt = now
        return [.data(Data(RemoteSizeHandoff.claim.utf8))]
    }
}

/// The serving Mac's side of one relay's view of a pane: what of the relay's
/// input reaches the attach, and whether the take-over runs. Pure, so
/// `RemoteServer` only does what this returns.
public struct ServedViewSizing: Sendable {
    /// A server pane's attach, resized rather than typed at
    /// (`RemoteAttachPlan.sizeByResize`).
    public let sizeByResize: Bool
    /// Its holder sizes the session to the smallest view shown, so no screen
    /// takes the size over.
    public private(set) var shared = false

    public init(sizeByResize: Bool) {
        self.sizeByResize = sizeByResize
    }

    /// Output from the attach, without the shared marker (each attach prints
    /// it, a repaint's too).
    public mutating func output(_ chunk: Data) -> Data {
        guard sizeByResize else { return chunk }
        let (rest, found) = RemoteSizeHandoff.strip(RemoteSizeHandoff.sharedMarker, from: chunk)
        if found { shared = true }
        return rest
    }

    /// Input from the relay: what to write to the attach, and whether this
    /// screen may now drive the size. A shared size drops the relay's claim,
    /// which an older relay still sends.
    public func input(_ chunk: Data) -> (write: Data?, takesSize: Bool) {
        guard shared else { return (chunk, true) }
        return (chunk == Data(RemoteSizeHandoff.claim.utf8) ? nil : chunk, false)
    }

    /// A resize from the relay hands this screen the size.
    public var takesSizeOnResize: Bool { !shared }
    /// A repaint restarts the attach. A shared size needs none: the holder
    /// sends each view the screen again when the size changes.
    public var repaints: Bool { !shared }

    /// What to write to the attach as the relay's view goes on or off screen.
    /// Nothing for zmx, which would hand it to the program.
    public func visibility(shown: Bool) -> Data? {
        guard sizeByResize else { return nil }
        return Data((shown ? RemoteSizeHandoff.shownMarker : RemoteSizeHandoff.hiddenMarker).utf8)
    }
}
