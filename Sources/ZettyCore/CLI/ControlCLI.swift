import Foundation

/// The `zetty` CLI: argument parsing, socket round-trip, output.
///
/// Lives in ZettyCore so both the standalone `Zetty` executable and the
/// app binary itself (invoked as `zetty <command>` via the installed
/// symlink) share one implementation. Returns a process exit code:
/// 0 success · 1 error (message on stderr) · 2 usage.
public enum ControlCLI {

    /// Filled by the app binary from its bundle before dispatch; the standalone
    /// `swift build` executable leaves it nil and reports "dev".
    public nonisolated(unsafe) static var versionInfo: (version: String, commit: String?)?

    /// Pure so the format is testable without a bundle.
    public static func versionLine(version: String, commit: String?) -> String {
        commit.map { "zetty \(version) (\($0))" } ?? "zetty \(version)"
    }

    public static let usage = """
    usage:
      zetty status [--json]                 workspace tree: projects → tabs → panes
      zetty send [options] [text …]         inject input into a pane's terminal
        --pane <id>       target a pane by (unique prefix of) its 8-hex id
        --cwd <path>      target the single pane whose working dir is <path>
        --key <name>      append a key (Enter, Escape, Tab, BTab, Up, Down, Left,
                          Right, Home, End, PageUp, PageDown, Delete, BSpace,
                          Space, C-a … C-z); repeatable, applied in order
        --enter, -e       append a carriage return after text/keys
      zetty capture [--pane <id> | --cwd <path>] [--lines <n>]
                                              print a pane's recent output (via its
                                              preserved zmx session)
      zetty view <path>[:line[:col]]        peek a text file in a read-only
                                              overlay, scrolled to the line
                                              (editing is delegated to your
                                              editor from the overlay)
      zetty new-tab [--project <name>] [--account <name>] [--focus]
                                              open a tab in the background (active
                                              project by default); --focus switches
                                              to it. Prints the new pane's id.
                                              --account runs the pane under that
                                              agent account (an unknown name is an
                                              error, never a silent fallback)

      zetty accounts [--probe] [--json]        list agent accounts (Claude logins)
                                              and where each one's config lives.
                                              --probe additionally asks each account
                                              who it is signed in as — one process
                                              per account, so it is opt-in
      zetty zmx <args …>                      run the zmx that ships inside Zetty
                                              (session preservation); a command
                                              naming a session uses the zmx that
                                              session runs. `zetty zmx list`
      zetty zmx migrate (<pane> | --all) [--force] [--json]
                                              move panes still on an older zmx
                                              onto the bundled one now; busy
                                              panes are left (and why) unless
                                              --force, which ends what they run
      zetty migrate [--all | --project <name> | <pane>] [--force] [--dry-run] [--json]
                                              move this Mac's zmx panes onto
                                              Zetty's server in place: turns
                                              the server on, switches the
                                              projects, resumes agents; busy
                                              panes are left (and why)
      zetty move <project> --to <mac> [--dry-run] [--force] [--brief <file>] [--json]
      zetty move --resume <project> [--json]
                                              move a project's work to another
                                              Mac: files, agents' briefs and
                                              layout; exits 3 when it may have
                                              moved (check <mac>)
      zetty run <account> [args …]            run that account's agent in THIS
                                              terminal (execs it; the app need
                                              not be running). Everything after
                                              the account name is passed to the
                                              harness. An unknown account name is
                                              an error, never the default login.
                                              A `<harness>-<account>` shortcut
                                              (`claude-work`) is generated for
                                              each account

      zetty add-project <path> [--name <name>] [--space <name>] [--focus]
                                              add a directory as a project in the
                                              background (--focus switches to it);
                                              --space files it into an existing
                                              Space; prints its first pane's id
                                              on stdout
      zetty new-project <path> [--name <name>] [--git] [--focus]
                                              create a new directory and add it
                                              as a project in the background
                                              (--git runs git init; --focus
                                              switches to it); prints its first
                                              pane's id on stdout
      zetty clone [--project <name>] [--name <clone-name>] [--focus]
                                              fork a project into an isolated
                                              copy-on-write clone (own git branch
                                              <clone-name>) under
                                              ~/.zetty/clones, in the background;
                                              --focus switches to it. Prints the
                                              clone's first pane id
      zetty update-clone <name>               merge the clone's SOURCE branch into
                                              the clone (update it); leaves any
                                              conflicts in the clone to resolve
      zetty merge-clone <name>                land the clone's work in its SOURCE:
                                              update the clone, then merge it into
                                              the source locally. Refuses on a
                                              dirty source; a conflict there is
                                              aborted and the source left as it was
      zetty push-clone <name>                 update the clone, then push its
                                              branch to origin for a PR
      zetty remove-project <name> [--fetch | --discard] [--force]
                                              remove a project (closes its tabs and
                                              ends their sessions; busy panes need
                                              --force).
                                              For clones: --fetch lands the clone's
                                              branch in the original repo first,
                                              --discard deletes without fetching; a
                                              clone with unsaved work requires one
      zetty hibernate (<name> | --space <name>) [--force] [--no-handoff]
                                              free a project's (or every project in
                                              a Space's) sessions/processes/panes
                                              (keeps its layout). Each Claude or
                                              Codex pane compacts into a handoff
                                              first, unless --no-handoff
      zetty wake (<name> | --space <name>) [--fresh | --shell]
                                              wake a hibernated project or Space
                                              (each agent resumes its handoff,
                                              fresh shells otherwise; --fresh
                                              starts new conversations, --shell
                                              no agents). Rarely needed by
                                              hand — send/new-tab/split/break/
                                              focus wake as required
      zetty new-space <name> [--color <id>] [--icon <symbol>]
                          create a Space (a named sidebar section)
      zetty rename-space <old> <new> | rename-space <old> --to <new>
                          rename a Space (quote either name if it has spaces,
                          or use --to to separate two unquoted multi-word names)
      zetty remove-space <name>       delete a Space (its projects are kept, ungrouped)
      zetty move-to-space <project> (<space> | --none)
                          move a project into a Space, or out of every Space
      zetty split [--pane <id> | --cwd <path>] [--horizontal] [--account <name>] [--focus]
                                              split a pane in the background,
                                              vertical by default (focus stays put);
                                              --focus moves focus to the new pane.
                                              Prints the new pane's id. --account
                                              runs it under that agent account
      zetty break [--pane <id> | --cwd <path>] [--focus]
                                              move a pane into a new adjacent tab in
                                              the background; --focus switches to it.
                                              Prints the moved pane's id
      zetty focus (--pane <id> | --cwd <path>)
                                              focus a pane (selects its project/tab).
                                              With the grid up it focuses the pane's
                                              tile instead, attaching it to the shown
                                              view first when it is not in it
      zetty close (--pane <id> | --cwd <path>) [--tab] [--force]
                                              close a pane (a tab's last pane closes
                                              the tab; --tab closes the whole tab)
      zetty restart-agent (--pane <id> | --cwd <path>) [--force]
                                              restart the pane's Claude or Codex on
                                              its own conversation (the pane's ⟳);
                                              a turn in progress, or unsent text or
                                              a question in its box, needs --force
      zetty handoff (--pane <id> | --cwd <path>) [--to <account>] [--force]
                                              hand the pane's work to a fresh
                                              session: its agent writes a brief,
                                              quits, and the new one reads it
      zetty edit [--pane <id> | --cwd <path>]
                                              open the pane's project in your
                                              configured editor (Finder without one)
      zetty reload                          reload zetty config (⇧⌘, equivalent)
      zetty config list [--project <p>] [--all] [--json]
      zetty config get|set|unset [--project <p>] <key> [<value>]
                                            read and change app or project
                                            settings (zetty config --help)
      zetty tiles [--on|--off] [--profile <name>]
                                            toggle the grid of running sessions (⇧⌘G);
                                            --profile opens a saved tile view by name
      zetty tiles list [--json]             saved tile views (● showing, ○ open)
      zetty tiles open <name>               open a saved view and show the grid
      zetty tiles new [<name>]              create a view and show it; prints its name
      zetty tiles rename <old> <new> | rename <old> --to <new>
      zetty tiles duplicate <name> [<new>]  copy a view, slots and all; prints the name
      zetty tiles delete <name>             delete a saved view (its panes keep running)
      zetty tiles attach [--pane <id> | --cwd <path>] [--slot <n>] [--view <name>]
                                            show a pane's tab in a tile: its slot if
                                              already there, else --slot, else the first
                                              empty slot, else split the focused one.
                                              Prints the slot number (1-based)
      zetty tiles detach [--slot <n>] [--collapse] [--view <name>]
                                            empty a slot (default: the focused tile);
                                              --collapse also merges its split away
      zetty tiles split [--slot <n>] [--horizontal] [--view <name>]
                                            split a slot side by side (stacked with
                                              --horizontal); prints the new slot number
      zetty scratch [--focus]               open a project-less, ephemeral terminal
                                              (Scratch section) in the background;
                                              --focus switches to it. Prints its
                                              pane id
      zetty scratch-clear [--force]         close and clear all scratch terminals
      zetty quit [--kill-sessions | --simulate-restart | --simulate-power-loss] [--force]
                                            quit the app (no confirmation dialog);
                                              --kill-sessions also kills every
                                              preserved zmx session (full shutdown);
                                              --simulate-restart runs the restart-
                                              recovery snapshot first, then kills
                                              sessions like a real restart (testing aid);
                                              --simulate-power-loss writes the recovery
                                              checkpoint, then kills sessions and quits
                                              as a power cut would (testing aid)
      zetty attach <machine>:<pane>          show another Mac's pane in this terminal
                                              (Zetty runs it in each pane of another
                                              Mac's project)
      zetty remote list [--json]             the other Macs this Zetty lists, their
                                              state, projects and the one shown
      zetty remote open <machine> <project>  show that Mac's project in the window,
                                              as clicking it in the sidebar does
      zetty remote close                     back to this Mac's project
      zetty remote sign-in [--json]          a Tailscale sign-in page for this Mac,
                                              with a QR code to scan on a phone
      zetty remote run <machine> <verb> [args …]
                                          run a zetty command on that Mac (its
                                              paths; name panes by full id or
                                              --cwd, tabs by --project)

      zetty --version | -v | version        print the version and build commit

    Destructive commands (close, remove-project, hibernate, scratch-clear, and
    quit when it ends sessions) refuse busy panes with an error naming them;
    --force goes ahead. They never wait on a dialog in the app.

    Every command takes --help (or -h): `zetty <command> --help` prints that
    command's own help — its flags and whether it destroys anything — and never
    runs it, wherever the flag appears among its arguments.

    Notes (script/agent friendly):
      - The default send/capture/split target is the focused pane. Send text
        arguments are joined with spaces and sent verbatim; keys append after.
      - `status --json` prints the full machine-readable tree (pane ids, titles,
        cwd, running tool, agent status, focus, plus `hibernated` per project and
        `live` per pane, and `handoff` on a pane: `writing` while its project
        waits to be put away, `ready` once it is hibernated and waking will
        resume it, `failed` on the pane that left its project awake).
        `new-tab`/`split` print just the pane id, so:
        zetty send --pane "$(zetty new-tab)" ls --enter
      - `status --json` also carries `tiles`: whether the grid is up, the active
        view's slots (numbered from 1, in reading order) and every saved view.
        While the grid is up, `isFocused` marks the focused TILE's pane, so the
        default send/capture target is what you are looking at. `tiles attach`,
        `detach` and `split` edit a view without bringing the grid up.
      - new-tab/split/break/scratch run in the BACKGROUND by default: they never
        change the active project or keyboard focus, so an agent can reshape the
        workspace while you keep typing. Pass --focus to switch to the result;
        while the tile grid is up, --focus puts it in the focused tile instead.
      - `live: true` means a terminal is behind the pane and `send` reaches it.
        `live: false` means there is none yet — its project is hibernated, or the
        pane has never been shown (shells spawn on first view). You do NOT have
        to fix that yourself: `send` spawns the pane on demand, waking its
        project if needed, without moving your view — in the tile grid too. The
        pane ids new-tab/split/break/scratch print are always usable.
      - a pane that had to be spawned needs ~1s before its shell reads input, so
        `send` queues the payload and returns 0 — success means "delivered or
        queued", not "the shell has already run it".
      - `capture` is the exception: hibernating frees a project's zmx sessions, so
        there is no output to read and it errors instead of waking. `zetty wake`
        first if you want fresh shells.
      - Exit codes: 0 success · 1 error (message on stderr) · 2 usage.
      - Requires the zetty app to be running (socket: ~/.zetty/zetty.sock).
    """

    /// Every verb `run` dispatches, aliases included. The one list both
    /// `recognizes` and the help tests read, so a verb added to the dispatch
    /// but not here is not a CLI verb at all — and one added here is covered
    /// by the "--help never acts" test automatically.
    public static let verbs: [String] = [
        "status", "ls", "send", "capture", "view", "new-tab", "add-project", "new-project",
        "clone", "update-clone", "merge-clone", "push-clone",
        "remove-project", "hibernate", "wake", "split", "break", "focus", "close",
        "restart-agent", "handoff", "migrate", "move", "edit", "reload", "config", "tiles",
        "scratch", "scratch-clear", "quit", "accounts", "run",
        "new-space", "rename-space", "remove-space", "move-to-space",
        "attach", "remote", "zmx",
    ]

    /// True when `arguments` look like a CLI invocation (used by the app
    /// binary to decide CLI mode vs. launching the GUI).
    public static func recognizes(_ arguments: [String]) -> Bool {
        guard let first = arguments.first else { return false }
        return (verbs + ["help", "--help", "-h", "version", "--version", "-v"]).contains(first)
    }

    /// Replaces the app's socket for the current task — the test seam that
    /// proves a command did or did not reach the app, and how `remote run`
    /// routes a verb's requests to another Mac. Task-local, so a test that
    /// binds it cannot capture another test's traffic. nil means the real
    /// socket.
    @TaskLocal public static var transport: ControlTransport?

    /// The environment `move` and `migrate` read their asking pane from, for the current
    /// task; nil means the process's. Task-local, so parallel tests never
    /// share it.
    @TaskLocal static var environment: [String: String]?

    /// A request that went out and got no answer: the app quit, crashed or
    /// timed out with it in hand.
    static let noResponse = "no response from zetty (timed out or connection closed)"

    /// Where help text goes for the current task; nil means stdout.
    @TaskLocal public static var helpOutput: HelpSink?

    /// The other Mac a `remote run` verb is parsed for; nil for this Mac.
    /// Its paths are that Mac's, so `requestPath` doesn't resolve them here.
    @TaskLocal static var remoteMachine: String?

    /// How long `remote run` waits for this Mac's app: longer than the app
    /// can take (`RemoteCommandExchange.worstCase`), so its "may still have
    /// run there" arrives rather than a generic timeout.
    static let remoteRunTimeout: TimeInterval = 130

    /// Verbs that run in this process rather than in the app, so they can't
    /// go to another Mac.
    private static let thisMacOnly: Set<String> = ["run", "zmx", "attach", "remote",
                                                   "version", "--version", "-v"]

    /// `zetty remote run <machine> <verb> [args …]`: the verb parsed by its
    /// own code, each request it makes checked by `RemoteRunPolicy`, its
    /// paths made portable, and sent wrapped as `remoteRun`. A refusal is
    /// printed like any error and sends nothing.
    private static func runOnMachine(_ machine: String, _ verbArguments: [String]) -> Int32 {
        let verb = verbArguments[0]
        if thisMacOnly.contains(verb) {
            let more = ["version", "--version", "-v"].contains(verb)
                ? "; zetty remote list shows each Mac's version" : ""
            return failure("\(verb) runs on this Mac only; it can't go to \(machine)\(more)")
        }
        let outer = transport
        let home = NSHomeDirectory()
        let route: @Sendable (ControlRequest) -> ControlResponse = { request in
            if let reason = RemoteRunPolicy.refusal(request, machine: machine) { return .error(reason) }
            let wrapped = ControlRequest.remoteRun(
                machine: machine, request: RemoteRunPolicy.portable(request, localHome: home))
            return outer?.send(wrapped)
                ?? socketRoundTrip(wrapped, timeout: ProjectMove.answerLimit(for: request, otherwise: remoteRunTimeout))
        }
        return $remoteMachine.withValue(machine) {
            $transport.withValue(ControlTransport(route)) { run(verbArguments) }
        }
    }

    /// A path argument as the request carries it. For this Mac: absolute,
    /// resolved against the CLI's own folder (not the app's). For another
    /// Mac (`remoteMachine`): `~` stays for that Mac to expand, an absolute
    /// path is only tidied, and a relative one is refused, since this
    /// folder means nothing there.
    static func requestPath(_ raw: String) -> Result<String, RemoteRunRefusal> {
        if let machine = remoteMachine {
            if raw == "~" || raw.hasPrefix("~/") { return .success(raw) }
            guard raw.hasPrefix("/") else {
                return .failure(RemoteRunRefusal(
                    message: "a relative path means nothing on \(machine); give an absolute path or ~/…"))
            }
            return .success(URL(fileURLWithPath: raw).standardizedFileURL.path)
        }
        let expanded = (raw as NSString).expandingTildeInPath
        return .success(URL(fileURLWithPath: expanded).standardizedFileURL.path)
    }

    public static func run(_ arguments: [String]) -> Int32 {
        var arguments = arguments
        guard let command = arguments.first else {
            print(usage)
            return 2
        }
        arguments.removeFirst()

        // Before anything else, for every verb: `<verb> … --help` prints that
        // verb's help and touches nothing — no socket, no file. Each verb used
        // to handle the flag itself, and the ones that forgot ACTED on it:
        // `scratch-clear --help` cleared every scratch terminal, and
        // `quit --kill-sessions --help` would have killed every session.
        if verbs.contains(command), asksForHelp(command, arguments),
           let text = help(for: command, arguments) {
            printHelp(text)
            return 0
        }

        switch command {
        case "help", "--help", "-h":
            print(usage)
            return 0
        case "version", "--version", "-v":
            let info = versionInfo ?? (version: "dev", commit: nil)
            print(versionLine(version: info.version, commit: info.commit))
            return 0
        case "status", "ls":
            return runStatus(arguments)
        case "accounts":
            return runAccounts(arguments)
        case "run":
            return runRunAccount(arguments)
        case "zmx":
            return runZmx(arguments)
        case "attach":
            return runAttach(arguments)
        case "remote":
            return runRemote(arguments)
        case "send":
            return runSend(arguments)
        case "capture":
            return runCapture(arguments)
        case "view":
            return runView(arguments)
        case "new-tab":
            return runNewTab(arguments)
        case "add-project":
            return runAddProject(arguments)
        case "new-project":
            return runNewProject(arguments)
        case "clone":
            return runClone(arguments)
        case "update-clone":
            return runCloneVerb(arguments, verb: "update-clone") { .updateClone(name: $0) }
        case "merge-clone":
            return runCloneVerb(arguments, verb: "merge-clone") { .mergeClone(name: $0) }
        case "push-clone":
            return runCloneVerb(arguments, verb: "push-clone") { .pushClone(name: $0) }
        case "remove-project":
            return runRemoveProject(arguments)
        case "hibernate":
            return runProjectByName(arguments, verb: "hibernate", flags: ["--force", "--no-handoff", "--self"],
                                    { .hibernateProject(name: $0, force: $1.force, handoff: $1.handoff,
                                                        asker: $1.asker) },
                                    space: { .hibernateSpace(name: $0, force: $1.force, handoff: $1.handoff) })
        case "wake":
            return runProjectByName(arguments, verb: "wake", flags: ["--fresh", "--shell"],
                                    { .wakeProject(name: $0, handoffs: $1.wake) },
                                    space: { .wakeSpace(name: $0, handoffs: $1.wake) })
        case "new-space":
            return runNewSpace(arguments)
        case "rename-space":
            return runRenameSpace(arguments)
        case "remove-space":
            return runRemoveSpace(arguments)
        case "move-to-space":
            return runMoveToSpace(arguments)
        case "split":
            return runSplit(arguments)
        case "break":
            return runBreak(arguments)
        case "focus":
            return runFocus(arguments)
        case "close":
            return runClose(arguments)
        case "restart-agent":
            return runRestartAgent(arguments)
        case "handoff":
            return runHandoff(arguments)
        case "migrate":
            return runMigrate(arguments)
        case "move":
            return runMove(arguments)
        case "edit":
            return runEdit(arguments)
        case "reload":
            return expectOK(.reload, success: "reloaded")
        case "config":
            return runConfig(arguments)
        case "tiles":
            return runTiles(arguments)
        case "scratch":
            return runScratch(arguments)
        case "scratch-clear":
            guard let flags = parseFlags(arguments, allowed: ["--force"]) else { return 2 }
            return expectOK(.scratchClear(force: flags.contains("--force")), success: "cleared")
        case "quit":
            guard let flags = parseFlags(
                arguments, allowed: ["--kill-sessions", "--simulate-restart", "--simulate-power-loss", "--force"])
            else { return 2 }
            let modes = ["--kill-sessions", "--simulate-restart", "--simulate-power-loss"].filter(flags.contains)
            guard modes.count <= 1 else {
                _ = failure("choose one of \(modes.joined(separator: ", "))")
                return 2
            }
            return expectOK(.quit(killSessions: flags.contains("--kill-sessions"),
                                  simulateRestart: flags.contains("--simulate-restart"),
                                  force: flags.contains("--force"),
                                  simulatePowerLoss: flags.contains("--simulate-power-loss")),
                            success: nil)
        default:
            return failure("unknown command \"\(command)\"\n\n\(usage)")
        }
    }

    // MARK: - Per-command help

    /// True when `--help`/`-h` appears among a verb's own arguments. For `run`
    /// only the word right after the verb counts: everything after the account
    /// name is the harness's, so `zetty run work --help` asks the HARNESS.
    static func asksForHelp(_ verb: String, _ arguments: [String]) -> Bool {
        let isHelp: (String) -> Bool = { $0 == "--help" || $0 == "-h" }
        // `config` takes everything after its key as the value: only a flag
        // before the key asks (`--project` takes a value).
        if verb == "config" {
            if arguments.first.map(isHelp) == true { return true }
            var rest = arguments.dropFirst()
            while let next = rest.first, next.hasPrefix("-") {
                if isHelp(next) { return true }
                rest = rest.dropFirst(next == "--project" ? 2 : 1)
            }
            return false
        }
        // `zmx migrate` is Zetty's own, so its flags are Zetty's too.
        if verb == "zmx", arguments.first == "migrate" { return arguments.contains(where: isHelp) }
        if verb == "run" || verb == "zmx" { return arguments.first.map(isHelp) ?? false }
        // `remote run <machine> <verb> --help` is that verb's help, printed
        // by the inner run; only a flag before the verb asks for remote's.
        if verb == "remote", arguments.first == "run" { return arguments.prefix(3).contains(where: isHelp) }
        return arguments.contains(where: isHelp)
    }

    /// A verb's own help: what it does, its flags, and whether it destroys
    /// anything. nil for an unknown verb. Every verb in `verbs` has one.
    public static func help(for verb: String) -> String? {
        commandHelp[verb == "ls" ? "status" : verb]
    }

    /// The help `run` prints for a verb's arguments: `zmx migrate` has its
    /// own, everything else the verb's.
    private static func help(for verb: String, _ arguments: [String]) -> String? {
        if verb == "zmx", arguments.first == "migrate" { return commandHelp["zmx migrate"] }
        return help(for: verb)
    }

    private static func printHelp(_ text: String) {
        if let helpOutput { helpOutput.write(text) } else { print(text) }
    }

    private static let readOnly = "Read-only: changes nothing."

    private static let commandHelp: [String: String] = [
        "status": """
        usage: zetty status [--json]      (alias: zetty ls)

        Print the workspace: projects → tabs → panes, with each pane's 8-hex id,
        title, working directory, running tool, agent status and focus.

          --json    the full machine-readable tree, including `hibernated` per
                    project, `live` per pane (true = a terminal is behind it and
                    `send` reaches it) and `tiles` (grid state, slots, views)

        \(readOnly)
        """,
        "send": """
        usage: zetty send [--pane <id> | --cwd <path>] [--key <name>]… [--enter] [text …]

        Type into a pane's terminal. Text arguments are joined with spaces and
        sent verbatim; keys and the Enter follow it. Default target: the focused
        pane (the focused tile while the grid is up). A pane with no terminal yet
        is spawned on demand — waking its project if needed — and the input is
        queued, so exit 0 means "delivered or queued".

          --pane <id>     target a pane by (unique prefix of) its 8-hex id
          --cwd <path>    target the single pane whose working dir is <path>
          --key <name>    append a key: Enter, Escape, Tab, BTab, Up, Down, Left,
                          Right, Home, End, PageUp, PageDown, Delete, BSpace,
                          Space, C-a … C-z; repeatable, applied in order
          --enter, -e     append a carriage return

        Not destructive in itself, but the pane runs whatever you type into it.
        """,
        "capture": """
        usage: zetty capture [--pane <id> | --cwd <path>] [--lines <n>]

        Print a pane's recent output, read from its preserved zmx session.
        Default target: the focused pane. Errors for a hibernated project (its
        session was freed) instead of waking it.

          --pane <id>     target a pane by (unique prefix of) its 8-hex id
          --cwd <path>    target the single pane whose working dir is <path>
          --lines <n>     how many lines to print

        \(readOnly)
        """,
        "view": """
        usage: zetty view <path>[:line[:col]]

        Peek a text file in the app's read-only overlay, scrolled to the line;
        anything that is not text opens in its default app. Relative paths
        resolve against this shell's directory.

        \(readOnly)
        """,
        "new-tab": """
        usage: zetty new-tab [--project <name>] [--account <name>] [--focus]

        Open a tab and spawn its shell, in the background by default. Prints the
        new pane's id.

          --project <name>   the project to open it in (default: the active one)
          --account <name>   run the pane under that agent account; an unknown
                             name is an error, never a silent fallback
          --focus            switch to it (with the tile grid up: put it in the
                             focused tile)

        Creates a tab; destroys nothing.
        """,
        "add-project": """
        usage: zetty add-project <path> [--name <name>] [--space <name>] [--focus]

        Add an existing directory as a project, in the background by default,
        and spawn its panes. Prints its first pane's id.

          --name <name>    display name (default: the directory's name)
          --space <name>   file it into an existing Space (unknown = error)
          --focus          switch to it

        Adds a project; destroys nothing.
        """,
        "new-project": """
        usage: zetty new-project <path> [--name <name>] [--git] [--focus]

        Create a NEW directory and add it as a project, in the background by
        default. Prints its first pane's id.

          --name <name>   display name (default: the directory's name)
          --git           run `git init` in it
          --focus         switch to it

        Creates a directory and a project; destroys nothing.
        """,
        "clone": """
        usage: zetty clone [--project <name>] [--name <clone-name>] [--focus]

        Fork a project into an isolated copy-on-write clone under
        ~/.zetty/clones, on its own git branch <clone-name>, in the background.
        Prints the clone's first pane id.

          --project <name>   the project to clone (default: the active one)
          --name <name>      the clone's name and branch
          --focus            switch to it

        Creates a copy and a branch; destroys nothing.
        """,
        "update-clone": """
        usage: zetty update-clone <name>

        Merge the clone's SOURCE branch into the clone. Conflicts are left in
        the clone for you to resolve. Prints a one-line summary.

        Writes to the clone's working tree (a merge commit); the source is untouched.
        """,
        "merge-clone": """
        usage: zetty merge-clone <name>

        Land the clone's work in its SOURCE: update the clone, then merge it
        into the source repository locally. Refuses on a dirty source; a
        conflict there is aborted and the source left as it was.

        Writes to the SOURCE repository (a merge). Nothing is pushed.
        """,
        "push-clone": """
        usage: zetty push-clone <name>

        Update the clone, then push its branch to origin, ready for a PR.

        Pushes to the remote — outward-facing.
        """,
        "remove-project": """
        usage: zetty remove-project <name> [--fetch | --discard] [--force]

        Remove a project: closes all its tabs and ENDS their sessions. The last
        project can't be removed, and neither can Home.
        Busy panes (anything but a bare shell in front) are refused with an
        error naming them; --force closes them anyway. It never waits on a
        dialog.

          --fetch     clones only: land the clone's branch in the original repo
                      first, then delete it
          --discard   clones only: delete without fetching
                      (a clone with unsaved work requires one of the two)
          --force     remove even when its panes are busy

        DESTRUCTIVE: ends the project's sessions; a clone's directory is deleted.
        """,
        "hibernate": """
        usage: zetty hibernate (<name> | --space <name>) [--force] [--no-handoff] [--self <pane>]

        Free a project's — or every project in a Space's — sessions, processes
        and panes, keeping its layout. Idle shells are asked to exit first.
        Each Claude or Codex pane hands off FIRST, in its own chat: a turn in
        progress is stopped, the agent compacts its conversation (/compact),
        and only then is the project put away. The command returns at once;
        until then the project is awake and `zetty status` shows
        ‹handoff: writing›, then ‹handoff: ready› on the hibernated panes,
        which wake by resuming the compacted conversation. If a pane cannot
        (a draft or a question in its prompt box, say) the project is left
        awake, with ‹handoff: failed› on that pane. `zetty wake` while it is
        still writing calls the hibernation off.
        Home can't be hibernated.
        Busy panes (anything but a bare shell in front) are refused with an
        error naming them; --force closes them anyway. It never waits on a
        dialog. An idle Claude is not busy unless --no-handoff is passed: it
        hands off rather than losing its conversation.

          --space <name>   hibernate every project in that Space
          --force          hibernate even when panes are busy
          --no-handoff     free the memory only; panes wake as plain shells
          --self <pane>    the pane asking, whose agent compacts its own
                           conversation (Claude's /z-hibernate): it is not
                           refused as busy and nothing is typed into it.
                           With several projects of that name, it picks
                           the one holding this pane.
                           Prints compact, done or none: whether it should
                           compact now. A Claude cannot have /compact typed in
                           while it runs the command that asked.

        DESTRUCTIVE: ends every process running in those panes.
        """,
        "wake": """
        usage: zetty wake (<name> | --space <name>) [--fresh | --shell]

        Wake a hibernated project or Space. A pane that left a handoff resumes
        its compacted conversation and says where things stand (a new one
        when the harness no longer has it); every other pane is a fresh
        shell. Rarely needed by hand: send/new-tab/split/
        break/focus wake what they target. On a project still writing its
        handoffs it calls the hibernation off instead.

          --space <name>   wake every project in that Space
          --fresh          start each agent with a new conversation instead;
                           the compacted one stays in the harness's history
          --shell          start no agents: every pane is a shell

        This puts the whole layout back, and the two flags apply to every
        pane alike. The hibernated project's own screen wakes it as a single
        pane instead, with one handoff picked to start with.

        Starts shells and agents; destroys nothing.
        """,
        "new-space": """
        usage: zetty new-space <name> [--color <id>] [--icon <symbol>]

        Create a Space: a named, collapsible sidebar section.

          --color <id>      its color
          --icon <symbol>   its icon (an SF Symbol name)

        Destroys nothing.
        """,
        "rename-space": """
        usage: zetty rename-space <old> <new>
               zetty rename-space <old words…> --to <new words…>

        Rename a Space. Quote a name containing spaces, or use --to to separate
        two unquoted multi-word names.

        Destroys nothing.
        """,
        "remove-space": """
        usage: zetty remove-space <name>

        Delete a Space. Its projects are kept, ungrouped.

        Removes the Space only; its projects and sessions are untouched.
        """,
        "move-to-space": """
        usage: zetty move-to-space <project> (<space> | --none)

        Move a project into a Space, or out of every Space with --none. Home,
        scratch terminals and clones can't join a Space.

          --none   ungroup the project

        Destroys nothing.
        """,
        "split": """
        usage: zetty split [--pane <id> | --cwd <path>] [--horizontal] [--account <name>] [--focus]

        Split a pane (vertical by default) in the background and spawn the new
        half. Prints the new pane's id. Default target: the focused pane.

          --pane <id>        the pane to split
          --cwd <path>       the single pane whose working dir is <path>
          --horizontal       stack the halves instead
          --account <name>   run the new pane under that agent account
          --focus            move focus to the new pane (with the grid up: its tile)

        Creates a pane; destroys nothing.
        """,
        "break": """
        usage: zetty break [--pane <id> | --cwd <path>] [--focus]

        Move a pane into a new adjacent tab, in the background. Prints the moved
        pane's id. Default target: the focused pane.

          --pane <id>     the pane to move
          --cwd <path>    the single pane whose working dir is <path>
          --focus         switch to it (with the grid up: its tile)

        Moves a pane; destroys nothing.
        """,
        "focus": """
        usage: zetty focus (--pane <id> | --cwd <path>)

        Focus a pane, selecting its project and tab (waking a hibernated
        project). With the tile grid up it focuses the pane's tile instead,
        attaching it to the shown view first when it is not in it.

        Moves the view; destroys nothing.
        """,
        "close": """
        usage: zetty close (--pane <id> | --cwd <path>) [--tab] [--force]

        Close a pane and END its session. A tab's last pane closes the tab; a
        project's only tab can't be closed.
        Busy panes (anything but a bare shell in front) are refused with an
        error naming them; --force closes them anyway. It never waits on a
        dialog.

          --pane <id>     the pane to close
          --cwd <path>    the single pane whose working dir is <path>
          --tab           close the pane's whole tab
          --force         close even when the pane (or tab) is busy

        DESTRUCTIVE: kills what is running in the pane (or every pane of the tab).
        """,
        "restart-agent": """
        usage: zetty restart-agent (--pane <id> | --cwd <path>) [--force]

        Restart the pane's Claude or Codex on its existing conversation, as the
        pane's ⟳ button does: the pane is covered, the agent quits, and the
        same conversation is resumed. Returns once the restart has STARTED.
        Needs preserve-sessions. An agent in the middle of a turn is refused
        with an error; --force interrupts it. Unsent text or a question in the
        agent's prompt box stops the restart before anything is sent (Zetty
        shows why); --force discards it. It never waits on a dialog.

          --pane <id>     the pane whose agent to restart
          --cwd <path>    the single pane whose working dir is <path>
          --force         restart even mid-turn, discarding what its box holds

        Interrupts a turn in progress only with --force; the conversation is kept.
        """,
        "handoff": """
        usage: zetty handoff (--pane <id> | --cwd <path>) [--to <account>] [--force]
                             [--self] [--cancel]

        Hand the pane's work to a fresh agent session, in the same pane: its
        Claude or Codex is asked to write a handoff brief to
        ~/.zetty/transfers/<pane>.md, and once the file is there and the
        agent is at rest, the pane is covered, the agent quits, and a new
        session starts under the chosen login, told to read the brief. The
        brief is deleted once the new session's first turn ends. Returns once
        the handoff has STARTED. Needs preserve-sessions. A draft or a
        question in the agent's prompt box is never typed over: the handoff
        is refused instead. It never waits on a dialog.

          --pane <id>     the pane whose agent to hand off
          --cwd <path>    the single pane whose working dir is <path>
          --to <name>     an account, by handle (claude-devops), name or id,
                          or claude / codex for that harness's default
                          login. Default: the same login
          --force         hand off even while the agent is running a turn
                          (the turn is interrupted first)
          --self          the pane's own agent is asking (Claude's
                          /z-handoff): nothing is typed into it, and the
                          prompt it must submit is printed instead
          --cancel        stop a handoff still waiting on its brief

        Ends the agent's session; its conversation stays in its history.
        """,
        "edit": """
        usage: zetty edit [--pane <id> | --cwd <path>]

        Open the pane's project folder (a scratch pane's working directory) in
        the editor set by `editor` in the config, or in Finder when none is set.
        Prints what was opened and with what. Default target: the focused pane.

          --pane <id>     the pane whose project to open
          --cwd <path>    the single pane whose working dir is <path>

        Opens an app; destroys nothing.
        """,
        "reload": """
        usage: zetty reload

        Re-read the zetty config and re-apply theme and terminal settings to
        every live pane (⇧⌘, equivalent).

        Destroys nothing.
        """,
        "config": """
        usage: zetty config list  [--project <name|id>] [--all] [--json]
               zetty config get   [--project <name|id>] [--json] <key>
               zetty config set   [--project <name|id>] [--add] <key> <value…>
               zetty config unset [--project <name|id>] <key>

        Read and change Zetty's settings, as the Settings window and Project
        Settings do; a change applies at once. Without --project: the app's
        settings (~/.config/zetty/config). With it: that project's. Needs the
        running app.

        Options go before the key: everything after the key is the value,
        flags included (zetty config set --project web agent.claude claude --resume).

        Keys: the config file's own (zetty config list --all shows them),
        ghostty.<key> for a Ghostty setting, bind and copy-bind for key
        bindings; per project: name, color, icon, appearance, theme-dark,
        theme-light, preserve-sessions, notifications, auto-hibernate,
        account, prompt-agent, broadcast, env.<NAME>, agent.<id>, layout
        (capture | clear), server-panes, server-project.

          --project <p>  a project's name, or its id when names repeat
          --all          list every setting, not only those changed
          --json         the report as JSON (for agents and scripts)
          --add          another line of bind, copy-bind or ghostty.<key>
                         (set replaces them all; unset removes them all)

        A project override set to follow (or unset) follows the app's setting.
        list shows env values as ••••; get env.<NAME> prints one. Other Macs
        cannot use it (zetty remote run refuses config).

        CHANGES SETTINGS: set and unset save at once; server-project also moves
        the project's panes to or from Zetty's server.
        """,
        "tiles": """
        usage: zetty tiles [--on | --off] [--profile <name>]
               zetty tiles list [--json]
               zetty tiles open <name>
               zetty tiles new [<name>]
               zetty tiles rename <old> <new> | rename <old> --to <new>
               zetty tiles duplicate <name> [<new>]
               zetty tiles delete <name>
               zetty tiles attach [--pane <id> | --cwd <path>] [--slot <n>] [--view <name>]
               zetty tiles detach [--slot <n>] [--collapse] [--view <name>]
               zetty tiles split [--slot <n>] [--horizontal] [--view <name>]

        The grid of running sessions (⇧⌘G) and its saved views.

          (no subcommand)   toggle the grid; --on/--off set it; --profile opens
                            a saved view by name
          list              saved views (● showing, ○ open); read-only
          open / new        open a view, or create one, and show the grid
          rename / duplicate / delete
                            manage saved views (delete keeps the panes running)
          attach            show a pane's tab in a tile: its slot if already there,
                            else --slot, else the first hole, else split the
                            focused tile. Prints the slot (1-based)
          detach            empty a slot (default: the focused tile); --collapse
                            also merges its split away
          split             split a slot (stacked with --horizontal); prints the
                            new slot number
        attach/detach/split edit a view without bringing the grid up.

        Destroys no session. `delete` removes a saved view for good.
        """,
        "scratch": """
        usage: zetty scratch [--focus]

        Open a project-less, ephemeral terminal rooted at home (the Scratch
        section), in the background by default, and spawn its shell. Prints its
        pane id. Scratch terminals are never saved and die with the app.

          --focus   switch to it (with the tile grid up: put it in the focused tile)

        Creates a terminal; destroys nothing.
        """,
        "scratch-clear": """
        usage: zetty scratch-clear [--force]

        Close EVERY scratch terminal at once and end their sessions.
        Busy panes (anything but a bare shell in front) are refused with an
        error naming them; --force closes them anyway. It never waits on a
        dialog.

          --force   clear them even when some are busy

        DESTRUCTIVE: kills whatever is running in all scratch terminals.
        """,
        "quit": """
        usage: zetty quit [--kill-sessions | --simulate-restart | --simulate-power-loss] [--force]

        Quit the zetty app. No confirmation dialog. Preserved sessions keep
        running and reattach on the next launch unless a flag says otherwise.
        When the quit would END sessions — any flag below but --force, or
        preserve-sessions off — busy panes are refused with an error naming them unless --force.

          --kill-sessions      also kill every preserved zmx session (full shutdown)
          --simulate-restart   run the restart-recovery snapshot, then kill the
                               sessions as a real restart would (testing aid)
          --simulate-power-loss
                               write the recovery checkpoint (when
                               zetty-restart-recovery is on), then kill the
                               sessions and quit with no restart snapshot, as a
                               power cut would (testing aid)
          --force              quit even when that ends busy panes

        DESTRUCTIVE: closes the app every pane lives in; with any of the three
        session flags, every running process in every pane is killed.
        """,
        "accounts": """
        usage: zetty accounts [--probe] [--json]

        List agent accounts (e.g. Claude logins) and where each one's config
        lives.

          --probe   also ask each account who it is signed in as (one process per
                    account, so it is opt-in)
          --json    machine-readable output

        \(readOnly)
        """,
        "attach": """
        usage: zetty attach <machine>:<pane>

        Show another Mac's pane in this terminal. Zetty runs this for you when you
        open another Mac's project; <machine> is its Tailscale name or address,
        <pane> the pane's 8-hex id there (from `zetty status` on that Mac).

        The only verb that opens a network connection, straight to that Mac's
        Zetty (it must serve, and keep sessions for the pane's project). This
        Mac's Zetty app dials it through its own Tailscale device and hands
        the connection over, so the app must be running and signed in here
        (Settings → Remote). It reconnects by itself when the link drops,
        and says so in the pane.

        Changes nothing on either Mac: closing the pane only lets go of it.
        """,
        "remote": """
        usage: zetty remote list [--json]
               zetty remote open <machine> <project>
               zetty remote close
               zetty remote sign-in [--json]
               zetty remote run <machine> <verb> [args …]

        Other Macs (zetty-remote-machines), from the command line.

        list    each other Mac this Zetty lists: its state (online, offline,
                connecting, needs-update, refused), the sidebar's summary, its
                address and when it was last seen, then the other Mac's project
                the window shows, if any. First, if this Mac's Zetty device is
                down (signed out, its server not running), why ("Tailscale:
                …", `problem` in --json). --json adds every Mac's projects,
                tabs and pane ids.
        open    show that Mac's project in the window, as clicking it in the
                sidebar does. <machine> is its name or Tailscale node id,
                <project> a project's name or id there (`remote list --json`).
                Each pane of the shown tab runs its own `zetty attach` relay
                (`zetty-rs --server <machine> attach` for another machine's
                server, listed while zetty-server is on).
        close   leave it and show this Mac's project as it was.
        sign-in ask Tailscale for a fresh sign-in page for this Mac and print
                it with a QR code (in a terminal), so a Mac you reach over SSH
                or screen sharing can be signed in from your phone or another
                computer. Zetty carries on by itself once you approve. Says so
                when it's already signed in; fails while Other Macs and the
                server are all off.
                Anyone who opens the page can sign this Mac in to their own
                Tailscale account, so don't share it. --json gives state, url,
                account and device.
        run     run a zetty command on that Mac, as if typed there: the same
                verbs, flags and output (zetty remote run mini status). Needs
                Serve on that Mac. A name two Macs share is refused: give the
                id from `remote list --json`. Paths are that Mac's: give them
                absolute or as ~/… (a relative path is refused). Name the pane with
                --pane <full 8-character id> or --cwd, new-tab or clone with
                --project, and tiles attach/detach/split with --view (detach
                and split also --slot), since nothing here knows what is
                focused there. run, zmx, attach, remote and version work on this Mac
                only. Destructive verbs refuse busy panes there unless
                --force, and quit can't be undone from here. Waits up to two
                minutes for the answer.

        list, open, close and sign-in change nothing on either Mac's
        workspace; run does whatever its verb does, on that Mac.
        """,
        "zmx": """
        usage: zetty zmx <args …>

        Run zmx, Zetty's session keeper, with the arguments unchanged (execs it;
        the app need not be running). Commands that name sessions (history,
        send, kill, attach, …) use the zmx that each session's daemon runs,
        since zmx 1.0 refuses, or hangs, across versions; everything else uses
        the zmx bundled with this Zetty. ZMX_DIR is honored. Your own `zmx`
        (Homebrew) is never involved.

        `zetty zmx migrate` is Zetty's own: it moves panes onto the bundled zmx
        (`zetty zmx migrate --help`).

        `zetty zmx list` and `zetty zmx history <session>` only read; `kill`
        ends sessions.
        """,
        "migrate": """
        usage: zetty migrate [--all | --project <name> | <pane>] [--force] [--dry-run] [--json]

        Move this Mac's panes from zmx onto Zetty's server, in place. Turns
        `zetty-server` on if it is off, makes each project a Server Project
        (Home gets Server Panes), then moves its panes one at a time: an idle
        shell keeps its directory with its old screen shown above, and a
        Claude or Codex is resumed on its conversation. A hibernated project
        is only switched; it wakes on the server. The answer comes before the
        panes move; run it again to move the ones it left.

          --all             every project (the default)
          --project <name>  one project (its name or id)
          <pane>            one pane (a unique prefix of its 8-hex id); its
                            project is switched whole
          --force           also move busy panes, ending what runs in them
          --dry-run         say what it would do, and do nothing
          --json            print the answer as JSON

        Without --force a pane is left, with the reason, while anything but an
        idle shell or an agent at rest runs in it, or another Mac shows it. A
        pane being typed in moves once it has been quiet for 30 seconds. The
        pane you run this from never moves. Scratch projects stay as they are.
        It exits 1 when a project can't be switched or a named pane is left.

        DESTRUCTIVE with --force: ends the commands busy panes are running.
        """,
        "move": """
        usage: zetty move <project> --to <mac> [--dry-run] [--force] [--brief <file>] [--json]
               zetty move --resume <project> [--json]

        Move a project's work to another Mac running Zetty, to carry on there:
        its agents write handoff briefs and stop, its files go over (git work
        by its commits, anything else copied), and the project opens on <mac>
        with its layout and each agent resumed on its brief. Here it is
        parked, marked as moved. Move it back the same way.

          --to <mac>        the Mac to move to (zetty remote list shows them)
          --dry-run         say what would go and how, and do nothing
          --force           also interrupt agents in the middle of a turn
          --brief <file>    the asking agent's own brief (up to 1 MiB): an
                            agent moving its own project writes its brief
                            first, since it can't be asked to mid-command
          --resume          bring back into use here a project whose move
                            failed or may have landed
          --json            print the answer as one JSON object

        Never prompts: a refusal says why and what to run instead. Exits 0
        when moved (or planned), 1 when refused or failed with the work still
        here, and 3 when it may have moved: check <mac> before resuming here.
        """,
        "zmx migrate": """
        usage: zetty zmx migrate (<pane> | --all) [--force] [--json]

        Move panes whose session still runs an older zmx onto the zmx bundled
        with this Zetty, now, instead of waiting for Zetty to do it once they
        are at rest. Each moves into a new session in the same place: an idle
        shell keeps its directory and screen, and a Claude or Codex is resumed
        on its conversation. One pane moves at a time; the answer comes first.
        `zetty status` shows the zmx version of each pane still waiting.

          <pane>      the pane to move (a unique prefix of its 8-hex id)
          --all       every pane still on an older zmx
          --force     also move busy panes, ending what runs in them; an agent
                      is still resumed, and one with no conversation stays
          --json      print the answer as JSON

        Without --force a pane is left, with the reason, while anything but an
        idle shell or a Claude at rest runs in it, or another Mac shows it.

        DESTRUCTIVE with --force: ends the commands busy panes are running.
        """,
        "run": """
        usage: zetty run <account> [args …]

        Run that account's agent in THIS terminal (execs it; the app need not be
        running). Everything after the account name — `--help` included — is
        passed to the harness, so `zetty run work --help` shows the harness's
        own help. An unknown account name is an error, never the default login.
        A `<harness>-<account>` shortcut (`claude-work`) exists for each account.

        Starts an agent; destroys nothing.
        """,
    ]

    /// The flags of a verb that takes nothing else, or nil — having said why —
    /// when anything unknown is present. `scratch-clear --bogus` and
    /// `quit --kil-sessions` used to ignore what they did not recognise and act.
    private static func parseFlags(_ arguments: [String], allowed: Set<String>) -> Set<String>? {
        for argument in arguments where !allowed.contains(argument) {
            _ = failure("unknown argument \"\(argument)\"")
            return nil
        }
        return Set(arguments)
    }

    // MARK: - Commands

    private static func runStatus(_ arguments: [String]) -> Int32 {
        switch roundTrip(.status) {
        case .status(let snapshot):
            printStatus(snapshot, json: arguments.contains("--json"))
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func runSend(_ arguments: [String]) -> Int32 {
        var target = PaneSelector.focused
        var keys: [String] = []
        var enter = false
        var textParts: [String] = []
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--key":
                index += 1
                guard index < arguments.count else { return failure("--key needs a value") }
                guard KeyNotation.encode(arguments[index]) != nil else {
                    return failure("unknown key \"\(arguments[index])\"")
                }
                keys.append(arguments[index])
            case "--enter", "-e":
                enter = true
            default:
                textParts.append(arguments[index])
            }
            index += 1
        }
        let text = textParts.isEmpty ? nil : textParts.joined(separator: " ")
        guard text != nil || !keys.isEmpty || enter else {
            return failure("nothing to send — pass text, --key, or --enter")
        }
        return expectOK(.send(target: target, text: text, enter: enter, keys: keys), success: nil)
    }

    private static func runCapture(_ arguments: [String]) -> Int32 {
        var target = PaneSelector.focused
        var lines: Int?
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--lines":
                index += 1
                guard index < arguments.count, let count = Int(arguments[index]), count > 0 else {
                    return failure("--lines needs a positive number")
                }
                lines = count
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        switch roundTrip(.capture(target: target, lines: lines)) {
        case .text(let text):
            print(text)
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func runAccounts(_ arguments: [String]) -> Int32 {
        var probe = false
        var json = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--probe":
                probe = true
            case "--json":
                json = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        switch roundTrip(.accounts(probe: probe)) {
        case .accounts(let snapshot):
            if json {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                if let data = try? encoder.encode(snapshot) {
                    print(String(decoding: data, as: UTF8.self))
                }
            } else {
                for line in accountLines(snapshot) { print(line) }
            }
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    /// Plain-text rendering for `zetty accounts`, kept pure so it is testable.
    ///
    /// The Default account is always listed: it is what a pane uses when nothing
    /// else is chosen, so a listing without it would look like "no accounts in
    /// use" rather than "one, the built-in one".
    public static func accountLines(_ snapshot: AccountsSnapshot) -> [String] {
        var lines: [String] = []
        let width = max(7, snapshot.accounts.map(\.name.count).max() ?? 0)
        func pad(_ text: String) -> String {
            text.padding(toLength: max(width, text.count), withPad: " ", startingAt: 0)
        }
        // Widen the agent column to its longest entry so the columns line up.
        let agentWidth = max(6, snapshot.accounts.compactMap(\.agent?.count).max() ?? 0)
        for account in snapshot.accounts {
            let identity = [account.email, account.orgName].compactMap { $0 }.joined(separator: " · ")
            var fields = ["\(account.loggedIn == false ? "○" : "●") \(pad(account.name))"]
            fields.append((account.agent ?? "?")
                .padding(toLength: agentWidth, withPad: " ", startingAt: 0))
            fields.append(identity.isEmpty ? "(identity unknown — run with --probe)" : identity)
            fields.append(account.directory)
            lines.append(fields.joined(separator: "  "))
        }
        lines.append("  \(pad("default"))  "
            + "".padding(toLength: agentWidth, withPad: " ", startingAt: 0)
            + "  (your original login)  " + (snapshot.defaultDirectory ?? "~"))
        return lines
    }

    /// `zetty run <account> [args …]` — exec the account's harness HERE.
    ///
    /// Deliberately does not touch the control socket to do its job, so it works
    /// with the app closed, in Terminal.app, or over SSH. Everything after the
    /// account name is passthrough, so the harness sees its own flags untouched.
    /// `zetty attach <machine>:<pane>`: the relay inside a remote pane. The
    /// machine's display name comes from `ZETTY_REMOTE_MACHINE` (set by the
    /// app, since a surface command can't quote a name with spaces).
    private static func runAttach(_ arguments: [String]) -> Int32 {
        guard arguments.count == 1, let target = RemoteAttachTarget.parse(arguments[0]) else {
            FileHandle.standardError.write(Data("zetty attach: expected <machine>:<pane>, e.g. office-mac-mini:ab12cd34\n".utf8))
            return 64
        }
        let name = ProcessInfo.processInfo.environment["ZETTY_REMOTE_MACHINE"].flatMap { $0.isEmpty ? nil : $0 }
        return RemoteRelay.run(target: target, machineName: name ?? target.host)
    }

    /// `zetty remote list|open|close|sign-in`.
    private static func runRemote(_ arguments: [String]) -> Int32 {
        func usage() -> Int32 {
            FileHandle.standardError.write(Data("""
                usage: zetty remote list [--json]
                       zetty remote open <machine> <project>
                       zetty remote close
                       zetty remote sign-in [--json]
                       zetty remote run <machine> <verb> [args …]

                """.utf8))
            return 2
        }
        switch arguments.first {
        case "run":
            guard arguments.count >= 3 else { return usage() }
            return runOnMachine(arguments[1], Array(arguments.dropFirst(2)))
        case "list":
            let flags = Array(arguments.dropFirst())
            guard flags.allSatisfy({ $0 == "--json" }) else { return usage() }
            switch roundTrip(.remoteList) {
            case .remote(let report):
                if flags.isEmpty {
                    for line in remoteLines(report) { print(line) }
                } else {
                    let encoder = JSONEncoder()
                    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                    if let data = try? encoder.encode(report) {
                        print(String(decoding: data, as: UTF8.self))
                    }
                }
                return 0
            case .error(let message): return failure(message)
            default: return failure("unexpected response")
            }
        case "open":
            guard arguments.count == 3 else { return usage() }
            return expectOK(.remoteOpen(machine: arguments[1], project: arguments[2]), success: nil)
        case "close":
            guard arguments.count == 1 else { return usage() }
            return expectOK(.remoteClose, success: nil)
        case "sign-in":
            let flags = Array(arguments.dropFirst())
            guard flags.allSatisfy({ $0 == "--json" }) else { return usage() }
            switch roundTrip(.remoteSignIn) {
            case .signIn(let report):
                if flags.isEmpty {
                    for line in signInLines(report, drawCode: isatty(STDOUT_FILENO) == 1) { print(line) }
                } else if let json = signInJSON(report) {
                    print(json)
                }
                return 0
            case .error(let message): return failure(message)
            default: return failure("unexpected response")
            }
        default:
            return usage()
        }
    }

    /// Plain-text rendering for `zetty remote sign-in`, kept pure so it is
    /// testable. The QR code only when printing to a terminal.
    public static func signInLines(_ report: RemoteSignInReport, drawCode: Bool) -> [String] {
        switch report.state {
        case .signedIn:
            let device = report.device ?? "this Mac"
            return [report.account.map { "Already signed in to Tailscale as \($0) · \(device)." }
                    ?? "Already signed in to Tailscale · \(device)."]
        case .needsApproval:
            return ["Signed in. Waiting for your tailnet's admin to approve this Mac in Tailscale."]
        case .needsSignIn:
            var lines = ["Open this page on any device to sign this Mac in to Tailscale:", report.url ?? "?"]
            if drawCode, let modules = report.modules {
                lines.append("")
                lines += QRText.lines(modules)
                lines.append("")
                lines.append("Or scan the code with your phone's camera. Zetty carries on once you approve.")
            } else {
                lines.append("Zetty carries on once you approve.")
            }
            lines.append("Anyone with this page can sign this Mac in to their Tailscale account, so don't share it.")
            lines.append("For agents and scripts: zetty remote sign-in --json")
            return lines
        }
    }

    /// `zetty remote sign-in --json`: the report without its code.
    public static func signInJSON(_ report: RemoteSignInReport) -> String? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        return (try? encoder.encode(report.withoutCode)).map { String(decoding: $0, as: UTF8.self) }
    }

    /// Plain-text rendering for `zetty remote list`, kept pure so it is testable.
    public static func remoteLines(_ report: RemoteMachinesReport) -> [String] {
        guard report.listing else {
            return ["Other Macs is off: turn on zetty-remote-machines (Settings → Remote)"]
        }
        var lines = report.problem.map { ["Tailscale: " + $0] } ?? []
        if report.machines.isEmpty { lines.append("no other Macs yet") }
        let width = report.machines.map(\.name.count).max() ?? 0
        for machine in report.machines {
            let mark = machine.state == "online" ? "●" : "○"
            var fields = [mark + " " + machine.name.padding(toLength: width, withPad: " ", startingAt: 0),
                          machine.summary]
            if let address = machine.address { fields.append(address) }
            lines.append(fields.joined(separator: "  "))
        }
        if let shown = report.shown {
            let what = shown.placeholder
                ?? (shown.panes.isEmpty ? "no panes" : shown.panes.joined(separator: " "))
            lines.append("showing \(shown.machine) › \(shown.project ?? shown.projectID), tab \(shown.tab + 1): " + what)
        }
        lines.append("serving: " + (report.serving ? "on, port \(report.port)" : "off"))
        return lines
    }

    private static func runRunAccount(_ arguments: [String]) -> Int32 {
        let home = NSHomeDirectory()
        let store = AgentAccountStore(
            directory: ZettyPaths.applicationSupportDirectory(home: home))
        let accounts = store.load().accounts

        guard let name = arguments.first else {
            print("usage: zetty run <account> [args …]")
            if accounts.isEmpty {
                print("no accounts configured — add one in Settings (⌘,) → Accounts")
            } else {
                print("accounts: " + accounts.map(\.name).joined(separator: ", "))
            }
            return 2
        }

        let plan: AccountRunPlan
        switch AccountRun.plan(accountName: name,
                               arguments: Array(arguments.dropFirst()),
                               accounts: accounts, home: home) {
        case .success(let resolved):
            plan = resolved
        case .failure(.noAccountsConfigured):
            return failure("no accounts configured — add one in Settings (⌘,) → Accounts")
        case .failure(.unknownAccount(let wanted, let available)):
            return failure("unknown account \"\(wanted)\" — known accounts: "
                + available.joined(separator: ", "))
        case .failure(.agentNotInCatalog(let agentID, let accountName)):
            return failure("account \"\(accountName)\" names an unknown agent \"\(agentID)\"")
        }

        // Codex refuses to start when its config dir does not exist, and a
        // fresh account's directory may never have been created.
        if let directory = plan.configDirectory {
            do {
                try FileManager.default.createDirectory(
                    atPath: directory, withIntermediateDirectories: true)
            } catch {
                return failure("couldn't create \(directory): \(error.localizedDescription)")
            }
        }

        // Advisory: tell the app which account this pane is now running, so the
        // status chip stops naming the account the pane was spawned with. The
        // exec proceeds regardless — outside a Zetty pane, or with the app
        // closed, there is simply nobody to tell.
        if let surface = ProcessInfo.processInfo.environment["ZETTY_SURFACE"] {
            notify(.accountRunning(surface: surface, account: plan.accountID))
        }

        for (key, value) in plan.environment { setenv(key, value, 1) }

        // execvp replaces this process, so the harness owns the terminal and no
        // zetty lingers. It only returns on failure.
        let argv: [String] = [plan.command] + plan.arguments
        var cArgs: [UnsafeMutablePointer<CChar>?] = argv.map { strdup($0) }
        cArgs.append(nil)
        execvp(plan.command, &cArgs)
        return failure("couldn't launch \"\(plan.command)\": "
            + String(cString: strerror(errno)))
    }

    /// Picks the zmx for a `zetty zmx` command line, set by the app binary
    /// (`ZmxBinaries.resolveForCLI`): a path, or why there is none.
    nonisolated(unsafe) public static var zmxResolver: (([String]) -> (path: String?, problem: String?))?

    /// `zetty zmx <args …>` — exec zmx HERE with the arguments unchanged.
    private static func runZmx(_ arguments: [String]) -> Int32 {
        if arguments.first == "migrate" { return runZmxMigrate(Array(arguments.dropFirst())) }
        guard !arguments.isEmpty else {
            print(commandHelp["zmx"] ?? "usage: zetty zmx <args …>")
            return 2
        }
        guard let resolver = zmxResolver else { return failure("zmx isn't available from this binary") }
        let choice = resolver(arguments)
        guard let path = choice.path else { return failure(choice.problem ?? "no zmx found") }
        // Never "inside" a session: an inherited ZMX_SESSION changes what
        // attach and kill do. This process is about to become zmx, so the
        // change touches nothing else.
        unsetenv("ZMX_SESSION")
        let argv = [path] + arguments
        var cArgs: [UnsafeMutablePointer<CChar>?] = argv.map { strdup($0) }
        cArgs.append(nil)
        execv(path, &cArgs)
        return failure("couldn't launch \"\(path)\": " + String(cString: strerror(errno)))
    }

    /// `zetty zmx migrate (<pane> | --all) [--force] [--json]`: Zetty's own
    /// verb under `zmx`, sent to the app (zmx has no `migrate`).
    private static func runZmxMigrate(_ arguments: [String]) -> Int32 {
        var pane: String?
        var all = false
        var force = false
        var json = false
        for argument in arguments {
            switch argument {
            case "--all": all = true
            case "--force": force = true
            case "--json": json = true
            default:
                guard !argument.hasPrefix("-"), pane == nil else {
                    FileHandle.standardError.write(Data("Zetty: unexpected argument \"\(argument)\"\n".utf8))
                    return 2
                }
                pane = argument
            }
        }
        guard all != (pane != nil) else {
            FileHandle.standardError.write(Data("Zetty: name one pane, or pass --all\n".utf8))
            return 2
        }
        switch roundTrip(.zmxMigrate(pane: pane, force: force)) {
        case .zmxMigration(let report):
            if json {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                if let data = try? encoder.encode(report) { print(String(data: data, encoding: .utf8) ?? "{}") }
            } else {
                for line in zmxMigrationLines(report) { print(line) }
            }
            // A named pane that stays put is the caller's error.
            return pane != nil && !report.left.isEmpty ? 1 : 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    /// `zetty migrate [--all | --project <name> | <pane>] [--force]
    /// [--dry-run] [--json]`: sent to the app, which answers before the
    /// panes move. Its wait covers starting the server and the switches.
    private static func runMigrate(_ arguments: [String]) -> Int32 {
        var pane: String?
        var project: String?
        var all = false
        var force = false
        var dryRun = false
        var json = false
        // The pane this runs in, never moved: given by the app when zetty-rs
        // forwarded the verb, else this process's own.
        var asker = (Self.environment ?? ProcessInfo.processInfo.environment)["ZETTY_SURFACE"]
            .flatMap { $0.isEmpty ? nil : $0 }
        var index = 0
        func usage(_ message: String) -> Int32 {
            FileHandle.standardError.write(Data("Zetty: \(message)\n".utf8))
            return 2
        }
        while index < arguments.count {
            let argument = arguments[index]
            switch argument {
            case "--all": all = true
            case "--force": force = true
            case "--dry-run": dryRun = true
            case "--json": json = true
            case "--project":
                index += 1
                guard index < arguments.count, project == nil else { return usage("--project needs one value") }
                project = arguments[index]
            case "--asker":
                index += 1
                guard index < arguments.count else { return usage("--asker needs a pane") }
                asker = arguments[index]
            default:
                guard !argument.hasPrefix("-"), pane == nil else {
                    return usage("unexpected argument \"\(argument)\"")
                }
                pane = argument
            }
            index += 1
        }
        guard [all, pane != nil, project != nil].filter({ $0 }).count <= 1 else {
            return usage("name one pane, one --project, or --all")
        }
        let request = ControlRequest.serverMigrate(pane: pane, project: project, force: force,
                                                   dryRun: dryRun, asker: asker)
        let response = transport.map { $0.send(request) }
            ?? socketRoundTrip(request, timeout: ServerMigration.serverStartWait + 30)
        switch response {
        case .serverMigration(let report):
            if json {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                if let data = try? encoder.encode(report) { print(String(data: data, encoding: .utf8) ?? "{}") }
            } else {
                for line in serverMigrationLines(report) { print(line) }
            }
            // A refused project, or a named pane that stays put, is the
            // caller's error, said on stderr too.
            if let why = serverMigrationFailure(report, namedPane: pane != nil) { return failure(why) }
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    /// `zetty move <project> --to <mac> [--dry-run] [--force] [--brief
    /// <file>] [--json]` or `zetty move --resume <project> [--json]`: sent
    /// to the app, which answers once the move has landed or failed.
    private static func runMove(_ arguments: [String]) -> Int32 {
        var project: String?
        var to: String?
        var dryRun = false
        var force = false
        var resume = false
        var json = false
        var briefPath: String?
        // The pane this runs in: given by the app when zetty-rs forwarded
        // the verb, else this process's own. Another Mac's pane means
        // nothing to the Mac a `remote run` reaches.
        let environment = Self.environment ?? ProcessInfo.processInfo.environment
        var asker = remoteMachine != nil ? nil
            : (environment["ZETTY_PANE"] ?? environment["ZETTY_SURFACE"]).flatMap { $0.isEmpty ? nil : $0 }
        func usage(_ message: String) -> Int32 {
            FileHandle.standardError.write(Data("Zetty: \(message)\n".utf8))
            return 2
        }
        var index = 0
        while index < arguments.count {
            let argument = arguments[index]
            switch argument {
            case "--dry-run": dryRun = true
            case "--force": force = true
            case "--resume": resume = true
            case "--json": json = true
            case "--to", "--brief", "--asker":
                index += 1
                guard index < arguments.count else { return usage("\(argument) needs a value") }
                let value = arguments[index]
                switch argument {
                case "--to": to = value
                case "--brief": briefPath = value
                default: asker = value
                }
            default:
                guard !argument.hasPrefix("-"), project == nil else {
                    return usage("unexpected argument \"\(argument)\"")
                }
                project = argument
            }
            index += 1
        }
        guard let project else { return usage("name the project to move") }
        let request: ControlRequest
        if resume {
            guard to == nil, !dryRun, !force, briefPath == nil else {
                return usage("--resume takes only the project (and --json)")
            }
            request = .moveResume(project: project)
        } else {
            guard let to, !to.isEmpty else { return usage("name the Mac to move to with --to <mac>") }
            var brief: String?
            if let briefPath {
                switch readBrief(briefPath) {
                case .success(let text): brief = text
                case .failure(let refusal): return usage(refusal.message)
                }
            }
            request = .moveProject(project: project, to: to, dryRun: dryRun, force: force,
                                   brief: brief, asker: asker)
        }
        var response = transport.map { $0.send(request) }
            ?? socketRoundTrip(request, timeout: ProjectMove.callLimit + 30)
        // The app went quiet after a move was asked of it (it quit, or
        // crashed): the move was under way and may have landed. A plan or a
        // resume moves nothing, and an app never reached was never asked.
        if case .error(let message) = response, message == noResponse, !resume, !dryRun, let to {
            response = .move(MoveOutcome(outcome: "uncertain", project: project, from: "", to: to,
                                         reason: "Zetty stopped answering mid-move",
                                         next: "zetty move --resume \(project)"))
        }
        switch response {
        case .move(let outcome):
            if json {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                if let data = try? encoder.encode(outcome) { print(String(decoding: data, as: UTF8.self)) }
            } else {
                for line in moveLines(outcome) { print(line) }
            }
            let code = MoveOutcome.exitCode(outcome.outcome)
            // zetty-rs carries back only stderr for a failure: say why there too.
            if code != 0 {
                FileHandle.standardError.write(Data("Zetty: \(moveFailure(outcome))\n".utf8))
            }
            return code
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    /// The `--brief` file's text: up to `ProjectMove.briefLimit`, UTF-8.
    static func readBrief(_ path: String) -> Result<String, RemoteRunRefusal> {
        let url = URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
        guard let handle = try? FileHandle(forReadingFrom: url) else {
            return .failure(RemoteRunRefusal(message: "can't read the brief at \(path)"))
        }
        defer { try? handle.close() }
        let data = (try? handle.read(upToCount: ProjectMove.briefLimit + 1)) ?? Data()
        guard data.count <= ProjectMove.briefLimit else {
            return .failure(RemoteRunRefusal(message: "the brief at \(path) is over 1 MiB"))
        }
        guard let text = String(data: data, encoding: .utf8) else {
            return .failure(RemoteRunRefusal(message: "the brief at \(path) is not UTF-8 text"))
        }
        return .success(text)
    }

    /// The human-readable `zetty move` answer. Pure, so it is testable.
    public static func moveLines(_ outcome: MoveOutcome) -> [String] {
        var lines: [String] = []
        switch outcome.outcome {
        case "moved":
            lines.append("moved \(outcome.project) to \(outcome.to)" + (outcome.path.map { " (\($0))" } ?? ""))
        case "planned":
            lines.append("would move \(outcome.project) to \(outcome.to)" + (outcome.path.map { " (\($0))" } ?? ""))
        case "resumed":
            lines.append("resumed \(outcome.project) here")
        case "uncertain":
            lines.append("\(outcome.project) may have moved to \(outcome.to): check \(outcome.to) before resuming here")
        default:
            lines.append("\(outcome.project) did not move to \(outcome.to): \(outcome.reason ?? outcome.outcome)")
        }
        if let sent = outcome.sent {
            var line = "sent \(sent.files) files, \(sent.bytes) bytes (\(sent.mode))"
            if let seconds = sent.seconds {
                line += " in \(ProjectMove.durationText(seconds))"
                if seconds >= 1 { line += String(format: ", %.2f MB/s", Double(sent.bytes) / 1e6 / seconds) }
            }
            if let wire = sent.wireBytes, wire < sent.bytes { line += "; \(wire) bytes on the wire" }
            lines.append(line)
            if let link = sent.link { lines.append("link: \(link)") }
            lines += (sent.there ?? []).map { "there: \($0)" }
        }
        lines += outcome.panes.map { "tab \($0.tab + 1) pane \($0.leaf + 1) (\($0.kind)): \($0.result)" }
        lines += outcome.notMoved.map { "not moved: \($0)" }
        if outcome.outcome != "refused" && outcome.outcome != "failed", let reason = outcome.reason {
            lines.append(reason)
        }
        if let next = outcome.next { lines.append("next: \(next)") }
        return lines
    }

    /// Why `zetty move` did not exit 0, for stderr.
    static func moveFailure(_ outcome: MoveOutcome) -> String {
        if outcome.outcome == "uncertain" {
            return "\(outcome.project) may have moved to \(outcome.to); check \(outcome.to)"
                + (outcome.reason.map { " (\($0))" } ?? "")
        }
        return "\(outcome.project) did not move: \(outcome.reason ?? outcome.outcome)"
            + (outcome.next.map { "; \($0)" } ?? "")
    }

    // MARK: - config

    private static func runConfig(_ arguments: [String]) -> Int32 {
        let invocation: (command: ConfigCommand, json: Bool)
        switch parseConfigInvocation(arguments) {
        case .success(let parsed): invocation = parsed
        case .failure(let usage):
            FileHandle.standardError.write(Data("Zetty: \(usage.message)\n".utf8))
            return 2
        }
        switch roundTrip(.config(invocation.command)) {
        case .config(let report):
            if let message = report.message, !invocation.json {
                print(message)
            } else {
                print(renderConfig(report, json: invocation.json, action: invocation.command.action))
            }
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    /// `zetty config`'s arguments as a command. Options come before the key;
    /// everything after it is the value, flags included. `list` has no key,
    /// so its options go anywhere. The failure is the usage error to print.
    public static func parseConfig(_ arguments: [String]) -> Result<ConfigCommand, SettingRefusal> {
        parseConfigInvocation(arguments).map { $0.command }
    }

    private static func parseConfigInvocation(_ arguments: [String])
        -> Result<(command: ConfigCommand, json: Bool), SettingRefusal> {
        let usage = { (message: String) -> Result<(command: ConfigCommand, json: Bool), SettingRefusal> in
            .failure(SettingRefusal(message))
        }
        let subVerbs = "list, get, set, unset"
        guard let first = arguments.first, let action = ConfigCommand.Action(rawValue: first) else {
            return usage("zetty config takes \(subVerbs) (zetty config --help)")
        }
        var command = ConfigCommand(action: action)
        var json = false
        var rest = Array(arguments.dropFirst())
        // Options until the key.
        while let next = rest.first, next.hasPrefix("--") {
            rest.removeFirst()
            switch next {
            case "--project":
                guard let name = rest.first else { return usage("--project needs a project's name or id") }
                command.project = name
                rest.removeFirst()
            case "--json" where action != .set && action != .unset: json = true
            case "--all" where action == .list: command.all = true
            case "--add" where action == .set: command.add = true
            default: return usage("zetty config \(first): unexpected option \(next)")
            }
        }
        switch action {
        case .list:
            guard rest.isEmpty else { return usage("zetty config list takes no key (zetty config get <key>)") }
        case .get, .unset:
            guard rest.count == 1 else { return usage("zetty config \(first) takes one key: zetty config \(first) <key>") }
            command.key = rest[0]
        case .set:
            guard let key = rest.first else { return usage("zetty config set <key> <value>") }
            command.key = key
            guard rest.count > 1 else {
                return usage("zetty config set \(key) needs a value (zetty config unset \(key) for the default)")
            }
            command.value = joinedValue(Array(rest.dropFirst()))
        }
        return .success((command, json))
    }

    /// The words after the key as one value. One word is taken as it is; of
    /// several, one the shell kept together around a space is single-quoted,
    /// so a command line (`agent.claude claude --flag "two words"`) keeps it.
    static func joinedValue(_ words: [String]) -> String {
        guard words.count > 1 else { return words.first ?? "" }
        return words.map(shellWord).joined(separator: " ")
    }

    /// `word` as the shell would need it typed to stay one plain word: as it
    /// is when every character is in `plainShellCharacters`, else
    /// single-quoted. An allowlist, so `;`, `$(…)`, backticks, `|`, `&` and
    /// globs the caller's shell kept quoted stay quoted when the stored
    /// command line runs later.
    static func shellWord(_ word: String) -> String {
        if !word.isEmpty, word.unicodeScalars.allSatisfy(plainShellCharacters.contains) { return word }
        return "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    private static let plainShellCharacters = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_@%+=:,./-")

    /// The human or JSON form of a config report. Pure, so it is testable.
    public static func renderConfig(_ report: ConfigReport, json: Bool,
                                    action: ConfigCommand.Action = .list) -> String {
        if json {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            return (try? encoder.encode(report)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        }
        let project = report.project.map { " --project \(shellWord($0.name))" } ?? ""
        guard !report.settings.isEmpty else {
            return "Every setting is at its default. See them all: zetty config list\(project) --all"
        }
        var lines: [String] = []
        if let project = report.project { lines += ["\(project.name) (\(project.id))", ""] }
        let width = (report.settings.map(\.key.count).max() ?? 0) + 2
        var groups: [String] = []
        for entry in report.settings where !groups.contains(entry.group) { groups.append(entry.group) }
        for (index, group) in groups.enumerated() {
            if index > 0 { lines.append("") }
            lines.append(group)
            for entry in report.settings where entry.group == group {
                var shown = entry.value.display
                if entry.value == .null, entry.effective != .null { shown = "follows: \(entry.effective.display)" }
                if entry.isDefault { shown += "  (default)" }
                lines.append("  " + entry.key.padding(toLength: width, withPad: " ", startingAt: 0) + shown)
            }
        }
        let key = report.settings.first?.key ?? ""
        lines += ["", action == .get
            ? "For agents and scripts: zetty config get\(project) --json \(key)"
            : "For agents and scripts: zetty config list\(project) --json"]
        return lines.joined(separator: "\n")
    }

    /// The human-readable `zmx migrate` answer. Pure, so it is testable.
    public static func zmxMigrationLines(_ report: ZmxMigrationReport) -> [String] {
        let bundled = report.bundledVersion.map { "zmx \($0)" } ?? "the bundled zmx"
        guard !report.moving.isEmpty || !report.left.isEmpty else {
            return ["every pane already runs \(bundled)"]
        }
        var lines = report.moving.map { "moving \($0.pane) (zmx \($0.version)) to \(bundled)" }
        lines += report.left.map { "left \($0.pane) (zmx \($0.version)): \($0.reason ?? "not moved")" }
        return lines
    }

    /// The human-readable `zetty migrate` answer. Pure, so it is testable.
    public static func serverMigrationLines(_ report: ServerMigrationReport) -> [String] {
        let dry = report.dryRun
        var lines: [String] = []
        if report.serverTurnedOn { lines.append(dry ? "would turn on Zetty's server" : "turned on Zetty's server") }
        lines += report.switched.map { dry ? "would switch \($0) to Zetty's server" : "switched \($0) to Zetty's server" }
        lines += report.serverPanes.map {
            dry ? "\($0): new panes would start on Zetty's server" : "\($0): new panes start on Zetty's server"
        }
        lines += report.refused.map(refusalLine)
        lines += report.moving.map {
            (dry ? "would move " : "moving ") + "\($0.pane) (\($0.project)) to Zetty's server"
        }
        lines += report.left.map(leftLine)
        guard !lines.isEmpty else { return ["every pane already runs on Zetty's server"] }
        let retryable = report.left.contains { !ServerMigration.permanentReasons.contains($0.reason ?? "") }
        if !dry, retryable { lines.append("run zetty migrate again to move the ones left") }
        return lines
    }

    private static func refusalLine(_ refusal: ServerMigrationReport.Refusal) -> String {
        "couldn't switch \(refusal.project): \(refusal.reason); its panes stay in zmx"
    }

    private static func leftLine(_ pane: ServerMigrationReport.Pane) -> String {
        "left \(pane.pane) (\(pane.project)): \(pane.reason ?? "not moved")"
    }

    /// Why `zetty migrate` exits 1, for stderr (all `zetty-rs` carries back):
    /// a project it could not switch, or the named pane left. nil: exit 0.
    public static func serverMigrationFailure(_ report: ServerMigrationReport, namedPane: Bool) -> String? {
        let lines = report.refused.map(refusalLine) + (namedPane ? report.left.map(leftLine) : [])
        return lines.isEmpty ? nil : lines.joined(separator: "\n")
    }

    private static func runNewTab(_ arguments: [String]) -> Int32 {
        var project: String?
        var account: String?
        var focus = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--project":
                index += 1
                guard index < arguments.count else { return failure("--project needs a value") }
                project = arguments[index]
            case "--account":
                index += 1
                guard index < arguments.count else { return failure("--account needs a value") }
                account = arguments[index]
            case "--focus":
                focus = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return expectPane(.newTab(project: project, focus: focus, account: account))
    }

    private static func runScratch(_ arguments: [String]) -> Int32 {
        var focus = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--focus":
                focus = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return expectPane(.scratch(focus: focus))
    }

    private static func runView(_ arguments: [String]) -> Int32 {
        // Positional path — joined so unquoted paths with spaces still work.
        let raw = arguments.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !raw.isEmpty else { return failure("view needs a file path") }
        guard let token = FilePathToken.parse(raw) else {
            return failure("not a usable path: \(raw)")
        }
        let absolute: String
        switch requestPath(token.path) {
        case .success(let path): absolute = path
        case .failure(let refusal): return failure(refusal.message)
        }
        return expectOK(.viewFile(path: absolute, line: token.line, column: token.column),
                        success: nil)
    }

    private static func runAddProject(_ arguments: [String]) -> Int32 {
        var name: String?
        var space: String?
        var focus = false
        var pathParts: [String] = []
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--name":
                index += 1
                guard index < arguments.count else { return failure("--name needs a value") }
                name = arguments[index]
            case "--space":
                index += 1
                guard index < arguments.count else { return failure("--space needs a value") }
                space = arguments[index]
            case "--focus":
                focus = true
            default:
                pathParts.append(arguments[index])
            }
            index += 1
        }
        // Positional path — joined so unquoted paths with spaces still work.
        let raw = pathParts.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !raw.isEmpty else {
            return failure("add-project needs a directory path")
        }
        let absolute: String
        switch requestPath(raw) {
        case .success(let path): absolute = path
        case .failure(let refusal): return failure(refusal.message)
        }
        return expectPane(.addProject(path: absolute, name: name, space: space, focus: focus))
    }

    private static func runNewSpace(_ arguments: [String]) -> Int32 {
        var colorID: String?
        var glyph: String?
        var nameParts: [String] = []
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--color":
                index += 1
                guard index < arguments.count else { return failure("--color needs a value") }
                colorID = arguments[index]
            case "--icon":
                index += 1
                guard index < arguments.count else { return failure("--icon needs a value") }
                glyph = arguments[index]
            default:
                nameParts.append(arguments[index])
            }
            index += 1
        }
        let name = nameParts.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else { return failure("new-space needs a name") }
        return expectOK(.newSpace(name: name, colorID: colorID, glyph: glyph), success: nil)
    }

    private static func runRenameSpace(_ arguments: [String]) -> Int32 {
        // Two free-form names can't be split by position alone once either
        // contains a space ("Client Acme"), so `--to` is the separator. The
        // quoted two-token form still works, which is what the usage line shows.
        let old: String
        let new: String
        if let marker = arguments.firstIndex(of: "--to") {
            old = arguments[..<marker].joined(separator: " ").trimmingCharacters(in: .whitespaces)
            new = arguments[(marker + 1)...].joined(separator: " ").trimmingCharacters(in: .whitespaces)
        } else {
            let positional = arguments.filter { !$0.hasPrefix("--") }
            guard positional.count == 2 else {
                return failure("rename-space needs the current name and the new name "
                    + "— quote names containing spaces, or use: rename-space <old> --to <new>")
            }
            old = positional[0]
            new = positional[1]
        }
        guard !old.isEmpty, !new.isEmpty else {
            return failure("rename-space needs the current name and the new name "
                + "— quote names containing spaces, or use: rename-space <old> --to <new>")
        }
        return expectOK(.renameSpace(name: old, newName: new), success: nil)
    }

    private static func runRemoveSpace(_ arguments: [String]) -> Int32 {
        let name = arguments.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else { return failure("remove-space needs a Space name") }
        return expectOK(.removeSpace(name: name), success: nil)
    }

    private static func runMoveToSpace(_ arguments: [String]) -> Int32 {
        var none = false
        var positional: [String] = []
        for argument in arguments {
            switch argument {
            case "--none":
                none = true
            default:
                positional.append(argument)
            }
        }
        guard let project = positional.first else {
            return failure("move-to-space needs a project name")
        }
        let space = positional.dropFirst().joined(separator: " ").trimmingCharacters(in: .whitespaces)
        if none {
            guard space.isEmpty else { return failure("pass a Space name or --none, not both") }
            return expectOK(.moveToSpace(project: project, space: nil), success: nil)
        }
        guard !space.isEmpty else {
            return failure("move-to-space needs a Space name (or --none to ungroup)")
        }
        return expectOK(.moveToSpace(project: project, space: space), success: nil)
    }

    private static func runNewProject(_ arguments: [String]) -> Int32 {
        var name: String?
        var gitInit = false
        var focus = false
        var pathParts: [String] = []
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--name":
                index += 1
                guard index < arguments.count else { return failure("--name needs a value") }
                name = arguments[index]
            case "--git":
                gitInit = true
            case "--focus":
                focus = true
            default:
                pathParts.append(arguments[index])
            }
            index += 1
        }
        // Positional path — joined so unquoted paths with spaces still work.
        let raw = pathParts.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !raw.isEmpty else {
            return failure("new-project needs a directory path to create")
        }
        let absolute: String
        switch requestPath(raw) {
        case .success(let path): absolute = path
        case .failure(let refusal): return failure(refusal.message)
        }
        return expectPane(.newProject(path: absolute, name: name, gitInit: gitInit, focus: focus))
    }

    private static func runClone(_ arguments: [String]) -> Int32 {
        var project: String?
        var name: String?
        var focus = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--project":
                index += 1
                guard index < arguments.count else { return failure("--project needs a value") }
                project = arguments[index]
            case "--name":
                index += 1
                guard index < arguments.count else { return failure("--name needs a value") }
                name = arguments[index]
            case "--focus":
                focus = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return expectPane(.cloneProject(project: project, name: name, focus: focus))
    }

    /// `update-clone`, `merge-clone` and `push-clone`: a clone's name in, a
    /// one-line summary out.
    private static func runCloneVerb(_ arguments: [String], verb: String,
                                     _ request: (String) -> ControlRequest) -> Int32 {
        let name = arguments.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else {
            return failure("\(verb) needs a clone name")
        }
        switch roundTrip(request(name)) {
        case .text(let summary):
            print(summary)
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func runRemoveProject(_ arguments: [String]) -> Int32 {
        var fetch = false
        var discard = false
        var force = false
        var nameParts: [String] = []
        for argument in arguments {
            switch argument {
            case "--fetch":   fetch = true
            case "--discard": discard = true
            case "--force":   force = true
            default:          nameParts.append(argument)
            }
        }
        guard !(fetch && discard) else {
            return failure("--fetch and --discard are mutually exclusive")
        }
        // Positional name — joined so unquoted multi-word names still work.
        let name = nameParts.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else {
            return failure("remove-project needs a project name")
        }
        return expectOK(.removeProject(name: name, fetch: fetch, discard: discard, force: force),
                        success: nil)
    }

    /// What a name-targeted project verb was asked for beyond its target.
    private struct ProjectVerbOptions {
        var force = false
        var handoff = true
        var wake = HandoffWakeChoice.resume
        /// `--self <pane>`: the pane asking (hibernate only).
        var asker: String?
    }

    /// Shared handler for name-targeted project commands (hibernate/wake).
    /// `--space <name>` targets every project in a Space instead of one
    /// project; `flags` are the others this verb takes, and any of the rest
    /// is an error rather than part of the name.
    private static func runProjectByName(_ arguments: [String], verb: String, flags: Set<String>,
                                         _ make: (String, ProjectVerbOptions) -> ControlRequest,
                                         space makeSpace: ((String, ProjectVerbOptions) -> ControlRequest)? = nil)
        -> Int32 {
        var wantsSpace = false
        var options = ProjectVerbOptions()
        var parts: [String] = []
        var remaining = arguments[...]
        while let argument = remaining.popFirst() {
            switch argument {
            case "--space": wantsSpace = true
            case "--self":
                guard flags.contains(argument) else { return failure("\(verb) does not take \(argument)") }
                guard let pane = remaining.popFirst(), !pane.hasPrefix("-") else {
                    return failure("--self needs a pane id")
                }
                options.asker = pane
            case "--force", "--no-handoff", "--fresh", "--shell":
                guard flags.contains(argument) else { return failure("\(verb) does not take \(argument)") }
                switch argument {
                case "--force":      options.force = true
                case "--no-handoff": options.handoff = false
                case "--fresh":
                    guard options.wake != .shell else { return failure("pass --fresh or --shell, not both") }
                    options.wake = .fresh
                default:
                    guard options.wake != .fresh else { return failure("pass --fresh or --shell, not both") }
                    options.wake = .shell
                }
            default: parts.append(argument)
            }
        }
        let name = parts.joined(separator: " ").trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty else {
            return failure("\(verb) needs a \(wantsSpace ? "Space" : "project") name")
        }
        if wantsSpace {
            guard let makeSpace else { return failure("\(verb) does not take --space") }
            guard options.asker == nil else { return failure("--self names a project's pane; it does not take --space") }
            return expectOK(makeSpace(name, options), success: nil)
        }
        // The asking pane is answered with what it should do next.
        guard options.asker == nil else { return expectOKOrText(make(name, options)) }
        return expectOK(make(name, options), success: nil)
    }

    private static func runSplit(_ arguments: [String]) -> Int32 {
        var target = PaneSelector.focused
        var vertical = true
        var account: String?
        var focus = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--horizontal":
                vertical = false
            case "--vertical":
                vertical = true
            case "--account":
                index += 1
                guard index < arguments.count else { return failure("--account needs a value") }
                account = arguments[index]
            case "--focus":
                focus = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return expectPane(.split(target: target, vertical: vertical, focus: focus, account: account))
    }

    private static func runBreak(_ arguments: [String]) -> Int32 {
        var target = PaneSelector.focused
        var focus = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--focus":
                focus = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return expectPane(.breakPane(target: target, focus: focus))
    }

    private static func runFocus(_ arguments: [String]) -> Int32 {
        guard let target = parseRequiredTarget(arguments) else {
            return failure("focus needs an explicit target: --pane <id> or --cwd <path>")
        }
        return expectOK(.focus(target: target), success: nil)
    }

    private static func runRestartAgent(_ arguments: [String]) -> Int32 {
        var target: PaneSelector?
        var force = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--force":
                force = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        // Explicit, like `close`: restarting whichever agent holds focus is
        // not something to do by accident.
        guard let target else {
            return failure("restart-agent needs an explicit target: --pane <id> or --cwd <path>")
        }
        return expectOK(.restartAgent(target: target, force: force), success: "restarting")
    }

    private static func runHandoff(_ arguments: [String]) -> Int32 {
        var target: PaneSelector?
        var to: String?
        var force = false
        var asking = false
        var cancel = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--to":
                index += 1
                guard index < arguments.count, !arguments[index].isEmpty else { return failure("--to needs a value") }
                to = arguments[index]
            case "--force":
                force = true
            case "--self":
                asking = true
            case "--cancel":
                cancel = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        // Explicit, like `restart-agent`: ending whichever agent holds focus
        // is not something to do by accident.
        guard let target else {
            return failure("handoff needs an explicit target: --pane <id> or --cwd <path>")
        }
        let request = ControlRequest.handoffAgent(target: target, to: to, asking: asking,
                                                  force: force, cancel: cancel)
        return asking ? expectText(request) : expectOK(request, success: cancel ? "cancelled" : "handing off")
    }

    private static func runEdit(_ arguments: [String]) -> Int32 {
        var target = PaneSelector.focused
        if !arguments.isEmpty {
            guard let explicit = parseRequiredTarget(arguments) else {
                return failure("usage: zetty edit [--pane <id> | --cwd <path>]")
            }
            target = explicit
        }
        return expectText(.openInEditor(target: target))
    }

    private static func runClose(_ arguments: [String]) -> Int32 {
        var target: PaneSelector?
        var wholeTab = false
        var force = false
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return failure("--pane needs a value") }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return failure("--cwd needs a value") }
                target = .cwd(arguments[index])
            case "--tab":
                wholeTab = true
            case "--force":
                force = true
            default:
                return failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        guard let target else {
            return failure("close needs an explicit target: --pane <id> or --cwd <path>")
        }
        return expectOK(.close(target: target, wholeTab: wholeTab, force: force), success: nil)
    }

    // MARK: - tiles

    /// What a `zetty tiles …` line asks for. Pure, so the grammar is testable
    /// without a running app.
    public enum TilesParse: Equatable {
        case request(ControlRequest)
        /// `tiles list` — answered from `status`, which already carries it.
        case list(json: Bool)
        case help
        case failure(String)
    }

    public static func parseTiles(_ arguments: [String]) -> TilesParse {
        guard let sub = arguments.first, !sub.hasPrefix("-") else {
            return parseTilesToggle(arguments)
        }
        let rest = Array(arguments.dropFirst())
        if rest.contains("--help") || rest.contains("-h") { return .help }
        switch sub {
        case "help":
            return .help
        case "list", "ls":
            for arg in rest where arg != "--json" {
                return .failure("unknown argument \"\(arg)\"")
            }
            return .list(json: rest.contains("--json"))
        case "open":
            guard !rest.isEmpty else { return .failure("tiles open needs a view name") }
            return .request(.tiles(on: true, profile: rest.joined(separator: " ")))
        case "new":
            return .request(.tileNew(name: rest.isEmpty ? nil : rest.joined(separator: " ")))
        case "delete", "rm":
            guard !rest.isEmpty else { return .failure("tiles delete needs a view name") }
            return .request(.tileDelete(name: rest.joined(separator: " ")))
        case "rename":
            switch splitPair(rest) {
            case .some((let name, .some(let newName))):
                return .request(.tileRename(name: name, newName: newName))
            default:
                return .failure("usage: zetty tiles rename <old> <new> | rename <old> --to <new>")
            }
        case "duplicate", "dup":
            guard let (name, newName) = splitPair(rest) else {
                return .failure("usage: zetty tiles duplicate <name> [<new>] | duplicate <name> --to <new>")
            }
            return .request(.tileDuplicate(name: name, newName: newName))
        case "attach", "detach", "split":
            return parseTileSlotVerb(sub, rest)
        default:
            return .failure("unknown tiles command \"\(sub)\"")
        }
    }

    /// The original form: `tiles [--on|--off] [--profile <name>]`.
    private static func parseTilesToggle(_ arguments: [String]) -> TilesParse {
        var on: Bool?
        var profile: String?
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--on": on = true
            case "--off": on = false
            case "--profile":
                index += 1
                guard index < arguments.count else { return .failure("--profile needs a value") }
                profile = arguments[index]
            case "--help", "-h":
                return .help
            default:
                return .failure("unknown argument \"\(arguments[index])\"")
            }
            index += 1
        }
        return .request(.tiles(on: on, profile: profile))
    }

    /// `<a> <b>`, `<a words…> --to <b words…>`, or a lone `<a>`. nil when the
    /// words cannot be split unambiguously — two multi-word names need `--to`.
    private static func splitPair(_ words: [String]) -> (String, String?)? {
        if let to = words.firstIndex(of: "--to") {
            let first = words[..<to].joined(separator: " ")
            let second = words[(to + 1)...].joined(separator: " ")
            guard !first.isEmpty, !second.isEmpty else { return nil }
            return (first, second)
        }
        switch words.count {
        case 1: return (words[0], nil)
        case 2: return (words[0], words[1])
        default: return nil
        }
    }

    private static func parseTileSlotVerb(_ verb: String, _ arguments: [String]) -> TilesParse {
        var target = PaneSelector.focused
        var slot: Int?
        var view: String?
        var collapse = false
        var vertical = true
        var index = 0
        while index < arguments.count {
            let arg = arguments[index]
            switch arg {
            case "--pane" where verb == "attach", "--cwd" where verb == "attach":
                index += 1
                guard index < arguments.count else { return .failure("\(arg) needs a value") }
                target = arg == "--pane" ? .pane(arguments[index]) : .cwd(arguments[index])
            case "--slot":
                index += 1
                guard index < arguments.count,
                      let value = Int(arguments[index]), value >= 1 else {
                    return .failure("--slot needs a slot number (1 or more)")
                }
                slot = value
            case "--view":
                index += 1
                guard index < arguments.count else { return .failure("--view needs a value") }
                view = arguments[index]
            case "--collapse" where verb == "detach":
                collapse = true
            case "--horizontal" where verb == "split":
                vertical = false
            default:
                return .failure("unknown argument \"\(arg)\"")
            }
            index += 1
        }
        switch verb {
        case "attach": return .request(.tileAttach(target: target, slot: slot, view: view))
        case "detach": return .request(.tileDetach(slot: slot, collapse: collapse, view: view))
        default: return .request(.tileSplit(slot: slot, vertical: vertical, view: view))
        }
    }

    private static func runTiles(_ arguments: [String]) -> Int32 {
        switch parseTiles(arguments) {
        case .help:
            printHelp(help(for: "tiles") ?? usage)
            return 0
        case .failure(let message):
            return failure(message)
        case .list(let json):
            switch roundTrip(.status) {
            case .status(let snapshot):
                guard let tiles = snapshot.tiles else {
                    return failure("the running zetty app is too old to report tile views")
                }
                if json {
                    let encoder = JSONEncoder()
                    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                    if let data = try? encoder.encode(tiles) {
                        print(String(data: data, encoding: .utf8) ?? "{}")
                    }
                } else {
                    for line in tileViewLines(tiles) { print(line) }
                }
                return 0
            case .error(let message): return failure(message)
            default: return failure("unexpected response")
            }
        case .request(let request):
            switch request {
            case .tiles: return expectOK(request, success: "ok")
            case .tileRename, .tileDelete, .tileDetach: return expectOK(request, success: nil)
            default: return expectText(request)
            }
        }
    }

    /// `tiles list`: one line per saved view.
    public static func tileViewLines(_ tiles: StatusSnapshot.Tiles) -> [String] {
        guard !tiles.views.isEmpty else { return ["no tile views — zetty tiles new"] }
        return tiles.views.map { view in
            var fields = ["\(view.isActive ? "●" : (view.isOpen ? "○" : " ")) \(view.name)",
                          "\(view.attached)/\(view.slots)"]
            if view.isActive { fields.append(tiles.active ? "(showing)" : "(active)") }
            else if view.isOpen { fields.append("(open)") }
            return fields.joined(separator: "  ")
        }
    }

    private static func parseRequiredTarget(_ arguments: [String]) -> PaneSelector? {
        var target: PaneSelector?
        var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--pane":
                index += 1
                guard index < arguments.count else { return nil }
                target = .pane(arguments[index])
            case "--cwd":
                index += 1
                guard index < arguments.count else { return nil }
                target = .cwd(arguments[index])
            default:
                return nil
            }
            index += 1
        }
        return target
    }

    // MARK: - Round-trip + output helpers

    private static func expectOK(_ request: ControlRequest, success: String?) -> Int32 {
        switch roundTrip(request) {
        case .ok:
            if let success { print(success) }
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func expectOKOrText(_ request: ControlRequest) -> Int32 {
        switch roundTrip(request) {
        case .ok: return 0
        case .text(let text):
            print(text)
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func expectText(_ request: ControlRequest) -> Int32 {
        switch roundTrip(request) {
        case .text(let text):
            print(text)
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func expectPane(_ request: ControlRequest) -> Int32 {
        switch roundTrip(request) {
        case .pane(let id):
            print(id)
            return 0
        case .error(let message): return failure(message)
        default: return failure("unexpected response")
        }
    }

    private static func failure(_ message: String) -> Int32 {
        FileHandle.standardError.write(Data("Zetty: \(message)\n".utf8))
        return 1
    }

    /// Write-only socket send: connect, write one line, close — never waits for
    /// a reply.
    ///
    /// `roundTrip` blocks for up to 30s, which is the right budget for a verb
    /// whose whole purpose is the answer but the wrong one here: `zetty run`
    /// must exec the agent immediately even when the app is wedged, and this
    /// report is advisory. A 250ms connect/send budget keeps a hung app from
    /// delaying a launch.
    private static func notify(_ request: ControlRequest) {
        if let transport { _ = transport.send(request); return }
        guard let out = try? ControlWire.encodeLine(request) else { return }
        let path = (NSHomeDirectory() as NSString).appendingPathComponent(".zetty/zetty.sock")
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return }
        defer { close(fd) }

        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        var timeout = timeval(tv_sec: 0, tv_usec: 250_000)
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))

        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = path.utf8CString
        guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return }
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            pathBytes.withUnsafeBytes { source in
                destination.copyMemory(from: UnsafeRawBufferPointer(
                    start: source.baseAddress, count: source.count))
            }
        }
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else { return }
        ControlSocketIO.writeAll(Array(out.utf8), to: fd, timeout: 0.25)
    }

    /// One request → one response over the app's Unix socket.
    ///
    /// The request is encoded BEFORE connecting so the line follows the
    /// connect at once: an app whose socket reads fail instead of blocking
    /// (see `ControlSocketIO`) answered "malformed request" to every client
    /// that spent those few ms in `JSONEncoder` after connecting.
    /// Internal, not private: the `zetty attach` relay asks the app to sign.
    static func roundTrip(_ request: ControlRequest) -> ControlResponse {
        if let transport { return transport.send(request) }
        return socketRoundTrip(request, timeout: 30)
    }

    /// `roundTrip` over the real socket, waiting up to `timeout` for each
    /// direction: 30 s locally, longer for `remote run`, whose answer crosses
    /// the network and may come from a slow verb on the other Mac.
    static func socketRoundTrip(_ request: ControlRequest, timeout: TimeInterval) -> ControlResponse {
        guard let out = try? ControlWire.encodeLine(request) else { return .error("cannot encode request") }
        let path = (NSHomeDirectory() as NSString).appendingPathComponent(".zetty/zetty.sock")
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return .error("cannot create socket") }
        defer { close(fd) }

        // Don't die by SIGPIPE if the app closes mid-exchange, and don't hang
        // a script forever if the app is wedged — fail with an error instead.
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        var socketTimeout = timeval(tv_sec: __darwin_time_t(timeout), tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &socketTimeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &socketTimeout, socklen_t(MemoryLayout<timeval>.size))

        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = path.utf8CString
        guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else {
            return .error("socket path too long")
        }
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            pathBytes.withUnsafeBytes { source in
                destination.copyMemory(from: UnsafeRawBufferPointer(start: source.baseAddress, count: source.count))
            }
        }
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else {
            return .error("cannot reach zetty at \(path) — is the app running?")
        }

        // Read even when the write failed: an app that answered early (with
        // an error) and closed still left that answer to explain why.
        let sent = ControlSocketIO.writeAll(Array(out.utf8), to: fd, timeout: timeout)
        // No size cap: a `capture` or `status --json` reply can be large.
        guard let line = ControlSocketIO.readLine(from: fd, timeout: timeout, limit: .max) else {
            return .error(sent ? noResponse : "cannot send request to zetty (timed out or connection closed)")
        }
        guard let response = try? ControlWire.decodeResponse(line) else {
            return .error("malformed response from app")
        }
        return response
    }

    private static func printStatus(_ snapshot: StatusSnapshot, json: Bool) {
        if json {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            if let data = try? encoder.encode(snapshot) {
                print(String(data: data, encoding: .utf8) ?? "{}")
            }
            return
        }
        for line in statusLines(snapshot) { print(line) }
    }

    /// The human-readable `status` tree, one entry per line. Pure so the markers
    /// that tell a caller *why* a pane is dormant are unit-testable.
    ///
    /// A hibernated project reads `☾ name (hibernated)` and each of its panes is
    /// marked `-` (no live terminal). The dot glyphs stay reserved for the
    /// active/inactive distinction, so dormancy can't be confused with focus.
    ///
    /// Projects arrive in sidebar order, so a Space's members are contiguous:
    /// walking the list and emitting `NAME  [space]` the first time each Space
    /// is entered yields exactly one header per Space, immediately above its
    /// first member. After the walk, every Space in `snapshot.spaces` that no
    /// project claimed gets a trailing `NAME  [space, empty]` line, so a Space
    /// just created by `new-space` is visible before anything is filed into it.
    public static func statusLines(_ snapshot: StatusSnapshot) -> [String] {
        var lines: [String] = []
        // Doubly-optional: the OUTER layer tracks "which Space are we in",
        // the inner one distinguishes "in no Space" from "in Space X". Seeded
        // as "in no Space" so a leading spaceless project emits no header.
        var currentSpace: String?? = .some(nil)
        for project in snapshot.projects {
            // Projects arrive in sidebar order, so a Space's members are
            // contiguous: emit one header the first time each Space is entered.
            if currentSpace != .some(project.space) {
                if let space = project.space {
                    lines.append("\(space)  [space]")
                }
                currentSpace = .some(project.space)
            }
            let glyph = project.hibernated ? "☾" : (project.isActive ? "●" : "○")
            let state = project.movedTo.map { "  (moved to \($0))" } ?? (project.hibernated ? "  (hibernated)" : "")
            lines.append("\(glyph) \(project.name)\(state)")
            for tab in project.tabs {
                lines.append("  \(tab.isActive ? "▸" : " ") \(tab.title)")
                for pane in tab.panes {
                    var fields = [pane.id]
                    if !pane.live { fields.append("-") }
                    if let tool = pane.tool { fields.append("[\(tool)]") }
                    if let status = pane.agentStatus { fields.append("(\(status))") }
                    // Only when it isn't the default login — the marker is for
                    // spotting the exception, not labelling every pane.
                    if let account = pane.account { fields.append("·\(account)·") }
                    if let handoff = pane.handoff { fields.append("‹handoff: \(handoff)›") }
                    // Only a pane still waiting to move onto the bundled zmx.
                    if let zmx = pane.zmx { fields.append("‹zmx \(zmx)›") }
                    if let title = pane.title, !title.isEmpty { fields.append(title) }
                    if let cwd = pane.cwd { fields.append("— \(cwd)") }
                    if pane.isFocused { fields.append("*") }
                    lines.append("      \(fields.joined(separator: "  "))")
                }
            }
        }
        // A Space with no members is still real — `new-space` must be visible
        // before anything is filed into it.
        let claimed = Set(snapshot.projects.compactMap(\.space))
        for space in snapshot.spaces where !claimed.contains(space.name) {
            lines.append("\(space.name)  [space, empty]")
        }
        // Only while the grid is up: it is what is on screen then, and the
        // tree above no longer is. `tiles list` covers the library.
        if let tiles = snapshot.tiles, tiles.active {
            lines.append("▦ tiles  [\(tiles.view ?? "no view open")]")
            for slot in tiles.slots {
                var fields = ["\(slot.slot)"]
                switch slot.state {
                case "pane":
                    if let pane = slot.pane { fields.append(pane) }
                    if let label = slot.label { fields.append(label) }
                case "missing":
                    fields.append("(missing)")
                    if let label = slot.label { fields.append(label) }
                default:
                    fields.append("(empty)")
                }
                if slot.isFocused { fields.append("*") }
                lines.append("  \(fields.joined(separator: "  "))")
            }
        }
        return lines
    }
}

/// Where the CLI's requests go instead of the app's socket (`ControlCLI.transport`).
/// A struct, not a bare function: binding a task-local of a function type
/// crashed every optimized build (Swift 6.3, SIGSEGV in
/// swift_task_localValuePushImpl), so `zetty remote run` died in the release
/// app (2026-12-21; `noTaskLocalHoldsAFunctionType`).
public struct ControlTransport: Sendable {
    public let send: @Sendable (ControlRequest) -> ControlResponse
    public init(_ send: @escaping @Sendable (ControlRequest) -> ControlResponse) { self.send = send }
}

/// Where help text goes instead of stdout (`ControlCLI.helpOutput`); a struct
/// for the same reason as `ControlTransport`.
public struct HelpSink: Sendable {
    public let write: @Sendable (String) -> Void
    public init(_ write: @escaping @Sendable (String) -> Void) { self.write = write }
}
