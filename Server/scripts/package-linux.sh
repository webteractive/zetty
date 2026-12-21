#!/bin/sh
# Builds the Linux server tarball, on Linux:
#   dist/zetty-server-<version>-linux-<arch>.tar.gz   (top folder zetty-server-<version>/:
#     bin/{zettyd,zetty-holder,zetty-rs}, share/zetty/mods/zetty-bridge/,
#     THIRD_PARTY_NOTICES.md, licenses/, install.sh)
#   dist/SHA256SUMS
# The release attaches both; `zettyd update` checks one against the other.
# SHA256SUMS lists every tarball of this version in dist/.
#
# Usage: package-linux.sh [--version X.Y.Z] [x86_64 | aarch64]   (default: this machine's)
# The other architecture is cross-built: it needs that target's gcc and
# libc (apt) and Rust target (rustup), and says which when one is missing.
# --version builds at that version instead of Cargo.toml's and puts
# Cargo.toml and Cargo.lock back afterwards: a local release's bump is not
# committed, and the server's version moves with the app's.
set -eu
server=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$server/.." && pwd)
want=
arch_arg=
while [ $# -gt 0 ]; do
    case "$1" in
        --version) [ $# -ge 2 ] && [ -n "$2" ] || { echo "package-linux.sh: --version needs X.Y.Z" >&2; exit 1; }
                   want=$2; shift 2 ;;
        --version=*) want=${1#--version=}
                     [ -n "$want" ] || { echo "package-linux.sh: --version needs X.Y.Z" >&2; exit 1; }
                     shift ;;
        *) arch_arg=$1; shift ;;
    esac
done
case "$want" in
    "") ;;
    *[!0-9.]*|.*|*.|*..*|*.*.*.*) echo "package-linux.sh: not a version: $want (X.Y.Z, digits only)" >&2; exit 1 ;;
    *.*.*) ;;
    *) echo "package-linux.sh: not a version: $want (X.Y.Z, digits only)" >&2; exit 1 ;;
esac
if [ "$(uname -s)" != Linux ]; then
    echo "package-linux.sh: build this on Linux (macOS gets the server inside the app)" >&2
    exit 1
fi
cd "$server"
host=$(uname -m)
arch=${arch_arg:-$host}
case "$arch" in
    x86_64 | aarch64) ;;
    *) echo "package-linux.sh: build for x86_64 or aarch64, not $arch" >&2; exit 1 ;;
esac
triple="$arch-unknown-linux-gnu"
stage=
saved=
cleanup() {
    [ -z "$stage" ] || rm -rf "$stage"
    if [ -n "$saved" ]; then
        cp "$saved/Cargo.toml" "$saved/Cargo.lock" "$server/"
        rm -rf "$saved"
    fi
}
trap cleanup EXIT
if [ -n "$want" ]; then
    saved=$(mktemp -d)
    cp "$server/Cargo.toml" "$server/Cargo.lock" "$saved/"
    sh scripts/set-version.sh "$want" "$server"
fi
if [ "$arch" = "$host" ]; then
    sh scripts/fetch-ghostty.sh
    target=
    out=target/release
else
    cc="$arch-linux-gnu-gcc"
    libc=$([ "$arch" = x86_64 ] && echo amd64 || echo arm64)
    if ! command -v "$cc" >/dev/null; then
        echo "package-linux.sh: cross-building for $arch needs $cc: apt install gcc-$(echo "$arch" | tr _ -)-linux-gnu libc6-dev-$libc-cross" >&2
        exit 1
    fi
    if ! rustup target list --installed | grep -qx "$triple"; then
        echo "package-linux.sh: cross-building for $arch needs Rust's target: rustup target add $triple" >&2
        exit 1
    fi
    sh scripts/fetch-ghostty.sh "$arch-linux"
    export GHOSTTY_DIR="$server/.ghostty-$arch-linux"
    export "CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_LINKER=$cc"
    # zettyd's build script hands TARGET_CC to cgo for the Tailscale bridge.
    export TARGET_CC="$cc"
    target="--target $triple"
    out="target/$triple/release"
fi
# Two builds: cargo unifies features across one, and zetty-cli links
# zettyd's library, so a shared build would put the Tailscale bridge (and a
# Go runtime) in every zetty-rs call. Only zettyd gets it.
# shellcheck disable=SC2086 # $target is empty or two words
cargo build --release --locked $target -p zetty-holder -p zetty-cli
# shellcheck disable=SC2086
cargo build --release --locked $target -p zettyd --features tailnet
for f in zetty-rs zetty-holder; do
    # Go keeps its package paths even in a stripped binary.
    if grep -qa 'tailscale.com/ipn' "$out/$f"; then
        echo "package-linux.sh: $f carries the Tailscale bridge; only zettyd may" >&2
        exit 1
    fi
done
# From cargo, not the binary: a cross-built one does not run here.
version=$(cargo pkgid -p zettyd | sed 's/.*[#@]//')
name="zetty-server-$version"
stage=$(mktemp -d)
top="$stage/$name"
mkdir -p "$top/bin" "$top/share/zetty/mods"
cp "$out/zettyd" "$out/zetty-holder" "$out/zetty-rs" "$top/bin/"
cp -R "$repo/Mods/zetty-bridge" "$top/share/zetty/mods/"
# The mod's tests are for the repo.
rm -rf "$top/share/zetty/mods/zetty-bridge/tests"
cp "$repo/THIRD_PARTY_NOTICES.md" "$top/"
cp -R "$repo/licenses" "$top/"
cp scripts/install.sh "$top/"
chmod 755 "$top/install.sh"
mkdir -p dist
tarball="$name-linux-$arch.tar.gz"
tar -czf "dist/$tarball" -C "$stage" "$name"
(cd dist && sha256sum "$name"-linux-*.tar.gz > SHA256SUMS)
echo "dist/$tarball"
