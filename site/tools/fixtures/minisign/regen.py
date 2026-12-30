#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Remake the test key, the fake installers and their signatures for
site/tools/test_install.py and test_install_ps1.py. Needs minisign 2, told
-E for an Ed25519 key.

Test key only: no password, and the secret key is public. It is not a
release key. The key and the signatures all change.
"""
import argparse
import glob
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
# Each fake installer and its text.
INSTALLERS = {
    "irsync-installer.sh": '#!/bin/sh\necho "fake installer ran: $*"\n',
    "irsync-installer.ps1": ("param([switch]$NoModifyPath, [switch]$Uninstall)\n"
                             'Write-Output "fake installer ran: NoModifyPath=$NoModifyPath '
                             'Uninstall=$Uninstall"\n'),
}


def main(argv):
    p = argparse.ArgumentParser(prog="regen.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.parse_args(argv)
    for f in ["test.key", "test.pub", *INSTALLERS, *glob.glob(os.path.join(HERE, "*.minisig"))]:
        try:
            os.remove(os.path.join(HERE, f))
        except FileNotFoundError:
            pass
    run = lambda *args: subprocess.run(["minisign", *args], cwd=HERE, check=True)
    try:
        run("-G", "-E", "-W", "-f", "-p", "test.pub", "-s", "test.key")
        for installer, text in INSTALLERS.items():
            with open(os.path.join(HERE, installer), "w", newline="\n") as f:
                f.write(text)
            sign = ["-S", "-s", "test.key", "-m", installer]
            run(*sign, "-x", installer + ".minisig", "-t", "irsync v9.9.9")
            run(*sign, "-x", installer + ".v9.9.8.minisig", "-t", "irsync v9.9.8")
            # Legacy (not prehashed): must be refused.
            run("-S", "-l", "-s", "test.key", "-m", installer,
                "-x", installer + ".legacy.minisig", "-t", "irsync v9.9.9")
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"regen.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
