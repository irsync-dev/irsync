#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Ask the packages repo about one version of irsync.

  repo-version.sh has REPO VERSION
  repo-version.sh copy REPO VERSION OUT

"has" exits 0 if the repo already holds VERSION as .deb and .rpm for both
architectures in every channel that serves it (see update-repo.sh: a stable
version is in all three, a beta in beta and alpha), and for a stable or beta
version the Synology packages for DSM 7 and DSM 6 in each Synology channel
that serves it (update-spk-source.sh: stable and beta), and 1 if any file is
missing. The packages
workflow then skips the build and the repo update, so a re-run for a version
that is already published changes nothing.

"copy" copies the files of VERSION's own channel from the repo to OUT, for
the attestations: four, and the two Synology packages of a stable or beta
version. The .rpm files in the repo are signed.
"""
import argparse
import os
import re
import shutil
import sys

# The same layout as update-repo.py.
CHANNELS = ["stable", "beta", "alpha"]
VERSION_RE = re.compile(r"\d+\.\d+\.\d+(?:-(alpha|beta)\.\d+)?")


def channels_of(version):
    """The channels that serve version: its own first, then those below it."""
    return CHANNELS[CHANNELS.index(VERSION_RE.fullmatch(version)[1] or "stable"):]


def files(version, channel):
    """The files of version in channel, relative to the repo. Only the stable
    and beta channels have Synology packages."""
    pool = "apt/pool/main/i/irsync" if channel == "stable" else f"apt/pool/{channel}/i/irsync"
    rpm = "rpm" if channel == "stable" else f"rpm/{channel}"
    found = [f"{pool}/irsync_{version}_amd64.deb",
             f"{pool}/irsync_{version}_arm64.deb",
             f"{rpm}/x86_64/irsync-{version}-1.x86_64.rpm",
             f"{rpm}/aarch64/irsync-{version}-1.aarch64.rpm"]
    if channel in ("stable", "beta"):
        spk = "synology" if channel == "stable" else "synology/beta"
        found += [f"{spk}/irsync-{version}-dsm7-x86_64.spk",
                  f"{spk}/irsync-{version}-dsm6-x86_64.spk"]
    return found


def main(argv):
    p = argparse.ArgumentParser(prog="repo-version.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True, metavar="has|copy")
    has = sub.add_parser("has")
    copy = sub.add_parser("copy")
    for s in (has, copy):
        s.add_argument("repo", metavar="REPO")
        s.add_argument("version", metavar="VERSION")
    copy.add_argument("out", metavar="OUT")
    a = p.parse_args(argv)
    if VERSION_RE.fullmatch(a.version) is None:
        print(f"repo-version.sh: {a.version} is not a release version", file=sys.stderr)
        return 2
    channels = channels_of(a.version)
    if a.cmd == "has":
        for f in (f for c in channels for f in files(a.version, c)):
            if not os.path.isfile(os.path.join(a.repo, f)):
                print(f"The repo does not have {f} yet.")
                return 1
        print(f"The repo already has irsync {a.version} for every architecture and DSM.")
        return 0
    os.makedirs(a.out, exist_ok=True)
    for f in files(a.version, channels[0]):
        if not os.path.isfile(os.path.join(a.repo, f)):
            print(f"repo-version.sh: missing {f}", file=sys.stderr)
            return 1
        shutil.copyfile(os.path.join(a.repo, f), os.path.join(a.out, os.path.basename(f)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
