#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Remake the test keys, one Ed25519 (test.pub) and one post-quantum
(test-pq.pub), the fake installers and their signatures, .minisig and
.minisig2, for site/tools/test_install.py and test_install_ps1.py. Needs
minisign 2, told -E for an Ed25519 key.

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
    for f in ["test.key", "test.pub", "test-pq.key", "test-pq.pub", *INSTALLERS,
              *glob.glob(os.path.join(HERE, "*.minisig")),
              *glob.glob(os.path.join(HERE, "*.minisig2"))]:
        try:
            os.remove(os.path.join(HERE, f))
        except FileNotFoundError:
            pass
    run = lambda *args: subprocess.run(["minisign", *args], cwd=HERE, check=True)
    try:
        run("-G", "-E", "-W", "-f", "-p", "test.pub", "-s", "test.key")
        # Without -E: the post-quantum kind, for the .minisig2 signatures.
        run("-G", "-W", "-f", "-p", "test-pq.pub", "-s", "test-pq.key")
        for installer, text in INSTALLERS.items():
            with open(os.path.join(HERE, installer), "w", newline="\n") as f:
                f.write(text)
            sign = ["-S", "-s", "test.key", "-m", installer]
            run(*sign, "-x", installer + ".minisig", "-t", "irsync v9.9.9")
            run(*sign, "-x", installer + ".v9.9.8.minisig", "-t", "irsync v9.9.8")
            # A release from before the post-quantum signatures.
            run(*sign, "-x", installer + ".v0.1.0-beta.12.minisig", "-t", "irsync v0.1.0-beta.12")
            sign_pq = ["-S", "-s", "test-pq.key", "-m", installer]
            run(*sign_pq, "-x", installer + ".minisig2", "-t", "irsync v9.9.9")
            run(*sign_pq, "-x", installer + ".v9.9.8.minisig2", "-t", "irsync v9.9.8")
            # Legacy (not prehashed): must be refused.
            run("-S", "-l", "-s", "test.key", "-m", installer,
                "-x", installer + ".legacy.minisig", "-t", "irsync v9.9.9")
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"regen.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
