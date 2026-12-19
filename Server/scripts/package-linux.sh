#!/bin/sh
# Builds the Linux server tarball, on Linux:
#   dist/zetty-server-<version>-linux-<arch>.tar.gz   (top folder zetty-server-<version>/:
#     bin/{zettyd,zetty-holder,zetty-rs}, share/zetty/mods/zetty-bridge/,
#     THIRD_PARTY_NOTICES.md, licenses/, install.sh)
#   dist/SHA256SUMS
# The release attaches both; `zettyd update` checks one against the other.
set -eu
server=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$server/.." && pwd)
if [ "$(uname -s)" != Linux ]; then
    echo "package-linux.sh: build this on Linux (macOS gets the server inside the app)" >&2
    exit 1
fi
cd "$server"
# Two builds: cargo unifies features across one, and zetty-cli links
# zettyd's library, so a shared build would put the Tailscale bridge (and a
# Go runtime) in every zetty-rs call. Only zettyd gets it.
cargo build --release --locked -p zetty-holder -p zetty-cli
cargo build --release --locked -p zettyd --features tailnet
for f in zetty-rs zetty-holder; do
    # Go keeps its package paths even in a stripped binary.
    if grep -qa 'tailscale.com/ipn' "target/release/$f"; then
        echo "package-linux.sh: $f carries the Tailscale bridge; only zettyd may" >&2
        exit 1
    fi
done
version=$(target/release/zettyd --version | awk '{print $2}')
name="zetty-server-$version"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
top="$stage/$name"
mkdir -p "$top/bin" "$top/share/zetty/mods"
cp target/release/zettyd target/release/zetty-holder target/release/zetty-rs "$top/bin/"
cp -R "$repo/Mods/zetty-bridge" "$top/share/zetty/mods/"
# The mod's tests are for the repo.
rm -rf "$top/share/zetty/mods/zetty-bridge/tests"
cp "$repo/THIRD_PARTY_NOTICES.md" "$top/"
cp -R "$repo/licenses" "$top/"
cp scripts/install.sh "$top/"
chmod 755 "$top/install.sh"
mkdir -p dist
tarball="$name-linux-$(uname -m).tar.gz"
tar -czf "dist/$tarball" -C "$stage" "$name"
(cd dist && sha256sum "$tarball" > SHA256SUMS)
echo "dist/$tarball"
