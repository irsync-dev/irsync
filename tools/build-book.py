#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Builds the offline book every release ships (ADR-0051): the whole book,
as mdbook makes it, readable from disk, with the man pages irsync(1),
fileset(1) and irsync.toml(5) as pages of its "Manual pages" part.

Writes OUTDIR/book/ (the book; doc/book/ in a release archive) and
OUTDIR/book.json, which says what it is: {"version", "platform", "commit"}.
The version comes from packaging/dist/dist.toml and the commit from git,
unless --version and --commit name them: then it builds where there is no
git checkout too, such as from a source archive, and the links into the
source tree are checked against the files on disk. Without git, the man
pages also need their date in IRSYNC_MAN_DATE (tools/build-man.py).
packaging/dist/build.py takes such a directory (IRSYNC_BOOK_DIR) or runs
this. The book is the same for every platform; only its man pages are the
platform's own (--platform, as tools/build-man.sh).

It works on a copy of book/ under target/book-build/PLATFORM and changes
nothing under book/. site/tools/label_book.py labels the copy with the
version and turns links into the source tree into GitHub links at the
release's tag (the commit, for a version with ".dev"). The copy leaves out
what only the website needs: the version switcher, the edit links, the
print page and mdbook's web fonts. Search stays. The man pages come from
tools/build-man.py --format book, put into the pages mdbook made for them.

It needs mdbook, d2 and vl-convert at the versions in
.github/workflows/site.yml, mdbook-d2 and pandoc; tools/dev-setup.sh installs them.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
TOOLS = os.path.join(ROOT, "site", "tools")
sys.path.insert(0, TOOLS)
import book_tools  # noqa: E402
import draw_blocks  # noqa: E402

PLATFORMS = ["unix", "windows"]
# The man pages, by their file under man/, with the title the sidebar shows.
PAGES = [("irsync.1", "irsync(1)"), ("fileset.1", "fileset(1)"),
         ("irsync.toml.5", "irsync.toml(5)")]
PLACE = '<div id="irsync-man-page"></div>'
HOME = "https://irsync.org/"


class Fail(Exception):
    pass


def run(*cmd, **kw):
    r = subprocess.run(list(cmd), **kw)
    if r.returncode:
        name = cmd[1] if cmd[0] == sys.executable else cmd[0]
        raise Fail(f"{os.path.basename(str(name))} failed")
    return r


def git(*args):
    return subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True,
                          check=True).stdout.strip()


def head():
    """The commit and the branch (- for none) checked out at ROOT."""
    if not os.path.exists(os.path.join(ROOT, ".git")):
        raise Fail(f"{ROOT} is not a git checkout: give the commit with --commit")
    try:
        return git("rev-parse", "HEAD"), git("branch", "--show-current") or "-"
    except (OSError, subprocess.CalledProcessError) as e:
        raise Fail(f"cannot read the commit from git: give it with --commit ({e})") from None


def dist_version():
    with open(os.path.join(ROOT, "packaging", "dist", "dist.toml"), "rb") as f:
        version = str(tomllib.load(f).get("package", {}).get("version", ""))
    if not version:
        raise Fail("no version found in packaging/dist/dist.toml")
    return version


def offline_settings(text):
    """book.toml without what only the website needs, and with the print
    page off: it opens the print dialog as it loads."""
    out = []
    for line in text.splitlines():
        if line.startswith(("site-url = ", "edit-url-template = ")):
            continue
        if line.startswith("additional-js = "):
            line = line.replace('"theme/switcher.js", ', "").replace(', "theme/switcher.js"', "")
            line = line.replace("[", '["theme/offline.js", ', 1)
        out.append(line)
    if not any(l.startswith("additional-js = ") for l in out):
        raise Fail("book/book.toml has no additional-js line")
    text = "\n".join(out) + "\n"
    return text + \
        "\n# Written by tools/build-book.py: the offline book has no print page.\n" \
        "[output.html.print]\nenable = false\n"


def build(out, platform, version=None, commit=None):
    """version and commit are None to take them from the checkout. A commit
    given names no branch: the one checked out may hold another."""
    if commit is not None and not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise Fail(f"--commit {commit!r} is not a full commit (40 lowercase hex digits)")
    if version is not None and not re.fullmatch(r"[0-9A-Za-z.+-]+", version):
        raise Fail(f"--version {version!r} is not a version")
    mdbook = book_tools.check_mdbook(ROOT)
    book_tools.check_d2(ROOT)
    try:
        vl_convert = book_tools.check_vl_convert(ROOT)
    except book_tools.ToolError as e:
        # There is no download for FreeBSD or Windows on arm64.
        raise Fail(f"{e}. A release build can take a finished book instead: "
                   "name its folder in IRSYNC_BOOK_DIR") from None
    version = version or dist_version()
    branch = "-"
    if commit is None:
        commit, branch = head()
    released = ".dev" not in version

    work = os.path.join(ROOT, "target", "book-build", platform)
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    shutil.copy(os.path.join(ROOT, "book", "book.toml"), work)
    shutil.copytree(os.path.join(ROOT, "book", "theme"), os.path.join(work, "theme"))
    shutil.copytree(os.path.join(ROOT, "book", "src"), os.path.join(work, "src"))
    run(sys.executable, os.path.join(TOOLS, "gen_tokens.py"), os.path.join(ROOT, "site", "tokens.json"),
        "--light", "html.light, html.rust", "--dark", "html.coal, html.navy, html.ayu",
        "-o", os.path.join(work, "theme", "tokens.css"))
    run(sys.executable, os.path.join(TOOLS, "label_book.py"), work, "book",
        version if released else "-", commit, branch)

    toml = os.path.join(work, "book.toml")
    with open(toml, encoding="utf-8") as f:
        settings = offline_settings(f.read())
    with open(toml, "w", encoding="utf-8", newline="\n") as f:
        f.write(settings)
    with open(os.path.join(work, "theme", "offline.js"), "w", encoding="utf-8", newline="\n") as f:
        f.write("// Written by tools/build-book.py: the offline book opens from disk,\n"
                "// so the title in the menu bar links to the website (theme/home-link.js).\n"
                f"window.irsyncHome = {json.dumps(HOME)};\n")

    # The man pages: a page of the book each, which mdbook makes with the
    # sidebar and the theme, and into which their HTML goes afterwards.
    # Through mdbook's Markdown reader, a blank line in a code example
    # inside a list would end the HTML there.
    man = os.path.join(work, "src", "man")
    os.makedirs(man)
    for name, title in PAGES:
        with open(os.path.join(man, name + ".md"), "w", encoding="utf-8", newline="\n") as f:
            f.write(f"# {title}\n\n{PLACE}\n")
    with open(os.path.join(work, "src", "SUMMARY.md"), "a", encoding="utf-8", newline="\n") as f:
        f.write("\n# Manual pages\n\n" + "".join(f"- [{t}](man/{n}.md)\n" for n, t in PAGES))

    build_man = os.path.join(ROOT, "tools", "build-man.cmd" if os.name == "nt" else "build-man.sh")
    with tempfile.TemporaryDirectory() as pieces:
        run(build_man, "--format", "book", "--platform", platform, pieces)
        dest = os.path.join(out, "book")
        shutil.rmtree(dest, ignore_errors=True)
        run(mdbook, "build", work, "-d", dest, env=dict(os.environ, D2_PAD=book_tools.D2_PAD))
        for name, _ in PAGES:
            page = os.path.join(dest, "man", name + ".html")
            with open(page, encoding="utf-8") as f:
                text = f.read()
            with open(os.path.join(pieces, name + ".html"), encoding="utf-8") as f:
                piece = f.read()
            if text.count(PLACE) != 1:
                raise Fail(f"{page}: expected one {PLACE}")
            with open(page, "w", encoding="utf-8", newline="\n") as f:
                f.write(text.replace(PLACE, piece))

    # mdbook's own web fonts and its 404 page, made for a server.
    shutil.rmtree(os.path.join(dest, "fonts"), ignore_errors=True)
    for name in ("404.html", os.path.join("theme", "switcher.js")):
        try:
            os.remove(os.path.join(dest, name))
        except FileNotFoundError:
            pass
    run(sys.executable, os.path.join(TOOLS, "strip_font_link.py"), dest)
    # The diagrams as the site has them (site/build.py).
    run(sys.executable, os.path.join(TOOLS, "tidy_diagrams.py"), dest)
    draw_blocks.draw_pages(dest, draw_blocks.Drawer(ROOT, vl_convert))
    with open(os.path.join(out, "book.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump({"version": version, "platform": platform, "commit": commit}, f, indent=2)
        f.write("\n")


def main(argv):
    p = argparse.ArgumentParser(prog="tools/build-book.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--platform", choices=PLATFORMS, default="unix",
                   help="the platform of the man pages in it (default: unix)")
    p.add_argument("--version", help="the version it documents "
                   "(default: the one in packaging/dist/dist.toml)")
    p.add_argument("--commit", help="the full commit it is built from "
                   "(default: the one checked out; needed without git)")
    p.add_argument("out", metavar="OUTDIR")
    args = p.parse_args(argv)
    try:
        build(os.path.abspath(args.out), args.platform, args.version, args.commit)
    except (Fail, book_tools.ToolError, draw_blocks.DrawError, OSError, subprocess.CalledProcessError) as e:
        print(f"build-book.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
