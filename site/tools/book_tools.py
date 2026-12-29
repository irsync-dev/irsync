"""What site/build.sh and tools/build-book.sh share: the checks that mdbook
and d2 are the versions CI builds the book with, so the same sources give
the same pages everywhere.
"""
import os
import re
import shutil
import subprocess


class ToolError(Exception):
    pass


# The margin d2 leaves around each diagram, in its pixels. d2's own is 100,
# which the page's margins make far too wide. mdbook-d2 has no setting for
# it, but d2 reads D2_PAD, and mdbook-d2 runs d2 with mdbook's environment.
D2_PAD = "10"


def _pin(root, name):
    with open(os.path.join(root, ".github", "workflows", "site.yml"), encoding="utf-8") as f:
        return re.search(rf"^ *{name}: *([0-9.]+)", f.read(), re.M).group(1)


def _version(program):
    r = subprocess.run([program, "--version"], capture_output=True, text=True)
    m = re.search(r"([0-9][0-9.]*)", r.stdout.splitlines()[0] if r.stdout else "")
    return m and m.group(1)


def check_mdbook(root):
    """mdbook, at exactly the version CI builds the site with. No other
    version builds. Returns its path."""
    pin = _pin(root, "MDBOOK_VERSION")
    mdbook = shutil.which("mdbook")
    found = mdbook and _version(mdbook)
    if not found:
        raise ToolError("mdbook not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise ToolError(f"the book is built with mdbook {pin}, found {found}; "
                        f"tools/dev-setup.sh installs {pin}")
    return mdbook


def check_zola(root):
    """Zola, which builds the site's own pages, at exactly the version CI
    uses: its releases change what templates may say. Returns its path."""
    pin = _pin(root, "ZOLA_VERSION")
    zola = shutil.which("zola")
    found = zola and _version(zola)
    if not found:
        raise ToolError("zola not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise ToolError(f"the site is built with zola {pin}, found {found}; "
                        f"tools/dev-setup.sh installs {pin}")
    return zola


def check_d2(root):
    """mdbook-d2 and d2, which draw the book's diagrams (```d2 blocks). d2
    at exactly the version CI uses, as mdbook is: another d2 lays out the
    same diagram differently. mdbook-d2 prints no version, so only its
    presence is checked."""
    pin = _pin(root, "D2_VERSION")
    if not shutil.which("mdbook-d2"):
        raise ToolError("mdbook-d2 not found; tools/dev-setup.sh installs it")
    d2 = shutil.which("d2")
    found = d2 and _version(d2)
    if not found:
        raise ToolError("d2 not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise ToolError(f"the book is built with d2 {pin}, found {found}; "
                        f"tools/dev-setup.sh installs {pin}")
