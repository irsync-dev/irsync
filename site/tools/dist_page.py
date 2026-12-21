#!/usr/bin/env python3
"""The page of dist.irsync.org, once per channel.

site/dist/index.html is the page, with the shared parts of site/parts/ put
in (parts.py). Its links start at https://irsync.org/; the files it loads
(stylesheet, fonts, icon) sit next to it. The build writes one copy per
channel, OUT/CHANNEL/index.html, each with its commands for that channel:

    dist:channel  the channel's name, in the apt line
    dist:repo     the channel's file for dnf

The beta badge and note (the versions: regions of the header and the page)
show for a beta or an alpha channel only, as on irsync.org before its first
stable release. The release copies the page of the most stable channel that
has a package into the packages repo (packaging/repo_page.py).

Usage: dist_page.py SOURCE_DIR PARTS_DIR OUT
"""

import re
import sys
from pathlib import Path

import parts
import versions

CHANNELS = ("stable", "beta", "alpha")
ROOT = "https://irsync.org/"
# The badge in the header, and the note: prerelease and channel twice each.
REGIONS = {"channel": 2, "Channel": 1, "prerelease": 2}


class DistError(Exception):
    """The page cannot be built."""


def repo_file(channel):
    return "irsync.repo" if channel == "stable" else f"irsync-{channel}.repo"


def render(html, channel):
    """The assembled page `html` for `channel`."""
    shown = [versions.Shown(channel, "-", "2000-01-01")]
    try:
        html = versions.render(html, shown, REGIONS, "site/dist/index.html")
    except versions.VersionsError as e:
        raise DistError(str(e)) from None
    values = {"channel": channel, "repo": repo_file(channel)}
    for name, value in values.items():
        html, n = re.subn(rf"<!-- dist:{name} -->.*?<!-- /dist:{name} -->", value, html, flags=re.S)
        if n == 0:
            raise DistError(f"site/dist/index.html: marker dist:{name} not found")
    left = re.search(r"<!-- /?dist:\w+ -->", html)
    if left:
        raise DistError(f"site/dist/index.html: {left.group(0)} has no partner, or no value")
    return html


def build(source_dir, parts_dir, out):
    """Writes OUT/CHANNEL/index.html for every channel."""
    source_dir, parts_dir, out = Path(source_dir), Path(parts_dir), Path(out)
    found = {p.stem: p.read_text(encoding="utf-8") for p in sorted(parts_dir.glob("*.html"))}
    try:
        page = parts.fill((source_dir / "index.html").read_text(encoding="utf-8"), found, ROOT,
                          "site/dist/index.html", assets="")
    except parts.PartsError as e:
        raise DistError(str(e)) from None
    for channel in CHANNELS:
        dst = out / channel / "index.html"
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(render(page, channel), encoding="utf-8")


def main(argv):
    if len(argv) != 4:
        print("usage: dist_page.py SOURCE_DIR PARTS_DIR OUT", file=sys.stderr)
        return 2
    try:
        build(*argv[1:])
    except (DistError, OSError) as e:
        print(f"dist_page.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
