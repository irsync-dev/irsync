#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Type-checks irsync for another platform, on a machine with no C compiler
for it.

  tools/typecheck-target.sh TARGET [cargo clippy arguments]
  tools/typecheck-target.sh x86_64-unknown-linux-gnu
  tools/typecheck-target.sh aarch64-apple-darwin -p irsync --all-targets --no-default-features

irsync has dependencies with C code, so `cargo check --target TARGET` stops
when the build scripts find no C compiler for TARGET. A check never links,
though: it only needs those build scripts to finish. This program hands them a
stand-in compiler and a stand-in archiver (tools/typecheck-stubs) that write
empty files, and an empty library in place of jemalloc, whose configure script
the stand-in cannot satisfy. Then it runs clippy with warnings as errors.

What it finds: code that does not compile or lint on TARGET, in the crate and
in every test. What it cannot do: build or run anything. A check that passes
here says nothing about behaviour; CI still has to run the tests.

The Rust target must be installed: rustup target add TARGET.

The results go into their own target directory (target/typecheck, or
TYPECHECK_TARGET_DIR), so the empty objects never mix with a real build.
"""
import os
import subprocess
import sys

STUBS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "typecheck-stubs")
USAGE = "usage: tools/typecheck-target.sh TARGET [cargo clippy arguments]"


def main(argv):
    if not argv:
        print(USAGE, file=sys.stderr)
        return 2
    if argv in (["-h"], ["--help"]):
        print(f"{USAGE}\n\n{__doc__.strip()}")
        return 0
    target, rest = argv[0], argv[1:]
    # Forward slashes: on Windows the stubs run under Git Bash's sh, and cargo
    # passes the setting on as it is.
    stubs = STUBS.replace(os.sep, "/")
    if " " in stubs:
        print("typecheck-target.sh: the checkout path holds a space, which the compiler "
              "setting cannot carry", file=sys.stderr)
        return 2
    # The cc crate reads CC_<target> and AR_<target>, with - written as _.
    # The compiler is named as a file, not as "sh cc.sh": the cc crate runs
    # its probe for the kind of compiler on the first word alone, and the
    # stub has to answer it (see cc.sh). A Windows cargo cannot start a .sh
    # file, so it gets cc.cmd, which runs cc.sh with sh.
    key = target.replace("-", "_")
    cc = f"{stubs}/cc.cmd" if os.name == "nt" else f"{stubs}/cc.sh"
    env = dict(os.environ, **{f"CC_{key}": cc, f"CXX_{key}": cc, f"AR_{key}": f"sh {stubs}/ar.sh"})
    env["CARGO_TARGET_DIR"] = os.environ.get("TYPECHECK_TARGET_DIR") or "target/typecheck"
    # jemalloc, the allocator of the musl builds, runs its own configure
    # script, which the stand-in compiler cannot satisfy. Its build script
    # takes a ready-made library instead, and a check never links it: an
    # empty file will do.
    stub_lib = os.path.join(os.path.abspath(env["CARGO_TARGET_DIR"]), "stubs", "libjemalloc.a")
    os.makedirs(os.path.dirname(stub_lib), exist_ok=True)
    open(stub_lib, "ab").close()
    env[f"{key.upper()}_JEMALLOC_OVERRIDE"] = stub_lib
    if not rest:
        rest = ["-p", "irsync", "-p", "irsync-proto", "--all-targets", "--all-features"]
    cmd = ["cargo", "clippy", "--locked", *rest, "--target", target, "--", "-D", "warnings"]
    try:
        return subprocess.run(cmd, env=env).returncode
    except FileNotFoundError:
        print("typecheck-target.sh: cargo not found", file=sys.stderr)
        return 127


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
