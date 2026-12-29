# Zetty

A native macOS terminal for developers who keep many projects — and the AI
coding agents working in them — open at once.

Zetty puts every project in one window: a sidebar of projects, each with its
own tabs and split panes, terminals that survive quitting the app, and a live
view of which agents are working, waiting on you, or failed. It is built on
[libghostty](https://github.com/ghostty-org/ghostty), so every pane is a full
Ghostty terminal, with a Swift AppKit app around it.

- **Projects, tabs and splits** — reorder, group into Spaces, hibernate
  the ones you're not using, or fork one into a disposable copy-on-write clone.
- **Agent-aware** — status dots for Claude Code, Codex, Hermes and more; launch
  an agent when you open a pane; run several Claude or Codex logins side by
  side; restart an agent without losing its conversation.
- **Tile mode** — a grid of live terminals from any project, so you can answer
  three agents without switching tabs.
- **tmux-style keys** — a `Ctrl+B` prefix layer, vi copy mode, zoom and
  broadcast input, alongside native ⌘ shortcuts.
- **Sessions that survive** — with `preserve-sessions`, panes keep running
  across quits and come back with their scrollback, even after a restart or
  a power cut.
- **Other Macs** — over Tailscale, built in, see the projects and agents on
  your other Macs in the same sidebar, type in their panes, and open, split
  and close their tabs and panes from this window.
- **Move work between Macs** — `zetty move api --to mini` hands a whole
  project, its files and its agents' work, to another Mac, and back later.
- **Scriptable** — a `zetty` CLI to inspect, drive and reshape the workspace,
  usable by the agents running inside it.

**Platforms:** macOS 14+ (Apple Silicon & Intel). Linux later.

## Install

1. Download the latest `Zetty-<version>.dmg` from
   [Releases](https://github.com/webteractive/zetty/releases).
2. Open it and drag **Zetty** into **Applications**.
3. Launch Zetty.

**Install the `zetty` CLI:** **Settings (⌘,) → Command Line → Install** links
`zetty` into `~/.local/bin` — make sure that's on your `PATH`.

**Folder-access prompts.** macOS asks the first time a program running in a
pane touches Desktop, Documents, Downloads, iCloud Drive or an external volume —
every terminal does this. To stop the prompts for good, add
`/Applications/zetty.app` under **System Settings → Privacy & Security → Full
Disk Access**, then relaunch Zetty. A program in a pane that wants the
microphone, the camera, Contacts, Calendars, Location, Photos or to script
another app (`osascript`) gets the same one-time prompt, naming Zetty.

To build from source, see [`DEVELOPMENT.md`](DEVELOPMENT.md).

## Getting started

1. Click **+** in the sidebar (or `⌘O`) to add a project — pick an existing
   folder, or **New Folder** to create one (optionally `git init`).
2. Open tabs with `⌘T` and split with `⌘D` / `⇧⌘D`. A split opens in the
   folder its pane is in now. The focused pane is the one with the accent dot.
3. Press `⌘K` for the command palette — every action is in it.

Your layout, tab titles, each pane's folder and the sidebar persist across
relaunches. **Home** — the
row at the top of the sidebar — is a permanent terminal at your home folder
(or `zetty-home-path`); `⌃⌘N` opens a throwaway **scratch terminal**.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `⌘T` | New tab |
| `⌘D` / `⇧⌘D` | Split vertically / horizontally |
| `⌥⌘T` | Break focused pane into its own tab |
| `⌥⌘←` `⌥⌘→` `⌥⌘↑` `⌥⌘↓` | Resize the focused pane |
| `⌘W` / `⇧⌘W` | Close pane (its tab, if it is the only pane) / close tab |
| `⌘}` / `⌘{` | Next / previous tab (tile view, while the grid is up) |
| `⌘1`–`⌘9` | Jump to tab (tile view, while the grid is up) |
| `⌘J` | Toggle Sessions (docked drawer, or its own window) |
| `⇧⌘G` | Toggle tile mode |
| `⇧⌘J` | Toggle the tile manager (saved tile views) |
| `⌘K` | Command palette |
| `⌘B` | Toggle sidebar — pinned → hidden → drawer |
| `⇧⌘F` | Toggle the focused pane's file tree |
| `⌘↓` | Scroll the focused pane back to the live tail |
| `⌘O` (or `⇧⌘N`) | Add project |
| `⌃⌘N` | New scratch terminal |
| `⌘H` | Close Zetty to the menu bar |
| `⌘,` / `⌥⌘,` | Settings / Project Settings |
| `⇧⌘,` | Reload configuration |
| `⇧⌘T` / `⇧⌘A` | Cycle color scheme / appearance |
| `⇧⌘B` | Cycle broadcast scope (Off → Tab → Project → Agents → Workspace) |
| `⌘C` / `⌘V` | Copy / paste |

Closing the window keeps Zetty and its terminals running from the menu-bar icon,
which lists your projects and their agents' status.

### Prefix keys

Press `Ctrl+B`, then:

| Key | Action |
|---|---|
| `%` / `"` | Split vertically / horizontally |
| `h` `j` `k` `l` / arrows | Focus pane in that direction |
| `o` | Cycle pane focus |
| `x` | Close pane (its tab, if it is the only pane) |
| `z` | Zoom / unzoom pane |
| `!` | Break pane into a new tab |
| `e` | Toggle the pane's file tree |
| `g` | Toggle tile mode |
| `c` | New tab |
| `n` / `p` | Next / previous tab |
| `1`–`9` | Jump to tab |
| `,` | Rename tab |
| `[` / `]` | Copy mode / paste |
| `Ctrl+B` | Send a literal `Ctrl+B` |
| `Esc` | Cancel |

**Copy mode** is vi-keyed: `h/j/k/l` `w/b/e` `0/$` `g/G` to move,
`Ctrl+U/D/F/B` to page, `v`/`V` to select, `y` or `Enter` to yank, `q`/`Esc` to
exit. The status bar shows `PREFIX`, `COPY`, `ZOOM` and `BROADCAST` while each is
active.

**Running tmux or screen in a pane?** While it's the pane's foreground program,
`Ctrl+B` goes to it (so `Ctrl+B d` detaches) and ⌘ shortcuts keep working. This
needs `preserve-sessions`; turn it off with `zetty-tmux-passthrough = false`.
Over `ssh`, press `Ctrl+B` twice.

Remap anything in the config file:

```
prefix = ctrl+b
bind = s split-vertical
bind = ctrl+a broadcast-cycle
copy-bind = n copy-cursor-down
```

## Using Zetty

### Projects

- **Active** — the first section of the sidebar lists every agent that is working
  (green) or needs you (yellow), on this Mac and your other Macs, needs-you
  first. Click a row to jump to its pane. A row leaves as soon as its agent
  stops. Click the **Active** or **Projects** header to fold that section.
- **Organize** — drag project rows to reorder them. Right-click → **Move to
  Space ▸** files a project into a named, colored, collapsible sidebar section
  (**New Space…** makes one).
- **Customize** — right-click → **Project Settings…** for a name, color, icon
  (SF Symbol or emoji), theme, environment variables, and per-project overrides
  for session preservation and notifications. With `zetty-server` on,
  **Server Panes** starts the project's new panes on Zetty's own server
  (preview); panes it already has keep running where they are. **Server
  Project** hands the whole project to the server (preview): its layout is
  kept there too, its panes move to the server as they next start or wake,
  and unticking it hands the project back with every pane still running.
  `zetty migrate` does all of that at once: it turns the server on, switches
  every project but scratch ones (Home too) and moves each idle pane there
  in place, agents resumed on their conversations. With the server on, a new
  scratch terminal runs on the server as well and ends when Zetty quits.
- **Hibernate** — right-click → **Hibernate Project**, or the moon in the
  gutter of any of its panes, frees a project's processes and keeps its
  layout; it leaves the sidebar until you wake it (⌘K → **Wake Project**, or
  `zetty wake`). To list hibernated projects in a **Hibernating** section,
  turn on **Settings → Sessions → Show Hibernating in the sidebar**, or ⌘K →
  **Show Hibernating in Sidebar**. `hibernate-after = 60m` does this automatically for idle
  projects (never Home), measured from when a project was last on screen,
  typed into, or written to by one of its agents. An agent sitting idle at an
  empty prompt no longer keeps its project awake; a working agent, a command
  or subagent an agent left running, a draft in the prompt box or a running
  command still does, and so does a project you woke yourself until you type
  into it. With preserved sessions, each Claude or Codex pane
  hands off first, in its own chat where you can watch it: a turn in
  progress is stopped, Zetty types `/compact` (for Claude, with handoff
  instructions) and the agent compacts its conversation, and only then is the
  project put away. A Claude sitting idle is not counted as busy: hibernating
  asks first (and the CLI wants `--force`) only for other running work. Until then it stays awake, the sidebar row and a strip
  above its panes read "Writing handoffs…", and typing in it, **Cancel** on
  the strip, or waking it calls the hibernation off (a chat that has already
  compacted stays compacted). A hibernated project's screen lists its
  handoffs, one per agent pane, in the same list the new-tab chooser uses,
  and you pick what to start with: a **Resume: …** row resumes that handoff
  (the pane shows "Resuming handoff…" until the agent is up, then the agent
  says where things stand; if the harness no longer has that conversation,
  a new one starts instead), an agent's row starts a new
  conversation, and **Standard session** opens a plain shell.
  The project comes back as a single pane. The handoffs you didn't pick
  wait: adding a tab or a split offers them, ahead of the agents, in the
  same chooser. The bin at the end of a handoff, on that screen or in the
  chooser, deletes it; the conversation itself stays in the agent's own
  history. Waking from the sidebar or the palette opens that screen
  first. `zetty wake`, and a CLI verb that wakes a project to drive one of
  its panes, put the whole layout back instead, each agent resuming its own
  handoff. If a pane cannot hand off, most often
  because its prompt box holds a draft or a question, nothing is typed over
  it: the project is left awake and says "Handoff failed" and why, with
  **Hibernate Anyway** to put it away without one. A cleared or brand-new
  chat has nothing to hand off and does not hold the hibernate up.
  Hibernating or closing a Codex pane, or quitting with its sessions, also
  tells it to stop any command it still has running, which would otherwise
  outlive it.
- **Layout templates** — save a project's tabs and splits (each pane's folder
  and an optional startup command) to a committable `.zetty/project.json`; it is
  applied when the project is added, or from Project Settings. The first time a
  repo's file would run startup commands, Zetty shows them and asks (**Run
  Commands** or **Open Without Running**), and asks again whenever they change;
  your own global template never asks.

### Panes

Each pane has a thin top strip with its focus dot and buttons to **open its
folder** in an editor or Finder, **split**, **break into a tab** and **close**;
right-click the strip for the same actions plus **Scroll to Bottom**.

- **File tree** — `⇧⌘F`, `Ctrl+B e` or the strip's button. Follows the pane's
  folder, filters fuzzily, peeks a file on click and opens it in your editor on
  double-click. Read-only.
- **Peek a file** — ⌘-click a path in any pane's output (a compiler error, a
  `grep` hit) to open it read-only, highlighted and scrolled to the line; **Open
  in ▾** hands it to your editor at that line. Non-text files open in their
  default app. Needs `preserve-sessions`; `zetty view <path>` works regardless.
  Highlighting uses [`bat`](https://github.com/sharkdp/bat) when installed.
- **Drop a file** — drag a file from Finder onto a pane to paste its path;
  dropped text or a link pastes as text.
- **Broadcast** — `⇧⌘B` sends your typing to every pane in the tab, the
  project, the workspace, or only panes running an AI agent. Off by default, set
  per project.

### Tile mode

`⇧⌘G` (or `Ctrl+B g`, or `zetty tiles`) shows a grid of **live terminals** from
any awake project — type into the focused tile and it reaches that shell.

- **Fill it** — click an empty slot's **+ Attach** to pick any pane, drag a tab
  from the sidebar onto it, or start a **New session** there.
- **Shape it** — split a slot (`Ctrl+B %` / `"`, or its header button), drag the
  boundaries, drag a tile's header onto another to swap them.
- **Keep it** — each view is a tab in the tab bar and saves itself as a profile;
  reopen, rename or delete views from the tile manager (`⇧⌘J`).
- A tile's `×` only detaches the pane; its stop button ends the session.
  Double-click a header to leave the grid for that pane.

### Sessions

`⌘J` lists every session Zetty runs, grouped by project, with live CPU and
memory. From there: **Reveal Pane**, **Interrupt** (Ctrl-C), **Kill Session…**,
or hibernate a whole project with its moon button.

### Session persistence

Session persistence is on by default (**Settings (⌘,) → Sessions → Preserve
sessions**, or `preserve-sessions`). Every pane runs in its own session of
[zmx](https://github.com/neurosnap/zmx), which ships inside Zetty, so there is
nothing to install. An older config that says `preserve-sessions = false`
keeps it off until you turn it on:

- **Quitting keeps them running** — relaunching reattaches every pane with its
  programs and full scrollback intact.
- **Closing a pane ends its session.**
- **Restarts and power cuts are recovered** — on a macOS restart or shutdown
  Zetty snapshots each pane's screen and, on relaunch, replays it and resumes
  the Claude Code or Codex conversation it was running
  (`zetty-restart-recovery`). For a power cut, a crash of the Mac or anything
  else that ends every session without asking, Zetty keeps a checkpoint while it
  runs: agents are at most a minute out of date, screens about five minutes
  (screens from the first minute after launch on).
  Turn on **Launch at login** in the same settings so Zetty comes back by
  itself; after a recovery Zetty offers to turn it on if it is off.

### AI agents

**Status dots.** Turn on the harnesses you use under **Settings → Agent Status
Hooks** (Claude Code, Codex, Hermes). Tabs, projects and tiles then show:
green — working · yellow — needs you · red — Claude's last turn failed ·
dim — idle.

**Needs you.** Yellow means the agent is waiting on a decision: a permission or
a question. You get the optional sound, a Dock badge and the bell, again for
every new request. A finished turn isn't "needs you": the dot goes dim and a
banner is posted, with no badge. Banners appear whenever you can't see the pane
(another project, tab or window), Zetty in front included. After a relaunch,
only panes still waiting stay yellow, and only the ones you hadn't seen
badge. Agents without hooks get this from the terminal too: Codex's "Approval
requested" notice turns its pane yellow and its turn-end notice dims it with a
banner, and a pane's dot clears as soon as its agent exits to the shell.

**Launch agents.** Enable agents under **Project Settings → Agents** (Claude
Code, Codex, Hermes, Gemini, opencode, Pi, Cursor). A new tab or split then asks
which to start — arrow keys or `1`–`9`, `⏎` to launch, **Standard session** for
a plain shell.

**Restart an agent, keeping its conversation.** A pane running Claude or Codex
has a `⟳` button: Zetty quits the agent and resumes the same conversation in
place, scrollback kept. It works mid-turn too, and asks first if the agent's
box holds unsent text or a question, which a restart discards. Needs
`preserve-sessions`. From inside Claude, `/z-reload` does the same.

**Hand the work to a fresh session.** The pane's hand-off button (beside `⟳`)
asks the Claude or Codex in it to write a brief, then quits it and starts a new
session in the same pane, on the same login or one you pick from its menu
(another account, or the other harness). The new session reads the brief and
carries on; the brief is deleted once its first turn ends. A draft in the
prompt box is never typed over. Needs `preserve-sessions`. From inside Claude,
`/z-handoff [account]` does the same: an account by its handle, such as
`claude-devops` (its hint lists yours), or `claude` / `codex` for that
harness's default login.

**Multiple accounts.** Run a work login in one tab and a personal one in the
next (Claude Code and Codex). **Settings → Accounts → Add Account…** creates
one, optionally sharing your skills, commands and `CLAUDE.md`. Choose an account
per project (Project Settings → Account), per pane (the agent chooser lists each
agent once per account), or from anywhere with `zetty run <account>` or the
generated `claude-<account>` command. A status-bar chip and colored dots show
which account a pane is on, and warn when one nears a rate limit.

**Claude Code integration.** Zetty loads a small Claude Code mod into every
Claude pane. It adds:

- `/zetty panes`, `/zetty fleet`, `/zetty peek <path>[:line]` and
  `/zetty split [command…]` commands;
- `/z-reload` (restart this Claude on the same conversation),
  `/z-handoff [account]` (a fresh session in this pane, on this login or that
  account, picks the work up from a brief this Claude writes),
  `/z-hibernate [project]` (this project by default; its agents hand off
  first, this Claude included, which compacts its own conversation; `--force` /
  `--no-handoff` work as on the CLI) and `/z-open`
  (this project in your `editor`, or Finder);
- tools Claude can call to show you a file, list this project's panes, and open
  and read a pane of its own (`zetty-claude-tools = false` turns those off);
- per-account rate limits on the account chip, a red dot when a turn fails, and
  notifications that say what Claude is asking for.

Turn the mod off with **Settings → Agents → Load Zetty's mod** or
`zetty-claude-mod = false`.

**What Zetty changes in your agent setup.** The Claude mod is on by default;
status hooks and accounts change nothing until you set them up. Turning hooks
or the mod off removes what they added:

- **Status hooks** add entries to `~/.claude/settings.json`, the `notify` line
  of `~/.codex/config.toml` (your original `notify` is backed up and restored)
  and `~/.hermes/config.yaml`, each calling `~/.zetty/hooks/zetty-hook.py`. Agent
  accounts get the same entries in their own config folders. Events are logged
  to `~/.zetty/agent-events.jsonl`, trimmed at launch.
- **The Claude Code mod** is copied to `~/.zetty/mods/zetty-bridge` and reaches
  Claude through `CLAUDE_CODE_PLUGIN_DIRS`, alongside any folders you set there.
  If a `settings.json` sets that variable itself, Zetty adds its folder to the
  list there too.
- **Accounts** live in `~/.zetty/accounts/<name>`, and their `claude-<name>` /
  `codex-<name>` shortcuts in `~/.local/bin` — a file of your own at that name is
  never overwritten. Removing an account leaves its folder and login on disk.
- **Every pane** gets `ZETTY=1` and `ZETTY_SURFACE` in its environment, which is
  how hooks and the CLI know which pane they are in.

### Project clones

Right-click a project → **Clone Project…** (or `zetty clone`) for an instant
copy-on-write copy on its own git branch — untracked files, `.env` and
`node_modules` included — nested under its source in the sidebar. Clones are
disposable: when you're done, right-click → **Merge to Source…** to merge the
work into the source locally or push the branch for a pull request, then
**Remove Clone…**. (A source that isn't a git repo gets a per-file diff to copy
changes back instead.)

### Other Macs

Run Zetty on more than one Mac and each can show the others in its sidebar,
under **This Mac**: every project with its agent dots (hibernated ones
dimmed), and a header like
`Mac mini · 2 · 1 needs you` (`· via relay` when Tailscale can only reach it
through a relay, which is slow for moves). A Mac that is off or away stays listed, dimmed,
with its last known projects. Turn on **Let other Macs connect** on the Mac to
watch and **Show other Macs in the sidebar** on the one you sit at, in Settings
→ Remote (`zetty-serve`, `zetty-remote-machines`). Then click
**Sign In…** there and sign in to Tailscale in the browser, with the same
account on each Mac. Each Mac joins your tailnet as one Zetty device, named
`zetty-` and this Mac's name (edit it beside **Sign In…**), held by Zetty's
server, so you don't need the Tailscale app. That one sign-in serves Other
Macs and the server alike, and the Mac stays on your tailnet with Zetty
closed: the others then say Zetty isn't open there. A sign-in from before
moves to the server by itself. Only Zetty devices on your own account can connect, never
your Macs' own Tailscale devices or anyone else's. So your Tailscale account
is what guards your panes: protect it with two-factor sign-in at your identity
provider. To sign in a Mac you reach over screen sharing, click **Show QR
Code…** beside **Sign In…** and approve it on your phone; over SSH,
`zetty remote sign-in` prints the page and its QR code. Zetty tells you when
Tailscale needs you to sign in again, and which account a sign-in used. If Other
Macs stops because Zetty can't read its saved sign-in, unlock or allow the
Keychain and click **Try Again**, or **Sign Out** to start over with a fresh one;
**Try Again** also restarts Other Macs when Tailscale reports an error. A Mac set up from another with Migration Assistant signs in
as its own device.

With `zetty-server` on as well, a machine whose Zetty app isn't open (a
Linux box, or a Mac with Zetty closed) still shows, once, through its
server: its projects show and its panes open in the window, reached
through this Mac's server on the same device. With only `zetty-server` on,
sign the Mac in the same way, under Settings → Remote. You see and type into their panes; editing their layout from
the window comes later. Servers you reach over SSH show there too: name
them under Settings → Sessions → **SSH servers** (`web1, me@box`, from your
ssh config). Each must log in without a prompt (a key in ssh-agent) and
have the server installed with `install.sh`; Other Macs need not be on.

Click one of another Mac's projects to open it in this window: its tabs and
splits take the place of yours, and you type in its panes as if you sat at
that Mac. The tab and pane you pick are yours alone, so that Mac's own screen
doesn't move. That Mac needs **Preserve sessions** on (`preserve-sessions`).
New tab, close, split and break (⌘T, ⌘W, ⇧⌘W, ⌘D, ⇧⌘D, ⌥⌘T and the pane
buttons) work on that Mac, as does an agent pane's ⟳; the window
changes once that Mac shows the result, and a busy pane asks first, as here.
New tabs and splits there open a plain shell. Zoom, scroll to bottom and Tab
broadcast act on this window only. That Mac's hibernated projects are listed
dimmed: right-click a row to hibernate or wake it, or click one and press
**Wake**. Renaming, reordering and resizing aren't there yet, and a Mac on
an older Zetty keeps these off until it updates. From the command line,
`zetty remote run mini <command>` runs any `zetty` command on that Mac, as if
typed there. A project you leave stays connected for 30 minutes, so coming back
shows it at once, as it is now. A pane fits whichever Mac you're using: opening it here gives it
this window's size, and moving the pointer over it, clicking into it or typing
on the other Mac takes the size back there. Each time, the pane redraws cleanly, so it never shows text
drawn for the other screen. A pane on Zetty's own server, shown on both Macs at once, takes the smaller
of the two sizes instead; a pane in a background tab, or in a window that is minimized, covered or on
another Space, doesn't count, so the other Mac gets its own size back.

### Moving a project to another Mac

Closing the laptop? Right-click a project and choose **Move to ▸ mini**, or
run `zetty move api --to mini`. Each agent writes a handoff brief and quits,
the project's files go to the same place under your home folder on that Mac,
and it opens there with the same tabs and splits, each agent starting fresh
on its brief. Here the project is hibernated and marked **Moved to mini**.
Move it back the same way from the other Mac.

- Both Macs need **Let other Macs connect** and **Zetty's server** on
  (`zetty-serve`, `zetty-server`). `--dry-run` says what would move and why
  not, changing nothing.
- A git project's first move copies every file; later ones send its commits
  and uncommitted work. If that Mac's copy has changes of its own they are
  committed on their branch or stashed, never thrown away (the answer says
  which), and a branch with commits this Mac lacks is refused up front. Ignored files there (`.env`,
  dependencies) are left as they are. A project without git is copied, and
  is refused if that Mac's copy changed since it was last moved away.
- The answer says how long the copy took and how fast it went. When the
  Macs can't reach each other directly (a router that keeps its devices
  apart is common), Tailscale relays the traffic and copies are slow: the
  plan and answer say so (`link: through Tailscale's relay in …`), the copy
  goes compressed, and letting the two Macs see each other on the network
  makes it fast.
- An agent busy on a turn is refused unless you pass `--force` (the menu asks).
  An agent moving its own project writes its brief first and passes
  `--brief <file>`; the refusal says exactly how.
- If the move fails after the briefs, the agents restart here from them. If
  the link drops and it may have moved, the project is parked here: check the
  other Mac, then `zetty move --resume api` (or **Resume Here**) if it
  didn't arrive. The same holds if Zetty quits mid-move: a move whose files
  were still on their way is given up, and nothing lands there.
- `--json` answers one object (`outcome`, `path`, per-pane results, what
  didn't move, `next`); exit 0 moved, 1 refused or failed, 3 uncertain.
  Running programs (a dev server) don't move: their panes open as shells.

### Updates and links

Zetty checks GitHub for new releases; click the **↑ Update** pill to download,
verify and install one in place (`check-updates = false` to opt out). It also
handles `ssh://` links, opening each in a new Home tab.

`ssh` from a pane works on hosts that don't know Zetty's terminal: the first
connection installs its `xterm-ghostty` terminfo there, and falls back to
`xterm-256color` when it can't. Zetty also puts an `ssh` stand-in in
`~/.local/bin` (a file of your own there is left alone), so ssh run any other
way from a pane — a bash or fish shell, an agent, a script — sends
`xterm-256color` too. `shell-integration-features = no-ssh-env,no-ssh-terminfo`
turns both off and removes the stand-in.

## Troubleshooting

- **Zetty won't launch, with a "Library not loaded" error naming
  `ZettyGhostty.framework`** — the app bundle is incomplete. Reinstall from the
  [latest DMG](https://github.com/webteractive/zetty/releases); your workspace and
  settings are kept.
- **Reporting a bug** — include your macOS and Zetty versions (About Zetty). A
  blank or wrong file peek has a **Copy diagnostics** button in its footer, and
  everything else is in the system log:
  `/usr/bin/log show --last 15m --predicate 'subsystem == "co.webteractive.zetty"' --style compact`.
  `zetty status --json` helps with CLI and session issues.

## Configuration

Zetty reads `~/.config/zetty/config` (or `$XDG_CONFIG_HOME/zetty/config`), seeded
with a documented starter file on first launch. Lines are `key = value`;
comments are full-line `#`. Reload with **⇧⌘,**. Each pane gets the file's
path as `ZETTY_CONFIG_FILE`, which Zetty's server and `zetty-rs` read too.

Every key below can also be set from **Settings (⌘,)**, whose pages are listed
down its left side: General (Home directory, update checks), Appearance,
Sessions, **Files** (file tree and viewer), **Keys** (prefix key, tmux
passthrough, `bind`/`copy-bind` lines), **Terminal** (pasted ghostty lines),
Agents, Accounts and **Remote** (Other Macs). Settings stays in front of
Zetty's windows while Zetty is the active app, without blocking the panes. The
Keys and Terminal editors apply with their **Apply** button and name any line
they couldn't use; Terminal lines Ghostty itself rejects are not saved.

| Key | Default | Meaning |
|---|---|---|
| `appearance` | `system` | `system` follows macOS; `dark`/`light` pin one |
| `theme-dark` / `theme-light` | `Twilight` / `Daylight` | Scheme per appearance |
| `sidebar-position` | `left` | Side of the window for the sidebar |
| `preserve-sessions` | `true` | Keep panes alive across quit/relaunch (zmx ships inside Zetty) |
| `restore-scrollback` | `true` | Replay preserved panes' scrollback on relaunch |
| `zetty-restart-recovery` | `true` | Recover panes and agent conversations after a macOS restart or a power cut |
| `zetty-zmx-auto-migrate` | `true` | After an update, move idle panes still on an older zmx onto the bundled one |
| `zetty-server-ssh-hosts` | *(none)* | Zetty servers to list in the sidebar over SSH while `zetty-server` is on, comma-separated: names or `user@host` from your ssh config, each logging in without a prompt |
| `zetty-server` | `false` | Preview: run Zetty's own session server in the background; a project opted in under Project Settings → Server Panes starts its new panes on it (other panes still use zmx), and Server Project hands it the whole project. The server's own command, `zetty-rs`, then runs its window verbs (`view`, `focus`, `tiles`, `quit`, …) in this app, and the installed `zetty` command becomes `zetty-rs`: every verb works as before (`handoff`, `restart-agent`, `hibernate`, `wake` and, with the app closed, `scratch` run on the server for its own panes, app or no app), and it adds the server's own (`session`, `servers`, `permissions`, listed at the end of `zetty --help`) and `--server <machine>`. While it is on, Zetty installs the server's agent hooks (Claude Code hooks, Codex's `notify`) so the agents in panes the server starts itself report their status, and those panes get the project's Environment settings too. Settings then lists the macOS grants those panes' programs get (Full Disk Access, Accessibility, Screen Recording, given to `zetty-holder`), each with its status and a button that asks for it, and this Mac's Zetty device on Tailscale (the one Other Macs signs in; the server shares it). An app update restarts the server on the new build; panes keep running |
| `hibernate-after` | `off` | Hibernate a project after it has been idle this long (e.g. `60m`, `2h`) |
| `zetty-hibernate-handoffs` | `true` | Hibernating has each Claude or Codex pane leave a handoff, and waking starts a fresh agent from it (needs `preserve-sessions`) |
| `check-updates` | `true` | Notify when a newer release is available |
| `zetty-serve` | `false` | Let your other Macs on Tailscale see this Mac's projects |
| `zetty-remote-machines` | `false` | Show your other Macs' projects in the sidebar |
| `zetty-sidebar-hibernating` | `false` | Show the Hibernating section in the sidebar (also ⌘K → Show/Hide Hibernating in Sidebar) |
| `notify-sound` / `notify-badge` / `notify-system` | `true` | Agent needs-attention alerts |
| `zetty-claude-mod` | `true` | Load Zetty's Claude Code mod into new Claude panes |
| `zetty-claude-tools` | `true` | Let that mod give Claude its pane and file tools |
| `editor` | — | App for "Open in Editor" |
| `viewer-highlight-command` | `bat --style=plain --color=always --paging=never` | Highlighter for the file viewer; `off` disables it |
| `viewer-max-bytes` | `2097152` | Largest file the viewer renders |
| `zetty-home-path` | — | Folder the **Home** project opens in (`~` allowed) |
| `zetty-sessions-view` | `drawer` | Show Sessions docked (`drawer`) or as a `window` |
| `zetty-tile-manager-view` | `drawer` | Show the tile manager docked (`drawer`) or as a `window` |
| `zetty-file-tree-show-hidden` | `true` | Show dotfiles in the file tree |
| `zetty-file-tree-respect-gitignore` | `false` | Hide what `.gitignore` excludes |
| `zetty-file-tree-ignore` | — | Extra names to hide, comma-separated (e.g. `node_modules, vendor`) |
| `zetty-file-tree-width` | `220` | Width a file tree opens at |
| `prefix` / `bind` / `copy-bind` | tmux defaults | Prefix-layer remapping |
| `zetty-tmux-passthrough` | `true` | Hand `Ctrl+B` to tmux/screen running in the focused pane |

**Any other line is a Ghostty directive**, passed straight to libghostty — paste
your existing Ghostty config in (Zetty doesn't read Ghostty's own file).
`font-family` and `font-size` set the terminal and status-bar font; the rest of
the interface keeps the system font. If Ghostty rejects a directive, Zetty
alerts you once and keeps its own settings working.

**Color schemes** — dark: Midnight, Nocturne, Frost, Twilight, Ember, Velvet,
Eclipse, Rosewood, Neon, Ukiyo · light: Daylight, Paper, Glacier, Dawn, Latte,
Porcelain, Harvest, Citrus, Daybreak, Sakura.

## Control CLI

`zetty` drives the running app over a local socket. Pane targets are a unique
prefix of the pane id, a unique `--cwd`, or the focused pane.

```sh
zetty status --json                      # projects → tabs → panes, agent status
zetty send --cwd ~/work/api 'ls' --enter # type into a pane
zetty send --key C-c                     # send a control key
zetty capture --lines 100                # recent output of a pane
zetty view README.md:20                  # peek a file at line 20
zetty new-tab --project api              # open a tab; prints the new pane id
zetty split --pane 1a2b3c4d --horizontal # split a pane; prints the new pane id
zetty break --pane 1a2b3c4d              # move a pane into its own tab
zetty focus --cwd ~/work/api             # switch to a pane
zetty close --pane 1a2b3c4d --tab        # close a pane, or its whole tab
zetty restart-agent --pane 1a2b3c4d      # the pane's ⟳: restart its Claude/Codex (server panes need no app)
zetty handoff --pane 1a2b3c4d --to work  # a fresh session on "work" takes over from a brief (server panes need no app)
zetty edit --pane 1a2b3c4d               # open the pane's project in your editor
zetty add-project ~/work/api             # add a folder as a project
zetty new-project ~/work/new --git       # create a folder and add it
zetty remove-project api                 # remove a project
zetty hibernate api                      # put a project away (keeps its layout)
zetty hibernate api --no-handoff         # same, without writing handoffs
zetty wake api                           # bring it back; agents resume their handoffs
zetty wake api --fresh                   # ...with new conversations (or --shell: no agents)
zetty wake api --pane 1a2b3c4d --handoff 5e6f7a8b  # wake as one pane, from one waiting handoff
zetty clone --project api --name fork-1  # copy-on-write clone on its own branch
zetty merge-clone api/fork-1             # land a clone's work in its source
zetty push-clone api/fork-1              # or push its branch for a pull request
zetty new-space "Client Acme" --color sky
zetty move-to-space api "Client Acme"
zetty scratch                            # throwaway terminal; prints its pane id
zetty tiles                              # toggle the tile grid
zetty tiles --profile morning            # open a saved tile view
zetty accounts                           # list agent accounts
zetty run personal                       # run that account's agent here
zetty zmx list                           # Zetty's own zmx: list its sessions
zetty zmx migrate --all                  # move panes still on an older zmx now (--force: busy ones too)
zetty migrate --dry-run                  # move this Mac's zmx panes onto Zetty's server (--project, a pane, --force)
zetty move api --to mini                 # hand a project to another Mac (--dry-run, --force, --brief FILE, --json)
zetty move --resume api                  # a failed or uncertain move: restart its agents here
zetty attach mini:1a2b3c4d               # another Mac's pane in this terminal
zetty remote list                        # your other Macs, their state and projects (and why, if Tailscale is down)
zetty remote open mini api               # show another Mac's project here (remote close: back)
zetty remote sign-in                     # sign this Mac in to Tailscale from a phone (QR code)
zetty remote run mini new-tab --project api   # any zetty command, on another Mac
zetty reload                             # same as ⇧⌘,
zetty config set zetty-server true       # change a setting (list, get, unset; --json for scripts)
zetty config set --project api color sky   # a project's setting; follow clears an override
zetty-rs config set hibernate-after 2h     # no app running: edits ~/.config/zetty/config itself (--project too); keys only the app can check are refused
zetty-rs handoff --pane 1a2b3c4d           # a server pane's agent hands its work to a fresh session, app or no app
zetty-rs scratch                           # a scratch terminal on the server, no app needed; ends at scratch-clear or after 30 min idle and unattached
zetty quit --kill-sessions               # quit and end preserved sessions
zetty quit --simulate-power-loss         # testing aid: end every session as a power cut would
```

- **Background by default.** `new-tab`, `split`, `break` and `scratch` don't move
  your focus; add `--focus` to switch to the result. New panes start right away,
  so their ids can be used with `send` and `capture` immediately.
- **Hibernated or not-yet-viewed panes still work** — `send` and `focus` wake
  them on demand. `hibernate` returns at once: `status` marks a pane
  `‹handoff: writing›` while its project waits to be put away,
  `‹handoff: ready›` once it is hibernated and waking will resume it, and
  `‹handoff: failed›` on the pane that left its project awake.
  `wake` on a project still writing its handoffs cancels the hibernation.
  A pane still on an older zmx shows `‹zmx 0.6.0›` until it moves.
- **Destructive commands never wait on a dialog.** `close`, `remove-project`,
  `hibernate`, `scratch-clear` and `quit --kill-sessions` refuse busy panes with an error naming them; pass
  `--force` to go ahead. For `hibernate`, an idle Claude that will hand off is not busy.
- **On another Mac** (`zetty remote run <machine> …`), paths are that Mac's
  (absolute or `~/…`), panes are named by their full id or `--cwd`,
  `new-tab` and `clone` need `--project`, and `tiles attach|detach|split`
  need `--view` (`detach` and `split` also `--slot`), since nothing here
  knows what is focused there. That Mac needs **Let other Macs connect** on.
- **`zetty <command> --help`** shows usage and does nothing else. Run
  `zetty --help` for every command.

## Contributing

Zetty is pre-release (`0.1.x`): interfaces and config keys may still change.
Contributions are welcome — see [`CONTRIBUTING.md`](CONTRIBUTING.md), and
[`DEVELOPMENT.md`](DEVELOPMENT.md) for building, testing and releasing.

## License

Zetty is released under the [MIT License](LICENSE). It includes third-party
software under its own licenses — Ghostty and libghostty-spm (MIT), FreeType,
Oniguruma, libpng, zlib and others, plus Ghostty's bash and zsh
shell-integration scripts (GPLv3). See
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) for the full list; the notices
and license texts also ship inside the app.

## Acknowledgments

- [Ghostty](https://ghostty.org) and [libghostty-spm](https://github.com/Lakr233/libghostty-spm) — the terminal core
- [zmx](https://github.com/neurosnap/zmx) — session persistence, bundled
- [JetBrains Mono](https://www.jetbrains.com/lp/mono/) — the bundled font
- [simple-icons](https://simpleicons.org) and [lobe-icons](https://github.com/lobehub/lobe-icons) — tool logos
