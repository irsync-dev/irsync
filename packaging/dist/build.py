#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Build script for the generic `irsync` dist package (see dist.toml).

cargo dist runs this, through build.sh, from packaging/dist with
CARGO_DIST_TARGET set to the target triple. It builds the `irsync` and
`fileset` crates from the repo root, copies both binaries here (where dist
picks up a generic package's binaries), builds the man pages, and refuses to
hand over a broken binary. Every target also gets the offline book in
doc/book/, the man pages inside it (ADR-0051): the one in IRSYNC_BOOK_DIR,
as tools/build-book.sh left it, when that is set (the release builds it once,
on Linux), else one built here. Windows, which has no man, gets the man
pages with its own text (#546).
On a release-* or candidate-* branch the Mac binaries are signed and notarized
(macos_signing.py, ADR-0048).
With IRSYNC_CROSS_BUILD=1 (tools/ci.sh freebsd-cross) it builds for another
system and cannot run the binaries: it checks their ELF headers and the
version instead.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib

import macos_signing

PKG_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(os.path.dirname(PKG_DIR))


class Fail(Exception):
    pass


def run(cmd, **kw):
    r = subprocess.run(cmd, **kw)
    if r.returncode:
        # The tool has said what went wrong; pass its exit on.
        sys.exit(r.returncode)


def with_pandoc(env):
    """env, with pandoc's folder on PATH if pandoc is not there yet. On
    Windows release.yml installs it with Chocolatey, whose pandoc package runs
    pandoc's own installer: it adds the folder to the PATH of later processes,
    not to that of the step that runs this."""
    if shutil.which("pandoc", path=env.get("PATH")) or os.name != "nt":
        return env
    for base in (env.get("ProgramFiles"), env.get("LOCALAPPDATA")):
        if base and os.path.isfile(os.path.join(base, "Pandoc", "pandoc.exe")):
            return dict(env, PATH=os.path.join(base, "Pandoc") + os.pathsep + env.get("PATH", ""))
    return env


def check_book(path, platform, version):
    """Refuses a book (tools/build-book.sh's OUTDIR) for another platform or
    version than this build's."""
    try:
        with open(os.path.join(path, "book.json"), encoding="utf-8") as f:
            info = json.load(f)
    except (OSError, ValueError) as e:
        raise Fail(f"{path} is not a book from tools/build-book.sh: {e}") from None
    if info.get("platform") != platform:
        raise Fail(f"{path} holds the book for {info.get('platform')}, "
                   f"this build is for {platform}")
    if info.get("version") != version:
        raise Fail(f"{path} holds the book of {info.get('version')}, "
                   f"this build is of {version}")
    if not os.path.isfile(os.path.join(path, "book", "index.html")):
        raise Fail(f"{path} has no book/index.html")


# The targets a cross build may make (IRSYNC_CROSS_BUILD=1), each with what
# its ELF header says: the OS (EI_OSABI) and the CPU (e_machine).
CROSS_TARGETS = {"aarch64-unknown-freebsd": (9, 183)}


def check_cross_binary(path, target):
    """path is a 64-bit little-endian ELF program for target."""
    osabi, machine = CROSS_TARGETS[target]
    with open(path, "rb") as f:
        head = f.read(20)
    name = os.path.basename(path)
    if len(head) < 20 or head[:4] != b"\x7fELF" or head[4] != 2 or head[5] != 1:
        raise Fail(f"{name} is not a 64-bit little-endian ELF file")
    got = (head[7], int.from_bytes(head[18:20], "little"))
    if got != (osabi, machine):
        raise Fail(f"{name} is for OS ABI {got[0]} and machine {got[1]}, "
                   f"not {osabi} and {machine} ({target})")


def kernel_headers(target):
    """A folder with the Linux kernel's headers alone, for a musl target.
    musl-gcc sees only musl's own headers. Without <linux/random.h> aws-lc
    leaves out its way back to /dev/urandom, and irsync then aborts on kernels
    older than 3.17, which have no getrandom (#1420). Links to the kernel's
    three folders, not /usr/include itself: that holds glibc's headers too.
    The folder keeps its name from build to build, so cargo sees the same
    CFLAGS and does not compile the C code again."""
    include = os.environ.get("IRSYNC_KERNEL_INCLUDE", "/usr/include")
    # Debian and Ubuntu keep asm/ in a folder for each CPU, others do not.
    multiarch = target.split("-")[0] + "-linux-gnu"
    asm = os.path.join(include, multiarch, "asm")
    if not os.path.isdir(asm):
        asm = os.path.join(include, "asm")
    sources = {"linux": os.path.join(include, "linux"),
               "asm-generic": os.path.join(include, "asm-generic"), "asm": asm}
    for needed in (os.path.join(sources["linux"], "random.h"), sources["asm-generic"], asm):
        if not os.path.exists(needed):
            raise Fail(f"{needed} not found: {target} needs the Linux kernel headers "
                       "(linux-libc-dev on Debian and Ubuntu)")
    out = os.path.join(REPO_ROOT, "target", "kernel-headers", target)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    for name, source in sources.items():
        os.symlink(source, os.path.join(out, name))
    return out


def cargo_env(name):
    """The value .cargo/config.toml gives the environment variable name, or "".
    Cargo leaves a variable alone that is already set, so whoever sets one of
    those has to put the file's value in as well."""
    try:
        with open(os.path.join(REPO_ROOT, ".cargo", "config.toml"), "rb") as f:
            return tomllib.load(f).get("env", {}).get(name, "")
    except FileNotFoundError:
        return ""


def build(target):
    with open(os.path.join(PKG_DIR, "dist.toml"), "rb") as f:
        version = str(tomllib.load(f).get("package", {}).get("version", ""))
    if not version:
        raise Fail(f"no version found in {os.path.join(PKG_DIR, 'dist.toml')}")

    # Before the build, so a missing secret or a wrong book fails in
    # seconds, not after it.
    windows = target.endswith("-windows-msvc")
    platform = "windows" if windows else "unix"
    given = os.environ.get("IRSYNC_BOOK_DIR")
    if given:
        check_book(given, platform, version)
    try:
        if macos_signing.required(os.environ):
            if not target.endswith("-apple-darwin"):
                raise Fail(f"IRSYNC_MACOS_SIGNING=required, but {target} is not a Mac target")
            macos_signing.settings(os.environ)
    except macos_signing.SigningError as e:
        raise Fail(str(e)) from None

    cross = os.environ.get("IRSYNC_CROSS_BUILD") == "1"
    if cross and target not in CROSS_TARGETS:
        raise Fail(f"IRSYNC_CROSS_BUILD=1, but {target} is not a cross build target "
                   f"({', '.join(CROSS_TARGETS)})")

    run(["rustup", "target", "add", target])

    # dist sets CC=gcc and CXX=g++ for a generic build. cc-rs, which compiles
    # the C code in our dependencies (bundled SQLite, aws-lc), takes a plain CC
    # for every target, so for musl it would compile with glibc headers and
    # the link would fail. Without them cc-rs picks the compiler for the
    # target (musl-gcc from musl-tools), just as in CI.
    env = {k: v for k, v in os.environ.items() if k not in ("CC", "CXX")}

    # The kernel's headers, for aws-lc's way back to /dev/urandom (#1420).
    if target.endswith("-linux-musl"):
        name = "CFLAGS_" + target.replace("-", "_")
        # Together with what .cargo/config.toml sets, which jemalloc needs on arm64.
        given_flags = env.get(name, cargo_env(name))
        env[name] = f"{given_flags} -isystem {kernel_headers(target)}".strip()

    # On Windows, put the C runtime into the programs (crt-static), so they
    # run without Microsoft's Visual C++ Redistributable installed. RUSTFLAGS
    # applies to the target only, as --target is given: build scripts stay as
    # they are.
    if windows:
        env["RUSTFLAGS"] = (env.get("RUSTFLAGS", "") + " -C target-feature=+crt-static").strip()
    exe = ".exe" if windows else ""

    # Run from the repo root, a real git checkout, so esh-version bakes in
    # the commit and its date (ADR-0040). Default features only: never netsim or test-hooks.
    # CI's monitor asks for the build time of each crate (tools/ci_usage.py).
    timings = ["--timings"] if os.environ.get("IRSYNC_CARGO_TIMINGS") == "1" else []
    run(["cargo", "build", "--locked", "--profile", "dist", "--target", target,
         "-p", "irsync", "-p", "fileset", *timings], cwd=REPO_ROOT, env=env)

    out = os.path.join(REPO_ROOT, "target", target, "dist")
    for b in ("irsync", "fileset"):
        shutil.copy(os.path.join(out, b + exe), os.path.join(PKG_DIR, b + exe))

    # The man pages come from the book (tools/build-man.sh), into man/ here.
    # include = ["packaging/dist/man"] in dist-workspace.toml puts that
    # directory in the archive. Windows has no man, and the winget manifest
    # links to the online book, so there man/ stays empty: dist cannot leave
    # an include out for one target, and stops when it is missing.
    shutil.rmtree(os.path.join(PKG_DIR, "man"), ignore_errors=True)
    # Windows cannot start a .sh file; the .cmd stand-in runs the same program.
    build_man = os.path.join(REPO_ROOT, "tools", "build-man.cmd" if os.name == "nt" else "build-man.sh")
    if windows:
        os.mkdir(os.path.join(PKG_DIR, "man"))
    else:
        run([build_man, os.path.join(PKG_DIR, "man")])
    # The offline book, with the man pages as HTML inside it, in doc/book/
    # (include = ["packaging/dist/doc"]): the installers put it next to the
    # programs, and irsync man --html opens its man pages. The Windows man
    # pages carry what the book marks for Windows.
    doc = os.path.join(PKG_DIR, "doc")
    shutil.rmtree(doc, ignore_errors=True)
    os.mkdir(doc)
    if given:
        shutil.copytree(os.path.join(given, "book"), os.path.join(doc, "book"))
    else:
        build_book = os.path.join(REPO_ROOT, "tools",
                                  "build-book.cmd" if os.name == "nt" else "build-book.sh")
        with tempfile.TemporaryDirectory() as tmp:
            run([build_book, "--platform", platform, tmp], env=with_pandoc(os.environ))
            check_book(tmp, platform, version)
            shutil.copytree(os.path.join(tmp, "book"), os.path.join(doc, "book"))

    if target.endswith("-linux-musl"):
        for b in ("irsync", "fileset"):
            info = subprocess.run(["file", "-L", b], cwd=PKG_DIR, capture_output=True,
                                  text=True, check=True).stdout.strip()
            if "statically linked" not in info and "static-pie linked" not in info:
                raise Fail(f"{b} is not statically linked: {info}")

    # A program that needs the C runtime DLLs names them in its imports.
    if windows:
        for b in ("irsync", "fileset"):
            with open(os.path.join(PKG_DIR, b + exe), "rb") as f:
                data = f.read().lower()
            for dll in (b"vcruntime140.dll", b"msvcp140.dll", b"ucrtbase.dll",
                        b"api-ms-win-crt-"):
                if dll in data:
                    raise Fail(f"{b}{exe} needs {dll.decode()}: the C runtime is not built in")

    # The Mac builds of a release-* or candidate-* branch are signed and notarized
    # (ADR-0048, macos_signing.py); elsewhere this only says it skipped.
    if target.endswith("-apple-darwin"):
        try:
            macos_signing.sign_and_notarize(
                [os.path.join(PKG_DIR, b) for b in ("irsync", "fileset")], os.environ)
        except macos_signing.SigningError as e:
            raise Fail(str(e)) from None

    # A cross build (tools/ci.sh freebsd-cross) cannot run what it built, so
    # it checks the files instead: programs for the target, of this version.
    if cross:
        for b in ("irsync", "fileset"):
            check_cross_binary(os.path.join(PKG_DIR, b), target)
        with open(os.path.join(PKG_DIR, "irsync"), "rb") as f:
            if version.encode() not in f.read():
                raise Fail(f"irsync does not contain its version {version}")
        print(f"build.sh: cross-built irsync {version} for {target}; it was not run")
        return

    # Every other release runner builds for its own platform, so the binary
    # runs here. On a Mac this also runs the signed binary once.
    reported = subprocess.run([os.path.join(PKG_DIR, "irsync" + exe), "--version"],
                              capture_output=True, text=True, check=True).stdout.strip()
    if "unknown" in reported:
        raise Fail(f"irsync --version reports an unknown build: {reported}")
    if version not in reported:
        raise Fail(f"irsync --version ({reported}) does not contain {version}")
    print(f"build.sh: built {reported}")


def main(argv):
    p = argparse.ArgumentParser(prog="build.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.parse_args(argv)
    target = os.environ.get("CARGO_DIST_TARGET")
    if not target:
        print("build.sh: CARGO_DIST_TARGET must be set (dist sets it)", file=sys.stderr)
        return 1
    try:
        build(target)
    except (Fail, OSError, subprocess.CalledProcessError, tomllib.TOMLDecodeError,
            macos_signing.SigningError) as e:
        print(f"build.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
