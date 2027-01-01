#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Build the site: its own pages (site/irsync.org/, built with Zola), and the
book once per release channel: /book/ (the main version), /stable/,
/beta/, /alpha/ and /dev/ (this working tree). See "The books" in
book/src/contributing/website.md. The page of dist.irsync.org goes next to
it, into OUT-dist/CHANNEL/; with --dist, the build makes only that.

OUT defaults to target/site and must be under target/: it is emptied first.

The version switcher links each book on the site that serves it: Dev on
dev.irsync.org, the others on irsync.org (site/tools/switcher.py). With
--local, for site/serve.sh, it links inside the build instead;
site/tools/check.py refuses such a build, so do not deploy one. With --drafts,
unfinished posts and pages show too, and that build cannot be deployed either.
"""
import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
SITE = os.path.join(ROOT, "site")
TOOLS = os.path.join(SITE, "tools")
sys.path.insert(0, TOOLS)
import book_tools  # noqa: E402
import draw_blocks  # noqa: E402
import pages  # noqa: E402
import posts  # noqa: E402
import versions  # noqa: E402

# The web fonts of the landing page and the book: Barlow for headings, labels
# and the release versions, Atkinson Hyperlegible Next for running text,
# JetBrains Mono for code. Only the faces tailwind.css and book/theme/irsync.css
# name, Latin only, and each family's licence (SIL Open Font License), which
# must ship with it. The two Barlow packages carry the same Barlow Project
# licence.
FONTS = ["atkinson-hyperlegible-next/files/atkinson-hyperlegible-next-latin-400-normal.woff2",
         "atkinson-hyperlegible-next/files/atkinson-hyperlegible-next-latin-400-italic.woff2",
         "atkinson-hyperlegible-next/files/atkinson-hyperlegible-next-latin-600-normal.woff2",
         "barlow/files/barlow-latin-400-normal.woff2",
         "barlow/files/barlow-latin-600-normal.woff2",
         "barlow-semi-condensed/files/barlow-semi-condensed-latin-400-normal.woff2",
         "barlow-semi-condensed/files/barlow-semi-condensed-latin-600-normal.woff2",
         "jetbrains-mono/files/jetbrains-mono-latin-400-normal.woff2",
         "jetbrains-mono/files/jetbrains-mono-latin-400-italic.woff2",
         "jetbrains-mono/files/jetbrains-mono-latin-600-normal.woff2"]
FONT_LICENCES = {"atkinson-hyperlegible-next/LICENSE": "atkinson-hyperlegible-next-OFL.txt",
                 "barlow/LICENSE": "barlow-OFL.txt",
                 "jetbrains-mono/LICENSE": "jetbrains-mono-OFL.txt"}


class Fail(Exception):
    pass


def run(*cmd, **kw):
    if subprocess.run(list(cmd), **kw).returncode:
        name = cmd[1] if cmd[0] == sys.executable else cmd[0]
        raise Fail(f"site/build.sh: {os.path.basename(str(name))} failed")


def tool(name, *args, **kw):
    """Runs one of the site's own Python tools."""
    run(sys.executable, os.path.join(TOOLS, name), *args, **kw)


def out_dir(arg):
    """OUT, checked: it is emptied below, so it must be a directory under target/."""
    os.makedirs(os.path.join(ROOT, "target"), exist_ok=True)
    out = arg or os.path.join(ROOT, "target", "site")
    arg = out
    base = os.path.basename(os.path.normpath(out))
    parent = os.path.dirname(os.path.abspath(out))
    if not os.path.isdir(parent):
        raise Fail(f"refusing to build into '{arg}': its parent directory does not exist")
    parent = os.path.realpath(parent)
    target = os.path.join(ROOT, "target") + os.sep
    if base in (".", "..", "") or not (parent + os.sep).startswith(target):
        raise Fail(f"refusing to build into '{arg}': not under {target}")
    return os.path.join(parent, base)


def npm_tool(name):
    """A program from site/node_modules/.bin (a .cmd on Windows)."""
    path = os.path.join(SITE, "node_modules", ".bin", name)
    return path + ".cmd" if os.name == "nt" and os.path.exists(path + ".cmd") else path


def stylesheet(out):
    """OUT/style.css: Tailwind CSS and daisyUI, at the versions pinned in
    site/package-lock.json, compile site/tailwind.css. npm ci runs only when
    site/node_modules is missing or older than the lock file."""
    stamp = os.path.join(SITE, "node_modules", ".package-lock.json")
    lock = os.path.join(SITE, "package-lock.json")
    if not os.path.isfile(stamp) or os.path.getmtime(lock) > os.path.getmtime(stamp):
        npm = shutil.which("npm")
        if npm is None:
            raise Fail("npm not found; install node (tools/dev-setup.sh says how)")
        run(npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=SITE)
    run(npm_tool("tailwindcss"), "--cwd", SITE, "-i", "tailwind.css",
        "-o", os.path.join(out, "style.css"), "--minify")


def fonts(out):
    """OUT/fonts/: the web fonts and their licences."""
    fontsource = os.path.join(SITE, "node_modules", "@fontsource")
    # The charts' labels are measured in copies of these fonts.
    with open(os.path.join(SITE, "chart-fonts", "SOURCES"), encoding="utf-8") as f:
        for want, src in (line.split() for line in f):
            with open(os.path.join(fontsource, src), "rb") as font:
                if hashlib.sha256(font.read()).hexdigest() != want:
                    raise Fail(f"site/build.sh: site/chart-fonts/ was made from another version of {src}; "
                               "run site/tools/chart-fonts.sh and commit what it writes")
    os.makedirs(os.path.join(out, "fonts"))
    for font in FONTS:
        shutil.copy(os.path.join(fontsource, font), os.path.join(out, "fonts"))
    for src, name in FONT_LICENCES.items():
        shutil.copy(os.path.join(fontsource, src), os.path.join(out, "fonts", name))


def tokens():
    """The token CSS of the pages and of the book, from site/tokens.json."""
    # The pages take their tokens from the system's light or dark setting;
    # tailwind.css imports site/tokens.css. The book takes them from the
    # theme class mdbook puts on <html>.
    path = os.path.join(SITE, "tokens.json")
    tool("gen_tokens.py", path, "-o", os.path.join(SITE, "tokens.css"))
    tool("gen_tokens.py", path, "--light", "html.light, html.rust",
         "--dark", "html.coal, html.navy, html.ayu",
         "-o", os.path.join(ROOT, "book", "theme", "tokens.css"))


def build_dist(out, book=None):
    """The page of dist.irsync.org into OUT/CHANNEL/, once per channel, each
    with its stylesheet, fonts and icon (site/tools/pages.py). No books: the
    release builds this alone, without mdbook, d2 or the git history. The
    site's build hands over its /book/, so the page links only the chapters
    that book has (check.py --dist checks the links against it)."""
    zola = book_tools.check_zola(ROOT)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    pages.build_dist(ROOT, zola, out, book)
    shared = os.path.join(out, ".shared")
    os.makedirs(shared)
    stylesheet(shared)
    fonts(shared)
    for channel in sorted(os.listdir(out)):
        if channel == ".shared":
            continue
        shutil.copy(os.path.join(shared, "style.css"), os.path.join(out, channel))
        shutil.copytree(os.path.join(shared, "fonts"), os.path.join(out, channel, "fonts"))
        shutil.copy(os.path.join(SITE, "favicon.svg"), os.path.join(out, channel))
    shutil.rmtree(shared)


def build(out, local, drafts=False):
    zola = book_tools.check_zola(ROOT)
    mdbook = book_tools.check_mdbook(ROOT)
    d2 = book_tools.check_d2(ROOT)
    vl_convert = book_tools.check_vl_convert(ROOT)
    charts = draw_blocks.Drawer(ROOT, vl_convert)

    tokens()

    # Start from an empty output, so files removed from site/ do not linger.
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)

    # The books. versions.py lists them, one per line: PATH VERSION COMMIT
    # STATE. The list ships as VERSIONS, so a promote can tell what a build
    # holds. Each book is built from a working copy: today's settings and
    # theme, and the pages of its version's commit (of this working tree for
    # VERSION -), which label_book.py labels with the version. Nothing under
    # book/ is changed.
    listed = os.path.join(out, "VERSIONS")
    with open(listed, "w") as f:
        tool("versions.py", "books", ROOT, stdout=f)
    books = os.path.join(ROOT, "target", "site-books")
    with open(listed) as f:
        lines = [line.split() for line in f if line.strip()]
    for path, version, commit, state in lines:
        work = os.path.join(books, path)
        shutil.rmtree(work, ignore_errors=True)
        os.makedirs(work)
        shutil.copy(os.path.join(ROOT, "book", "book.toml"), work)
        shutil.copytree(os.path.join(ROOT, "book", "theme"), os.path.join(work, "theme"))
        if version == "-":
            shutil.copytree(os.path.join(ROOT, "book", "src"), os.path.join(work, "src"))
        else:
            # All of that commit's pages or none: versions.py says what went wrong.
            try:
                tool("versions.py", "pages", ROOT, commit, os.path.join(work, "src"))
            except Fail:
                raise Fail(f"cannot build the book of {version}") from None
        tool("label_book.py", work, path, version, commit, state)
        run(mdbook, "build", work, "-d", os.path.join(out, path),
            env=dict(os.environ, D2_PAD=book_tools.D2_PAD))
        # The book uses the system font stacks from the tokens. The empty
        # theme/fonts/fonts.css keeps mdbook's web fonts out; drop that file
        # too, and its link from every page.
        shutil.rmtree(os.path.join(out, path, "fonts"), ignore_errors=True)
        tool("strip_font_link.py", os.path.join(out, path))
        # Each diagram at its natural width, not stretched to the text's,
        # and without the fonts d2 put in it, which the book never uses.
        tool("tidy_diagrams.py", os.path.join(out, path))
        # The charts. mdbook-d2 has drawn the diagrams.
        try:
            draw_blocks.draw_pages(os.path.join(out, path), charts)
        except draw_blocks.DrawError as e:
            raise Fail(f"site/build.sh: {path}/{e}") from None

    # The files served next to the pages, and install.sh. Everything else in
    # site/ (the tools, the sources, the scripts, the deploy settings) stays
    # behind.
    for name in ("robots.txt", "_headers", "_redirects", "install.sh", "install.ps1",
                 "favicon.svg"):
        shutil.copy(os.path.join(SITE, name), out)
    # The site's own pages, with the release versions from git.
    pages.build_site(ROOT, zola, versions.pick(versions.from_git(ROOT)), out,
                     draw_blocks.Drawer(ROOT, vl_convert, d2), drafts)

    # The version switcher in every book's top bar and in the header of the
    # site's own pages.
    # It needs every book built: each link goes to the same page in the other
    # book if that book has it. The landing page opens it with the books' script.
    tool("switcher.py", *(["--local"] if local else []), out)
    shutil.copy(os.path.join(ROOT, "book", "theme", "switcher.js"), out)

    stylesheet(out)
    fonts(out)

    # Last, once every page is in place: link to the pages without .html, the
    # addresses Cloudflare serves them at (see pretty_urls.py).
    tool("pretty_urls.py", out)

    # The page of dist.irsync.org, next to the site, for check.py --dist.
    # It is not part of irsync.org.
    build_dist(out + "-dist", os.path.join(out, "book"))


def main(argv):
    p = argparse.ArgumentParser(prog="site/build.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--local", action="store_true",
                   help="link the version switcher inside the build (for site/serve.sh)")
    p.add_argument("--drafts", action="store_true",
                   help="show unfinished posts and pages too (for site/serve.sh)")
    p.add_argument("--dist", action="store_true",
                   help="build only the page of dist.irsync.org, once per channel "
                        "(OUT defaults to target/site-dist)")
    p.add_argument("out", metavar="OUT", nargs="?")
    a = p.parse_args(argv)
    try:
        if a.dist:
            book_tools.check_zola(ROOT)
            tokens()
            build_dist(out_dir(a.out or os.path.join(ROOT, "target", "site-dist")))
        else:
            build(out_dir(a.out), a.local, a.drafts)
    except (Fail, OSError, book_tools.ToolError, pages.PagesError, versions.VersionsError,
            draw_blocks.DrawError, posts.PostError) as e:
        print(e if isinstance(e, Fail) else f"site/build.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
