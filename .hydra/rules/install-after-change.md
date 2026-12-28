---
commands:
    - "ditto "
    - "release.sh --local"
    - "rsync "
    - "open -a /Applications/zetty.app"
    - "zetty quit"
triggers:
    - "finishing a committed feature, fix or dependency bump"
    - "installing a build into /Applications/zetty.app"
    - "cutting a local release to run"
---

# Installing after a change

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

**Every feature, fix or dependency bump ends with the running app on a local
release of the new commit** (Glen, 2026-12-24: "commit all then local
release"; no public release until he is satisfied). Verifying BEFORE the
commit is not this: that runs in a temporary isolated copy beside Glen's app
(`.hydra/rules/isolated-test-app.md`), never by quitting or replacing
`/Applications/zetty.app`. Glen runs `/Applications/zetty.app`, so work that
never reached it is work he cannot see — a feature reported as "not there"
when it was built but never installed is what put this rule here. Do it
automatically after the commit; do not ask first.

```sh
# 1. Cut it from the commit (release.sh refuses a dirty tree). The notes say,
#    in the release-notes voice, what changed since the previous local release.
scripts/release.sh --local --notes <notes.md> --linux <dist> patch --yes
# 2. Stage the app from the DMG it kept, outside /Applications and ~/Downloads
hdiutil attach -nobrowse -readonly -mountpoint <mnt> ~/.zetty/local-releases/<version>/Zetty-<version>.dmg
ditto <mnt>/zetty.app ~/.zetty-stage/zetty.app && hdiutil detach <mnt>
# 3. While Zetty still runs, make the installed bundle the staged one
#    (--delete drops what the new build does not have)
rsync -a --delete ~/.zetty-stage/zetty.app/ /Applications/zetty.app/
# 4. Check the installed copy
codesign --verify --deep --strict /Applications/zetty.app && spctl -a -t exec /Applications/zetty.app
/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' -c 'Print :ZettyBuildCommit' /Applications/zetty.app/Contents/Info.plist
# 5. Relaunch, once this session's surface is in `zetty status`
nohup sh -c 'zetty quit; while pgrep -x zetty >/dev/null; do sleep 1; done; open -a /Applications/zetty.app' &
zetty --version    # afterwards: the new version, and the commit with a `*` (the bump is uncommitted)
```

- **`patch` counts from the newest local release** (`releasing.md`), so each
  cut is a version the updaters on the VM and the other Mac take as new.
- **`--linux`: the server tarballs of that version**, built in the Lima VM
  with `Server/scripts/package-linux.sh --version <version>` (both
  architectures) from the same commit and copied out with `limactl copy`.
  The newest `release.json` is what `zettyd update` reads, so a cut without
  them leaves the feed with no server.
- **Developer ID signed and notarized** (`package.sh`): macOS keeps Zetty's
  grants and the Keychain item for the Tailscale sign-in. A plain
  `xcodebuild` is ad-hoc signed, a new app to macOS each time.
- **Sync the whole bundle while Zetty runs: `rsync -a --delete`, not
  `ditto`, not Finder.** `ditto` merges, so files the new build dropped stay
  behind and break the seal (a Debug build's `zetty.debug.dylib` and
  `__preview.dylib` did, under the first Release build). rsync writes each
  file beside the old one and renames it in, so the running process keeps
  what it mapped; `rsync -an --delete --itemize-changes` first shows what
  would go. Done while Zetty runs, the pane's shell still has Zetty's App
  Management right to its own bundle. The global rule's Finder `move … with
  replacing` from a detached script hung after the quit (2026-12-24,
  0.1.66: osascript never returned, most likely on a prompt nobody could
  see, and Zetty stayed down until it was killed), and `rm` then `mv` fails
  once the app has quit. Never `rm -rf` the running bundle:
  `ZettyGhostty.framework` is lazy-loaded, so the live process dies with a
  `DYLD library missing` SIGABRT — a self-inflicted install race, not a
  defect in the new build.
- **Check the installed copy before the quit** (`codesign --verify --deep
  --strict`, `spctl`, the version in its Info.plist): until the relaunch,
  the old process still runs, so a bad copy can still be fixed.
- **Before `zetty quit`, confirm this session's own surface is in
  `zetty status`**: its short id is the first 8 characters of
  `ZETTY_SURFACE`, lowercased, which every pane has; a server pane has no
  `ZMX_SESSION` (a zmx pane's is `zetty-<short id>`). The startup reap kills every
  `zetty-*` session no restored surface owns, so an untracked one is killed on
  relaunch — taking the agent doing the install with it. Quitting ends the
  pane's shell, so steps typed after it never run: hence the detached script.
- **Restarting is part of it.** The live process keeps executing the OLD
  in-memory code until it is relaunched, so an install without a restart looks
  exactly like an install that did not happen. `preserve-sessions` reattaches
  the workspace, so the restart is cheap.
- **A dependency bump counts as a change.** `swift test` covers only the pure
  `ZettyCore` target and never links libghostty, so a bump that compiles is
  still unverified — the installed app being exercised is the verification.
- **Before 2026-12-24** a signed Debug build (`scripts/build.sh`) was
  `ditto`ed in place after each commit; `scripts/build.sh` is still how the
  isolated test copy is built.
