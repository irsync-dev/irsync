#!/bin/sh
# Builds irsync's tarball on FreeBSD, for the workflow. FreeBSD is Tier 3
# (docs/adr/ADR-0043-target-tiers.md): built, not tested (#696), but for the
# three tests on a FAT32 volume, which the VM makes (#1304).
#
# .github/workflows/freebsd.yml runs this from the checkout, in one of two
# ways. After a passing run of either, the tarball and its .sha256 are in
# freebsd-out/ in the directory it was started from.
#
# - In GitHub's VM: with no arguments, as root (the VM action runs
#   everything as root). It installs the packages, makes an ordinary user
#   and runs itself again as that user. As that user it installs Rust and
#   builds, as a developer would.
# - On a dedicated runner (ADR-0066-dedicated-runners): with --here, as the
#   runner's own user. It only checks that the packages are there, then
#   builds in the checkout. Nothing runs as root, so a run that dies
#   halfway leaves no file the next job cannot delete (#1137).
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

# bash: tools/ci.sh. git: the build bakes in the commit. uv: the Python
# programs (tools/*.py). python315: the Python they pin (`requires-python`
# in them), which uv cannot download on FreeBSD; move it with the pin.
# hs-pandoc: the man pages (mandoc, which checks them, is part of FreeBSD).
# If the build asks for another package, add it here, and have it installed
# on the dedicated runners too: they are set up outside this repository.
packages="bash curl git hs-pandoc python315 rustup-init uv"

# Puts what the build in $work left into $start, where the workflow reads it:
# the measurements and the exit code $code in freebsd-monitor/, and after a
# passing build the tarball in freebsd-out/. The VM action copies nothing back
# after a failure, so this ends the script well either way, and the workflow
# reads the exit code from the file.
hand_over() {
    mkdir -p "$start/freebsd-monitor"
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
}

# The run and the runner, which tools/ci-monitor.py writes into machine.json
# so a measurement can be tied to its job (#1357). The workflow's envs passes
# the same names into the VM. Prints those that are set as NAME='value' words
# for the user's shell, a quote in a value made safe.
monitor_names="GITHUB_WORKFLOW GITHUB_JOB GITHUB_RUN_ID GITHUB_RUN_ATTEMPT GITHUB_SHA GITHUB_REF RUNNER_NAME"
run_and_runner() {
    for name in $monitor_names; do
        eval "value=\${$name:-}"
        if [ -n "$value" ]; then
            printf " %s='%s'" "$name" "$(printf '%s' "$value" | sed "s/'/'\\\\''/g")"
        fi
    done
}

case "${1:-}" in
    '') ;;
    --here)
        if [ "$(id -u)" -eq 0 ]; then
            echo "freebsd-vm.sh: --here builds as the current user; do not run it as root" >&2
            exit 1
        fi
        missing=
        for p in $packages; do
            pkg info -e "$p" || missing="$missing $p"
        done
        if [ -n "$missing" ]; then
            echo "::error::These FreeBSD packages are not installed on this runner:$missing. Its administrator has to install them."
            exit 1
        fi
        start=$(pwd)
        work=$start
        code=0
        env CI=true RUST_BACKTRACE=1 CARGO_TERM_COLOR=always \
            IRSYNC_CI_MONITOR_DIR="$work/target/ci-monitor" "$0" || code=$?
        hand_over
        ;;
    *) echo "usage: freebsd-vm.sh [--here]" >&2; exit 2 ;;
esac

if [ "$(id -u)" -eq 0 ]; then
    start=$(pwd)

    # shellcheck disable=SC2086 # one word per package
    pkg install -y $packages

    # Lets the ordinary user mount a folder read-only with nullfs. The build
    # does not need it; it is for running the tests here by hand, where one
    # reads a redb manifest on a read-only mount (crates/fileset/tests/cli.rs).
    kldload -n nullfs
    sysctl vfs.usermount=1

    if ! pw usershow "$user" >/dev/null 2>&1; then
        pw useradd "$user" -m
    fi

    # A FAT32 volume for the tests of what FreeBSD's msdosfs driver answers
    # (crates/irsync-platform/src/dir_tests/fat.rs, #1304): no other system
    # can show that. Only here, where the script is root: on a dedicated
    # runner there is no volume and those tests do not run. FreeBSD's kernel
    # has no exFAT driver, so there is no exFAT volume. The image is small,
    # so one sector per cluster gives it the clusters FAT32 needs.
    fat=/home/$user/irfat32
    truncate -s 100M "$fat.img"
    md=$(mdconfig -a -t vnode -f "$fat.img")
    newfs_msdos -F 32 -c 1 "/dev/$md"
    mkdir -p "$fat"
    mount_msdosfs -u "$(id -u "$user")" -g "$(id -g "$user")" "/dev/$md" "$fat"
    mkdir "$fat/tests"

    # Build on the VM's own disk, outside the folder the VM action syncs:
    # it would copy gigabytes of target/ back to the runner.
    rm -rf "$work"
    cp -R "$start" "$work"
    chown -R "$user" "$work"

    # `su -l` starts with an empty environment, so set what the build needs,
    # and what the monitor records of the run.
    code=0
    su -l "$user" -c "cd '$work' && export IRSYNC_CI_MONITOR='${IRSYNC_CI_MONITOR:-}' IRSYNC_CI_MONITOR_DIR='$work/target/ci-monitor' IRSYNC_TEST_FAT32='$fat/tests'$(run_and_runner) && env CI=true RUST_BACKTRACE=1 CARGO_TERM_COLOR=always .github/scripts/freebsd-vm.sh" || code=$?
    hand_over
fi

# From here on: the ordinary user, in the VM in its own copy of the checkout.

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
# in the checkout: without it the build makes its own, which needs
# mdbook, d2 and vl-convert, and FreeBSD has no vl-convert.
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
