#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Open an irsync protocol capture in stock Wireshark, nothing configured
permanently: it decodes the capture's records with the .proto files in
crates/irsync-proto/proto/. See tools/wireshark/README.md.
"""
import argparse
import os
import shutil
import subprocess
import sys

PROTO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..",
                                     "crates", "irsync-proto", "proto"))


def main(argv):
    p = argparse.ArgumentParser(prog="open-capture.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("capture", metavar="FILE.pcapng", help="a capture irsync wrote")
    capture = p.parse_args(argv).capture
    wireshark = shutil.which("wireshark")
    if wireshark is None:
        print("open-capture.sh: wireshark is not on PATH", file=sys.stderr)
        return 127
    # Forward slashes: Wireshark takes them on Windows too, and a backslash
    # would need escaping in the setting.
    proto = PROTO.replace(os.sep, "/")
    return subprocess.run([wireshark,
                           "-o", "protobuf.default_type:irsync.capture.v1.Record",
                           "-o", f'uat:protobuf_search_paths:"{proto}","TRUE"',
                           capture]).returncode


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
