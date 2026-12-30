"""What site/build.sh and tools/build-book.sh share: the checks that mdbook,
d2 and vl-convert are the versions CI builds the book with, so the same
sources give the same pages everywhere.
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


def check_vl_convert(root):
    """vl-convert, which draws the charts (```vega-lite blocks), at exactly
    the version CI uses. Returns its path."""
    pin = _pin(root, "VL_CONVERT_VERSION")
    vl_convert = shutil.which("vl-convert")
    found = vl_convert and _version(vl_convert)
    if not found:
        raise ToolError("vl-convert not found; tools/dev-setup.sh installs it")
    if found != pin:
        raise ToolError(f"the charts are drawn with vl-convert {pin}, found {found}; "
                        f"tools/dev-setup.sh installs {pin}")
    return vl_convert


def check_d2(root):
    """mdbook-d2 and d2, which draw the book's diagrams (```d2 blocks). d2
    at exactly the version CI uses, as mdbook is: another d2 lays out the
    same diagram differently. mdbook-d2 prints no version, so only its
    presence is checked. Returns the path of d2."""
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
    return d2
