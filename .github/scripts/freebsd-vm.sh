#!/bin/sh
# Builds irsync's tarball inside a FreeBSD VM. FreeBSD is Tier 3
# (docs/adr/ADR-0043-target-tiers.md): built, not tested (#696).
#
# .github/workflows/freebsd.yml runs this, with no arguments, from the
# checkout, as root (the VM action runs everything as root). After a
# passing run the tarball and its .sha256 are in freebsd-out/ in the
# directory it was started from.
#
# It has two halves. As root it installs the packages, makes an ordinary
# user and runs itself again as that user. As that user it installs Rust
# and builds, as a developer would.
#
# On a FreeBSD machine of your own you don't need this script: install the
# packages below and Rust, then run `tools/ci.sh freebsd-build`.
set -eu

user=ci
work=/home/$user/irsync
# The target of this machine's CPU, as tools/ci.py's FREEBSD_TARGETS.
case "$(uname -m)" in
    amd64) target=x86_64-unknown-freebsd ;;
    arm64) target=aarch64-unknown-freebsd ;;
    *) echo "freebsd-vm.sh: no irsync target for $(uname -m)" >&2; exit 1 ;;
esac
tarball=irsync-$target.tar.xz

if [ "$(id -u)" -eq 0 ]; then
    start=$(pwd)

    # bash: tools/ci.sh. git: the build bakes in the commit. uv: the Python
    # programs (tools/*.py). python315: the Python they pin
    # (`requires-python` in them), which uv cannot download on FreeBSD; move
    # it with the pin. hs-pandoc: the man pages (mandoc, which checks them,
    # is part of FreeBSD). If the build asks for another package, add it
    # here.
    pkg install -y bash curl git hs-pandoc python315 rustup-init uv

    # Lets the ordinary user mount a folder read-only with nullfs. The build
    # does not need it; it is for running the tests here by hand, where one
    # reads a redb manifest on a read-only mount (crates/fileset/tests/cli.rs).
    kldload -n nullfs
    sysctl vfs.usermount=1

    if ! pw usershow "$user" >/dev/null 2>&1; then
        pw useradd "$user" -m
    fi

    # Build on the VM's own disk, outside the folder the VM action syncs:
    # it would copy gigabytes of target/ back to the runner.
    rm -rf "$work"
    cp -R "$start" "$work"
    chown -R "$user" "$work"

    # `su -l` starts with an empty environment, so set what the build needs.
    # The VM action copies nothing back after a failure, so this script ends
    # well either way: the exit code goes into freebsd-monitor/, beside what
    # tools/ci.sh recorded of the build, and the workflow reads it there.
    mkdir -p "$start/freebsd-monitor"
    code=0
    su -l "$user" -c "cd '$work' && export IRSYNC_CI_MONITOR='${IRSYNC_CI_MONITOR:-}' IRSYNC_CI_MONITOR_DIR='$work/target/ci-monitor' && env CI=true RUST_BACKTRACE=1 CARGO_TERM_COLOR=always .github/scripts/freebsd-vm.sh" || code=$?
    if [ -d "$work/target/ci-monitor" ]; then
        cp "$work/target/ci-monitor/"* "$start/freebsd-monitor/" || true
    fi
    echo "$code" > "$start/freebsd-monitor/exit-code"
    if [ "$code" -ne 0 ]; then
        echo "freebsd-vm.sh: the build failed with exit code $code"
        exit 0
    fi

    mkdir -p "$start/freebsd-out"
    cp "$work/target/distrib/$tarball" "$work/target/distrib/$tarball.sha256" "$start/freebsd-out/"
    echo "freebsd-vm.sh: the tarball is in freebsd-out/"
    exit 0
fi

# From here on: the ordinary user, in its own copy of the checkout.

uname -a

# rustup, then the Rust version in rust-toolchain.toml: the one every other
# platform is built with.
rustup-init -y --default-toolchain none --no-modify-path
PATH="$HOME/.cargo/bin:$PATH"
export PATH
# Named here: a bare `rustup toolchain install` reads rust-toolchain.toml
# only from rustup 1.28 on.
channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
if [ -z "$channel" ]; then
    echo "freebsd-vm.sh: no channel found in rust-toolchain.toml" >&2
    exit 1
fi
rustup toolchain install "$channel" --profile minimal
rustc --version
uv --version

# The offline book, built on Linux by the workflow (ADR-0051), which put it
# in the checkout: without it the build makes its own, which needs mdbook
# and d2.
if [ -d freebsd-book/unix ]; then
    IRSYNC_BOOK_DIR=$(pwd)/freebsd-book/unix
    export IRSYNC_BOOK_DIR
fi

# Temp files in a folder of this user's own. The build does not need it; it
# is for running the tests here by hand. On FreeBSD a new file takes its
# folder's group, and /tmp belongs to wheel, which this user is not in:
# tests that set a file's group or its setgid bit would fail there (#1109).
mkdir -p "$HOME/tmp"
TMPDIR=$HOME/tmp
export TMPDIR

tools/ci.sh freebsd-build
