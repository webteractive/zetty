#!/bin/sh
# Cuts a Zetty release: version bump -> commit -> package -> tag -> GitHub release.
#
# Exists because the mechanical half of a release is easy to get subtly wrong, and
# two of the ways it can go wrong are silent:
#
#   * The version lives in Project.swift (CFBundleShortVersionString), NOT in a
#     package manifest. A generic release tool looks for composer.json/Cargo.toml,
#     finds nothing, and ships a DMG stamped with the previous version — the
#     in-app updater compares versions, so it never offers the update.
#   * The release MUST carry both Zetty-<version>.dmg and its .sha256 sidecar.
#     The in-app self-updater verifies the download against that checksum, so a
#     release missing it breaks updates for everyone already running Zetty.
#
# Release notes are deliberately a required input, never generated: see the
# Releasing rule, .hydra/rules/releasing.md. So is the pre-release review
# record (--review): every release is preceded by a bug sweep and a security
# review of everything since the last tag, and the record has to name exactly
# that range, so a commit landed after the review sends it back.
#
# Usage:
#   scripts/release.sh --notes <file> --review <file> (patch | minor | major | X.Y.Z) [--yes] [--dry-run]
#   scripts/release.sh --local --notes <file> [--linux <dir>] (patch | … | X.Y.Z) [--yes] [--dry-run]
#
# --local builds what that release would ship (the same tests, bump and
# signed, notarized package) but keeps it on this Mac: no commit, tag, push
# or GitHub release, and Project.swift is put back. The files and a
# GitHub-shaped release.json go to $ZETTY_LOCAL_RELEASES (default
# ~/.zetty/local-releases), which scripts/serve-local-releases.sh shares on
# the tailnet only, so the app (ZETTY_UPDATE_URL) and `zettyd update` (the same) on the
# test machines can update from it. See .hydra/rules/releasing.md.
set -eu
cd "$(dirname "$0")/.."

REMOTE=origin
BRANCH=main
LEVEL=
NOTES=
REVIEW=
ASSUME_YES=0
DRY_RUN=0
LOCAL=0
LINUX_DIR=
SERVE_PATH=/zetty-releases

die() { printf '%s\n' "error: $*" >&2; exit 1; }

usage() {
  cat <<'USAGE'
usage: scripts/release.sh --notes <file> --review <file> (patch | minor | major | X.Y.Z) [--yes] [--dry-run]
       scripts/release.sh --local --notes <file> [--linux <dir>] (patch | minor | major | X.Y.Z) [--yes] [--dry-run]

  --notes <file>  release notes body (required — releases ship human-written
                  notes; see .hydra/rules/releasing.md)
  --review <file> the pre-release review record (required): a line
                  "Reviewed: <last tag>..<HEAD short sha>" naming exactly the
                  range being released, and "Unresolved: none" (or
                  "Unresolved: accepted by Glen …" for findings he accepted);
                  see .hydra/rules/releasing.md, "Pre-release review"
  patch|minor|major|X.Y.Z
                  how to bump CFBundleShortVersionString in Project.swift
  --yes, -y       skip the confirmation prompt
  --dry-run       print the plan and exit without changing anything
  --local         a local release: build and sign it as above, keep it in
                  $ZETTY_LOCAL_RELEASES (~/.zetty/local-releases) and share it
                  on the tailnet (scripts/serve-local-releases.sh); nothing is committed,
                  tagged, pushed or published, and --review is not needed;
                  a bump level counts from the newest local release when it
                  is ahead of Project.swift
  --linux <dir>   (--local) also ship the server tarballs in <dir>
                  (Server/scripts/package-linux.sh's dist/, with SHA256SUMS)
USAGE
}

while [ $# -gt 0 ]; do
  case "$1" in
    --notes) [ $# -ge 2 ] || die "--notes needs a file"; NOTES=$2; shift 2 ;;
    --notes=*) NOTES=${1#--notes=}; shift ;;
    --review) [ $# -ge 2 ] || die "--review needs a file"; REVIEW=$2; shift 2 ;;
    --review=*) REVIEW=${1#--review=}; shift ;;
    --yes|-y) ASSUME_YES=1; shift ;;
    --local) LOCAL=1; shift ;;
    --linux) [ $# -ge 2 ] || die "--linux needs a directory"; LINUX_DIR=$2; shift 2 ;;
    --linux=*) LINUX_DIR=${1#--linux=}; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    patch|minor|major) LEVEL=$1; shift ;;
    [0-9]*.[0-9]*.[0-9]*) LEVEL=$1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown argument: $1" ;;
  esac
done

[ -n "$LEVEL" ] || die "specify a bump level (patch|minor|major) or an explicit X.Y.Z"
# The case pattern above lets "1.2.3/../x" through, and the version names a
# folder --local empties with rm -rf: only digits and exactly two dots.
case "$LEVEL" in
  patch|minor|major) ;;
  *[!0-9.]*|.*|*.|*..*|*.*.*.*) die "not a version: $LEVEL (X.Y.Z, digits only)" ;;
  *.*.*) ;;
  *) die "not a version: $LEVEL (X.Y.Z, digits only)" ;;
esac
[ -n "$NOTES" ] || die "--notes <file> is required; releases ship human-written notes (see .hydra/rules/releasing.md)"
[ -f "$NOTES" ] || die "notes file not found: $NOTES"
[ -s "$NOTES" ] || die "notes file is empty: $NOTES"
[ -z "$LINUX_DIR" ] || [ "$LOCAL" -eq 1 ] || die "--linux is for --local; a published release attaches the tarballs by hand (.hydra/rules/releasing.md)"
# A local release is never published, so it needs no review record; the
# real release of the same commits still does.
if [ "$LOCAL" -eq 0 ]; then
  [ -n "$REVIEW" ] || die "--review <file> is required: run the pre-release bug sweep and security review first (.hydra/rules/releasing.md)"
  [ -f "$REVIEW" ] || die "review file not found: $REVIEW"
  LAST_TAG=$(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null) || die "no earlier tag to review from"
  # Compared after dropping CRs and trailing blanks; the commit is compared by
  # what it resolves to, since a short sha's length differs between clones.
  REVIEW_TEXT=$(tr -d '\r' < "$REVIEW" | sed 's/[[:space:]]*$//')
  HEAD_SHORT=$(git rev-parse --short HEAD)
  reviewed=$(printf '%s\n' "$REVIEW_TEXT" | sed -n 's/^Reviewed: //p')
  [ "$(printf '%s\n' "$reviewed" | grep -c . || true)" -eq 1 ] \
    || die "the review record must have one \"Reviewed: $LAST_TAG..$HEAD_SHORT\" line"
  reviewed_tag=${reviewed%%..*}
  reviewed_sha=${reviewed#*..}
  [ "$reviewed_tag" = "$LAST_TAG" ] \
    && [ "$(git rev-parse --verify --quiet "$reviewed_sha^{commit}" || true)" = "$(git rev-parse HEAD)" ] \
    || die "the review record must say \"Reviewed: $LAST_TAG..$HEAD_SHORT\": it covers a different range ($reviewed), so review what is being released"
  unresolved=$(printf '%s\n' "$REVIEW_TEXT" | grep -E '^Unresolved:' || true)
  [ "$(printf '%s\n' "$unresolved" | grep -c . || true)" -eq 1 ] \
    && printf '%s\n' "$unresolved" | grep -qE '^Unresolved: (none|accepted by Glen( .*)?)$' \
    || die "the review record must have one \"Unresolved: none\" line (only Glen can accept a finding unfixed: \"Unresolved: accepted by Glen …\")"
fi

# --- Preconditions -----------------------------------------------------------
if [ "$LOCAL" -eq 0 ]; then
  command -v gh >/dev/null 2>&1 || die "gh (GitHub CLI) is required"
  gh auth status >/dev/null 2>&1 || die "gh is not authenticated — run: gh auth login"
else
  command -v tailscale >/dev/null 2>&1 || die "tailscale (its CLI) is required to share a local release"
fi

[ -z "$(git status --porcelain)" ] || die "working tree is dirty — commit or stash first"

current_branch=$(git rev-parse --abbrev-ref HEAD)
[ "$LOCAL" -eq 1 ] || [ "$current_branch" = "$BRANCH" ] || die "on branch '$current_branch', expected '$BRANCH'"

# Signing is checked here, before the bump is pushed: package.sh runs after the
# release commit, and failing there leaves a pushed bump with no tag (v0.1.49).
./scripts/package.sh --preflight >/dev/null || die "signing is not ready — see scripts/package.sh --preflight"

if [ "$LOCAL" -eq 0 ]; then
  git fetch --quiet "$REMOTE" "$BRANCH"
  if [ -n "$(git rev-list "HEAD..$REMOTE/$BRANCH")" ]; then
    die "behind $REMOTE/$BRANCH — pull first"
  fi
fi

PLIST_KEY=CFBundleShortVersionString
CURRENT=$(sed -n "s/.*\"$PLIST_KEY\": \"\([0-9][0-9.]*\)\".*/\1/p" Project.swift | head -1)
[ -n "$CURRENT" ] || die "could not read $PLIST_KEY from Project.swift"

# A local release's bump is never committed, so Project.swift keeps the
# public version: count from the newest local release when it is ahead, or
# every cut after the first would be the same version.
FROM=$CURRENT
if [ "$LOCAL" -eq 1 ]; then
  LOCAL_ROOT=${ZETTY_LOCAL_RELEASES:-$HOME/.zetty/local-releases}
  newest=$(sed -n 's/.*"tag_name": *"v\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)".*/\1/p' "$LOCAL_ROOT/release.json" 2>/dev/null | head -1)
  [ -z "$newest" ] || FROM=$(printf '%s\n%s\n' "$CURRENT" "$newest" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)
fi

case "$LEVEL" in
  patch|minor|major)
    MAJOR=$(printf '%s' "$FROM" | cut -d. -f1)
    MINOR=$(printf '%s' "$FROM" | cut -d. -f2)
    PATCH=$(printf '%s' "$FROM" | cut -d. -f3)
    case "$LEVEL" in
      patch) PATCH=$((PATCH + 1)) ;;
      minor) MINOR=$((MINOR + 1)); PATCH=0 ;;
      major) MAJOR=$((MAJOR + 1)); MINOR=0; PATCH=0 ;;
    esac
    VERSION="$MAJOR.$MINOR.$PATCH"
    ;;
  *) VERSION=$LEVEL ;;
esac
TAG="v$VERSION"

# Only the tarballs SHA256SUMS lists, each checked, and each of this
# release's version: the server's moves with the app's, and the folder also
# keeps earlier versions' (scripts/local-release-assets.sh).
LINUX_ASSETS=
if [ "$LOCAL" -eq 1 ] && [ -n "$LINUX_DIR" ]; then
  LINUX_ASSETS=$(./scripts/local-release-assets.sh "$LINUX_DIR" "$VERSION") || die "the server tarballs in $LINUX_DIR are not ready"
fi

# A tag that already exists means someone (or some earlier half-run) got here
# first; resolving that is a judgement call, not something to paper over.
if [ "$LOCAL" -eq 0 ]; then
  [ "$(git tag -l "$TAG" | wc -l)" -eq 0 ] || die "tag $TAG already exists locally"
  [ "$(git ls-remote --tags "$REMOTE" "refs/tags/$TAG" | wc -l)" -eq 0 ] \
    || die "tag $TAG already exists on $REMOTE"
fi

DMG="dist/Zetty-$VERSION.dmg"
SHA="$DMG.sha256"

if [ "$LOCAL" -eq 1 ]; then
  # The tailnet name of this Mac, for the download links in release.json.
  DNS=$(tailscale status --json 2>/dev/null | plutil -extract Self.DNSName raw -o - - 2>/dev/null || true)
  DNS=${DNS%.}
  [ -n "$DNS" ] || die "tailscale has no name for this Mac: is it signed in?"
  BASE="https://$DNS$SERVE_PATH"
  cat <<PLAN
Local release plan (nothing is committed, tagged, pushed or published)
  version      $CURRENT -> $VERSION   (Project.swift and Server/, put back afterwards)
  assets       $DMG
               $SHA
$(for a in $LINUX_ASSETS; do printf '               %s\n' "$LINUX_DIR/$a"; done)
  notes        $NOTES ($(wc -l < "$NOTES" | tr -d ' ') lines)
  kept in      $LOCAL_ROOT/$VERSION, with $LOCAL_ROOT/release.json
  shared at    $BASE/release.json (tailscale serve, tailnet only)
PLAN
else
cat <<PLAN
Release plan
  version      $CURRENT -> $VERSION   (Project.swift: $PLIST_KEY, and the server's in Server/)
  commit       chore(release): $TAG
  tag          $TAG (annotated, on the release commit)
  assets       $DMG
               $SHA
  notes        $NOTES ($(wc -l < "$NOTES" | tr -d ' ') lines)
  remote       $REMOTE/$BRANCH
PLAN
fi

if [ "$DRY_RUN" -eq 1 ]; then
  echo "[dry run] nothing was changed."
  exit 0
fi

if [ "$ASSUME_YES" -ne 1 ]; then
  printf 'Proceed? [y/N] '
  read -r reply
  case "$reply" in y|Y|yes|YES) ;; *) echo "aborted."; exit 1 ;; esac
fi

# --- Gate on the test suite --------------------------------------------------
# The pure ZettyCore suite is ~1s; there is no reason to ship without it.
echo "==> swift test"
mise exec -- swift test >/dev/null || die "tests failed — not releasing"

# --- Bump + commit -----------------------------------------------------------
echo "==> bumping $PLIST_KEY to $VERSION"
# A local release puts the version files back however the script ends, and
# the project generated from them: package.sh generated it at the new
# version, and the generated Info.plists are not tracked, so later builds
# said they were it.
[ "$LOCAL" -eq 0 ] || trap 'git checkout --quiet -- Project.swift Server/Cargo.toml Server/Cargo.lock && { mise exec -- tuist generate --no-open >/dev/null 2>&1 || echo "warning: run mise exec -- tuist generate --no-open: the generated project still carries $VERSION" >&2; }' EXIT
sed -i '' "s/\"$PLIST_KEY\": \"$CURRENT\"/\"$PLIST_KEY\": \"$VERSION\"/" Project.swift
git diff --quiet -- Project.swift && die "version bump changed nothing — check Project.swift"
# The server's version is the app's (theServerMovesWithTheAppsVersion).
Server/scripts/set-version.sh "$VERSION" || die "could not set the server's version to $VERSION"

if [ "$LOCAL" -eq 0 ]; then
  git add Project.swift Server/Cargo.toml Server/Cargo.lock
  git commit -m "chore(release): $TAG"
  RELEASE_COMMIT=$(git rev-parse HEAD)
  git push "$REMOTE" "$BRANCH"
fi

# --- Package -----------------------------------------------------------------
# Runs tuist generate + a Release build, so it must come AFTER the bump for the
# bundle to carry the new version.
echo "==> packaging"
./scripts/package.sh

[ -f "$DMG" ] || die "expected $DMG, not produced"
[ -f "$SHA" ] || die "expected $SHA, not produced"

# The sidecar is load-bearing for the self-updater, so verify rather than trust.
actual=$(shasum -a 256 "$DMG" | awk '{print $1}')
recorded=$(cat "$SHA")
[ "$actual" = "$recorded" ] || die "checksum mismatch: $DMG vs $SHA"

built_version=$(/usr/libexec/PlistBuddy -c "Print :$PLIST_KEY" \
  build/Build/Products/Release/zetty.app/Contents/Info.plist)
[ "$built_version" = "$VERSION" ] \
  || die "packaged app reports $built_version, expected $VERSION"

# --- Keep it here (--local) -------------------------------------------------
if [ "$LOCAL" -eq 1 ]; then
  dest="$LOCAL_ROOT/$VERSION"
  echo "==> keeping it in $dest"
  rm -rf "$dest"
  mkdir -p "$dest"
  cp "$DMG" "$SHA" "$dest/"
  cp "$NOTES" "$dest/notes.md"
  for a in $LINUX_ASSETS; do cp "$LINUX_DIR/$a" "$dest/"; done
  [ -z "$LINUX_ASSETS" ] || cp "$LINUX_DIR/SHA256SUMS" "$dest/"
  # GitHub's release shape, which both updaters read; the newest local
  # release is the root's release.json.
  /usr/bin/python3 - "$dest" "$BASE/$VERSION" "$TAG" "$LOCAL_ROOT/release.json" <<'PY'
import json, os, sys
dest, base, tag, out = sys.argv[1:]
names = sorted(n for n in os.listdir(dest) if n != "notes.md")
release = {
    "tag_name": tag,
    "name": tag + " (local)",
    "html_url": base + "/notes.md",
    "body": open(os.path.join(dest, "notes.md")).read(),
    "assets": [{"name": n, "browser_download_url": base + "/" + n} for n in names],
}
for path in (os.path.join(dest, "release.json"), out):
    with open(path, "w") as f:
        json.dump(release, f, indent=2)
PY
  echo "==> sharing $LOCAL_ROOT on the tailnet"
  ZETTY_LOCAL_RELEASES=$LOCAL_ROOT ./scripts/serve-local-releases.sh start >/dev/null \
    || die "could not share $LOCAL_ROOT (the files are there): scripts/serve-local-releases.sh start"
  echo
  echo "Local release $TAG, from $(git rev-parse --short HEAD) (Project.swift is put back)"
  echo "  feed     $BASE/release.json"
  echo "  app      ZETTY_UPDATE_URL=$BASE/release.json <zetty.app>/Contents/MacOS/zetty"
  echo "           (or, with no other Zetty running: open -a <zetty.app> --env ZETTY_UPDATE_URL=…)"
  echo "  server   ZETTY_UPDATE_URL=$BASE/release.json zettyd update"
  echo "  stop     scripts/serve-local-releases.sh stop"
  exit 0
fi

# --- Tag + release -----------------------------------------------------------
echo "==> tagging $TAG"
git tag -a "$TAG" "$RELEASE_COMMIT" -m "$TAG"
git push "$REMOTE" "$TAG"

echo "==> creating GitHub release"
gh release create "$TAG" --title "$TAG" --notes-file "$NOTES" "$DMG" "$SHA"

echo
echo "Released $TAG"
echo "  commit  $RELEASE_COMMIT"
gh release view "$TAG" --json url,assets \
  -q '"  url     " + .url, "  assets  " + ([.assets[].name] | join(", "))'
echo
# `ditto` in place, never `rm -rf` first: ZettyGhostty.framework is lazy-loaded,
# so deleting the bundle under a live process kills it with a dyld SIGABRT.
# See .hydra/rules/install-after-change.md.
echo "Reminder: install the packaged build so /Applications matches the release:"
echo "  ditto build/Build/Products/Release/zetty.app /Applications/zetty.app \\"
echo "    && defaults read /Applications/zetty.app/Contents/Info.plist ZettyBuildCommit \\"
echo "    && zetty quit && sleep 2 && open -a /Applications/zetty.app"
