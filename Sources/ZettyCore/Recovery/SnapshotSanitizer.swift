import Foundation

/// Makes a captured VT stream safe to replay into a fresh shell.
///
/// `zmx history --vt` reproduces the bytes the pane emitted, and a full-screen
/// agent that was killed by the power-off never got to undo its terminal
/// modes. Its snapshot therefore carries one each of `?1049h` (alternate
/// screen), `?1000h`/`?1002h`/`?1003h`/`?1006h` (mouse reporting) and `?2004h`
/// (bracketed paste), with no matching resets.
///
/// Replaying that verbatim leaves the pane hostile: the shell runs inside the
/// alternate screen (so the replay is invisible in scrollback) and mouse
/// reporting stays ON with no TUI to consume it, so every pointer movement
/// types an escape sequence at the prompt. Observed for real — a recovered
/// pane filled with `zsh: command not found: 39`, and the mouse bytes
/// interleaved with the resume command being typed into it, so that pane's
/// agent never came back.
///
/// The fix is to keep the drawing and drop the mode changes: DEC private mode
/// sequences are stripped, and a short reset trailer is appended.
public enum SnapshotSanitizer {

    /// Reset appended after the stripped stream: scroll margins, character
    /// attributes, cursor visibility, and mouse reporting off. Belt and braces
    /// — stripping already removes the enables; this also covers a stream that
    /// set them in a form the scanner doesn't recognise. The margin reset is
    /// wrapped in save/restore cursor (`ESC 7` … `ESC 8`) because setting the
    /// margins also homes the cursor: bare, it sent the divider to row 1 and
    /// the shell's first prompt, which clears to the end of the screen, wiped
    /// the whole replay. It ends on a fresh line, so the divider printed next gets a row of its
    /// own instead of trailing the old prompt.
    static let resetTrailer = "\u{1B}7\u{1B}[r\u{1B}8\u{1B}[0m\u{1B}[?25h"
        + "\u{1B}[?1000l\u{1B}[?1002l\u{1B}[?1003l\u{1B}[?1006l\u{1B}[?2004l\r\n"

    /// Strips every DEC private mode set/reset (`ESC [ ? … h` / `… l`) and any
    /// scroll-region change (`ESC [ … r`), then appends `resetTrailer`.
    ///
    /// Text, cursor positioning and SGR colour are untouched (bar the one
    /// closing cursor position zmx appends, see below), so the replayed
    /// screen looks the same — it just no longer reconfigures the terminal it
    /// lands in. Stripping resets as well as sets is deliberate: a static
    /// replay needs neither, and a lone reset for a mode we removed the set
    /// for is noise.
    public static func sanitized(snapshot data: Data) -> Data {
        var out = Data(capacity: data.count + resetTrailer.utf8.count)
        var lastCursorPosition: Range<Int>?
        let bytes = [UInt8](data)
        var i = 0
        while i < bytes.count {
            guard bytes[i] == 0x1B, i + 1 < bytes.count, bytes[i + 1] == 0x5B else {  // ESC [
                out.append(bytes[i])
                i += 1
                continue
            }
            // Scan the parameter bytes of a CSI sequence.
            var j = i + 2
            let isPrivate = j < bytes.count && bytes[j] == 0x3F   // '?'
            if isPrivate { j += 1 }
            while j < bytes.count, (0x30...0x39).contains(bytes[j]) || bytes[j] == 0x3B { j += 1 }
            guard j < bytes.count else {
                // Truncated escape at the end of the capture — emit as-is.
                out.append(contentsOf: bytes[i...])
                break
            }
            let final = bytes[j]
            let dropped = (isPrivate && (final == 0x68 || final == 0x6C))   // ?…h / ?…l
                || (!isPrivate && final == 0x72)                            // …r (scroll region)
            if dropped {
                i = j + 1
            } else {
                if !isPrivate && (final == 0x48 || final == 0x66) {   // …H / …f (cursor position)
                    lastCursorPosition = out.count..<(out.count + j + 1 - i)
                }
                out.append(contentsOf: bytes[i...j])
                i = j + 1
            }
        }
        // zmx ends `history --vt` with one absolute cursor position for the
        // old screen. Replayed below scrollback it counts from the wrong top
        // and puts the cursor rows up, over the replay; with nothing visible
        // after it, dropping it leaves the cursor where the text ended.
        if let position = lastCursorPosition, isInvisible(out[position.upperBound...]) {
            out.removeSubrange(position)
        }
        out.append(contentsOf: Array(resetTrailer.utf8))
        return out
    }

    /// True when `tail` holds nothing that draws: only escape sequences
    /// (CSI, OSC, two-byte) and whitespace.
    static func isInvisible(_ tail: Data) -> Bool {
        let bytes = [UInt8](tail)
        var i = 0
        while i < bytes.count {
            let b = bytes[i]
            if b == 0x20 || b == 0x0D || b == 0x0A { i += 1; continue }
            guard b == 0x1B, i + 1 < bytes.count else { return false }
            switch bytes[i + 1] {
            case 0x5B:   // CSI: parameters/intermediates, then a final byte
                var j = i + 2
                while j < bytes.count, !(0x40...0x7E).contains(bytes[j]) { j += 1 }
                i = j + 1
            case 0x5D:   // OSC: up to BEL or ESC \
                var j = i + 2
                while j < bytes.count, bytes[j] != 0x07,
                      !(bytes[j] == 0x1B && j + 1 < bytes.count && bytes[j + 1] == 0x5C) { j += 1 }
                i = j < bytes.count && bytes[j] == 0x07 ? j + 1 : j + 2
            default:
                i += 2
            }
        }
        return true
    }
}
