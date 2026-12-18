#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Build the site: the landing page at /, and the book once per release
channel: /book/ (the main version), /stable/, /beta/, /alpha/ and /dev/ (this
working tree). See "The books" in book/src/contributing/website.md.

OUT defaults to target/site and must be under target/: it is emptied first.

The version switcher links each book on the site that serves it: Dev on
dev.irsync.org, the others on irsync.org (site/tools/switcher.py). With
--local, for site/serve.sh, it links inside the build instead;
site/tools/check.py refuses such a build, so do not deploy one.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
SITE = os.path.join(ROOT, "site")
TOOLS = os.path.join(SITE, "tools")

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


def check_mdbook():
    """mdbook, at exactly the version CI builds the site with, so the same
    sources give the same pages everywhere. No other version builds."""
    with open(os.path.join(ROOT, ".github", "workflows", "site.yml"), encoding="utf-8") as f:
        pin = re.search(r"^ *MDBOOK_VERSION: *([0-9.]+)", f.read(), re.M).group(1)
    mdbook = shutil.which("mdbook")
    found = None
    if mdbook:
        r = subprocess.run([mdbook, "--version"], capture_output=True, text=True)
        m = re.search(r"([0-9][0-9.]*)", r.stdout.splitlines()[0] if r.stdout else "")
        found = m and m.group(1)
    if not found:
        raise Fail("mdbook not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise Fail(f"the site is built with mdbook {pin}, found {found}; "
                   f"tools/dev-setup.sh installs {pin}")
    return mdbook


# The margin d2 leaves around each diagram, in its pixels. d2's own is 100,
# which the page's margins make far too wide. mdbook-d2 has no setting for
# it, but d2 reads D2_PAD, and mdbook-d2 runs d2 with mdbook's environment.
D2_PAD = "10"


def check_d2():
    """mdbook-d2 and d2, which draw the book's diagrams (```d2 blocks). d2
    at exactly the version CI uses, as mdbook is: another d2 lays out the
    same diagram differently. mdbook-d2 prints no version, so only its
    presence is checked."""
    with open(os.path.join(ROOT, ".github", "workflows", "site.yml"), encoding="utf-8") as f:
        pin = re.search(r"^ *D2_VERSION: *([0-9.]+)", f.read(), re.M).group(1)
    if not shutil.which("mdbook-d2"):
        raise Fail("mdbook-d2 not found; tools/dev-setup.sh installs it")
    d2 = shutil.which("d2")
    found = None
    if d2:
        r = subprocess.run([d2, "--version"], capture_output=True, text=True)
        m = re.search(r"([0-9][0-9.]*)", r.stdout.splitlines()[0] if r.stdout else "")
        found = m and m.group(1)
    if not found:
        raise Fail("d2 not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise Fail(f"the site is built with d2 {pin}, found {found}; "
                   f"tools/dev-setup.sh installs {pin}")


def npm_tool(name):
    """A program from site/node_modules/.bin (a .cmd on Windows)."""
    path = os.path.join(SITE, "node_modules", ".bin", name)
    return path + ".cmd" if os.name == "nt" and os.path.exists(path + ".cmd") else path


def build(out, local):
    mdbook = check_mdbook()
    check_d2()

    # The landing page takes its tokens from the system's light or dark
    # setting; tailwind.css imports site/tokens.css. The book takes them from
    # the theme class mdbook puts on <html>.
    tokens = os.path.join(SITE, "tokens.json")
    tool("gen_tokens.py", tokens, "-o", os.path.join(SITE, "tokens.css"))
    tool("gen_tokens.py", tokens, "--light", "html.light, html.rust",
         "--dark", "html.coal, html.navy, html.ayu",
         "-o", os.path.join(ROOT, "book", "theme", "tokens.css"))

    # Start from an empty output, so files removed from site/ do not linger.
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)

    # The books. versions.py lists them, one per line: PATH VERSION COMMIT
    # STATE. The list ships as VERSIONS, so a promote can tell what a build
    # holds. Each book is built from a working copy: today's settings and
    # theme, and the pages of its version's commit (of this working tree for
    # VERSION -), which label_book.py labels with the version. Nothing under
    # book/ is changed.
    versions = os.path.join(out, "VERSIONS")
    with open(versions, "w") as f:
        tool("versions.py", "books", ROOT, stdout=f)
    books = os.path.join(ROOT, "target", "site-books")
    with open(versions) as f:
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
            env=dict(os.environ, D2_PAD=D2_PAD))
        # The book uses the system font stacks from the tokens. The empty
        # theme/fonts/fonts.css keeps mdbook's web fonts out; drop that file
        # too, and its link from every page.
        shutil.rmtree(os.path.join(out, path, "fonts"), ignore_errors=True)
        tool("strip_font_link.py", os.path.join(out, path))
        # Each diagram at its natural width, not stretched to the text's,
        # and without the fonts d2 put in it, which the book never uses.
        tool("tidy_diagrams.py", os.path.join(out, path))

    # The landing page files and install.sh. Everything else in site/ (the
    # tools, the sources, the scripts, the deploy settings) stays behind.
    for name in ("404.html", "robots.txt", "_headers", "_redirects", "install.sh", "install.ps1",
                 "favicon.svg"):
        shutil.copy(os.path.join(SITE, name), out)
    # The landing page itself, with the release versions from git written in.
    tool("versions.py", "render", ROOT, os.path.join(SITE, "index.html"),
         os.path.join(out, "index.html"))

    # The version switcher in every book's top bar and on the landing page.
    # It needs every book built: each link goes to the same page in the other
    # book if that book has it. The landing page opens it with the books' script.
    tool("switcher.py", *(["--local"] if local else []), out)
    shutil.copy(os.path.join(ROOT, "book", "theme", "switcher.js"), out)

    # Its stylesheet: Tailwind CSS and daisyUI, at the versions pinned in
    # site/package-lock.json, compile site/tailwind.css into style.css. npm ci
    # runs only when site/node_modules is missing or older than the lock file.
    stamp = os.path.join(SITE, "node_modules", ".package-lock.json")
    lock = os.path.join(SITE, "package-lock.json")
    if not os.path.isfile(stamp) or os.path.getmtime(lock) > os.path.getmtime(stamp):
        npm = shutil.which("npm")
        if npm is None:
            raise Fail("npm not found; install node (tools/dev-setup.sh says how)")
        run(npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=SITE)
    run(npm_tool("tailwindcss"), "--cwd", SITE, "-i", "tailwind.css",
        "-o", os.path.join(out, "style.css"), "--minify")

    fontsource = os.path.join(SITE, "node_modules", "@fontsource")
    os.makedirs(os.path.join(out, "fonts"))
    for font in FONTS:
        shutil.copy(os.path.join(fontsource, font), os.path.join(out, "fonts"))
    for src, name in FONT_LICENCES.items():
        shutil.copy(os.path.join(fontsource, src), os.path.join(out, "fonts", name))

    # Last, once every page is in place: link to the pages without .html, the
    # addresses Cloudflare serves them at (see pretty_urls.py).
    tool("pretty_urls.py", out)


def main(argv):
    p = argparse.ArgumentParser(prog="site/build.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--local", action="store_true",
                   help="link the version switcher inside the build (for site/serve.sh)")
    p.add_argument("out", metavar="OUT", nargs="?")
    a = p.parse_args(argv)
    try:
        build(out_dir(a.out), a.local)
    except (Fail, OSError) as e:
        print(e if isinstance(e, Fail) else f"site/build.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
