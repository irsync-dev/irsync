#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Ask the packages repo about one version of irsync.

  repo-version.sh has REPO VERSION
  repo-version.sh copy REPO VERSION OUT

"has" exits 0 if the repo already holds VERSION as .deb and .rpm for both
architectures, and 1 if any of the four files is missing. The packages
workflow then skips the build and the repo update, so a re-run for a version
that is already published changes nothing.

"copy" copies those four files from the repo to OUT, for attaching to the
GitHub Release. The .rpm files in the repo are signed.
"""
import argparse
import os
import shutil
import sys


def files(version):
    """The four files, relative to the repo."""
    return [f"apt/pool/main/i/irsync/irsync_{version}_amd64.deb",
            f"apt/pool/main/i/irsync/irsync_{version}_arm64.deb",
            f"rpm/x86_64/irsync-{version}-1.x86_64.rpm",
            f"rpm/aarch64/irsync-{version}-1.aarch64.rpm"]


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
    if a.cmd == "has":
        for f in files(a.version):
            if not os.path.isfile(os.path.join(a.repo, f)):
                print(f"The repo does not have {f} yet.")
                return 1
        print(f"The repo already has irsync {a.version} for every architecture.")
        return 0
    os.makedirs(a.out, exist_ok=True)
    for f in files(a.version):
        if not os.path.isfile(os.path.join(a.repo, f)):
            print(f"repo-version.sh: missing {f}", file=sys.stderr)
            return 1
        shutil.copyfile(os.path.join(a.repo, f), os.path.join(a.out, os.path.basename(f)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
