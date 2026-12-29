"""Tests of check.py's check of the page of dist.irsync.org. The page itself
is tested in test_pages.py."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check  # noqa: E402

class CheckDistTests(unittest.TestCase):
    def setUp(self):
        self.site = Path(tempfile.mkdtemp())
        (self.site / "book").mkdir()
        (self.site / "book/index.html").write_text('<h1 id="top">b</h1>', encoding="utf-8")
        self.dist = Path(tempfile.mkdtemp())
        (self.dist / "beta").mkdir()
        (self.dist / "beta/style.css").write_text("", encoding="utf-8")

    def write(self, html_):
        (self.dist / "beta/index.html").write_text(html_, encoding="utf-8")

    def test_good_links_pass(self):
        self.write('<link href="style.css"><a href="https://irsync.org/book/">b</a>'
                   '<a href="irsync.asc">k</a><a href="https://github.com/x">g</a>')
        self.assertEqual(check.check_dist_links(self.site, self.dist), [])

    def test_a_missing_page_on_irsync_org_fails(self):
        self.write('<a href="https://irsync.org/nope/">x</a>')
        self.assertTrue(check.check_dist_links(self.site, self.dist))

    def test_a_missing_file_next_to_the_page_fails(self):
        self.write('<link href="tokens.css">')
        self.assertEqual(check.check_dist_links(self.site, self.dist),
                         ["dist/beta/index.html: tokens.css: no such file"])

    def test_no_page_fails(self):
        self.assertTrue(check.check_dist_links(self.site, self.dist))


if __name__ == "__main__":
    unittest.main()
