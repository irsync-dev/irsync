#!/usr/bin/env python3
"""Put the shared parts into the site's pages.

Every page of the project (site/pages/) has the same head lines, header and
footer. They live once, in site/parts/, and a page names each where it goes,
on a line of its own:

    <!-- part:header -->

The build puts site/parts/header.html there, indented as the marker was.
Links in a part start at the site root, written {{root}}: the pages sit at
different depths (/, /fileset/, any address of the 404 page) and the same
parts serve other hosts too, so a part never links relative to the page.
The build fills the root in (/ on irsync.org). A page itself writes its own
links and never uses {{root}}.

The files a page loads (the stylesheet, the fonts, the icon) start at
{{assets}} instead: / on irsync.org too, but empty on dist.irsync.org, whose
page has its own copies next to it and links to irsync.org for the rest.

A part marks the link to a page with {{current:NAME}}, NAME the page's file
name without .html: on that page it becomes  aria-current="page", on the
others nothing. So the header shows which page the reader is on.

site/pages/NAME.html becomes NAME/index.html, so the page is at /NAME/;
index.html and 404.html stay at the top. A marker without its part, a part
no page uses, or a {{...}} left over stops the build.

The release versions (versions.py) and the version switcher (switcher.py)
are filled in afterwards, into the built pages: a part may hold their
markers.

Usage: parts.py PAGES_DIR PARTS_DIR ROOT OUT_DIR
"""

import re
import sys
from pathlib import Path


class PartsError(Exception):
    """The pages cannot be put together."""


_MARKER = re.compile(r"<!-- part:([\w-]+) -->")
_LINE = re.compile(r"^([ \t]*)<!-- part:([\w-]+) -->[ \t]*$", re.MULTILINE)
_PLACEHOLDER = re.compile(r"\{\{[^}]*\}\}")
_CURRENT = re.compile(r"\{\{current:([\w-]+)\}\}")
_TOP = ("index.html", "404.html")


def _indent(text, indent):
    return "".join(indent + line if line.strip() else line
                   for line in text.splitlines(keepends=True))


def fill(page, found, root, name, assets=None):
    """`page` with each part marker replaced by its part from `found`
    ({name: text}), the root and the assets' root (the root unless given)
    filled in. `name` names the page in errors."""
    assets = root if assets is None else assets
    if _PLACEHOLDER.search(page):
        raise PartsError(f"{name}: {_PLACEHOLDER.search(page).group(0)} in the page; "
                         "{{...}} is for the parts")
    here = name[:-len(".html")] if name.endswith(".html") else name
    on_lines = len(_LINE.findall(page))
    if on_lines != len(_MARKER.findall(page)):
        raise PartsError(f"{name}: a part marker must be on a line of its own")

    def put(m):
        part = found.get(m.group(2))
        if part is None:
            raise PartsError(f"{name}: no part named {m.group(2)}")
        text = part.replace("{{root}}", root).replace("{{assets}}", assets)
        text = _CURRENT.sub(lambda c: ' aria-current="page"' if c.group(1) == here else "", text)
        left = _PLACEHOLDER.search(text)
        if left:
            raise PartsError(f"{m.group(2)}.html: unknown placeholder {left.group(0)}")
        return _indent(text, m.group(1)).rstrip("\n")

    return _LINE.sub(put, page)


def out_path(name):
    """Where site/pages/NAME.html goes in the build."""
    return name if name in _TOP else f"{name[:-len('.html')]}/index.html"


def build(pages_dir, parts_dir, root):
    """{path in the build: page} for every page in PAGES_DIR."""
    pages_dir, parts_dir = Path(pages_dir), Path(parts_dir)
    found = {p.stem: p.read_text(encoding="utf-8") for p in sorted(parts_dir.glob("*.html"))}
    sources = sorted(pages_dir.glob("*.html"))
    if not sources:
        raise PartsError(f"{pages_dir}: no pages")
    out, used = {}, set()
    for src in sources:
        text = src.read_text(encoding="utf-8")
        used.update(_MARKER.findall(text))
        out[out_path(src.name)] = fill(text, found, root, src.name)
    for name in sorted(set(found) - used):
        raise PartsError(f"{name}.html is used by no page")
    return out


def main(argv):
    if len(argv) != 5:
        print("usage: parts.py PAGES_DIR PARTS_DIR ROOT OUT_DIR", file=sys.stderr)
        return 2
    _, pages_dir, parts_dir, root, out_dir = argv
    try:
        built = build(pages_dir, parts_dir, root)
    except PartsError as e:
        print(f"parts.py: {e}", file=sys.stderr)
        return 1
    for path, html in built.items():
        dst = Path(out_dir) / path
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(html, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
