#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Put the page of dist.irsync.org into OUT: index.html with its stylesheet,
fonts and icon. The packages workflow does this into the packages repo on
every run; run by hand, it makes a copy to look at: open OUT/index.html.

site/build.py --dist builds the page once per channel, the same way as the
pages of irsync.org (ADR-0063). With --pages, this takes it from that build
(the packages workflow builds it in a job of its own, without secrets, and
hands it over). Without, it runs the build first, which needs npm.

The page is for CHANNEL. Without --channel, for the most stable channel that
has a package in OUT (a checkout of the packages repo): the commands of an
empty channel would find nothing to install. With no package there, beta.
"""
import argparse
import glob
import importlib.util
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
CHANNELS = ["stable", "beta", "alpha"]
# What a page of the build holds; anything else of an older page in OUT goes.
PAGE_FILES = ("index.html", "style.css", "favicon.svg")
OLD_FILES = ("tokens.css",)


def _update_repo():
    """update-repo.py, for where it keeps each channel's packages."""
    spec = importlib.util.spec_from_file_location("update_repo", os.path.join(HERE, "update-repo.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def channel_of(repo):
    """The most stable channel with a package in the packages repo REPO, or
    None when it has none."""
    ur = _update_repo()
    apt = os.path.join(repo, "apt")
    for channel in CHANNELS:
        if glob.glob(os.path.join(apt, ur.apt_pool(channel), "*.deb")) or any(
                glob.glob(os.path.join(ur.rpm_dir(repo, channel, a), "*.rpm"))
                for a in ur.RPM_ARCHES):
            return channel
    return None


def write_page(out, channel, pages):
    """Copies the page of CHANNEL from PAGES (site/build.py --dist) into OUT."""
    src = os.path.join(pages, channel)
    for name in PAGE_FILES:
        if not os.path.isfile(os.path.join(src, name)):
            raise ValueError(f"{src}: no {name}; build it with site/build.sh --dist")
    for name in PAGE_FILES:
        shutil.copyfile(os.path.join(src, name), os.path.join(out, name))
    for name in OLD_FILES:
        if os.path.exists(os.path.join(out, name)):
            os.remove(os.path.join(out, name))
    # Emptied first, so a font the page no longer uses does not linger.
    fonts = os.path.join(out, "fonts")
    shutil.rmtree(fonts, ignore_errors=True)
    shutil.copytree(os.path.join(src, "fonts"), fonts)


def main(argv):
    p = argparse.ArgumentParser(prog="repo_page.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--channel", choices=CHANNELS,
                   help="the channel the commands are for (default: from OUT's packages, else beta)")
    p.add_argument("--pages", metavar="DIR",
                   help="the pages of site/build.py --dist (default: build them into target/site-dist)")
    p.add_argument("out", metavar="OUT")
    a = p.parse_args(argv)
    try:
        os.makedirs(a.out, exist_ok=True)
        pages = a.pages
        if pages is None:
            pages = os.path.join(ROOT, "target", "site-dist")
            if subprocess.run([sys.executable, os.path.join(ROOT, "site", "build.py"), "--dist",
                               pages]).returncode:
                return 1
        write_page(a.out, a.channel or channel_of(a.out) or "beta", pages)
    except (OSError, ValueError) as e:
        print(f"repo_page.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
