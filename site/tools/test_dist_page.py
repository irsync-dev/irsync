"""Tests of dist_page.py, the page of dist.irsync.org, and of check.py's
check of it."""

import html
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check  # noqa: E402
import dist_page  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


def commands(page):
    """The text of the terminal strips, as a reader sees it."""
    return [html.unescape(re.sub(r"<[^>]+>", "", pre))
            for pre in re.findall(r"<pre>(.*?)</pre>", page, re.S)]


class DistPageTests(unittest.TestCase):
    def setUp(self):
        self.out = Path(tempfile.mkdtemp())
        dist_page.build(ROOT / "site/dist", ROOT / "site/parts", self.out)

    def page(self, channel):
        return (self.out / channel / "index.html").read_text(encoding="utf-8")

    def test_one_page_per_channel(self):
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), ["alpha", "beta", "stable"])

    def test_the_commands_are_for_the_channel(self):
        for channel, repo in (("stable", "irsync.repo"), ("beta", "irsync-beta.repo"),
                              ("alpha", "irsync-alpha.repo")):
            with self.subTest(channel):
                apt, dnf = commands(self.page(channel))
                self.assertEqual(apt, f"""\
$ sudo install -d /etc/apt/keyrings
$ sudo curl -fsSL https://dist.irsync.org/irsync.gpg -o /etc/apt/keyrings/irsync.gpg
$ echo "deb [signed-by=/etc/apt/keyrings/irsync.gpg] https://dist.irsync.org/apt {channel} main" \\
  | sudo tee /etc/apt/sources.list.d/irsync.list
$ sudo apt update
$ sudo apt install irsync""")
                self.assertEqual(dnf, f"""\
$ sudo curl -fsSL https://dist.irsync.org/{repo} -o /etc/yum.repos.d/{repo}
$ sudo dnf install irsync""")

    def test_the_beta_note_goes_away_with_the_first_stable_release(self):
        for channel in ("beta", "alpha"):
            page = self.page(channel)
            self.assertIn(f">{channel}</span", page)                 # the badge
            self.assertIn("There is no stable release yet", page)
        page = self.page("stable")
        self.assertNotIn("bg-signal", page)
        self.assertNotIn("There is no stable release yet", page)
        for channel in dist_page.CHANNELS:
            self.assertNotIn("versions:", self.page(channel))
            self.assertNotIn("dist:", self.page(channel))

    def test_it_links_to_irsync_org_and_loads_its_own_files(self):
        page = self.page("beta")
        self.assertIn('href="https://irsync.org/book/"', page)
        self.assertIn('href="https://irsync.org/fileset/"', page)
        self.assertIn('<link rel="stylesheet" href="style.css" />', page)
        self.assertIn('href="fonts/barlow-latin-400-normal.woff2"', page)
        self.assertNotIn('href="/', page)

    def test_a_marker_without_its_partner_fails(self):
        with self.assertRaises(dist_page.DistError):
            dist_page.render("<!-- dist:channel -->beta<!-- versions:prerelease -->", "beta")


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
