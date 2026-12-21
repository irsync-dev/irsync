"""Tests of parts.py: the shared parts put into the site's pages."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import parts  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


def write(d, name, text):
    p = Path(d) / name
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


class FillTests(unittest.TestCase):
    def test_part_takes_the_markers_place_and_indent(self):
        out = parts.fill("<body>\n  <!-- part:header -->\n</body>\n",
                         {"header": "<header>\n  <a>x</a>\n</header>\n"}, "/", "p.html")
        self.assertEqual(out, "<body>\n  <header>\n    <a>x</a>\n  </header>\n</body>\n")

    def test_root_is_filled_in_the_parts(self):
        out = parts.fill("<!-- part:head -->\n", {"head": '<link href="{{root}}style.css">\n'},
                         "https://irsync.org/", "p.html")
        self.assertEqual(out, '<link href="https://irsync.org/style.css">\n')

    def test_assets_have_a_root_of_their_own(self):
        part = {"head": '<link href="{{assets}}style.css"><a href="{{root}}book/">\n'}
        out = parts.fill("<!-- part:head -->\n", part, "https://irsync.org/", "p.html", assets="")
        self.assertEqual(out, '<link href="style.css"><a href="https://irsync.org/book/">\n')
        out = parts.fill("<!-- part:head -->\n", part, "/", "p.html")
        self.assertEqual(out, '<link href="/style.css"><a href="/book/">\n')

    def test_blank_lines_get_no_indent(self):
        out = parts.fill("    <!-- part:x -->\n", {"x": "<a>\n\n</a>\n"}, "/", "p.html")
        self.assertEqual(out, "    <a>\n\n    </a>\n")

    def test_current_page_is_marked(self):
        part = {"nav": '<a href="/fileset/"{{current:fileset}}>f</a><a href="/"{{current:index}}>i</a>\n'}
        out = parts.fill("<!-- part:nav -->\n", part, "/", "fileset.html")
        self.assertEqual(out, '<a href="/fileset/" aria-current="page">f</a><a href="/">i</a>\n')
        out = parts.fill("<!-- part:nav -->\n", part, "/", "404.html")
        self.assertNotIn("aria-current", out)

    def test_unknown_part_fails(self):
        with self.assertRaisesRegex(parts.PartsError, "p.html: no part named nav"):
            parts.fill("<!-- part:nav -->\n", {}, "/", "p.html")

    def test_marker_inside_a_line_fails(self):
        with self.assertRaisesRegex(parts.PartsError, "p.html: .*on a line of its own"):
            parts.fill("<p><!-- part:x --></p>\n", {"x": "y\n"}, "/", "p.html")

    def test_root_placeholder_in_a_page_fails(self):
        # The root is for the parts: a page knows where it sits.
        with self.assertRaisesRegex(parts.PartsError, "p.html: .*{{root}}"):
            parts.fill('<a href="{{root}}x">\n', {}, "/", "p.html")


class BuildTests(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.pages, self.parts = self.d / "pages", self.d / "parts"
        write(self.parts, "header.html", '<a href="{{root}}">home</a>\n')

    def test_page_paths(self):
        for name in ("index.html", "404.html", "fileset.html"):
            write(self.pages, name, "<!-- part:header -->\n")
        got = parts.build(self.pages, self.parts, "/")
        self.assertEqual(sorted(got), ["404.html", "fileset/index.html", "index.html"])
        self.assertEqual(got["fileset/index.html"], '<a href="/">home</a>\n')

    def test_unused_part_fails(self):
        write(self.parts, "footer.html", "<footer></footer>\n")
        write(self.pages, "index.html", "<!-- part:header -->\n")
        with self.assertRaisesRegex(parts.PartsError, "footer.html is used by no page"):
            parts.build(self.pages, self.parts, "/")

    def test_no_pages_fails(self):
        self.pages.mkdir()
        with self.assertRaisesRegex(parts.PartsError, "no pages"):
            parts.build(self.pages, self.parts, "/")

    def test_cli_writes_the_pages(self):
        write(self.pages, "index.html", "<!-- part:header -->\n")
        write(self.pages, "filegen.html", "<!-- part:header -->\n")
        out = self.d / "out"
        self.assertEqual(parts.main(["parts.py", str(self.pages), str(self.parts), "/", str(out)]), 0)
        self.assertEqual((out / "filegen" / "index.html").read_text(encoding="utf-8"),
                         '<a href="/">home</a>\n')


class SiteTests(unittest.TestCase):
    """The site's own pages and parts go together."""

    def test_the_site_builds(self):
        got = parts.build(ROOT / "site/pages", ROOT / "site/parts", "/")
        self.assertIn("index.html", got)
        self.assertIn("404.html", got)
        for name, html in got.items():
            self.assertNotIn("part:", html, name)
            self.assertNotIn("{{", html, name)
            self.assertEqual(html.count("<header>"), 1, name)
            self.assertEqual(html.count("<footer"), 1, name)


if __name__ == "__main__":
    unittest.main()
