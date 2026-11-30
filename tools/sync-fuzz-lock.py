#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Keeps fuzz/Cargo.lock in step with Cargo.lock.

fuzz/ is a project of its own with its own lock file, but it builds the
workspace's crates, so it should build them with the same dependencies. Run
this after any change to Cargo.lock.

With no argument it writes fuzz/Cargo.lock again: it starts from a copy of
Cargo.lock and lets cargo drop what the fuzz targets do not use and add what
only they use (libfuzzer-sys and what it needs). cargo keeps every version the
copy names, so the shared crates end up the same. The crates only the fuzz
targets use move to their newest version.

With --check it changes nothing and fails if
  - fuzz/Cargo.lock does not fit fuzz/Cargo.toml and the workspace's crates
    (cargo would have to rewrite it), or
  - a crate in both lock files has a version or a source in fuzz/Cargo.lock
    that Cargo.lock does not have.
It needs no nightly: it runs with the workspace's own Rust.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tomllib

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
METADATA = ["cargo", "metadata", "--format-version", "1", "--manifest-path", "fuzz/Cargo.toml"]


def packages(path):
    """(name, version, source) for each package in a lock file. A crate from
    this repository has no source."""
    with open(path, "rb") as f:
        lock = tomllib.load(f)
    return [(p.get("name", ""), p.get("version", ""), p.get("source", ""))
            for p in lock.get("package", [])]


def differing():
    """The packages of fuzz/Cargo.lock that Cargo.lock has under the same
    name, but not at that version from that source."""
    main = packages("Cargo.lock")
    names, seen = {p[0] for p in main}, set(main)
    return [f"  {n} {v}" for n, v, s in packages("fuzz/Cargo.lock")
            if n in names and (n, v, s) not in seen]


def main(argv):
    p = argparse.ArgumentParser(prog="tools/sync-fuzz-lock.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--check", action="store_true", help="change nothing; fail if out of step")
    check = p.parse_args(argv).check

    # From the top, so that cargo uses the Rust in rust-toolchain.toml there
    # and not the nightly in fuzz/rust-toolchain.toml.
    os.chdir(ROOT)
    if not check:
        shutil.copyfile("Cargo.lock", "fuzz/Cargo.lock")
        if subprocess.run(METADATA, stdout=subprocess.DEVNULL).returncode:
            return 1
    r = subprocess.run(METADATA[:2] + ["--locked"] + METADATA[2:], stdout=subprocess.DEVNULL)
    if r.returncode:
        print("sync-fuzz-lock.sh: fuzz/Cargo.lock is out of date; run tools/sync-fuzz-lock.sh "
              "and commit the result", file=sys.stderr)
        return 1
    diff = differing()
    if diff:
        print("sync-fuzz-lock.sh: fuzz/Cargo.lock has these crates at a version or from a "
              "source that Cargo.lock does not have:", file=sys.stderr)
        print("\n".join(diff), file=sys.stderr)
        if check:
            print("run tools/sync-fuzz-lock.sh and commit the result", file=sys.stderr)
        else:
            print("fuzz/Cargo.toml probably asks for something the workspace does not: compare "
                  "its [dependencies] and [patch] with Cargo.toml", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
