#!/usr/bin/env python3
"""Give every diagram in a built book its natural width.

mdbook-d2 wraps each drawing in an <svg> with a viewbox and no width, which
the browser stretches to the width of the text: a narrow diagram, such as a
sequence diagram of two lifelines, comes out with its text at twice the size.
This writes the viewbox's width onto that <svg> as its width; irsync.css
still shrinks a diagram that is wider than the text.

Usage: size_diagrams.py BOOK_DIR
"""

import re
import sys
from pathlib import Path

# mdbook writes the attributes in lower case, in this order.
_OUTER = re.compile(
    r'<svg xmlns="http://www\.w3\.org/2000/svg" (data-d2-version="[^"]*") '
    r'(preserveaspectratio="[^"]*") viewbox="0 0 ([0-9.]+) ([0-9.]+)">'
)


def _sized(m):
    version, aspect, width, height = m.groups()
    return (f'<svg xmlns="http://www.w3.org/2000/svg" {version} {aspect} '
            f'viewbox="0 0 {width} {height}" width="{width}">')


def size_diagrams(book_dir):
    """Size the diagrams on every HTML page under `book_dir`; return how
    many pages changed."""
    changed = 0
    for page in sorted(Path(book_dir).rglob("*.html")):
        text = page.read_text(encoding="utf-8")
        new = _OUTER.sub(_sized, text)
        if new != text:
            page.write_text(new, encoding="utf-8")
            changed += 1
    return changed


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__.strip())
    size_diagrams(sys.argv[1])
