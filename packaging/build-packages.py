#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Turn the Linux release archives into .deb and .rpm packages, with nfpm
(packaging/nfpm.yaml).

ARCHIVES holds irsync-<arch>-unknown-linux-musl.tar.xz for x86_64 and
aarch64. OUT gets irsync_VERSION_<arch>.deb and irsync-VERSION-1.<arch>.rpm.

The tab completion scripts (ADR-0054) come from `irsync completions SHELL`
and `fileset completions SHELL`, run once from the first archive whose
programs run on this machine: they are the same on every CPU.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
# Rust triple arch, deb arch, rpm arch.
ARCHES = [("x86_64", "amd64", "x86_64"), ("aarch64", "arm64", "aarch64")]
PAGES = ["man1/irsync.1", "man1/fileset.1", "man5/irsync.toml.5"]
# Each shell's completion script: its folder and the file name for a program.
# zsh's folder differs (ZSH_DIRS).
COMPLETIONS = {"bash": ("bash", "{}"), "zsh": ("zsh", "_{}"), "fish": ("fish", "{}.fish")}
PROGRAMS = ["irsync", "fileset"]
# Where zsh looks for completion functions: Debian's vendor-completions,
# Fedora's site-functions.
ZSH_DIRS = {"deb": "/usr/share/zsh/vendor-completions", "rpm": "/usr/share/zsh/site-functions"}
# The offline book (tools/build-book.sh), packed as a whole; these must be in it.
BOOK = ["index.html", "man/irsync.1.html", "man/fileset.1.html", "man/irsync.toml.5.html"]


def fail(msg):
    print(f"build-packages.sh: {msg}", file=sys.stderr)
    sys.exit(1)


def find_binary_dir(top):
    """The directory under top that holds irsync: the archive has one top-level
    directory, and none is all right too."""
    for dirpath, _, names in sorted(os.walk(top)):
        if "irsync" in names and os.path.isfile(os.path.join(dirpath, "irsync")):
            return dirpath
    return None


def write_completions(bin_dir, dest):
    """Writes each program's completion scripts into dest/SHELL/. False when
    a program does not run here, as one built for another CPU."""
    for shell, (sub, name) in COMPLETIONS.items():
        os.makedirs(os.path.join(dest, sub), exist_ok=True)
        for prog in PROGRAMS:
            try:
                r = subprocess.run([os.path.join(bin_dir, prog), "completions", shell],
                                   capture_output=True, check=False)
            except OSError:
                return False
            if r.returncode or not r.stdout:
                return False
            path = os.path.join(dest, sub, name.format(prog))
            with open(path, "wb") as f:
                f.write(r.stdout)
            os.chmod(path, 0o644)
    return True


def main(argv):
    p = argparse.ArgumentParser(prog="build-packages.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("archives", metavar="ARCHIVES")
    p.add_argument("version", metavar="VERSION")
    p.add_argument("out", metavar="OUT")
    a = p.parse_args(argv)
    os.makedirs(a.out, exist_ok=True)
    out = os.path.abspath(a.out)
    with tempfile.TemporaryDirectory() as work:
        bin_dirs = {}
        for triple_arch, _, _ in ARCHES:
            archive = os.path.join(a.archives, f"irsync-{triple_arch}-unknown-linux-musl.tar.xz")
            if not os.path.isfile(archive):
                fail(f"missing {archive}")
            d = os.path.join(work, triple_arch)
            os.makedirs(d)
            with tarfile.open(archive) as tar:
                tar.extractall(d, filter="data")
            bin_dir = find_binary_dir(d)
            if bin_dir is None or not os.path.isfile(os.path.join(bin_dir, "fileset")):
                fail(f"{archive}: irsync and fileset not found")
            bin_dirs[triple_arch] = bin_dir
            # The man pages sit next to the binaries. Compress them here, without
            # a name or timestamp (gzip -n), so the same input gives the same bytes.
            man_dir = os.path.join(d, "man-gz")
            for page in PAGES:
                src = os.path.join(bin_dir, "man", page)
                if not os.path.isfile(src):
                    fail(f"{archive}: man/{page} not found")
                os.makedirs(os.path.join(man_dir, os.path.dirname(page)), exist_ok=True)
                with open(os.path.join(man_dir, page + ".gz"), "wb") as f:
                    subprocess.run(["gzip", "-9n", "-c", src], stdout=f, check=True)
            # The offline book, with the man pages inside it, in doc/book/.
            for page in BOOK:
                if not os.path.isfile(os.path.join(bin_dir, "doc", "book", page)):
                    fail(f"{archive}: doc/book/{page} not found")
            # Folders 0755, files 0644, whatever the archive says: the
            # package installs the tree with the modes it has here.
            for top, dirs, files in os.walk(os.path.join(bin_dir, "doc", "book")):
                os.chmod(top, 0o755)
                for f in files:
                    os.chmod(os.path.join(top, f), 0o644)
        # The completion scripts, after every archive passed its checks.
        completions = os.path.join(work, "completions")
        if not any(write_completions(b, completions) for b in bin_dirs.values()):
            fail("could not run irsync completions and fileset completions from any "
                 "archive; build the packages on x86_64 or aarch64 Linux")
        for triple_arch, deb_arch, rpm_arch in ARCHES:
            bin_dir = bin_dirs[triple_arch]
            man_dir = os.path.join(work, triple_arch, "man-gz")
            env = dict(os.environ, IRSYNC_VERSION=a.version, IRSYNC_ARCH=deb_arch,
                       IRSYNC_BIN_DIR=bin_dir, IRSYNC_MAN_DIR=man_dir,
                       IRSYNC_BOOK_DIR=os.path.join(bin_dir, "doc", "book"),
                       IRSYNC_COMPLETIONS_DIR=completions)
            config = os.path.join(HERE, "nfpm.yaml")
            for packager, release, target in [
                    ("deb", "", f"irsync_{a.version}_{deb_arch}.deb"),
                    ("rpm", "1", f"irsync-{a.version}-1.{rpm_arch}.rpm")]:
                subprocess.run(["nfpm", "package", "--config", config, "--packager", packager,
                                "--target", os.path.join(out, target)],
                               env=dict(env, IRSYNC_RELEASE=release,
                                        IRSYNC_ZSH_DIR=ZSH_DIRS[packager]), check=True)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except subprocess.CalledProcessError as e:
        print(f"build-packages.sh: {e.cmd[0]} failed with exit {e.returncode}", file=sys.stderr)
        sys.exit(1)
