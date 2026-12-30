import Foundation

/// Wire protocol between the `Zetty` CLI and the app's control socket
/// (`~/.zetty/zetty.sock`): one JSON object per line, one request →
/// one response per connection. Pure and shared by both sides.

// MARK: - Requests

public enum ControlRequest: Equatable, Sendable {
    case status
    /// List the configured agent accounts. `probe` additionally asks each one
    /// who it is signed in as — a separate process per account, so it is
    /// opt-in rather than the default.
    case accounts(probe: Bool)
    case reload
    /// `zetty config`: list, read, set or unset an app or project setting.
    /// Response `.config`; a refusal is `.error`. Never shows a dialog.
    case config(ConfigCommand)
    /// Toggle the grid of running sessions. nil toggles; true/false set it
    /// explicitly, so a script can be idempotent. `profile` opens a saved tile
    /// view by name — an unknown name is an ERROR listing the known ones, the
    /// rule `--account` follows. Response `.ok`.
    case tiles(on: Bool?, profile: String?)
    /// Create a tile view (nil → the next free `Tiles N`), open it and bring
    /// the grid up. Response `.text` with the name it got.
    case tileNew(name: String?)
    /// Rename a saved view (case-insensitive lookup). `.ok`, or an error on a
    /// blank name or a collision.
    case tileRename(name: String, newName: String)
    /// Delete a saved view, closing it first if it is open. No confirmation —
    /// the CLI call IS the confirmation. The panes it showed are untouched. `.ok`.
    case tileDelete(name: String)
    /// Copy a saved view, slots and all. `newName` nil → `<name> copy`.
    /// Response `.text` with the copy's name.
    case tileDuplicate(name: String, newName: String?)
    /// Show the targeted pane's TAB in a tile. `slot` (1-based) fills that one;
    /// nil keeps a tab already in the view where it is, else fills the first
    /// hole, else splits the focused slot. `view` names the view to edit (it is
    /// opened); nil → the active view, or a new one when none is open. Does not
    /// bring the grid up. Response `.text` with the slot number.
    case tileAttach(target: PaneSelector, slot: Int?, view: String?)
    /// Empty a slot (1-based; nil → the focused tile's) — the pane keeps
    /// running. `collapse` also removes the slot and merges its split. `.ok`.
    case tileDetach(slot: Int?, collapse: Bool, view: String?)
    /// Split a slot (1-based; nil → the focused one) side by side, or stacked
    /// when `vertical` is false. Response `.text` with the new slot's number.
    case tileSplit(slot: Int?, vertical: Bool, view: String?)
    /// Open a project-less, ephemeral "scratch" terminal (plain shell, not
    /// persisted) in the Scratch sidebar section. Background by default; `focus`
    /// switches to it. Response `.pane` with the new pane's short id.
    case scratch(focus: Bool)
    /// Close and clear every scratch terminal at once. Response `.ok`.
    ///
    /// `force`: busy panes (anything but a bare shell in front) are REFUSED
    /// with an error naming them unless this is set. A socket request never
    /// raises a confirmation dialog — a modal on the main thread froze every
    /// zetty command until someone clicked it.
    case scratchClear(force: Bool = false)
    /// Inject input into a pane: `text` first (verbatim), then each key in
    /// `keys` (see `KeyNotation`), then a carriage return when `enter` is set.
    case send(target: PaneSelector, text: String?, enter: Bool, keys: [String])
    /// Open a new tab in the named project (nil → the active project). Background
    /// by default — the active project/tab and keyboard focus stay put; `focus`
    /// switches to the new tab. Response `.pane` with the new pane's short id.
    /// `account` names the agent account the new pane runs under (nil → the
    /// project's default). An unknown name is an ERROR, never a silent fallback
    /// to the default login — landing on the wrong account is the one mistake
    /// this feature exists to prevent.
    case newTab(project: String?, focus: Bool, account: String?)
    /// Add the directory at `path` (absolute — the CLI resolves relative paths
    /// against its own cwd) as a new project named `name` (nil → the
    /// directory's last path component). Added in the background by default;
    /// `focus` switches to it and spawns its pane. `space` files the project
    /// into an EXISTING Space; an unknown name is an error rather than an
    /// implicit create, so a typo cannot silently produce a second
    /// near-identical Space. The response is `.pane` with its first pane's
    /// short id.
    case addProject(path: String, name: String?, space: String?, focus: Bool)
    /// Clone the named project (nil → the active project) into an isolated
    /// APFS copy-on-write copy under ~/.zetty/clones, on its own git branch.
    /// `name` is the clone name (nil → next free "fork-N"). Background by
    /// default; `focus` switches to it. Response `.pane` with the clone's
    /// first pane's short id.
    case cloneProject(project: String?, name: String?, focus: Bool)
    /// Merge the named clone's SOURCE branch into the clone (update the clone;
    /// leave conflicts in the clone to resolve). Response `.text` with a
    /// summary, or `.error` for a refusal/failure.
    case updateClone(name: String)
    /// Land the named clone's work in its SOURCE: sync the source into the
    /// clone, then merge the clone into the source locally. Refuses on a dirty
    /// source and aborts cleanly if that merge conflicts. Response `.text`
    /// with a summary, or `.error`.
    case mergeClone(name: String)
    /// Sync the source into the named clone, then push the clone's branch to
    /// `origin` for a PR. Response `.text` with a summary, or `.error`.
    case pushClone(name: String)
    /// Remove the named project (case-insensitive), closing all of its
    /// tabs/panes and ending their zmx sessions (no confirmation dialog —
    /// the CLI call IS the confirmation). The last project can't be removed.
    /// For clones: `fetch` lands the clone's branch in the source repo before
    /// deleting, `discard` skips that; a clone with unsaved work refuses
    /// removal unless one of the two is passed.
    ///
    /// `force`: busy panes (anything but a bare shell in front) are REFUSED
    /// with an error naming them unless this is set. A socket request never
    /// raises a confirmation dialog — a modal on the main thread froze every
    /// zetty command until someone clicked it.
    case removeProject(name: String, fetch: Bool, discard: Bool, force: Bool = false)
    /// Create a new directory at `path` (which must NOT already exist) and add
    /// it as a project named `name` (nil → the last path component); `gitInit`
    /// runs `git init` in the new folder. Added in the background by default;
    /// `focus` switches to it. The response is `.pane` with the first pane's
    /// short id.
    case newProject(path: String, name: String?, gitInit: Bool, focus: Bool)
    /// Hibernate the named project (case-insensitive): free its sessions,
    /// processes, and panes, keeping its layout. Response `.ok`.
    ///
    /// `force`: busy panes (anything but a bare shell in front) are REFUSED
    /// with an error naming them unless this is set. A socket request never
    /// raises a confirmation dialog — a modal on the main thread froze every
    /// zetty command until someone clicked it. A Claude at rest that will
    /// hand off is not busy (`BusyPaneGate.handsOffQuietly`).
    ///
    /// `handoff`: each Claude or Codex pane compacts its conversation into
    /// a handoff first unless this is false (`--no-handoff`), for a caller
    /// that only wants the memory back. With any agent to ask the answer is
    /// `.ok` at once and the project is put away when they have compacted,
    /// or left awake if one cannot.
    ///
    /// `asker`: the pane whose agent sent this request (`--self`, the Claude
    /// mod's `/z-hibernate`). It is not refused as busy, and nothing is
    /// typed into it: it compacts its own conversation once its command has
    /// returned, and is waited on like the others. The answer is then
    /// `.text` with a `SelfCompaction`, which tells it
    /// whether to.
    case hibernateProject(name: String, force: Bool = false, handoff: Bool = true, asker: String? = nil)
    /// Wake the named hibernated project: each pane with a handoff resumes
    /// its compacted conversation, the rest get fresh shells; layout intact.
    /// `.ok`.
    ///
    /// `handoffs`: how the panes that left one come back, all of them alike
    /// (`--fresh`, `--shell`), with the whole layout put back. The
    /// hibernated project's own screen wakes it as one pane instead.
    ///
    /// `background`: wake it without selecting it, so the screen doesn't
    /// move. Another Mac's window sends it (phase 4); encoded only when set,
    /// so a plain wake reads the same on every build.
    case wakeProject(name: String, handoffs: HandoffWakeChoice = .resume, background: Bool = false)
    /// Create a Space (a user-defined sidebar section). `colorID` is a curated
    /// palette id and `glyph` an SF Symbol; both optional. Errors when the name
    /// is blank or already taken (case-insensitively). Response `.ok`.
    case newSpace(name: String, colorID: String?, glyph: String?)
    /// Rename a Space (case-insensitive lookup). `.ok`, or an error on a
    /// collision.
    case renameSpace(name: String, newName: String)
    /// Delete a Space. Its projects are KEPT — they fall back to
    /// Projects. `.ok`.
    case removeSpace(name: String)
    /// Move a project into a Space, or out of every Space when `space` is nil
    /// (`--none`). Errors for Home, Scratch, and clones. `.ok`.
    case moveToSpace(project: String, space: String?)
    /// Hibernate every project in the named Space (`hibernate --space`). `.ok`.
    /// `force` and `handoff` as for `hibernateProject`, across every project
    /// in the Space.
    case hibernateSpace(name: String, force: Bool = false, handoff: Bool = true)
    /// Wake every hibernated project in the named Space (`wake --space`). `.ok`.
    /// `handoffs` as for `wakeProject`, across every project in the Space.
    case wakeSpace(name: String, handoffs: HandoffWakeChoice = .resume)
    /// Close the targeted pane (its tab when it's the last pane), or the
    /// whole tab containing it when `wholeTab` is set.
    ///
    /// `force`: busy panes (anything but a bare shell in front) are REFUSED
    /// with an error naming them unless this is set. A socket request never
    /// raises a confirmation dialog — a modal on the main thread froze every
    /// zetty command until someone clicked it.
    case close(target: PaneSelector, wholeTab: Bool, force: Bool = false)
    /// Quit the app (bypasses the quit confirmation — the CLI call IS the
    /// confirmation). With `killSessions`, every preserved zmx session is
    /// killed first: a full shutdown, nothing survives to reattach. With
    /// `simulateRestart`, the power-off path runs first — snapshot, recovery
    /// manifest, then every session killed as a real restart would — so
    /// restart recovery can be verified without rebooting.
    ///
    /// `force`: when the quit would end sessions (any of the three flags, or
    /// preserve-sessions off) and panes are busy, it is refused unless set.
    ///
    /// `simulatePowerLoss`: write the rolling recovery checkpoint, then kill
    /// every session and quit WITHOUT the restart manifest — what a power cut
    /// leaves behind — so power-loss recovery can be verified without one.
    case quit(killSessions: Bool, simulateRestart: Bool, force: Bool = false, simulatePowerLoss: Bool = false)
    /// Split the targeted pane (vertical = side by side). Background by default —
    /// the split appears but keyboard focus stays on the current pane; `focus`
    /// moves focus to the new pane. Response `.pane` with the new pane's short id.
    case split(target: PaneSelector, vertical: Bool, focus: Bool, account: String?)
    /// Break the targeted pane out into a new tab inserted right after the
    /// current one. Background by default — the new tab is not selected; `focus`
    /// switches to it. The response is `.pane` with the moved pane's short id.
    /// Fails when the pane is the only one in its tab.
    case breakPane(target: PaneSelector, focus: Bool)
    /// Focus the targeted pane (selecting its project/tab). While the grid is
    /// up it focuses the pane's tile instead and never leaves the grid: a pane
    /// whose tab is not in the shown view is attached to it first (the
    /// `TilePlacement` rule).
    case focus(target: PaneSelector)
    /// Restart the targeted pane's agent (Claude or Codex) on its existing
    /// conversation, as the pane's ⟳ button does. `.ok` means the restart
    /// STARTED: the quit and resume run afterwards, behind the pane's cover.
    /// An agent in the middle of a turn is refused unless `force`.
    case restartAgent(target: PaneSelector, force: Bool = false)
    /// Hand the targeted pane's work to a fresh agent session (the core's handoff):
    /// its agent writes a brief, quits, and a new session under `to` starts
    /// on it, in the same pane. `to` nil is the same login; `claude` / `codex`
    /// a harness's default login; else an account name. `.ok` means it
    /// STARTED: the brief, the quit and the new session follow.
    ///
    /// `asking`: the pane's own agent sent this (the mod's `/z-handoff`).
    /// Nothing is typed into it, and the answer is `.text` with the prompt it
    /// must submit itself. `cancel` stops a handoff still waiting on its
    /// brief. An agent in the middle of a turn is refused unless `force`.
    case handoffAgent(target: PaneSelector, to: String? = nil, asking: Bool = false,
                      force: Bool = false, cancel: Bool = false)
    /// Move panes whose session runs an older zmx onto the bundled one
    /// (`zetty zmx migrate`): the pane whose short id starts with `pane`, or
    /// every such pane when nil. Without `force` the idle rule applies
    /// (`ZmxMigrationPolicy`) and busy panes are left, with the reason; with
    /// it they move too, ending what they run (an agent is still resumed).
    /// Answered with `.zmxMigration` at once; the moves follow, one at a time.
    case zmxMigrate(pane: String?, force: Bool = false)
    /// Move panes in zmx onto Zetty's server (`zetty migrate`): every
    /// project's, `project`'s, or the one pane whose short id starts with
    /// `pane`. Turns `zetty-server` on and switches the projects first;
    /// `dryRun` only says what it would do. Answered with `.serverMigration`
    /// before the panes move (`ServerMigration`).
    /// `asker` is the asking pane's surface id (`ZETTY_SURFACE`): never moved.
    case serverMigrate(pane: String?, project: String?, force: Bool = false, dryRun: Bool = false,
                       asker: String? = nil)
    /// Move `project`'s work to the Mac `to` (`zetty move`): its files, its
    /// agents' briefs and its layout; answered with `.move` once it has
    /// landed, failed or may have landed (`ProjectMove`). `dryRun` only
    /// plans it; `force` interrupts busy agents. `brief` is the asking
    /// agent's own brief, read by the CLI (≤ `ProjectMove.briefLimit`), for
    /// an agent moving its own project: `asker` is its pane.
    case moveProject(project: String, to: String, dryRun: Bool = false, force: Bool = false,
                     brief: String? = nil, asker: String? = nil)
    /// Bring a project whose move failed or may have landed back into use
    /// on this Mac (`zetty move --resume`).
    case moveResume(project: String)
    /// Sent by the moving Mac's app, through the remote channel, once its
    /// files landed here: open the project from move `id`'s manifest.
    /// `check` only asks whether it could, before anything is sent: `path`
    /// is where the files would land (the plan's), `id` the move to come.
    case moveIn(id: String, check: Bool = false, path: String? = nil)
    /// Open the targeted pane's project (its root; a scratch pane's working
    /// directory) in the configured `editor`, Finder without one. Response
    /// `.text` naming what was opened, and with what.
    case openInEditor(target: PaneSelector)
    /// The targeted pane's recent output (`lines` from the end; nil → all
    /// retained scrollback). Requires the pane's preserved zmx session.
    case capture(target: PaneSelector, lines: Int?)
    /// Peek a text file in the read-only overlay, scrolled to `line`. The path
    /// is absolute (the CLI resolves relative paths against its own cwd). The
    /// overlay belongs to the window, so there's no pane target — it presents
    /// over whatever project and tab are active. Response `.ok`.
    case viewFile(path: String, line: Int?, column: Int?)
    /// `zetty run` reporting that it is about to exec an agent under `account`
    /// in the pane `surface` (a `ZETTY_SURFACE` uuid string). Best-effort and
    /// advisory: the exec happens whether or not this is delivered, so the app
    /// being closed costs only the chip's accuracy. Response `.ok`.
    case accountRunning(surface: String, account: String)
    /// The other Macs as this app mirrors them, and the one shown. Response
    /// `.remote`.
    case remoteList
    /// Show another Mac's project in the window, as clicking it in the
    /// sidebar does. `machine` and `project` match a name (case-insensitive)
    /// or an id. Changes nothing on that Mac. Response `.ok`.
    case remoteOpen(machine: String, project: String)
    /// Back to this Mac's project, as it was left. Response `.ok`.
    case remoteClose
    /// For the `zetty attach` relay, which can't reach Zetty's own Tailscale
    /// node from its process: the app dials `address` (an admitted Mac's
    /// current address) through the node and hands the relay the connected
    /// descriptor with the reply (`SCM_RIGHTS`). Response `.ok` plus the
    /// descriptor, or `.error`. Not a CLI verb.
    case remoteConnect(address: String)
    /// `zetty remote sign-in`: a fresh Tailscale sign-in page for this Mac
    /// and its QR code, or why there's nothing to sign in. Response
    /// `.signIn`, or `.error` while Other Macs is off, connecting or failed.
    case remoteSignIn
    /// `zetty remote run <machine> <verb> …`: `request` for another Mac.
    /// This Mac's control socket answers it off its accept queue by sending
    /// `request` over the tailnet; the wrapper itself never crosses it.
    indirect case remoteRun(machine: String, request: ControlRequest)
}

extension ControlRequest {
    /// True for an unforced request that may end busy panes' sessions, which
    /// the app answers from a fresh `BusyPaneGate.Reading` rather than its
    /// cached map. `restart-agent` is not one: it reads the agent's own state.
    public var refusesBusyPanes: Bool {
        switch self {
        case .close(_, _, let force), .removeProject(_, _, _, let force),
             .hibernateProject(_, let force, _, _), .hibernateSpace(_, let force, _),
             .scratchClear(let force), .quit(_, _, let force, _):
            return !force
        default:
            return false
        }
    }

    /// True for a request answered from a fresh `BusyPaneGate.Reading`: the
    /// busy-gated ones, and a `handoff`, which must see the agent in its pane
    /// while the cached map is frozen (Zetty not frontmost), as it is when a
    /// script or another agent calls the CLI.
    public var takesForegroundReading: Bool {
        if case .handoffAgent(_, _, _, _, let cancel) = self { return !cancel }
        return refusesBusyPanes
    }
}

extension ControlRequest: Codable {
    private enum CodingKeys: String, CodingKey {
        case command, target, text, enter, keys, project, wholeTab, killSessions, simulateRestart, simulatePowerLoss, vertical, lines, path, name, gitInit, focus, fetch, discard, line, column, space, newName, color, icon, account, probe, surface, on, profile, slot, collapse, view, force, handoff, wake, asker, asking, cancel, machine, address, request, background, pane, config, dryRun, to, brief, id, check
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        // Absent means not forced: an older CLI never sends it, and the safe
        // reading of silence is "refuse if busy".
        func decodeForce() throws -> Bool {
            try container.decodeIfPresent(Bool.self, forKey: .force) ?? false
        }
        // Absent means the default, handoffs on: an older CLI never sends it.
        func decodeHandoff() throws -> Bool {
            try container.decodeIfPresent(Bool.self, forKey: .handoff) ?? true
        }
        // Absent, or a word a newer CLI knows and this build does not: resume.
        func decodeWake() throws -> HandoffWakeChoice {
            try container.decodeIfPresent(String.self, forKey: .wake)
                .flatMap(HandoffWakeChoice.init(rawValue:)) ?? .resume
        }
        switch try container.decode(String.self, forKey: .command) {
        case "status": self = .status
        case "accounts":
            self = .accounts(probe: try container.decodeIfPresent(Bool.self, forKey: .probe) ?? false)
        case "account-running":
            self = .accountRunning(
                surface: try container.decode(String.self, forKey: .surface),
                account: try container.decode(String.self, forKey: .account))
        case "reload": self = .reload
        case "config": self = .config(try container.decode(ConfigCommand.self, forKey: .config))
        case "remote-list": self = .remoteList
        case "remote-open":
            self = .remoteOpen(machine: try container.decode(String.self, forKey: .machine),
                               project: try container.decode(String.self, forKey: .project))
        case "remote-close": self = .remoteClose
        case "remote-sign-in": self = .remoteSignIn
        case "remote-connect":
            self = .remoteConnect(address: try container.decode(String.self, forKey: .address))
        case "remote-run":
            self = .remoteRun(machine: try container.decode(String.self, forKey: .machine),
                              request: try container.decode(ControlRequest.self, forKey: .request))
        // decodeIfPresent for the same reason `hibernated` and `live` use it:
        // an older standalone binary must not throw on a newer app's payload.
        case "tiles":
            self = .tiles(on: try container.decodeIfPresent(Bool.self, forKey: .on),
                          profile: try container.decodeIfPresent(String.self, forKey: .profile))
        case "tile-new":
            self = .tileNew(name: try container.decodeIfPresent(String.self, forKey: .name))
        case "tile-rename":
            self = .tileRename(name: try container.decode(String.self, forKey: .name),
                               newName: try container.decode(String.self, forKey: .newName))
        case "tile-delete":
            self = .tileDelete(name: try container.decode(String.self, forKey: .name))
        case "tile-duplicate":
            self = .tileDuplicate(name: try container.decode(String.self, forKey: .name),
                                  newName: try container.decodeIfPresent(String.self, forKey: .newName))
        case "tile-attach":
            self = .tileAttach(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                slot: try container.decodeIfPresent(Int.self, forKey: .slot),
                view: try container.decodeIfPresent(String.self, forKey: .view))
        case "tile-detach":
            self = .tileDetach(
                slot: try container.decodeIfPresent(Int.self, forKey: .slot),
                collapse: try container.decodeIfPresent(Bool.self, forKey: .collapse) ?? false,
                view: try container.decodeIfPresent(String.self, forKey: .view))
        case "tile-split":
            self = .tileSplit(
                slot: try container.decodeIfPresent(Int.self, forKey: .slot),
                vertical: try container.decodeIfPresent(Bool.self, forKey: .vertical) ?? true,
                view: try container.decodeIfPresent(String.self, forKey: .view))
        case "scratch": self = .scratch(focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false)
        case "scratch-clear": self = .scratchClear(force: try decodeForce())
        case "send":
            self = .send(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                text: try container.decodeIfPresent(String.self, forKey: .text),
                enter: try container.decodeIfPresent(Bool.self, forKey: .enter) ?? false,
                keys: try container.decodeIfPresent([String].self, forKey: .keys) ?? []
            )
        case "new-tab":
            self = .newTab(
                project: try container.decodeIfPresent(String.self, forKey: .project),
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false,
                account: try container.decodeIfPresent(String.self, forKey: .account)
            )
        case "add-project":
            self = .addProject(
                path: try container.decode(String.self, forKey: .path),
                name: try container.decodeIfPresent(String.self, forKey: .name),
                space: try container.decodeIfPresent(String.self, forKey: .space),
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false
            )
        case "new-space":
            self = .newSpace(
                name: try container.decode(String.self, forKey: .name),
                colorID: try container.decodeIfPresent(String.self, forKey: .color),
                glyph: try container.decodeIfPresent(String.self, forKey: .icon)
            )
        case "rename-space":
            self = .renameSpace(
                name: try container.decode(String.self, forKey: .name),
                newName: try container.decode(String.self, forKey: .newName)
            )
        case "remove-space":
            self = .removeSpace(name: try container.decode(String.self, forKey: .name))
        case "move-to-space":
            self = .moveToSpace(
                project: try container.decode(String.self, forKey: .project),
                space: try container.decodeIfPresent(String.self, forKey: .space)
            )
        case "hibernate-space":
            self = .hibernateSpace(name: try container.decode(String.self, forKey: .name),
                                   force: try decodeForce(), handoff: try decodeHandoff())
        case "wake-space":
            self = .wakeSpace(name: try container.decode(String.self, forKey: .name),
                              handoffs: try decodeWake())
        case "clone":
            self = .cloneProject(
                project: try container.decodeIfPresent(String.self, forKey: .project),
                name: try container.decodeIfPresent(String.self, forKey: .name),
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false
            )
        case "update-clone":
            self = .updateClone(name: try container.decode(String.self, forKey: .project))
        case "merge-clone":
            self = .mergeClone(name: try container.decode(String.self, forKey: .project))
        case "push-clone":
            self = .pushClone(name: try container.decode(String.self, forKey: .project))
        case "remove-project":
            self = .removeProject(
                name: try container.decode(String.self, forKey: .project),
                fetch: try container.decodeIfPresent(Bool.self, forKey: .fetch) ?? false,
                discard: try container.decodeIfPresent(Bool.self, forKey: .discard) ?? false,
                force: try decodeForce()
            )
        case "hibernate":
            self = .hibernateProject(name: try container.decode(String.self, forKey: .project),
                                     force: try decodeForce(), handoff: try decodeHandoff(),
                                     asker: try container.decodeIfPresent(String.self, forKey: .asker))
        case "wake":
            self = .wakeProject(name: try container.decode(String.self, forKey: .project),
                                handoffs: try decodeWake(),
                                background: try container.decodeIfPresent(Bool.self, forKey: .background) ?? false)
        case "new-project":
            self = .newProject(
                path: try container.decode(String.self, forKey: .path),
                name: try container.decodeIfPresent(String.self, forKey: .name),
                gitInit: try container.decodeIfPresent(Bool.self, forKey: .gitInit) ?? false,
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false
            )
        case "close":
            self = .close(
                target: try container.decode(PaneSelector.self, forKey: .target),
                wholeTab: try container.decodeIfPresent(Bool.self, forKey: .wholeTab) ?? false,
                force: try decodeForce()
            )
        case "quit":
            self = .quit(
                killSessions: try container.decodeIfPresent(Bool.self, forKey: .killSessions) ?? false,
                simulateRestart: try container.decodeIfPresent(Bool.self, forKey: .simulateRestart) ?? false,
                force: try decodeForce(),
                simulatePowerLoss: try container.decodeIfPresent(Bool.self, forKey: .simulatePowerLoss) ?? false)
        case "split":
            self = .split(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                vertical: try container.decodeIfPresent(Bool.self, forKey: .vertical) ?? true,
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false,
                account: try container.decodeIfPresent(String.self, forKey: .account)
            )
        case "break":
            self = .breakPane(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                focus: try container.decodeIfPresent(Bool.self, forKey: .focus) ?? false
            )
        case "focus":
            self = .focus(target: try container.decode(PaneSelector.self, forKey: .target))
        case "restart-agent":
            self = .restartAgent(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                force: try decodeForce())
        case "handoff":
            self = .handoffAgent(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                to: try container.decodeIfPresent(String.self, forKey: .account),
                asking: try container.decodeIfPresent(Bool.self, forKey: .asking) ?? false,
                force: try decodeForce(),
                cancel: try container.decodeIfPresent(Bool.self, forKey: .cancel) ?? false)
        case "zmx-migrate":
            self = .zmxMigrate(pane: try container.decodeIfPresent(String.self, forKey: .pane),
                               force: try decodeForce())
        case "migrate":
            self = .serverMigrate(pane: try container.decodeIfPresent(String.self, forKey: .pane),
                                  project: try container.decodeIfPresent(String.self, forKey: .project),
                                  force: try decodeForce(),
                                  dryRun: try container.decodeIfPresent(Bool.self, forKey: .dryRun) ?? false,
                                  asker: try container.decodeIfPresent(String.self, forKey: .asker))
        case "move":
            self = .moveProject(project: try container.decode(String.self, forKey: .project),
                                to: try container.decode(String.self, forKey: .to),
                                dryRun: try container.decodeIfPresent(Bool.self, forKey: .dryRun) ?? false,
                                force: try decodeForce(),
                                brief: try container.decodeIfPresent(String.self, forKey: .brief),
                                asker: try container.decodeIfPresent(String.self, forKey: .asker))
        case "move-resume":
            self = .moveResume(project: try container.decode(String.self, forKey: .project))
        case "move-in":
            self = .moveIn(id: try container.decode(String.self, forKey: .id),
                           check: try container.decodeIfPresent(Bool.self, forKey: .check) ?? false,
                           path: try container.decodeIfPresent(String.self, forKey: .path))
        case "edit":
            self = .openInEditor(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused)
        case "capture":
            self = .capture(
                target: try container.decodeIfPresent(PaneSelector.self, forKey: .target) ?? .focused,
                lines: try container.decodeIfPresent(Int.self, forKey: .lines)
            )
        case "view":
            self = .viewFile(
                path: try container.decode(String.self, forKey: .path),
                line: try container.decodeIfPresent(Int.self, forKey: .line),
                column: try container.decodeIfPresent(Int.self, forKey: .column)
            )
        case let other:
            throw ControlError.protocolError("unknown command \"\(other)\"")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .status:
            try container.encode("status", forKey: .command)
        case .accounts(let probe):
            try container.encode("accounts", forKey: .command)
            try container.encode(probe, forKey: .probe)
        case .accountRunning(let surface, let account):
            try container.encode("account-running", forKey: .command)
            try container.encode(surface, forKey: .surface)
            try container.encode(account, forKey: .account)
        case .reload:
            try container.encode("reload", forKey: .command)
        case .config(let command):
            try container.encode("config", forKey: .command)
            try container.encode(command, forKey: .config)
        case .remoteList:
            try container.encode("remote-list", forKey: .command)
        case .remoteOpen(let machine, let project):
            try container.encode("remote-open", forKey: .command)
            try container.encode(machine, forKey: .machine)
            try container.encode(project, forKey: .project)
        case .remoteClose:
            try container.encode("remote-close", forKey: .command)
        case .remoteSignIn:
            try container.encode("remote-sign-in", forKey: .command)
        case .remoteConnect(let address):
            try container.encode("remote-connect", forKey: .command)
            try container.encode(address, forKey: .address)
        case .remoteRun(let machine, let request):
            try container.encode("remote-run", forKey: .command)
            try container.encode(machine, forKey: .machine)
            try container.encode(request, forKey: .request)
        case .tiles(let on, let profile):
            try container.encode("tiles", forKey: .command)
            try container.encodeIfPresent(on, forKey: .on)
            try container.encodeIfPresent(profile, forKey: .profile)
        case .tileNew(let name):
            try container.encode("tile-new", forKey: .command)
            try container.encodeIfPresent(name, forKey: .name)
        case .tileRename(let name, let newName):
            try container.encode("tile-rename", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encode(newName, forKey: .newName)
        case .tileDelete(let name):
            try container.encode("tile-delete", forKey: .command)
            try container.encode(name, forKey: .name)
        case .tileDuplicate(let name, let newName):
            try container.encode("tile-duplicate", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encodeIfPresent(newName, forKey: .newName)
        case .tileAttach(let target, let slot, let view):
            try container.encode("tile-attach", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encodeIfPresent(slot, forKey: .slot)
            try container.encodeIfPresent(view, forKey: .view)
        case .tileDetach(let slot, let collapse, let view):
            try container.encode("tile-detach", forKey: .command)
            try container.encodeIfPresent(slot, forKey: .slot)
            try container.encode(collapse, forKey: .collapse)
            try container.encodeIfPresent(view, forKey: .view)
        case .tileSplit(let slot, let vertical, let view):
            try container.encode("tile-split", forKey: .command)
            try container.encodeIfPresent(slot, forKey: .slot)
            try container.encode(vertical, forKey: .vertical)
            try container.encodeIfPresent(view, forKey: .view)
        case .scratch(let focus):
            try container.encode("scratch", forKey: .command)
            try container.encode(focus, forKey: .focus)
        case .scratchClear(let force):
            try container.encode("scratch-clear", forKey: .command)
            try container.encode(force, forKey: .force)
        case .send(let target, let text, let enter, let keys):
            try container.encode("send", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encodeIfPresent(text, forKey: .text)
            try container.encode(enter, forKey: .enter)
            try container.encode(keys, forKey: .keys)
        case .newTab(let project, let focus, let account):
            try container.encode("new-tab", forKey: .command)
            try container.encodeIfPresent(project, forKey: .project)
            try container.encode(focus, forKey: .focus)
            try container.encodeIfPresent(account, forKey: .account)
        case .addProject(let path, let name, let space, let focus):
            try container.encode("add-project", forKey: .command)
            try container.encode(path, forKey: .path)
            try container.encodeIfPresent(name, forKey: .name)
            try container.encodeIfPresent(space, forKey: .space)
            try container.encode(focus, forKey: .focus)
        case .newSpace(let name, let colorID, let glyph):
            try container.encode("new-space", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encodeIfPresent(colorID, forKey: .color)
            try container.encodeIfPresent(glyph, forKey: .icon)
        case .renameSpace(let name, let newName):
            try container.encode("rename-space", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encode(newName, forKey: .newName)
        case .removeSpace(let name):
            try container.encode("remove-space", forKey: .command)
            try container.encode(name, forKey: .name)
        case .moveToSpace(let project, let space):
            try container.encode("move-to-space", forKey: .command)
            try container.encode(project, forKey: .project)
            try container.encodeIfPresent(space, forKey: .space)
        case .hibernateSpace(let name, let force, let handoff):
            try container.encode("hibernate-space", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encode(force, forKey: .force)
            try container.encode(handoff, forKey: .handoff)
        case .wakeSpace(let name, let handoffs):
            try container.encode("wake-space", forKey: .command)
            try container.encode(name, forKey: .name)
            try container.encode(handoffs.rawValue, forKey: .wake)
        case .cloneProject(let project, let name, let focus):
            try container.encode("clone", forKey: .command)
            try container.encodeIfPresent(project, forKey: .project)
            try container.encodeIfPresent(name, forKey: .name)
            try container.encode(focus, forKey: .focus)
        case .updateClone(let name):
            try container.encode("update-clone", forKey: .command)
            try container.encode(name, forKey: .project)
        case .mergeClone(let name):
            try container.encode("merge-clone", forKey: .command)
            try container.encode(name, forKey: .project)
        case .pushClone(let name):
            try container.encode("push-clone", forKey: .command)
            try container.encode(name, forKey: .project)
        case .removeProject(let name, let fetch, let discard, let force):
            try container.encode("remove-project", forKey: .command)
            try container.encode(name, forKey: .project)
            try container.encode(fetch, forKey: .fetch)
            try container.encode(discard, forKey: .discard)
            try container.encode(force, forKey: .force)
        case .hibernateProject(let name, let force, let handoff, let asker):
            try container.encode("hibernate", forKey: .command)
            try container.encode(name, forKey: .project)
            try container.encode(force, forKey: .force)
            try container.encode(handoff, forKey: .handoff)
            try container.encodeIfPresent(asker, forKey: .asker)
        case .wakeProject(let name, let handoffs, let background):
            try container.encode("wake", forKey: .command)
            try container.encode(name, forKey: .project)
            try container.encode(handoffs.rawValue, forKey: .wake)
            if background { try container.encode(true, forKey: .background) }
        case .newProject(let path, let name, let gitInit, let focus):
            try container.encode("new-project", forKey: .command)
            try container.encode(path, forKey: .path)
            try container.encodeIfPresent(name, forKey: .name)
            try container.encode(gitInit, forKey: .gitInit)
            try container.encode(focus, forKey: .focus)
        case .close(let target, let wholeTab, let force):
            try container.encode("close", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encode(wholeTab, forKey: .wholeTab)
            try container.encode(force, forKey: .force)
        case .quit(let killSessions, let simulateRestart, let force, let simulatePowerLoss):
            try container.encode("quit", forKey: .command)
            try container.encode(killSessions, forKey: .killSessions)
            try container.encode(simulateRestart, forKey: .simulateRestart)
            try container.encode(force, forKey: .force)
            try container.encode(simulatePowerLoss, forKey: .simulatePowerLoss)
        case .split(let target, let vertical, let focus, let account):
            try container.encode("split", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encode(vertical, forKey: .vertical)
            try container.encode(focus, forKey: .focus)
            try container.encodeIfPresent(account, forKey: .account)
        case .breakPane(let target, let focus):
            try container.encode("break", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encode(focus, forKey: .focus)
        case .focus(let target):
            try container.encode("focus", forKey: .command)
            try container.encode(target, forKey: .target)
        case .restartAgent(let target, let force):
            try container.encode("restart-agent", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encode(force, forKey: .force)
        case .handoffAgent(let target, let to, let asking, let force, let cancel):
            try container.encode("handoff", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encodeIfPresent(to, forKey: .account)
            try container.encode(asking, forKey: .asking)
            try container.encode(force, forKey: .force)
            try container.encode(cancel, forKey: .cancel)
        case .zmxMigrate(let pane, let force):
            try container.encode("zmx-migrate", forKey: .command)
            try container.encodeIfPresent(pane, forKey: .pane)
            try container.encode(force, forKey: .force)
        case .serverMigrate(let pane, let project, let force, let dryRun, let asker):
            try container.encode("migrate", forKey: .command)
            try container.encodeIfPresent(asker, forKey: .asker)
            try container.encodeIfPresent(pane, forKey: .pane)
            try container.encodeIfPresent(project, forKey: .project)
            try container.encode(force, forKey: .force)
            try container.encode(dryRun, forKey: .dryRun)
        case .moveProject(let project, let to, let dryRun, let force, let brief, let asker):
            try container.encode("move", forKey: .command)
            try container.encode(project, forKey: .project)
            try container.encode(to, forKey: .to)
            try container.encode(dryRun, forKey: .dryRun)
            try container.encode(force, forKey: .force)
            try container.encodeIfPresent(brief, forKey: .brief)
            try container.encodeIfPresent(asker, forKey: .asker)
        case .moveResume(let project):
            try container.encode("move-resume", forKey: .command)
            try container.encode(project, forKey: .project)
        case .moveIn(let id, let check, let path):
            try container.encode("move-in", forKey: .command)
            try container.encode(id, forKey: .id)
            try container.encode(check, forKey: .check)
            try container.encodeIfPresent(path, forKey: .path)
        case .openInEditor(let target):
            try container.encode("edit", forKey: .command)
            try container.encode(target, forKey: .target)
        case .capture(let target, let lines):
            try container.encode("capture", forKey: .command)
            try container.encode(target, forKey: .target)
            try container.encodeIfPresent(lines, forKey: .lines)
        case .viewFile(let path, let line, let column):
            try container.encode("view", forKey: .command)
            try container.encode(path, forKey: .path)
            try container.encodeIfPresent(line, forKey: .line)
            try container.encodeIfPresent(column, forKey: .column)
        }
    }
}

// MARK: - Responses

public enum ControlResponse: Equatable, Sendable {
    case ok
    case status(StatusSnapshot)
    /// A pane short id (e.g. the pane created by `new-tab` or `split`).
    case pane(String)
    /// Captured pane output.
    case text(String)
    /// The configured agent accounts.
    case accounts(AccountsSnapshot)
    /// What `zetty remote list` shows.
    case remote(RemoteMachinesReport)
    /// What `zetty remote sign-in` shows.
    case signIn(RemoteSignInReport)
    /// What `zetty zmx migrate` moves and leaves.
    case zmxMigration(ZmxMigrationReport)
    /// What `zetty migrate` switches, moves and leaves.
    case serverMigration(ServerMigrationReport)
    /// What `zetty config` answers.
    case config(ConfigReport)
    /// What `zetty move` answers.
    case move(MoveOutcome)
    case error(String)
}

/// What `zetty zmx migrate` answers: the panes it is moving onto the bundled
/// zmx, and those it left with the reason. Panes already on the bundled zmx
/// are in neither list. Fields decode with defaults so an older CLI or app
/// never throws on the other's payload.
public struct ZmxMigrationReport: Codable, Equatable, Sendable {
    public struct Pane: Codable, Equatable, Sendable {
        /// The 8-hex short id of the pane as it was (a moved pane gets a new one).
        public let pane: String
        /// The zmx version its session runs.
        public let version: String
        /// Why it was left; nil for a pane being moved.
        public let reason: String?

        public init(pane: String, version: String, reason: String? = nil) {
            self.pane = pane
            self.version = version
            self.reason = reason
        }

        private enum CodingKeys: String, CodingKey { case pane, version, reason }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            pane = try c.decode(String.self, forKey: .pane)
            version = try c.decodeIfPresent(String.self, forKey: .version) ?? ""
            reason = try c.decodeIfPresent(String.self, forKey: .reason)
        }
    }

    /// The zmx version shipped in the app; nil when its helper is missing.
    public let bundledVersion: String?
    public let moving: [Pane]
    public let left: [Pane]

    public init(bundledVersion: String?, moving: [Pane], left: [Pane]) {
        self.bundledVersion = bundledVersion
        self.moving = moving
        self.left = left
    }

    private enum CodingKeys: String, CodingKey { case bundledVersion, moving, left }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        bundledVersion = try c.decodeIfPresent(String.self, forKey: .bundledVersion)
        moving = try c.decodeIfPresent([Pane].self, forKey: .moving) ?? []
        left = try c.decodeIfPresent([Pane].self, forKey: .left) ?? []
    }
}

/// What `zetty migrate` answers, before the panes move: whether it turned the
/// server on, the projects it switched (or could not), and the panes moving
/// and left, with the reason. Every field decodes with a default, so an
/// older CLI or app never throws on the other's payload.
public struct ServerMigrationReport: Codable, Equatable, Sendable {
    public struct Refusal: Codable, Equatable, Sendable {
        public let project: String
        public let reason: String
        public init(project: String, reason: String) {
            self.project = project
            self.reason = reason
        }
    }

    public struct Pane: Codable, Equatable, Sendable {
        /// The 8-hex short id of the pane as it was (a moved pane gets a new one).
        public let pane: String
        public let project: String
        /// Why it was left; nil for a pane being moved.
        public let reason: String?

        public init(pane: String, project: String, reason: String? = nil) {
            self.pane = pane
            self.project = project
            self.reason = reason
        }

        private enum CodingKeys: String, CodingKey { case pane, project, reason }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            pane = try c.decodeIfPresent(String.self, forKey: .pane) ?? ""
            project = try c.decodeIfPresent(String.self, forKey: .project) ?? ""
            reason = try c.decodeIfPresent(String.self, forKey: .reason)
        }
    }

    public var dryRun: Bool
    public var serverTurnedOn: Bool
    /// Projects switched to Zetty's server now, by name.
    public var switched: [String]
    /// Projects whose Server Panes was turned on (Home's, or a Server
    /// Project's that was unticked), by name.
    public var serverPanes: [String]
    public var refused: [Refusal]
    public var moving: [Pane]
    public var left: [Pane]

    public init(dryRun: Bool = false, serverTurnedOn: Bool = false, switched: [String] = [],
                serverPanes: [String] = [], refused: [Refusal] = [], moving: [Pane] = [], left: [Pane] = []) {
        self.dryRun = dryRun
        self.serverTurnedOn = serverTurnedOn
        self.switched = switched
        self.serverPanes = serverPanes
        self.refused = refused
        self.moving = moving
        self.left = left
    }

    private enum CodingKeys: String, CodingKey { case dryRun, serverTurnedOn, switched, serverPanes, refused, moving, left }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        dryRun = try c.decodeIfPresent(Bool.self, forKey: .dryRun) ?? false
        serverTurnedOn = try c.decodeIfPresent(Bool.self, forKey: .serverTurnedOn) ?? false
        switched = try c.decodeIfPresent([String].self, forKey: .switched) ?? []
        serverPanes = try c.decodeIfPresent([String].self, forKey: .serverPanes) ?? []
        refused = try c.decodeIfPresent([Refusal].self, forKey: .refused) ?? []
        moving = try c.decodeIfPresent([Pane].self, forKey: .moving) ?? []
        left = try c.decodeIfPresent([Pane].self, forKey: .left) ?? []
    }
}

/// What `zetty accounts` reports.
///
/// Every field but `id`/`name` is decoded with `decodeIfPresent`, so an OLDER
/// standalone `zetty` binary talking to a newer app doesn't throw on fields it
/// has never heard of — the same tolerance `StatusSnapshot` relies on.
public struct AccountsSnapshot: Codable, Equatable, Sendable {
    public struct Account: Codable, Equatable, Sendable {
        public let id: String
        public let name: String
        public let directory: String
        public let agent: String?
        public let email: String?
        public let orgName: String?
        public let loggedIn: Bool?

        public init(id: String, name: String, directory: String, agent: String? = nil,
                    email: String? = nil, orgName: String? = nil, loggedIn: Bool? = nil) {
            self.id = id
            self.name = name
            self.directory = directory
            self.agent = agent
            self.email = email
            self.orgName = orgName
            self.loggedIn = loggedIn
        }

        private enum CodingKeys: String, CodingKey {
            case id, name, directory, agent, email, orgName, loggedIn
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            name = try c.decode(String.self, forKey: .name)
            directory = try c.decodeIfPresent(String.self, forKey: .directory) ?? ""
            agent = try c.decodeIfPresent(String.self, forKey: .agent)
            email = try c.decodeIfPresent(String.self, forKey: .email)
            orgName = try c.decodeIfPresent(String.self, forKey: .orgName)
            loggedIn = try c.decodeIfPresent(Bool.self, forKey: .loggedIn)
        }
    }

    public var accounts: [Account]
    /// Where the Default account's config lives, so the listing can show it.
    public var defaultDirectory: String?

    public init(accounts: [Account], defaultDirectory: String? = nil) {
        self.accounts = accounts
        self.defaultDirectory = defaultDirectory
    }

    private enum CodingKeys: String, CodingKey { case accounts, defaultDirectory }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        accounts = try c.decodeIfPresent([Account].self, forKey: .accounts) ?? []
        defaultDirectory = try c.decodeIfPresent(String.self, forKey: .defaultDirectory)
    }
}

extension ControlResponse: Codable {
    private enum CodingKeys: String, CodingKey {
        case ok, status, pane, text, error, accounts, remote, signIn, zmxMigration, serverMigration, config, move
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if let message = try container.decodeIfPresent(String.self, forKey: .error) {
            self = .error(message)
        } else if let snapshot = try container.decodeIfPresent(StatusSnapshot.self, forKey: .status) {
            self = .status(snapshot)
        } else if let pane = try container.decodeIfPresent(String.self, forKey: .pane) {
            self = .pane(pane)
        } else if let text = try container.decodeIfPresent(String.self, forKey: .text) {
            self = .text(text)
        } else if let accounts = try container.decodeIfPresent(AccountsSnapshot.self, forKey: .accounts) {
            self = .accounts(accounts)
        } else if let report = try container.decodeIfPresent(RemoteMachinesReport.self, forKey: .remote) {
            self = .remote(report)
        } else if let report = try container.decodeIfPresent(RemoteSignInReport.self, forKey: .signIn) {
            self = .signIn(report)
        } else if let report = try container.decodeIfPresent(ZmxMigrationReport.self, forKey: .zmxMigration) {
            self = .zmxMigration(report)
        } else if let report = try container.decodeIfPresent(ServerMigrationReport.self, forKey: .serverMigration) {
            self = .serverMigration(report)
        } else if let report = try container.decodeIfPresent(ConfigReport.self, forKey: .config) {
            self = .config(report)
        } else if let outcome = try container.decodeIfPresent(MoveOutcome.self, forKey: .move) {
            self = .move(outcome)
        } else {
            self = .ok
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .ok:
            try container.encode(true, forKey: .ok)
        case .status(let snapshot):
            try container.encode(true, forKey: .ok)
            try container.encode(snapshot, forKey: .status)
        case .pane(let id):
            try container.encode(true, forKey: .ok)
            try container.encode(id, forKey: .pane)
        case .text(let text):
            try container.encode(true, forKey: .ok)
            try container.encode(text, forKey: .text)
        case .accounts(let snapshot):
            try container.encode(true, forKey: .ok)
            try container.encode(snapshot, forKey: .accounts)
        case .remote(let report):
            try container.encode(true, forKey: .ok)
            try container.encode(report, forKey: .remote)
        case .signIn(let report):
            try container.encode(true, forKey: .ok)
            try container.encode(report, forKey: .signIn)
        case .zmxMigration(let report):
            try container.encode(true, forKey: .ok)
            try container.encode(report, forKey: .zmxMigration)
        case .serverMigration(let report):
            try container.encode(true, forKey: .ok)
            try container.encode(report, forKey: .serverMigration)
        case .config(let report):
            try container.encode(true, forKey: .ok)
            try container.encode(report, forKey: .config)
        case .move(let outcome):
            try container.encode(MoveOutcome.exitCode(outcome.outcome) == 0, forKey: .ok)
            try container.encode(outcome, forKey: .move)
        case .error(let message):
            try container.encode(false, forKey: .ok)
            try container.encode(message, forKey: .error)
        }
    }
}

// MARK: - Status payload

public struct StatusSnapshot: Codable, Equatable, Sendable {
    public struct Pane: Codable, Equatable, Sendable {
        public let id: String            // 8-hex short surface id (zmx session suffix)
        public let title: String?        // last emitted terminal title
        public let cwd: String?
        public let tool: String?         // probed foreground command
        public let agentStatus: String?  // running / idle / needsAttention
        /// The focused pane of the active tab — or, while the grid is up, the
        /// pane the focused TILE shows, since that is where typing goes.
        public let isFocused: Bool
        /// Whether the pane has a live terminal behind it right now. False for a
        /// background pane whose shell hasn't spawned yet and for every pane of a
        /// hibernated project. An awake Server Project's pane is live before the
        /// app shows it: zettyd keeps its session running (and `capture` reads
        /// it from there). `send` materializes a non-live pane on demand, so
        /// this is a description of the pane's current state, not of whether it
        /// can be driven — see `Project.hibernated` for the reason it is false.
        public let live: Bool
        /// The agent account this pane was spawned under, when it isn't the
        /// default login. nil keeps the field absent for anyone not using
        /// accounts.
        public let account: String?
        /// `writing` while the pane's project waits on its handoff to be put
        /// away, `ready` on a hibernated pane that will wake by resuming its
        /// compacted conversation, `failed` on the pane that could not hand
        /// off and left its project awake. Absent otherwise.
        public let handoff: String?
        /// The zmx version the pane's session runs, only when it isn't the
        /// one bundled with Zetty: a pane still waiting to move onto it
        /// (`zetty zmx migrate`). Absent otherwise.
        public let zmx: String?

        public init(id: String, title: String?, cwd: String?, tool: String?, agentStatus: String?,
                    isFocused: Bool, live: Bool, account: String? = nil, handoff: String? = nil,
                    zmx: String? = nil) {
            self.id = id
            self.title = title
            self.cwd = cwd
            self.tool = tool
            self.agentStatus = agentStatus
            self.isFocused = isFocused
            self.live = live
            self.account = account
            self.handoff = handoff
            self.zmx = zmx
        }

        private enum CodingKeys: String, CodingKey {
            case id, title, cwd, tool, agentStatus, isFocused, live, account, handoff, zmx
        }

        /// Hand-written so `live` defaults instead of throwing when an older
        /// payload omits it (a stale standalone `zetty` build talking to a newer
        /// app). The encode side stays synthesized.
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            title = try c.decodeIfPresent(String.self, forKey: .title)
            cwd = try c.decodeIfPresent(String.self, forKey: .cwd)
            tool = try c.decodeIfPresent(String.self, forKey: .tool)
            agentStatus = try c.decodeIfPresent(String.self, forKey: .agentStatus)
            isFocused = try c.decodeIfPresent(Bool.self, forKey: .isFocused) ?? false
            live = try c.decodeIfPresent(Bool.self, forKey: .live) ?? false
            account = try c.decodeIfPresent(String.self, forKey: .account)
            handoff = try c.decodeIfPresent(String.self, forKey: .handoff)
            zmx = try c.decodeIfPresent(String.self, forKey: .zmx)
        }
    }

    /// A user-defined sidebar section. Rendered as a header by
    /// `ControlCLI.statusLines`, including when it holds no projects.
    public struct Space: Codable, Equatable, Sendable {
        public let name: String
        public let collapsed: Bool

        public init(name: String, collapsed: Bool) {
            self.name = name
            self.collapsed = collapsed
        }

        private enum CodingKeys: String, CodingKey { case name, collapsed }

        /// Hand-written for the same reason as `Pane.init(from:)`: an older
        /// payload must default rather than throw.
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            name = try c.decode(String.self, forKey: .name)
            collapsed = try c.decodeIfPresent(Bool.self, forKey: .collapsed) ?? false
        }
    }

    public struct Tab: Codable, Equatable, Sendable {
        public let title: String
        public let isActive: Bool
        public let panes: [Pane]
        /// The tab's split tree, so another Mac can draw the same splits. Nil
        /// from an app older than remote panes.
        public let layout: PaneLayout?

        public init(title: String, isActive: Bool, panes: [Pane], layout: PaneLayout? = nil) {
            self.title = title
            self.isActive = isActive
            self.panes = panes
            self.layout = layout
        }

        private enum CodingKeys: String, CodingKey { case title, isActive, panes, layout }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            title = try c.decode(String.self, forKey: .title)
            isActive = try c.decode(Bool.self, forKey: .isActive)
            panes = try c.decode([Pane].self, forKey: .panes)
            layout = try c.decodeIfPresent(PaneLayout.self, forKey: .layout)
        }
    }

    public struct Project: Codable, Equatable, Sendable {
        public let name: String
        public let isActive: Bool
        /// Whether the project is hibernated — its sessions, processes and panes
        /// are freed and only its layout remains, so every pane below it reports
        /// `live: false`. The verbs that need a live pane wake it implicitly, so
        /// this is diagnostic rather than an obstacle; `zetty wake <name>` makes
        /// it explicit.
        public let hibernated: Bool
        /// The Space this project renders under, or nil for Projects.
        public let space: String?
        /// For a clone, the directory it was forked from; nil for an ordinary
        /// project. What `update-clone` / `merge-clone` / `push-clone` act on.
        public let cloneOf: String?
        /// The project's UUID. Optional so an older app's payload still decodes;
        /// another Mac's sidebar keys rows and colors by it.
        public let id: String?
        public let tabs: [Tab]
        /// The Mac it was moved to (`zetty move`), while parked here.
        public let movedTo: String?
        /// When it was moved, ISO 8601.
        public let movedAt: String?

        public init(name: String, isActive: Bool, hibernated: Bool, space: String? = nil,
                    cloneOf: String? = nil, id: String? = nil, tabs: [Tab],
                    movedTo: String? = nil, movedAt: String? = nil) {
            self.name = name
            self.id = id
            self.isActive = isActive
            self.hibernated = hibernated
            self.space = space
            self.cloneOf = cloneOf
            self.tabs = tabs
            self.movedTo = movedTo
            self.movedAt = movedAt
        }

        private enum CodingKeys: String, CodingKey {
            case name, isActive, hibernated, space, cloneOf, id, tabs, movedTo, movedAt
        }

        /// Hand-written for the same reason as `Pane.init(from:)`: `hibernated`
        /// defaults rather than throwing on an older payload.
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            name = try c.decode(String.self, forKey: .name)
            isActive = try c.decodeIfPresent(Bool.self, forKey: .isActive) ?? false
            hibernated = try c.decodeIfPresent(Bool.self, forKey: .hibernated) ?? false
            space = try c.decodeIfPresent(String.self, forKey: .space)
            cloneOf = try c.decodeIfPresent(String.self, forKey: .cloneOf)
            id = try c.decodeIfPresent(String.self, forKey: .id)
            tabs = try c.decodeIfPresent([Tab].self, forKey: .tabs) ?? []
            movedTo = try c.decodeIfPresent(String.self, forKey: .movedTo)
            movedAt = try c.decodeIfPresent(String.self, forKey: .movedAt)
        }
    }

    /// Tile mode: whether the grid is up, what the active view holds, and every
    /// saved view. Slot numbers are 1-based here and everywhere the CLI takes
    /// one, because they are counted by people reading the grid.
    public struct Tiles: Codable, Equatable, Sendable {
        public struct Slot: Codable, Equatable, Sendable {
            public let slot: Int
            /// `pane`, `empty`, or `missing` (its project or tab is gone).
            public let state: String
            /// Short id of the pane the tile shows — its tab's focused pane.
            public let pane: String?
            public let label: String?
            public let isFocused: Bool

            public init(slot: Int, state: String, pane: String? = nil,
                        label: String? = nil, isFocused: Bool = false) {
                self.slot = slot
                self.state = state
                self.pane = pane
                self.label = label
                self.isFocused = isFocused
            }

            private enum CodingKeys: String, CodingKey { case slot, state, pane, label, isFocused }

            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                slot = try c.decode(Int.self, forKey: .slot)
                state = try c.decodeIfPresent(String.self, forKey: .state) ?? "empty"
                pane = try c.decodeIfPresent(String.self, forKey: .pane)
                label = try c.decodeIfPresent(String.self, forKey: .label)
                isFocused = try c.decodeIfPresent(Bool.self, forKey: .isFocused) ?? false
            }
        }

        public struct View: Codable, Equatable, Sendable {
            public let name: String
            /// Open as a pill in the strip.
            public let isOpen: Bool
            /// The open view the grid shows (or would, when the grid is down).
            public let isActive: Bool
            public let slots: Int
            public let attached: Int

            public init(name: String, isOpen: Bool, isActive: Bool, slots: Int, attached: Int) {
                self.name = name
                self.isOpen = isOpen
                self.isActive = isActive
                self.slots = slots
                self.attached = attached
            }

            private enum CodingKeys: String, CodingKey { case name, isOpen, isActive, slots, attached }

            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                name = try c.decode(String.self, forKey: .name)
                isOpen = try c.decodeIfPresent(Bool.self, forKey: .isOpen) ?? false
                isActive = try c.decodeIfPresent(Bool.self, forKey: .isActive) ?? false
                slots = try c.decodeIfPresent(Int.self, forKey: .slots) ?? 0
                attached = try c.decodeIfPresent(Int.self, forKey: .attached) ?? 0
            }
        }

        /// The grid is on screen.
        public let active: Bool
        /// The active view's name, nil when no view is open.
        public let view: String?
        /// The active view's slots, in order.
        public let slots: [Slot]
        /// Every saved view, in library order.
        public let views: [View]

        public init(active: Bool, view: String?, slots: [Slot], views: [View]) {
            self.active = active
            self.view = view
            self.slots = slots
            self.views = views
        }

        private enum CodingKeys: String, CodingKey { case active, view, slots, views }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            active = try c.decodeIfPresent(Bool.self, forKey: .active) ?? false
            view = try c.decodeIfPresent(String.self, forKey: .view)
            slots = try c.decodeIfPresent([Slot].self, forKey: .slots) ?? []
            views = try c.decodeIfPresent([View].self, forKey: .views) ?? []
        }
    }

    public let projects: [Project]
    /// Every Space in sidebar order, including empty ones.
    public let spaces: [Space]
    /// nil from an app too old to report tile mode.
    public let tiles: Tiles?

    public init(projects: [Project], spaces: [Space] = [], tiles: Tiles? = nil) {
        self.projects = projects
        self.spaces = spaces
        self.tiles = tiles
    }

    private enum CodingKeys: String, CodingKey { case projects, spaces, tiles }

    /// Hand-written so `spaces` and `tiles` default instead of throwing when an
    /// older app omits them.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        projects = try c.decode([Project].self, forKey: .projects)
        spaces = try c.decodeIfPresent([Space].self, forKey: .spaces) ?? []
        tiles = try c.decodeIfPresent(Tiles.self, forKey: .tiles)
    }

    /// Every pane across all projects/tabs, in display order.
    public var panes: [Pane] {
        projects.flatMap { $0.tabs.flatMap(\.panes) }
    }
}

// MARK: - Pane selection

public enum PaneSelector: Equatable, Sendable {
    /// The focused pane of the active tab (the default target).
    case focused
    /// A pane by unique short-id prefix (4+ hex chars recommended).
    case pane(String)
    /// The single pane whose working directory matches `path`.
    case cwd(String)

    public func resolve(in panes: [StatusSnapshot.Pane]) throws -> StatusSnapshot.Pane {
        switch self {
        case .focused:
            guard let pane = panes.first(where: \.isFocused) ?? panes.first else {
                throw ControlError.noSuchPane("no panes open")
            }
            return pane
        case .pane(let prefix):
            let needle = prefix.lowercased()
            let matches = panes.filter { $0.id.lowercased().hasPrefix(needle) }
            guard !matches.isEmpty else { throw ControlError.noSuchPane("no pane matches id \"\(prefix)\"") }
            guard matches.count == 1 else {
                throw ControlError.ambiguous("id \"\(prefix)\" matches \(matches.count) panes")
            }
            return matches[0]
        case .cwd(let path):
            let needle = Self.normalize(path)
            let matches = panes.filter { $0.cwd.map(Self.normalize) == needle }
            guard !matches.isEmpty else { throw ControlError.noSuchPane("no pane in \(path)") }
            guard matches.count == 1 else {
                throw ControlError.ambiguous("\(matches.count) panes are in \(path) — target by id")
            }
            return matches[0]
        }
    }

    private static func normalize(_ path: String) -> String {
        let expanded = (path as NSString).expandingTildeInPath
        return expanded.count > 1 && expanded.hasSuffix("/") ? String(expanded.dropLast()) : expanded
    }
}

extension PaneSelector: Codable {
    private enum CodingKeys: String, CodingKey {
        case kind, value
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "focused": self = .focused
        case "pane": self = .pane(try container.decode(String.self, forKey: .value))
        case "cwd": self = .cwd(try container.decode(String.self, forKey: .value))
        case let other: throw ControlError.protocolError("unknown selector \"\(other)\"")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .focused:
            try container.encode("focused", forKey: .kind)
        case .pane(let id):
            try container.encode("pane", forKey: .kind)
            try container.encode(id, forKey: .value)
        case .cwd(let path):
            try container.encode("cwd", forKey: .kind)
            try container.encode(path, forKey: .value)
        }
    }
}

// MARK: - Errors + framing

public enum ControlError: Error, Equatable, LocalizedError {
    case protocolError(String)
    case noSuchPane(String)
    case ambiguous(String)

    public var errorDescription: String? {
        switch self {
        case .protocolError(let m), .noSuchPane(let m), .ambiguous(let m): return m
        }
    }
}

/// One-JSON-object-per-line framing helpers.
public enum ControlWire {
    public static func encodeLine(_ request: ControlRequest) throws -> String {
        String(data: try JSONEncoder().encode(request), encoding: .utf8)! + "\n"
    }

    public static func encodeLine(_ response: ControlResponse) throws -> String {
        String(data: try JSONEncoder().encode(response), encoding: .utf8)! + "\n"
    }

    public static func decodeRequest(_ line: String) throws -> ControlRequest {
        try JSONDecoder().decode(ControlRequest.self, from: Data(line.utf8))
    }

    public static func decodeResponse(_ line: String) throws -> ControlResponse {
        try JSONDecoder().decode(ControlResponse.self, from: Data(line.utf8))
    }
}

/// How a woken pane's handoff comes back (`zetty wake --fresh|--shell`):
/// the wire values zettyd's `Wake` and the core's `WakeChoice` share.
public enum HandoffWakeChoice: String, Codable, Sendable, CaseIterable {
    /// The agent's own conversation, compacted before it was put away.
    case resume
    /// The same harness under the same login, with a new conversation.
    /// The compacted one stays in the harness's history.
    case fresh
    /// No agent: a shell at the pane's directory.
    case shell
}

/// What a pane hibernating its own project (`hibernate --self`) is told.
public enum SelfCompaction: String, Sendable {
    /// Compact now; the project is put away once the transcript says so.
    /// A conversation compacted already, with nothing said since, is a
    /// handoff as it is: the project is put away without waiting, and the
    /// asking session ends before it gets to try.
    case compact
    /// It leaves no handoff: `--no-handoff`, handoffs off, or no
    /// conversation found for it. It is ended with the project.
    case none
}
