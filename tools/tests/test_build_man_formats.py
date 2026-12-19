"""Tests for tools/build-man.sh --format book and --format text, and for the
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
# them: build-man.sh --check exits 3 without it. tools/dev-setup.sh installs
# it; CI's Linux check job does too and sets MAN_TEXT_REQUIRED=1, as
# tools/ci.sh check does on a development machine.
PANDOC_PIN = os.path.join(WINDOWS_TEXT, "pandoc-version")
NO_PINNED_PANDOC = 3
HOOK = os.path.join(ROOT, ".githooks", "pre-commit")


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
        cls.book = os.path.join(cls.tmp, "book")
        cls.text = os.path.join(cls.tmp, "text")
        for out, args in ((cls.book, ["--format", "book"]),
                          (cls.text, ["--format", "text", "--platform", "windows"])):
            r = build(SCRIPT, out, *args)
            if r.returncode:
                raise AssertionError(f"build-man.sh {' '.join(args)} failed:\n{r.stderr}")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_book_fragments(self):
        # Pieces that tools/build-book.py puts into the book's man/ pages:
        # no page of their own, the book's page gives head and title.
        self.assertEqual(sorted(os.listdir(self.book)), sorted(p + ".html" for p in PAGES))
        for name in PAGES:
            page = read(os.path.join(self.book, name + ".html"))
            for tag in ("<html", "<head", "<body", "<style", "<title"):
                self.assertNotIn(tag, page, name)
        page = read(os.path.join(self.book, "irsync.1.html"))
        self.assertRegex(page, r"<h[23][^>]*>EXIT STATUS</h[23]>")

    def test_book_sections_sit_under_the_page_title(self):
        # The book's page gives the title, "irsync(1)", as its one <h1>; the
        # man sections are the headings under it.
        for name in PAGES:
            page = read(os.path.join(self.book, name + ".html"))
            self.assertNotIn("<h1", page, name)
            self.assertRegex(page, r'^<h2[^>]*>NAME</h2>', name)
        # Nothing the man page needs is left as roff.
        self.assertNotIn(".br", re.sub(r"<[^>]+>", "", page).split())

    def test_book_links(self):
        page = read(os.path.join(self.book, "irsync.1.html"))
        # Another man page by its file beside it in man/, the rest of the
        # book by its page in the same offline book; nothing on irsync.org,
        # and no link into the book's sources.
        self.assertIn('href="irsync.toml.5.html"', page)
        self.assertIn('href="../how-to/seed-the-index.html"', page)
        self.assertIn('href="../explanation/', page)
        # SEE ALSO still names the online book itself, but no page of it.
        self.assertNotRegex(page, r'irsync\.org/book/[a-z]')
        self.assertNotRegex(page, r'href="[^"]*\.md[#"]')
        self.assertNotIn("Clean up state: https://", page)

    def test_book_link_keeps_its_anchor(self):
        page = read(os.path.join(self.book, "irsync.1.html"))
        self.assertIn('href="../how-to/run-the-daemon.html#run-the-daemon-as-a-user-service"', page)

    def test_html_is_gone(self):
        r = build(SCRIPT, os.path.join(self.tmp, "x"), "--format", "html")
        self.assertNotEqual(r.returncode, 0)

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

    def needs_pinned_pandoc(self, r):
        """Skips when build-man.sh --check had no pinned pandoc to check with,
        or fails when MAN_TEXT_REQUIRED=1."""
        if r.returncode != NO_PINNED_PANDOC:
            return
        why = r.stderr.strip()
        if os.environ.get("MAN_TEXT_REQUIRED") == "1":
            self.fail(why)
        print(f"skipping: {why}", file=sys.stderr)
        self.skipTest(why)

    def test_windows_text_pages_are_current(self):
        pin = read(PANDOC_PIN).strip()
        r = build(SCRIPT, WINDOWS_TEXT, "--format", "text", "--platform", "windows", "--check")
        self.needs_pinned_pandoc(r)
        self.assertEqual(r.returncode, 0, f"{r.stderr}rebuild them with pandoc {pin}: "
                         "tools/build-man.sh --format text --platform windows crates/irsync-man/pages")

    def test_check_names_a_page_that_differs_and_writes_nothing(self):
        pages = tempfile.mkdtemp(prefix="build-man-check-")
        self.addCleanup(shutil.rmtree, pages, ignore_errors=True)
        for name in PAGES:
            shutil.copy(os.path.join(WINDOWS_TEXT, name + ".txt"), pages)
        stale = os.path.join(pages, "fileset.1.txt")
        with open(stale, "a") as f:
            f.write("one line too many\n")
        os.remove(os.path.join(pages, "irsync.toml.5.txt"))
        before = sorted(os.listdir(pages))
        r = build(SCRIPT, pages, "--format", "text", "--platform", "windows", "--check")
        self.needs_pinned_pandoc(r)
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("fileset.1.txt is out of date with the book", r.stderr)
        self.assertIn("irsync.toml.5.txt is out of date with the book", r.stderr)
        self.assertNotIn("irsync.1.txt", r.stderr)
        self.assertEqual(sorted(os.listdir(pages)), before)
        with open(stale) as f:
            self.assertTrue(f.read().endswith("one line too many\n"))

    def test_check_without_the_pinned_pandoc_says_so(self):
        # A PATH whose pandoc is another version, and no copy in CARGO_HOME.
        tmp = tempfile.mkdtemp(prefix="build-man-nopin-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        fake = os.path.join(tmp, "pandoc")
        with open(fake, "w") as f:
            f.write("#!/bin/sh\necho pandoc 0.0.1\n")
        os.chmod(fake, 0o755)
        env = dict(os.environ, PATH=tmp + os.pathsep + os.environ["PATH"], CARGO_HOME=tmp)
        r = subprocess.run([SCRIPT, "--format", "text", "--platform", "windows", "--check", WINDOWS_TEXT],
                           capture_output=True, text=True, env=env)
        self.assertEqual(r.returncode, NO_PINNED_PANDOC, r.stderr)
        self.assertIn(f"pandoc {read(PANDOC_PIN).strip()}", r.stderr)
        self.assertIn("tools/dev-setup.sh installs it", r.stderr)

    def test_check_is_for_text_only(self):
        r = build(SCRIPT, WINDOWS_TEXT, "--format", "book", "--check")
        self.assertEqual(r.returncode, 2)
        self.assertIn("--check needs --format text", r.stderr)


@unittest.skipIf(os.name == "nt", "a shell script, run by git")
class PreCommitHookTests(unittest.TestCase):
    """.githooks/pre-commit holds a commit to the same check."""

    def setUp(self):
        self.repo = tempfile.mkdtemp(prefix="pre-commit-")
        self.addCleanup(shutil.rmtree, self.repo, ignore_errors=True)
        copy_inputs(self.repo)
        for rel in ("tools/build-man.sh", ".githooks/pre-commit"):
            os.makedirs(os.path.dirname(os.path.join(self.repo, rel)), exist_ok=True)
            shutil.copy2(os.path.join(ROOT, rel), os.path.join(self.repo, rel))
        shutil.copytree(WINDOWS_TEXT, os.path.join(self.repo, "crates", "irsync-man", "pages"))
        self.git("init", "-q")
        self.git("add", "-A")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "start")

    def git(self, *args):
        subprocess.run(["git", "-C", self.repo, *args], check=True, capture_output=True, text=True)

    def hook(self, **env):
        return subprocess.run([os.path.join(self.repo, ".githooks", "pre-commit")], cwd=self.repo,
                              capture_output=True, text=True, env=dict(os.environ, **env))

    def change(self, rel, text="\nOne more paragraph.\n"):
        with open(os.path.join(self.repo, rel), "a") as f:
            f.write(text)
        self.git("add", rel)

    def skip_without_pinned_pandoc(self, r):
        if "can only be checked with pandoc" in r.stderr:
            if os.environ.get("MAN_TEXT_REQUIRED") == "1":
                self.fail(r.stderr)
            self.skipTest("needs the pinned pandoc")

    def test_a_commit_that_touches_no_input_passes_at_once(self):
        os.makedirs(os.path.join(self.repo, "crates", "x"))
        self.change("crates/x/lib.rs", "fn main() {}\n")
        # No pandoc at all: the hook must not get as far as needing one.
        tools = tempfile.mkdtemp(prefix="pre-commit-path-")
        self.addCleanup(shutil.rmtree, tools, ignore_errors=True)
        for name in ("git", "grep", "sh"):
            os.symlink(shutil.which(name), os.path.join(tools, name))
        r = self.hook(PATH=tools)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stderr, "")

    def test_a_changed_chapter_without_its_pages_is_refused(self):
        self.change("book/src/fileset/reference.md")
        r = self.hook()
        self.skip_without_pinned_pandoc(r)
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("pre-commit: crates/irsync-man/pages/fileset.1.txt is out of date with the book", r.stderr)
        self.assertIn("tools/build-man.sh --format text --platform windows crates/irsync-man/pages", r.stderr)
        self.assertNotIn("irsync.1.txt", r.stderr)

    def test_a_changed_chapter_with_its_pages_passes(self):
        self.change("book/src/fileset/reference.md")
        r = subprocess.run([os.path.join(self.repo, "tools", "build-man.sh"), "--format", "text",
                            "--platform", "windows", os.path.join(self.repo, "crates", "irsync-man", "pages")],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.git("add", "crates/irsync-man/pages")
        r = self.hook()
        self.skip_without_pinned_pandoc(r)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_what_is_staged_counts_not_the_working_tree(self):
        # The chapter is staged; the rebuilt pages are in the tree, unstaged.
        self.change("book/src/fileset/reference.md")
        subprocess.run([os.path.join(self.repo, "tools", "build-man.sh"), "--format", "text",
                        "--platform", "windows", os.path.join(self.repo, "crates", "irsync-man", "pages")],
                       capture_output=True, text=True, check=True)
        r = self.hook()
        self.skip_without_pinned_pandoc(r)
        self.assertEqual(r.returncode, 1, r.stderr)

    def test_without_the_pinned_pandoc_it_refuses_and_says_how(self):
        self.change("packaging/man/fileset.md")
        tmp = tempfile.mkdtemp(prefix="pre-commit-nopin-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        fake = os.path.join(tmp, "pandoc")
        with open(fake, "w") as f:
            f.write("#!/bin/sh\necho pandoc 0.0.1\n")
        os.chmod(fake, 0o755)
        r = self.hook(PATH=tmp + os.pathsep + os.environ["PATH"], CARGO_HOME=tmp)
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f"can only be checked with pandoc {read(PANDOC_PIN).strip()}", r.stderr)
        self.assertIn("tools/dev-setup.sh installs it", r.stderr)


if __name__ == "__main__":
    unittest.main()
