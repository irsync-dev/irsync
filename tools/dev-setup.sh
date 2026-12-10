#!/usr/bin/env bash
# Sets up a development machine for this repo.
#
# Usage: tools/dev-setup.sh [--check]
#
# Installs what it can without root: rustup itself, the toolchain from
# rust-toolchain.toml with rustfmt and clippy, the musl targets on Linux,
# the targets tools/ci.sh typecheck checks (tools/typecheck-targets),
# the nightly from fuzz/rust-toolchain.toml, the llvm-tools component, and
# cargo-nextest, cargo-deny, cargo-fuzz, cargo-llvm-cov, zizmor, dist,
# actionlint, shellcheck, mdbook, mdbook-d2, d2 and the pandoc that builds
# the text man pages. Those twelve are downloaded from their release pages and checked against
# SHA-256s kept here; cargo builds one of the crates only where it has no
# binary for the machine, or the hashes here are for another version than
# CI's (actionlint, shellcheck and d2 are not crates; where there is no
# binary, the script names what to install). They are held to the versions CI uses: another version
# is replaced. Points git at the repo's hooks. Checks the rest, which comes
# from the system package manager, and says which package to install (apt,
# brew, or pkg on FreeBSD). Safe to run again. With all of it in place,
# tools/ci.sh runs the CI checks here.
#
# On Windows, run it in Git Bash. There it checks only what the Windows
# jobs need: the MSVC build tools, Developer Mode and a short target
# directory instead of the Unix system tools, and no cargo-fuzz, nightly,
# cargo-llvm-cov or llvm-tools.
#
# --check changes nothing; it only reports. The exit status is 1 when
# something required is missing, else 0. Missing optional tools, and ones
# at another version than CI's, only warn.
set -euo pipefail
# With pipefail, never end a pipe in a reader that stops early (head -1,
# grep -q): the writer then dies of SIGPIPE and the pipe fails. Use
# sed -n 1p and grep >/dev/null, which read to the end.

# This is stage 1. It only makes sure there is a uv, at CI's version or
# newer, and then hands over to tools/dev-setup.py, run by that uv, which
# does every other check and install. uv runs the Python programs anyway
# (foo.py, started by foo.sh or foo.cmd, #389).

root=$(cd "$(dirname "$0")/.." && pwd -P)
check_only=false
case ${1:-} in
    "") ;;
    --check) check_only=true ;;
    # The comment block at the top, without its marks.
    -h | --help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    *) echo "usage: $0 [--check]" >&2; exit 2 ;;
esac

os=$(uname -s)
# Git Bash, MSYS2 and Cygwin name their Windows version, e.g.
# MINGW64_NT-10.0-26100; tools/ci.py does the same.
case $os in MINGW* | MSYS* | CYGWIN*) os=Windows ;; esac
# bad takes what is missing and, optionally, the command that installs it.
# The command gets a line of its own, easy to copy. tools/dev-setup.py
# prints the same way.
fix() { [ -z "$1" ] || printf '               %s\n' "$1"; }
bad() { printf '  missing  %s (required)\n' "$1"; fix "${2:-}"; }
step() { printf '%s\n' "$*"; }

# True if version $1 >= $2 (dotted numbers).
version_ge() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        n = split(a, x, "."); m = split(b, y, ".");
        for (i = 1; i <= (n > m ? n : m); i++) {
            if (x[i] + 0 > y[i] + 0) exit 0;
            if (x[i] + 0 < y[i] + 0) exit 1;
        }
        exit 0 }'
}

have() { command -v "$1" >/dev/null 2>&1; }

# rustup and cargo install into $CARGO_HOME/bin, ~/.cargo/bin by default;
# the downloaded tools, uv among them, go there too.
cargo_bin=${CARGO_HOME:-$HOME/.cargo}/bin
# A program's file name ends in .exe on Windows.
exe=""
[ "$os" != Windows ] || exe=.exe

# The first x.y.z in the first line a version command prints, or nothing.
tool_version() {
    { $1 2>/dev/null || true; } | first_version
}
first_version() {
    sed -n '1s/[^0-9]*\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\).*/\1/p'
}
# The same for a program in $cargo_bin, whatever PATH finds.
#   version_in_cargo_bin PROGRAM ARGUMENT...
version_in_cargo_bin() {
    local bin=$cargo_bin/$1
    shift
    { "$bin" "$@" 2>/dev/null || true; } | first_version
}

sha256_of() {
    # sha256 is FreeBSD's own; -q prints only the digest. sha256sum puts a
    # \ before the hash when the path has a \ in it, as a Windows path does.
    if have sha256sum; then
        sha256sum "$1"
    elif have shasum; then
        shasum -a 256 "$1"
    else
        sha256 -q "$1"
    fi | awk '{ sub(/^\\/, "", $1); print $1 }'
}

# The directory a download is unpacked in. It goes away when the script
# ends, also when it is stopped half way.
fetch_dir=""
trap '[ -z "$fetch_dir" ] || rm -rf "$fetch_dir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ps_path PATH: PATH as a quoted PowerShell string, in Windows form where
# cygpath can make one.
ps_path() {
    local p=$1
    if have cygpath; then p=$(cygpath -w "$p"); fi
    printf "'%s'" "$(printf '%s' "$p" | sed "s/'/''/g")"
}

# fetch_tool NAME VERSION PLAT URL SHA256 MEMBER
# Downloads URL, checks it against SHA256 and puts MEMBER (a path inside the
# archive, .tar.gz, .tar.xz or, for Windows, .zip) into $cargo_bin under its
# base name. A .zip is unpacked with unzip, or with PowerShell's
# Expand-Archive where there is no unzip: Git for Windows stopped shipping
# it (#572). Nothing
# else from the archive lands there. Says what it downloads, and why when
# it fails or refuses a download with another hash. tools/dev-setup.py has
# the same for the other tools.
# Returns 0 installed, 1 could not download or unpack, 2 refused.
fetch_tool() {
    local name=$1 version=$2 plat=$3 url=$4 want=$5 member=$6 d got hint="" rc=0 unpack=tar
    fetch_failed() { printf '  failed   %s download: %s\n' "$name" "$1"; }
    case $url in *.zip)
        unpack=unzip
        if ! have unzip; then
            if have pwsh; then unpack=pwsh; elif have powershell; then unpack=powershell; fi
        fi ;;
    esac
    if ! have curl || ! have $unpack; then
        fetch_failed "it needs curl and $unpack"
        return 1
    fi
    if ! have sha256sum && ! have shasum && ! have sha256; then
        fetch_failed "there is no sha256sum, shasum or sha256 to check it with"
        return 1
    fi
    fetch_dir=$(mktemp -d) || return 1
    d=$fetch_dir
    printf '  running  download %s %s (%s)\n' "$name" "$version" "$plat"
    if curl --proto '=https' --tlsv1.2 -fsSL -o "$d/archive" "$url"; then
        got=$(sha256_of "$d/archive")
        if [ "$got" != "$want" ]; then
            printf '  refused  %s download: SHA-256 is %s, expected %s\n' "$name" "$got" "$want"
            rc=2
        # tar finds out by itself whether it is gzip or xz.
        elif ! { mkdir -p "$d/x" "$cargo_bin" &&
            case $unpack in
                tar) tar -xf "$d/archive" -C "$d/x" "$member" ;;
                unzip) unzip -q "$d/archive" "$member" -d "$d/x" ;;
                # Expand-Archive takes only a name that ends in .zip.
                *) mv "$d/archive" "$d/archive.zip" &&
                    "$unpack" -NoProfile -NonInteractive -Command \
                    "\$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath $(ps_path "$d/archive.zip") -DestinationPath $(ps_path "$d/x")" ;;
            esac &&
            mv -f "$d/x/$member" "$cargo_bin/${member##*/}"; }; then
            # GNU tar runs xz as a program.
            case $url in *.tar.xz) have xz || hint="; is xz installed?" ;; esac
            fetch_failed "could not unpack it into $cargo_bin$hint"
            rc=1
        fi
    else
        fetch_failed "could not fetch $url"
        rc=1
    fi
    rm -rf "$d"
    fetch_dir=""
    return $rc
}

# uname -m, except on Windows: Git Bash is an x86_64 program on arm64
# Windows too, and uname names what it runs as, not the machine. The
# registry names the machine. tools/dev-setup.py does the same.
machine() {
    if [ "$os" = Windows ] && have reg; then
        case $(MSYS2_ARG_CONV_EXCL='*' reg query \
            'HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' \
            /v PROCESSOR_ARCHITECTURE 2>/dev/null) in
            *ARM64*) echo aarch64; return ;;
            *AMD64*) echo x86_64; return ;;
        esac
    fi
    uname -m
}

# The Rust target whose release binaries run here, or nothing. Linux takes
# the static musl builds, so the host's libc does not matter.
# tools/dev-setup.py has the same.
tool_target() {
    case $os:$(machine) in
        Linux:x86_64) echo x86_64-unknown-linux-musl ;;
        Linux:aarch64 | Linux:arm64) echo aarch64-unknown-linux-musl ;;
        Darwin:x86_64) echo x86_64-apple-darwin ;;
        Darwin:arm64) echo aarch64-apple-darwin ;;
        FreeBSD:amd64 | FreeBSD:x86_64) echo x86_64-unknown-freebsd ;;
        Windows:x86_64) echo x86_64-pc-windows-msvc ;;
        Windows:aarch64 | Windows:arm64) echo aarch64-pc-windows-msvc ;;
    esac
}

# uv runs the Python programs (foo.py, started by foo.sh or foo.cmd, #389)
# and fetches the Python they pin. tools/ci.sh check stops without it, and
# so does this script: tools/dev-setup.py does the rest. Any uv at CI's
# version (uv@VERSION in ci.yml) or newer will do. An older or missing one
# is replaced by the release binary, checked against the hash below and put
# next to the cargo tools; uv has none for FreeBSD, which gets the package's
# hint. It is never compiled. Windows gets the .zip, with uv.exe at the top,
# which unzip or PowerShell unpacks. To move to a new version, change it
# in ci.yml and here, and take the hashes from the .sha256 file next to each
# archive on the release page; tools/tests/test_dev_setup.py holds the two together.
uv_pin=$(sed -n 's/.*[ ,:]uv@\([0-9.]*\).*/\1/p' "$root/.github/workflows/ci.yml" | sed -n 1p)
uv_hashes_for=0.13.8
uv_sha256() {
    case $1 in
        x86_64-unknown-linux-musl) echo 61fb26dabc4f0cf1d050fc6c67d40e43e4fae2994af21ebc1e050b233bf2b5ed ;;
        aarch64-unknown-linux-musl) echo 0c6f8593fcf1eadfc60e663b685c408267559d7c5d61c689bbb9f3a7e369ba32 ;;
        x86_64-apple-darwin) echo a04c2ffeac28b2003a2c13caf538ab425fcd7def3e4a41571f4a8fb370a66af3 ;;
        aarch64-apple-darwin) echo 6b71028a6b904f2ae3340ef52e595512de807d06c0a20eaef2f692581b246558 ;;
        x86_64-pc-windows-msvc) echo 529e78a9cec6cd7e3e014f7ecd8bda0c113969d4ed0f2efeedb85c30943325b8 ;;
        aarch64-pc-windows-msvc) echo 59e6d919bed1f72035e622a7c930058f08a8931c4c78ceaf9f56e7fb74dd2c48 ;;
    esac
}
uv_for="for the Python programs (tools/*.py)"
# The heading for what this stage prints; printed once, and only when
# there is something to say: a download, or a uv missing.
uv_step="uv (it runs tools/dev-setup.py, which does the rest)"
uv_ok() { [ -n "$1" ] && version_ge "$1" "$uv_pin"; }
uv_v=$(tool_version "uv --version")
uv_fetched=false
if ! uv_ok "$uv_v" && ! $check_only; then
    if uv_ok "$(version_in_cargo_bin "uv$exe" --version)"; then
        uv_fetched=true
    else
        uv_target=$(tool_target)
        uv_want=""
        if [ -n "$uv_target" ] && [ "$uv_hashes_for" = "$uv_pin" ]; then
            uv_want=$(uv_sha256 "$uv_target")
        fi
        if [ -n "$uv_want" ]; then
            step "$uv_step"
            uv_step=""
            uv_archive=uv-$uv_target.tar.gz uv_member=uv-$uv_target/uv
            if [ "$os" = Windows ]; then
                uv_archive=uv-$uv_target.zip uv_member=uv.exe
            fi
            if fetch_tool uv "$uv_pin" "$uv_target" \
                "https://github.com/astral-sh/uv/releases/download/$uv_pin/$uv_archive" \
                "$uv_want" "$uv_member"; then
                uv_fetched=true
            fi
        fi
    fi
    uv_v=$(tool_version "uv --version")
fi

# The uv to run the rest with: the one on PATH, else the one in $cargo_bin.
# tools/dev-setup.py says in its uv line when PATH does not lead to it.
if uv_ok "$uv_v"; then
    uv=uv
elif $uv_fetched; then
    uv=$cargo_bin/uv$exe
else
    [ -z "$uv_step" ] || step "$uv_step"
    if [ "$os" = FreeBSD ]; then
        bad "uv $uv_pin or newer${uv_v:+, have $uv_v}, $uv_for" "sudo pkg install uv"
    elif [ "$os" = Windows ] && [ -z "$uv_v" ]; then
        bad "uv $uv_pin or newer, $uv_for" "winget install astral-sh.uv"
    elif [ -n "$uv_v" ]; then
        bad "uv $uv_pin or newer, have $uv_v, $uv_for" "uv self update, or tools/dev-setup.sh"
    else
        bad "uv $uv_pin or newer, $uv_for" "tools/dev-setup.sh"
    fi
    echo "The other checks need uv; see above."
    exit 1
fi

# uv has no Python of its own to fetch for FreeBSD: there the Python the
# programs pin (requires-python in tools/dev-setup.py) comes from pkg.
if [ "$os" = FreeBSD ]; then
    py_pin=$(sed -n 's/^# requires-python = "==\([0-9]*\.[0-9]*\)\.\*"$/\1/p' "$root/tools/dev-setup.py")
    if ! have "python$py_pin"; then
        bad "Python $py_pin, which uv runs tools/dev-setup.py with" "sudo pkg install python$(echo "$py_pin" | tr -d .)"
        echo "The other checks need it; see above."
        exit 1
    fi
fi

# Hand over, with the same option. DEV_SETUP_UV_FETCHED tells the core
# whether uv is in $cargo_bin, for its uv line.
export DEV_SETUP_UV_FETCHED=$uv_fetched
if $check_only; then
    exec "$uv" run --quiet --script "$root/tools/dev-setup.py" --check
else
    exec "$uv" run --quiet --script "$root/tools/dev-setup.py"
fi
