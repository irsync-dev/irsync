"""Tests for repo_page.py, which puts the page of dist.irsync.org into the
packages repo. The page itself is built and tested with the site
(site/tools/dist_page.py, test_dist_page.py). They need no tools, so they run
everywhere."""
import os
import sys
import tempfile
import unittest

PKG = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, PKG)
import repo_page  # noqa: E402


def write(path, text=""):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


class RepoPageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.pages = os.path.join(tmp.name, "pages")
        self.out = os.path.join(tmp.name, "out")
        for channel in repo_page.CHANNELS:
            for name in repo_page.PAGE_FILES:
                write(os.path.join(self.pages, channel, name), f"{channel} {name}")
            write(os.path.join(self.pages, channel, "fonts", "a.woff2"), channel)
        os.makedirs(self.out)

    def test_copies_the_page_of_the_channel(self):
        repo_page.write_page(self.out, "stable", self.pages)
        for name in repo_page.PAGE_FILES:
            self.assertEqual(read(os.path.join(self.out, name)), f"stable {name}")
        self.assertEqual(os.listdir(os.path.join(self.out, "fonts")), ["a.woff2"])

    def test_removes_what_the_old_page_loaded(self):
        write(os.path.join(self.out, "tokens.css"))
        write(os.path.join(self.out, "fonts", "old.woff2"))
        write(os.path.join(self.out, "irsync.asc"), "key")
        repo_page.write_page(self.out, "beta", self.pages)
        self.assertFalse(os.path.exists(os.path.join(self.out, "tokens.css")))
        self.assertEqual(os.listdir(os.path.join(self.out, "fonts")), ["a.woff2"])
        self.assertEqual(read(os.path.join(self.out, "irsync.asc")), "key")

    def test_a_missing_page_fails_before_writing(self):
        os.remove(os.path.join(self.pages, "alpha", "style.css"))
        with self.assertRaisesRegex(ValueError, "no style.css"):
            repo_page.write_page(self.out, "alpha", self.pages)
        self.assertEqual(os.listdir(self.out), [])

    def test_the_channel_is_the_most_stable_with_a_package(self):
        self.assertIsNone(repo_page.channel_of(self.out))
        write(os.path.join(self.out, "rpm", "alpha", "x86_64", "irsync-0.2.0~alpha.1.rpm"))
        self.assertEqual(repo_page.channel_of(self.out), "alpha")
        write(os.path.join(self.out, "apt", "pool", "beta", "i", "irsync", "irsync_0.2.0~beta.1_amd64.deb"))
        self.assertEqual(repo_page.channel_of(self.out), "beta")
        write(os.path.join(self.out, "apt", "pool", "main", "i", "irsync", "irsync_0.2.0_amd64.deb"))
        self.assertEqual(repo_page.channel_of(self.out), "stable")

    def test_cli_picks_the_channel_from_the_packages(self):
        write(os.path.join(self.out, "rpm", "beta", "aarch64", "irsync.rpm"))
        self.assertEqual(repo_page.main(["--pages", self.pages, self.out]), 0)
        self.assertEqual(read(os.path.join(self.out, "index.html")), "beta index.html")


if __name__ == "__main__":
    unittest.main()
