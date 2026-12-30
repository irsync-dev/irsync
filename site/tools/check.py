#!/usr/bin/env python3
"""Check the built site: links, no fonts, references to moved files, documented
flags.

Without SITE_DIR, only the documented flags are checked, which needs no
build of the site: tools/ci.sh check runs that on every pull request."""

import argparse
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

import posts
from pages import DRAFTS
from switcher import DEV_URL, PUB_URL

# Repository paths that the book replaces; Tasks 3-7 delete them one by one.
MOVED_FILES = [
    "docs/daemon.md",
    "docs/protocol.md",
    "docs/telemetry.md",
    "docs/DELTA_RECEIVE.md",
    "docs/IRSYNC_VS_RSYNC.md",
    "docs/NETSTRESS_HOW_IT_WORKS.md",
    "docs/STRESS_BUG_HUNTING.md",
    "DEVELOPMENT.md",
]

# Files that name the moved paths on purpose, and trees that record history.
MOVED_IGNORED_FILES = {"site/tools/check.py", "site/tools/test_check.py"}
MOVED_IGNORED_PREFIXES = ("docs/adr/", "target/")


# ---- links ----------------------------------------------------------------


class _Page(HTMLParser):
    """Collects the ids and the relative references of one HTML page."""

    def __init__(self):
        super().__init__()
        self.ids = set()
        self.refs = []

    def handle_starttag(self, tag, attrs):
        # The address a page gives itself for link cards.
        given = dict(attrs)
        if tag == "meta" and given.get("property") == "og:url" and given.get("content"):
            self.refs.append(given["content"])
        for name, value in attrs:
            if value is None:
                continue
            if name == "id" or (tag == "a" and name == "name"):
                self.ids.add(value)
            elif name in ("href", "src"):
                self.refs.append(value)


def _parse(path):
    page = _Page()
    page.feed(path.read_text(encoding="utf-8", errors="replace"))
    return page


_PUB = urlsplit(PUB_URL)
_DEV = urlsplit(DEV_URL)
_SITES = {(_PUB.scheme, _PUB.netloc), (_DEV.scheme, _DEV.netloc)}


def _in_dev(path):
    return path == "/dev" or path.startswith("/dev/")


def redirects(site_dir):
    """The addresses that the build's `_redirects` sends elsewhere, such as /chat."""
    path = Path(site_dir) / "_redirects"
    if not path.is_file():
        return set()
    lines = path.read_text(encoding="utf-8").splitlines()
    return {line.split()[0] for line in lines if line.strip() and not line.startswith("#")}


def _ref_problem(site_dir, pages, src, rel_src, ref):
    """What is wrong with `ref` on page `src` (shown as `rel_src`), or None.
    `pages` caches the parsed pages by path."""
    dev_dir = site_dir / "dev"
    parts = urlsplit(ref)
    site = (parts.scheme, parts.netloc) in _SITES
    if site:
        if parts.netloc == _PUB.netloc and _in_dev(parts.path):
            return (f"{rel_src}: {ref}: irsync.org has no /dev/; "
                    f"link to {DEV_URL}{parts.path} instead")
        if not parts.fragment and parts.path in redirects(site_dir):
            return None
        target = site_dir / unquote(parts.path).lstrip("/")
    elif parts.scheme or parts.netloc:
        return None
    elif parts.path.startswith("/"):
        target = site_dir / unquote(parts.path).lstrip("/")
    elif parts.path:
        target = src.parent / unquote(parts.path)
    else:
        target = src
    target = target.resolve()
    if (not site and target.is_relative_to(dev_dir)
            and not src.is_relative_to(dev_dir)):
        return (f"{rel_src}: {ref}: dev/ is only on dev.irsync.org; "
                f"link to {DEV_URL}/dev/... instead")
    if target.is_dir():
        target = target / "index.html"
    elif not target.exists() and target.with_name(target.name + ".html").is_file():
        # x for x.html, as Cloudflare serves the page (pretty_urls.py).
        target = target.with_name(target.name + ".html")
    if not target.is_file():
        return f"{rel_src}: {ref}: no such file"
    if parts.fragment and parts.fragment != "top" and target.suffix == ".html":
        if target not in pages:
            pages[target] = _parse(target)
        if unquote(parts.fragment) not in pages[target].ids:
            return f"{rel_src}: {ref}: no id #{parts.fragment}"
    return None


def check_links(site_dir):
    """Every relative href/src resolves to a file; a #fragment to an id in it.

    A link to irsync.org or dev.irsync.org is checked against this build too:
    both sites serve it. irsync.org serves it without dev/ (the promote
    leaves it out), so a link there must name dev.irsync.org, and a relative
    one may only come from a page inside dev/."""
    site_dir = Path(site_dir).resolve()
    pages = {p: _parse(p) for p in sorted(site_dir.rglob("*.html"))}
    problems = []
    for src, page in list(pages.items()):
        rel_src = src.relative_to(site_dir)
        for ref in page.refs:
            problem = _ref_problem(site_dir, pages, src, rel_src, ref)
            if problem:
                problems.append(problem)
    return problems


_LOC = re.compile(r"<loc>([^<]*)</loc>")


def check_sitemap(site_dir):
    """Every address in the sitemap, which Zola writes for the site's own
    pages, is a page of irsync.org."""
    site_dir = Path(site_dir).resolve()
    sitemap = site_dir / "sitemap.xml"
    if not sitemap.is_file():
        return ["sitemap.xml: no such file"]
    problems = []
    found = _LOC.findall(sitemap.read_text(encoding="utf-8"))
    if not found:
        problems.append("sitemap.xml: names no page")
    for ref in found:
        if not ref.startswith(PUB_URL + "/"):
            problems.append(f"sitemap.xml: {ref}: not on {PUB_URL}")
            continue
        problem = _ref_problem(site_dir, {}, site_dir / "index.html", "sitemap.xml", ref)
        if problem:
            problems.append(problem)
    return problems


_ATOM = "{http://www.w3.org/2005/Atom}"


def check_feed(site_dir):
    """The blog has a feed, and every address in it is a page of irsync.org:
    a feed reader needs them in full."""
    site_dir = Path(site_dir).resolve()
    feed = site_dir / "blog" / "atom.xml"
    if not feed.is_file():
        return ["blog/atom.xml: no such file"] if (site_dir / "blog").is_dir() else []
    try:
        root = ET.parse(feed).getroot()
    except ET.ParseError as e:
        return [f"blog/atom.xml: {e}"]
    problems = []
    for link in root.iter(f"{_ATOM}link"):
        ref = link.get("href", "")
        if not ref.startswith(PUB_URL + "/"):
            problems.append(f"blog/atom.xml: {ref}: not on {PUB_URL}")
            continue
        problem = _ref_problem(site_dir, {}, site_dir / "index.html", "blog/atom.xml", ref)
        if problem:
            problems.append(problem)
    return problems


def check_drafts(site_dir):
    """The build does not show drafts (site/build.sh --drafts)."""
    if (Path(site_dir) / DRAFTS).exists():
        return ["this build shows drafts: do not deploy it"]
    return []


# The Markdown files of the repository that GitHub shows and that link to the
# site: their links to irsync.org and dev.irsync.org are checked like the
# site's own (#334).
REPO_DOCS = ["README.md", "SECURITY.md"]

_SITE_URL = re.compile(r"https://(?:dev\.)?irsync\.org(?:/[^\s)>\]`'\"]*)?")


def check_doc_links(repo, site_dir, docs=REPO_DOCS):
    """Every link to irsync.org or dev.irsync.org in `docs`, files of `repo`,
    names a page and an id that this build has."""
    site_dir = Path(site_dir).resolve()
    pages = {}
    problems = []
    for doc in docs:
        text = (Path(repo) / doc).read_text(encoding="utf-8")
        for ref in _SITE_URL.findall(text):
            # The link stands outside the site, like a page outside dev/.
            problem = _ref_problem(site_dir, pages, site_dir / "index.html", doc,
                                   ref.rstrip(".,;:"))
            if problem:
                problems.append(problem)
    return problems


# The files the packages repo has next to the page of dist.irsync.org, written
# there by packaging/update-repo.py, not by the site build.
DIST_GIVEN = {"irsync.asc", "irsync.gpg", "irsync.repo", "irsync-beta.repo", "irsync-alpha.repo"}


def check_dist_links(site_dir, dist_dir):
    """The page of dist.irsync.org, once per channel in DIST_DIR (site/build.py
    --dist): every link to irsync.org or dev.irsync.org names a page and an id
    that this build of irsync.org has, and every relative one a file next to
    the page or one the packages repo gives it."""
    site_dir, dist_dir = Path(site_dir).resolve(), Path(dist_dir).resolve()
    pages = {}
    problems = []
    found = sorted(dist_dir.glob("*/index.html"))
    if not found:
        return [f"{dist_dir}: no page of dist.irsync.org"]
    for page in found:
        rel = f"dist/{page.parent.name}/index.html"
        for ref in _parse(page).refs:
            parts = urlsplit(ref)
            if parts.scheme in ("https", "http") and _SITE_URL.fullmatch(ref.split("#")[0]):
                problem = _ref_problem(site_dir, pages, site_dir / "index.html", rel, ref)
            elif parts.scheme or parts.netloc or ref.startswith("#"):
                problem = None
            elif parts.path in DIST_GIVEN or (page.parent / unquote(parts.path)).is_file():
                problem = None
            else:
                problem = f"{rel}: {ref}: no such file"
            if problem:
                problems.append(problem)
    return problems


def check_html_links(site_dir):
    """No link inside the site ends in .html. Cloudflare serves x.html at x
    and redirects x.html there, so such a link costs a redirect
    (site/tools/pretty_urls.py)."""
    site_dir = Path(site_dir).resolve()
    problems = []
    for src in sorted(site_dir.rglob("*.html")):
        for ref in _parse(src).refs:
            parts = urlsplit(ref)
            if parts.scheme or parts.netloc or not parts.path.endswith(".html"):
                continue
            better = parts.path[: -len(".html")]
            if better == "index" or better.endswith("/index"):
                better = better[: -len("index")] or "./"
            problems.append(f"{src.relative_to(site_dir)}: {ref}: link to {better} instead; "
                            "the site redirects .html addresses")
    return problems


# ---- fonts ----------------------------------------------------------------

_FONT_SUFFIXES = {".woff", ".woff2", ".ttf", ".otf", ".eot"}

# The web fonts that ship: Barlow, Atkinson Hyperlegible Next and JetBrains Mono,
# in the top-level fonts/ directory (see site/build.sh), which the book shares.
_ALLOWED_FONT = re.compile(
    r"fonts/(atkinson-hyperlegible-next|barlow|barlow-semi-condensed|jetbrains-mono)"
    r"-latin-\d{3}-(normal|italic)\.woff2"
)


def check_fonts(site_dir):
    """No font files and no `fonts/` directory ship, except the site's own
    web fonts in the top-level `fonts/`. The book loads those from there;
    this keeps mdbook's web fonts out."""
    site_dir = Path(site_dir).resolve()
    problems = []
    for p in sorted(site_dir.rglob("*")):
        rel = p.relative_to(site_dir)
        if p.is_dir() and p.name == "fonts":
            if rel.as_posix() != "fonts":
                problems.append(f"{rel}: a fonts directory ships")
        elif p.is_file() and p.suffix.lower() in _FONT_SUFFIXES:
            if not _ALLOWED_FONT.fullmatch(rel.as_posix()):
                problems.append(f"{rel}: a font file ships")
    return problems


# ---- moved files ----------------------------------------------------------


def _tracked_text_files(repo):
    out = subprocess.run(
        ["git", "-C", str(repo), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout.decode()
    for rel in filter(None, out.split("\0")):
        if rel in MOVED_IGNORED_FILES or rel.startswith(MOVED_IGNORED_PREFIXES):
            continue
        path = Path(repo) / rel
        if not path.is_file():
            continue
        try:
            yield rel, path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue


def check_moved(repo, moved):
    """References, in tracked text files, to moved paths that are already gone."""
    repo = Path(repo)
    patterns = []
    for rel in moved:
        if (repo / rel).exists():
            continue
        name = re.escape(Path(rel).name)
        # By full path, or by bare name; neither as the tail of another path,
        # nor followed by a word character: daemon.mdns is a config key, not
        # daemon.md.
        # A bare name is captured with the rest of its path-like token, so a
        # link such as `x.md` or `x.md#top` can be resolved.
        path = re.compile("(?<![\\w./-])" + re.escape(rel) + "(?!\\w)")
        bare = re.compile("(?<![\\w./-])(" + name + ")(?!\\w)[\\w./#-]*")
        patterns.append((rel, path, bare))
    problems = []
    if not patterns:
        return problems
    for rel, text in _tracked_text_files(repo):
        here = (repo / rel).parent
        for lineno, line in enumerate(text.splitlines(), 1):
            for moved_rel, path, bare in patterns:
                hit = path.search(line) or any(
                    not (here / m.group(0).split("#")[0].rstrip(".")).is_file()
                    for m in bare.finditer(line)
                )
                if hit:
                    problems.append(f"{rel}:{lineno}: refers to moved file {moved_rel}")
    return problems


# ---- command-line flags ---------------------------------------------------

_OPTION = re.compile(
    r"^\s+(?:(-[A-Za-z0-9@]),?\s*)?(--[A-Za-z0-9][A-Za-z0-9-]*)?(?:\.\.\.)?(?:[ <\[=]|$)"
)
_COMMAND = re.compile(r"^  ([a-z][a-z0-9-]*)(?:\s|$)")


def _help(binary, path):
    return subprocess.run(
        [str(binary), *path, "--help"], check=True, capture_output=True, text=True
    ).stdout


def _is_command(binary, name):
    """Whether `name` is a command of `binary`, listed in its help or not.

    `binary NAME --help` describes the command when NAME is one, and the
    whole program when NAME is only an argument; the usage line tells.
    """
    r = subprocess.run([str(binary), name, "--help"], capture_output=True, text=True)
    usage = re.search(r"^Usage: \S+ (\S+)", r.stdout, re.MULTILINE)
    return r.returncode == 0 and usage is not None and usage.group(1) == name


# Flags the help hides on purpose, as (command words, flag). A flag counts
# only when the binary accepts it: `show --debug --help` prints the help and
# exits 0, and an unknown flag exits 2.
HIDDEN_FLAGS = [(("show",), "--debug")]


def hidden_flags(binary):
    return {
        flag
        for path, flag in HIDDEN_FLAGS
        if subprocess.run(
            [str(binary), *path, flag, "--help"], capture_output=True, text=True
        ).returncode
        == 0
    }


def cli_flags(binary, _path=(), also=()):
    """Every --long and -s option of `binary --help`, and of its subcommands.

    The help does not list a hidden command, such as `irsync
    verify-signature`. `also` names words to try as top-level commands too;
    those that are not commands are ignored.

    A command's description, the text above its usage line, may name other
    spellings in backticks: `irsync man --help` says that `--man`, `help
    --man` and `help --full` do the same. irsync turns those into the
    command before it reads its options, so no Options section lists them;
    they count as flags too.
    """
    text = _help(binary, _path)
    flags = set()
    commands = []
    section = None
    described = True
    for line in text.splitlines():
        if line.startswith("Usage:"):
            described = False
            continue
        if described:
            for span in _SPAN.findall(line):
                flags.update(_flags_in(span))
            continue
        if re.match(r"^[A-Z][A-Za-z ]*:$", line):
            section = line[:-1]
            continue
        if section == "Options":
            m = _OPTION.match(line)
            if m:
                flags.update(f for f in m.groups() if f)
        elif section == "Commands":
            m = _COMMAND.match(line)
            if m and m.group(1) != "help":
                commands.append(m.group(1))
    commands += sorted(n for n in set(also) - set(commands) if _is_command(binary, n))
    for name in commands:
        flags |= cli_flags(binary, (*_path, name))
    return flags


_LONG_FLAG = re.compile(r"(?<![\w-])(--[A-Za-z0-9][A-Za-z0-9-]*)")
_SPAN = re.compile(r"`([^`]+)`")
_COMMAND_LINE = re.compile(r"^(?:\$ )?irsync ")


def _flags_in(text):
    return _LONG_FLAG.findall(text)


def _documented(paths):
    """(path, line number, text) of every place whose flags are checked: the
    irsync command lines in code blocks and inline code, and the first
    column of the tables of book/src/reference/command-line.md."""
    for path in map(Path, paths):
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, FileNotFoundError):
            continue
        is_table_page = path.as_posix().endswith("book/src/reference/command-line.md")
        in_fence = False
        for lineno, line in enumerate(text.splitlines(), 1):
            if line.lstrip().startswith(("```", "~~~")):
                in_fence = not in_fence
                continue
            if in_fence:
                stripped = line.strip()
                if _COMMAND_LINE.match(stripped):
                    yield path, lineno, stripped
            else:
                for span in _SPAN.findall(line):
                    if _COMMAND_LINE.match(span.strip()):
                        yield path, lineno, span
                if is_table_page and line.lstrip().startswith("|"):
                    cells = line.strip().strip("|").split("|")
                    if cells:
                        yield path, lineno, cells[0]


_FIRST_WORD = re.compile(r"^(?:\$ )?irsync ([a-z][a-z0-9-]*)(?:\s|$)")


def documented_commands(paths):
    """The first word after `irsync` on every documented command line: the
    commands the pages use, and some words that are only arguments."""
    words = set()
    for _path, _lineno, text in _documented(paths):
        m = _FIRST_WORD.match(text.strip())
        if m:
            words.add(m.group(1))
    return words


def check_flags(paths, flags):
    """--flags on documented irsync command lines, and in the first column of
    the tables of book/src/reference/command-line.md, must exist in `flags`."""
    problems = []
    for path, lineno, text in _documented(paths):
        for flag in _flags_in(text):
            if flag not in flags:
                problems.append(f"{path}:{lineno}: unknown flag {flag}")
    return problems


def site_sources(repo):
    """The sources of the site's own pages: the templates and the Markdown."""
    repo = Path(repo)
    found = sorted((repo / "site/theme/templates").rglob("*.html"))
    contents = sorted(repo.glob("site/*/content"))
    pages = [p for c in contents for p in sorted(c.rglob("*.md"))]
    if not found or not pages:
        raise SystemExit("check.py: no templates in site/theme/templates or no pages in "
                         "site/*/content: have they moved?")
    return found + pages


def flag_sources(repo):
    """The sources of the site's own pages whose irsync flags are checked:
    all but a post written for an older irsync, which shows its commands."""
    return [p for p in site_sources(repo) if p.suffix != ".md" or not posts.written_for(p)]


# ---- CLI ------------------------------------------------------------------


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--irsync", type=Path, help="irsync binary, to check documented flags")
    ap.add_argument("--dist", type=Path, metavar="DIST_DIR",
                    help="also check the page of dist.irsync.org in DIST_DIR (site/build.py --dist)")
    ap.add_argument("site_dir", type=Path, nargs="?",
                    help="the built site; without it, only the flags are checked")
    args = ap.parse_args(argv)
    if args.site_dir is None and not args.irsync:
        ap.error("nothing to check: give SITE_DIR, --irsync, or both")

    repo = Path(
        subprocess.run(
            ["git", "-C", str(Path(__file__).resolve().parent), "rev-parse", "--show-toplevel"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
    )
    problems = []
    if args.site_dir is not None:
        problems += check_links(args.site_dir) + check_html_links(args.site_dir)
        problems += check_sitemap(args.site_dir) + check_feed(args.site_dir)
        problems += check_drafts(args.site_dir)
        problems += check_doc_links(repo, args.site_dir)
        problems += check_fonts(args.site_dir)
        problems += check_moved(repo, MOVED_FILES)
        if args.dist is not None:
            problems += check_dist_links(args.site_dir, args.dist)
    if args.irsync:
        pages = sorted((repo / "book/src").rglob("*.md"))
        pages += flag_sources(repo) + [repo / "README.md"]
        # The pages may use a command the help hides; its flags count too.
        known = cli_flags(args.irsync, also=documented_commands(pages))
        problems += check_flags(pages, known | hidden_flags(args.irsync))
    for p in problems:
        print(p)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
