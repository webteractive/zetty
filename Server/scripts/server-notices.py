#!/usr/bin/env python3
"""Writes the license texts of what the server's binaries link, for the
notices that ship in the Linux tarball and the app:

  licenses/zetty-server-rust-crates.txt    every crate zettyd, zetty-holder,
                                           zetty-rs and the app's zetty-client
                                           link (normal deps,
                                           any platform, tailnet on)
  licenses/tailscale-go-modules-linux.txt  Go modules the Linux build of the
                                           Tailscale bridge links beyond the
                                           macOS set (tailscale-go-modules.txt)
  licenses/rust-standard-library.txt       the Rust standard library every
                                           binary links: the pinned
                                           toolchain's own COPYRIGHT-library

and prints the two tables for THIRD_PARTY_NOTICES.md. Run it from anywhere
after a Cargo.lock, Bridge/tailnet/go.mod or rust-toolchain.toml change; see
.hydra/rules/third-party-notices.md.
"""

import html
import json
import os
import re
import subprocess
import sys

SERVER = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = os.path.dirname(SERVER)
LICENSES = os.path.join(REPO, "licenses")
BRIDGE = os.path.join(REPO, "Bridge", "tailnet")
BINARIES = ("zettyd", "zetty-holder", "zetty-cli", "zetty-client")
# Ghostty's own crates: covered by ghostty-MIT.txt.
COVERED = ("libghostty-vt", "libghostty-vt-sys")
LICENSE_PREFIXES = ("LICEN", "COPYING", "NOTICE", "PATENTS", "COPYRIGHT", "UNLICENSE")


def license_files(folder):
    return sorted(
        f for f in os.listdir(folder)
        if f.upper().startswith(LICENSE_PREFIXES) and os.path.isfile(os.path.join(folder, f))
    )


def block(title, folder):
    out = [f"==== {title} ===="]
    for f in license_files(folder):
        with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as fh:
            out.append(f"--- {f} ---")
            out.append(fh.read().rstrip("\n"))
    out.append("")
    return "\n".join(out)


def rust_crates():
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--features", "zettyd/tailnet"],
        cwd=SERVER, check=True, capture_output=True, text=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    members = set(meta["workspace_members"])
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, stack = set(), [i for i in members if packages[i]["name"] in BINARIES]
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        for dep in nodes[i]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    crates = sorted(
        (packages[i] for i in seen if i not in members and packages[i]["name"] not in COVERED),
        key=lambda p: (p["name"], p["version"]))
    missing = [p["name"] for p in crates if not license_files(os.path.dirname(p["manifest_path"]))]
    if missing:
        sys.exit(f"no license file in: {', '.join(missing)}; add their texts by hand")
    return crates


def go_modules(goos):
    env = dict(os.environ, GOOS=goos, GOARCH="arm64")
    out = subprocess.run(
        ["go", "list", "-deps", "-f",
         "{{if .Module}}{{if not .Module.Main}}{{.Module.Path}} {{.Module.Version}}{{end}}{{end}}", "."],
        cwd=BRIDGE, env=env, check=True, capture_output=True, text=True).stdout
    return {tuple(line.split()) for line in out.splitlines() if line.strip()}


def module_dir(path):
    env = dict(os.environ, GOOS="linux", GOARCH="arm64")
    return subprocess.run(["go", "list", "-m", "-f", "{{.Dir}}", path], cwd=BRIDGE, env=env,
                          check=True, capture_output=True, text=True).stdout.strip()


def rust_std():
    """The pinned toolchain's notices for its standard library, as text."""
    run = lambda *a: subprocess.run(a, cwd=SERVER, check=True, capture_output=True,
                                    text=True).stdout.strip()
    source = os.path.join(run("rustc", "--print", "sysroot"),
                          "share", "doc", "rust", "COPYRIGHT-library.html")
    with open(source, encoding="utf-8") as fh:
        text = html.unescape(re.sub(r"<[^>]+>", "", fh.read()))
    text = re.sub(r"[ \t]+\n", "\n", text)
    text = re.sub(r"\n{3,}", "\n\n", text).strip("\n")
    return run("rustc", "-V"), text


def main():
    version, std = rust_std()
    with open(os.path.join(LICENSES, "rust-standard-library.txt"), "w", encoding="utf-8") as fh:
        fh.write(f"The Rust standard library, linked into every program of the Zetty\n"
                 f"server and the app's zetty-client: the notices {version}\n"
                 f"ships (share/doc/rust/COPYRIGHT-library.html), as text. Regenerate\n"
                 f"with Server/scripts/server-notices.py.\n\n")
        fh.write(std + "\n")

    crates = rust_crates()
    with open(os.path.join(LICENSES, "zetty-server-rust-crates.txt"), "w", encoding="utf-8") as fh:
        fh.write("Licenses of the Rust crates linked into the Zetty server (zettyd,\n"
                 "zetty-holder, zetty-rs, and the app's zetty-client). Regenerate with\n"
                 "Server/scripts/server-notices.py.\n\n")
        for p in crates:
            fh.write(block(f"{p['name']} {p['version']} ({p['license']})",
                           os.path.dirname(p["manifest_path"])))
            fh.write("\n")

    linux_only = sorted(go_modules("linux") - go_modules("darwin"))
    with open(os.path.join(LICENSES, "tailscale-go-modules-linux.txt"), "w", encoding="utf-8") as fh:
        fh.write("Licenses of the Go modules the Linux build of the Tailscale bridge links\n"
                 "in addition to those in tailscale-go-modules.txt. Regenerate with\n"
                 "Server/scripts/server-notices.py.\n\n")
        for path, version in linux_only:
            fh.write(block(f"{path} {version}", module_dir(path)))
            fh.write("\n")

    print("| Crate | Version | License |\n|---|---|---|")
    for p in crates:
        print(f"| `{p['name']}` | {p['version']} | {p['license'].replace('/', ' or ')} |")
    print("\n| Module (Linux only) | Version |\n|---|---|")
    for path, version in linux_only:
        print(f"| `{path}` | {version} |")


if __name__ == "__main__":
    main()
