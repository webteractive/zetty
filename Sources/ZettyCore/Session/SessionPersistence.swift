import Foundation

/// Pure helpers for zmx-backed session preservation.
///
/// One zmx session per pane, named from the surface's persistent UUID so a
/// relaunch (which restores the same UUIDs from `workspace.json`) reattaches
/// each pane to its own still-running session. All process IO lives in the app
/// layer; this type only builds names/commands and parses output.
public enum SessionPersistence {

    /// Session names are `zetty-<first 8 uuid hex chars, lowercased>`.
    public static let namePrefix = "zetty-"

    /// The 8-hex short id derived from a surface UUID — the session-name
    /// suffix, and the pane id the `zetty` CLI addresses.
    public static func shortID(for surfaceID: UUID) -> String {
        let hex = surfaceID.uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        return String(hex.prefix(8))
    }

    public static func sessionName(for surfaceID: UUID) -> String {
        namePrefix + shortID(for: surfaceID)
    }

    /// Printed after a restart snapshot is replayed, so the replayed screen is
    /// not mistaken for a live process (dim, one line).
    public static let restoreDivider = "── restored after restart ──"

    /// Printed instead after the screen of a pane moved onto the bundled zmx
    /// is replayed (`SnapshotKind.moved`): nothing restarted, the old session
    /// was ended on purpose.
    public static let movedDivider = "── moved to the bundled zmx ──"
    /// Under a pane's screen replayed after `zetty migrate` moved it from
    /// zmx onto Zetty's server (`ServerPanes.replaying`).
    public static let serverMovedDivider = "── moved to Zetty's server ──"

    /// Why a pane's screen is being replayed from a file, which picks the
    /// divider printed after it. The wrapper's fourth argument.
    public enum SnapshotKind: String, Sendable {
        /// Restart recovery: the session died with a power-off.
        case restart
        /// The pane moved onto the bundled zmx (`ZmxMigrationPolicy`).
        case moved
    }

    /// The wrapper's file name, in `~/.zetty/`.
    public static let restoreScriptName = "scrollback-restore.sh"

    /// Ends a wrapper's `zmx attach` so the wrapper repaints the pane: it
    /// clears the screen and scrollback, replays `zmx history --vt` and
    /// attaches again (`RemoteSizeHandoff`). Only the wrapper's own attach
    /// may get it (`ZmxAttachProcesses.repaintablePIDs`).
    public static let repaintSignal = SIGUSR1

    /// Contents of the generated scrollback-restore wrapper
    /// (`~/.zetty/scrollback-restore.sh`; the app layer writes it). Replays
    /// the session's full scrollback (attributes intact) into the surface as
    /// ordinary output, then attaches. It stays as the attach's parent, so an
    /// attach ended by `repaintSignal` can be restarted from a clean screen;
    /// any other exit ends the wrapper with the attach's status, as the old
    /// `exec` did. A repaint re-checks the session first, because `zmx attach`
    /// would create a missing one.
    ///
    /// Two sources, chosen by the optional third argument: a restart-recovery
    /// snapshot file (the session is known dead), otherwise `zmx history --vt`
    /// for the live session. A snapshot printed here alone came back blank:
    /// the attach creates a brand-new session, whose first draw clears the
    /// screen. So with the session shell in play (`ZETTY_SESSION_SHELL` set)
    /// the file is printed once, for scrollback, and handed to the new
    /// session as `ZETTY_RESTORE_SNAPSHOT`; `sessionShellContents` replays it
    /// inside the session, prints the divider and deletes it. Without the
    /// session shell the file is printed, deleted and followed by the divider
    /// here, as before. The optional fourth argument says why it is replayed:
    /// `moved` (a pane moved onto the bundled zmx, `movedDivider`, handed on
    /// as `restoreKindVariable`), anything else a restart (`restoreDivider`). `unset ZMX_SESSION` covers the inherited-session hazard
    /// (see `attachCommand`) for both zmx invocations. A missing session (new
    /// pane) prints nothing — stderr is suppressed — and attach creates it as
    /// before.
    public static let restoreScriptContents = """
    #!/bin/sh
    # Zetty scrollback restore (generated; do not edit — rewritten on launch).
    # $1 = zmx path, $2 = session name, $3 = optional restart snapshot file,
    # $4 = why it is replayed (moved, else a restart).
    unset ZMX_SESSION
    export \(noDetachKey)
    if [ -n "$3" ] && [ -f "$3" ]; then
      cat "$3"
      if [ -n "$ZETTY_SESSION_SHELL" ]; then
        export ZETTY_RESTORE_SNAPSHOT="$3"
        \(restoreKindVariable)=$4
        export \(restoreKindVariable)
      else
        rm -f "$3"
        if [ "$4" = \(SnapshotKind.moved.rawValue) ]; then
          printf '\\033[2m\(movedDivider)\\033[0m\\n'
        else
          printf '\\033[2m\(restoreDivider)\\033[0m\\n'
        fi
      fi
    else
      "$1" history "$2" --vt 2>/dev/null
    fi
    while :; do
      "$1" attach "$2"
      status=$?
      unset ZETTY_RESTORE_SNAPSHOT \(restoreKindVariable)
      [ "$status" = \(128 + repaintSignal) ] || exit "$status"
      stty sane 2>/dev/null
      if replay=\(fetchReplay); then
        printf '\(clearScreenEscaped)%s' "${replay%x}"
      else
        "$1" list 2>/dev/null | grep -Fq "name=$2\t" || exit 0
        printf '\(clearScreenEscaped)'
      fi
    done
    """

    /// Turns off zmx's own detach key, Ctrl+\\, for an attach Zetty runs.
    /// A detach ends the pane's command while the session lives on, so the
    /// pane shows "Process exited" over it, and the next key closes the
    /// pane. Inside a pane Ctrl+\\ belongs to the program (SIGQUIT, an
    /// editor binding), and Zetty detaches through its own lifecycle. zmx
    /// 0.8.1 and 1.0.1 read it; a session still run by 0.6.0 keeps the key
    /// until it ends (2026-11-20).
    static let noDetachKey = "ZMX_NO_DETACH_KEY=1"

    /// Why a handed-over snapshot is replayed (`SnapshotKind`'s raw value),
    /// from the wrapper to the new session's shell, which picks the divider.
    static let restoreKindVariable = "ZETTY_RESTORE_KIND"

    /// The session-shell wrapper's file name, in `~/.zetty/`.
    public static let sessionShellName = "session-shell.sh"

    /// What zmx starts as a NEW session's shell (the app writes it to
    /// `~/.zetty/session-shell.sh`; `attachCommand` hands it to zmx as
    /// `$SHELL`). zmx starts the shell with the attaching client's
    /// environment, so the shell inherited `noDetachKey`, which is for the
    /// client alone, and a zmx run inside the pane lost its own detach key,
    /// in every shell (security review of 9e58763..cb4df1b). This drops it,
    /// puts the real `SHELL` back, and execs the account's login shell as a
    /// login shell (`-zsh`, as zmx itself starts it). The daemon's command
    /// line is unchanged, so `ZmxDaemons` still finds it. An attach to a
    /// session that exists starts no shell and never runs this.
    ///
    /// A snapshot handed over by `restoreScriptContents` as
    /// `ZETTY_RESTORE_SNAPSHOT` is replayed here, inside the new session, then
    /// deleted and followed by its divider (`movedDivider` for a pane moved
    /// onto the bundled zmx, else `restoreDivider`), so the session's history
    /// (and `zetty capture`) holds it too. Both variables are dropped before
    /// the real shell starts.
    public static let sessionShellContents = """
    #!/bin/sh
    # Zetty session shell (generated; do not edit — rewritten on launch).
    # zmx runs it as a new session's $SHELL; it starts the real login shell.
    unset ZMX_NO_DETACH_KEY
    if [ -n "$ZETTY_RESTORE_SNAPSHOT" ] && [ -f "$ZETTY_RESTORE_SNAPSHOT" ]; then
      cat "$ZETTY_RESTORE_SNAPSHOT"
      rm -f "$ZETTY_RESTORE_SNAPSHOT"
      if [ "$\(restoreKindVariable)" = \(SnapshotKind.moved.rawValue) ]; then
        printf '\\033[2m\(movedDivider)\\033[0m\\n'
      else
        printf '\\033[2m\(restoreDivider)\\033[0m\\n'
      fi
    fi
    unset ZETTY_RESTORE_SNAPSHOT \(restoreKindVariable)
    SHELL=${ZETTY_SESSION_SHELL:-/bin/zsh}
    export SHELL
    unset ZETTY_SESSION_SHELL
    exec -a "-${SHELL##*/}" "$SHELL"
    """

    /// The wrapper and the real login shell for `attachCommand`.
    public struct SessionShell: Equatable, Sendable {
        public let wrapperPath: String
        public let loginShell: String
        public init(wrapperPath: String, loginShell: String) {
            self.wrapperPath = wrapperPath
            self.loginShell = loginShell
        }
    }

    /// `RemoteSizeHandoff.clearScreen` for a `printf` format.
    static let clearScreenEscaped = "\\033[H\\033[2J\\033[3J"

    /// Shell for a repaint's replay, `$1` the zmx path and `$2` the session:
    /// `zmx history --vt` into a variable, with an `x` after it so `$(…)`
    /// keeps its trailing newlines (strip it with `${replay%x}`), and
    /// history's own exit status. The replay is fetched BEFORE the screen
    /// is cleared, so the pane keeps its old view while zmx answers instead
    /// of going blank. A history that works also says the session is still
    /// there: zmx exits 1 for one that has gone and never creates one. Only
    /// a failure falls back to `zmx list`, which is slow: a second for each
    /// session that runs another zmx version, 4s on the mini (2026-11-17).
    static let fetchReplay = #"$("$1" history "$2" --vt 2>/dev/null; s=$?; printf x; exit $s)"#

    /// The ghostty `command` value that runs the pane inside its zmx session.
    /// zmx attach creates the session (running the user's shell) if missing.
    ///
    /// With a `restoreScriptPath`, the pane instead runs the wrapper script,
    /// which replays the session's scrollback history before attaching. The
    /// invocation is plain space-separated tokens — ghostty's `command`
    /// parser can't be relied on for quote grouping, so nothing may need
    /// quoting (paths with spaces are already unsupported by the bare form).
    /// `snapshotPath` (restart recovery) is appended as a fourth token and is
    /// subject to the same no-spaces rule.
    ///
    /// ZMX_SESSION is unset first (by `env -u` here, by the script there),
    /// and zmx's detach key is turned off (`noDetachKey`):
    /// when Zetty itself was launched from a zmx-backed terminal (e.g.
    /// Supacode), every pane inherits that variable, and `zmx attach` run
    /// "inside" a session kills it instead of attaching the target (or
    /// errors out if it's already gone).
    public static func attachCommand(
        zmxPath: String,
        surfaceID: UUID,
        restoreScriptPath: String? = nil,
        snapshotPath: String? = nil,
        snapshotKind: SnapshotKind = .restart,
        sessionShell: SessionShell? = nil
    ) -> String {
        let session = sessionName(for: surfaceID)
        // A session this attach creates starts its shell through the wrapper.
        let shell = sessionShell.map { "ZETTY_SESSION_SHELL=\($0.loginShell) SHELL=\($0.wrapperPath) " } ?? ""
        guard let script = restoreScriptPath else {
            return "/usr/bin/env -u ZMX_SESSION \(noDetachKey) \(shell)\(zmxPath) attach \(session)"
        }
        var command = (shell.isEmpty ? "" : "/usr/bin/env \(shell)") + "/bin/sh \(script) \(zmxPath) \(session)"
        // Fourth plain token; present only for a surface with a snapshot (the
        // recovery manifest named it, or it moved onto the bundled zmx), so an
        // ordinary launch renders exactly the command it did before.
        if let snapshotPath {
            command += " \(snapshotPath)"
            // Fifth token, only for a moved pane: a restart renders as before.
            if snapshotKind == .moved { command += " \(SnapshotKind.moved.rawValue)" }
        }
        return command
    }

    /// Parses full `zmx list` output into session name → root pid, for
    /// foreground-process resolution. Unparseable lines are skipped, and
    /// foreign sessions are dropped — same contract as `zettySessions`.
    public static func sessionPIDs(fromList output: String) -> [String: Int32] {
        var pids: [String: Int32] = [:]
        for line in output.split(separator: "\n") {
            var name: String?
            var pid: Int32?
            for token in line.split(whereSeparator: { $0 == "\t" || $0 == " " }) {
                if token.hasPrefix("name=") { name = String(token.dropFirst(5)) }
                if token.hasPrefix("pid=") { pid = Int32(token.dropFirst(4)) }
            }
            // OURS ONLY, exactly like `zettySessions` below. zmx is shared
            // with other tools, so `zmx list` is not a list of Zetty's panes;
            // a foreign session kept here reaches the task manager, where
            // nothing owns it and it renders as an ORPHAN — the one row killed
            // with no confirmation.
            if let name, let pid, name.hasPrefix(namePrefix) { pids[name] = pid }
        }
        return pids
    }

    /// The probe's session → shell pid map: what `zmx list` gave, plus every
    /// wanted session it left out, from that session's daemon in the process
    /// table (a session of another zmx version, which `list` may skip or name
    /// without a pid). A daemon with no child yet adds nothing.
    public static func sessionPIDs(listed: [String: Int32], daemons: [String: ZmxDaemon],
                                   wanted: Set<String>) -> [String: Int32] {
        var pids = listed
        for name in wanted where pids[name] == nil {
            if let shell = daemons[name]?.shellPID { pids[name] = shell }
        }
        return pids
    }

    /// Every one of our sessions full `zmx list` output names, reachable or
    /// not. zmx 1.0's `list --short` leaves out sessions whose daemon runs
    /// another version (measured 2026-11-13), so a caller that must see every
    /// session (the orphan reap, Settings) lists from the full output.
    public static func sessionNames(fromList output: String) -> [String] {
        output.split(separator: "\n").compactMap { line -> String? in
            let tokens = line.split(whereSeparator: { $0 == "\t" || $0 == " " })
            guard let name = tokens.first(where: { $0.hasPrefix("name=") })?.dropFirst(5),
                  name.hasPrefix(namePrefix) else { return nil }
            return String(name)
        }
    }

    /// Our sessions that `zmx list` could not talk to (`err=…`): since zmx 1.0
    /// that is a session whose daemon runs a different zmx version. Its pid
    /// then comes from the process table (`ZmxDaemons`), never from this list.
    public static func unreachableSessions(fromList output: String) -> [String] {
        output.split(separator: "\n").compactMap { line -> String? in
            let tokens = line.split(whereSeparator: { $0 == "\t" || $0 == " " })
            guard tokens.contains(where: { $0.hasPrefix("err=") }),
                  let name = tokens.first(where: { $0.hasPrefix("name=") })?.dropFirst(5),
                  name.hasPrefix(namePrefix) else { return nil }
            return String(name)
        }
    }

    /// Parses `zmx list --short` output into session names, keeping only ours.
    /// Tolerates blank lines and ignores foreign sessions.
    public static func zettySessions(fromList output: String) -> [String] {
        output
            .split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { $0.hasPrefix(namePrefix) }
    }

    /// Sessions in `existing` that no live surface owns — candidates for
    /// cleanup ("orphans"). `liveSurfaceIDs` are all surfaces across the
    /// whole workspace (every project/tab/pane).
    public static func orphans(existing: [String], liveSurfaceIDs: [UUID]) -> [String] {
        let owned = Set(liveSurfaceIDs.map(sessionName(for:)))
        return existing.filter { !owned.contains($0) }
    }

    /// Per-pane cwd file names (`<UUID>.cwd`, see `PaneCwdStore`) that no live
    /// surface owns — the file-side twin of `orphans(existing:liveSurfaceIDs:)`,
    /// so one reconciliation pass can clear both kinds of leftover.
    ///
    /// Anything that isn't a `<uuid>.cwd` name is left strictly alone: this
    /// drives deletion, so an unparseable name must never be treated as an
    /// orphan.
    public static func orphanCwdFiles(existing: [String], liveSurfaceIDs: [UUID]) -> [String] {
        let owned = Set(liveSurfaceIDs.map { $0.uuidString.lowercased() })
        return existing.filter { name in
            guard name.hasSuffix(cwdFileSuffix) else { return false }
            let stem = String(name.dropLast(cwdFileSuffix.count))
            guard UUID(uuidString: stem) != nil else { return false }
            return !owned.contains(stem.lowercased())
        }
    }

    public static let cwdFileSuffix = ".cwd"
}
