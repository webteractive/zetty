import Foundation

/// A command line Zetty types into a pane's shell itself: a startup command,
/// a template's, an agent resume after a wake or a restart, or hibernation's
/// `exit`.
public enum ShellLine {
    /// Ctrl-E then Ctrl-U: whatever already sits on the command line is
    /// cleared first (bash's Ctrl-U kills only BEFORE the cursor, hence the
    /// Ctrl-E). Keys typed into a pane before its shell was ready were once
    /// glued to a woken project's resume line, and zsh ran `iocd '…' &&
    /// claude --resume …` (2026-12-28). Before the shell reads, the same two
    /// bytes reach the tty's line editing, where Ctrl-U kills the line too.
    public static let clearPrefix = "\u{05}\u{15}"

    /// What is typed for `command`.
    public static func typed(_ command: String) -> String {
        clearPrefix + command + "\r"
    }
}
