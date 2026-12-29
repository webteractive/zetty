---
paths:
    - "Sources/ZettyCore/Remote/**"
    - "App/Sources/App/Remote/**"
triggers:
    - "changing remote machines, serving or the Tailscale check"
---

# Remote machines (other Macs over Tailscale)

> This file is authoritative: edit it here, then run `hydra sync`. The design
> (all phases) is `docs/superpowers/specs/2026-11-01-remote-machines-design.md`,
> the built-in Tailscale node was
> `docs/superpowers/specs/2026-11-10-built-in-tailscale-design.md`, and one
> device per machine held by zettyd is
> `docs/superpowers/specs/2026-12-26-one-tailnet-identity-design.md`; all are
> gitignored, so they exist only on Glen's machine.

Phase 1 ("See"): a Mac with `zetty-serve` publishes its workspace
to the user's other Macs, and a Mac with `zetty-remote-machines` lists them in
the sidebar under **This Mac**. Remote rows can't be dragged, dropped on or
pinned.

Phase 2 ("Type"): clicking a remote project opens it in the window.
`RemoteProjectController` draws its tabs and splits, and each pane runs a
`zetty attach <address>:<pane>` relay to that Mac. The viewer's tab and pane
are its own, kept in memory per `machineStableID/projectID`, and nothing on
the serving Mac moves. Editing the workspace from here came in phase 4
("Editing from the window", below); renaming, reordering and resizing are
still not there.

## Anti-goals: break one and the feature is wrong even if it "works"

- **Never block main on the network or the node.** Every request to zettyd
  about the device (status, rename, sign-in, dial, a caller taken) runs on
  `Tailnet`'s queues, the app link's calls and callers queues, or the control socket's
  remote queue. Sockets live on `co.webteractive.zetty.remote-server`
  / `.remote-client`. Main only ever receives `async` hops. No `main.sync`,
  anywhere: the control socket reads the client through a `LockedBox`.
- **Never listen outside Tailscale.** zettyd's device listens on 47391
  (Other Macs) and 47392 (the server protocol) on its tailnet address only,
  and the app listens on nothing. Nothing binds this Mac's interfaces:
  `lsof -nP -iTCP:47391 -sTCP:LISTEN` shows nothing at all.
- **Never a modal.** Every failure has a place to show: a machine header
  ("offline · seen 2h ago", "needs update", a refusal reason), the status
  line in Settings → Remote, a remote pane's own `[…]` line, or
  the remote view's placeholder.
- **Remote surfaces never enter `WorkspaceModel`.** They live in
  `RemoteProjectController`'s own `SurfaceRegistry`, with fresh UUIDs from
  `RemoteSurfaceIDs`, so no local save, prune, reap, hibernate or zmx call
  can ever see one. The local project stays selected underneath.
- **Nothing aimed at this Mac's project acts while a remote one shows.** The
  menu items in `unavailableWhileRemote` validate to disabled, and
  `KeyInterceptor` beeps their chords itself, because a disabled key
  equivalent falls through to the remote terminal as a keystroke. The prefix
  keys go through `RemoteModeBindings`. Actions the palette reaches directly
  (`closeTab`, `removeProject`, the splits, break pane, `closePane`, `newTab`)
  guard themselves, and the palette builds a remote list
  (`RemoteModeBindings.paletteEntries`). Since phase 4, the edits that reach
  that Mac route to `performRemoteEdit` at that same guard instead of
  beeping, and `isUnavailableWhileRemote` decides their menu items and
  chords per Mac. They still never fall through to the local actions. A palette that still listed this
  Mac's tabs let ⌘K → Go to Tab, then ⌘W, close a hidden local tab in the
  isolated test app (2026-11-04).
- **A remote pane never runs anything but its relay.** A surface with no
  command gets ghostty's default, this Mac's own login shell, so
  `RemoteAttachTarget.paneCommand` answers `/usr/bin/false` for a target it
  refuses, and the controller never returns nil. The command runs through
  login and `bash -c`, and its pane id and address come from the peer, so
  `relayCommand` accepts only a hex pane id, a numeric tailnet IPv4 and a
  space-free executable. Remote surfaces start in `/`; the peer's directory
  is only a label.

## One Zetty device per machine (zettyd's)

**Since 2026-12-26 each machine joins the tailnet as ONE Zetty device, held
by Zetty's server (zettyd), and the app runs no Tailscale node of its own**
(Glen: "Tailscale app is not to be touched -- not part of zetty. App and
server should share the same identity"). It replaced 0.1.62's app node
plus the server's own `zetty-<machine>-server` device, which made two
sign-ins and two rows per Mac. The Tailscale app is never touched or needed.

- **zettyd runs whenever any of `zetty-server`, `zetty-serve` or
  `zetty-remote-machines` is on** (`applyServerService`), as the LaunchAgent
  `zetty-server.md` describes; running zettyd does not mean the server is on.
  Quitting the app leaves the device on the tailnet: callers then hear
  "Zetty isn't open on <device>".
- **What it serves is the Mac's choice, never a default it picked**:
  `SetServing {server, app}` (the server protocol only with `zetty-server`,
  Other Macs callers only with `zetty-serve`), kept in its state as
  `serving.json`. The app writes it with `zettyd serving --server on|off --app
  on|off` before it installs, restarts or keeps up the service, and both off
  before it removes it (security review, 2026-12-26: a fresh zettyd served
  both until the app's first message). `zettyd serving` also tells a zettyd
  running now, and `service uninstall` fails while zettyd still runs after a
  refused stop, so a removal that didn't take never leaves it serving what
  was turned off with Settings saying Off (push review, 2026-12-27:
  `the_serving_command_tells_a_running_server`,
  `a_server_that_does_not_stop_fails_its_removal`). Turning the server off
  ends the peers' connections. A headless server with no file serves both; a file that
  exists but can't be read is read from its `.bak`, and with none that reads
  nothing is served (security review, 2026-12-27: it used to widen to both).
- **Other Macs callers on 47391** are admitted by zettyd (whois before a byte
  is read, the same `peers::admit` rules) and handed to the app over the app
  link (`AppIncoming`; the app takes the fd with `ServerRawStream.takeIncoming`
  and runs `RemoteServer.accept`). With no app attached, or sharing off, zettyd
  answers the refusal itself in Other Macs' framing. The app **dials** other
  Macs through zettyd (`zc_dial_app` → `Dial{app:true}`), so connections still
  cross as file descriptors and the relay and client keep their fd code.
- **The app's view of the device** is `Tailnet` polling zettyd
  (`GetTailnet` + `GetTailnetStatus`, `ServerTailnetState.from`, every 10 s
  while running, 2 s otherwise: `TailnetPoll`). Sign In…, Sign Out and the
  rename go to zettyd too. Settings has one sign-in, under Other Macs; the
  server's section shows the same device read only (`ServerTailnetLine`).
  The device is wanted (zettyd running, `Tailnet` polling, Sign In… offered)
  while any of `zetty-server`, `zetty-serve`, `zetty-remote-machines` is on
  (`RemoteServing.deviceWanted`), so a server-only Mac signs in there too.
  zettyd starts no node until a Mac has a sign-in, so its "Off" (no error)
  reads as `needsLogin(nil)`: Sign In… (`TailnetLogin`) starts it. Before,
  a new Mac read as off and could not sign in from the app at all. The name
  is sent each poll until zettyd has taken it (`TailnetPoll.nameToSend`).
  `zetty remote list` prints why the device is down first (`Tailscale: …`,
  `RemoteServing.problem`, the report's `problem`). Peer's last sightings
  come from Tailscale's `LastSeen` (zetty-model `Node.last_seen`).
- **Callers are taken on their own queue** (`ServerAppLinkRunner.callers`),
  never behind app verbs that may run 55 s, and zettyd frees a caller's peer
  slot as soon as it is taken (`Callers::park` hands back a oneshot). One
  handed over before this Mac's server is up, with sharing on, hears
  "Zetty on <Mac> is still starting" (`RemoteServing.callerRefusal`), not
  "isn't sharing".
- **The old sign-in moves once** (`TailnetAdoptionRunner`, after zettyd has
  answered `SetServing`): the app reads its old Keychain item
  (`TailnetStateStore`: service `co.webteractive.zetty.tailscale-state`,
  account `<home> @ <hardware UUID>`), sends it with `AdoptTailnet` under the
  device name, and zettyd saves it, signs the device it had out, answers
  `Adopted {restarting: true}` and exits for launchd to restart it. The app
  waits on that same connection for the old zettyd to go, then for the new
  one to answer (Running, NeedsLogin or NeedsMachineAuth, 30 s), and only
  then deletes the item (`TailnetAdoption.run`). Anything less keeps it for
  the next launch and Settings says why. zettyd keeps a fingerprint
  (`tailnet-adopted`), so the same sign-in again answers `restarting: false`
  and never signs out the device it now is. An unreadable item is never sent.
  Nothing writes the item any more. zettyd refuses the move while its own
  device is still starting (a Keychain prompt), so the item stays for the
  next launch; and when the old device can't be signed out (offline), the
  reply's `old_device_left` makes Settings say to remove it in Tailscale's
  admin console (`TailnetAdoption.oldDeviceNote`; plugin security review,
  2026-12-27).
- **State lives where zettyd keeps it**: the login Keychain on macOS
  (`node_state`, never a file: Lima and Colima mount the home folder into VMs,
  and whoever holds the node key *is* this Mac's Zetty), a 0600 file on Linux.
- **One row per machine** (`MachineListing.oneRowPerMachine`): an app row
  and a server row of the same device (`RemoteMachine.node`) are one machine;
  an online app row wins, else an online server row (its projects over 47392
  through this Mac's server, as `server:<name>` rows), else the app row.
- **The bridge** (`Bridge/tailnet`, our Go module over `tailscale.com/tsnet`,
  a C archive from `scripts/build-tailnet-bridge.sh`) is linked into zettyd
  only (`--features zettyd/tailnet`). It is built with
  `ts_omit_peerapiserver`: on macOS, tsnet's peer API otherwise opens a TCP
  listener on **every interface** (`*:<port>`, found 2026-11-10), and Zetty
  needs none of it. Its WireGuard UDP socket is the only other socket. It is
  also built with `ts_omit_logtail` (the uploader's buffer file held the
  sign-in link while signed out, 2026-11-10) and sets `TS_NO_LOGS_NO_SUPPORT`
  and netstack keepalive 10s/3s (a vanished viewer is dropped in under a
  minute). Links in Tailscale's log lines are blanked before zettyd's log
  (`transport::tailscale_log_line`), and only an https page on
  `tailscale.com` is ever opened (`TailnetState.loginURL`).

- **Sign-in** is Settings → Remote → **Sign In…**: Tailscale's
  login page in the browser. Every click asks zettyd (`TailnetLogin`) and
  opens the page Tailscale sends back, never a URL cached earlier: it expires
  after 7 days, and Tailscale itself decides whether the old one is still
  good. Only an https page on `tailscale.com` is ever opened
  (`TailnetState.loginURL`). Links never reach a log, since "Copy
  diagnostics" carries it and a sign-in link would enroll this Mac's Zetty
  in whoever opens it. **Sign Out** logs a running
  device out and then sets its `zetty-` name again (`signOut` in
  `Bridge/tailnet/node.go`): Tailscale's Logout deletes the signed-in
  profile, and the fresh one has no hostname, so the next sign-in used to
  join under the Mac's own name (`hadefication-mini`), which every other
  Zetty refuses ("isn't a Zetty"). The bridge keeps the latest name (start,
  then each rename) for this. Every node start sets the name too, so a Mac
  already in that state is fixed by restarting zettyd. On a node that couldn't start (an unreadable item, a corrupt
  state) it deletes the saved sign-in and starts over as a new device that
  needs a sign-in, which is the reset from Settings. Notifications
  (`TailnetNotifier`) fire on entering needs-sign-in (once Tailscale has a
  page; clicking does what Sign In… does, and the notification never carries
  the link), needs-approval and failed, never repeated while the state holds,
  plus "Signed in to Tailscale" naming the account and device once a sign-in
  finishes (`TailnetSignInWatch`: running after needs-sign-in, a connecting
  step between allowed; a normal start isn't one). It is how a sign-in
  approved on a phone that picked the wrong account gets noticed.
- **Signing in a Mac you aren't at** (the reason both exist: clicking
  through a browser sign-in over a laggy screen share was painful).
  Settings' **Show QR Code…** asks Tailscale for a page the same way Sign
  In… does and shows it as a QR code in an `NSAlert` sheet
  (`TailnetSignInSheet`, `QRCode`) for a phone to scan; the sheet closes
  itself when the state leaves needs-sign-in. It's behind a click, never
  shown by itself: whoever scans it first can sign this Zetty in to their
  own account. The code is drawn dark on light in the scheme's own tokens
  (`bg1` on `fg` in a dark scheme, `fg` on `bg1` in a light one; a
  light-on-dark code scans badly) with the four-module border, whole
  points per module. `zetty remote sign-in [--json]` is the same over SSH:
  answered on the socket's `remoteQueue` (`signInResponder`), since it
  waits up to 10 s for Tailscale's page and the accept queue is serial. The
  app makes the code (`RemoteSignInReport.qr`, rows of "1"/"0"; ZettyCore
  has no QR encoder) and the CLI draws it with half blocks in explicit
  black on bright white (`QRText`), only when stdout is a terminal;
  `--json` drops it. Off, connecting and failed answer an error; signed in
  and waiting for approval say so. Checked 2026-11-11 by decoding with
  Vision: the code over the wire, the code rebuilt from a test pane's
  screen, and the Settings image in a dark and a light scheme all decoded
  to the page Tailscale sent.
- **Bridge errors are per call**: every C call that can fail takes a
  `char **err` and hands back its own error text, so a dial failing on one
  thread never logs another call's error.
- **The device name** is always `zetty-…` (`ZettyDeviceName`): default from
  this Mac's name, edited after the prefix in Settings, kept per Mac in user
  defaults (`ZettyTailnetDeviceName`), never the synced config, and sent to
  zettyd (`RenameTailnet`), which keeps it as `tailnet-name` and names the
  device with it from its next start on. With no name from the app it is
  `zetty-<host name>`, never the old `-server` suffix. A reinstalled
  Mac whose old device still exists gets a suffix in its MagicDNS name
  (`zetty-mac-mini-1.<tailnet>.ts.net`) until the old one expires or is
  removed; the host name Zetty reads stays the one it asked for.
- **The machine ID** (`RemoteMachineID`, `~/.zetty/machine-id`) is in every
  hello. The sidebar keys Macs by it, so signing in again (a new node) stays
  one Mac. The file's second line is the hardware UUID (`MacHardware.uuid`)
  of the Mac it was made on: Migration Assistant or a restore onto another
  Mac makes a new ID there (and the Keychain account differs too), so two
  Macs never share one identity. A clean reinstall or restore on the same
  Mac keeps both. A file without the second line is kept and bound.
- **Test hook:** `ZETTY_TAILSCALE_AUTH_KEY_FILE` (env, trusted) in the app's
  environment is pinned into its zettyd's LaunchAgent, and zettyd enrolls with
  that auth key as an **ephemeral node with an in-memory store** (no Keychain,
  no file), which leaves the tailnet once that zettyd stops. The file must be a regular
  file owned by the user with no group or other bits, not a symlink.
- The pairing key (0.1.60–0.1.61) is gone; its Keychain item
  `co.webteractive.zetty.remote-key` is deleted at launch without a prompt
  (`LAContext.interactionNotAllowed`); one another build made just stays.

## Who may connect

`PeerAdmission.decide` checks in this order: no node from whois (unknown),
**this node itself**, **tagged**, **another user**, **not a Zetty** (its
Tailscale host name doesn't start with `zetty-`), then **not macOS**. zettyd
asks the node's whois for every connection *before reading anything*
(`peers::admit`, the same rules) and answers a refusal with a `refused` frame
and a close; the app decides again on the peer zettyd hands it. The client dials
only candidates from the node's own status, and WireGuard binds the dialled
address to that node, so it doesn't whois again.

**The name rule is what keeps a Mac's own Tailscale device out.** Tailscale's
tunnel on macOS is machine-wide: another macOS account, a daemon, a Docker
container or a NAT'd VM on the laptop all reach the tailnet *as the laptop's
Tailscale device*, owned by Glen. Before the pairing key any of them could
attach to a pane and type as Glen (security review, 2026-11-05). Peers can't
see which app made a device (`tailscale whois --json` of the laptop shows only
`Hostname`, `OS` and `Services`; `Hostinfo.App`/`Package` are stripped,
checked 2026-11-10), so the name is the marker. It is the host name a device
reports for itself (`Hostinfo.Hostname`), not its admin-console name. **Known
gap, accepted by Glen:** a process that can set one of his devices' host name
to `zetty-…` (`tailscale set --hostname` through that Mac's Tailscale) gets in.
Otherwise spoofing a Zetty needs enrolling a device with Glen's Tailscale login.

Another Zetty on the same Mac (the isolated test app, a second test copy) has
its own zettyd under a label of its own, so its own device with its own
sign-in, and is admitted like any other. Tagged
Zettys are listed with their refusal; other people's Macs are only counted, in
the Settings status line.

## Wire and limits

- Port **47391** (`RemoteProtocol.port`) on each machine's Zetty device,
  handed by zettyd to the app. A frame is
  a 4-byte big-endian length, then JSON (`RemoteMessage`: `hello`,
  `snapshot`, `refused`, `attached`). Protocol **5**: the hello carries
  `machineID`; there is no challenge or proof.
- **`ZETTY_REMOTE_PORT` moves the port** (1024–65535, anything else is
  ignored), read once at launch, for serving, dialling and relays alike. Each
  copy has its own zettyd and device, so it is rarely needed; it is not a config key on
  purpose: a real pair on different ports would never find each other.
- A frame over **8 MiB** closes the connection before its body is read.
- The server sends `hello` first and waits 5s for the client's, then closes.
  The client answers only after the server's hello. Another `protocolVersion`
  keeps the connection open with no snapshots, and the client shows "needs
  update". Bump `RemoteProtocol.version` only for an incompatible message
  change.
- The server drops a feed peer with more than 8 frames queued (a slow or
  dead reader), and zettyd accepts at most 64 connections across both
  ports, since each one costs a whois and every open remote pane is its own
  connection.
- Snapshots are `StatusSnapshot` (the `zetty status` model), offered from
  the end of `refreshSidebar()` and paced by `SnapshotThrottle` to **one a
  second**, the last one always delivered. The coalesced chrome refresh alone
  is not enough: a running agent retitles its pane ~10 times a second, and
  each snapshot reads a file per pane on main. A snapshot is built only when
  one is sent, and only if it differs from the last.
- The client dials a peer node's first IPv4 through the node with a 3s
  timeout. It retries a drop after 5, 10, 30, then 60s, and the backoff
  resets on the next snapshot. Links are socketpair ends, so
  `RemoteProtocol.configureLink` only sets `SO_NOSIGPIPE`; keepalive is the
  bridge's (above).
- **Feed heartbeat** (`FeedLiveness`, hello feature `feed-heartbeat`, no
  protocol bump). The server re-sends its latest snapshot to a feed that has
  had nothing for 15s (checked every 5s), so an idle Mac's frames arrive every
  15–20s. A viewer whose server offered the feature drops a link silent for
  45s and dials again (log: `client: <Mac> sent nothing for 45s`). Before
  this, a link that outlived its serving Mac (a quit and relaunch, a sleep,
  anything the peer's Tailscale status never showed as offline) got no error,
  only silence. The laptop kept the mini "online" with a snapshot two days
  old, missing the projects added since (2026-11-24). An older server, without the
  feature, is never dropped for silence: it sends nothing while unchanged.
- **Pane heartbeat** (`RemoteFeature.paneHeartbeat`, `pane-heartbeat`; no
  protocol bump). The same timer writes `TerminalFrame.heartbeat` (an empty
  data frame, which every relay already ignores) to a served pane quiet for
  15s, and a relay whose server offered it drops a link silent for 45s
  (`FeedLiveness(paneServer:)`) and dials again in-process ("disconnected …,
  reconnecting…"). Since one zettyd holds the device, a zettyd restart (an
  update, the sign-in move, a crash) ends every Other Macs link with no word
  to the peer; before this, a shown pane sat on the dead link until someone
  typed (whole-branch review, 2026-12-26). Kept-out-of-view panes are freed
  with any outage instead (`RemotePaneRetention`: the Mac isn't online).
  Older viewers just take the resends as snapshots. A resend also fills a
  dead reader's outbox, so the server drops it by the 8-frame limit.
- `Tailnet` refreshes the node's status every 10s and on every state event,
  only while one of the two keys is on.

## Terminal connections (phase 2)

- **The relay can't reach the node** (a separate process), so it asks this
  Mac's app over the control socket: `remote-connect <ip>`. The app dials
  only an **online** Mac's current address, through the node, and hands the
  connected descriptor back with the reply (`FDPassing`, `SCM_RIGHTS`), off
  the serial accept queue. **The app keeps its copy open until the relay
  closes the request socket** (`FDPassing.handOver`, up to 10s): closing it
  right after `sendmsg` ended the connection while the descriptor was in
  flight, so a relay whose process was still starting got a dead socket on
  every first attempt over a relayed link ("can't reach", then fine on the
  retry; found 2026-11-10 with the laptop away from home). A reply starting `couldn't reach ` is retried like
  a drop; any other is a refusal, shown and not retried. With no app the
  relay says "Zetty isn't running on this Mac". Anything that reaches the
  control socket can already `zetty send` into panes, so this widens nothing.
- **Handshake.** The relay sends a `hello` carrying `attach`
  (`RemoteAttachRequest`: pane, rows, cols, scrollback). The server runs whois
  and admission first, as for a feed. Then it checks the pane
  id (1 to 8 lowercase hex) and asks `RemoteTerminalHost` for a plan. The
  plan is a pty running `zmx attach` on the pane's existing session, after
  `zmx history --vt` when scrollback was asked for. It answers `attached`,
  and from then on the connection carries only `TerminalFrame`s. The relay
  waits up to 10s (`RemoteProtocol.attachTimeout`) for that answer.
- **It never creates a session.** A preserved pane that isn't running yet
  (a background tab never shown) is started offscreen on the serving Mac,
  and the host waits up to 3s for its session. The serving Mac's view
  doesn't change. `zmx attach` creates a missing session, so the pty runs
  `RemoteServedAttach`, which checks the session again right before the
  attach and just ends if it is gone: a pane closed or hibernated here
  while a long replay drains would otherwise come back as a bare shell
  (`servedAttachNeverCreatesAMissingSession`). The check is a `zmx history`
  that works (zmx exits 1 for a session that has gone and never creates
  one); only a failure asks `zmx list`, which takes a second per session of
  another zmx version, 4s on the mini (`SessionPersistence.fetchReplay`).
- **Frames.** One kind byte (0 data, 1 resize as two big-endian `UInt16`
  rows then cols, 2 ended with a plain-words reason), a 4-byte big-endian
  length, then the payload. A frame over **1 MiB**
  (`RemoteProtocol.maxTerminalChunk`) closes the connection.
- **Backpressure, not dropping.** Above **512 KiB** queued for the relay,
  the server stops reading that pane's pty, and it resumes below
  **128 KiB**. Terminal connections are exempt from the feed's 8-frame drop,
  so a `cat` of a huge file arrives whole and slowly.
- **Refusals**, each shown in the pane as `[…]` and not retried: not a pane
  id; the Mac isn't set up to open panes; that pane is gone; the project is
  hibernated; its project doesn't keep sessions; Zetty's zmx, or for a
  server pane its zetty-rs, is missing (a damaged bundle); the session runs
  a zmx that is gone; the session didn't start (a server pane's too, within
  3s); the Mac is shutting down; couldn't start the pane.
  Another protocol version says to update both Macs.
- **Reconnects.** A failed connect or a drop retries after 1, 2, 5, then
  10s, and says so once in the pane. No hello asks for scrollback: the first
  attach's takeover repaint replays it, and a reconnect never duplicates it.
- **Server panes** (Zetty's own server, `zetty-server.md`; 2026-12-25,
  when sipra moved there and the laptop could no longer open it). The plan
  (`RemoteTerminalHost.serverPlan`) runs `RemoteServedAttach.serverArguments`:
  the attach marker, then `exec <app>/Contents/Helpers/zetty-rs session
  attach p-<12 hex>` with the app's `ZETTY_SERVER_DIR`. The server's attach
  sends the screen and scrollback itself and never creates a session, so
  there is no replay or check of its own; a repaint clears first, as its
  snapshot does not. **Sizes there are the smallest view shown**
  (zetty-server.md, "A session takes the smallest size"), so there is no
  take-over: every view on screen, on either Mac, fits, and a view off
  screen stops counting. `TerminalViewController.updatePaneVisibility`
  decides "on screen" (in a window that is visible, not minimized, and
  whose occlusion says at least partly seen; a background tab's pane is out
  of the window) after each rebuild, on the window's occlusion change and
  on the 3 s poll, and tells server panes (`ServerPaneHost.setShown`) and
  remote panes (`RemoteProjectController.updateVisibility`, typing
  `RemoteSizeHandoff.hiddenMarker`/`shownMarker` into the relay, only on a
  change and not in a relay's first 2 s). The relay strips them and sends
  `TerminalFrame.visibility` (kind 5) only to a serving Mac whose hello
  offers `view-visibility` (an older one drops the connection on an
  unknown kind), and again after a reconnect while hidden. The serving Mac
  writes the marker into the server pane's `zetty-rs` attach, never into a
  zmx one, which would hand it to the program. The plan sets
  `ZETTY_MARK_SHARED`, and an attach whose holder shares prints
  `sharedMarker`, which `ServedViewSizing` strips and then drops that
  connection's claim keys (an older relay still sends them, and they would
  type a space and Backspace into the program), its repaints and its size
  take-overs; `RemoteSizeHandoffController` ignores a session whose own
  pane's link `sharesSize`. **An older holder** keeps the old way until its
  session restarts: the plan says `sizeByResize`, the attach takes the size
  at once (`tookSize` when it starts), a relay taking it over later sends
  SIGWINCH to its attach, and the serving Mac takes it back by reattaching
  its own pane (`ServerPaneLink.reclaim`, at its size, onto a clean
  screen) on the user coming to the pane or the driving relay letting go
  (`detached` sends no SIGWINCH to zmx clients for a `p-` session).
  `scripts/remote-e2e.sh` checks it ("a pane on Zetty's own server") with
  the peer's views only (a smaller one, one that goes off screen, one that
  leaves): the test copy's own pane is in a project its window may not
  show, so whether it counts is not certain.
- **Sizes.** zmx gives the session to whichever client typed last (below);
  a server pane takes the smallest view shown instead (Server panes, above).
  The screen in use takes it and is repainted (Taking the size back, below).
  When a relay detaches, `RemoteTerminalHost.detached` sends SIGWINCH to
  that session's own `zmx attach` clients, which puts the local size back.
- **The viewer's tree is bounded.** `PaneLayout.surfaceTree` drops
  malformed and repeated pane ids, shows at most `maxRemotePanes` (16) per
  tab, clamps ratios to 0.05–0.95 (0.5 when not finite), and lays out a tab
  without a usable layout as a row, built without recursion. A 5,000-pane
  tab crashed the test run before that.
- **Relays only while the feed is online.** `markDisconnected` forgets the
  address, and the controller shows "<Mac> is offline" instead of dialling
  a cached one. The app dials a relay only to the address an admitted, online
  feed is connected to.
- **A project left behind stays connected for 30 minutes**
  (`RemotePaneRetention`, `RemoteProjectController.keepShown`). Its surfaces
  stay in the controller's registry, out of view, so coming back re-parents
  them: no new relay, no scrollback replay (the replay frame is what showed
  Home broken until a key, 2026-11-09). Back in view, the focus marker
  claims the size if the other Mac took it meanwhile (the server's
  `sizeMoved` cleared `drives`). A kept project is freed whole when its Mac
  is not online at the address its relays dialled, the project is closed,
  hibernated or empty there, or it was left 30 minutes ago (a 60s timer
  checks); a pane closed there goes on its own. Past 32 kept surfaces
  (~37 MB each) the projects left longest ago go first, whole, and a
  smaller older one never slips in past a bigger newer one. Tabs never
  opened stay unconnected. `setRemoteMachines` feeds the controller every
  machine list (`noteMachines`) after leaving a vanished Mac's view, and
  `showRemoteProject` seeds it before `show`, since a prune against an
  empty list frees everything.
- **Teardown order.** Closing a remote pane, freeing a kept project or the
  Mac going away first kills that pane's relay (`RelayProcesses` finds it
  among this app's descendants by exact argv), then drains the mailbox,
  then prunes. That is the order in `surfaces-and-memory.md`. The argv to
  look for comes from `RelayTargets`, recorded when the surface's command
  was built, never from the machine's current address: going offline
  clears that address first, and rebuilding the argv from it once left
  every relay running after the Mac went away.
- **Project ids survive a relaunch.** A remote view finds its project by
  `StatusSnapshot.Project.id`, so `SessionSnapshot` saves and restores
  each project's id. They used to be regenerated at launch, and every
  viewer showed "<project> isn't open on <Mac> any more" after the
  serving Mac restarted (`projectIDsSurviveARelaunch`).
- **Not yet for remote panes:** copy mode, needs-attention alerts and
  broadcast. While a remote project shows, the palette offers only its
  navigation, and divider drags stay in this view (`onRatioChange` isn't
  wired).

## Commands from another Mac (phase 3)

`zetty remote run <machine> <verb> [args…]` runs any `zetty` verb on another
Mac's Zetty (spec: `docs/superpowers/specs/2026-11-27-remote-run-design.md`).

- **`zetty move` rides this channel** for its `move-in` (the other Mac's app
  opening what landed; its files go zettyd to zettyd). It needs the outcome,
  not the CLI's words: `remoteCommandOutcome` tells "may have run"
  (uncertain) from "certainly not run", and a hello offering `project-move`
  (`RemoteMachine.takesMoves`) is what the sidebar's "Move to ▸" checks. See
  `project-move.md`.

- **Which Mac** (`RemoteRunPolicy.target`): its stable id, else its name
  ignoring case, and only while online. A name more than one Mac carries is
  refused with their ids: two of one person's MacBook Pros share the default
  name, and the first match came from dictionary order, so a `quit` or
  `close --force` could land on either (pre-release sweep of
  v0.1.64..58a3a58). Window edits pass the id and never hit this. A protocol
  mismatch names the Mac on the older protocol as the one to update.
- **Wake in the background** (`wake --background`, window edits) rebuilds the
  serving Mac's panes only when the woken project is on screen (the grid, or
  the active project): a rebuild drops copy mode and the path hover, which a
  wake from another Mac must not do to the person at that Mac.

- **A third connection kind.** The asking app dials the Mac's current
  address through its node (`runRemoteCommand`, on the control socket's
  `remoteQueue`), reads the server's hello, and sends nothing unless it
  offers `remote-control` (`RemoteFeature.remoteControl`; no protocol bump).
  Then its own hello with `command: true`, then one `RemoteMessage.command`
  frame holding the request's JSON, and it waits for `controlResult`. The
  request is NOT in the hello: an unknown verb would make the whole hello
  undecodable, and the server closes on that without answering.
  `RemoteCommandExchange` (ZettyCore) is this side, and its outcomes keep
  "did not run" (`notRun`) apart from "may still have run" (`mayHaveRun`:
  sent, then the link dropped, or no answer in 110 s; the two are worded
  apart). The CLI waits 130 s, longer than this side's worst case (dial 3 s,
  hello 5 s, send 5 s, answer 110 s), so this side's wording always reaches
  it. **The server sends `refused` after a command only when it ran
  nothing** (it couldn't read it, the policy refused it, or it takes no
  commands), and `controlResult` for anything it ran: that is what lets the
  asker say "did not run". `RemoteCommandOutcome.response` names the Mac on
  a handler's error only; refusals and transport errors already name it.
- **Strict decode on the serving Mac** (`RemoteCommandDecoding`). The Macs
  update separately, and `ControlRequest` decoding is lenient (unknown keys
  ignored, an unknown `wake` word read as the default), so an older Mac would
  run a different command, silently. The request is decoded, encoded again,
  and every key the sender sent must come back with the same value, nested
  objects included; otherwise it answers "doesn't understand `<key>`; update
  it" and runs nothing. It names the flag a person typed
  (`RemoteCommandDecoding.flag(forKey:)`: `wholeTab` is `--tab`, a new key
  `dryRun` reads `--dry-run`), and tells the asking Mac to update itself
  when its Zetty (from its hello) is the older one. Keys only in the re-encoding are defaults an older
  sender left out, and a key the server doesn't know is let through while
  it is unset (false, null, empty; not 0), so a new field must default to
  one of those (`control-cli.md`). `ControlRequestSamples` (tests) holds one
  of every case with every field set, and every one must pass.
- **A `quit` sent to another Mac** is answered like any command: the
  handler answers before the app terminates, and that answer reaches the
  server's queue before `RemoteServer.stop` closes the connections. A link
  that drops after a sent `quit` is "may have run", never success: it can be
  Serve switched off before the quit ran. (Until 2026-11-29 a close was read
  as success; the e2e now checks the peer is told its quit worked.)
- **The policy** (`RemoteRunPolicy`, checked in the CLI and again on the
  serving Mac, two `switch`es with no `default`): everything runs behind
  `zetty-serve`, `quit` and `--force` included (Glen, 2026-11-27), with the
  busy gate read fresh there. Refused: hops and internal requests
  (`remote-*`, `account-running`) and `--self` (`asker`/`asking`). Remotely a
  pane verb needs `--pane` with the full 8-hex id or a `--cwd` path, and
  `new-tab`/`clone` need `--project`, and `tiles attach|detach|split` need
  `--view` (`detach`/`split` also `--slot`): nobody here knows what is
  focused or active there, and a short prefix could match another pane.
- **Paths are the serving Mac's.** The CLI leaves `~` alone, writes a path
  under this Mac's home as `~/…` (the shell expanded it), and refuses
  relative paths and `~other`. `prepare` expands `~` against the serving
  Mac's own home and tidies the result (`..`, `.`) as the local CLI does,
  so a project added remotely matches the same folder added there.
- **Same handler, same queue.** The server hands the prepared request to
  `ControlSocketServer.perform`, which runs the socket's own handler on its
  serial queue, so remote and local commands take turns and each gated one
  takes its own foreground reading. `RemoteServer` reaches the socket through
  `controlSocketForRemote` (a `LockedBox`), never the main-only property.
- **One line of log per command**: `server: <peer> ran <verb>: ok|error`.
  Never the arguments: `send` text and paths can be private. No notification
  (Glen, 2026-11-27): agents run many commands.
- An answer over 8 MiB becomes an error suggesting `--lines`.
- **Anti-goal: it grants nothing Serve didn't.** With Serve on, an admitted
  peer can already attach to any pane and type, which is full control of the
  user's account there; `remote run` is convenience over that. If Serve ever
  gains a view-only mode, `remote-control` must be off in it.
- `remote-e2e.sh` checks it from the peer: a tab opened, `send` and
  `capture`, a busy close refused and forced, a `~` path landing under this
  Mac's home, refusals that change nothing, and the final quit.

## Editing from the window (phase 4)

While another Mac's project shows, the window's own controls send phase 3's
requests to that Mac. Design: `docs/superpowers/specs/2026-11-28-remote-view-editing-design.md`.

- **Mapping** (`RemoteViewEdit`, tested through `RemoteRunPolicy`):
  - close pane/tab → `close` (`--tab`)
  - ⌘T → `new-tab`
  - ⌘D/⇧⌘D → `split`
  - ⌥⌘T → `break-pane`
  - ⟳ → `restart-agent`
  - the row menu and the placeholder → `hibernate` and `wake`
  - Not the tab bar: it is read-only for any remote project
    (`refreshTabBar`), so it shows no `+`, no ×, and no working Rename.
    Editing from it waits with renaming and reordering.

  Every request has `focus: false`, so that Mac's window never moves. The
  viewer moves its own view state only. No new verb. One wire addition:
  `wake` gained `background` (encoded only when true), because the serving
  Mac's wake always selected the project it woke. A pre-776335b Mac refuses
  it ("update it") rather than moving its screen.
- **Projects by name, panes by full id.** That Mac finds projects for
  `new-tab`, `hibernate` and `wake` by name only (`openNewTab(inProject:)`,
  `hibernateProjectNamed`, `wakeProjectNamed`); an id would answer "no
  project named". When two of its projects share a name (ignoring case),
  those three are off for both, with the hint "two projects on <Mac> are
  named <name>": `new-tab` would pick the first silently.
- **Sending.** `TerminalViewController.performRemoteEdit` goes through
  `RemoteEditSender` (ZettyCore, tested): one serial queue per Mac, so a
  close then a new tab arrive in order. The queue runs
  `AppDelegate.runRemoteCommand` (the control socket's own path) off main,
  and the answer hops back with `async`. `runRemoteCommand` is
  `nonisolated` and reads only the lock-guarded `relayClient`; the runner
  is a `RemoteEditSender.Runner` struct, not a bare function type, because
  the app's Swift 5 mode drops `@Sendable` from a stored function type (a
  warning only the Release build showed). An edit whose link dropped holds
  every later one to that Mac until its answer times out (about two
  minutes), so `send` returns a `RemoteEditTicket`: how many were ahead,
  and whether they still hold it back. An edit still held back after 3 s
  shows "Waiting for <Mac> to answer an earlier change; this one follows"
  (pre-release sweep of v0.1.64..58a3a58). The wait ends when its own
  exchange starts, not when it is answered: a slow dial of its own once
  the earlier one was answered blamed that earlier one (sweep of f01adb5).
- **Pending until the snapshot** (`RemoteEditTracker`, per
  `machineStableID/projectID`).
  - A mark lasts until that Mac's snapshot shows the result, not just until
    the answer: the answer lands about a second earlier, and a target that
    still looked present invited a second ⌘W at the same id.
  - A press on a pending mark beeps and sends nothing, and so does one on
    a pane whose whole tab is closing (it would only answer "not found").
    Each new tab gets a mark of its own (`Mark.newTab(n)`): there is nothing
    a second ⌘T could hit again, so ⌘T twice opens two, as it does locally.
  - An error clears the mark at once.
  - Once answered, a mark gives up after `followWait` (5 s). An unanswered
    one waits for its answer, which always comes, as an error at worst.
  - Pending panes (and a pending tab's panes) dim to 0.5. Project-level
    edits show nothing in flight.
- **Follow the result.** A new tab, split or break answers `.pane(id)`. The
  window then selects that pane's tab and focuses it, once a snapshot shows
  it, whether that snapshot came before the answer or after.
  - A break keeps the pane's id, so it is followed once it sits in a tab
    without its old siblings (`moves`), not when it merely exists.
  - A pane already drawn by an earlier snapshot is focused directly
    (`setFocus`). A render alone would see an unchanged view and keep the
    old focus.
  - Both were found by driving the window with agent-desktop (Testing,
    below).
- **"Do it anyway?"** `BusyPaneGate.forceOffer(in:)` reads three refusals
  back, with or without the `"<machine>: "` prefix:
  - the busy list (`refusal`)
  - `agentMidTurn(pane:)`
  - `unreadable`

  Each gets a window sheet (never `runModal`), and confirming sends again
  with `force`, to the target captured at the press (`RemoteEditTarget`),
  never to whatever shows by then. The Mac's name is stripped exactly, so one
  holding ": " still reads. The wording and the reader change together;
  their tests are in `RemoteForceOfferTests`. Any other error is a non-modal notice parented
  onto the focused remote terminal (Metal draws over siblings), gone after
  6 s and in the window-floor probe. One that comes back after the window
  left the remote view shows on the local pane on screen instead.
- **Older Macs.** `RemoteMachine.takesCommands` comes from the feed hello's
  `remote-control`. An offline Mac's edits are off too ("<Mac> isn't
  online"), checked first. Without `remote-control` every edit stays off: menu items are disabled,
  their chords beep (`isUnavailableWhileRemote`), and the palette and ⟳ hide.
  The hint reads "update <Mac> to change its projects from here".
- **Its hibernated projects are listed**, dimmed, after its awake ones. A
  row's menu offers Hibernate Project or Wake Project, and a shown
  hibernated project is a placeholder with **Wake**.
- **This window only**: zoom (`ViewerState.zoomed`), scroll to bottom, and
  broadcast with the Tab scope through the tab's relays. That last is its own
  switch on `RemoteProjectController`, never the hidden local project's
  stored scope. It is bound to the tab it was turned on in and reads as off
  anywhere else, so no keystroke is swallowed after a tab change. Zoomed,
  it still reaches the whole tab.
  - The tab is known by its panes (`RemoteBroadcastBinding`), never its
    position: bound by index, a tab closed or opened before it on that Mac
    moved every keystroke, Enter included, to whichever tab took the index
    (pre-release sweep of v0.1.64..58a3a58). Each snapshot moves the
    binding to the tab holding most of its panes, taking that tab's panes
    now, so splits join and closes leave. Bound to its first pane alone,
    breaking that pane out took broadcast to the new one-pane tab and off
    the tab it was turned on in (sweep of f01adb5). It ends when no tab
    holds any of its panes, or two hold as many (a two-pane tab broken in
    two, where either half could be it).
  - Every way in reaches that switch: View → Broadcast Input → Tab or Off,
    the status bar chip, ⇧⌘B and the cycle binding (the last three toggle
    it on and off). `setBroadcast` checks for a remote project first.
  - The chip and ⇧⌘B used to set the hidden local project's scope, so the
    remote tab got nothing, and the local project was left broadcasting.
    Found on the laptop; checked with agent-desktop: both panes of the tab
    receive the text, then only the focused one once toggled off.
- **Still guarded** (`unavailableWhileRemote`): remove project, scratch, file
  tree, resize, broadcast's wider scopes, rename and reorder, handoff, and
  the agent chooser (a remote new tab or split opens a plain shell).
- **That Mac's `close` never moves its window** (control-cli.md). This
  matters here: each remote close used to jump the serving Mac's screen.
- **Testing.** The mapping, parser, tracker and bindings are unit-tested.
  `remote-e2e.sh` covers the serving side ("close elsewhere leaves the
  selected tab").
- **Driving the window: agent-desktop** (Vercel Labs, npm `agent-desktop`,
  installed under `~/.hermes/node/bin`). It reads and drives the test copy
  through accessibility, without screenshots. Claude Code's own computer use
  isn't available on a Team plan.
  1. Run `remote-e2e.sh --keep` to leave both test copies up. Before
     2026-11-29, `--keep` still quit this Mac's copy.
  2. Run `iz remote open <peer test id> <project>`.
  3. Drive the copy:
     - Target it by its window id (`list-windows`, matched on the test
       copy's pid), never by app name: your installed Zetty has the same
       name.
     - Send keys with `press … --window-id <id> --headed`. It refuses unless
       it can confirm that exact window has focus.
     - Read sheets with `snapshot --surface sheet`. Look with `screenshot
       --window-id`.
     - Hide the test copy's sidebar (⌘B) before `find`: on your tailnet it
       lists your real Macs' projects, and the AX search times out on them.
  4. Check results against the peer's `status` and `iz remote list`. They,
     not the screen, are the truth.
  - **It can't reach:** the menu bar (it is matched by app name, so a click
    could land in the installed app), sidebar row menus (AX reads of that
    outline don't complete), and fast double presses (about a second per
    headed key).
  - **Walk of 2026-11-29**, passed:
    - ⌘T (twice), ⌘D and ⇧⌘D, ⌥⌘T, ⌘W
    - the busy sheet: Cancel, then Close
    - ⇧⌘W, and the only-tab refusal notice
    - zoom with the ZOOM chip, and the Wake placeholder
  - It found the three bugs fixed with it: split focus, break follow and
    the moving wake.
  - **By hand, on 6c09013 (2026-11-29)**, Glen checked from the laptop on
    the mini what agent-desktop can't reach, and all passed:
    - Broadcast Tab, with its chip
    - Hibernate from a row's menu
    - a fast double ⌘W
    - ⟳ on an agent pane
    - pulling the network mid-command

    Broadcast first failed there: the chip and ⇧⌘B set the hidden local
    project's scope. Fixed in 6c09013.

## Which Macs are listed

A Mac becomes a sidebar group only once it has answered a hello
(`RemoteRoster.adopt`, keyed by its machine ID). Until then, a Zetty that
doesn't serve is just dialled with backoff and never shown.
`RemoteRoster.reconcile` keeps the known ones honest against the node: a
machine whose node has **left the tailnet** (an ended ephemeral test copy, a
device removed in the admin console) is dropped, and **tagged** Zettys are
listed with their refusal, keyed by node until a hello names them, because a
refusal must explain itself rather than leave a Mac missing.
"Seen N ago" counts from the drop (`RemoteMachine.markDisconnected`), not
from the last snapshot. An idle Mac sends none for hours. With the node not
running, every Mac shows offline, reasons included.

Other machines' Zetty **servers** (`server:<name>`) are listed after these,
from this Mac's server rather than the app's node (`zetty-server.md`,
"Other servers in the app's sidebar"). Their `address` is the peer's name,
and their panes relay through `zetty-rs`, not `zetty attach`. Servers
reached over SSH (`server:ssh:<host>`, 7p) are listed the same way, with
`ssh:<host>` as their address, and need no Tailscale at all.

## Cache

`~/.zetty/remote-machines-v2.json`, mode **0600**, because it holds other
Macs' pane titles and directories. It is written at most once per 5s and on
quit, and loaded at launch with every machine offline. The pre-0.1.62
`remote-machines.json` (keyed by the Macs' old Tailscale devices) is deleted
when the client starts. A machine stays listed offline until its node leaves
the tailnet.

## Sidebar

With no machines the outline is exactly the local one: no **This Mac**
header. A machine group collapses while its Mac is offline. A user's
expand/collapse holds until the Mac next goes on- or offline. Remote rows
reuse `ProjectCellView`. Their colors come from
a stable hash of the project id into `ZTheme.projectPalette`, because
snapshots carry no colors. `TerminalViewController.setRemoteMachines` goes
through `setNeedsChromeRefresh`, since a feed can tick as fast as a title.

## Testing

- **`scripts/remote-e2e.sh --peer <user>@<lan-address>` runs the checklist
  below with nobody at either Mac** (`DEVELOPMENT.md` has the setup). This
  Mac serves and the peer views. Both run a copy of the build under
  `/tmp/zre`, each with its own zettyd (a LaunchAgent under a label of its
  own) enrolled as its own **ephemeral** Tailscale device with
  `ZETTY_E2E_TAILSCALE_AUTH_KEY` (handed over in a 0600 file that teardown
  deletes), so the installed apps, their devices and their sessions are never
  touched; the peer's installed app is only read, for the mixed-version check
  (it and this copy must list each other online). The script reads state through `zetty remote list --json` and
  drives the view with `remote open|close`. It types through a relay from a
  Python pty on the peer, then reads the result back with `capture`. It
  checks that zettyd runs for Other Macs with `zetty-server` off, that
  neither copy nor this copy's zettyd listens on its Mac's own interfaces, that a relay
  with no Zetty to dial for it says so, and that **a client through the peer
  Mac's own Tailscale device is refused** ("isn't a Zetty"): the container /
  VM / second-account case. Leaving the view and opening it again must keep
  the same relay pids. Then the peer drives this Mac's copy with `remote run`
  (Commands from another Mac), ending with a `quit` from the peer; the relay
  pids must end once that copy quits, while its zettyd keeps the device up
  and the peer is told "Zetty isn't open on …". Teardown turns all three
  settings off on both copies and unloads any test LaunchAgent left. Before
  that, "this Mac's zettyd restarts" kickstarts the test zettyd with a view
  shown on the peer and checks its relay lets go of the dead link by itself
  (about 43s, the pane heartbeat). An auth-key device lives in memory, so the
  restarted one has a new address the old relay can't reach; a real Mac's
  device keeps its address and the relay's retry reaches it. Wrong-protocol and
  impostor stand-ins are gone: a stand-in would now have to be a Zetty device
  on Glen's account. `RemoteText` and admission are unit-tested. Last run
  2026-12-26, Mac mini → laptop (its installed app on 0.1.64): 43/43, 0
  failed. Run it with the laptop's
  Tailscale address as `--peer` (`<user>@<its 100.x address>`): its sshd
  refused the test key over the LAN that day. On 2026-11-10, over a DERP
  relay, the first relay attempt failed once before `FDPassing.handOver`
  (the size check then failed); it connects first time now.
- **The peer's copy is started as a bare binary over SSH, with nohup.**
  `open -n` can't start it: `LSMultipleInstancesProhibited` makes Launch
  Services hand the launch to the installed app (and drop `--env`). Started
  from SSH, the binary still reaches the window server while that user is
  logged in, so its panes get real surfaces.
- **A relay is `-<zetty> attach <ip>:<pane>`** (a login shell's `exec -l`),
  under `/usr/bin/login -flp … -c exec -l <zetty> attach …`, so a bare
  `pgrep -f "zetty attach"` counts two per pane. Count with
  `pgrep -f '^-?<zetty> attach'`.
- **Loopback, no Tailscale needed.** A scratch SwiftPM package that depends on
  this repo (`.package(path:)`) and links `ZettyCore`, with copies of
  `App/Sources/App/Remote/*.swift`, can run a real `RemoteServer` on
  `127.0.0.1` / `::1` with a fake `whois`, and a real `RemoteMachinesClient`
  against it. That is how phase 1 was checked: hello, snapshot, refusal,
  version mismatch, hello timeout, oversized frame, slow reader, drop and
  backoff, cache round trip. `listen` is async, so wait briefly before dialling.
- **The isolated test app is its own Zetty device**: its zettyd runs under a
  label of its own (`isolated-test-app.md`), with its own state, so it and the
  installed app can both serve, and each lists the other. Sign it in from its
  Settings, or launch it with `ZETTY_TAILSCALE_AUTH_KEY_FILE` for an
  ephemeral device. It takes the device name from the real app's user
  defaults (`cfprefsd` ignores `CFFIXED_USER_HOME`), so the two may share a
  name; Tailscale gives the second a `-1` DNS name. A Keychain item an old
  build's test app left for home `/tmp/zti` is moved to the test zettyd at its
  first launch, as the real move would be (seen 2026-12-26).
- **Watch relays with `pgrep -fl "zetty attach"`.** Two lines per open
  remote pane (the relay and its login parent, above), gone within about a
  second of the pane closing on either Mac.
- **Two Macs, each Zetty signed in to Tailscale as Glen.** Serve on the mini,
  show on the laptop. `remote-e2e.sh` covers most of this. By hand: the
  mini's projects and dots appear and update within ~1s; sleeping the mini
  reads offline within about 50s (the feed heartbeat) and online again after;
  a build with another `RemoteProtocol.version` reads "needs update"; no copy
  lists itself.
- **A silent link, on one Mac** (checked 2026-11-24, before zettyd held the
  device): two isolated copies, each its own ephemeral device
  (`ZETTY_TAILSCALE_AUTH_KEY_FILE`), both
  serving and showing. `kill -STOP` the serving copy: the other lists it
  offline about 50s after its last frame, logs `sent nothing for 45s`, and
  reconnects at its next retry after `kill -CONT`. Peers on an older build
  stay online throughout.
- Screenshots are TCC-denied in agent sessions, so the sidebar's look needs a
  human.

## Phase 2: zmx with two clients at different sizes

Checked on zmx 0.6.0 (2026-11-03) with two pty clients on one session. The
session takes the size of the client that **typed last**, and zmx keeps each
client's size.

- **Attaching changes nothing.** A new client sees the session at the
  current size until it types.
- **Typing switches the size** to that client's window.
- **A resize applies only from the client that typed last.** Other clients'
  resizes are stored and used once they type.
- **Detaching keeps the size.** When the client that typed last leaves, the
  session stays at its size until another client resizes or types.

What that means for the relay: a pane opened on the laptop stays at the
mini's size until something claims it, and the screen that doesn't drive the
size shows output drawn for the other one. Programs position text for one
size, so the other Mac's window lays it on the wrong rows and columns: the
overlapping fragments Glen saw on 2026-11-06.

**What zmx forwards from a client that didn't type last** (zmx 0.8.1,
2026-11-06): only plain keys (letters, space, Backspace, Tab, Enter), and those
switch the size. Escapes (arrows), control keys, NUL, focus reports
(`CSI I`) and even non-ASCII (`é`) are dropped: the program never sees them
and the size stays. So an arrow key typed on the screen that doesn't drive is
lost, and neither focus nor a harmless control byte can claim the size
(neurosnap/zmx#299 asks for focus to claim it; don't post there without Glen).

### Taking the size back (`RemoteSizeHandoff`)

- **The claim is space then Backspace** (`RemoteSizeHandoff.claim`). It
  cancels out in a prompt or text field; Claude Code's permission menu kept
  its highlight on "1. Yes" (checked 2026-11-07). Pickers in a plain shell
  (less, fzf) still see the space.
- **The served pty starts raw** (`PTYProcess.spawn`). A relay sends the claim
  the moment it attaches, often before `zmx attach` has set raw mode. On a
  cooked pty the line discipline echoed it (`" \b \b"`) and Backspace erased
  the space, so zmx saw nothing, the size stayed the other Mac's, and the
  repaint replayed a screen drawn for it. It failed now and then, depending
  on timing, and a key typed afterwards always fixed it (found 2026-11-09).
  zmx doesn't flush input pending at startup, so raw from the start is
  enough. Output processing stays on for the `zmx history` replay.
- **Then a repaint**, once the program has redrawn: at least
  `RemoteSizeHandoff.settle` (0.4s), then until output that arrived after the
  claim has been quiet for `quiet` (0.15s), never past `settleLimit` (2.5s).
  The relay times it from the output it receives. Silence since the claim
  doesn't count as quiet: the serving Mac's attach may not have started yet,
  with the claim unread in its pty, and the repaint restarts that attach and
  throws the claim away. The laptop then believed it drove, a click did
  nothing, and only two arrow keys brought the size over (Glen, 2026-11-17,
  with the served script still waiting 4s on `zmx list`). A repaint at the
  limit that never heard back sends the claim again after itself, and that
  claim gets no repaint of its own: against a server without the attach
  marker, the replay of the repaint before it is still arriving when one
  would fire, and it would throw the claim away again (review of 70c34a5,
  2026-11-20). Scrollback above can then stay laid out for the other Mac;
  with matching builds the marker makes a second claim unnecessary.
  **The serving Mac marks its attach starting** (`RemoteSizeHandoff.attachMarker`,
  an APC string printed just before `exec zmx attach`, after any replay), and
  says so in its hello (`features: ["attach-marker"]`, additive, no protocol
  bump). Against such a server the relay strips the marker, waits for it
  (up to `attachLimit`, 10s) after an attach or a repaint, and times the
  repaint from it when it came after the claim, never counting the replay as
  the program's answer; a claim sent before it waited in the pty and was
  read, so no second claim follows. A replay of a few MB over a slow path,
  still arriving at the limit, was taken for the answer and its repaint threw
  away the unread claim (release review, 2026-11-20). A server without the
  feature gets the timing above. A fixed 0.4s let Claude Code on a long
  conversation still be redrawing, so the repaint replayed a half-drawn screen
  that stayed garbled until a key (Glen, 2026-11-16, laptop viewing the
  mini). The local pane's repaint still waits the fixed `settle`. Claiming alone redraws Claude Code's visible screen (it clears on
  a width change), but scrollback above stays mangled, so the screen in use
  restarts its attach from a clean replay of zmx's own copy, which is always
  right.
  - **Remote pane:** the relay sends a `repaint` frame; the server stops that
    connection's attach WITHOUT `detached` (which would hand the size back to
    the mini) and starts `plan.repaintArguments` at the relay's last size:
    history, then the clear and the replay together, then attach. Clearing
    before the history came back left the pane blank while zmx answered.
  - **Local pane:** SIGUSR1 to the attach under `scrollback-restore.sh`,
    which fetches the replay, clears and prints it at once, and reattaches
    (`session-preservation.md`). Never
    free and rebuild the surface for this: freeing a live preserved surface
    can freeze the app (`surfaces-and-memory.md`).
- **When.** The relay (`RelaySizeDriver`) claims on its first attach, then on
  focus or a key while it doesn't drive. The viewing Zetty tells it about
  focus with `RemoteSizeHandoff.focusMarker`, an APC string typed into the
  relay's pty on focus, window-key, click, and the pointer moving or
  scrolling over the pane (no key produces one; the relay strips it). The
  pointer is held to one marker per 0.5s; it counts because with the window
  already key and the pane focused, nothing else fires before the first key,
  and the user saw a mangled pane until they pressed an arrow (2026-11-09).
  **The pointer counts only in the Zetty in use** (app active, window key:
  `RemoteSizeHandoff.pointerClaims`). The terminal view tracks the pointer
  even in the background, so with Screen Sharing in front on the laptop one
  pointer crossed both the laptop's Zetty and the mini's (inside Screen
  Sharing), each claimed in turn with a full repaint, and the pane flipped
  between the Macs until the pointer rested (Glen, 2026-11-16). Clicks, keys
  and window-key still claim at once.
  No marker goes to a pane in its first 2s (`focusQuietPeriod`): until the
  relay sets raw mode the pty is cooked and echoes it as
  `^[_zetty-focus^[\`, which a refusal then leaves on screen. A new
  relay's first attach takes the size anyway.
  The serving Zetty (`RemoteSizeHandoffController`) claims for a
  local pane on the same events plus any key, but only for a session another
  Mac drives: the server tracks the driving relay per session (`drivers`),
  from its input and resize frames, and sends `sizeMoved` to relays when this
  Mac or another relay takes over. When the driving relay detaches, the mini
  repaints its own pane after the SIGWINCH below.
- **Known gaps.** `zetty send` into a pane another Mac drives claims the size
  through zmx without the server knowing, so that Mac's view goes stale until
  it takes the size back. A reconnect doesn't claim: the user may be at the
  other Mac.

**SIGWINCH puts it back** (checked 2026-11-04): after the last typist
detaches, `kill -WINCH` on another client's `zmx attach` pid makes zmx apply
that client's size (20×60 back to 40×100). So `RemoteTerminalHost.detached`
signals the session's own attach clients; no view jiggle is needed.

To repeat the check, point `ZMX_DIR` at a short path such as `/tmp/zsz`. A
long scratchpad path fails with "socket directory path is too long".

## Relayed peers (2026-12-29)

zettyd's `Peers` answer gives each peer a `link` once a background ping has
told (`links.rs`: one thread per ping, at most once a minute per peer, 5 s
each, never awaited by the answer; admitted online Zetty peers only). A
peer reached through a relay gets `RemoteMachine.relay` (`ServerPeer.relay`,
`ServerPeerMachines.machine(relay:)`), shown as `· via relay` after the
online header and as `relay` in `zetty remote list`. Only the server pings,
so `MachineListing` keeps the server row's `relay` on the app row that wins.
Why it matters: a relayed link is slow for moves (`project-move.md`).

