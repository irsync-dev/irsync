#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Pack irsync-TARGET.tar.xz, laid out like the tarballs dist puts on a
release: one folder, irsync-TARGET, with irsync, fileset, the man pages
(man/) and the offline book with the man pages inside it (doc/book/),
README.md and LICENSE. Writes irsync-TARGET.tar.xz.sha256 next to it.

BIN_DIR holds the two built binaries, the man pages in man/ and the book
in doc/book/, as packaging/dist/build.sh leaves them. OUT_DIR is created if needed.

`tools/ci.sh freebsd-build` runs this: dist cannot build on FreeBSD yet, so
the FreeBSD build packs its own tarball. The release targets don't use it;
dist packs those.
"""
import argparse
import hashlib
import os
import shutil
import sys
import tarfile
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The man pages, and the offline book with the man pages inside it
# (tools/build-book.sh): the whole doc/ folder is packed, these must be in it.
PAGES = ["man/man1/irsync.1", "man/man1/fileset.1", "man/man5/irsync.toml.5",
         "doc/book/index.html", "doc/book/man/irsync.1.html", "doc/book/man/fileset.1.html",
         "doc/book/man/irsync.toml.5.html"]


def die(msg):
    print(f"tarball.sh: {msg}", file=sys.stderr)
    sys.exit(1)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        self.print_usage(sys.stderr)
        die(message)


def main(argv):
    p = Parser(prog="tarball.sh", description=__doc__,
               formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("target", metavar="TARGET")
    p.add_argument("bin_dir", metavar="BIN_DIR")
    p.add_argument("out_dir", metavar="OUT_DIR")
    a = p.parse_args(argv)

    # Check every input before writing anything.
    for b in ("irsync", "fileset"):
        path = os.path.join(a.bin_dir, b)
        if not os.path.isfile(path):
            die(f"{path} not found")
        if not os.access(path, os.X_OK):
            die(f"{path} is not executable")
    for page in PAGES:
        if not os.path.isfile(os.path.join(a.bin_dir, page)):
            die(f"{os.path.join(a.bin_dir, page)} not found")
    for doc in ("README.md", "LICENSE"):
        if not os.path.isfile(os.path.join(ROOT, doc)):
            die(f"{os.path.join(ROOT, doc)} not found")

    name = f"irsync-{a.target}"
    with tempfile.TemporaryDirectory() as stage:
        top = os.path.join(stage, name)
        os.mkdir(top)
        for src in (os.path.join(a.bin_dir, "irsync"), os.path.join(a.bin_dir, "fileset"),
                    os.path.join(ROOT, "README.md"), os.path.join(ROOT, "LICENSE")):
            shutil.copy2(src, top)
        shutil.copytree(os.path.join(a.bin_dir, "man"), os.path.join(top, "man"))
        shutil.copytree(os.path.join(a.bin_dir, "doc"), os.path.join(top, "doc"))
        # Pack in the temp folder and move the result over, so a failed run
        # leaves no half-written tarball. Python writes the archive itself, so
        # macOS's tar adds no "._name" entries for extended attributes.
        packed = os.path.join(stage, name + ".tar.xz")
        with tarfile.open(packed, "w:xz") as tar:
            tar.add(top, arcname=name)
        with open(packed, "rb") as f:
            digest = hashlib.sha256(f.read()).hexdigest()
        os.makedirs(a.out_dir, exist_ok=True)
        shutil.move(packed, os.path.join(a.out_dir, name + ".tar.xz"))
    # The format `sha256sum -c` reads.
    with open(os.path.join(a.out_dir, name + ".tar.xz.sha256"), "w") as f:
        f.write(f"{digest}  {name}.tar.xz\n")
    print(f"tarball.sh: wrote {os.path.join(a.out_dir, name + '.tar.xz')}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
