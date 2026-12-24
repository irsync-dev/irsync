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
the same bytes on Linux and macOS, in any folder (#956, #1040): Cargo's
home is written as /cargo, web/ is a workspace of its own that builds
irsync-web-api inside it (web/irsync-web-api), this script stands in as
rustc's wrapper and gives each crate a hash made only of what is the same
on every machine (Cargo's own holds the machine's system and the path of
dx), and the stylesheet does not go through dx's asset!, which would write
the folder it was built in into the WebAssembly. Windows is untried.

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
import shlex
import shutil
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


def rustc_wrapper_key(args, cargo_home, web):
    """What a crate's hash is made of in place of Cargo's own: its name,
    package and version, source file, crate types, edition, cfgs (features
    among them), the names of the crates it uses, and whether it is built
    for WebAssembly or for the machine. Cargo's hash also holds the
    machine's system (for build scripts and proc macros, and through them
    every crate that uses one) and the path of dx (#1040)."""
    homes = {cargo_home, os.path.realpath(cargo_home)}
    webs = {web, os.path.realpath(web)}

    def plain(path):
        path = os.path.abspath(path)
        for prefixes, name in ((webs, "/web"), (homes, "/cargo")):
            for p in sorted(prefixes, key=len, reverse=True):
                if path == p or path.startswith(p + os.sep):
                    return name + path[len(p):].replace(os.sep, "/")
        return path.replace(os.sep, "/")

    key = [f"package={os.environ.get('CARGO_PKG_NAME', '')}@{os.environ.get('CARGO_PKG_VERSION', '')}"]
    target = "host"
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("--crate-name", "--crate-type", "--cfg", "--edition") and i + 1 < len(args):
            key.append(f"{a}={args[i + 1]}")
            i += 2
            continue
        if a == "--target" and i + 1 < len(args):
            target = args[i + 1]
            i += 2
            continue
        if a == "--extern" and i + 1 < len(args):
            key.append("--extern=" + args[i + 1].split("=", 1)[0])
            i += 2
            continue
        if a.startswith("--edition="):
            key.append(a)
        elif a.endswith(".rs") and not a.startswith("-"):
            key.append("source=" + plain(a))
        i += 1
    key.append("target=" + target)
    return hashlib.sha256("\n".join(key).encode()).hexdigest()[:16]


def rustc_wrapper_args(argv, cargo_home, web):
    """argv, rustc (or dx, then rustc) and its arguments, with Cargo's hash
    of the crate (-C metadata) replaced by rustc_wrapper_key's."""
    meta = rustc_wrapper_key(argv[1:], cargo_home, web)
    out = []
    i = 0
    while i < len(argv):
        if argv[i] == "-C" and i + 1 < len(argv) and argv[i + 1].startswith("metadata="):
            out += ["-C", f"metadata={meta}"]
            i += 2
        elif argv[i].startswith("-Cmetadata="):
            out.append(f"-Cmetadata={meta}")
            i += 1
        else:
            out.append(argv[i])
            i += 1
    return out


def rustc_wrapper(argv):
    """Runs as Cargo's RUSTC_WRAPPER, so that each crate's hash, and with it
    the symbols that reach the WebAssembly, are the same on every machine."""
    out = rustc_wrapper_args(argv, CARGO_HOME, WEB)
    os.execvp(out[0], out)


def wrapper_program():
    """A program for RUSTC_WRAPPER that runs rustc_wrapper with this Python,
    without starting uv for each of the build's rustc calls."""
    path = os.path.join(WEB, "target", "rustc-wrapper")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    script = os.path.abspath(__file__)
    body = f"#!/bin/sh\nexec {shlex.quote(sys.executable)} -I {shlex.quote(script)} --rustc-wrapper \"$@\"\n"
    with open(path + ".part", "w") as f:
        f.write(body)
    os.chmod(path + ".part", 0o755)
    os.replace(path + ".part", path)
    return path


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


def build_dir():
    """Cargo's build folder for the page, named after this script, and the
    only one of its kind: any other is removed. Cargo does not build a crate
    again when RUSTC_WRAPPER changes, so crates built by plain cargo or by
    another version of the wrapper, as in a cache CI restores, must not be
    there (#1040)."""
    with open(__file__, "rb") as f:
        name = "page-" + hashlib.sha256(f.read()).hexdigest()[:16]
    top = os.path.join(WEB, "target")
    if os.path.isdir(top):
        for old in os.listdir(top):
            if old.startswith("page-") and old != name:
                shutil.rmtree(os.path.join(top, old), ignore_errors=True)
    return os.path.join(top, name)


def build(out):
    """Builds the page into out, which it empties first: dx adds to its
    output folder and never clears it."""
    dx = find_dx()
    target = build_dir()
    work = os.path.join(WEB, "target", "web-app-out")
    shutil.rmtree(work, ignore_errors=True)
    # dx copies from a folder of its own, which keeps every earlier build.
    shutil.rmtree(os.path.join(target, "dx"), ignore_errors=True)
    # Panic messages hold the paths of the crates' sources: Cargo's home is
    # written as /cargo, so they are the same on every machine.
    env = dict(os.environ, RUSTFLAGS=f"--remap-path-prefix={CARGO_HOME}=/cargo",
               CARGO_TARGET_DIR=target)
    env.pop("CARGO_BUILD_TARGET", None)
    if os.name != "nt":
        env["RUSTC_WRAPPER"] = wrapper_program()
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
    print(f"{NAME}: run tools/build-web-app.sh and commit crates/irsync-web/app",
          file=sys.stderr)
    return 1


def main(argv):
    if argv[:1] == ["--rustc-wrapper"]:
        return rustc_wrapper(argv[1:])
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
