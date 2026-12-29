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
import versions

THEME = "irsync"
PUB = "https://irsync.org"
# Zola's colours for code. The pages do not load them.
HIGHLIGHT = ("giallo-light.css", "giallo-dark.css")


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


def zola(root, zola_bin, site, data, name=None):
    """Runs Zola on a working copy of site/SITE with `data` as its
    versions.json; returns the folder it wrote."""
    root = Path(root)
    work = root / "target" / "site-zola" / (name or site)
    shutil.rmtree(work, ignore_errors=True)
    shutil.copytree(root / "site" / site, work)
    shutil.copytree(root / "site" / "theme", work / "themes" / THEME)
    (work / "versions.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    out = work / "public"
    r = subprocess.run([str(zola_bin), "--root", str(work), "build", "--force",
                        "--output-dir", str(out)], capture_output=True, text=True)
    if r.returncode:
        raise PagesError(f"zola failed on site/{site}:\n{(r.stdout + r.stderr).strip()}")
    return out


def build_site(root, zola_bin, shown, out, drawer=None):
    """irsync.org's own pages into OUT, next to what is there already.
    `shown` are the release versions to show (versions.pick); `drawer` draws
    the charts and diagrams of the pages (draw_blocks.py)."""
    out = Path(out)
    built = zola(root, zola_bin, "irsync.org", versions.data(shown))
    if drawer:
        draw_blocks.draw_pages(built, drawer)
    keep = redirects(root)
    for src in sorted(p for p in built.rglob("*") if p.is_file()):
        rel = src.relative_to(built)
        if rel.name in HIGHLIGHT:
            continue
        dst = out / rel
        if dst.exists():
            raise PagesError(f"{rel.as_posix()}: a page of site/irsync.org would replace a file "
                             "the build has put there")
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.suffix == ".html":
            dst.write_text(local_links(src.read_text(encoding="utf-8"), keep), encoding="utf-8")
        else:
            shutil.copy(src, dst)


def build_dist(root, zola_bin, out):
    """The page of dist.irsync.org into OUT/CHANNEL/index.html, once per
    channel, each with its commands for that channel."""
    for channel in versions.CHANNELS:
        built = zola(root, zola_bin, "dist.irsync.org", versions.channel_data(channel),
                     name=f"dist.irsync.org-{channel}")
        dst = Path(out) / channel
        dst.mkdir(parents=True, exist_ok=True)
        # The packages repo takes this one page (packaging/repo_page.py).
        shutil.copy(built / "index.html", dst)
