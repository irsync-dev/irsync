"""Tests of draw_blocks.py, which draws the charts and diagrams of finished
pages. Those that draw need vl-convert or d2; without them they skip, except
in CI's site job."""

import html
import json
import os
import re
import shutil
import tempfile
import unittest
from pathlib import Path

import draw_blocks
from draw_blocks import DrawError, Drawer

ROOT = Path(__file__).resolve().parents[2]
VL_CONVERT = shutil.which("vl-convert")
D2 = shutil.which("d2")
REQUIRED = os.environ.get("CHART_TESTS_REQUIRED")


def spec(**more):
    return {"description": "Two bars: x 3, y 7.",
            "data": {"values": [{"a": "x", "b": 3}, {"a": "y", "b": 7}]},
            "mark": "bar",
            "encoding": {"x": {"field": "b", "type": "quantitative"},
                         "y": {"field": "a", "type": "nominal"}}, **more}


def mdbook(source, language="vega-lite"):
    """A block as mdbook writes it."""
    return f'<pre><code class="language-{language}">{html.escape(source, quote=False)}\n</code></pre>'


def zola(source, language="vega-lite"):
    """A block as Zola writes it: a <span> or two around each line."""
    lines = "\n".join(f'<span class="giallo-l"><span>{html.escape(l)}</span></span>' for l in source.split("\n"))
    return f'<pre class="giallo z-l-code z-d-code" ><code data-lang="{language}">{lines}</code></pre>'


class RefuseTests(unittest.TestCase):
    """What stops the build before any program runs."""

    def setUp(self):
        self.drawer = Drawer(ROOT, "/nonexistent/vl-convert")

    def refused(self, block, why):
        with self.assertRaisesRegex(DrawError, why):
            self.drawer.page(f"<p>a</p>{block}")

    def test_broken_json(self):
        self.refused(mdbook('{"a": 1,}'), "vega-lite block 1: not valid JSON")
        self.refused(mdbook("[1]"), "must be a JSON object")

    def test_no_description(self):
        for value in (None, "", "  ", 3):
            self.refused(mdbook(json.dumps(spec(description=value))), "description")

    def test_a_url_anywhere(self):
        self.refused(mdbook(json.dumps(spec(data={"url": "https://example.com/d.json"}))), "url")
        self.refused(mdbook(json.dumps(spec(layer=[{"data": {"url": "d.csv"}}]))), "url")

    def test_a_block_written_another_way_is_not_passed_over(self):
        self.refused('<pre><b></b><code class="language-vega-lite">{}</code></pre>', "was not drawn")

    def test_a_missing_font_stops(self):
        with tempfile.TemporaryDirectory() as d:
            with self.assertRaisesRegex(DrawError, "Barlow-Regular.ttf is missing"):
                Drawer(d, "vl-convert")

    def test_a_page_without_blocks_is_unchanged(self):
        for page in ("<p>vega-lite</p>",
                     '<pre><code class="language-sh">ls\n</code></pre>',
                     # A block shown as an example, not drawn.
                     '<pre><code class="language-markdown">```vega-lite\n{}\n```\n</code></pre>'):
            self.assertEqual(self.drawer.page(page), page)

    def test_the_page_is_named(self):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "sub").mkdir()
            (Path(d) / "sub/a.html").write_text(mdbook("{"), encoding="utf-8")
            with self.assertRaisesRegex(DrawError, "^sub/a.html: vega-lite block 1: "):
                draw_blocks.draw_pages(d, self.drawer)


@unittest.skipUnless(VL_CONVERT or REQUIRED, "needs vl-convert")
class ChartTests(unittest.TestCase):
    def setUp(self):
        self.drawer = Drawer(ROOT, VL_CONVERT)

    def draw(self, **more):
        return self.drawer.page(mdbook(json.dumps(spec(**more))))

    def test_mdbook_and_zola_give_the_same_drawing(self):
        source = json.dumps(spec(title='<b> & "c"'), indent=1)
        a, b = self.drawer.page(mdbook(source)), self.drawer.page(zola(source))
        self.assertEqual(a, b)
        self.assertTrue(a.startswith('<figure class="drawing"><svg '))
        self.assertIn("&lt;b&gt; &amp;", a)
        self.assertNotIn("<code", a)

    def test_the_description_is_what_a_screen_reader_reads(self):
        self.assertIn('role="img" aria-label="Say &quot;x&quot; &amp; y"', self.draw(description='Say "x"\n & y'))

    def test_every_colour_is_a_token(self):
        page = self.draw(title="t", encoding={
            "x": {"field": "b", "type": "quantitative"}, "y": {"field": "a", "type": "nominal"},
            "color": {"field": "a", "type": "nominal"}})
        self.assertIn('fill="var(--ir-aqua)"', page)
        self.assertIn('fill="var(--ir-ink)"', page)
        self.assertNotRegex(page, r"#[0-9a-fA-F]{3,6}\b|rgb|white|black")

    def test_another_colour_stops(self):
        for mark in ({"type": "bar", "color": "red"}, {"type": "bar", "color": "var(--ir-nope)"}):
            with self.assertRaisesRegex(DrawError, "no design token"):
                self.draw(mark=mark)
        with self.assertRaisesRegex(DrawError, "no design token"):      # a scale between two colours
            self.draw(encoding={"x": {"field": "b", "type": "quantitative"},
                                "color": {"field": "b", "type": "quantitative"}})

    def test_a_misspelt_channel_stops(self):
        with self.assertRaisesRegex(DrawError, "vl-convert warns"):
            self.draw(encoding={"x": {"field": "b", "type": "quantitative"}, "colr": {"field": "a"}})

    def test_what_vega_lite_refuses_stops(self):
        with self.assertRaisesRegex(DrawError, "vl-convert"):
            self.draw(mark="no such mark")

    def test_the_ids_of_two_charts_differ(self):
        block = mdbook(json.dumps(spec(mark={"type": "bar", "clip": True})))
        page = self.drawer.page(block + block)
        ids = re.findall(r'\bid="([^"]+)"', page)
        self.assertTrue(ids)
        self.assertEqual(len(ids), len(set(ids)))
        self.assertLessEqual(set(re.findall(r"url\(#([^)]+)\)", page)), set(ids))

    def test_labels_are_measured_in_barlow(self):
        # vl-convert falls back to another font without a word. Barlow's M
        # and W are wider than the fallback's: 442 pixels against 390.
        values = [{"a": "M" * 10 + "W" * 10, "b": 3}]
        page = self.draw(width=200, data={"values": values}, encoding={
            "x": {"field": "b", "type": "quantitative", "axis": None},
            "y": {"field": "a", "type": "nominal", "title": None}})
        width = int(re.search(r' width="(\d+)"', page).group(1))
        self.assertGreater(width, 200 + 220)


@unittest.skipUnless(D2 or REQUIRED, "needs d2")
class DiagramTests(unittest.TestCase):
    def test_a_diagram_in_a_zola_page(self):
        page = Drawer(ROOT, "/nonexistent", D2).page(zola("a -> b: hi", "d2"))
        self.assertRegex(page, r'^<figure class="drawing"><svg width="[0-9.]+" xmlns')
        self.assertIn("d2-svg", page)
        self.assertNotIn("@font-face", page)
        self.assertNotIn("<?xml", page)

    def test_a_diagram_that_d2_refuses_stops(self):
        with self.assertRaisesRegex(DrawError, "d2 block 1: d2 failed"):
            Drawer(ROOT, "/nonexistent", D2).page(zola("a -> {", "d2"))

    def test_a_diagram_left_in_a_book_stops(self):
        # mdbook-d2 should have drawn it.
        with self.assertRaisesRegex(DrawError, "a d2 block was not drawn"):
            Drawer(ROOT, "/nonexistent").page(mdbook("a -> b", "d2"))


if __name__ == "__main__":
    unittest.main()
