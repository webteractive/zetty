# Developing Zetty

Building, testing and releasing Zetty from source. For how to contribute (pull
requests, bug reports) see [`CONTRIBUTING.md`](CONTRIBUTING.md); for the full
contributor guide — repo layout and the rules every change follows — see
[`AGENTS.md`](AGENTS.md), which indexes the design rules, subsystem internals
and gotchas in [`.hydra/rules/`](.hydra/rules). [`DESIGN.md`](DESIGN.md) is
the visual spec.

## Agent instructions: `AGENTS.md` and `CLAUDE.md`

Zetty is developed largely with AI coding agents, and the repo carries their
instructions:

- **[`AGENTS.md`](AGENTS.md)** and **[`CLAUDE.md`](CLAUDE.md)** are the same
  file under the two names agents look for — Claude Code reads `CLAUDE.md`,
  Codex and most others read `AGENTS.md`. They hold what every change
  follows — the layout, how to build, a short always-on checklist (libghostty
  check, isolated test app, install after the commit, release script) and
  the conventions. **Keep them byte-identical**: edit one and copy the
  change to the other in the same commit.
- **`.hydra/rules/`** holds the feature deep-dives and the detailed procedures —
  session preservation, tile mode, the Claude mod, the design rules,
  configuration, installing and releasing, and so on. They are indexed
  from `CLAUDE.md` / `AGENTS.md` and read when a change touches that feature,
  which keeps the always-loaded files short. They are managed with
  [hydra](https://github.com/webteractive/hydra): add or edit a rule there,
  then run `hydra sync` to refresh the index in both files — never hand-edit
  the generated block between hydra's markers.

They are written for agents but are the most complete account of how Zetty
works, so read them before a substantial change whether or not you use one.

## Prerequisites

- macOS 14.0 or later
- Xcode 16+ (Swift 6 toolchain) with command-line tools
- [Tuist](https://tuist.dev) — `brew install tuist`, or through
  [mise](https://mise.jdx.dev): `mise install` in the repo
- Network on the first build: `scripts/fetch-zmx.sh` downloads the zmx
  release `scripts/zmx.pin` names (both architectures, checksummed) into
  `Derived/zmx/`, and the build bundles it at `Contents/Helpers/zmx`. Later
  builds reuse the cache; a checksum mismatch fails the build.

The app's terminal core comes as a prebuilt Swift package
([libghostty-spm](https://github.com/Lakr233/libghostty-spm)). Zetty's own
session server (`Server/`, below) is built with the app, so the app build
also needs **Rust** ([rustup](https://rustup.rs); `Server/rust-toolchain.toml`
picks the release) and **Zig 0.17** (`cd Server && mise install`; another
Zig on PATH is refused by name), which builds the server's libghostty-vt
once. That first build also needs the network: it clones Ghostty's vt
release and cargo fetches the server's crates.

## Build and install

```sh
git clone https://github.com/webteractive/zetty.git
cd zetty

# Generate the Xcode project (Tuist)
tuist generate --no-open        # or: mise exec -- tuist generate --no-open

# Build the app (extra arguments go to xcodebuild)
scripts/build.sh -configuration Release -derivedDataPath build

# Install
ditto build/Build/Products/Release/zetty.app /Applications/zetty.app
open /Applications/zetty.app
```

The generated project lists source files explicitly, so **run `tuist generate`
again after adding or removing a file**.

`scripts/build.sh` signs with the "Developer ID Application" certificate in your
keychain when there is exactly one (hardened runtime, no debugger entitlement;
`ZETTY_SIGN_IDENTITY` picks one by its full name or hash, and a name that
matches nothing, or several certificates, stops the build). Every build then carries the
same identity as a release, so macOS keeps Zetty's privacy grants (Screen
Recording, folder access) and the Keychain "Always Allow" for its Tailscale
sign-in from build to build. Without the certificate it builds ad-hoc and says
so: macOS then treats each build as a new app and asks for all of those again.
Plain `xcodebuild` builds ad-hoc too.

Building needs **Go** (`brew install go`): Other Macs embeds a Tailscale node
written in Go (`Bridge/tailnet`), which the "Build the Tailscale bridge" build
phase compiles into `Derived/tailnet/libzettytailnet.a` for each architecture
(`scripts/build-tailnet-bridge.sh`, skipped when nothing changed). A bump of
`tailscale.com` in `Bridge/tailnet/go.mod` regenerates
`licenses/tailscale-go-modules.txt` (`third-party-notices.md`).
`go.mod`'s `toolchain` line names the Go release the bridge is built with,
so a Go security release reaches the app without waiting for Homebrew: the
`go` command fetches that toolchain once (verified against sum.golang.org)
and caches it, which needs the network on the first build after a bump.

The "Build the server" phase (`scripts/build-server.sh $ARCHS`, skipped
when nothing in `Server/` or `Bridge/tailnet` changed) builds `zettyd` (with
its Tailscale node, the `tailnet` feature, so Go is needed here too),
`zetty-holder`, `zetty-rs` and the `zetty-client` library into
`Derived/server`. A Debug build is this Mac's
architecture only; a Release build is universal, which needs the Intel Rust
target once (`cd Server && rustup target add x86_64-apple-darwin`) and
cross-builds libghostty-vt into `Server/.ghostty-x86_64`.

The bridge's own test signs a throwaway device in and out of your tailnet with
the e2e auth key (see "Testing Other Macs across two Macs" below) and skips
without it:

```sh
cd Bridge/tailnet && go test -tags ts_omit_peerapiserver,ts_omit_logtail .
```

## Tests

```sh
swift test                 # the pure ZettyCore suite — fast
swift test --filter <name> # a single test
tuist test                 # all unit tests (ZettyCore + ZettyGhostty)
tuist test ZettyServerTests --no-selective-testing
                           # the app's server client, against a real zettyd
```

`tuist test` rewrites the Xcode project for its test targets (without the
build-stamp phase); run `tuist generate` again before the next build. A
`tuist test <scheme>` also keeps only that scheme's, and `-scheme zetty` then
builds the Swift package's `zetty` CLI instead of the app, says BUILD
SUCCEEDED, and leaves the last app in DerivedData; `scripts/build.sh` refuses
to build while the app's scheme is missing (2026-12-23).

## An isolated test instance

Anything that ends sessions (`quit --kill-sessions`, hibernating, closing
busy panes) can be tried in a second Zetty that shares nothing with the one
you work in: its own home folder, and its own `zmx` socket directory, so it
cannot list, reattach or kill a real session.

```sh
mkdir -p /tmp/zti/.config/zetty /tmp/zti/zmx          # short: a socket path is capped near 100 chars
printf 'preserve-sessions = true\n' > /tmp/zti/.config/zetty/config

# Before launching, both of these must come back empty-handed:
ZMX_DIR=/tmp/zti/zmx <the test app>/Contents/MacOS/zetty zmx list   # "no sessions found in /tmp/zti/zmx"
CFFIXED_USER_HOME=/tmp/zti zetty status                # "cannot reach zetty at /tmp/zti/.zetty/zetty.sock"

env -i HOME="$HOME" USER="$USER" SHELL=/bin/zsh TMPDIR="$TMPDIR" LANG=en_US.UTF-8 \
  PATH="/usr/bin:/bin:/opt/homebrew/bin:$HOME/.local/bin" \
  CFFIXED_USER_HOME=/tmp/zti ZMX_DIR=/tmp/zti/zmx \
  <DerivedData>/Build/Products/Debug/zetty.app/Contents/MacOS/zetty </dev/null &

# Drive it with the same two variables, and with ITS binary as the CLI
# (`zetty` on PATH is the installed one, which would test the old CLI):
iz() { CFFIXED_USER_HOME=/tmp/zti ZMX_DIR=/tmp/zti/zmx <the test app>/Contents/MacOS/zetty "$@"; }
iz status
```

This is how a change is verified before it is committed:
`.hydra/rules/isolated-test-app.md` has the full recipe (a frozen copy of
the build, teardown, and what still leaks, such as Claude in a test pane
loading the installed mod).

`CFFIXED_USER_HOME` moves what the app calls home (workspace, config, control
socket, hooks, handoffs); `ZMX_DIR` moves the sessions. `HOME` stays real, so
the shells in its panes load your own profile and an agent started there is
signed in. `env -i` keeps the launching shell's variables out of the app. The
binary is run directly; going through `open` was not tried.

Three limits. Codex's shared daemon is NOT isolated: a Codex in the test
instance talks to the same daemon as your real ones (its `/stop` only reaches
its own conversation). Preferences are not isolated either: `cfprefsd` ignores
`CFFIXED_USER_HOME`, so `UserDefaults` the test instance writes land in the
real app's `co.webteractive.zetty` domain; delete them afterwards with
`defaults delete`. And the main-thread freeze on closing a busy pane was
never reproduced here while it happened twice in a real instance, so a clean
run in isolation does not clear a teardown change of that.

Handoffs need the test home to see the conversations, because the app looks
under ITS home while an agent in a pane keeps using yours. Without this a
hibernate there finds no conversation and puts the project away with no
handoff:

```sh
mkdir -p /tmp/zti/.claude
ln -s "$HOME/.claude/projects" /tmp/zti/.claude/projects    # Claude: the whole store
# Codex: link the pane's own rollout FILE into the same dated folder. The
# lookup walks /tmp/zti/.codex/sessions and does not follow a link at its
# root, and it has to see the file grow to know the compaction finished.
mkdir -p /tmp/zti/.codex/sessions/2026/10/08
ln -s "$HOME"/.codex/sessions/2026/10/08/rollout-<…>.jsonl /tmp/zti/.codex/sessions/2026/10/08/
```

No hook reaches the test instance either (they report to your real home). A
woken pane's record is then consumed by the one-minute probe, not by an
event, and a working Claude is not known to be mid-turn, so the interrupt is
only exercised by Codex there. Type a few words into a pane's prompt box
before hibernating to see the failure banner.

## Testing Other Macs across two Macs

`scripts/remote-e2e.sh` runs the Other Macs checklist with nobody at either Mac.
This Mac serves and the other one views. Both run a throwaway copy of the build
under `/tmp/zre`, each with its own zettyd (a LaunchAgent under a label of the
copy's own) holding its own temporary Tailscale device, so the installed apps
keep their own devices and sessions. The other Mac's installed app is only read,
to check that the build and the release it runs see each other. It prints PASS or FAIL for each check and
cleans up both Macs.

```sh
scripts/remote-e2e.sh --peer <user>@<lan-address>            # builds first
```

The test copies sign in with a Tailscale **auth key** you make once in the admin
console (Settings → Keys → Generate auth key: **reusable**, **ephemeral**,
**pre-approved**, no tags, a short expiry), kept with `warden --global set
ZETTY_E2E_TAILSCALE_AUTH_KEY`. The script hands it to each copy in a 0600 file
(`ZETTY_TAILSCALE_AUTH_KEY_FILE`, which each copy pins into its zettyd's
LaunchAgent) and deletes it after; the copies' devices leave your tailnet once
teardown removes their zettyds. It also needs SSH to the other Mac without a
password (a key such as `~/.ssh/zetty-e2e`, picked up by default), and
the other Mac awake and logged in. `.hydra/rules/remote-machines.md` → "Testing" has
what each check covers and what still needs a person.

## Layout

- `Sources/ZettyCore/**` — the pure, unit-tested model layer (no AppKit): pane
  tree, workspace persistence, config parsing, keybinding engine, agent state
  machine, CLI protocol.
- `App/Sources/App/**` — the AppKit application.
- `App/Sources/ZettyGhostty/**` — the libghostty bridge.
- `Mods/zetty-bridge/` — the Claude Code mod Zetty loads into Claude panes.
- `Server/` — Zetty's own session server (Rust workspace; see above).

## Zetty server (Rust)

`Server/` is Zetty's own session server, being built to replace zmx. The app
carries it, and with the `zetty-server` setting on, new panes of a project
opted in run on it; every other pane still uses zmx.
`.hydra/rules/zetty-server.md` has the design rules and where it stands.

```sh
cd Server
mise install                          # Zig 0.17 (mise.toml); Rust comes from rust-toolchain.toml
mise exec -- scripts/fetch-ghostty.sh # builds libghostty-vt into Server/.ghostty, once
cargo test --locked                   # everything; starts real zettyd and holders
cargo build -p zetty-holder && cargo test -p zettyd   # one crate: build the holder first, its tests spawn target/debug's
cargo test -p zetty-client            # the app's client library and the agent core's zcore_*, its C header included (needs cc)
cargo test -p zetty-agent-core --test samples   # the bridge's JSON samples, one per message (the app's Swift tests read them too)
cargo test -p zetty-config            # the config core: the config file, project settings, layouts, trust
ZETTY_WRITE_SAMPLES=1 cargo test -p zetty-config --test samples   # rewrite its samples/ after changing a request (Swift's ConfigBridgeTests reads them; list a new type there too)
cargo deny check                      # after any Cargo.lock change
cargo clippy --all-targets -- -D warnings
cargo test --locked --features zettyd/tailnet   # links the Tailscale node: needs Go (brew install go)
```

The config core's fixtures (`zetty-config/tests/fixtures`) pin what the
Swift config code wrote, and `ConfigFixtureTests` checks the Swift code that
still reads them (env pairs, canonical keys, SSH hosts, `zetty config`'s
arguments); `ZETTY_WRITE_CONFIG_FIXTURES=1 mise exec -- swift test --filter
ConfigFixtureTests` rewrites its half.

Trying it by hand:

```sh
target/debug/zettyd serve             # one terminal (ZETTY_SERVER_DIR picks another dir, and keeps state in it)
target/debug/zetty-rs session new --name demo # another
target/debug/zetty-rs session attach demo # no detach key: the session ends it, or close stdin
target/debug/zetty-rs session list    # --json for scripts
target/debug/zetty-rs status          # projects, tabs and panes, as zetty status prints them
target/debug/zetty-rs send --pane ab12 echo hi --enter   # --key Escape/C-c/...; wakes a hibernated pane
target/debug/zetty-rs capture --pane ab12 --lines 20
target/debug/zetty-rs new-project ~/code/thing --git  # also add-project, new-tab, split, break
target/debug/zetty-rs close --pane ab12 [--tab] [--force]  # remove-project NAME too; busy panes refuse
target/debug/zetty-rs hibernate NAME [--force] [--no-handoff] [--self PANE] [--cancel]; target/debug/zetty-rs wake NAME [--fresh|--shell]
target/debug/zetty-rs restart-agent --pane ab12; target/debug/zetty-rs accounts; target/debug/zetty-rs run ACCOUNT
target/debug/zetty-rs import-project project.json [--zmx BINARY]  # one of workspace.json's projects; export-project NAME [--release] prints it back
target/debug/zetty-rs clone --project api --name fix; target/debug/zetty-rs merge-clone fix  # update-clone, push-clone
target/debug/zetty-rs remove-project api/fix --fetch   # or --discard: a clone with unsaved work needs one
target/debug/zetty-rs hooks status    # Claude Code hooks; install/uninstall take --claude-dir DIR
target/debug/zetty-rs attach --pane ab12     # or attach <machine>:ab12 on another server
target/debug/zetty-rs --server ssh:<host> session list  # another machine's server, through `zettyd relay` there
target/debug/zetty-rs remote run <machine> status       # the same as --server <machine> status; remote list, remote sign-in
target/debug/zetty-rs view README.md          # window verbs (view, focus, tiles, spaces, scratch, handoff, ...) go to the app: refused until it attaches
target/debug/zettyd tailnet status    # the machine's Zetty device (built with --features zettyd/tailnet)
target/debug/zettyd serving --server off --app on   # what it serves its peers: kept for its next start, and a running zettyd told
```

`zettyd tailnet login` signs the machine's one Zetty device in
(`zetty-<machine>`, the app's Other Macs device too) and keeps it signed in, in
the Keychain: try it with `ZETTY_SERVER_DIR` set, and `zettyd tailnet logout`
afterwards. A debug build without the feature takes the loopback stand-in
(`ZETTY_TEST_TAILNET`), as the Rust tests do. Over
SSH the other machine needs `zettyd` on its PATH and a running server.

`zetty-rs hooks install` edits the real `settings.json` in
`$CLAUDE_CONFIG_DIR`, else `~/.claude`, unless given `--claude-dir`: point
it at a scratch folder when trying it (in an account's pane
`$CLAUDE_CONFIG_DIR` is that account's folder). Hooks installed from
`target/debug` name that binary, so `cargo clean` breaks them: install and
`zettyd setup` warn when run from a cargo build folder.
`zettyd setup` edits the real `~/.claude`, `~/.codex` and `~/.zetty/mods`
of whatever `HOME` it runs with: try it with `HOME` set to a scratch
folder (and `ZETTY_MOD_DIR=Mods/zetty-bridge` to copy the mod).

A real `zettyd serve` with no `ZETTY_SERVER_DIR` uses the real state
directory (Application Support/Zetty/server) and, after a reboot, rebuilds
the panes saved there: try things with `ZETTY_SERVER_DIR` set.

`zettyd service install` loads the server as a LaunchAgent (macOS) or
systemd user unit (Linux) from the folder zettyd is in; `uninstall` removes
it (and fails, keeping the unit, if zettyd still runs after a refused stop). Try it with `ZETTY_SERVICE_LABEL=<a test label>` and `ZETTY_SERVER_DIR`
set, or through its gated test (`ZETTY_E2E_SERVICE=1 cargo test -p zettyd
--test service real_`), which cleans up after itself.

On Linux, `Server/scripts/package-linux.sh` builds the server tarball and
its `SHA256SUMS` into `Server/dist/` for that machine, or with `x86_64` /
`aarch64` cross-builds the other one (it names the apt packages and Rust
target it needs; the arm64 VM builds x86_64 this way; `--version X.Y.Z`
builds at a local release's version, as the server's moves with the app's);
unpacked, its `install.sh` installs
it for the user (versions under `~/.local/share/zetty`, a systemd user
service, `zettyd setup`), and `zettyd update --from <tarball>` (with
`SHA256SUMS` beside it) moves an install to another build. Try both in the
VM, never on a machine you use.

Linux runs in a throwaway Lima VM. `limactl start --name zetty-server
template:ubuntu`, then inside it clone the repo to the VM's own disk (the
mounted checkout's `.ghostty` is the macOS build), install rustup, mise and
build-essential, and run the same commands with `cargo test --no-fail-fast`.
Only your home folder is mounted in the VM, not `/tmp`. `limactl delete -f
zetty-server` afterwards.

## Releasing

```sh
scripts/release.sh --notes notes.md --review review.md patch   # or minor | major | X.Y.Z; --dry-run first
scripts/package.sh                          # just build dist/Zetty-<version>.dmg + .sha256
```

Releases go through `scripts/release.sh`. It needs the pre-release review
record (`--review`: a bug sweep and security review of everything since the
last tag, procedure in `.hydra/rules/releasing.md`); then it runs the tests, bumps the version in
`Project.swift`, packages a Developer ID signed and notarized DMG, tags, and
uploads both the DMG and the `.sha256` sidecar the in-app updater verifies
against. Release notes are a required, human-written input. Don't assemble a
release by hand or with a generic release tool — see
[`.hydra/rules/releasing.md`](.hydra/rules/releasing.md) for why.

To test a release before publishing it, cut a **local release**:

```sh
scripts/release.sh --local --notes notes.md [--linux Server/dist] patch   # nothing committed, tagged or published
scripts/serve-local-releases.sh start | stop | status                    # share ~/.zetty/local-releases on the tailnet
ZETTY_UPDATE_URL=<feed> /path/to/zetty.app/Contents/MacOS/zetty         # the app offers the local release
ZETTY_UPDATE_URL=<feed> zettyd update                                    # a Linux server updates from it
```

It builds and signs exactly what the release would ship, keeps it in
`~/.zetty/local-releases/<version>/` with a GitHub-shaped `release.json`,
and shares it on the tailnet only, at the feed URL it prints. `open -a
<app> --env ZETTY_UPDATE_URL=<feed>` works too, but only with no other
Zetty running.

## Diagnostic logs

Zetty logs to the macOS unified log under the subsystem `co.webteractive.zetty`,
so logs can be collected after the fact on any build:

```sh
/usr/bin/log show --last 15m --predicate 'subsystem == "co.webteractive.zetty"' --style compact
```

The file viewer narrates each peek (file read, highlighter output, rendering) —
its **Copy diagnostics** button puts the recent lines, plus the build and macOS
version, on the clipboard for a bug report. File contents are never recorded.

Product plans live in [`docs/plans/`](docs/plans/).
