#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Write the page of dist.irsync.org into OUT, with its stylesheets, fonts and
icon. update-repo.py does this for the packages repo on every release; run by
hand, it makes a copy to look at: open OUT/index.html.

The commands on the page are for CHANNEL. The colours, fonts and text sizes
come from site/tokens.json, as on irsync.org. Nothing here needs npm: the
release job that runs this holds the signing key.
"""
import argparse
import os
import re
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "repo")
SITE = os.path.join(os.path.dirname(HERE), "site")
sys.path.insert(0, os.path.join(SITE, "tools"))
import gen_tokens  # noqa: E402

CHANNELS = ["stable", "beta", "alpha"]


def render(html, channel):
    """The page with its marked regions filled in for channel."""
    mark = "<!-- {}page:{} -->"
    if channel == "stable":
        html = re.sub(r"[ \t]*<!-- page:prerelease -->.*?<!-- /page:prerelease -->\n?", "", html,
                      flags=re.S)
    else:
        html = html.replace(mark.format("", "prerelease"), "")
        html = html.replace(mark.format("/", "prerelease"), "")
    values = {"channel": channel, "Channel": channel.capitalize(),
              "repo": "irsync.repo" if channel == "stable" else f"irsync-{channel}.repo"}
    html = re.sub(r"<!-- page:(\w+) -->.*?<!-- /page:\1 -->", lambda m: values[m[1]], html,
                  flags=re.S)
    if "page:" in html:
        raise ValueError("packaging/repo/index.html: a page: marker has no partner")
    return html


def write_page(out, channel):
    """Writes the page and all it loads into the directory out."""
    with open(os.path.join(REPO, "index.html"), encoding="utf-8") as f:
        html = render(f.read(), channel)
    with open(os.path.join(out, "index.html"), "w", encoding="utf-8") as f:
        f.write(html)
    gen_tokens.main([os.path.join(SITE, "tokens.json"), "-o", os.path.join(out, "tokens.css")])
    shutil.copyfile(os.path.join(REPO, "style.css"), os.path.join(out, "style.css"))
    shutil.copyfile(os.path.join(SITE, "favicon.svg"), os.path.join(out, "favicon.svg"))
    # Emptied first, so a font the page no longer uses does not linger.
    fonts = os.path.join(out, "fonts")
    shutil.rmtree(fonts, ignore_errors=True)
    shutil.copytree(os.path.join(REPO, "fonts"), fonts)


def main(argv):
    p = argparse.ArgumentParser(prog="repo_page.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--channel", choices=CHANNELS, default="beta",
                   help="the channel the commands are for (default: %(default)s)")
    p.add_argument("out", metavar="OUT")
    a = p.parse_args(argv)
    try:
        os.makedirs(a.out, exist_ok=True)
        write_page(a.out, a.channel)
    except (OSError, ValueError) as e:
        print(f"repo_page.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
