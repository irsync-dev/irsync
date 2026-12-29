"""Tests for tools/build-book.sh, which builds the offline book every
release ships (ADR-0051): the whole book as mdbook makes it, readable from
disk, with the man pages as pages of its own.

They need mdbook, mdbook-d2 and d2 at the versions in site.yml, and pandoc.
A missing tool skips them, unless BOOK_TESTS_REQUIRED=1, which makes it a
failure.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_build_man import ROOT, VERSION, read  # noqa: E402

SCRIPT = os.path.join(ROOT, "tools", "build-book.cmd" if os.name == "nt" else "build-book.sh")
PAGES = ["irsync.1", "fileset.1", "irsync.toml.5"]
_HREF = re.compile(r'(?:href|src)="([^"]*)"')


def setUpModule():
    missing = [t for t in ("mdbook", "mdbook-d2", "d2", "vl-convert", "pandoc") if shutil.which(t) is None]
    if missing:
        if os.environ.get("BOOK_TESTS_REQUIRED") == "1":
            raise AssertionError(f"required tools missing: {', '.join(missing)}")
        raise unittest.SkipTest(f"tools not installed: {', '.join(missing)}")


def build(out, *args):
    return subprocess.run([SCRIPT, *args, out], capture_output=True, text=True)


def pages(tree):
    for top, _, files in os.walk(tree):
        for f in files:
            if f.endswith(".html"):
                yield os.path.join(top, f)


class BookTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="build-book-")
        cls.out = {}
        for platform in ("unix", "windows"):
            out = os.path.join(cls.tmp, platform)
            r = build(out, "--platform", platform)
            if r.returncode:
                raise AssertionError(f"build-book.sh --platform {platform} failed:\n{r.stderr}")
            cls.out[platform] = out

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def tree(self, platform="unix"):
        return os.path.join(self.out[platform], "book")

    def test_the_whole_book(self):
        tree = self.tree()
        for page in ("index.html", "introduction.html", "reference/configuration.html",
                     "contributing/website.html", "toc.html"):
            self.assertTrue(os.path.isfile(os.path.join(tree, page)), page)
        self.assertTrue(any(f.startswith("searchindex") for f in os.listdir(tree)))
        self.assertIn(f"irsync {VERSION}" if ".dev" not in VERSION else "unreleased",
                      read(os.path.join(tree, "introduction.html")))

    def test_charts_are_drawn(self):
        page = read(os.path.join(self.tree(), "contributing", "website.html"))
        self.assertIn('class="ir-chart" role="img"', page)
        self.assertNotIn('class="language-vega-lite"', page)

    def test_man_pages_in_the_book(self):
        for name in PAGES:
            page = read(os.path.join(self.tree(), "man", name + ".html"))
            # The book's own page around the man page.
            self.assertIn("theme/irsync", page, name)
            self.assertIn('class="sidebar', page, name)
            self.assertNotIn('id="irsync-man-page"></div>', page, name)
        page = read(os.path.join(self.tree(), "man", "irsync.1.html"))
        self.assertRegex(page, r"<h[12][^>]*>EXIT STATUS</h[12]>")
        self.assertIn('href="irsync.toml.5.html"', page)
        # The sidebar lists them.
        self.assertIn("man/irsync.1.html", read(os.path.join(self.tree(), "toc.html")))

    def test_each_platform_has_its_man_pages(self):
        unix = read(os.path.join(self.tree("unix"), "man", "fileset.1.html"))
        windows = read(os.path.join(self.tree("windows"), "man", "fileset.1.html"))
        self.assertIn("Windows has no <code>man</code>", windows)
        self.assertNotIn("it runs <code>man</code>", windows)
        self.assertIn("it runs <code>man</code>", unix)
        self.assertNotIn("Windows has no <code>man</code>", unix)

    def test_every_local_link_resolves(self):
        for platform in ("unix", "windows"):
            tree = self.tree(platform)
            for page in pages(tree):
                for target in _HREF.findall(read(page)):
                    if re.match(r"^[a-z][a-z0-9+.-]*:", target) or target.startswith("#"):
                        continue
                    path = target.split("#")[0].split("?")[0]
                    if not path:
                        continue
                    self.assertFalse(path.startswith("/"), f"{page}: {target}")
                    full = os.path.normpath(os.path.join(os.path.dirname(page), path))
                    self.assertTrue(full.startswith(tree + os.sep) or full == tree,
                                    f"{page}: {target} leaves the book")
                    self.assertTrue(os.path.exists(full), f"{page}: {target} is missing")

    def test_nothing_only_the_website_needs(self):
        tree = self.tree()
        for name in ("print.html", "404.html", "fonts", "theme/switcher.js"):
            self.assertFalse(os.path.exists(os.path.join(tree, name)), name)
        for page in pages(tree):
            text = read(page)
            self.assertNotIn("window.print", text, page)
            self.assertNotRegex(text, r'<script[^>]*switcher', page)
            self.assertNotIn("/edit/main/", text, page)

    def test_source_links_go_to_github(self):
        page = read(os.path.join(self.tree(), "contributing", "setup.html"))
        self.assertIn("https://github.com/irsync-dev/irsync/blob/", page)
        self.assertNotIn('href="../../tools/', page)

    def test_title_links_to_the_website(self):
        # file:/// has no "/" to go home to.
        js = os.path.join(self.tree(), "theme")
        found = [f for f in os.listdir(js) if f.startswith("offline")]
        self.assertTrue(found, os.listdir(js))
        self.assertIn("https://irsync.org/", read(os.path.join(js, found[0])))

    def test_book_json(self):
        for platform in ("unix", "windows"):
            with open(os.path.join(self.out[platform], "book.json"), encoding="utf-8") as f:
                info = json.load(f)
            self.assertEqual(info["platform"], platform)
            self.assertEqual(info["version"], VERSION)
            self.assertRegex(info["commit"], r"^[0-9a-f]{40}$")

    def test_unknown_platform_fails(self):
        r = build(os.path.join(self.tmp, "x"), "--platform", "beos")
        self.assertNotEqual(r.returncode, 0)


class GivenVersionTests(unittest.TestCase):
    """--version and --commit: the book of a version named on the command
    line, built where there is no git checkout, as from a source archive."""

    COMMIT = "0123456789abcdef0123456789abcdef01234567"

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="build-book-given-")
        # The checkout's files, as a source archive has them: no .git.
        cls.src = os.path.join(cls.tmp, "src")
        files = subprocess.run(["git", "-C", ROOT, "ls-files", "-z", "--cached", "--others",
                                "--exclude-standard"], capture_output=True, check=True
                               ).stdout.decode().split("\0")
        for name in filter(None, files):
            path = os.path.join(ROOT, name)
            if os.path.isfile(path):
                dest = os.path.join(cls.src, name)
                os.makedirs(os.path.dirname(dest), exist_ok=True)
                shutil.copy2(path, dest)
        cls.script = os.path.join(cls.src, os.path.relpath(SCRIPT, ROOT))
        cls.out = os.path.join(cls.tmp, "out")
        cls.result = cls.run_in_copy(cls.out, "--version", "9.8.7", "--commit", cls.COMMIT)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    @classmethod
    def run_in_copy(cls, out, *args):
        env = dict(os.environ, IRSYNC_MAN_DATE="2026-01-02")
        return subprocess.run([cls.script, *args, out], capture_output=True, text=True,
                              env=env, cwd=cls.src)

    def test_builds_without_git(self):
        self.assertEqual(self.result.returncode, 0, self.result.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.src, ".git")))

    def test_book_json_says_what_was_given(self):
        with open(os.path.join(self.out, "book.json"), encoding="utf-8") as f:
            info = json.load(f)
        self.assertEqual(info, {"version": "9.8.7", "platform": "unix", "commit": self.COMMIT})

    def test_book_names_the_version(self):
        tree = os.path.join(self.out, "book")
        self.assertIn("irsync 9.8.7", read(os.path.join(tree, "introduction.html")))
        page = read(os.path.join(tree, "contributing", "setup.html"))
        self.assertIn("https://github.com/irsync-dev/irsync/blob/v9.8.7/", page)

    def test_without_git_the_commit_is_needed(self):
        r = self.run_in_copy(os.path.join(self.tmp, "no-commit"), "--version", "9.8.7")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("--commit", r.stderr)

    def test_refuses_a_short_commit(self):
        r = build(os.path.join(self.tmp, "short"), "--commit", "0123456")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not a full commit", r.stderr)


if __name__ == "__main__":
    unittest.main()
