#!/usr/bin/env python3
"""Add the version switcher to the books and the landing page of a built site.

The site holds the book several times (see site/tools/versions.py and the
VERSIONS file the build writes). This tool runs after mdbook has built all
of them. It puts a button in the top bar of every page, which opens a list
of the books: Stable, Beta, Alpha (those that exist), each with its
version, and Dev, with the commit it was built from (irsync@a3cdcd6), so a
glance at dev.irsync.org tells whether a merge is live. /book/ is
not in the list: it is a copy of one of the channel books, and that one is
ticked there.

Each link is worked out here, for the page it is on: the same page in the
other book if that book has the file, else that book's title page. So the
build's link check (check.py) checks every one of them, and the browser
only opens and closes the list (book/theme/switcher.js).

The links name the site that serves each book (see `home`): Dev is on
dev.irsync.org, deployed on every push to main, and the release books are
on irsync.org, which changes only when staging is promoted. The promote
leaves dev/ out of irsync.org. With --local, for a build served on this
machine (site/serve.sh), the links stay inside the build instead.

The site's own pages (the landing page SITE_DIR/index.html, the 404 page
and the tool pages such as fileset/index.html; see site/pages/) get the same
switcher in their header, between its `<!-- switcher -->` markers, with
links to each book's title page and the main version's channel ticked, as
in /book/.

Usage: switcher.py [--local] SITE_DIR    (SITE_DIR holds VERSIONS and the books)
"""

import html
import re
import sys
from collections import namedtuple
from pathlib import Path

import pretty_urls
import versions

ORDER = (*versions.CHANNELS, "dev")
LABELS = {"stable": "Stable", "beta": "Beta", "alpha": "Alpha", "dev": "Dev"}

# The two sites. Both serve the same build; irsync.org without dev/.
PUB_URL = "https://irsync.org"
DEV_URL = "https://dev.irsync.org"

# One book in the list. `version` is None for dev. `commit` is the commit
# the book was built from, None when VERSIONS has none (a build from before
# the line carried it). Dev shows it where the others show their version.
Entry = namedtuple("Entry", "path label version commit")


class SwitcherError(Exception):
    """The switcher cannot be added."""


def _lines(versions_text):
    """{path: (version or None, commit or None)} from a VERSIONS text,
    which must be sound."""
    try:
        versions.unpublished(versions_text)
    except versions.VersionsError as e:
        raise SwitcherError(f"VERSIONS: {e}") from e
    out = {}
    for line in versions_text.splitlines():
        path, version, commit, _ = line.split(" ")
        out[path] = (None if version == "-" else version, None if commit == "-" else commit)
    return out


def entries(versions_text):
    """The books in the list, in the order stable, beta, alpha, dev."""
    found = _lines(versions_text)
    return [Entry(p, LABELS[p], *found[p]) for p in ORDER if p in found]


def ticked(versions_text, path):
    """The entry ticked in the book at /PATH/. /book/ ticks the channel of
    its version, or dev when it has none."""
    if path != "book":
        return path
    version, _ = _lines(versions_text)["book"]
    return versions.channel(version) if version else "dev"


def home(path):
    """The site that serves the book at /PATH/."""
    return DEV_URL if path == "dev" else PUB_URL


def menu(entries, here, page, pages_of, up=None, local=False):
    """The switcher's markup for `page` (its path inside its book, such as
    tutorial/first-sync.html). `here` is the ticked entry; `pages_of` holds
    the HTML files of each entry's book. Each link names the site of its
    book (`home`), without .html as the site serves it. With `local`, the
    links are relative instead: `up` leads from the page to the site's
    root; by default, from a page inside a book."""
    if up is None:
        up = "../" * (page.count("/") + 1)
    items = []
    for e in entries:
        same = page != "404.html" and page in pages_of.get(e.path, ())
        target = f"{e.path}/{page if same else 'index.html'}"
        href = f"{up}{target}" if local else f"{home(e.path)}/{pretty_urls.pretty(target)}"
        attrs = [f'href="{html.escape(href)}"', f'data-book="{e.path}"']
        if e.path == here:
            attrs.append('aria-current="true"')
        if same:
            attrs.append("data-same-page")
        version = html.escape(e.version or (f"irsync@{e.commit[:7]}" if e.commit else "unreleased"))
        items.append(f'<li><a {" ".join(attrs)}>{e.label} '
                     f'<span class="irsync-book-version">{version}</span></a></li>')
    label = LABELS.get(here, here)
    return (
        '<div class="irsync-book">'
        '<button id="irsync-book-toggle" class="icon-button" type="button" '
        'title="Switch version" aria-haspopup="true" aria-expanded="false" '
        f'aria-controls="irsync-book-list">{label}</button>'
        '<ul id="irsync-book-list" aria-label="Versions" hidden>'
        + "".join(items) + "</ul></div>"
    )


_BAR = '<div class="right-buttons">'


def insert(page_html, menu_html):
    """The page with the menu at the start of its top bar's right buttons.
    A page without a top bar comes back unchanged."""
    count = page_html.count(_BAR)
    if count == 0:
        return page_html
    if count > 1:
        raise SwitcherError("the page has more than one top bar")
    return page_html.replace(_BAR, _BAR + menu_html)


_LANDING = re.compile(r"<!-- switcher -->.*?<!-- /switcher -->", re.DOTALL)


def landing(page_html, menu_html, name="index.html"):
    """A page of the site's own (`name`) with the menu in place of its
    switcher markers."""
    if len(_LANDING.findall(page_html)) != 1:
        raise SwitcherError(f"{name}: expected one <!-- switcher --> ... <!-- /switcher --> pair")
    return _LANDING.sub(lambda _: menu_html, page_html)


def own_pages(site_dir, books):
    """{path: `up`} for the site's own pages in SITE_DIR, those outside the
    books (`books`): each HTML file at the top, and DIR/index.html of a
    folder that is not a book, when it has the switcher markers. `up`
    leads from the page to the site's root, for a --local build; the 404
    page is served at any depth, so it gets "/"."""
    found = {}
    for f in sorted([*site_dir.glob("*.html"), *site_dir.glob("*/index.html")]):
        name = f.relative_to(site_dir).as_posix()
        if f.parent != site_dir and f.parent.name in books:
            continue
        # The landing page must have them; without, the build stops.
        if name == "index.html" or "<!-- switcher -->" in f.read_text(encoding="utf-8"):
            found[name] = "/" if name == "404.html" else ("" if f.parent == site_dir else "../")
    return found


def apply(site_dir, local=False):
    """Add the switcher to every page of every book in SITE_DIR/VERSIONS,
    and to the site's own pages (`own_pages`). With
    `local`, the links stay inside the build (see `menu`)."""
    site_dir = Path(site_dir)
    try:
        text = (site_dir / "VERSIONS").read_text(encoding="utf-8")
    except FileNotFoundError as e:
        raise SwitcherError(f"{e.filename} is missing") from e
    found = entries(text)
    paths = list(_lines(text))
    pages_of = {p: {f.relative_to(site_dir / p).as_posix() for f in (site_dir / p).rglob("*.html")}
                for p in paths}
    for path in paths:
        here = ticked(text, path)
        # A book whose title page has no top bar would get no switcher at
        # all, and every link check would still pass: stop instead.
        index = site_dir / path / "index.html"
        if not index.is_file() or _BAR not in index.read_text(encoding="utf-8"):
            raise SwitcherError(f"{path}/index.html: no top bar ({_BAR}) to put the switcher in")
        for page in sorted(pages_of[path]):
            f = site_dir / path / page
            before = f.read_text(encoding="utf-8")
            try:
                after = insert(before, menu(found, here, page, pages_of, local=local))
            except SwitcherError as e:
                raise SwitcherError(f"{path}/{page}: {e}") from e
            if after != before:
                f.write_text(after, encoding="utf-8")
    for name, up in own_pages(site_dir, set(paths)).items():
        # Each link goes to a book's title page: these pages are in none.
        page = site_dir / name
        html_ = landing(page.read_text(encoding="utf-8"),
                        menu(found, ticked(text, "book"), "index.html", {}, up=up, local=local),
                        name)
        page.write_text(html_, encoding="utf-8")


def main(argv):
    args = argv[1:]
    local = args[:1] == ["--local"]
    if local:
        args = args[1:]
    if len(args) != 1:
        print("usage: switcher.py [--local] SITE_DIR", file=sys.stderr)
        return 2
    try:
        apply(args[0], local=local)
    except SwitcherError as e:
        print(f"switcher.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
