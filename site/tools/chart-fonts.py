#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = ["fonttools[woff]==4.60.1"]
# ///
"""Make the fonts of site/chart-fonts/ from the site's own web fonts.

vl-convert measures a chart's labels in them (site/tools/draw_blocks.py). It
reads only .ttf, and the offline book is built without npm, so they are
checked in. They are not deployed: the reader's browser takes the site's web
fonts.

Run it when site/build.sh says that the npm package has another version of a
font, and commit what it writes. Needs site/node_modules (npm ci in site/).
"""
import argparse
import hashlib
import os
import shutil
import sys

from fontTools.ttLib import TTFont

SITE = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FONTSOURCE = os.path.join(SITE, "node_modules", "@fontsource")
OUT = os.path.join(SITE, "chart-fonts")
FONTS = {"barlow/files/barlow-latin-400-normal.woff2": "Barlow-Regular.ttf",
         "barlow/files/barlow-latin-600-normal.woff2": "Barlow-SemiBold.ttf"}


def main():
    argparse.ArgumentParser(prog="site/tools/chart-fonts.sh", description=__doc__,
                            formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    if not os.path.isdir(FONTSOURCE):
        print("chart-fonts.sh: no site/node_modules: run npm ci in site/ first", file=sys.stderr)
        return 1
    os.makedirs(OUT, exist_ok=True)
    made = []
    for src, name in FONTS.items():
        path = os.path.join(FONTSOURCE, src)
        with open(path, "rb") as f:
            made.append(f"{hashlib.sha256(f.read()).hexdigest()}  {src}\n")
        font = TTFont(path, recalcTimestamp=False)
        font.flavor = None
        font.save(os.path.join(OUT, name))
    with open(os.path.join(OUT, "SOURCES"), "w", encoding="utf-8", newline="\n") as f:
        f.writelines(made)
    shutil.copy(os.path.join(FONTSOURCE, "barlow", "LICENSE"), os.path.join(OUT, "Barlow-LICENSE.txt"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
