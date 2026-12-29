---
commands:
    - "zetty quit"
    - "ditto "
    - "open -a /Applications/zetty.app"
triggers:
    - "verifying a change in the running app before it is committed"
    - "driving the app to check a feature or a fix (/verify, prepare-for-release)"
    - "trying anything that quits, hibernates, closes panes or ends sessions"
---

# Verifying a change in an isolated test app

> This file is authoritative: edit it here, then run `hydra sync`.

**Verify an uncommitted change in a temporary copy of the build that runs
beside Glen's Zetty, never by quitting or replacing `/Applications/zetty.app`**
(Glen, 2026-10-15). His app hosts his sessions, and the agent doing the work
usually lives in one of them; quitting it for a test costs him his view and
risks the reap. On 2026-10-15 one session quit and reinstalled it twice to
verify, and its `/z-open` test left his editor in front. Installing to
`/Applications` is still the step AFTER the commit
(`install-after-change.md`); this rule covers everything before it.

The test app has its own home (`CFFIXED_USER_HOME`: workspace, config,
control socket, mods, handoffs) and its own `zmx` socket directory
(`ZMX_DIR`), so it cannot list, reattach or kill a real session.
**It does NOT have its own preferences**: `cfprefsd` ignores
`CFFIXED_USER_HOME`, so anything the test copy stores in `UserDefaults`
(a dismissed offer such as `ZettyLoginItemOfferDeclined`)
lands in the real app's `co.webteractive.zetty` domain. Note what a check
writes there and `defaults delete co.webteractive.zetty <key>` it afterwards
(2026-12-04).
`DEVELOPMENT.md` → "An isolated test instance" has the background; this is
the recipe that was run end to end on 2026-10-15.

```sh
# 1. Build, then FREEZE a copy: the next build must not change the binary
#    under a running process. Keep the home short (socket paths cap ~100 chars).
scripts/build.sh     # Developer ID signed, like the copy you install
mkdir -p /tmp/zti/.config/zetty /tmp/zti/zmx /tmp/zti/.claude
printf 'preserve-sessions = true\n' > /tmp/zti/.config/zetty/config
ln -s "$HOME/.claude/projects" /tmp/zti/.claude/projects   # handoffs need it
ditto <DerivedData>/Build/Products/Debug/zetty.app /tmp/zti/zetty.app
# Refreshing a copy whose zettyd still runs: `rsync -a --delete` (or quit,
# rm -rf, then ditto). ditto over a live copy rewrites zetty-holder in
# place, and every running holder dies "Code Signature Invalid" (2026-12-29).

# 2. Both must come back empty-handed before launching:
ZMX_DIR=/tmp/zti/zmx /tmp/zti/zetty.app/Contents/MacOS/zetty zmx list   # "no sessions found in /tmp/zti/zmx"
CFFIXED_USER_HOME=/tmp/zti zetty status  # "cannot reach zetty at /tmp/zti/.zetty/zetty.sock"

# 3. Launch it as a BACKGROUND TASK of the tool (run_in_background), not
#    with `&` or nohup: a detached job dies when the tool call returns.
#    No TERM, as from the Dock. With an Other Macs key on, its own zettyd
#    (a LaunchAgent under a label of its own, below) is its own Tailscale
#    device: sign it in from its Settings, or add
#    ZETTY_TAILSCALE_AUTH_KEY_FILE=<0600 file> for an ephemeral one (pinned
#    into that LaunchAgent).
env -i HOME="$HOME" USER="$USER" SHELL=/bin/zsh TMPDIR="$TMPDIR" LANG=en_US.UTF-8 \
  PATH="/usr/bin:/bin:/opt/homebrew/bin:$HOME/.local/bin" \
  CFFIXED_USER_HOME=/tmp/zti ZMX_DIR=/tmp/zti/zmx \
  /tmp/zti/zetty.app/Contents/MacOS/zetty </dev/null > /tmp/zti/app.log 2>&1

# 4. Drive it with ITS OWN binary as the CLI:
iz() { CFFIXED_USER_HOME=/tmp/zti ZMX_DIR=/tmp/zti/zmx /tmp/zti/zetty.app/Contents/MacOS/zetty "$@"; }
iz status; P=$(iz add-project /tmp/zti/work --name work --focus)
iz send --pane "$P" --enter 'sleep 900'   # without --enter the text just sits
                                          # at the prompt, and nothing is busy

# 5. Tear down, and prove the real sessions were never touched:
zetty zmx list | grep -c zetty-               # note the count first
for k in zetty-server zetty-serve zetty-remote-machines; do iz config set $k false; done   # its zettyd goes
iz quit --kill-sessions --force
zetty zmx list | grep -c zetty-               # same count
rm -rf /tmp/zti                               # removes the link, not ~/.claude/projects
# Signed in to Tailscale from its Settings, the test copy's zettyd keeps its
# device's state in the login Keychain for its state folder on this Mac; it
# outlives the folder (and the device stays in the admin console until
# removed or expired). The second item is an older build's app node's:
U=$(ioreg -rd1 -c IOPlatformExpertDevice | awk -F'"' '/IOPlatformUUID/{print $4}')
security delete-generic-password -s co.webteractive.zetty.server.tailscale-state -a "/tmp/zti/zs-state @ $U" >/dev/null 2>&1
security delete-generic-password -s co.webteractive.zetty.tailscale-state -a "/tmp/zti @ $U" >/dev/null 2>&1
```

## What is NOT isolated, and how to get around it
- **`zetty-server` installs a real LaunchAgent** in the real launchd domain.
  Under a home other than the account's (`CFFIXED_USER_HOME=/tmp/zti`) the
  copy installs it under a label of its own,
  `co.webteractive.zetty.server.home-<hash of the home>`, with
  `ZETTY_SERVER_DIR=/tmp/zti/zs`, `ZETTY_STATE_DIR=/tmp/zti/zs-state` and
  `ZETTY_APP_HOME=/tmp/zti` (the app files it reads: handoffs, logins),
  `ZETTY_CONFIG_FILE=/tmp/zti/.config/zetty/config` and
  `ZETTY_APP_SUPPORT_DIR` (the config and project settings it reads, since
  slice 2) pinned in, and the plist in `/tmp/zti/Library/LaunchAgents`
  (`ServerService.identity`), so the real `co.webteractive.zetty.server` is
  never touched; `ZETTY_SERVICE_LABEL` names one outright. Turn the setting
  off before quitting (Settings shows the label's status), or `launchctl
  bootout gui/$UID/<label>` after, before `rm -rf /tmp/zti` (2026-12-19).
- **The test copy's `zetty-rs` needs the test home too.** It hands every
  verb that isn't its own to the app binary beside it, and that binary
  without `CFFIXED_USER_HOME=/tmp/zti` talks to the REAL app (a `status`
  from a pane printed Glen's workspace, 2026-12-30). Run it with
  `CFFIXED_USER_HOME`, `HOME=/tmp/zti`, the five `ZETTY_*` paths the
  LaunchAgent pins, and without the pane's `ZETTY_BIN`/`ZETTY_SURFACE`
  (`env -u`). Its `hibernate` and `wake` go through the app; with the app
  quit, send `hibernate`/`wake` to `/tmp/zti/zs/zettyd.sock` directly.

- **`zetty-server` on runs `zettyd setup`**: Claude hooks and Codex's
  `notify` naming the test copy's `zetty-rs`, written into the test home
  (`/tmp/zti/.claude`, `.codex`). Before the marker named its home, the test
  LaunchAgent's zettyd (the account's `HOME`) repeated it into the REAL
  `~/.claude/settings.json` and `~/.codex/config.toml`, leaving hooks that
  point at `/tmp/zti` (2026-12-29). After a server test, check
  `grep -c zti ~/.claude/settings.json` is 0 and the `notify` line of
  `~/.codex/config.toml` names no `/tmp/zti`; if either does, run the test
  copy's `zettyd setup --off` with `ZETTY_STATE_DIR=/tmp/zti/zs-state`
  before removing it.

- **`zetty` on `PATH` is the INSTALLED CLI** (`~/.local/bin/zetty` links into
  `/Applications`). Driving the test app with it tests the old CLI against
  the new app. `iz` above calls the copy's own binary, and a pane in the
  test app gets `ZETTY_BIN` and `CFFIXED_USER_HOME` from it, so a mod or
  script inside a test pane reaches the test socket on its own.
- **Claude in a test pane loads the REAL installed mod.** The test app
  copies its mod to `/tmp/zti/.zetty/mods` and sets
  `CLAUDE_CODE_PLUGIN_DIRS` to it, but `~/.claude/settings.json`'s `env`
  (real `HOME`) lists `~/.zetty/mods/zetty-bridge` and wins. Proven with a
  marker in the copy's usage text: plain `claude` did not show it. To test
  the mod under change, start Claude in the test pane with
  `claude --settings '{"env":{"CLAUDE_CODE_PLUGIN_DIRS":"/tmp/zti/.zetty/mods/zetty-bridge"}}'`.
  That replaces the whole list, so Glen's other mods (warden, hydra) are
  absent in that pane, and the output label reads `zetty-bridge:` alone.
  A wake, a ⟳ restart or a hand-off types its own plain `claude` line, so
  that Claude is back on the installed mod (a hand-off's new Claude had no
  `/z-handoff`, 2026-10-18): `/zetty-reload` names instead of
  `/z-`, and "busy, pass --force" from a `/z-hibernate` the old mod cannot
  send `--self` for (2026-10-17). A shell function defined in the test pane,
  `claude() { command claude --settings '…' "$@"; }`, carries a ⟳ restart,
  which types into the same shell. A wake starts a new shell without it:
  exit that Claude, define the function, and `claude --resume <id>` by hand.
- **Hooks report to the real home**, so no hook event reaches the test app
  (status dots and needs-attention come from the probe only), and the mod's
  usage snapshot is written under the real `~/.zetty/agent-usage`, where the
  real app sweeps it as a surface it does not own.
- **So a Claude pane's session is GUESSED, and can be guessed stale.**
  Without hooks the session store matches the newest transcript in the
  pane's directory, and it ran before a just-started Claude wrote its own:
  on 2026-10-17 it picked a reply-less chat left in `-private-tmp-zti-work`
  by an earlier test, kept it, and `hibernate` logged "holds no
  conversation, skipped". Give each test a fresh directory, or resume the
  chat by id (`claude --resume <id>`) once its transcript exists. The CLI
  also counts an agent pane as busy, so hibernating one needs `--force`
  (the handoff still runs): an idle Claude is spared only on its hooks' word,
  and none reach the test app.
- **The `ssh` stand-in on PATH is the installed one.** The test app writes
  its own copy to `/tmp/zti/.local/bin/ssh`, which no pane's PATH lists; a
  test pane runs the real `~/.local/bin/ssh`. Run the copy by path to test a
  change to it.
- **A Codex pane's session is looked up under the TEST home**
  (`/tmp/zti/.codex/sessions`), which does not exist, so ⟳ and
  `restart-agent` find no session there. A symlink does not help: the
  lookup walks that folder, and a symlinked root is not descended. Copy the
  pane's rollout in (`mkdir -p /tmp/zti/.codex/sessions/<yyyy>/<mm>/<dd>`,
  `cp` the `rollout-…jsonl`); Codex itself still reads the real one
  (2026-12-10).
- **`zetty zmx` against the test sessions needs `CFFIXED_USER_HOME` too**,
  not just `ZMX_DIR`. A relaunched test app re-copies its zmx, the running
  daemons then run a deleted file, and only the test home's store maps them
  back; without it the CLI says the session "runs a zmx that is gone".
- **A Codex in a test pane may ask "Background server has incompatible
  feature settings".** Answer `1` (run without daemon this time). Never
  `2`: it restarts the shared daemon with those settings for every Codex
  client, Glen's own included. And find a test Codex's pid by its TERMINAL
  (`ps -o tty`), not its folder: its daemon's helpers share the folder.
- **Codex's shared daemon is shared**, and the busy-pane teardown freeze was
  never reproduced in isolation (`DEVELOPMENT.md`).
- **The test app is a real window on Glen's screen** with the same bundle id.
  Anything routed by Launch Services (`ssh://` links, `open -a`) may land in
  either copy; see `ssh-url-handover.md`. `open -a` does not activate an
  already-running Zetty; `osascript -e 'tell application id
  "co.webteractive.zetty" to activate'` does, and it may pick either copy.
  **Tear the test app down before the install ritual.** With it running,
  the ritual's `open -a /Applications/zetty.app` (and `open -n`) handed the
  launch to the test copy, and Glen's app stayed quit after its install
  until the test app was gone (2026-10-18). The sessions survived, but
  nothing was attached to them.
- **Activating another app is a test condition, not a side effect.** The
  foreground probe polls while the window is on screen (since 2026-11-16;
  before, only while Zetty was the active app), so a window fully covered
  or minimised changes what `status` reports. A step that opens an editor or Finder
  (`/z-open`, `zetty edit`) moves focus; say so, and restore it after.

## What still needs the installed app

Signing and the bundle seal (`codesign --verify --deep`), the Release
build, the self-update swap, and the version the app reports after the
commit (`ZettyBuildCommit` without `*`). Those are the post-commit install
ritual's job, not this one's.
