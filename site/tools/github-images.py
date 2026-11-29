#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Draw the pictures irsync shows on GitHub from their sources in site/github/:
the org avatar (avatar.svg, 512x512) and the repo's social preview
(social-preview.html, 1280x640). GitHub takes only PNG or JPG, and both are
uploaded by hand: the avatar under the org's Settings, Profile; the preview
under the repo's Settings, General, Social preview.

Needs Google Chrome or Chromium (CHROME names it, if it is not found), and
site/node_modules for the fonts.
"""
import argparse
import os
import shutil
import subprocess
import sys

SITE = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
DIR = os.path.join(SITE, "github")
CHROMES = ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
           "google-chrome", "chromium", "chromium-browser", "chrome"]


def find_chrome():
    if os.environ.get("CHROME"):
        return os.environ["CHROME"]
    for c in CHROMES:
        found = shutil.which(c)
        if found:
            return found
    return None


def shot(chrome, source, out, width, height):
    subprocess.run([chrome, "--headless", "--disable-gpu", "--hide-scrollbars",
                    "--force-device-scale-factor=1", "--allow-file-access-from-files",
                    "--virtual-time-budget=2000", f"--window-size={width},{height}",
                    f"--screenshot={out}", "file://" + source.replace(os.sep, "/")],
                   stderr=subprocess.DEVNULL, check=True)
    print(f"wrote {out}")


def main(argv):
    p = argparse.ArgumentParser(prog="site/tools/github-images.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.parse_args(argv)
    chrome = find_chrome()
    if chrome is None:
        print("Google Chrome or Chromium not found; set CHROME to its path", file=sys.stderr)
        return 1
    try:
        if not os.path.isdir(os.path.join(SITE, "node_modules", "@fontsource")):
            npm = shutil.which("npm") or "npm"
            subprocess.run([npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=SITE,
                           check=True)
        shot(chrome, os.path.join(DIR, "avatar.svg"), os.path.join(DIR, "avatar.png"), 512, 512)
        shot(chrome, os.path.join(DIR, "social-preview.html"),
             os.path.join(DIR, "social-preview.png"), 1280, 640)
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"github-images.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
