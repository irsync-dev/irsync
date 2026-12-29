#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Serve the site locally, rebuilding it and reloading the browser on change.

Builds target/site once, then runs two tools through npx: chokidar-cli
reruns site/build.py when a file under book/ or site/ changes, and
browser-sync serves target/site and reloads open pages when it changes.
Stop both with Ctrl-C.
"""
import argparse
import os
import shlex
import shutil
import signal
import subprocess
import sys

CHOKIDAR_VERSION = "3.0.0"
BROWSER_SYNC_VERSION = "3.0.3"

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
BUILD = os.path.join(ROOT, "site", "build.py")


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
    rebuild = [sys.executable, BUILD, "--local", *(["--drafts"] if a.drafts else [])]
    if subprocess.run(rebuild, cwd=ROOT).returncode:
        return 1
    rebuild_cmd = (subprocess.list2cmdline(rebuild) if os.name == "nt"
                   else shlex.join(rebuild))
    group = ({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt"
             else {"start_new_session": True})
    procs = []
    try:
        # The build writes site/tokens.css and book/theme/tokens.css and may
        # refresh site/node_modules; watching them would rebuild forever.
        procs.append(subprocess.Popen(
            [npx, "-y", f"chokidar-cli@{CHOKIDAR_VERSION}", "book/**", "site/**",
             "-i", "{site/tokens.css,book/theme/tokens.css,**/__pycache__/**,site/node_modules/**}",
             "-c", rebuild_cmd], cwd=ROOT, **group))
        procs.append(subprocess.Popen(
            [npx, "-y", f"browser-sync@{BROWSER_SYNC_VERSION}", "start", "--server", "target/site",
             "--extensions", "html", "--port", str(port), "--files", "target/site",
             "--no-notify", "--no-ui", "--no-open"], cwd=ROOT, **group))
        print(f"serving http://localhost:{port}/ (Ctrl-C to stop)")
        # Until either tool stops, or Ctrl-C.
        while all(p.poll() is None for p in procs):
            try:
                procs[0].wait(timeout=1)
            except subprocess.TimeoutExpired:
                pass
        return 1
    except KeyboardInterrupt:
        return 130
    finally:
        stop(procs)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
