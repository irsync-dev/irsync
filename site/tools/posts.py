#!/usr/bin/env python3
"""The blog's posts: site/irsync.org/content/blog/NAME.md, or NAME/index.md
with its pictures next to it (ADR-0073-zola-sites).

pages.py calls check before it builds, because Zola takes a post without a
date or an author and says nothing. check.py asks written_for. How to write a
post: "Writing a post" in book/src/contributing/website.md.
"""

import re
import tomllib
from datetime import date
from pathlib import Path

import versions

BLOG = "site/irsync.org/content/blog"
_HEADER = re.compile(r"\A\+\+\+\s*\n(.*?)^\+\+\+\s*$", re.S | re.M)


class PostError(Exception):
    """A post, or the blog's settings, are not as the build needs them."""


def header(path):
    """The settings of a Markdown page, between its +++ lines."""
    m = _HEADER.match(Path(path).read_text(encoding="utf-8"))
    if not m:
        raise PostError("it must start with its settings, between two lines of +++")
    try:
        return tomllib.loads(m.group(1))
    except tomllib.TOMLDecodeError as e:
        raise PostError(f"its settings are not valid TOML: {e}") from None


def written_for(path):
    """The irsync version an old post was written for, or None."""
    return header(path).get("extra", {}).get("written_for")


def _problem(given):
    """What is wrong with the settings of a finished post, or None."""
    for name in ("title", "description"):
        if not isinstance(given.get(name), str) or not given[name].strip():
            return f"it needs a {name}"
    if not isinstance(given.get("date"), date):
        return "it needs a date, such as date = 2027-01-15"
    authors = given.get("authors")
    if (not isinstance(authors, list) or not authors
            or not all(isinstance(a, str) and a.strip() for a in authors)):
        return 'it needs authors, a list of names: authors = ["Ada Example"]'
    version = given.get("extra", {}).get("written_for")
    if version is not None and (not isinstance(version, str) or versions.parse(version) is None):
        return f"written_for = {version!r} is not a version of irsync, such as 0.1.0-beta.11"
    return None


def check(root, drafts=False):
    """Stops on a post that lacks a setting, and on a blog that is half
    turned on. A draft may be unfinished, unless the build shows drafts."""
    root = Path(root)
    blog = root / BLOG
    index = blog / "_index.md"
    theme = tomllib.loads((root / "site/theme/theme.toml").read_text(encoding="utf-8"))
    linked = theme.get("extra", {}).get("blog", False)
    try:
        hidden = header(index).get("draft", False)
    except PostError as e:
        raise PostError(f"{BLOG}/_index.md: {e}") from None
    if linked == hidden:
        raise PostError(f"blog = {str(linked).lower()} in site/theme/theme.toml, the header's link, "
                        f"does not fit draft = {str(hidden).lower()} in {BLOG}/_index.md: "
                        "turn both on, or neither")
    for path in sorted(blog.rglob("*.md")):
        if path == index:
            continue
        name = path.relative_to(root).as_posix()
        try:
            given = header(path)
            if given.get("draft", False) and not drafts:
                continue
            problem = _problem(given)
            if not problem and hidden and not drafts:
                problem = (f"it is no draft, but the blog is still hidden: set blog = true in "
                           f"site/theme/theme.toml and take draft = true out of {BLOG}/_index.md")
        except PostError as e:
            problem = str(e)
        if problem:
            raise PostError(f"{name}: {problem}")
