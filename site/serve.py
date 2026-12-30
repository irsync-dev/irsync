#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Serve the site locally, rebuilding it and reloading the browser on change.

Builds target/site once, then runs two tools through npx: chokidar-cli says
when a file under book/ or site/ changes, and browser-sync serves target/site.
After a change, this builds into target/site-next, puts that in the place of
target/site if the build worked, and has browser-sync reload the open pages.
Stop it with Ctrl-C.
"""
import argparse
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.request

CHOKIDAR_VERSION = "3.0.0"
BROWSER_SYNC_VERSION = "3.0.3"

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
BUILD = os.path.join(ROOT, "site", "build.py")
# A line of chokidar-cli that names a change, such as change:site/tailwind.css.
CHANGE = re.compile(r"(add|change|unlink)(Dir)?:")


def rebuild(build, target):
    """Builds into TARGET/site-next, and only a build that worked takes the
    place of TARGET/site: until then, and after a mistake, the last good pages
    stay. `build` gets the folder and returns an exit code. The page of
    dist.irsync.org, which the build puts next to the site, moves along."""
    new = os.path.join(target, "site-next")
    if build(new):
        return False
    for end in ("", "-dist"):
        site = os.path.join(target, "site" + end)
        old = os.path.join(target, "site-old" + end)
        shutil.rmtree(old, ignore_errors=True)
        if os.path.exists(site):
            os.rename(site, old)
        os.rename(new + end, site)
        shutil.rmtree(old, ignore_errors=True)
    return True


def listen(lines, changed):
    """Sets `changed` for each change that chokidar-cli prints."""
    for line in lines:
        if CHANGE.match(line):
            print(line, end="", flush=True)
            changed.set()


def build_if_changed(changed, build, reload, wait=1, settle=0.3):
    """Waits up to `wait` seconds for a change, then builds once, and reloads
    if that worked. Returns whether it built. A change during the build is
    kept for the next call, so two builds never run at once."""
    if not changed.wait(wait):
        return False
    time.sleep(settle)  # an editor may write a file in several steps
    changed.clear()
    if build():
        reload()
    else:
        print("site/serve.sh: the build failed; still serving the last good one", file=sys.stderr)
    return True


def reload_pages(port):
    """Has browser-sync reload the open pages."""
    try:
        urllib.request.urlopen(f"http://localhost:{port}/__browser_sync__?method=reload", timeout=5).close()
    except OSError as e:
        print(f"site/serve.sh: could not reload the open pages: {e}", file=sys.stderr)


def stop(procs):
    """npx runs each tool as a child of its own, so stopping the npx process
    would leave the tool running; stop its whole process group instead."""
    for p in procs:
        if p.poll() is not None:
            continue
        if os.name == "nt":
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(p.pid)], capture_output=True)
        else:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
    for p in procs:
        p.wait()


def main(argv):
    p = argparse.ArgumentParser(prog="site/serve.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("port", metavar="PORT", nargs="?", type=int, default=9999)
    p.add_argument("--drafts", action="store_true", help="show unfinished posts and pages too")
    a = p.parse_args(argv)
    port = a.port
    npx = shutil.which("npx")
    if npx is None:
        print("site/serve.sh: npx not found; install node", file=sys.stderr)
        return 1
    # --local: the version switcher links to the books here, not on irsync.org.
    command = [sys.executable, BUILD, "--local", *(["--drafts"] if a.drafts else [])]

    def build():
        return rebuild(lambda out: subprocess.run([*command, out], cwd=ROOT).returncode,
                       os.path.join(ROOT, "target"))
    if not build():
        return 1
    group = ({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt"
             else {"start_new_session": True})
    procs = []
    try:
        # The build writes site/tokens.css and book/theme/tokens.css and may
        # refresh site/node_modules; watching them would rebuild forever.
        procs.append(subprocess.Popen(
            [npx, "-y", f"chokidar-cli@{CHOKIDAR_VERSION}", "book/**", "site/**",
             "-i", "{site/tokens.css,book/theme/tokens.css,**/__pycache__/**,site/node_modules/**}"],
            cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace", **group))
        changed = threading.Event()
        threading.Thread(target=listen, args=(procs[0].stdout, changed), daemon=True).start()
        procs.append(subprocess.Popen(
            [npx, "-y", f"browser-sync@{BROWSER_SYNC_VERSION}", "start", "--server", "target/site",
             "--extensions", "html", "--port", str(port),
             "--no-notify", "--no-ui", "--no-open"], cwd=ROOT, **group))
        print(f"serving http://localhost:{port}/ (Ctrl-C to stop)")
        # Until either tool stops, or Ctrl-C.
        while all(p.poll() is None for p in procs):
            build_if_changed(changed, build, lambda: reload_pages(port))
        return 1
    except KeyboardInterrupt:
        return 130
    finally:
        stop(procs)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
