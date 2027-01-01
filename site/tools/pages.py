#!/usr/bin/env python3
"""Build the project's own pages with Zola: irsync.org's, and the page of
dist.irsync.org once per release channel (ADR-0073-zola-sites).

Each site has a folder with its settings and its pages: site/irsync.org/ and
site/dist.irsync.org/. They share site/theme/, a Zola theme with the
templates. Zola runs on a working copy under target/site-zola/, into which
this puts the theme and versions.json, the release versions the templates
show (data in versions.py). Nothing under site/ is changed.

Zola writes a link from one Markdown page to another (@/fileset.md) with the
site's full address. irsync.org and its staging copy, dev.irsync.org, serve
the same files, so such a link would lead from staging to irsync.org. This
makes them start at / instead (`local_links`). What names irsync.org on
purpose stays: the canonical link, og:url, the sitemap, and the addresses in
site/_redirects, such as /chat, which each link gives in full.
"""

import json
import re
import shutil
import subprocess
from pathlib import Path

import draw_blocks
import posts
import versions

THEME = "irsync"
PUB = "https://irsync.org"
# The file a build with drafts carries: check.py and deploy.py refuse it.
DRAFTS = "DRAFTS"
# The colours of code, as design tokens. Code stands on the dark terminal
# strip in both themes, so the first three always take their dark value.
CODE = {
    "aqua-ink": ["keyword", "storage", "support.function", "entity.name.function", "entity.name.tag",
                 "entity.name.command"],
    "warn-ink": ["string", "constant"],
    "danger-ink": ["markup.deleted", "invalid"],
    "term-muted": ["comment", "punctuation.definition.comment"],
    # In a shell command, only the program and what is in quotes stand out.
    "term-ink": ["string variable", "string meta.embedded", "string.unquoted", "constant.other.option",
                 "keyword.operator"],
}


class PagesError(Exception):
    """The pages cannot be built."""


# A link or a picture of the page's text; not <link>, whose canonical one
# names irsync.org on purpose.
_OWN_LINK = re.compile(r'(<(?:a|img)\b[^>]*?\s(?:href|src)=")' + re.escape(PUB) + r'(/[^"]*)?(?=")')


def redirects(root):
    """The addresses site/_redirects sends elsewhere."""
    lines = (Path(root) / "site" / "_redirects").read_text(encoding="utf-8").splitlines()
    return {line.split()[0] for line in lines if line.strip() and not line.startswith("#")}


def local_links(html, keep=()):
    """`html` with each link to a page of irsync.org starting at /, except to
    the addresses in `keep`."""
    def fix(m):
        path = m.group(2) or "/"
        return m.group(0) if path in keep else m.group(1) + path
    return _OWN_LINK.sub(fix, html)


def code_theme(tokens, mode):
    """The colours of code in `mode`, light or dark, as a theme in the format
    of VS Code, which Zola reads. `tokens` is site/tokens.json."""
    values = {t["name"]: t["value"] for t in tokens["color"]["tokens"]}

    def colour(name, mode):
        return values[name][mode] if isinstance(values[name], dict) else values[name]
    return {"name": f"irsync-{mode}", "type": "dark",
            "colors": {"editor.foreground": colour("term-ink", mode),
                       "editor.background": colour("term", mode)},
            "tokenColors": [{"scope": scopes, "settings": {
                "foreground": colour(name, mode if name.startswith("term") else "dark")}}
                for name, scopes in CODE.items()]}


def zola(root, zola_bin, site, data, name=None, drafts=False):
    """Runs Zola on a working copy of site/SITE with `data` as its
    versions.json; returns the folder it wrote."""
    root = Path(root)
    work = root / "target" / "site-zola" / (name or site)
    shutil.rmtree(work, ignore_errors=True)
    shutil.copytree(root / "site" / site, work)
    shutil.copytree(root / "site" / "theme", work / "themes" / THEME)
    (work / "versions.json").write_text(json.dumps({**data, "drafts": drafts}, indent=2) + "\n",
                                        encoding="utf-8")
    tokens = json.loads((root / "site" / "tokens.json").read_text(encoding="utf-8"))
    for mode in ("light", "dark"):
        (work / f"code-{mode}.json").write_text(json.dumps(code_theme(tokens, mode)), encoding="utf-8")
    out = work / "public"
    r = subprocess.run([str(zola_bin), "--root", str(work), "build", "--force",
                        "--output-dir", str(out), *(["--drafts"] if drafts else [])],
                       capture_output=True, text=True)
    if r.returncode:
        raise PagesError(f"zola failed on site/{site}:\n{(r.stdout + r.stderr).strip()}")
    return out


def build_site(root, zola_bin, shown, out, drawer=None, drafts=False):
    """irsync.org's own pages into OUT, next to what is there already.
    `shown` are the release versions to show (versions.pick); `drawer` draws
    the charts and diagrams of the pages (draw_blocks.py). With `drafts`, the
    unfinished posts and pages show too, and OUT gets a marker file."""
    out = Path(out)
    posts.check(root, drafts)
    built = zola(root, zola_bin, "irsync.org", versions.data(shown), drafts=drafts)
    if drafts:
        out.mkdir(parents=True, exist_ok=True)
        (out / DRAFTS).write_text("This build shows drafts. Do not deploy it.\n", encoding="utf-8")
    if drawer:
        draw_blocks.draw_pages(built, drawer)
    keep = redirects(root)
    for src in sorted(p for p in built.rglob("*") if p.is_file()):
        rel = src.relative_to(built)
        dst = out / rel
        if dst.exists():
            raise PagesError(f"{rel.as_posix()}: a page of site/irsync.org would replace a file "
                             "the build has put there")
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.suffix == ".html":
            dst.write_text(local_links(src.read_text(encoding="utf-8"), keep), encoding="utf-8")
        else:
            shutil.copy(src, dst)


def book_pages(book):
    """The pages of a built book, as the template names them:
    how-to/run-on-synology for how-to/run-on-synology.html."""
    book = Path(book)
    return sorted(p.relative_to(book).with_suffix("").as_posix() for p in book.rglob("*.html"))


def build_dist(root, zola_bin, out, book=None):
    """The page of dist.irsync.org into OUT/CHANNEL/index.html, once per
    channel, each with its commands for that channel.

    `book` is the /book/ of the site's own build, the one check.py --dist
    reads: the page links a chapter of it only when it has that page. A
    release builds the page alone, without books, and its book has every
    chapter the page names: then `book` is None and the page links them all."""
    data = {"book": book_pages(book) if book else None}
    for channel in versions.CHANNELS:
        built = zola(root, zola_bin, "dist.irsync.org", {**versions.channel_data(channel), **data},
                     name=f"dist.irsync.org-{channel}")
        dst = Path(out) / channel
        dst.mkdir(parents=True, exist_ok=True)
        # The packages repo takes this one page (packaging/repo_page.py).
        shutil.copy(built / "index.html", dst)
