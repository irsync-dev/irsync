"""Tests for tools/build-man.sh --format html and --format text, and for the
platform blocks of packaging/man/filter.lua.

These need pandoc only, not mandoc, so they also run on Windows. A missing
pandoc skips them, unless MAN_TESTS_REQUIRED=1, which makes it a failure.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_build_man import DATE, ROOT, VERSION, copy_inputs, read  # noqa: E402

# Windows cannot start a .sh file; the .cmd stand-in runs the same program.
STAND_IN = os.path.join("tools", "build-man.cmd" if os.name == "nt" else "build-man.sh")
SCRIPT = os.path.join(ROOT, STAND_IN)
PAGES = ["irsync.1", "fileset.1", "irsync.toml.5"]
WINDOWS_TEXT = os.path.join(ROOT, "crates", "irsync-man", "pages")
# Another pandoc version wraps and indents plain text differently, so the
# checked-in pages can only be compared with output of the version that made
# them. CI's Linux check job installs it and sets MAN_TEXT_REQUIRED=1.
PANDOC_PIN = os.path.join(WINDOWS_TEXT, "pandoc-version")


def pandoc_version():
    out = subprocess.run(["pandoc", "--version"], capture_output=True, text=True).stdout
    words = out.split("\n", 1)[0].split()
    return words[1] if len(words) > 1 else ""


def setUpModule():
    if shutil.which("pandoc") is None:
        if os.environ.get("MAN_TESTS_REQUIRED") == "1":
            raise AssertionError("required tool missing: pandoc")
        raise unittest.SkipTest("tool not installed: pandoc")


def build(script, out, *args):
    env = dict(os.environ, IRSYNC_MAN_DATE=DATE)
    return subprocess.run([script, *args, out], capture_output=True, text=True, env=env)


class FormatTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="build-man-formats-")
        cls.html = os.path.join(cls.tmp, "html")
        cls.text = os.path.join(cls.tmp, "text")
        for out, args in ((cls.html, ["--format", "html"]),
                          (cls.text, ["--format", "text", "--platform", "windows"])):
            r = build(SCRIPT, out, *args)
            if r.returncode:
                raise AssertionError(f"build-man.sh {' '.join(args)} failed:\n{r.stderr}")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_html_pages(self):
        self.assertEqual(sorted(os.listdir(self.html)), sorted(p + ".html" for p in PAGES))
        page = read(os.path.join(self.html, "irsync.1.html"))
        self.assertIn('<h1 class="title">irsync(1)</h1>', page)
        self.assertIn(f"irsync {VERSION}, {DATE}", page)
        self.assertIn("<h1", page)
        self.assertRegex(page, r"<h[12][^>]*>EXIT STATUS</h[12]>")

    def test_html_links(self):
        page = read(os.path.join(self.html, "irsync.1.html"))
        # Another page by its file, the book by its released URL; no link
        # into the book's sources.
        self.assertIn('href="irsync.toml.5.html"', page)
        self.assertIn('href="https://irsync.org/book/how-to/seed-the-index"', page)
        self.assertIn('href="https://irsync.org/book/explanation/', page)
        self.assertNotRegex(page, r'href="[^"]*\.md[#"]')
        # The man page's URL notes are for text only.
        self.assertNotIn("Clean up state: https://", page)
        # Nothing the man page needs is left as roff.
        self.assertNotIn(".br", re.sub(r"<[^>]+>", "", page).split())

    def test_html_is_self_contained(self):
        # It opens from disk, offline: no stylesheet, script or font fetched.
        for name in PAGES:
            page = read(os.path.join(self.html, name + ".html"))
            self.assertNotRegex(page, r'<(link|script)[^>]+(href|src)="https?:', name)

    def test_text_pages(self):
        self.assertEqual(sorted(os.listdir(self.text)), sorted(p + ".txt" for p in PAGES))
        for name in PAGES:
            with open(os.path.join(self.text, name + ".txt"), "rb") as f:
                data = f.read()
            self.assertNotIn(b"\r", data, name)
            text = data.decode("utf-8")
            self.assertTrue(text.startswith("NAME\n"), name)
            for word in ("<div", "</div>", ".TP", "\\f["):
                self.assertNotIn(word, text, name)
            # Neither version nor date: they would make every commit stale.
            self.assertNotIn(DATE, text, name)
        text = read(os.path.join(self.text, "irsync.1.txt"))
        self.assertIn("Clean up state: https://irsync.org/book/how-to/clean-up", text)
        self.assertIn("irsync.toml(5)", text)

    def test_unknown_format_fails(self):
        r = build(SCRIPT, os.path.join(self.tmp, "x"), "--format", "pdf")
        self.assertNotEqual(r.returncode, 0)


class PlatformTests(unittest.TestCase):
    """A chapter's <div class="windows"> and <div class="unix"> blocks."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="build-man-platform-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.tree = os.path.join(self.tmp, "tree")
        copy_inputs(self.tree)
        shutil.copy2(SCRIPT, os.path.join(self.tree, STAND_IN))
        self.script = os.path.join(self.tree, STAND_IN)

    def append(self, text):
        chapter = os.path.join(self.tree, "book/src/reference/limitations.md")
        with open(chapter, "a", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def text(self, platform):
        out = os.path.join(self.tmp, platform)
        r = build(self.script, out, "--format", "text", "--platform", platform)
        self.assertEqual(r.returncode, 0, r.stderr)
        return read(os.path.join(out, "irsync.1.txt"))

    def test_each_platform_keeps_its_own(self):
        self.append('\n<div class="windows">\n\nOnly on Windows, zebra.\n\n</div>\n'
                    '\n<div class="unix">\n\nOnly on Unix, yak.\n\n</div>\n'
                    "\nEverywhere, gnu.\n")
        windows, unix = self.text("windows"), self.text("unix")
        self.assertIn("zebra", windows)
        self.assertNotIn("yak", windows)
        self.assertIn("yak", unix)
        self.assertNotIn("zebra", unix)
        for text in (windows, unix):
            self.assertIn("gnu", text)
            self.assertNotIn("<div", text)
            self.assertNotIn("</div>", text)

    def test_unix_is_the_default(self):
        self.append('\n<div class="windows">\n\nOnly on Windows, zebra.\n\n</div>\n')
        out = os.path.join(self.tmp, "default")
        r = build(self.script, out, "--format", "text")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("zebra", read(os.path.join(out, "irsync.1.txt")))

    def test_unclosed_block_fails(self):
        self.append('\n<div class="windows">\n\nNo end.\n')
        r = build(self.script, os.path.join(self.tmp, "out"), "--format", "text")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("without its </div>", r.stderr)


class CheckedInTextTests(unittest.TestCase):
    """The Windows build of irsync shows the text pages in
    crates/irsync-man/pages; they must match the book."""

    def test_windows_text_pages_are_current(self):
        pin = read(PANDOC_PIN).strip()
        have = pandoc_version()
        if have != pin:
            why = (f"crates/irsync-man/pages was made with pandoc {pin}, "
                   f"and this is pandoc {have}")
            if os.environ.get("MAN_TEXT_REQUIRED") == "1":
                self.fail(why)
            print(f"skipping: {why}", file=sys.stderr)
            self.skipTest(why)
        tmp = tempfile.mkdtemp(prefix="build-man-current-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        r = build(SCRIPT, tmp, "--format", "text", "--platform", "windows")
        self.assertEqual(r.returncode, 0, r.stderr)
        stale = []
        for name in PAGES:
            path = os.path.join(WINDOWS_TEXT, name + ".txt")
            with open(os.path.join(tmp, name + ".txt"), "rb") as f:
                want = f.read()
            try:
                with open(path, "rb") as f:
                    have = f.read()
            except FileNotFoundError:
                have = None
            if have != want:
                stale.append(os.path.relpath(path, ROOT))
        self.assertEqual(stale, [], f"out of date with the book; rebuild them with pandoc {pin}: "
                         "tools/build-man.sh --format text --platform windows crates/irsync-man/pages")


if __name__ == "__main__":
    unittest.main()
