#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Installs what tools/build-book.sh needs on a Linux x86_64 runner: mdbook,
mdbook-d2, d2 and vl-convert, which build the book, and the pandoc that builds
the man pages inside it. Each at the version tools/dev-setup.py pins, checked
against the SHA-256 it keeps there, so CI and a developer's machine build
the same book. Puts them on the PATH of later steps.
"""
import hashlib
import os
import platform
import re
import tarfile
import urllib.request
import zipfile

import releaselib as rl

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DEV_SETUP = os.path.join(ROOT, "tools", "dev-setup.py")
PANDOC_VERSION = os.path.join(ROOT, "crates", "irsync-man", "pages", "pandoc-version")
MUSL = "x86_64-unknown-linux-musl"


def pin(text, pattern, what):
    m = re.search(pattern, text, re.M)
    if not m:
        rl.fail(f"tools/dev-setup.py has no {what}.")
    return m.group(1)


def tools(text, pandoc):
    """(name, url, sha256, member) of each tool: member is the program's
    path in the archive."""
    mdbook = pin(text, r'^ *"mdbook": "([^"]+)",', "mdbook version")
    mdbook_d2 = pin(text, r'^ *"mdbook-d2": "([^"]+)",', "mdbook-d2 version")
    d2 = pin(text, r'^D2_PIN = "([^"]+)"', "D2_PIN")
    vl = pin(text, r'^VL_CONVERT_PIN = "([^"]+)"', "VL_CONVERT_PIN")
    have = pin(text, r'^PANDOC_HASHES_FOR = "([^"]+)"', "PANDOC_HASHES_FOR")
    if have != pandoc:
        rl.fail(f"tools/dev-setup.py has hashes for pandoc {have}, "
                f"crates/irsync-man/pages/pandoc-version names {pandoc}.")
    sha = lambda key, what: pin(text, rf'^ *"{re.escape(key)}": "([0-9a-f]{{64}})",', what)
    gh = "https://github.com"
    return [
        ("mdbook", f"{gh}/rust-lang/mdBook/releases/download/v{mdbook}/mdbook-v{mdbook}-{MUSL}.tar.gz",
         sha(f"mdbook:{MUSL}", "SHA-256 for mdbook"), "mdbook"),
        ("mdbook-d2", f"{gh}/danieleades/mdbook-d2/releases/download/v{mdbook_d2}/mdbook-d2-{MUSL}.tar.gz",
         sha(f"mdbook-d2:{MUSL}", "SHA-256 for mdbook-d2"), "mdbook-d2"),
        ("d2", f"{gh}/terrastruct/d2/releases/download/v{d2}/d2-v{d2}-linux-amd64.tar.gz",
         table_hash(text, "D2_SHA256"), f"d2-v{d2}/bin/d2"),
        ("vl-convert", f"{gh}/vega/vl-convert/releases/download/v{vl}/vl-convert_linux-64.zip",
         table_hash(text, "VL_CONVERT_SHA256", "linux-64"), "bin/vl-convert"),
        ("pandoc", f"{gh}/jgm/pandoc/releases/download/{pandoc}/pandoc-{pandoc}-linux-amd64.tar.gz",
         table_hash(text, "PANDOC_SHA256"), f"pandoc-{pandoc}/bin/pandoc"),
    ]


def table_hash(text, table, key="linux-amd64"):
    """The hash of this runner's archive in the table of that name: d2's and
    pandoc's use the same key."""
    m = re.search(rf"^{table} = \{{\n(.*?)^\}}", text, re.M | re.S)
    if not m:
        rl.fail(f"tools/dev-setup.py has no {table}.")
    return pin(m.group(1), rf'^ *"{key}": "([0-9a-f]{{64}})",', f"{key} hash in {table}")


def run(argv):
    if argv:
        raise rl.Usage
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        rl.fail("it installs the Linux x86_64 builds only.")
    with open(DEV_SETUP, encoding="utf-8") as f:
        text = f.read()
    with open(PANDOC_VERSION, encoding="utf-8") as f:
        pandoc = f.read().strip()
    temp = os.environ["RUNNER_TEMP"]
    dest = os.path.join(temp, "book-tools")
    os.makedirs(dest, exist_ok=True)
    for name, url, want, member in tools(text, pandoc):
        archive = os.path.join(temp, f"{name}.archive")
        urllib.request.urlretrieve(url, archive)
        with open(archive, "rb") as f:
            got = hashlib.sha256(f.read()).hexdigest()
        if got != want:
            rl.fail(f"{url} has SHA-256 {got}, not {want}.")
        if url.endswith(".zip"):
            with zipfile.ZipFile(archive) as z:
                data = z.read(member)
        else:
            with tarfile.open(archive) as tar:
                src = tar.extractfile(member)
                if src is None:
                    rl.fail(f"{url} has no {member}.")
                data = src.read()
        program = os.path.join(dest, name)
        with open(program, "wb") as out:
            out.write(data)
        os.chmod(program, 0o755)
        print(f"installed {name} from {url}")
    with open(os.environ["GITHUB_PATH"], "a") as f:
        f.write(dest + "\n")


if __name__ == "__main__":
    rl.main(run, "install-book-tools.sh", __doc__)
