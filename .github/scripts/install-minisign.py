#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Installs minisign on a Linux, macOS or Windows runner and puts it on the
PATH of later steps. It is the release at a pinned version from minisign's
GitHub page, checked against its SHA-256, not a package manager's: the
Ubuntu 26.04 runners can't find Ubuntu's with apt. The macOS build is for
arm64 only, so an Intel Mac gets none.
"""
import hashlib
import os
import platform
import sys
import tarfile
import urllib.request
import zipfile

import releaselib as rl

# For each system: the release file, its SHA-256 and where the program is
# in it ({arch} is the machine's folder). Each file's minisign signature was
# checked with the author's key
# (RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3) when it was
# pinned. The tests need 0.10 to 0.x.
MINISIGN_VERSION = "0.12"
RELEASES = {
    "linux": ("linux.tar.gz",
              "9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73",
              "minisign-linux/{arch}/minisign"),
    "darwin": ("macos.zip",
               "89000b19535765f9cffc65a65d64a820f433ef6db8020667f7570e06bf6aac63",
               "minisign"),
    "win32": ("win64.zip",
              "37b600344e20c19314b2e82813db2bfdcc408b77b876f7727889dbd46d539479",
              "minisign-win64/{arch}/minisign.exe"),
}

# platform.machine() to the folder in the release file, for each system.
ARCHES = {
    "linux": {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"},
    "darwin": {"arm64": ""},
    "win32": {"AMD64": "x86_64", "ARM64": "aarch64"},
}


def run(argv):
    if argv:
        raise rl.Usage
    system = sys.platform
    arch = ARCHES.get(system, {}).get(platform.machine())
    if arch is None:
        rl.fail(f"No minisign release for {system} on {platform.machine()}.")
    suffix, sha256, member = RELEASES[system]
    member = member.format(arch=arch)
    temp = os.environ["RUNNER_TEMP"]
    name = f"minisign-{MINISIGN_VERSION}-{suffix}"
    url = f"https://github.com/jedisct1/minisign/releases/download/{MINISIGN_VERSION}/{name}"
    archive = os.path.join(temp, name)
    urllib.request.urlretrieve(url, archive)
    with open(archive, "rb") as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != sha256:
        rl.fail(f"{url} has SHA-256 {got}, not {sha256}.")
    folder = os.path.join(temp, "minisign")
    if suffix.endswith(".zip"):
        with zipfile.ZipFile(archive) as z:
            z.extract(member, folder)
    else:
        with tarfile.open(archive) as tar:
            tar.extract(member, folder, filter="data")
    program = os.path.join(folder, member)
    # A zip keeps no file modes.
    os.chmod(program, 0o755)
    with open(os.environ["GITHUB_PATH"], "a", encoding="utf-8") as f:
        f.write(os.path.dirname(program) + "\n")


if __name__ == "__main__":
    rl.main(run, "install-minisign.sh", __doc__)
