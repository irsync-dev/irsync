"""Tests for packaging/tarball.sh, which packs a release-style tarball."""
import hashlib
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "packaging", "tarball.sh")

T = "x86_64-unknown-freebsd"
PAGES = ["man/man1/fileset.1", "man/man1/irsync.1", "man/man5/irsync.toml.5"]
# The offline book (tools/build-book.sh), with the man pages inside it.
HTML = ["doc/book/index.html", "doc/book/man/fileset.1.html", "doc/book/man/irsync.1.html",
        "doc/book/man/irsync.toml.5.html", "doc/book/theme/irsync.css"]


class TarballTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="tarball-sh-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.bin = os.path.join(self.tmp, "bin")
        os.mkdir(self.bin)
        for name in ["irsync", "fileset"]:
            path = os.path.join(self.bin, name)
            with open(path, "w") as f:
                f.write(f"#!/bin/sh\necho {name}\n")
            os.chmod(path, 0o755)
        # The man pages, where packaging/dist/build.sh leaves them.
        for page in PAGES:
            path = os.path.join(self.bin, page)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write(".TH TEST 1\n")
        for page in HTML:
            path = os.path.join(self.bin, page)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write("<title>test</title>\n")
        # Not created here: the script makes it.
        self.out = os.path.join(self.tmp, "out")

    def run_script(self, *args):
        return subprocess.run([SCRIPT, *args], capture_output=True, text=True)

    def run_ok(self, *args):
        r = self.run_script(*args)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r

    def test_layout_matches_the_release_tarballs(self):
        self.run_ok(T, self.bin, self.out)
        with tarfile.open(os.path.join(self.out, f"irsync-{T}.tar.xz")) as tar:
            # On macOS this also checks that tar added no "._name" entries
            # for the files' extended attributes.
            files = sorted(m.name for m in tar.getmembers() if m.isfile())
            self.assertEqual(files, [f"irsync-{T}/{n}" for n in
                                     ["LICENSE", "README.md"] + HTML + ["fileset", "irsync"] + PAGES])
            for n in ["irsync", "fileset"]:
                self.assertTrue(tar.getmember(f"irsync-{T}/{n}").mode & 0o111)

    def test_sha256_file_names_the_tarball(self):
        self.run_ok(T, self.bin, self.out)
        name = f"irsync-{T}.tar.xz"
        with open(os.path.join(self.out, name), "rb") as f:
            digest = hashlib.sha256(f.read()).hexdigest()
        with open(os.path.join(self.out, name + ".sha256")) as f:
            self.assertEqual(f.read(), f"{digest}  {name}\n")

    def test_missing_binary_fails_and_leaves_nothing(self):
        os.remove(os.path.join(self.bin, "fileset"))
        r = self.run_script(T, self.bin, self.out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("tarball.sh:", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.out, f"irsync-{T}.tar.xz")))

    def test_missing_man_pages_fail_and_leave_nothing(self):
        shutil.rmtree(os.path.join(self.bin, "man"))
        r = self.run_script(T, self.bin, self.out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("tarball.sh:", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.out, f"irsync-{T}.tar.xz")))

    def test_missing_book_fails_and_leaves_nothing(self):
        shutil.rmtree(os.path.join(self.bin, "doc"))
        r = self.run_script(T, self.bin, self.out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("doc/book/index.html", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.out, f"irsync-{T}.tar.xz")))

    def test_missing_html_pages_fail_and_leave_nothing(self):
        os.remove(os.path.join(self.bin, "doc", "book", "man", "irsync.1.html"))
        r = self.run_script(T, self.bin, self.out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("book/man/irsync.1.html", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.out, f"irsync-{T}.tar.xz")))

    def test_wrong_argument_count_fails(self):
        r = self.run_script(T)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("tarball.sh:", r.stderr)


if __name__ == "__main__":
    unittest.main()
