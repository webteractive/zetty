#!/bin/sh
# Installs the Zetty server on Linux from this unpacked tarball:
#   ${XDG_DATA_HOME:-~/.local/share}/zetty/versions/<version>/, current -> it,
#   ~/.local/bin/{zettyd,zetty-rs} -> current/bin,
# then `zettyd setup` (agent hooks and the Claude Code mod) and
# `zettyd service install` (a systemd user service that runs with no one
# logged in). Run again, it changes nothing that is already in place.
# `zettyd update` brings it up to date afterwards.
set -eu
if [ "$(uname -s)" != Linux ]; then
    echo "install.sh: on macOS the server comes with the Zetty app" >&2
    exit 1
fi
src=$(cd "$(dirname "$0")" && pwd)
version=$("$src/bin/zettyd" --version | awk '{print $2}')
case "$version" in
    '' | .* | */*) echo "install.sh: cannot tell which version this is" >&2; exit 1 ;;
esac
data="${XDG_DATA_HOME:-$HOME/.local/share}/zetty"
mkdir -p "$data/versions"
if [ "$(readlink "$data/current" 2>/dev/null || true)" != "versions/$version" ]; then
    rm -rf "$data/versions/$version.partial"
    cp -R "$src" "$data/versions/$version.partial"
    rm -rf "$data/versions/$version"
    mv "$data/versions/$version.partial" "$data/versions/$version"
    ln -sfn "versions/$version" "$data/current.new"
    mv -T "$data/current.new" "$data/current"
fi
mkdir -p "$HOME/.local/bin"
for b in zettyd zetty-rs; do
    ln -sfn "$data/current/bin/$b" "$HOME/.local/bin/$b"
done
# Setup first: the service's first start repeats it, and two at once
# would race over the same files. A step of it failing (an agent's
# settings file it cannot read) does not hold the service back.
setup_ok=true
"$data/current/bin/zettyd" setup || setup_ok=false
"$data/current/bin/zettyd" service install --bin-dir "$data/current/bin"
echo "installed the Zetty server $version; its CLI is ~/.local/bin/zetty-rs"
case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) echo "add ~/.local/bin to PATH to run zetty-rs and zettyd by name" ;;
esac
if [ "$setup_ok" = false ]; then
    echo "install.sh: the service is running, but setup did not finish (above); fix that, then run: zettyd setup" >&2
    exit 1
fi
