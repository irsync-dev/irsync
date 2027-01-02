"""Tests of the site's own pages: the templates, as Zola builds them, and
pages.py. They need zola; without it they skip, except in CI's site job."""

import html
import json
import os
import re
import shutil
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import draw_blocks  # noqa: E402
import pages  # noqa: E402
import posts  # noqa: E402
import versions  # noqa: E402
from test_gen_tokens import _contrast  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
ZOLA = shutil.which("zola")
TOKENS = json.loads((ROOT / "site/tokens.json").read_text(encoding="utf-8"))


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
        for name in ("_redirects", "tokens.json"):
            shutil.copy(ROOT / "site" / name, self.root / "site")
        self.out = self.root / "out"

    def build(self, *vs, day="2026-11-19", drafts=False):
        shutil.rmtree(self.out, ignore_errors=True)
        pages.build_site(self.root, ZOLA, versions.pick({v: day for v in vs}), self.out, drafts=drafts)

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

    def test_every_page_says_that_things_may_still_change(self):
        for version in ("0.1.0-beta.5", "0.1.0"):
            self.build(version)
            for name in ("index.html", "fileset/index.html", "filegen/index.html"):
                with self.subTest(version=version, page=name):
                    page = " ".join(self.read(name).split())
                    self.assertIn("may still change", page)
                    self.assertIn("changes are backward compatible" if version == "0.1.0"
                                  else "v0.1.0 on", page)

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


def post(title, day, more="", body="Text.", authors='["Ada Example"]'):
    return (f'+++\ntitle = "{title}"\ndate = {day}\ndescription = "About {title}."\n'
            f"authors = {authors}\n{more}+++\n{body}\n")


class BlogTests(ZolaCase):
    """The blog, in a site of its own: the real one may have no post yet."""

    def setUp(self):
        super().setUp()
        self.blog = self.root / posts.BLOG
        for p in self.blog.rglob("*.md"):
            if p.name != "_index.md":
                p.unlink()

    def turn(self, on):
        """Shows the blog, or hides it."""
        index = self.blog / "_index.md"
        given = index.read_text(encoding="utf-8").replace("draft = true\n", "")
        if not on:
            given = given.replace("+++\n", "+++\ndraft = true\n", 1)
        index.write_text(given, encoding="utf-8")
        theme = self.root / "site/theme/theme.toml"
        theme.write_text(re.sub(r"(?m)^blog = \w+$", f"blog = {str(on).lower()}",
                                theme.read_text(encoding="utf-8")), encoding="utf-8")

    def write(self, name, text_):
        path = self.blog / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text_, encoding="utf-8")

    def two_posts(self):
        self.turn(True)
        self.write("old.md", post("Old & first", "2027-01-15", "updated = 2027-02-01\n",
                                  authors='["Ada Example", "Bob Example"]'))
        self.write("new.md", post("New", "2027-02-15"))
        self.write("later.md", post("Later", "2027-03-15", "draft = true\n"))

    def test_the_list_is_newest_first_and_leaves_drafts_out(self):
        self.two_posts()
        self.build("1.0.0")
        page = self.read("blog/index.html")
        self.assertEqual(re.findall(r'<h2 [^>]*><a href="([^"]*)"', page), ["/blog/new/", "/blog/old/"])
        self.assertIn("15 Jan 2027 · Ada Example and Bob Example", text(page))
        self.assertIn("About New.", page)
        self.assertFalse((self.out / "blog/later").exists())
        self.assertFalse((self.out / pages.DRAFTS).exists())
        self.assertIn("https://irsync.org/blog/new/", self.read("sitemap.xml"))
        self.assertNotIn("later", self.read("sitemap.xml"))

    def test_a_post(self):
        self.two_posts()
        self.build("1.0.0")
        page = self.read("blog/old/index.html")
        self.assertIn("15 Jan 2027 · Ada Example and Bob Example · Updated 1 Feb 2027", text(page))
        self.assertIn('property="og:type" content="article"', page)
        self.assertIn('type="application/atom+xml" title="irsync blog" href="/blog/atom.xml"', page)
        self.assertEqual(page.count("<!-- switcher -->"), 1)
        self.assertNotIn("Written for", page)
        self.assertIn('content="website"', self.read("fileset/index.html"))
        self.assertNotIn("atom", self.read("fileset/index.html"))

    def test_the_feed(self):
        self.two_posts()
        self.build("1.0.0")
        a = "{http://www.w3.org/2005/Atom}"
        feed = ET.fromstring(self.read("blog/atom.xml").encode())
        for name in ("id", "title", "updated"):
            self.assertTrue(feed.findtext(a + name), name)
        entries = feed.findall(a + "entry")
        self.assertEqual([e.findtext(a + "title") for e in entries], ["New", "Old & first"])
        old = entries[1]
        self.assertEqual(old.find(a + "link").get("href"), "https://irsync.org/blog/old/")
        self.assertEqual([n.text for n in old.iter(a + "name")], ["Ada Example", "Bob Example"])
        self.assertEqual(old.findtext(a + "published"), "2027-01-15T00:00:00+00:00")
        self.assertEqual(old.findtext(a + "updated"), "2027-02-01T00:00:00+00:00")
        self.assertEqual(old.findtext(a + "summary"), "About Old & first.")

    def test_drafts_show_when_asked_for_and_mark_the_build(self):
        self.turn(False)
        self.write("later.md", post("Later", "2027-03-15", "draft = true\n"))
        self.build("1.0.0")
        self.assertFalse((self.out / "blog").exists())
        self.assertNotIn("/blog/", self.read() + self.read("sitemap.xml"))
        self.build("1.0.0", drafts=True)
        self.assertIn("· draft", text(self.read("blog/later/index.html")))
        self.assertIn('href="/blog/"', self.read())
        self.assertTrue((self.out / pages.DRAFTS).is_file())

    def test_the_header_link_is_on_both_sites(self):
        self.two_posts()
        self.build("1.0.0")
        self.assertIn('href="/blog/"', self.read())
        self.assertRegex(self.read("blog/index.html"), r'href="/blog/" aria-current="page"')
        self.assertRegex(self.read("blog/new/index.html"), r'href="/blog/" aria-current="true"')
        dist = self.root / "dist"
        pages.build_dist(self.root, ZOLA, dist)
        self.assertIn('href="https://irsync.org/blog/"', (dist / "beta/index.html").read_text(encoding="utf-8"))
        self.turn(False)
        pages.build_dist(self.root, ZOLA, dist)
        self.assertNotIn("/blog/", (dist / "beta/index.html").read_text(encoding="utf-8"))

    def test_the_box_shows_the_commands_of_the_build(self):
        self.turn(True)
        self.write("a.md", post("A", "2027-01-15", body="Hello.\n\n{{ <try_irsync /> }}\n\nMore."))
        self.build("0.1.0-beta.5")
        page = self.read("blog/a/index.html")
        self.assertIn("| sh -s -- --beta", text(page))
        self.assertIn("install.ps1))) -Beta", text(page))
        self.assertIn("Beta. The command line", text(page))
        self.assertIn('href="https://irsync.org/chat"', page)
        self.assertIn("copy-status", page)
        self.build("1.0.0")
        page = self.read("blog/a/index.html")
        self.assertIn("irm https://irsync.org/install.ps1 | iex", text(page))
        self.assertNotIn('role="note"', page)
        self.assertIn("changes are backward compatible", page)

    def test_an_old_post_names_its_version(self):
        self.turn(True)
        self.write("a.md", post("A", "2027-01-15", '[extra]\nwritten_for = "0.1.0-beta.11"\n'))
        self.build("1.0.0")
        self.assertIn("Written for irsync 0.1.0-beta.11.", text(self.read("blog/a/index.html")))

    def test_code_takes_the_colours_of_the_tokens(self):
        self.turn(True)
        self.write("a.md", post("A", "2027-01-15", body="```sh\n# note\nirsync -a \"x y\" b\n```"))
        self.build("1.0.0")
        page = self.read("blog/a/index.html").lower()
        colours = {t["name"]: t["value"] for t in TOKENS["color"]["tokens"]}
        for name in ("term", "term-muted"):
            self.assertIn(f"light-dark({colours[name]['light']}, {colours[name]['dark']})", page)
        for name in ("aqua-ink", "warn-ink"):
            self.assertIn(f"light-dark({colours[name]['dark']}, {colours[name]['dark']})", page)


class CodeThemeTests(unittest.TestCase):
    def test_code_can_be_read_on_its_strip(self):
        for mode in ("light", "dark"):
            theme = pages.code_theme(TOKENS, mode)
            ground = theme["colors"]["editor.background"]
            for colour in [theme["colors"]["editor.foreground"],
                           *(t["settings"]["foreground"] for t in theme["tokenColors"])]:
                with self.subTest(mode=mode, colour=colour):
                    self.assertGreaterEqual(_contrast(colour, ground), 4.5)


class DistPageTests(ZolaCase):
    def setUp(self):
        super().setUp()
        pages.build_dist(self.root, ZOLA, self.out)

    def test_one_page_per_channel(self):
        self.assertEqual(sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*") if p.is_file()),
                         ["alpha/index.html", "beta/index.html", "stable/index.html"])

    def test_the_commands_are_for_the_channel(self):
        for channel, repo, syno in (("stable", "irsync.repo", "synology"),
                                    ("beta", "irsync-beta.repo", "synology/beta"),
                                    ("alpha", "irsync-alpha.repo", "synology/beta")):
            with self.subTest(channel):
                apt, dnf, dsm7, dsm6 = commands(self.read(f"{channel}/index.html"))
                # One box each: Package Center takes one address.
                self.assertEqual(dsm7, f"DSM 7   https://dist.irsync.org/{syno}/dsm7.json")
                self.assertEqual(dsm6, f"DSM 6.2 https://dist.irsync.org/{syno}/dsm6.json")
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

    def test_the_top_of_the_page_names_synology_too(self):
        # #1460: the page is for Linux and Synology. The heading names
        # neither; the lede, title and description name Synology too.
        page = self.read("stable/index.html")
        h1 = re.search(r'<h1 id="headline"[^>]*>(.*?)</h1>', page, re.S).group(1)
        self.assertNotIn("apt", h1)
        top = {
            "lede": re.search(r'<p class="mt-4 max-w-\[36em\] text-lede">(.*?)</p>', page, re.S).group(1),
            "title": re.search(r"<title>(.*?)</title>", page, re.S).group(1),
            "description": re.search(r'<meta name="description" content="([^"]*)"', page).group(1),
        }
        for part, text in top.items():
            with self.subTest(part):
                self.assertIn("Synology", text)

    def test_the_synology_section_links_the_book_chapter(self):
        # ADR-0079-synology-packages. The sources themselves: above, with
        # the commands (an alpha has none, so its page names beta's). Built
        # alone, as a release builds it: the release's book has the chapter.
        for channel in ("stable", "beta", "alpha"):
            with self.subTest(channel):
                page = self.read(f"{channel}/index.html")
                self.assertIn('href="https://irsync.org/book/how-to/run-on-synology"', page)

    def test_a_book_without_the_chapter_gets_it_named_not_linked(self):
        # The site's build hands over the /book/ it built, the one the link
        # check reads; a book from before the chapter has no page to link.
        book = self.root / "target" / "test-book"
        for have in (False, True):
            with self.subTest(have=have):
                shutil.rmtree(book, ignore_errors=True)
                (book / "how-to").mkdir(parents=True)
                (book / "index.html").write_text("x")
                if have:
                    (book / "how-to" / "run-on-synology.html").write_text("x")
                shutil.rmtree(self.out)
                pages.build_dist(self.root, ZOLA, self.out, book=book)
                for channel in ("stable", "beta", "alpha"):
                    page = self.read(f"{channel}/index.html")
                    self.assertIn("Run the daemon on a Synology NAS", page)
                    self.assertEqual("run-on-synology" in page, have)

    def test_the_beta_note_goes_away_with_the_first_stable_release(self):
        for channel in ("beta", "alpha"):
            page = self.read(f"{channel}/index.html")
            self.assertIn(f">{channel}</span", page)                 # the badge
            self.assertIn("There is no stable release yet", page)
        page = self.read("stable/index.html")
        self.assertNotIn("bg-signal", page)
        self.assertNotIn("There is no stable release yet", page)
        self.assertIn("changes are backward compatible", " ".join(page.split()))

    def test_it_links_to_irsync_org_and_loads_its_own_files(self):
        page = self.read("beta/index.html")
        self.assertIn('href="https://irsync.org/book/"', page)
        self.assertIn('href="https://irsync.org/fileset/"', page)
        self.assertIn('<link rel="stylesheet" href="style.css" />', page)
        self.assertIn('href="fonts/barlow-latin-400-normal.woff2"', page)
        self.assertNotIn('href="/', page)


if __name__ == "__main__":
    unittest.main()
