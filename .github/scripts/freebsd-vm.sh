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

    if ! pw usershow "$user" >/dev/null 2>&1; then
        pw useradd "$user" -m
    fi

    # Build on the VM's own disk, outside the folder the VM action syncs:
    # it would copy gigabytes of target/ back to the runner.
    rm -rf "$work"
    cp -R "$start" "$work"
    chown -R "$user" "$work"

    # `su -l` starts with an empty environment, so set what the build needs.
    su -l "$user" -c "cd '$work' && env CI=true RUST_BACKTRACE=1 CARGO_TERM_COLOR=always .github/scripts/freebsd-vm.sh"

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

# Temporary (#1066): the sealed-manifest tests and a two-process trial, not the build.
cargo build -q -p fileset --all-features
cargo test -q -p fileset --all-features --no-fail-fast 2>&1 | grep -E "test result|FAILED|panicked|^---- |^failures" || true
ROUNDS=40 .github/scripts/seal-probe.sh
exit 1
