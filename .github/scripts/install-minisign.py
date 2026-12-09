#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Installs minisign on a Linux runner and puts it on the PATH of later
steps. It is the release at a pinned version from minisign's GitHub page,
checked against its SHA-256, not Ubuntu's package: the Ubuntu 26.04 runners
can't find that one with apt.
"""
import hashlib
import os
import platform
import tarfile
import urllib.request

import releaselib as rl

# The SHA-256 of minisign-VERSION-linux.tar.gz, whose minisign signature was
# checked with the author's key (RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3)
# when it was pinned. The tests need 0.10 or newer.
MINISIGN_VERSION = "0.12"
MINISIGN_SHA256 = "9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73"

# platform.machine() to the folder in the tarball.
ARCHES = {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}


def run(argv):
    if argv:
        raise rl.Usage
    arch = ARCHES.get(platform.machine())
    if arch is None:
        rl.fail(f"No minisign release for {platform.machine()}.")
    temp = os.environ["RUNNER_TEMP"]
    url = ("https://github.com/jedisct1/minisign/releases/download/"
           f"{MINISIGN_VERSION}/minisign-{MINISIGN_VERSION}-linux.tar.gz")
    archive = os.path.join(temp, "minisign.tar.gz")
    urllib.request.urlretrieve(url, archive)
    with open(archive, "rb") as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != MINISIGN_SHA256:
        rl.fail(f"{url} has SHA-256 {got}, not {MINISIGN_SHA256}.")
    member = f"minisign-linux/{arch}/minisign"
    with tarfile.open(archive) as tar:
        tar.extract(member, temp, filter="data")
    with open(os.environ["GITHUB_PATH"], "a") as f:
        f.write(os.path.dirname(os.path.join(temp, member)) + "\n")


if __name__ == "__main__":
    rl.main(run, "install-minisign.sh", __doc__)
