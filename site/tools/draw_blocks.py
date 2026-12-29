#!/usr/bin/env python3
"""Draw the charts and diagrams of finished pages (ADR-0073-zola-sites).

A chart is a ```vega-lite block: JSON in the Vega-Lite language
(https://vega.github.io/vega-lite/), with its numbers in it. mdbook and Zola
write such a block into the page as code. This finds it there and puts an SVG
drawing in its place, so the page needs no script in the browser. In Zola's
pages it does the same for ```d2 diagrams; in the book, mdbook-d2 draws them.

vl-convert draws the charts, with the colours, fonts and margins of
site/theme/charts.json. The colours are the design tokens, as var(--ir-...),
so a chart follows light and dark like the rest of the page. It measures text
in the fonts of site/chart-fonts/, and loads nothing from the network.

A block that cannot be drawn stops the build. How to write one: "Charts" in
book/src/contributing/website.md.
"""

import html
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import book_tools
from tidy_diagrams import FONT_FACE

# An address that no server has: vl-convert loads data only from below it.
NOWHERE = "https://blocked.invalid/"
FONTS = ("Barlow-Regular.ttf", "Barlow-SemiBold.ttf")

# mdbook writes <pre><code class="language-NAME">, Zola
# <pre class="..."><code data-lang="NAME"> with a <span> or two per line.
_BLOCK = re.compile(
    r'<pre[^>]*>\s*<code (?:class="(?:[^"]* )?language-|data-lang=")(vega-lite|d2)(?: [^"]*)?"[^>]*>'
    r'(.*?)</code>\s*</pre>', re.S)
# A block of these names that _BLOCK does not match: mdbook or Zola has
# changed how it writes one.
_LEFT = re.compile(r'<code[^>]*(?:language-|data-lang=")(vega-lite|d2)[ "]')
_TAG = re.compile(r"<[^>]*>")
_COLOUR = re.compile(r'\b(?:fill|stroke|stop-color|color)(?:="|:\s*)([^";]*)')
_TOKEN = re.compile(r"var\((--ir-[a-z0-9-]+)\)")
_PLAIN = {"none", "transparent", "currentColor"}


class DrawError(Exception):
    """A chart or a diagram cannot be drawn."""


def _run(cmd, what, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, encoding="utf-8", **kw)
    if r.returncode:
        raise DrawError(f"{what} failed: {(r.stderr or r.stdout).strip()}")
    return r


def _has_url(value):
    if isinstance(value, dict):
        return "url" in value or any(_has_url(v) for v in value.values())
    return isinstance(value, list) and any(_has_url(v) for v in value)


def _own_ids(svg, prefix):
    """Every id of the drawing under a name of its own: vl-convert counts
    from clip0 in each, and all the drawings of a page share its ids."""
    svg = re.sub(r'\bid="', f'id="{prefix}', svg)
    svg = svg.replace("url(#", f"url(#{prefix}")
    return re.sub(r'\bhref="#', f'href="#{prefix}', svg)


class Drawer:
    """Draws blocks with the programs vl_convert and d2. d2 is None for a
    book, whose diagrams are drawn already."""

    def __init__(self, root, vl_convert, d2=None):
        self.vl_convert, self.d2 = vl_convert, d2
        site = Path(root) / "site"
        self.config = site / "theme" / "charts.json"
        self.fonts = site / "chart-fonts"
        for name in FONTS:
            if not (self.fonts / name).is_file():
                # vl-convert would measure in another font and say nothing.
                raise DrawError(f"site/chart-fonts/{name} is missing")
        colors = json.loads((site / "tokens.json").read_text(encoding="utf-8"))["color"]["tokens"]
        self.tokens = {f"--ir-{color['name']}" for color in colors}
        self._drawn = {}

    def chart(self, source):
        """The SVG of a chart, and its description."""
        try:
            spec = json.loads(source)
        except ValueError as e:
            raise DrawError(f"not valid JSON: {e}") from None
        if not isinstance(spec, dict):
            raise DrawError("not a chart: it must be a JSON object")
        text = spec.get("description")
        if not isinstance(text, str) or not text.strip():
            raise DrawError('it needs a "description", which screen readers read out')
        if _has_url(spec):
            raise DrawError('it names a "url": a chart\'s numbers go in the block')
        with tempfile.TemporaryDirectory() as d:
            src, out = os.path.join(d, "chart.vl.json"), os.path.join(d, "chart.svg")
            with open(src, "w", encoding="utf-8") as f:
                json.dump(spec, f)
            r = _run([self.vl_convert, "vl2svg", "--show-warnings", "--input", src, "--output", out,
                      "--config", self.config, "--font-dir", self.fonts,
                      "--allowed-base-url", NOWHERE], "vl-convert")
            said = (r.stdout + r.stderr).strip()
            if "WARN" in said:
                raise DrawError(f"vl-convert warns: {said}")
            with open(out, encoding="utf-8") as f:
                svg = f.read().strip()
        for colour in _COLOUR.findall(svg):
            token = _TOKEN.fullmatch(colour)
            if colour not in _PLAIN and not (token and token.group(1) in self.tokens):
                raise DrawError(f"the colour {colour} is no design token, so it would not follow "
                                "light and dark: use var(--ir-...) from site/tokens.json")
        return svg, " ".join(text.split())

    def diagram(self, source):
        """The SVG of a d2 diagram, with the book's margin, at its natural
        width and without the fonts d2 put in it."""
        r = _run([self.d2, "--no-xml-tag", "-", "-"], "d2", input=source,
                 env=dict(os.environ, D2_PAD=book_tools.D2_PAD))
        svg = FONT_FACE.sub("", r.stdout.strip())
        size = re.match(r'<svg [^>]*viewBox="0 0 ([0-9.]+) [0-9.]+"', svg)
        if not size:
            raise DrawError("d2 wrote an SVG without the size this expects")
        return svg.replace("<svg ", f'<svg width="{size.group(1)}" ', 1)

    def figure(self, language, source, n):
        """What takes the place of the page's block number N."""
        key = (language, source)
        if key not in self._drawn:
            self._drawn[key] = self.chart(source) if language == "vega-lite" else self.diagram(source)
        if language == "d2":
            return f'<figure class="drawing">{self._drawn[key]}</figure>'
        svg, text = self._drawn[key]
        svg = _own_ids(svg, f"chart{n}-")
        svg = svg.replace('class="marks"', f'class="ir-chart" role="img" aria-label="{html.escape(text)}"', 1)
        return f'<figure class="drawing">{svg}</figure>'

    def page(self, text):
        """The page with its blocks drawn."""
        count = 0

        def draw(m):
            nonlocal count
            if m.group(1) == "d2" and not self.d2:
                return m.group(0)
            count += 1
            source = html.unescape(_TAG.sub("", m.group(2)))
            try:
                return self.figure(m.group(1), source, count)
            except DrawError as e:
                raise DrawError(f"{m.group(1)} block {count}: {e}") from None
        text = _BLOCK.sub(draw, text)
        left = _LEFT.search(text)
        if left:
            raise DrawError(f"a {left.group(1)} block was not drawn: is the page written as "
                            "site/tools/draw_blocks.py expects?")
        return text


def draw_pages(folder, drawer):
    """Draws the blocks of every page under `folder`; returns how many pages
    changed."""
    changed = 0
    for path in sorted(Path(folder).rglob("*.html")):
        text = path.read_text(encoding="utf-8")
        try:
            new = drawer.page(text)
        except DrawError as e:
            raise DrawError(f"{path.relative_to(folder).as_posix()}: {e}") from None
        if new != text:
            path.write_text(new, encoding="utf-8", newline="\n")
            changed += 1
    return changed
