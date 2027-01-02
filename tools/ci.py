#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Runs the CI checks, on GitHub and on your machine.

usage: tools/ci.sh [JOB...]
       tools/ci.sh quick [--base REF]

.github/workflows/ci.yml runs this script, one job per name below, so a
local run and CI run the same commands.

  check          formatting, the dev-setup and man page tests, clippy
                 with and without OpenTelemetry, every test including
                 the slow ones, the doc tests, and the check that the
                 flags the book shows exist. On GitHub it leaves the
                 clippy with all features to typecheck, and of the
                 Linux jobs only the x86_64 one runs the dev-setup and
                 man page tests and cargo package. On Windows (Git Bash)
                 it runs formatting, one clippy run, the tests and doc
                 tests (the harnesses' end-to-end tests need Unix still,
                 and skip there), then a smoke run of filegen,
                 fileset and irsync together. It needs only
                 cargo-nextest; the Python tests and the fuzz target
                 formatting are left out; the fuzz lock check runs, but
                 not on GitHub, where Linux checks it. On GitHub it
                 leaves clippy to typecheck and the workflow rule tests
                 to script-tests. With no job,
                 only check runs on Windows.
  deny           the dependency check (cargo deny, see deny.toml), for
                 the platforms irsync is built for
  deny-license-check
                 the license check for every platform's dependencies
                 (deny-license-check.toml); on GitHub it blocks a
                 release, not a pull request
  workflows      the workflow rule tests, actionlint and zizmor
  script-tests   only the tests of workflows, which check runs on macOS and
                 Windows; CI runs them beside check on Windows; only when
                 named
  shell-scripts  shellcheck on every shell script in the repository
  release-build  the release build for this machine's Linux musl target,
                 dist's global build, and our installer run on the result;
                 on Windows, the zip for this machine's Windows target
  freebsd-build  the FreeBSD tarball; FreeBSD x86_64 and arm64 only. When
                 IRSYNC_TEST_FAT32 names a folder on a FAT32 volume, first
                 the platform crate's tests on it; always its tests of
                 the UDP sockets
  freebsd-cross  the arm64 FreeBSD tarball, cross-built on Linux with clang
                 and lld against FreeBSD's own base system; its binary
                 never runs here; only when named
  fuzz-build     builds the fuzz targets in fuzz/ and runs each on its
                 seeds (fuzz_seeds), with the nightly in
                 fuzz/rust-toolchain.toml
  fuzz           runs each fuzz target for FUZZ_SECONDS; only when named
  miri           the tests of the crates in MIRI_PACKAGES under Miri, which
                 catches undefined behaviour, with the nightly in
                 fuzz/rust-toolchain.toml; slow, so only when named
  typecheck      clippy for every platform in tools/typecheck-targets, from
                 this machine (tools/typecheck-target.sh): finds code that
                 does not compile there before CI does; then once more for
                 one platform without the tests, which finds a feature that
                 compiles only with what the tests turn on; only when named
  web-app        the web admin panel (web/, ADR-0059): formatting, clippy
                 (also for WebAssembly), its tests, cargo deny on its
                 dependencies, and tools/build-web-app.sh --check, which
                 builds it and compares it with crates/irsync-web/app;
                 Linux only, where the build gives the same bytes; only
                 when named
  quick          what a change needs before work goes on: formatting, clippy,
                 the unit tests of the crates it touches and the integration
                 test files it touches, stopped after 30 s. CI runs the rest
                 (#988). --base REF says what the change is compared with,
                 origin/main if not given: in a stack, the branch below.
                 Only when named
  coverage       every test under cargo-llvm-cov, which counts the lines
                 the tests run; writes summary.md and lcov.info into
                 target/coverage and fails only when a test does; only
                 when named

With no job it runs all of them but script-tests, fuzz, miri, typecheck, quick
and coverage, the short ones first.
fuzz-build runs on Linux only, release-build on Linux and Windows (by
name only), freebsd-build on FreeBSD only, freebsd-cross on Linux (by name
only); a run of everything leaves each out elsewhere.

tools/dev-setup.sh installs or names the tools this needs. Two things only
GitHub does: the macOS and arm64 runs, and the dependency review of a pull
request.

Environment:
  CARGO_BUILD_TARGET  check builds and tests for this target (CI sets it
                      for the musl runs of a release)
  CI_RELEASE_TARGET   release-build builds this target instead of
                      $(uname -m)-unknown-linux-musl, or on Windows
                      this machine's ARCH-pc-windows-msvc
  CI_SKIP_SCRIPT_TESTS
                      set to 1, check leaves out the workflow rule and
                      release script tests on macOS and Windows; CI sets it
                      when a pull request touches no script (#1068)
  FUZZ_SECONDS        how long fuzz runs each target (default 60)
"""
import datetime
import filecmp
import hashlib
import io
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import zipfile
from xml.etree import ElementTree

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
# The tests load this file by its path, so its folder may not be on sys.path.
sys.path.insert(0, os.path.join(ROOT, "tools"))
import ci_usage  # noqa: E402

ALL_JOBS = ["workflows", "shell-scripts", "deny", "deny-license-check", "check", "fuzz-build",
            "release-build"]
# Every job a name may ask for: ALL_JOBS, then those that run only on their
# own system or only when named.
JOBS = [*ALL_JOBS, "freebsd-build", "freebsd-cross", "script-tests", "fuzz", "miri", "typecheck",
        "quick", "coverage", "web-app"]

# True when this Python is a Windows program. Git Bash turns an argument
# such as //c into /c for a Windows program it starts; this Python starts
# cmd and taskkill itself, so on Windows they take a single slash. A run
# that fakes Windows with a fake uname (the tests) keeps the double slash
# that the shell script wrote.
NATIVE_WINDOWS = sys.platform == "win32"
SWITCH = "/" if NATIVE_WINDOWS else "//"

# What Miri runs: for each line, `cargo miri test -p` with that line's
# arguments. Miri interprets the tests and stops at undefined behaviour,
# such as a read out of bounds or of uninitialised memory, that a normal
# test run can miss. It is about a hundred times slower than a normal run,
# and it stops the whole test binary at the first system call it cannot
# make (opening a file, for one). So this is the code that needs neither:
#   irsync-glob             the wildcard matcher
#   irsync-proto            the wire messages and the chunker
#   irsync --test sub_chunk the delta codec (irsync_engine::delta) on its own
#   fileset --lib -- ...    fileset's comparison, escaping and wildcards
#   fileset --lib wtf8::    its name conversion for Windows, which is plain
#                           code and is tested on every platform
#   irsync-platform --lib wtf8::
#                           irsync's own copy of that conversion
# A test here that is too slow under Miri is marked
# #[cfg_attr(miri, ignore = "reason")]: those that chunk megabytes, and
# the delta tests on hundreds of KiB. With them, this takes about three
# minutes after the first build.
# Left out: the rest of irsync and fileset, irsync-stress, filegen and irsync-netstress.
# Their tests open files, sockets, processes and threads through the
# operating system, which Miri cannot do. The unsafe blocks in them are
# such system calls, which Miri cannot check either.
MIRI_PACKAGES = [
    "irsync-glob",
    "irsync-proto",
    "irsync --test sub_chunk",
    "fileset --lib -- compare:: escape:: glob::",
    "fileset --lib wtf8::",
    "irsync-platform --lib wtf8::",
]

# Set in main: the system, as uname names it (Windows for Git Bash), and the
# nightly the fuzz targets and Miri use.
os_name = ""
nightly = ""
# Set in main: what the job quick compares the change with. And what is printed
# after "passed", such as what quick left to CI.
base = "origin/main"
closing = []
# Whether a tool a job needs is missing.
missing = False
# What runs when the script ends, however it ends: the smoke run's clean-up.
at_exit = []
# Counts what each command uses, when IRSYNC_CI_MONITOR=1 is set (ci_usage.py).
monitor = None


class Failed(Exception):
    """A command failed and the run stops with code, as set -e did."""

    def __init__(self, code):
        super().__init__(code)
        self.code = code


def err(msg):
    print(msg, file=sys.stderr, flush=True)


def outside_uv():
    """The environment the script was started in. uv runs this program in an
    environment of its own and puts that environment's bin directory, with a
    python3 in it, first on PATH. The jobs run the system's python3, so that
    entry and VIRTUAL_ENV go."""
    venv = os.environ.pop("VIRTUAL_ENV", None)
    if not venv:
        return
    bins = {os.path.normcase(os.path.join(venv, d)) for d in ("bin", "Scripts")}
    path = os.environ.get("PATH", "").split(os.pathsep)
    os.environ["PATH"] = os.pathsep.join(p for p in path if os.path.normcase(p) not in bins)


def uname(flag):
    """uname -s or -m. The tests fake other systems with a fake uname on
    PATH, so it runs when it is there; cmd.exe on Windows has none."""
    if shutil.which("uname"):
        r = subprocess.run(["uname", flag], stdout=subprocess.PIPE, text=True)
        if r.returncode:
            raise Failed(r.returncode)
        return r.stdout.rstrip("\n")
    return platform.system() if flag == "-s" else platform.machine()


def code_of(rc):
    """An exit code as the shell reports it: 128+N for a signal N."""
    return 128 - rc if rc < 0 else rc


def call(cmd, **kw):
    """Runs a command and returns its exit code; 127 for one not found, as
    the shell does."""
    try:
        if monitor:
            return code_of(monitor.run(cmd, **kw))
        return code_of(subprocess.run(cmd, **kw).returncode)
    except FileNotFoundError:
        err(f"ci.sh: {cmd[0]}: command not found")
        return 127
    except PermissionError:
        err(f"ci.sh: {cmd[0]}: permission denied")
        return 126


def show(words):
    print("\n== " + " ".join(words), flush=True)


def show_free_space():
    """On GitHub's Windows runners, the free space on the drives of the
    build folder and of the temporary files, after each big build: their
    disk is small, and running out of it breaks the build (#490)."""
    if os_name != "Windows" or os.environ.get("GITHUB_ACTIONS") != "true":
        return
    places = {os.environ.get("CARGO_TARGET_DIR") or "target", tempfile.gettempdir()}
    for place in sorted(places):
        try:
            free = shutil.disk_usage(place).free
        except OSError:
            continue
        print(f"== free space at {place}: {free / 2**30:.1f} GiB", flush=True)


def run(cmd, check=True, **kw):
    """Prints a command, then runs it. A failure stops the run, unless check
    is False: then it returns the exit code."""
    show(cmd)
    rc = call(cmd, **kw)
    if rc and check:
        raise Failed(rc)
    return rc


def run_quiet(cmd):
    """The same, without the command's own output."""
    run(cmd, stdout=subprocess.DEVNULL)


def output(cmd, **kw):
    """A command's output, as $(...) gives it: without the newlines at the
    end. A failure stops the run."""
    try:
        r = subprocess.run(cmd, stdout=subprocess.PIPE, text=True, **kw)
    except FileNotFoundError:
        err(f"ci.sh: {cmd[0]}: command not found")
        raise Failed(127)
    if r.returncode:
        raise Failed(code_of(r.returncode))
    return r.stdout.rstrip("\n")


def stand_in(path):
    """A Python program's stand-in, path being the .sh one. A Windows
    Python cannot start a shell script, so there it is the .cmd one, with
    backslashes, which cmd.exe needs."""
    if NATIVE_WINDOWS:
        return path[:-3].replace("/", "\\") + ".cmd"
    return path


def find_pandoc_on_windows():
    """Put pandoc's folder on PATH if pandoc is not there yet: its Windows
    installer, and CI, put it in %ProgramFiles% or %LOCALAPPDATA%, which the
    PATH of this process may lack. packaging/dist/build.py looks there too."""
    if os.name != "nt" or shutil.which("pandoc"):
        return
    for base in (os.environ.get("ProgramFiles"), os.environ.get("LOCALAPPDATA")):
        if base and os.path.isfile(os.path.join(base, "Pandoc", "pandoc.exe")):
            os.environ["PATH"] = os.path.join(base, "Pandoc") + os.pathsep + os.environ.get("PATH", "")
            return


def need(name, cmd):
    """The command succeeds if the tool is there."""
    global missing
    try:
        ok = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL).returncode == 0
    except OSError:
        ok = False
    if not ok:
        err(f"ci.sh: {name} not found; tools/dev-setup.sh installs it or says how")
        missing = True


def need_nightly():
    need(f"Rust {nightly} (fuzz/rust-toolchain.toml)", ["rustup", "run", nightly, "rustc", "--version"])


def needs_check():
    need("cargo-nextest", ["cargo", "nextest", "--version"])
    # Runs the Python programs (tools/*.py) and the stand-ins that start them.
    need("uv", ["uv", "--version"])
    # The rest is for the Python and rsync tests, which Windows does not run.
    if os_name == "Windows":
        return
    need("rsync", ["rsync", "--version"])
    need("python3", ["python3", "--version"])
    need("pandoc", ["pandoc", "--version"])
    # Presence only: it reads an empty file and succeeds.
    need("mandoc", ["mandoc", "-T", "ascii", "/dev/null"])


def needs_coverage():
    global missing
    need("cargo-nextest", ["cargo", "nextest", "--version"])
    need("cargo-llvm-cov", ["cargo", "llvm-cov", "--version"])
    # llvm-profdata and llvm-cov, which read what the tests recorded.
    try:
        r = subprocess.run(["rustup", "component", "list", "--installed"], stdin=subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        ok = r.returncode == 0 and any(line.startswith("llvm-tools") for line in r.stdout.splitlines())
    except OSError:
        ok = False
    if not ok:
        err("ci.sh: the llvm-tools component of Rust not found; tools/dev-setup.sh installs it or says how")
        missing = True


def needs_deny():
    need("cargo-deny", ["cargo", "deny", "--version"])


def needs_deny_license_check():
    needs_deny()


def needs_workflows():
    # Runs the workflow rule tests, which bring their own PyYAML.
    need("uv", ["uv", "--version"])
    need("actionlint", ["actionlint", "-version"])
    need("zizmor", ["zizmor", "--version"])


def needs_script_tests():
    need("uv", ["uv", "--version"])


def needs_shell_scripts():
    need("shellcheck", ["shellcheck", "--version"])


def needs_fuzz_build():
    need("cargo-fuzz", ["cargo", "fuzz", "--version"])
    need_nightly()


def needs_fuzz():
    needs_fuzz_build()


def needs_web_app():
    if os_name not in ("Linux", "Darwin"):
        err("ci.sh: web-app runs on Linux and macOS only: the page's build is untried elsewhere")
        global missing
        missing = True
        return
    need("uv", ["uv", "--version"])
    need("cargo-deny", ["cargo", "deny", "--version"])
    need("npm", ["npm", "--version"])
    with open("tools/dev-setup.py") as f:
        pin = re.search(r'^DX_PIN = "(.*)"$', f.read(), re.M).group(1)
    need(f"dx {pin}", ["sh", "-c", f'dx --version | grep -q "^dioxus {pin} "'])
    need("the Rust target wasm32-unknown-unknown",
         ["sh", "-c", "rustup target list --installed | grep -qx wasm32-unknown-unknown"])


def needs_miri():
    need_nightly()
    need("Miri", ["cargo", f"+{nightly}", "miri", "--version"])


def typecheck_lines():
    """The lines of tools/typecheck-targets, without comments, as
    (TARGET, [CRATE TO LEAVE OUT, ...])."""
    with open("tools/typecheck-targets") as f:
        words = [line.split("#")[0].split() for line in f]
    return [(w[0], w[1:]) for w in words if w]


def needs_typecheck():
    global missing
    try:
        r = subprocess.run(["rustup", "target", "list", "--installed"], stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL, text=True)
        installed = r.stdout.splitlines() if r.returncode == 0 else []
    except OSError:
        installed = []
    for t, _ in typecheck_lines():
        if t not in installed:
            err(f"ci.sh: Rust target {t} not installed; tools/dev-setup.sh installs it")
            missing = True


def needs_quick():
    need("git", ["git", "--version"])
    need("cargo-nextest", ["cargo", "nextest", "--version"])


def needs_release_build():
    global missing
    if os_name == "Windows":
        need("dist (cargo-dist)", ["dist", "--version"])
        need("pwsh (PowerShell 7)", ["pwsh", "-NoProfile", "-Command", "exit 0"])
        # The HTML pages in the zip's doc/.
        find_pandoc_on_windows()
        need("pandoc", ["pandoc", "--version"])
        return
    if os_name != "Linux":
        err("ci.sh: release-build runs on Linux and Windows only")
        missing = True
        return
    need("dist (cargo-dist)", ["dist", "--version"])
    need("musl-gcc", ["musl-gcc", "--version"])
    need("strace", ["strace", "--version"])
    need("pandoc", ["pandoc", "--version"])
    if not shutil.which("man"):
        err("ci.sh: man not found; tools/dev-setup.sh installs it or says how")
        missing = True
    need("mandoc", ["mandoc", "-T", "ascii", "/dev/null"])
    need("groff", ["groff", "--version"])


def needs_freebsd_build():
    global missing
    # FreeBSD calls x86_64 amd64 and aarch64 arm64.
    if os_name != "FreeBSD" or uname("-m") not in FREEBSD_TARGETS:
        err("ci.sh: freebsd-build runs on FreeBSD x86_64 and arm64 only")
        missing = True
        return
    need("pandoc", ["pandoc", "--version"])


def lld_of_clang():
    """The ld.lld clang links with, or nothing. clang looks for it on PATH and
    in its own folder, where Ubuntu's lld-NN puts it without a plain ld.lld
    on PATH; when it finds none it prints the bare name."""
    try:
        r = subprocess.run(["clang", "--print-prog-name=ld.lld"], stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL, text=True)
    except OSError:
        return ""
    path = r.stdout.strip()
    return path if r.returncode == 0 and os.path.isabs(path) and os.path.isfile(path) else ""


def needs_freebsd_cross():
    global missing
    if os_name != "Linux":
        err("ci.sh: freebsd-cross runs on Linux only")
        missing = True
        return
    need("clang", ["clang", "--version"])
    if shutil.which("clang") and not lld_of_clang():
        err("ci.sh: ld.lld not found for clang; tools/dev-setup.sh installs it or says how")
        missing = True
    need("curl", ["curl", "--version"])
    need("pandoc", ["pandoc", "--version"])
    need("mandoc", ["mandoc", "-T", "ascii", "/dev/null"])


class Smoke:
    """The smoke run's temporary directory and daemon."""
    dir = None
    daemon = None


def stop_smoke_daemon():
    """Stops the smoke run's daemon. On Windows, taskkill ends cargo's
    whole tree, cargo and the irsync it started: ending cargo alone would
    leave the daemon running."""
    p = Smoke.daemon
    if p is None:
        return
    if NATIVE_WINDOWS:
        subprocess.run(["taskkill", f"{SWITCH}T", f"{SWITCH}F", f"{SWITCH}PID", str(p.pid)],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        p.terminate()
    except OSError:
        pass
    p.wait()
    Smoke.daemon = None


def remove_smoke_dir():
    """Removes the smoke run's directory, after its daemon is stopped. On
    Windows filegen makes names that the usual calls cannot open (unpaired
    surrogates, NUL), so PowerShell removes what is left, using the
    extended-length form of the path. A failure here must not fail a check
    that has passed."""
    try:
        stop_smoke_daemon()
    except OSError:
        pass
    if not Smoke.dir:
        return
    shutil.rmtree(Smoke.dir, ignore_errors=True)
    if os.path.exists(Smoke.dir) and os_name == "Windows":
        # $env: is PowerShell's.
        script = ('$b = [string][char]92; Remove-Item -LiteralPath ($b + $b + "?" + $b + '
                  '$env:SMOKE_DIR) -Recurse -Force')
        try:
            subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
                           env=dict(os.environ, SMOKE_DIR=os.path.abspath(Smoke.dir)),
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError:
            pass


def smoke_cmd_stand_ins():
    """Each Python program's .cmd stand-in, as cmd.exe runs it: it must find
    uv, and uv the Python the program pins (#389). The Python tests, which
    check the programs themselves, do not run on Windows."""
    for f in output(["git", "ls-files", "*.cmd"]).split():
        run(["cmd", f"{SWITCH}c", f.replace("/", "\\"), "--help"])


def built_path(name):
    """Where the tests' build puts the program NAME."""
    return os.path.join(os.environ.get("CARGO_TARGET_DIR", "target"),
                        os.environ.get("CARGO_BUILD_TARGET", ""), "debug",
                        name + (".exe" if os_name == "Windows" else ""))


def built(name):
    """The program NAME as the tests before it built it. Cargo builds a
    package's programs for its integration tests, so after the workspace's
    tests every program is there and up to date. A `cargo build -p` or
    `cargo run -p` of its own would pick features for that package alone,
    not for the whole workspace as the tests did, and compile dependencies
    again: 32 s on Linux and 68 s on macOS (#599)."""
    path = built_path(name)
    if not os.path.isfile(path):
        err(f"ci.sh: {path} is missing: the tests should have built it")
        raise Failed(1)
    return path


def smoke_run(filegen, fileset, irsync):
    """A short run of filegen, fileset and irsync together: each tool's own
    tests stop at the other's edge. filegen makes a tree and fileset records
    it; an irsync daemon on loopback exports the tree, a client pulls it
    into a copy, and fileset checks the copy against the tree's manifest.
    Then filegen changes the tree, fileset records the changes, and the
    client pulls again into the same copy, so the second pull sends only
    what changed and deletes what is gone. The programs come by path: those
    the tests built (check on Windows), or those in the release archive
    (release-build, #711). The tree, filegen's output directory, the copy
    and each irsync's home are side by side in a temporary directory,
    removed on exit."""
    d = Smoke.dir = tempfile.mkdtemp()
    at_exit.append(remove_smoke_dir)
    tree, out, copy = f"{d}/tree", f"{d}/out", f"{d}/copy"
    os.mkdir(tree)
    os.mkdir(out)
    print(f"\n== smoke run of filegen, fileset and irsync in {d}", flush=True)
    run([filegen, "run", "--seed", "1", "--steps", "300", "--quiet", "--out-dir", out, tree])
    run([fileset, "init", "--quiet", tree])
    run([fileset, "check", "--quiet", tree])
    pull = smoke_daemon(irsync, tree)
    pull()
    run([fileset, "check", "--quiet", "--manifest", f"{tree}/.fileset.sqlite", copy])
    run([filegen, "run", "--resume", f"{out}/filegen-1.state.yaml", "--steps", "100", "--quiet",
         tree])
    # update exits 0 unless --fail-on-warnings is given, so 0 is required.
    run([fileset, "update", "--quiet", tree])
    run([fileset, "check", "--quiet", tree])
    pull()
    run([fileset, "check", "--quiet", "--manifest", f"{tree}/.fileset.sqlite", copy])
    stop_smoke_daemon()


def native_path(path):
    """A path for inside an argument, as Windows programs take it (C:/...).
    A Windows Python's paths are Windows paths already; this writes them with
    forward slashes, as cygpath -m did."""
    return path.replace("\\", "/") if NATIVE_WINDOWS else path


def irsync_cmd(irsync, home, *args):
    """The command that runs irsync with its config, state and client key
    under home, so the smoke run never reads or writes the real profile,
    and its environment: APPDATA and LOCALAPPDATA on Windows, the XDG
    directories elsewhere."""
    env = dict(os.environ, APPDATA=native_path(f"{home}/config"),
               LOCALAPPDATA=native_path(f"{home}/state"),
               XDG_CONFIG_HOME=f"{home}/config", XDG_STATE_HOME=f"{home}/state")
    cmd = [irsync, "--identity", native_path(f"{home}/id_ed25519"), *args]
    return cmd, env


def irsync_in(irsync, home, *args):
    """Prints, then runs that command."""
    cmd, env = irsync_cmd(irsync, home, *args)
    show(["irsync_in", home, *args])
    rc = call(cmd, env=env)
    if rc:
        raise Failed(rc)


def read(path):
    try:
        with open(path, errors="replace") as f:
            return f.read()
    except FileNotFoundError:
        return ""


def lines_after(text, prefix):
    """What follows prefix on each line that starts with it."""
    return "\n".join(l[len(prefix):] for l in text.splitlines() if l.startswith(prefix))


def smoke_daemon(irsync, tree):
    """Starts the smoke run's irsync daemon on loopback, exporting tree to
    the client's key, and returns what pulls the tree into the copy beside
    it. irsync has no local copy, so it takes a daemon; its config turns off
    everything that would reach the network. The pull compares files by
    checksum (-c): filegen may change a file and set its time back, which
    the size and time alone would miss."""
    d = Smoke.dir
    server, client, copy = f"{d}/server", f"{d}/client", f"{d}/copy"
    os.makedirs(f"{server}/config/irsync", exist_ok=True)
    os.makedirs(client, exist_ok=True)
    with open(f"{server}/config/irsync/irsync.toml", "w", newline="\n") as f:
        f.write('[daemon]\nrelay = "disabled"\nportmap = false\ndht = false\ndns = false\nmdns = false\n')
    # irsync refuses a config others may read, on Unix; Windows ignores it.
    os.chmod(f"{server}/config/irsync/irsync.toml", 0o600)
    # irsync makes no key on its own: one for each side.
    irsync_in(irsync, client, "id", "add")
    irsync_in(irsync, server, "id", "add", "daemon")
    # Its last line; the line that names the command goes with the rest.
    cmd, env = irsync_cmd(irsync, client, "id", "show")
    lines = output(cmd, env=env).split("\n")
    client_id = lines[-1]
    irsync_in(irsync, server, "export", "add", "m:" + native_path(tree))
    irsync_in(irsync, server, "grant", "add", "m", client_id)
    print(f"\n== irsync daemon in {server}", flush=True)
    cmd, env = irsync_cmd(irsync, server, "daemon", "--listen", "127.0.0.1:0")
    with open(f"{server}/daemon.out", "w") as out, open(f"{server}/daemon.err", "w") as errf:
        Smoke.daemon = subprocess.Popen(cmd, env=env, stdin=subprocess.DEVNULL, stdout=out,
                                        stderr=errf)
    # Its id and address, from the lines it prints at start.
    i = 0
    while True:
        alive = Smoke.daemon.poll() is None
        addr = lines_after(read(f"{server}/daemon.out"), "listening on: ")
        if addr:
            break
        if not alive or i >= 600:
            err("ci.sh: the smoke run's irsync daemon did not start:")
            sys.stderr.write(read(f"{server}/daemon.out") + read(f"{server}/daemon.err"))
            sys.stderr.flush()
            raise Failed(1)
        i += 1
        time.sleep(0.1)
    daemon_id = lines_after(read(f"{server}/daemon.out"), "endpoint id: ")

    def pull():
        irsync_in(irsync, client, "-q", "--address", addr, "-a", "-c", "--delete",
                  f"{daemon_id}:m/", f"{copy}/")
    return pull


def release_smoke_run(programs):
    """The smoke run with the release's own irsync and fileset, from the
    archive unpacked in programs: the tests run a debug build, so this is
    the one place the optimised build copies files (#711). filegen only
    makes the tree, so a debug build of it does."""
    run(["cargo", "build", "--locked", "-p", "filegen"])
    exe = ".exe" if os_name == "Windows" else ""
    smoke_run(built("filegen"), f"{programs}/fileset{exe}", f"{programs}/irsync{exe}")


def old_kernel_smoke_run(programs):
    """The smoke run once more, with the release's irsync as on a Linux kernel
    older than 3.17: strace answers each getrandom call with "no such system
    call", so irsync must read /dev/urandom instead. An aws-lc built without
    the kernel's headers aborts there (#1420)."""
    print("\n== the smoke run again, without getrandom, as on Linux before 3.17", flush=True)
    remove_smoke_dir()
    wrapper = f"{programs}/irsync-old-kernel"
    with open(wrapper, "w", newline="\n") as f:
        # -I2: strace ends on SIGTERM, and irsync with it; with -o it would
        # ignore the signal that stops the daemon.
        f.write("#!/bin/sh\nexec strace -f -qq -I2 -o /dev/null -e trace=getrandom "
                f"-e inject=getrandom:error=ENOSYS '{programs}/irsync' \"$@\"\n")
    os.chmod(wrapper, 0o755)
    smoke_run(built("filegen"), f"{programs}/fileset", wrapper)


def workspace_crates():
    """The names of the workspace's crates (`members = ["crates/*"]`)."""
    names = []
    for d in sorted(os.listdir("crates")):
        manifest = os.path.join("crates", d, "Cargo.toml")
        if os.path.isfile(manifest):
            with open(manifest, "rb") as f:
                names.append(tomllib.load(f)["package"]["name"])
    return names


# The Linux target whose check job, on GitHub, runs what one Linux job is
# enough for: the pack (#1065) and the Python tool tests (#1076), whose
# results are the same on both. The x86_64 job ends first: on the dedicated
# runners it took 12 minutes, the arm64 one with this work 22.
GITHUB_ONE_LINUX_TARGET = "x86_64-unknown-linux-musl"


def remove_unpacked_crates(target):
    """Removes the crates cargo package unpacked for this worktree before.

    It puts the packed crates in a registry of its own,
    target/package/tmp-registry, and unpacks them from there into
    $CARGO_HOME/registry/src/-HASH/. A crate that is there already, at the
    same version, it does not unpack again, though its code has changed
    (#947). HASH comes from the registry's path, so each worktree has its
    own folder, and another worktree may be packing from its own right now:
    only ours may go. Cargo says which one that is: this puts an empty crate
    in a registry at the same path and asks where cargo unpacked it."""
    package = os.path.abspath(os.path.join(target, "package"))
    registry, probe = os.path.join(package, "tmp-registry"), os.path.join(package, "unpack-probe")
    name, version = "unpack-probe", "0.0.0"
    try:
        for d in (registry, probe):
            shutil.rmtree(d, ignore_errors=True)
        index = os.path.join(registry, "index", name[:2], name[2:4])
        os.makedirs(index)
        os.makedirs(os.path.join(probe, "src"))
        crate = os.path.join(registry, f"{name}-{version}.crate")
        with tarfile.open(crate, "w:gz") as tar:
            for path, text in (("Cargo.toml", f'[package]\nname = "{name}"\nversion = "{version}"\n'),
                               ("src/lib.rs", "")):
                info = tarfile.TarInfo(f"{name}-{version}/{path}")
                info.size = len(text)
                tar.addfile(info, io.BytesIO(text.encode()))
        with open(crate, "rb") as f:
            checksum = hashlib.sha256(f.read()).hexdigest()
        with open(os.path.join(index, name), "w") as f:
            json.dump({"name": name, "vers": version, "deps": [], "cksum": checksum, "features": {},
                       "yanked": False}, f)
        # A package that needs the crate, outside our workspace.
        with open(os.path.join(probe, "Cargo.toml"), "w") as f:
            f.write(f'[workspace]\n[package]\nname = "probe"\nversion = "0.0.0"\n'
                    f'[dependencies]\n{name} = "{version}"\n')
        with open(os.path.join(probe, "src", "lib.rs"), "w"):
            pass
        cmd = ["cargo", "metadata", "--quiet", "--offline", "--format-version", "1",
               "--manifest-path", os.path.join(probe, "Cargo.toml"),
               "--config", "source.crates-io.replace-with='packed'",
               "--config", f"source.packed.local-registry='{registry}'"]
        show(cmd)
        [manifest] = [p["manifest_path"] for p in json.loads(output(cmd))["packages"] if p["name"] == name]
    finally:
        for d in (registry, probe):
            shutil.rmtree(d, ignore_errors=True)
    unpacked = os.path.dirname(os.path.dirname(manifest))
    # crates.io's own folder starts with its host name, a local registry's
    # with the dash. Nothing else may be removed.
    src, folder = os.path.split(unpacked)
    if not folder.startswith("-") or not src.endswith(os.path.join("registry", "src")):
        err(f"ci.sh: cargo unpacked a crate into {unpacked}, which is not the folder of a local registry")
        raise Failed(1)
    print(f"== removing {unpacked}", flush=True)
    if os.path.isdir(unpacked):
        shutil.rmtree(unpacked)


def remove_tree(path):
    """Removes a folder with what tests may leave in it: folders without
    access, and on Windows read-only files. What still does not go stays."""
    def allow_and_retry(function, name, _):
        try:
            os.chmod(os.path.dirname(name), 0o700)
            os.chmod(name, 0o700)
            if function in (os.unlink, os.rmdir):
                function(name)
            else:
                shutil.rmtree(name, ignore_errors=True)
        except OSError:
            pass
    shutil.rmtree(path, onexc=allow_and_retry)


def tests_temp_dir():
    """An empty folder for the temporary files of the tests, always the same
    one for a checkout and a target folder: a run that failed or was killed
    leaves its files there to look at, and the next run removes them. The
    name is short, as a Unix socket's path may not be long."""
    key = f"{ROOT}\n{os.path.abspath(os.environ.get('CARGO_TARGET_DIR') or 'target')}"
    path = os.path.join(tempfile.gettempdir(),
                        "irsync-" + hashlib.sha256(key.encode()).hexdigest()[:8])
    remove_tree(path)
    os.makedirs(path, mode=0o700, exist_ok=True)
    return path


def refuse_leftovers(path):
    """Fails when the tests, which passed, left temporary folders in path
    (.tmp*, as the tempfile crate names them): they once filled a drive
    (#1288). Each test has a folder N of its own in path, and its name is in
    N.test (own_temp_dir). Removes path otherwise."""
    left = []
    for top in sorted(os.listdir(path)):
        if top.startswith(".tmp"):
            left.append((top, ""))
        elif os.path.isfile(os.path.join(path, top + ".test")):
            with open(os.path.join(path, top + ".test"), encoding="utf-8") as f:
                test = f", by {f.read().strip()}"
            left += [(f"{top}/{n}", test) for n in sorted(os.listdir(os.path.join(path, top)))
                     if n.startswith(".tmp")]
    if not left:
        remove_tree(path)
        return
    err(f"ci.sh: the tests passed but left {len(left)} temporary folders in {path}:")
    for name, test in left[:20]:
        folder = os.path.join(path, name)
        # Folders too, with a slash: an empty one can tell which test it was.
        held = [os.path.relpath(os.path.join(d, n), folder).replace(os.sep, "/") + slash
                for d, dirs, files in os.walk(folder)
                for names, slash in ((dirs, "/"), (files, "")) for n in names]
        # When it was made (Linux: last changed), to match with the times in
        # the log of the tests.
        st = os.stat(folder)
        made = time.gmtime(getattr(st, "st_birthtime", st.st_mtime))
        err(f"  {name}, {time.strftime('%H:%M:%S', made)} UTC{test}: "
            f"{', '.join(sorted(held)[:12]) or 'empty'}")
    err("Something still used them when the test removed them, or a folder in them has no access:"
        " see crates/irsync-platform/src/testdir.rs")
    raise Failed(1)


def job_check():
    target_args = []
    if os.environ.get("CARGO_BUILD_TARGET"):
        target_args = ["--target", os.environ["CARGO_BUILD_TARGET"]]
    # GitHub's macOS and Windows runners are slow, so there the ci-macos and
    # ci-windows profiles leave out slow tests that Linux covers
    # (.config/nextest.toml). A Mac or Windows machine of your own runs them
    # all.
    profile = "ci"
    if os.environ.get("GITHUB_ACTIONS") == "true" and os_name == "Darwin":
        profile = "ci-macos"
    if os.environ.get("GITHUB_ACTIONS") == "true" and os_name == "Windows":
        profile = "ci-windows"
    scope = ["--workspace"]
    run(["cargo", "fmt", "--all", "--check"])
    if os_name != "Windows":
        # The fuzz targets are outside the workspace, so cargo fmt skips them.
        targets = sorted(f for f in os.listdir("fuzz/fuzz_targets") if f.endswith(".rs"))
        run(["rustfmt", "--edition", "2021", "--check", *(f"fuzz/fuzz_targets/{t}" for t in targets)])
    on_github = os.environ.get("GITHUB_ACTIONS") == "true"
    # fuzz/Cargo.lock follows Cargo.lock. Here and not only in fuzz-build,
    # which needs a nightly and runs on Linux only. Not on GitHub's Windows
    # runners: the Rust cache keeps only the workspace's crates, so its
    # cargo metadata fetches the ones only the fuzz targets use, and any
    # network call there costs 40 s or more (#600). The answer is the same
    # on every system, and the Linux run gives it. A Windows machine of
    # your own still checks.
    if not (on_github and os_name == "Windows"):
        run([stand_in("tools/sync-fuzz-lock.sh"), "--check"])
    one_linux = os.environ.get("CARGO_BUILD_TARGET") == GITHUB_ONE_LINUX_TARGET
    # On GitHub, of the two Linux jobs only the x86_64 one (#1076).
    if os_name != "Windows" and not (on_github and os_name == "Linux" and not one_linux):
        # Tests tools/dev-setup.sh and tools/build-man.sh. They are Python, so
        # no cargo command runs them. A missing pandoc or mandoc fails here
        # instead of skipping the man page tests.
        env = dict(os.environ, MAN_TESTS_REQUIRED="1", UV_TESTS_REQUIRED="1")
        # The checked-in text man pages are compared with the book only under
        # the pandoc that made them. tools/dev-setup.sh installs it on Linux
        # and macOS, so there a missing one fails here too instead of
        # skipping the comparison (#585). On GitHub the workflow sets this
        # where it installs that pandoc.
        if not os.environ.get("CI") and os_name in ("Linux", "Darwin"):
            env.setdefault("MAN_TEXT_REQUIRED", "1")
        # On every core (#1078): the tests mostly wait for the programs they start.
        run(["python3", "tools/run-unittests.py", "-s", "tools/tests"], env=env)
    # The workflow rules and the release script tests, which the workflows
    # job runs on Linux. Here on macOS and Windows too, so CI runs them on
    # every system a developer may run them on, in jobs that run anyway
    # (#720), the Intel Mac's Tier 3 run included since minisign 2 has a
    # build for it (#767). GitHub's Windows runners are the slowest, so there
    # the windows-scripts job runs them beside this one (#988).
    # A change that touches no script leaves them to the workflows job too
    # (CI_SKIP_SCRIPT_TESTS, #1068).
    githubs_windows = on_github and os_name == "Windows"
    skip_scripts = os.environ.get("CI_SKIP_SCRIPT_TESTS") == "1"
    if os_name in ("Windows", "Darwin") and not githubs_windows and not skip_scripts:
        run(SCRIPT_TESTS)
    # On GitHub the typecheck job runs this clippy for every platform, so
    # the check jobs leave it out: first on Windows (#988), then on Linux
    # and macOS (#1076). A machine of your own runs it.
    if not on_github:
        run(["cargo", "clippy", "--locked", *scope, "--all-targets", "--all-features", *target_args,
             "--", "-D", "warnings"])
    show_free_space()
    # Keeps the build without the otel feature compiling. Not on Windows,
    # whose runners are slow: what the feature turns off is the same code on
    # every system, and the other runs check it.
    if os_name != "Windows":
        run(["cargo", "clippy", "--locked", *scope, "--all-targets", "--no-default-features",
             *target_args, "--", "-D", "warnings"])
    # The netstress tests run the fault builds of irsync, filegen and
    # fileset. --all-features makes the tests' own build of them one (the
    # netsim feature), so the tests take them from there instead of building
    # the workspace a second time into target/netsim: that build cost
    # minutes on Windows, where the cache did not hold it, and over 1 GB of
    # the Linux caches (#1073). The directory is where built() finds the
    # programs. GitHub's macOS runners skip these tests.
    netsim_bins = os.path.abspath(os.path.dirname(built_path("irsync")))
    # nextest runs each test in its own process, tests from all files side
    # by side, and kills a hung test (see .config/nextest.toml).
    # --run-ignored all adds the slow netstress tests. The port locks stay in
    # the folder every checkout shares, so runs side by side keep apart.
    # Each test starts through own_temp_dir, which gives it a temporary folder
    # of its own and notes its name there for refuse_leftovers (#1341). The
    # build of this same command makes it, before the first test starts.
    temp = tests_temp_dir()
    runner = os.path.abspath(built_path(os.path.join("examples", "own_temp_dir")))
    run(["cargo", "nextest", "run", "--locked", *scope, "--all-features", "--profile", profile,
         "--run-ignored", "all", *target_args,
         # JSON's quotes, which TOML reads too: a Windows path has backslashes.
         "--config", f"target.'cfg(all())'.runner=[{json.dumps(runner, ensure_ascii=False)}]"],
        env=dict(os.environ, IRSYNC_NETSIM_BIN_DIR=netsim_bins, TMPDIR=temp, TEMP=temp, TMP=temp,
                 IRSYNC_TEST_PORTS_DIR=os.path.join(tempfile.gettempdir(), "irsync-test-ports")))
    refuse_leftovers(temp)
    show_free_space()
    # nextest does not run doc tests.
    run(["cargo", "test", "--locked", *scope, "--all-features", "--doc", *target_args])
    show_free_space()
    # Every --flag the book, the landing page and the README show on an
    # irsync command line is one this irsync has, here as well as in the
    # site workflow, which a developer rarely runs (#588). The irsync the
    # tests above built.
    if os_name != "Windows":
        run(["python3", "site/tools/check.py", "--irsync", built("irsync")])
    # Packs every crate and builds it from its packed files, so a file that
    # reaches outside its crate fails here and not at publish time. Whether
    # a crate packs is the same on every system, so on GitHub only one job
    # runs it, the x86_64 Linux one: on Windows its second build of every
    # crate filled the disk (#490), on macOS it took eight minutes, and the
    # arm64 Linux job ends after the x86_64 one (#1065). A Mac of your own
    # runs it.
    if (one_linux if on_github
            else os_name != "Windows"):
        # On GitHub, in a target folder outside target/, which the Rust cache
        # does not save. Each crate builds on its own there, so most of its
        # dependencies compile again with other features: 1.3 GB of each
        # Linux cache, which pushed the caches over GitHub's 10 GB. From
        # an empty folder the pack took 253 s, against 225 s with a full
        # one (#1073).
        pack_target = os.environ.get("CARGO_TARGET_DIR") or "target"
        if on_github:
            pack_target = os.path.join(os.environ.get("RUNNER_TEMP") or tempfile.gettempdir(),
                                       "pack-target")
        pack_env = dict(os.environ, CARGO_TARGET_DIR=pack_target)
        # Cargo takes a crate from a registry to be the same as long as its
        # version is, so a second pack at the same version would build on
        # the copies an earlier pack compiled, and fail on code since
        # changed. Clean the workspace's crates first; the pack builds
        # them anew anyway. The sources it unpacked then go too.
        remove_unpacked_crates(pack_target)
        run(["cargo", "clean", "--locked", *(w for c in workspace_crates() for w in ("-p", c))],
            env=pack_env)
        run(["cargo", "package", "--locked", "--allow-dirty", *scope], env=pack_env)
    if os_name == "Windows":
        smoke_run(built("filegen"), built("fileset"), built("irsync"))
        smoke_cmd_stand_ins()


def job_deny():
    """Known vulnerabilities, unmaintained or yanked crates, licenses,
    sources and duplicate crate versions, as set in deny.toml, for the
    platforms irsync is built for. An exception in deny.toml that no longer
    matches anything fails too, so it gets removed."""
    run(["cargo", "deny", "--locked", "check", "-D", "advisory-not-detected", "-D", "unmatched-skip",
         "-D", "unnecessary-skip"])


def job_deny_license_check():
    """The licenses of every crate in Cargo.lock, whatever platform it is
    built for."""
    run(["cargo", "deny", "--locked", "--config", "deny-license-check.toml", "check", "licenses"])


# The tests of the workflows and of the release scripts in .github/scripts.
# PyYAML comes from .github/scripts/tests/uv.lock, pinned by hash. --locked:
# a lock out of date fails the run; it is never resolved afresh. On every
# core, in that project's Python, which has PyYAML (#1078).
SCRIPT_TESTS = ["uv", "run", "--locked", "--project", ".github/scripts/tests",
                "python", "tools/run-unittests.py", "-s", ".github/scripts/tests"]


def job_script_tests():
    """The tests alone, for CI's windows-scripts job: its runner needs no
    actionlint and no zizmor, which find the same on every system."""
    run(SCRIPT_TESTS)


def job_workflows():
    """The workflow rules, including the supply chain policy in
    .github/scripts/tests/test_workflow_policy.py, then actionlint and
    zizmor, which looks for security problems. zizmor reads the findings to
    ignore, each with its reason, from .github/zizmor.yml. --offline: no
    GitHub API calls, so no token is needed and a run here and on GitHub
    finds the same."""
    run(SCRIPT_TESTS)
    # actionlint's own shellcheck run is off: it would also lint the
    # generated release.yml.
    run(["actionlint", "-shellcheck=", "-pyflakes="])
    run(["zizmor", "--offline", ".github/workflows"])


# A first line that names sh, bash or dash.
SHEBANG = re.compile(rb"^#!.*[/ ](ba|da)?sh( |$)")


def first_line(path):
    """A file's first line, without its newline and without NUL bytes."""
    try:
        with open(path, "rb") as f:
            return f.readline().rstrip(b"\n").replace(b"\0", b"")
    except OSError:
        return b""


def job_shell_scripts():
    """Every tracked shell script: the ones named *.sh or *.bash, and any other file
    whose first line starts sh, bash or dash (the git hooks, test fixtures,
    the installer template). A deliberate exception is turned off on its own
    line, with the reason next to it."""
    listed = subprocess.run(["git", "ls-files", "-z"], stdout=subprocess.PIPE).stdout
    files = []
    for name in (os.fsdecode(n) for n in listed.split(b"\0") if n):
        if name.endswith((".sh", ".bash")):
            files.append(name)
        elif os.path.isfile(name) and not os.path.islink(name) and SHEBANG.search(first_line(name)):
            files.append(name)
    run(["shellcheck", *files])


def fuzz_targets():
    """The fuzz targets: fuzz/fuzz_targets/NAME.rs."""
    return sorted(f[:-3] for f in os.listdir("fuzz/fuzz_targets") if f.endswith(".rs"))


# The seeds that a crate's own tests read too. They live in that crate,
# because cargo package packs only what is inside it (#771).
CRATE_SEEDS = {
    "manifest": "crates/fileset/testdata/fuzz-seeds",
    "pbwalk": "crates/pbwalk/testdata/fuzz-seeds",
}


def fuzz_seeds(target):
    """The folder with the seeds of a fuzz target."""
    return CRATE_SEEDS.get(target, f"fuzz/seeds/{target}")


def fuzz_target_triple():
    """The target the fuzz targets build for. cargo-fuzz picks the one it
    was itself built for, and its release binary for Linux is a musl build,
    which the address sanitizer does not support."""
    return lines_after(output(["rustup", "run", nightly, "rustc", "-vV"]), "host: ")


def job_web_app():
    """The web admin panel, a workspace of its own in web/: formatting,
    clippy for the host (the tests) and for WebAssembly (the page), its
    tests, its dependencies against deny.toml (duplicate versions aside:
    Dioxus brings its own, and none of them reach the irsync binary), and
    a fresh build compared with the one checked in."""
    web = ["--manifest-path", "web/Cargo.toml"]
    run(["cargo", "fmt", *web, "--all", "--check"])
    run(["cargo", "clippy", "--locked", *web, "--workspace", "--all-targets", "--", "-D", "warnings"])
    run(["cargo", "clippy", "--locked", *web, "-p", "irsync-web-app", "--target",
         "wasm32-unknown-unknown", "--", "-D", "warnings"])
    run(["cargo", "test", "--locked", *web, "--workspace"])
    run(["cargo", "deny", "--locked", *web, "--config", "deny.toml", "check", "advisories", "licenses",
         "sources"])
    run([stand_in("tools/build-web-app.sh"), "--check"])


def job_fuzz_build():
    """Every fuzz target builds, and none fails on its seeds: a target that
    no longer compiles, or a fixed crash that is back, fails here."""
    triple = fuzz_target_triple()
    # cargo fuzz has no --locked and would quietly update a stale
    # fuzz/Cargo.lock; this fails on one instead.
    run_quiet(["cargo", f"+{nightly}", "metadata", "--locked", "--format-version", "1",
               "--manifest-path", "fuzz/Cargo.toml"])
    run(["cargo", f"+{nightly}", "fuzz", "build", "--target", triple])
    for t in fuzz_targets():
        run(["cargo", f"+{nightly}", "fuzz", "run", "--target", triple, t, fuzz_seeds(t), "--",
             "-runs=0"])


def job_fuzz():
    """Each fuzz target for FUZZ_SECONDS. The corpus libFuzzer grows is kept
    in fuzz/corpus/NAME (the nightly workflow caches it); the seeds are read,
    never written. A failing input lands in fuzz/artifacts/NAME. Every target
    runs, also after one has failed."""
    secs = os.environ.get("FUZZ_SECONDS") or "60"
    triple = fuzz_target_triple()
    failed = ""
    for t in fuzz_targets():
        os.makedirs(f"fuzz/corpus/{t}", exist_ok=True)
        if run(["cargo", f"+{nightly}", "fuzz", "run", "--target", triple, t, f"fuzz/corpus/{t}",
                fuzz_seeds(t), "--", f"-max_total_time={secs}", "-timeout=10",
                "-rss_limit_mb=2048"], check=False):
            failed += f" {t}"
    if failed:
        err(f"ci.sh: fuzz targets failed:{failed}; the inputs are in fuzz/artifacts/")
        raise Failed(1)


def job_miri():
    """The tests of each entry in MIRI_PACKAGES under Miri, with the nightly
    in fuzz/rust-toolchain.toml. Every entry runs, also after one has
    failed."""
    failed = ""
    for p in MIRI_PACKAGES:
        # An entry is a package and its arguments.
        if run(["cargo", f"+{nightly}", "miri", "test", "--locked", "-p", *p.split()], check=False):
            failed += f" '{p}'"
    if failed:
        err(f"ci.sh: Miri failed for:{failed}")
        raise Failed(1)


# A test module inside a source file: `#[cfg(test)]`, perhaps more
# attributes, then `mod NAME {` at the same indent, up to its closing `}`.
TEST_MODULE_ATTR = re.compile(r"^(\s*)#\[cfg\(test\)\]\s*$")


def test_module_lines(path):
    """The line numbers, from 1, of the test modules in the source file at
    path: from their #[cfg(test)] to their closing brace. None when the
    file can't be read, so all of it is counted."""
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return set()
    found = set()
    i = 0
    while i < len(lines):
        m = TEST_MODULE_ATTR.match(lines[i])
        if not m:
            i += 1
            continue
        indent = m.group(1)
        j = i + 1
        while j < len(lines) and lines[j].startswith(indent + "#["):
            j += 1
        if j < len(lines) and re.match(re.escape(indent) + r"(pub(\([^)]*\))? )?mod \w+ \{\s*$", lines[j]):
            end = next((k for k in range(j + 1, len(lines)) if lines[k].rstrip() == indent + "}"),
                       len(lines) - 1)
            found.update(range(i + 1, end + 2))
            i = end + 1
        else:
            i += 1
    return found


def drop_test_modules(lcov):
    """lcov, the text of an lcov file, without the lines and functions of
    the test modules inside source files, and with each file's totals
    counted again. A test module runs whenever its tests do, so counting it
    only makes the share look higher."""
    out = []
    for record in lcov.split("end_of_record\n"):
        if not record.strip():
            continue
        lines = record.splitlines()
        source = next((line[3:] for line in lines if line.startswith("SF:")), None)
        skip = test_module_lines(source) if source else set()
        # A function is listed once for each test binary and each generic
        # instance that has it, so its entries can't simply be counted;
        # take off one per test function (by its first line) instead.
        fn_line = {}
        for line in lines:
            if line.startswith("FN:"):
                start, name = line[3:].split(",", 1)
                fn_line[name] = int(start)
        dropped, dropped_hit = set(), set()
        for line in lines:
            if line.startswith("FNDA:"):
                count, name = line[5:].split(",", 1)
                start = fn_line.get(name)
                if start in skip:
                    dropped.add(start)
                    if count != "0":
                        dropped_hit.add(start)
        kept = []
        for line in lines:
            kind, _, rest = line.partition(":")
            if kind in ("FN", "FNDA") and fn_line.get(rest.split(",", 1)[1]) in skip:
                continue
            if kind in ("DA", "BRDA") and int(rest.split(",", 1)[0]) in skip:
                continue
            kept.append(line)
        old = {kind: int(rest) for kind, _, rest in (line.partition(":") for line in lines)
               if kind in ("FNF", "FNH")}
        das = [line[3:].split(",")[1] for line in kept if line.startswith("DA:")]
        brs = [line[5:].split(",")[3] for line in kept if line.startswith("BRDA:")]
        totals = {"FNF": max(0, old.get("FNF", 0) - len(dropped)),
                  "FNH": max(0, old.get("FNH", 0) - len(dropped_hit)),
                  "LF": len(das), "LH": sum(1 for c in das if c != "0"),
                  "BRF": len(brs), "BRH": sum(1 for c in brs if c not in ("0", "-"))}
        out.extend(f"{kind}:{totals[kind]}" if kind in totals else line
                   for line in kept for kind in [line.partition(":")[0]])
        out.append("end_of_record")
    return "\n".join(out) + "\n"


def coverage_summary(lcov):
    """The summary of a coverage run as Markdown, from the text of its lcov
    file: the totals, then a line per crate."""

    def share(covered, count):
        return f"{100 * covered / count:.1f}%" if count else "-"

    crates = {}
    total = {"LF": 0, "LH": 0}
    for record in lcov.split("end_of_record"):
        fields = dict(line.split(":", 1) for line in record.splitlines() if ":" in line)
        if "SF" not in fields:
            continue
        for kind in total:
            total[kind] += int(fields.get(kind, 0))
        name = fields["SF"].replace("\\", "/")
        if os.path.isabs(name) and not os.path.relpath(name, ROOT).startswith(".."):
            name = os.path.relpath(name, ROOT).replace("\\", "/")
        parts = name.strip("/").split("/")
        # crates/NAME/src/...; anything else goes under its first folder.
        crate = parts[parts.index("crates") + 1] if "crates" in parts[:-1] else parts[0]
        have = crates.setdefault(crate, [0, 0])
        have[0] += int(fields.get("LH", 0))
        have[1] += int(fields.get("LF", 0))
    out = ["## Test coverage", "",
           f"The tests run {share(total['LH'], total['LF'])} of the lines ({total['LH']} of {total['LF']}). "
           "The test modules inside source files are not counted.", "",
           "| Crate | Lines | Run by a test | Share |", "| --- | ---: | ---: | ---: |"]
    for crate in sorted(crates):
        covered, count = crates[crate]
        out.append(f"| {crate} | {count} | {covered} | {share(covered, count)} |")
    return "\n".join(out) + "\n"


def job_coverage():
    """Every test, the slow ones too, in a build that counts which lines
    run (cargo-llvm-cov), then the count: target/coverage/summary.md, which
    is also printed, and lcov.info, the per-line data that editors and
    coverage viewers read. Both leave out the test modules inside source
    files (drop_test_modules). It only reports: a low number fails nothing,
    a failing test does. The doc tests are left out (counting them needs a
    nightly), and so is what the netstress tests' fault binaries run: that
    build is in a folder of its own, which the report does not read, and
    counting it moved the total by a hundredth of a percent."""
    out = os.path.join(os.environ.get("CARGO_TARGET_DIR") or "target", "coverage")
    os.makedirs(out, exist_ok=True)
    # What an earlier run recorded and built: --no-report below keeps it
    # otherwise, and the report would count it too.
    run(["cargo", "llvm-cov", "clean", "--workspace"])
    # nextest starts a process per test, and each would write a file of its
    # own, 13 GB in all. With this name the runs of one binary share at
    # most 8 files and add their counts up in them.
    env = dict(os.environ, LLVM_PROFILE_FILE_NAME="irsync-%8m.profraw")
    run(["cargo", "llvm-cov", "nextest", "--no-report", "--locked", "--workspace", "--all-features",
         "--profile", "ci", "--run-ignored", "all"], env=env)
    lcov_path = os.path.join(out, "lcov.info")
    run(["cargo", "llvm-cov", "report", "--lcov", "--output-path", lcov_path])
    with open(lcov_path) as f:
        lcov = drop_test_modules(f.read())
    with open(lcov_path, "w") as f:
        f.write(lcov)
    text = coverage_summary(lcov)
    with open(os.path.join(out, "summary.md"), "w") as f:
        f.write(text)
    print("\n" + text, flush=True)
    # On GitHub, the run's own page shows it.
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as f:
            f.write(text)


# The platform typecheck also checks without the tests. One is enough: what
# a crate's features ask for is the same on all of them.
WITHOUT_TESTS_TARGET = "x86_64-unknown-linux-musl"


def job_typecheck():
    """Clippy for each platform in tools/typecheck-targets, on the whole
    workspace but the crates its line leaves out, through tools/typecheck-target.sh, which needs no C
    compiler for the platform. Every platform runs, also after one has
    failed. It runs nothing, so CI still has to run the tests there."""
    failed = ""
    for target, leave_out in typecheck_lines():
        args = ["--workspace", *[w for c in leave_out for w in ("--exclude", c)]]
        if run([stand_in("tools/typecheck-target.sh"), target, *args, "--all-targets",
                "--all-features"], check=False, stdin=subprocess.DEVNULL):
            failed += f" {target}"
    # Cargo turns on, for every crate, the features any crate in the same
    # build asks for. With --all-targets that includes what the tests ask
    # for, which hid that irsync-engine's test-hooks did not compile without
    # them (#1377). So once more without the tests (#1456).
    if run([stand_in("tools/typecheck-target.sh"), WITHOUT_TESTS_TARGET, "--workspace",
            "--all-features"], check=False, stdin=subprocess.DEVNULL):
        failed += f" {WITHOUT_TESTS_TARGET} (without the tests)"
    if failed:
        err(f"ci.sh: typecheck failed for:{failed}")
        raise Failed(1)


# A change to one of these, or to a crate's Cargo.toml, can change every crate.
EVERY_CRATE = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")

# The programs a crate's unit tests run, by package. `nextest run --lib`
# builds the libraries' tests alone, so quick builds these first: in a new
# worktree nothing else has (#1074).
UNIT_PROGRAMS = {"irsync-stress": ["filegen"]}


def quick_profile():
    """What the quick profile in .config/nextest.toml says: the test files
    it leaves to CI, and how many seconds the others get."""
    with open(".config/nextest.toml", "rb") as f:
        profile = tomllib.load(f)["profile"]["quick"]
    return re.findall(r"\bbinary\((\w+)\)", profile["default-filter"]), int(profile["global-timeout"].rstrip("s"))


def changed_files():
    """The files that differ between the working tree and the commit where
    this branch left `base`, new ones included."""
    start = output(["git", "merge-base", base, "HEAD"])
    paths = output(["git", "diff", "--no-renames", "--name-only", "-z", start])
    paths += output(["git", "ls-files", "--others", "--exclude-standard", "-z"])
    return sorted(set(paths.split("\0")) - {""})


def quick_plan(paths):
    """What a change to PATHS needs: (whether to run clippy, the crates whose
    unit tests run, the integration tests that run as (crate, file), and
    whether the tests' shared helpers changed)."""
    names = {}
    for d in os.listdir("crates"):
        manifest = os.path.join("crates", d, "Cargo.toml")
        if os.path.isfile(manifest):
            with open(manifest, "rb") as f:
                names[d] = tomllib.load(f)["package"]["name"]
    rust, helpers, units, tests = False, False, set(), set()
    for path in paths:
        parts = path.split("/")
        if path in EVERY_CRATE or (parts[0] == "crates" and parts[2:] == ["Cargo.toml"]):
            rust = True
            units |= set(names.values())
        elif parts[0] != "crates" or path.endswith(".md") or parts[1] not in names:
            continue
        elif parts[2] == "tests":
            rust = True
            if parts[3] == "common":
                helpers = True
            elif len(parts) == 4 and path.endswith(".rs") and os.path.isfile(path):
                tests.add((names[parts[1]], parts[3][:-3]))
        else:
            rust = True
            units.add(names[parts[1]])
    return rust, sorted(units), sorted(tests), helpers


def stopped_by_the_limit(report, limit):
    """The tests nextest stopped at its time limit, by its JUnit report, or
    None when the run failed for another reason: a test that failed, or no
    report. A stopped test is an abort that ended at the limit or later; one
    that ended before it crashed."""
    try:
        suites = ElementTree.parse(report).getroot()
    except (OSError, ElementTree.ParseError):
        return None
    start = datetime.datetime.fromisoformat(suites.get("timestamp"))
    stopped = []
    for case in suites.iter("testcase"):
        failure = case.find("failure")
        if failure is None:
            continue
        ended = (datetime.datetime.fromisoformat(case.get("timestamp")) - start).total_seconds() \
            + float(case.get("time"))
        # The report rounds to milliseconds.
        if failure.get("type", "").startswith("test failure") or ended < limit - 0.1:
            return None
        stopped.append(f"{case.get('classname')} {case.get('name')}")
    return stopped or None


class Beside:
    """A command that runs beside the next ones. Its output would mix with
    theirs, so it comes at the end."""

    def __init__(self, cmd, env):
        self.cmd = cmd
        print("\n== " + " ".join(cmd) + "  (beside the next ones; its output comes at the end)", flush=True)
        self.out = tempfile.TemporaryFile("w+", encoding="utf-8", errors="replace")
        self.process = subprocess.Popen(cmd, env=env, stdin=subprocess.DEVNULL, stdout=self.out,
                                        stderr=subprocess.STDOUT)

    def finish(self):
        """Waits for it and prints what it wrote. A failure stops the run."""
        rc = code_of(self.process.wait())
        show(self.cmd)
        self.out.seek(0)
        print(self.out.read(), end="", flush=True)
        self.out.close()
        if rc:
            raise Failed(rc)

    def stop(self):
        self.process.terminate()
        self.process.wait()
        self.out.close()


def job_quick():
    """What a change needs before work goes on (#988). It proves less than
    check does, and says at the end what is left to CI."""
    began = time.monotonic()
    rust, units, tests, helpers = quick_plan(changed_files())
    slow, limit = quick_profile()
    left = [f"the test file {name}, which is slow" for _, name in tests if name in slow]
    tests = [t for t in tests if t[1] not in slow]
    if helpers:
        left.append("the tests that use the changed tests/common")
    # Always the whole workspace with all features, and a filter: with -p the
    # dependencies get other features, and cargo builds them again.
    scope = ["--locked", "--workspace", "--all-features"]
    target = os.environ.get("CARGO_TARGET_DIR") or "target"
    run(["cargo", "fmt", "--all", "--check"])
    clippy = None
    if rust:
        # In a build folder of its own: cargo locks the folder, so in the
        # same one clippy and the test build would wait for each other.
        clippy = Beside(["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--all-features",
                         "--", "-D", "warnings"],
                        dict(os.environ, CARGO_TARGET_DIR=os.path.join(target, "quick-clippy")))
    try:
        quick_tests(scope, units, tests, os.path.join(target, "nextest", "quick", "junit.xml"), limit, left)
    except BaseException:
        if clippy:
            clippy.stop()
        raise
    if clippy:
        clippy.finish()
    if units:
        left.append("the slow unit tests")
    left.append("every other test" if rust else "everything but the formatting")
    if rust:
        left.append("the other systems")
    closing.append(f"ci.sh: quick took {time.monotonic() - began:.0f} s. Left to CI: {'; '.join(left)}.")


def quick_tests(scope, units, tests, report, limit, left):
    """The tests of job_quick. Adds to LEFT what the time limit stopped."""
    if units:
        programs = sorted({p for c in units for p in UNIT_PROGRAMS.get(c, [])})
        if programs:
            # The same scope as the tests, so cargo builds nothing twice.
            run(["cargo", "build", *scope, *(w for p in programs for w in ("--bin", p))])
        run(["cargo", "nextest", "run", *scope, "--profile", "quick-units", "--no-tests", "pass", "--lib",
             "-E", " | ".join(f"package(={c})" for c in units)])
    if tests:
        if os.path.exists(report):
            os.remove(report)
        rc = run(["cargo", "nextest", "run", *scope, "--profile", "quick", "--no-tests", "pass",
                  *(w for name in sorted({name for _, name in tests}) for w in ("--test", name)),
                  "-E", " | ".join(f"binary_id(={c}::{name})" for c, name in tests)], check=False)
        if rc:
            stopped = stopped_by_the_limit(report, limit)
            if stopped is None:
                raise Failed(rc)
            left.append(f"the tests not done after {limit} s (stopped: {', '.join(stopped)}; "
                        "nextest says above how many never started)")


def tar_list(target):
    """The names in a release tarball, printed, as a set of lines."""
    contents = output(["tar", "-tJf", f"target/distrib/irsync-{target}.tar.xz"])
    print(contents, flush=True)
    return set(contents.split("\n"))


def version_of_dist():
    """The version in packaging/dist/dist.toml."""
    with open("packaging/dist/dist.toml") as f:
        for line in f:
            if line.startswith('version = "'):
                return line.split('"')[1]
    return ""


def windows_target():
    """This machine's Windows release target. platform.machine() names the
    Windows architecture (AMD64, ARM64); Git Bash's uname -m does not, as it
    runs emulated on ARM64."""
    machine = platform.machine().upper()
    arch = {"AMD64": "x86_64", "X86_64": "x86_64", "ARM64": "aarch64"}.get(machine, machine.lower())
    return f"{arch}-pc-windows-msvc"


# The offline book, with the man pages as HTML inside it, which every release
# archive holds in doc/book/ (ADR-0051).
HTML_PAGES = ["doc/book/index.html", "doc/book/man/irsync.1.html",
              "doc/book/man/fileset.1.html", "doc/book/man/irsync.toml.5.html"]
# Named in dist-workspace.toml, as dist's auto-includes is off. CHANGELOG.md
# stays out: the release notes are written after the build (ADR-0075).
DOC_FILES = ["README.md", "LICENSE"]


def job_release_build_windows(target):
    """The Windows release build: dist and packaging/dist/build.py, then a
    look inside the zip. build.py has already run irsync.exe and checked that
    both programs carry their C runtime."""
    run([stand_in(".github/scripts/release-yml.sh"), "check"])
    run(["dist", "build", "--artifacts=local", f"--target={target}"])
    print("\n== the zip holds both programs at its top, the book, and no man pages", flush=True)
    path = f"target/distrib/irsync-{target}.zip"
    try:
        with zipfile.ZipFile(path) as z:
            names = set(z.namelist())
    except (OSError, zipfile.BadZipFile) as e:
        err(f"ci.sh: cannot read {path}: {e}")
        raise Failed(1)
    print("\n".join(sorted(names)), flush=True)
    for name in ["irsync.exe", "fileset.exe", *DOC_FILES, *HTML_PAGES]:
        if name not in names:
            err(f"ci.sh: {name} is not in {path}")
            raise Failed(1)
    if "CHANGELOG.md" in names:
        err(f"ci.sh: {path} holds CHANGELOG.md, which is no part of the build")
        raise Failed(1)
    # Windows has no man; the winget manifest links to the online book. dist
    # includes man/ in every archive, so it is there, but empty.
    pages = sorted(n for n in names if n.startswith("man/") and n != "man/")
    if pages:
        err(f"ci.sh: {path} holds man pages: {' '.join(pages)}")
        raise Failed(1)

    unpacked = tempfile.mkdtemp()
    at_exit.append(lambda: shutil.rmtree(unpacked, ignore_errors=True))
    with zipfile.ZipFile(path) as z:
        z.extractall(unpacked)
    release_smoke_run(unpacked)

    print("\n== our PowerShell installer installs from the zip", flush=True)
    # The other Windows zip was not built here; a stand-in fills in its
    # checksum. The installer picks this machine's own.
    other = [t for t in ("aarch64-pc-windows-msvc", "x86_64-pc-windows-msvc") if t != target][0]
    tmp = tempfile.mkdtemp()
    try:
        standin = f"{tmp}/irsync-{other}.zip.sha256"
        with open(standin, "w", newline="\n") as f:
            f.write(f"{0:064d}  irsync-{other}.zip\n")
        shutil.copy(f"target/distrib/irsync-{target}.zip.sha256", tmp)
        run([sys.executable, "packaging/installer/build-installer.py", tmp, f"{tmp}/irsync-installer.ps1"])
        # Its own user PATH key, so the test never touches yours, and a
        # profile of its own: the installer ends with irsync setup, which
        # must make its key there, not in your profile. A Documents folder of
        # its own too, for the PowerShell profiles it adds a line to.
        key = f"Software\\irsync-ci-{os.getpid()}"
        env = dict(os.environ, LOCALAPPDATA=f"{tmp}\\local",
                   APPDATA=f"{tmp}\\roaming", USERPROFILE=f"{tmp}\\profile",
                   IRSYNC_INSTALLER_ARCHIVE_DIR=os.path.abspath("target/distrib"),
                   IRSYNC_INSTALLER_ENVIRONMENT_KEY=f"HKCU:\\{key}",
                   IRSYNC_INSTALLER_DOCUMENTS=f"{tmp}\\documents")
        for d in ("local", "roaming", "profile", "documents"):
            os.mkdir(f"{tmp}/{d}")
        try:
            run(["pwsh", "-NoProfile", "-NonInteractive", "-File", f"{tmp}/irsync-installer.ps1", "-Yes"],
                env=env)
            reported = output([f"{tmp}/local/Programs/irsync/irsync.exe", "--version"])
            if version_of_dist() not in reported:
                err(f"ci.sh: the installed irsync reports '{reported}'")
                raise Failed(1)
            print(reported, flush=True)
            if not os.path.isfile(f"{tmp}/profile/.irsync/id_ed25519"):
                err("ci.sh: the installer's irsync setup made no client key in the test profile")
                raise Failed(1)
            # Tab completion from the real programs, loaded by the profile.
            with open(f"{tmp}/local/Programs/irsync/shell/irsync.ps1", encoding="utf-8-sig") as f:
                completers = f.read()
            for name in ("irsync", "fileset"):
                if f"-CommandName '{name}'" not in completers:
                    err(f"ci.sh: the installer wrote no PowerShell completion for {name}")
                    raise Failed(1)
            if not os.path.isfile(f"{tmp}/documents/PowerShell/profile.ps1"):
                err("ci.sh: the installer added no line to the PowerShell 7 profile")
                raise Failed(1)
        finally:
            subprocess.run(["reg", "delete", f"HKCU\\{key}", "/f"], stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    print("\n== the PowerShell installer's own tests", flush=True)
    run([sys.executable, "-m", "unittest", "discover", "-s", "packaging/tests",
         "-p", "test_installer_ps1.py"])


def job_release_build():
    """The release build itself (dist and packaging/dist/build.sh), so a
    broken release build shows up before a tag is pushed."""
    if os_name == "Windows":
        job_release_build_windows(os.environ.get("CI_RELEASE_TARGET") or windows_target())
        return
    target = os.environ.get("CI_RELEASE_TARGET") or f"{uname('-m')}-unknown-linux-musl"
    # release.yml must be what release-yml.sh makes from dist-workspace.toml.
    run([".github/scripts/release-yml.sh", "check"])
    run(["dist", "build", "--artifacts=local", f"--target={target}"])
    print("\n== the tarball holds both binaries, the man pages and the book", flush=True)
    contents = tar_list(target)
    man = ["man/man1/irsync.1", "man/man1/fileset.1", "man/man5/irsync.toml.5"]
    for name in ["irsync", "fileset", *DOC_FILES, *man, *HTML_PAGES]:
        if f"irsync-{target}/{name}" not in contents:
            err(f"ci.sh: irsync-{target}/{name} is not in the tarball")
            raise Failed(1)
    if f"irsync-{target}/CHANGELOG.md" in contents:
        err("ci.sh: the tarball holds CHANGELOG.md, which is no part of the build")
        raise Failed(1)

    # The pages as this runner's pandoc built them: its version differs
    # from runner to runner, and tools/ci.sh check does not run on all of
    # them for a pull request. The same checks as tools/tests.
    print("\n== the pages in the tarball are clean for mandoc and groff", flush=True)
    pages = tempfile.mkdtemp()
    rc = call(["tar", "-xJf", f"target/distrib/irsync-{target}.tar.xz", "-C", pages])
    if rc:
        raise Failed(rc)
    for page in man:
        page = f"{pages}/irsync-{target}/{page}"
        if call(["mandoc", "-T", "lint", "-W", "warning", page]):
            err(f"ci.sh: mandoc warns about {page}")
            shutil.rmtree(pages, ignore_errors=True)
            raise Failed(1)
        r = subprocess.run(["groff", "-k", "-t", "-man", "-Tutf8", "-ww", "-z", page],
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                           errors="replace")
        warnings = [l for l in r.stdout.rstrip("\n").split("\n")
                    if l and "cannot adjust line" not in l]
        if warnings:
            err("\n".join(warnings[:20]))
            err(f"ci.sh: groff warns about {page}")
            shutil.rmtree(pages, ignore_errors=True)
            raise Failed(1)
    shutil.rmtree(pages, ignore_errors=True)

    unpacked = tempfile.mkdtemp()
    at_exit.append(lambda: shutil.rmtree(unpacked, ignore_errors=True))
    run(["tar", "-xJf", f"target/distrib/irsync-{target}.tar.xz", "-C", unpacked])
    release_smoke_run(f"{unpacked}/irsync-{target}")
    old_kernel_smoke_run(f"{unpacked}/irsync-{target}")

    print("\n== our installer installs from the tarball", flush=True)
    tmp = tempfile.mkdtemp()
    # The release has all three checksums; here only the target was built,
    # so stand-ins fill in the others. dist's global build (the release's
    # build-global-artifacts job) writes the installer, the formula, the
    # source tarball and sha256.sum; with the stand-ins they are not the
    # release's, so they go too.
    standins = []
    for archive in ("aarch64-apple-darwin.tar.xz", "aarch64-unknown-linux-musl.tar.xz",
                    "x86_64-unknown-linux-musl.tar.xz", "aarch64-pc-windows-msvc.zip",
                    "x86_64-pc-windows-msvc.zip"):
        path = f"target/distrib/irsync-{archive}.sha256"
        if not os.path.isfile(path):
            with open(path, "w", newline="\n") as f:
                f.write(f"{0:064d}  irsync-{archive}\n")
            standins.append(path)
    global_ = ["irsync-installer.sh", "target/distrib/irsync-installer.sh",
               "irsync-installer.ps1", "target/distrib/irsync-installer.ps1",
               "target/distrib/irsync.rb", "target/distrib/source.tar.gz",
               "target/distrib/source.tar.gz.sha256", "target/distrib/sha256.sum"]

    def remove(paths):
        for p in paths:
            try:
                os.remove(p)
            except FileNotFoundError:
                pass

    def clean_up():
        shutil.rmtree(tmp, ignore_errors=True)
        remove([*standins, *global_])

    remove(global_)
    if call(["packaging/installer/build-installer.sh", "target/distrib", f"{tmp}/irsync-installer.sh"]):
        clean_up()
        raise Failed(1)
    # dist runs the same generator, as an extra artifact. The copy it puts
    # in target/distrib must be the one we built.
    try:
        run(["dist", "build", "--artifacts=global"])
    except Failed:
        clean_up()
        raise Failed(1)
    try:
        same = filecmp.cmp("target/distrib/irsync-installer.sh", f"{tmp}/irsync-installer.sh",
                           shallow=False)
    except OSError:
        same = False
    if not same:
        err("ci.sh: dist's global build did not produce our irsync-installer.sh")
        clean_up()
        raise Failed(1)
    remove([*standins, *global_])
    os.mkdir(f"{tmp}/home")
    # The installer ends with irsync setup: with HOME here and no XDG
    # directories of yours, its key and state go under the temporary home.
    # No ZDOTDIR of yours either: the installer adds a line to the zsh
    # startup file there.
    env = {k: v for k, v in os.environ.items()
           if k not in ("XDG_CONFIG_HOME", "XDG_STATE_HOME", "ZDOTDIR")}
    env.update(HOME=f"{tmp}/home", IRSYNC_INSTALLER_ARCHIVE_DIR=f"{os.getcwd()}/target/distrib")
    # --yes: setup asks nothing, also when this runs in a terminal.
    if call(["sh", f"{tmp}/irsync-installer.sh", "--yes"], env=env, stdin=subprocess.DEVNULL):
        shutil.rmtree(tmp, ignore_errors=True)
        raise Failed(1)
    version = ""
    with open("packaging/dist/dist.toml") as f:
        for line in f:
            if line.startswith('version = "'):
                version = line.split('"')[1]
                break
    try:
        r = subprocess.run([f"{tmp}/home/.local/bin/irsync", "--version"], stdout=subprocess.PIPE,
                           text=True)
        reports = r.returncode == 0 and version in r.stdout
    except OSError:
        reports = False
    if not version or not reports:
        err(f"ci.sh: the installed irsync does not report version '{version}'")
        shutil.rmtree(tmp, ignore_errors=True)
        raise Failed(1)
    if not os.path.isfile(f"{tmp}/home/.config/irsync/id_ed25519"):
        err("ci.sh: the installer's irsync setup made no client key in the temporary home")
        shutil.rmtree(tmp, ignore_errors=True)
        raise Failed(1)
    # man finds the pages through the bin directory on PATH (the sibling
    # ../share/man), as it does for a user. Each page must be under the temp
    # home, so a system page cannot satisfy the check.
    env = {k: v for k, v in os.environ.items() if k != "MANPATH"}
    env.update(HOME=f"{tmp}/home", PATH=f"{tmp}/home/.local/bin:{os.environ.get('PATH', '')}")
    for page in ("irsync", "fileset", "irsync.toml"):
        r = subprocess.run(["man", "-w", page], env=env, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, text=True)
        found = r.stdout.rstrip("\n") if r.returncode == 0 else ""
        if not found.startswith(f"{tmp}/home/"):
            err(f"ci.sh: man -w {page} does not find the installed page: '{found}'")
            shutil.rmtree(tmp, ignore_errors=True)
            raise Failed(1)
    shutil.rmtree(tmp, ignore_errors=True)


# What FreeBSD's uname -m says, and the target irsync is built for there.
FREEBSD_TARGETS = {"amd64": "x86_64-unknown-freebsd", "arm64": "aarch64-unknown-freebsd"}


# The tests freebsd-build runs on a FAT32 volume, as a filter for cargo test:
# the module crates/irsync-platform/src/dir_tests/fat.rs.
FREEBSD_FAT_TESTS = "dir_tests::fat::"
# And of how FreeBSD reports its UDP sockets, which no other system can show
# either (#1355): the module crates/irsync-platform/src/unix/udp.rs.
FREEBSD_UDP_TESTS = "unix::udp::"


def job_freebsd_build():
    """The FreeBSD tarball, for this machine's CPU. dist cannot build on
    FreeBSD yet, so this runs the release build script itself and packs its
    two binaries the way dist would. GitHub runs it in freebsd.yml, which
    prerelease-extra.yml calls (Tier 3, ADR-0043).

    FreeBSD is built, not tested, with one exception (#1304): what its
    msdosfs driver answers, which irsync-platform has to know and no other
    system can show. Where IRSYNC_TEST_FAT32 names a folder on a FAT32
    volume, as freebsd-vm.sh sets it, the tests in FREEBSD_FAT_TESTS run on
    it first; where it is not set, a line says they were left out. Then, with or without that volume,
    those in FREEBSD_UDP_TESTS (#1355). A wrong answer stops the build."""
    target = FREEBSD_TARGETS[uname("-m")]
    if os.environ.get("IRSYNC_TEST_FAT32"):
        run(["cargo", "test", "--locked", "-p", "irsync-platform", "--all-features", "--", FREEBSD_FAT_TESTS])
    else:
        print(f"\n== skipping {FREEBSD_FAT_TESTS}: IRSYNC_TEST_FAT32 names no folder on a FAT32 volume", flush=True)
    run(["cargo", "test", "--locked", "-p", "irsync-platform", "--all-features", "--", FREEBSD_UDP_TESTS])
    run(["env", f"CARGO_DIST_TARGET={target}", "packaging/dist/build.sh"])
    run(["packaging/tarball.sh", target, "packaging/dist", "target/distrib"])
    check_tarball(target)


# The arm64 FreeBSD tarball, cross-built on Linux (#718). Its system root,
# the headers and libraries irsync links against, is FreeBSD's own base
# system for arm64, pinned by its SHA-256 (from the release's MANIFEST). It
# is the newest FreeBSD 14: the binaries ask for no libc function newer than
# FBSD_1.7, which every FreeBSD 14 has. When the release reaches its end of
# life, FreeBSD moves it to the archive, the second address; it serves the
# same file, over plain http, which the hash makes safe.
FREEBSD_CROSS_TARGET = "aarch64-unknown-freebsd"
FREEBSD_BASE_RELEASE = "14.5-RELEASE"
FREEBSD_BASE_SHA256 = "4b7a61ed4ddbd598b5048d5800898ba0d43dcba4cdb12ba58302e0202eaa26aa"
FREEBSD_BASE_URLS = [
    "https://download.freebsd.org/releases/arm64/{release}/base.txz",
    "http://ftp-archive.freebsd.org/pub/FreeBSD-Archive/old-releases/arm64/{release}/base.txz",
]
# What the build needs of base.txz: libc and the other libraries, the C
# start-up files and the headers.
FREEBSD_BASE_PARTS = ["./lib", "./usr/lib", "./usr/include"]


def freebsd_sysroot():
    """The system root for FREEBSD_CROSS_TARGET, in the target directory,
    downloaded and unpacked on the first run. A root that is there was
    unpacked from the pinned base.txz: it is moved into place only once it
    is whole."""
    base = os.path.join(os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target"),
                        "freebsd-sysroot")
    root = os.path.join(base, f"{FREEBSD_BASE_RELEASE}-arm64-{FREEBSD_BASE_SHA256[:12]}")
    if os.path.isdir(root):
        print(f"\n== the FreeBSD {FREEBSD_BASE_RELEASE} arm64 system root is in {root}", flush=True)
        return root
    os.makedirs(base, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="sysroot-", dir=base)
    try:
        txz = os.path.join(tmp, "base.txz")
        for url in FREEBSD_BASE_URLS:
            if run(["curl", "-fsSL", "--retry", "3", "-o", txz, url.format(release=FREEBSD_BASE_RELEASE)],
                   check=False) == 0:
                break
        else:
            err(f"ci.sh: could not download FreeBSD {FREEBSD_BASE_RELEASE}'s base.txz for arm64")
            raise Failed(1)
        h = hashlib.sha256()
        with open(txz, "rb") as f:
            for block in iter(lambda: f.read(1 << 20), b""):
                h.update(block)
        if h.hexdigest() != FREEBSD_BASE_SHA256:
            err(f"ci.sh: base.txz has SHA-256 {h.hexdigest()}, not the pinned {FREEBSD_BASE_SHA256}")
            raise Failed(1)
        unpacked = os.path.join(tmp, "root")
        os.mkdir(unpacked)
        # FreeBSD's tar records file flags, which GNU tar does not know.
        run(["tar", "--warning=no-unknown-keyword", "-xJf", txz, "-C", unpacked, *FREEBSD_BASE_PARTS])
        os.rename(unpacked, root)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return root


def freebsd_cross_env(root):
    """The environment that builds FREEBSD_CROSS_TARGET with clang and lld
    against root. cc-rs compiles the C code (aws-lc, the bundled SQLite,
    blake3) with CC_* and CFLAGS_*, and rustc links through clang, which
    then calls ld.lld."""
    if " " in root:
        # RUSTFLAGS splits at spaces.
        err(f"ci.sh: freebsd-cross needs a checkout path without spaces, not {root}")
        raise Failed(1)
    t = FREEBSD_CROSS_TARGET.replace("-", "_")
    # clang's target names the FreeBSD release, 14 for 14.5-RELEASE.
    clang_target = FREEBSD_CROSS_TARGET + FREEBSD_BASE_RELEASE.split(".")[0]
    flags = f"--target={clang_target} --sysroot={root}"
    link = [f"--target={clang_target}", f"--sysroot={root}", "-fuse-ld=lld"]
    return {
        **os.environ,
        f"CC_{t}": "clang",
        f"CXX_{t}": "clang++",
        f"CFLAGS_{t}": flags,
        f"CXXFLAGS_{t}": flags,
        f"CARGO_TARGET_{t.upper()}_LINKER": "clang",
        f"CARGO_TARGET_{t.upper()}_RUSTFLAGS": " ".join(f"-C link-arg={a}" for a in link),
        # packaging/dist/build.py checks the binaries instead of running them.
        "IRSYNC_CROSS_BUILD": "1",
    }


def check_tarball(target):
    """The release tarball of target holds both binaries, the man pages and
    the book."""
    print("\n== the tarball holds both binaries, the man pages and the book", flush=True)
    contents = tar_list(target)
    for name in ("irsync", "fileset", "man/man1/irsync.1", "man/man1/fileset.1",
                 "man/man5/irsync.toml.5", *HTML_PAGES):
        if f"irsync-{target}/{name}" not in contents:
            err(f"ci.sh: irsync-{target}/{name} is not in the tarball")
            raise Failed(1)


def job_freebsd_cross():
    """The arm64 FreeBSD tarball, built on Linux: no GitHub runner can run an
    arm64 FreeBSD VM at full speed (#718). The same build script and packing
    as freebsd-build, so the tarballs cannot be told apart. The binaries never
    run here: build.py checks that they are arm64 FreeBSD programs of this
    version instead. prerelease-extra.yml runs it (Tier 3, ADR-0043)."""
    target = FREEBSD_CROSS_TARGET
    env = freebsd_cross_env(freebsd_sysroot())
    run(["env", f"CARGO_DIST_TARGET={target}", "packaging/dist/build.sh"], env=env)
    run(["packaging/tarball.sh", target, "packaging/dist", "target/distrib"])
    check_tarball(target)


def main(argv):
    global os_name, nightly, base, monitor
    outside_uv()
    os.chdir(ROOT)
    os_name = uname("-s")
    # Git Bash, MSYS2 and Cygwin name their Windows version, e.g.
    # MINGW64_NT-10.0-26100.
    if os_name.startswith(("MINGW", "MSYS", "CYGWIN")):
        os_name = "Windows"

    # The jobs as one string, as the shell script kept them: named ones each
    # after a space.
    jobs = ""
    base = None
    args = iter(argv)
    for arg in args:
        if arg in ("-h", "--help"):
            print(__doc__.strip("\n"))
            return 0
        if arg == "--base":
            base = next(args, None)
            if not base:
                err("ci.sh: --base needs a branch or a commit")
                return 2
        elif arg in JOBS:
            jobs += f" {arg}"
        else:
            err(f"ci.sh: unknown job '{arg}' (jobs: {' '.join(ALL_JOBS)} freebsd-build freebsd-cross script-tests fuzz miri typecheck quick coverage web-app)")
            return 2
    if base is None:
        base = "origin/main"
    elif jobs.split() != ["quick"]:
        err("ci.sh: --base goes with the job quick, and only with it")
        return 2
    if not jobs:
        jobs = " ".join(ALL_JOBS)
        if os_name == "Windows":
            jobs = "check"
            print("ci.sh: on Windows only check runs", flush=True)
        elif os_name == "FreeBSD":
            jobs = "workflows shell-scripts deny deny-license-check check freebsd-build"
            print("ci.sh: leaving out fuzz-build and release-build, which run on Linux only", flush=True)
        elif os_name != "Linux":
            jobs = "workflows shell-scripts deny deny-license-check check"
            print("ci.sh: leaving out fuzz-build and release-build, which run on Linux only", flush=True)

    # The nightly the fuzz targets and Miri use: the one pin in the repository.
    with open("fuzz/rust-toolchain.toml") as f:
        m = re.search(r'^channel = "(.*)"$', f.read(), re.M)
    nightly = m.group(1) if m else ""

    # Find every missing tool before the first job starts, not minutes in.
    for job in jobs.split():
        globals()["needs_" + job.replace("-", "_")]()
    if missing:
        return 1

    monitor = ci_usage.start()
    if monitor:
        at_exit.append(monitor.stop)
    for job in jobs.split():
        print(f"\n==== {job}", flush=True)
        if monitor:
            monitor.start_job(job)
        globals()["job_" + job.replace("-", "_")]()
    print(f"\nci.sh: passed:{jobs}", flush=True)
    for line in closing:
        print(line, flush=True)
    return 0


def run_main(argv):
    """main, with the clean-up at the end whatever happens, as a trap on
    EXIT did."""
    try:
        return main(argv)
    except Failed as e:
        return e.code
    except KeyboardInterrupt:
        return 130
    finally:
        for f in reversed(at_exit):
            f()


if __name__ == "__main__":
    sys.exit(run_main(sys.argv[1:]))
