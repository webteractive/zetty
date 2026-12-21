#!/bin/sh
# Prints the Linux server tarballs a local release ships from DIR (one name
# a line): the ones DIR/SHA256SUMS lists, each checked against its sum.
# Server/scripts/package-linux.sh never empties its dist/ and its sums name
# only the newest version, so copying every tarball there shipped stale ones
# that `zettyd update` then picked. Used by scripts/release.sh --local.
# With VERSION, every tarball must be that version: the server's moves with
# the app's, and a tarball of another version reaches no box that has it.
#
# Usage: scripts/local-release-assets.sh DIR [VERSION]
set -eu
die() { printf '%s\n' "local-release-assets.sh: $*" >&2; exit 1; }

dir=${1:-}
want=${2:-}
[ -n "$dir" ] || die "usage: scripts/local-release-assets.sh DIR"
[ -f "$dir/SHA256SUMS" ] || die "no SHA256SUMS in $dir (Server/scripts/package-linux.sh writes one)"

# "<sum>  <name>" or "<sum> *<name>"; only server tarballs are shipped.
names=$(awk '{ sub(/^\*/, "", $2); print $2 }' "$dir/SHA256SUMS" \
    | grep -E '^zetty-server-[0-9]+\.[0-9]+\.[0-9]+-linux-(x86_64|aarch64)\.tar\.gz$' || true)
[ -n "$names" ] || die "$dir/SHA256SUMS lists no zetty-server-<version>-linux-<arch>.tar.gz"

for name in $names; do
    if [ -n "$want" ]; then
        got=${name#zetty-server-}; got=${got%%-linux-*}
        [ "$got" = "$want" ] || die "$name is $got, not $want: build them with Server/scripts/package-linux.sh --version $want"
    fi
    [ -f "$dir/$name" ] || die "$name is in SHA256SUMS but not in $dir"
    sum=$(awk -v n="$name" '{ f = $2; sub(/^\*/, "", f) } f == n { print $1; exit }' "$dir/SHA256SUMS")
    [ "$(shasum -a 256 "$dir/$name" | awk '{ print $1 }')" = "$sum" ] \
        || die "$name does not match its line in $dir/SHA256SUMS"
done
printf '%s\n' "$names"
