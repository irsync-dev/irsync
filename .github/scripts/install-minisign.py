#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Installs minisign on a Linux, macOS or Windows runner and puts it on the
PATH of later steps. It is the release at a pinned version from minisign's
GitHub page, checked against its SHA-256, not a package manager's: the
Ubuntu 26.04 runners can't find Ubuntu's with apt. The macOS build is one
file for both arm64 and Intel Macs.

minisign 2 makes post-quantum signatures by default, but signs the classic
Ed25519 kind with an Ed25519 key (-E, or -s with such a key) and checks both;
sign-release.sh asks for the classic kind (#767).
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
# pinned. The tests need 0.10 or newer.
MINISIGN_VERSION = "2.0.1"
RELEASES = {
    "linux": ("linux.tar.gz",
              "a6e6f0eb5affcd13b730fcd04acc0537c9260ef03eee0b510af2c35255c4273d",
              "minisign-linux/{arch}/minisign"),
    "darwin": ("macos.zip",
               "ee31659a00637be255009ebfe056a3cd99d7fce08bc4e48dfdabf7e89c95aea6",
               "minisign"),
    "win32": ("win64.zip",
              "c96dba875b7b8ad9c0e5f1341182ee1854f03f8b0315dfd7faa39a9770297bf9",
              "minisign-win64/{arch}/minisign.exe"),
}

# platform.machine() to the folder in the release file, for each system.
ARCHES = {
    "linux": {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"},
    "darwin": {"arm64": "", "x86_64": ""},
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
