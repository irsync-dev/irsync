#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Write a release's irsync-installer.sh: fill irsync-installer.sh.in with the
version, the download URL and the three tarballs' SHA-256 checksums.

DISTRIB_DIR holds dist's irsync-<target>.tar.xz.sha256 files. The version
comes from packaging/dist/dist.toml.

dist runs this as an extra-artifacts build. Any error leaves no OUT_FILE, so
the release cannot carry a broken installer, whichever way dist treats our
exit status: a stale OUT_FILE is removed first, and the new one is renamed
into place as the last step. The installer itself stays plain /bin/sh.
"""
import argparse
import os
import re
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
TEMPLATE = os.path.join(HERE, "irsync-installer.sh.in")
DIST_TOML = os.path.join(HERE, "..", "dist", "dist.toml")
# Placeholder, target.
TARGETS = [("SHA256_AARCH64_APPLE_DARWIN", "aarch64-apple-darwin"),
           ("SHA256_AARCH64_UNKNOWN_LINUX_MUSL", "aarch64-unknown-linux-musl"),
           ("SHA256_X86_64_UNKNOWN_LINUX_MUSL", "x86_64-unknown-linux-musl")]


class Fail(Exception):
    pass


def checksum(distrib, target):
    """The first field of DISTRIB_DIR/irsync-TARGET.tar.xz.sha256, which must be
    64 lowercase hex digits."""
    path = os.path.join(distrib, f"irsync-{target}.tar.xz.sha256")
    if not os.path.isfile(path):
        raise Fail(f"missing {path}")
    with open(path, encoding="utf-8", errors="replace") as f:
        words = f.readline().split()
    if not words or not re.fullmatch(r"[0-9a-f]{64}", words[0]):
        raise Fail(f"no SHA-256 in {path}")
    return words[0]


def build(distrib, out):
    with open(DIST_TOML, "rb") as f:
        version = str(tomllib.load(f).get("package", {}).get("version", ""))
    if not re.fullmatch(r"[0-9A-Za-z.+-]+", version):
        raise Fail(f"no usable version in {DIST_TOML}: '{version}'")
    values = {"VERSION": version,
              "BASE_URL": f"https://github.com/irsync-dev/irsync/releases/download/v{version}"}
    for placeholder, target in TARGETS:
        values[placeholder] = checksum(distrib, target)
    with open(TEMPLATE, encoding="utf-8") as f:
        text = f.read()
    for key, value in values.items():
        text = text.replace(f"@{key}@", value)
    left = sorted(set(re.findall(r"@[A-Z0-9_]+@", text)))
    if left:
        raise Fail(f"placeholders left unfilled in {TEMPLATE}: {' '.join(left)}")
    fd, tmp = tempfile.mkstemp(prefix=os.path.basename(out) + ".",
                               dir=os.path.dirname(os.path.abspath(out)))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        if subprocess.run(["sh", "-n", tmp]).returncode:
            raise Fail("the generated installer is not valid sh")
        os.chmod(tmp, 0o755)
        os.replace(tmp, out)
    except BaseException:
        os.unlink(tmp)
        raise


def main(argv):
    p = argparse.ArgumentParser(prog="build-installer.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("distrib", metavar="DISTRIB_DIR")
    p.add_argument("out", metavar="OUT_FILE")
    a = p.parse_args(argv)
    try:
        os.remove(a.out)
    except FileNotFoundError:
        pass
    try:
        build(a.distrib, a.out)
    except (Fail, OSError, tomllib.TOMLDecodeError) as e:
        print(f"build-installer: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
