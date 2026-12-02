#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""paranoid-check.sh, then check that no irsync staging file (.irsync.*.part)
is left in either tree of a finished irsync-stress root. For breadth.sh's
CHECK hook, or by hand on any run root. The exit is 1 when either check
fails.
"""
import argparse
import fnmatch
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def leftovers(root):
    """The .irsync.*.part entries below the two trees, DST's first."""
    found = []
    for tree in (os.path.join(root, "DST", "data"), os.path.join(root, "SRC", "data")):
        for path, dirs, files in os.walk(tree):
            found += [os.path.join(path, n) for n in sorted(dirs + files)
                      if fnmatch.fnmatchcase(n, ".irsync.*.part")]
    return found


def main(argv):
    p = argparse.ArgumentParser(prog="clean-check.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("root", metavar="ROOT", help="an irsync-stress run root")
    root = p.parse_args(argv).root
    paranoid = [sys.executable, os.path.join(HERE, "paranoid-check.py"), root]
    if subprocess.run(paranoid).returncode != 0:
        return 1
    left = leftovers(root)
    if left:
        print("\n".join(left))
        print(f"leftover .part files: {len(left)}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
