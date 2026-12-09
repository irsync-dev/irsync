#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Installs what the packaging programs and their tests need on an Ubuntu
runner: apt-ftparchive, createrepo_c, rpm, gpg, minisign (for the
sign-release.sh tests in .github/scripts/tests, through install-minisign.py),
and nfpm at a pinned version, checked against its SHA-256. Puts nfpm and
minisign on the PATH of later steps.
"""
import hashlib
import os
import subprocess
import sys
import tarfile
import urllib.request

import releaselib as rl

# tools/dev-setup.sh reads this version.
NFPM_VERSION = "2.48.0"
NFPM_SHA256 = "6d7f9a28b2f397934403950fcbba83f598b08d02edbe79a0815b3b4897341750"


def run(argv):
    if argv:
        raise rl.Usage
    rl.must("sudo", "apt-get", "update")
    rl.must("sudo", "apt-get", "install", "-y", "--no-install-recommends", "apt-utils",
            "createrepo-c", "rpm", "gnupg")
    rl.must(sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                         "install-minisign.py"))
    temp = os.environ["RUNNER_TEMP"]
    url = ("https://github.com/goreleaser/nfpm/releases/download/"
           f"v{NFPM_VERSION}/nfpm_{NFPM_VERSION}_Linux_x86_64.tar.gz")
    archive = os.path.join(temp, "nfpm.tar.gz")
    urllib.request.urlretrieve(url, archive)
    with open(archive, "rb") as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != NFPM_SHA256:
        rl.fail(f"{url} has SHA-256 {got}, not {NFPM_SHA256}.")
    dest = os.path.join(temp, "nfpm")
    os.makedirs(dest, exist_ok=True)
    with tarfile.open(archive) as tar:
        tar.extract("nfpm", dest, filter="data")
    with open(os.environ["GITHUB_PATH"], "a") as f:
        f.write(dest + "\n")


if __name__ == "__main__":
    rl.main(run, "install-packaging-tools.sh", __doc__)
