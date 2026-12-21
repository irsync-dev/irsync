#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Builds the web admin's page (ADR-0059) from web/ into
crates/irsync-web/app/, which is checked in and compiled into irsync, so
that a build of irsync needs neither dx nor Node.

First dx, at the version pinned in tools/dev-setup.py, builds the app to
WebAssembly. Then Tailwind CSS and daisyUI, at the versions pinned in
site/package-lock.json (npm ci runs when site/node_modules is missing or
older than the lock), compile web/irsync-web-app/style.css on the site's
tokens into assets/app-HASH.css, which index.html links to. The build gives
the same bytes on any Linux machine and in any folder (#956): Cargo's home
is written as /cargo, web/ is a workspace of its own that builds
irsync-web-api inside it (web/irsync-web-api), dx runs from the same
path everywhere, and the stylesheet does not go through dx's asset!, which
would write the folder it was built in into the WebAssembly. On macOS it does not yet, so build there in a Linux container, or let
CI tell you.

With --check nothing is written: the page is built aside and compared with
crates/irsync-web/app/. The exit status is then 0 when they match, 1 when a
file differs (each is named), and 3 when dx or npm is not here. CI runs it
on Linux.
"""
import argparse
import filecmp
import hashlib
import os
import re
import shutil
import stat
import subprocess
import sys

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
WEB = os.path.join(ROOT, "web")
APP = os.path.join(WEB, "irsync-web-app")
SITE = os.path.join(ROOT, "site")
DEST = os.path.join(ROOT, "crates", "irsync-web", "app")
CARGO_HOME = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
NAME = "build-web-app.sh"


class Missing(Exception):
    """A tool is not here."""


class Fail(Exception):
    pass


def run(*cmd, **kw):
    if subprocess.call(list(cmd), **kw) != 0:
        raise Fail(f"{NAME}: {os.path.basename(cmd[0])} failed")


def dx_pin():
    with open(os.path.join(ROOT, "tools", "dev-setup.py")) as f:
        return re.search(r'^DX_PIN = "(.*)"$', f.read(), re.M).group(1)


def find_dx():
    """The dx at the pinned version: on PATH, or where tools/dev-setup.sh
    puts it."""
    pin = dx_pin()
    for dx in (shutil.which("dx"), os.path.join(CARGO_HOME, "bin", "dx")):
        if not dx or not os.path.isfile(dx):
            continue
        out = subprocess.run([dx, "--version"], capture_output=True, text=True).stdout
        if re.match(rf"dioxus {re.escape(pin)}\b", out):
            return dx
    raise Missing(f"{NAME}: needs dx {pin}: tools/dev-setup.sh installs it")


def fixed_dx(dx):
    """A copy of dx at the same path on every machine. dx has Cargo run it
    around rustc for the workspace's crates (RUSTC_WORKSPACE_WRAPPER), and
    Cargo mixes that path into those crates' hashes, which reach the
    WebAssembly through their symbols. The folder must be the user's own and
    closed to others: what runs from it builds the page."""
    if not hasattr(os, "getuid"):
        return dx
    folder = f"/tmp/irsync-web-app-dx-{dx_pin()}"
    try:
        os.mkdir(folder, 0o700)
    except FileExistsError:
        pass
    st = os.lstat(folder)
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o022:
        raise Fail(f"{NAME}: {folder} must be a folder of your own that nobody else may write "
                   "to; remove it and run again")
    copy = os.path.join(folder, "dx")
    if not (os.path.isfile(copy) and filecmp.cmp(dx, copy, shallow=False)):
        part = f"{copy}.{os.getpid()}"
        shutil.copyfile(dx, part)
        os.chmod(part, 0o700)
        os.replace(part, copy)
    return copy


def npm_tool(name):
    path = os.path.join(SITE, "node_modules", ".bin", name)
    return path + ".cmd" if os.name == "nt" and os.path.exists(path + ".cmd") else path


def stylesheet(out):
    """Compiles the stylesheet into out/assets, named by its contents so the
    web admin may let browsers keep it, and links it from out/index.html."""
    stamp = os.path.join(SITE, "node_modules", ".package-lock.json")
    lock = os.path.join(SITE, "package-lock.json")
    if not os.path.isfile(stamp) or os.path.getmtime(lock) > os.path.getmtime(stamp):
        npm = shutil.which("npm")
        if npm is None:
            raise Missing(f"{NAME}: needs npm: install node (tools/dev-setup.sh says how)")
        run(npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=SITE)
    run(sys.executable, os.path.join(SITE, "tools", "gen_tokens.py"),
        os.path.join(SITE, "tokens.json"), "-o", os.path.join(SITE, "tokens.css"))
    css = os.path.join(WEB, "target", "app.css")
    run(npm_tool("tailwindcss"), "-i", os.path.join(APP, "style.css"), "-o", css, "--minify")
    with open(css, "rb") as f:
        body = f.read()
    name = f"app-{hashlib.sha256(body).hexdigest()[:16]}.css"
    os.makedirs(os.path.join(out, "assets"), exist_ok=True)
    with open(os.path.join(out, "assets", name), "wb") as f:
        f.write(body)
    index = os.path.join(out, "index.html")
    with open(index, encoding="utf-8") as f:
        html = f.read()
    if html.count("</head>") != 1:
        raise Fail(f"{NAME}: dx's index.html has no single </head> to link the stylesheet before")
    html = html.replace("</head>", f'<link rel="stylesheet" href="/assets/{name}"></head>')
    with open(index, "w", encoding="utf-8", newline="") as f:
        f.write(html)


def build(out):
    """Builds the page into out, which it empties first: dx adds to its
    output folder and never clears it."""
    dx = fixed_dx(find_dx())
    work = os.path.join(WEB, "target", "web-app-out")
    shutil.rmtree(work, ignore_errors=True)
    # dx copies from a folder of its own, which keeps every earlier build.
    shutil.rmtree(os.path.join(WEB, "target", "dx"), ignore_errors=True)
    # Panic messages hold the paths of the crates' sources: Cargo's home is
    # written as /cargo, so they are the same on every machine.
    env = dict(os.environ, RUSTFLAGS=f"--remap-path-prefix={CARGO_HOME}=/cargo",
               CARGO_TARGET_DIR=os.path.join(WEB, "target"))
    env.pop("CARGO_BUILD_TARGET", None)
    run(dx, "bundle", "--platform", "web", "--release", "--package", "irsync-web-app",
        "--out-dir", work, cwd=WEB, env=env)
    shutil.rmtree(out, ignore_errors=True)
    shutil.copytree(os.path.join(work, "public"), out)
    stylesheet(out)


def files(top):
    found = set()
    for d, _, names in os.walk(top):
        for n in names:
            found.add(os.path.relpath(os.path.join(d, n), top).replace(os.sep, "/"))
    return found


def check():
    aside = os.path.join(WEB, "target", "web-app-check")
    build(aside)
    want, have = files(aside), files(DEST)
    differ = sorted(want ^ have)
    differ += sorted(f for f in want & have
                     if not filecmp.cmp(os.path.join(aside, f), os.path.join(DEST, f), shallow=False))
    if not differ:
        print(f"{NAME}: crates/irsync-web/app matches web/")
        return 0
    for f in differ:
        print(f"{NAME}: differs from a fresh build: crates/irsync-web/app/{f}", file=sys.stderr)
    print(f"{NAME}: run tools/build-web-app.sh on Linux and commit crates/irsync-web/app",
          file=sys.stderr)
    return 1


def main(argv):
    p = argparse.ArgumentParser(prog=NAME, description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--check", action="store_true",
                   help="compare a fresh build with crates/irsync-web/app; write nothing there")
    a = p.parse_args(argv)
    try:
        if a.check:
            return check()
        build(DEST)
        print(f"{NAME}: built crates/irsync-web/app")
        return 0
    except Missing as e:
        print(e, file=sys.stderr)
        return 3
    except (Fail, OSError) as e:
        print(e if isinstance(e, Fail) else f"{NAME}: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
