#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Compare a finished irsync-stress root's destination tree with the source
manifest on every field fileset records (--paranoid: also uid, gid, nlink,
xattr), which the harness's own per-iteration check leaves out. For
breadth.sh's CHECK hook, or by hand on any run root.

BIN names the directory holding fileset [target/release]. The exit is
fileset's.
"""
import argparse
import os
import subprocess
import sys

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))


def main(argv):
    p = argparse.ArgumentParser(prog="paranoid-check.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("root", metavar="ROOT", help="an irsync-stress run root")
    root = p.parse_args(argv).root
    bin_dir = os.environ.get("BIN") or os.path.join(REPO, "target", "release")
    fileset = os.path.join(bin_dir, "fileset" + (".exe" if os.name == "nt" else ""))
    try:
        return subprocess.run([fileset, "check", "-q", "--paranoid",
                               "--manifest", os.path.join(root, "SRC", "data", ".fileset.sqlite"),
                               os.path.join(root, "DST", "data")]).returncode
    except OSError as e:
        print(f"paranoid-check.sh: {e}", file=sys.stderr)
        return 127


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
