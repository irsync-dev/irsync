#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Remake the test key, the fake installer and its signatures for
site/tools/test_install.py. Needs minisign 0.10 or newer.

Test key only: no password, and the secret key is public. It is not a
release key. The key and the signatures all change.
"""
import argparse
import glob
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
INSTALLER = "irsync-installer.sh"


def main(argv):
    p = argparse.ArgumentParser(prog="regen.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.parse_args(argv)
    for f in ["test.key", "test.pub", INSTALLER, *glob.glob(os.path.join(HERE, "*.minisig"))]:
        try:
            os.remove(os.path.join(HERE, f))
        except FileNotFoundError:
            pass
    run = lambda *args: subprocess.run(["minisign", *args], cwd=HERE, check=True)
    try:
        run("-G", "-W", "-f", "-p", "test.pub", "-s", "test.key")
        with open(os.path.join(HERE, INSTALLER), "w", newline="\n") as f:
            f.write('#!/bin/sh\necho "fake installer ran: $*"\n')
        sign = ["-S", "-s", "test.key", "-m", INSTALLER]
        run(*sign, "-x", INSTALLER + ".minisig", "-t", "irsync v9.9.9")
        run(*sign, "-x", INSTALLER + ".v9.9.8.minisig", "-t", "irsync v9.9.8")
        # Legacy (not prehashed): must be refused.
        run("-S", "-l", "-s", "test.key", "-m", INSTALLER,
            "-x", INSTALLER + ".legacy.minisig", "-t", "irsync v9.9.9")
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"regen.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
