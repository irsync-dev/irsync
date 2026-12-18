#!/usr/bin/env python3
"""Tidy every diagram in a built book: give it its natural width, and leave
out the fonts d2 put in it.

mdbook-d2 wraps each drawing in an <svg> with a viewbox and no width, which
the browser stretches to the width of the text: a narrow diagram, such as a
sequence diagram of two lifelines, comes out with its text at twice the size.
This writes the viewbox's width onto that <svg> as its width; irsync.css
still shrinks a diagram that is wider than the text.

d2 also puts the faces it measured the labels in into each drawing's
<style>, as @font-face rules with the font inline. irsync.css sets the
labels in the book's own faces, so these are never used; they are dropped.

Usage: tidy_diagrams.py BOOK_DIR
"""

import re
import sys
from pathlib import Path

# mdbook writes the attributes in lower case, in this order.
_OUTER = re.compile(
    r'<svg xmlns="http://www\.w3\.org/2000/svg" (data-d2-version="[^"]*") '
    r'(preserveaspectratio="[^"]*") viewbox="0 0 ([0-9.]+) ([0-9.]+)">'
)
# d2 names each face after its drawing: d2-<number>-font-<style>.
_FONT_FACE = re.compile(r"@font-face\{font-family:d2-[0-9]+-font-[a-z-]+;src:url\([^)]*\)\}")


def _sized(m):
    version, aspect, width, height = m.groups()
    return (f'<svg xmlns="http://www.w3.org/2000/svg" {version} {aspect} '
            f'viewbox="0 0 {width} {height}" width="{width}">')


def tidy_diagrams(book_dir):
    """Tidy the diagrams on every HTML page under `book_dir`; return how
    many pages changed."""
    changed = 0
    for page in sorted(Path(book_dir).rglob("*.html")):
        text = page.read_text(encoding="utf-8")
        new = _FONT_FACE.sub("", _OUTER.sub(_sized, text))
        if new != text:
            page.write_text(new, encoding="utf-8")
            changed += 1
    return changed


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__.strip())
    tidy_diagrams(sys.argv[1])
