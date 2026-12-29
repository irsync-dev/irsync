"""Tests of the site's own pages: the templates, as Zola builds them, and
pages.py. They need zola; without it they skip, except in CI's site job."""

import html
import os
import re
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import draw_blocks  # noqa: E402
import pages  # noqa: E402
import versions  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
ZOLA = shutil.which("zola")


def commands(page):
    """The text of the terminal strips, as a reader sees it."""
    return [html.unescape(re.sub(r"<[^>]+>", "", pre))
            for pre in re.findall(r"<pre>(.*?)</pre>", page, re.S)]


def text(page):
    """The page's text, as a reader sees it, on one line."""
    return re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", "", page)))


class LocalLinksTests(unittest.TestCase):
    def test_links_and_pictures_start_at_the_root(self):
        self.assertEqual(
            pages.local_links('<a class="x" href="https://irsync.org/fileset/#a">f</a>'
                              '<img src="https://irsync.org/a.svg"><a href="https://irsync.org">h</a>'),
            '<a class="x" href="/fileset/#a">f</a><img src="/a.svg"><a href="/">h</a>')

    def test_what_names_irsync_org_on_purpose_stays(self):
        for s in ('<link rel="canonical" href="https://irsync.org/fileset/" />',
                  '<meta property="og:url" content="https://irsync.org/fileset/" />',
                  '<a href="https://irsync.org/chat">c</a>',
                  '<a href="https://irsync.organic/x">other</a>',
                  "curl https://irsync.org/install.sh | sh"):
            self.assertEqual(pages.local_links(s, keep={"/chat"}), s)

    def test_the_chat_address_is_one_of_the_redirects(self):
        self.assertIn("/chat", pages.redirects(ROOT))


@unittest.skipUnless(ZOLA or os.environ.get("ZOLA_TESTS_REQUIRED"), "needs zola")
class ZolaCase(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="site-pages-"))
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        for name in ("theme", "irsync.org", "dist.irsync.org"):
            shutil.copytree(ROOT / "site" / name, self.root / "site" / name)
        shutil.copy(ROOT / "site/_redirects", self.root / "site")
        self.out = self.root / "out"

    def build(self, *vs, day="2026-11-19"):
        shutil.rmtree(self.out, ignore_errors=True)
        pages.build_site(self.root, ZOLA, versions.pick({v: day for v in vs}), self.out)

    def read(self, name="index.html"):
        return (self.out / name).read_text(encoding="utf-8")

    def page(self, *vs, day="2026-11-19"):
        self.build(*vs, day=day)
        return self.read()


class SiteTests(ZolaCase):
    def test_beta_only(self):
        out = self.page("0.1.0-beta.5", "0.1.0-alpha.4")
        self.assertIn('href="/beta/">Beta</a>', out)
        self.assertNotIn(">Alpha</a>", out)          # older than the beta
        self.assertIn('id="install-tail">sh -s -- --beta</span>', out)
        self.assertIn("install.ps1))) -Beta", text(out))
        self.assertIn("& ([scriptblock]", text(out))
        self.assertIn(">beta</span", out)
        self.assertIn('role="note"', out)
        self.assertIn(">0.1.0-beta.5<", out)

    def test_stable_has_no_note(self):
        out = self.page("1.0.0", day="2027-03-03")
        self.assertIn('id="install-tail">sh</span>', out)
        self.assertIn("irm https://irsync.org/install.ps1 | iex", text(out))
        self.assertIn(">3 Mar 2027</a>", out)
        self.assertNotIn('role="note"', out)
        self.assertNotIn("bg-signal", out)

    def test_links_of_the_version_lines(self):
        out = self.page("0.1.2", "0.2.0-beta.1")
        self.assertIn('href="/stable/">Stable</a>', out)
        self.assertIn('href="/beta/">Beta</a>', out)
        self.assertIn('href="https://github.com/irsync-dev/irsync/releases/tag/v0.1.2">19 Nov 2026</a>', out)
        self.assertIn('href="https://github.com/irsync-dev/irsync/releases/tag/v0.2.0-beta.1">', out)

    def test_alpha_only(self):
        out = self.page("0.1.0-alpha.4")
        self.assertIn('id="install-tail">sh -s -- --alpha</span>', out)
        self.assertIn("install.ps1))) -Alpha", text(out))
        self.assertIn(">alpha</span", out)
        self.assertIn("Alpha.</strong>", out)

    def test_nothing_released(self):
        out = self.page()
        self.assertNotIn('class="version"', out)
        self.assertIn('id="install-tail">sh</span>', out)
        self.assertIn("irm https://irsync.org/install.ps1 | iex", text(out))
        self.assertNotIn('role="note"', out)
        self.assertNotIn("bg-signal", out)

    def test_every_page_has_the_badge_and_the_header(self):
        self.build("0.1.0-beta.5")
        found = sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*.html"))
        self.assertEqual(found, ["404.html", "filegen/index.html", "fileset/index.html", "index.html"])
        for name in found:
            with self.subTest(name):
                page = self.read(name)
                self.assertIn(">beta</span", page)
                self.assertEqual(page.count("<!-- switcher -->"), 1)
                self.assertNotRegex(page, r"\{[{%]")
        self.build("1.0.0")
        self.assertNotIn("bg-signal", self.read("404.html"))

    def test_the_header_marks_the_page_the_reader_is_on(self):
        self.build("1.0.0")
        for name, current in (("fileset/index.html", 1), ("filegen/index.html", 1), ("404.html", 0)):
            with self.subTest(name):
                self.assertEqual(self.read(name).count('aria-current="page"'), current)

    def test_cargo_install_names_a_version_only_when_there_is_one(self):
        self.build("0.1.0-beta.5")
        self.assertIn("cargo install filegen@0.1.0-beta.5", text(self.read("filegen/index.html")))
        self.build()
        self.assertRegex(text(self.read("filegen/index.html")), r"cargo install filegen(?!@)")

    def test_canonical_addresses_and_the_sitemap_name_irsync_org(self):
        self.build("1.0.0")
        self.assertIn('<link rel="canonical" href="https://irsync.org/fileset/"', self.read("fileset/index.html"))
        self.assertNotIn("canonical", self.read("404.html"))
        self.assertIn("noindex", self.read("404.html"))
        self.assertEqual(re.findall("<loc>(.*?)</loc>", self.read("sitemap.xml")),
                         ["https://irsync.org/", "https://irsync.org/filegen/", "https://irsync.org/fileset/"])

    def test_a_new_markdown_page_needs_no_template(self):
        (self.root / "site/irsync.org/content/try.md").write_text(
            '+++\ntitle = "Try it"\ndescription = "How to try it."\n+++\n'
            "See [fileset](@/fileset.md) and [chat](https://irsync.org/chat).\n", encoding="utf-8")
        self.build("1.0.0")
        page = self.read("try/index.html")
        self.assertIn('<a href="/fileset/">fileset</a>', page)
        self.assertIn('href="https://irsync.org/chat"', page)
        self.assertIn("How to try it.", page)
        self.assertIn("<!-- switcher -->", page)

    def test_a_link_to_a_page_that_is_not_there_stops_the_build(self):
        (self.root / "site/irsync.org/content/try.md").write_text(
            '+++\ntitle = "Try it"\n+++\n[x](@/nope.md)\n', encoding="utf-8")
        with self.assertRaisesRegex(pages.PagesError, "(?s)zola failed on site/irsync.org.*nope.md"):
            self.build("1.0.0")

    def test_a_page_does_not_replace_a_file_of_the_build(self):
        (self.out / "fileset").mkdir(parents=True)
        (self.out / "fileset/index.html").write_text("book", encoding="utf-8")
        with self.assertRaisesRegex(pages.PagesError, "fileset/index.html"):
            pages.build_site(self.root, ZOLA, [], self.out)


    def test_charts_and_diagrams_of_a_page_are_drawn(self):
        vl_convert, d2 = shutil.which("vl-convert"), shutil.which("d2")
        if not (vl_convert and d2) and not os.environ.get("CHART_TESTS_REQUIRED"):
            self.skipTest("needs vl-convert and d2")
        (self.root / "site/irsync.org/content/try.md").write_text(
            '+++\ntitle = "Try it"\n+++\n```d2\na -> b\n```\n\n```vega-lite\n'
            '{"description": "One bar: 3.", "data": {"values": [{"b": 3}]}, "mark": "bar",\n'
            ' "encoding": {"x": {"field": "b", "type": "quantitative"}}}\n```\n', encoding="utf-8")
        pages.build_site(self.root, ZOLA, [], self.out, draw_blocks.Drawer(ROOT, vl_convert, d2))
        page = self.read("try/index.html")
        self.assertEqual(page.count('<figure class="drawing"><svg '), 2)
        self.assertNotIn("data-lang", page)
        self.assertEqual([p.name for p in self.out.glob("*.css")], [])

    def test_a_misspelt_language_stops_the_build(self):
        (self.root / "site/irsync.org/content/try.md").write_text(
            '+++\ntitle = "Try it"\n+++\n```vegalite\n{}\n```\n', encoding="utf-8")
        with self.assertRaisesRegex(pages.PagesError, "vegalite"):
            self.build("1.0.0")


class DistPageTests(ZolaCase):
    def setUp(self):
        super().setUp()
        pages.build_dist(self.root, ZOLA, self.out)

    def test_one_page_per_channel(self):
        self.assertEqual(sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*") if p.is_file()),
                         ["alpha/index.html", "beta/index.html", "stable/index.html"])

    def test_the_commands_are_for_the_channel(self):
        for channel, repo in (("stable", "irsync.repo"), ("beta", "irsync-beta.repo"),
                              ("alpha", "irsync-alpha.repo")):
            with self.subTest(channel):
                apt, dnf = commands(self.read(f"{channel}/index.html"))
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
            page = self.read(f"{channel}/index.html")
            self.assertIn(f">{channel}</span", page)                 # the badge
            self.assertIn("There is no stable release yet", page)
        page = self.read("stable/index.html")
        self.assertNotIn("bg-signal", page)
        self.assertNotIn("There is no stable release yet", page)

    def test_it_links_to_irsync_org_and_loads_its_own_files(self):
        page = self.read("beta/index.html")
        self.assertIn('href="https://irsync.org/book/"', page)
        self.assertIn('href="https://irsync.org/fileset/"', page)
        self.assertIn('<link rel="stylesheet" href="style.css" />', page)
        self.assertIn('href="fonts/barlow-latin-400-normal.woff2"', page)
        self.assertNotIn('href="/', page)


if __name__ == "__main__":
    unittest.main()
