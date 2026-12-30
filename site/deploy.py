#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Deploy the site to its Cloudflare Workers from a developer machine.

  site/deploy.sh staging
      build target/site, run the site tool tests and the site check, deploy
      it to the Worker irsync-dev (dev.irsync.org), keep a copy in
      target/site-staging/
  site/deploy.sh promote [--allow-unpublished]
      deploy target/site-staging/, less its dev/ (the dev book is on
      dev.irsync.org only), to the Worker irsync-pub (irsync.org). Refuses a
      build that holds a version which is not published yet, unless
      --allow-unpublished is given (an abandoned bump, or a fix that cannot
      wait)

Credentials: CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID, or `wrangler
login`. The CI tokens are each limited to one Worker, so staging and promote
need different tokens; `wrangler login` covers both.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import urllib.request

# Kept in step with .github/workflows/site.yml.
WRANGLER_VERSION = "4.152.0"

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
SITE = os.path.join(ROOT, "target", "site")
STAGING = os.path.join(ROOT, "target", "site-staging")
PROMOTE = os.path.join(ROOT, "target", "site-promote")
STAGING_URL = "https://dev.irsync.org"


class Fail(Exception):
    pass


def run(*cmd, **kw):
    if subprocess.run(list(cmd), **kw).returncode:
        raise Fail(f"site/deploy.sh: {os.path.basename(str(cmd[0]))} failed")


def worker_deploy(directory, worker):
    # Written by site/build.sh --drafts (site/tools/pages.py).
    if os.path.exists(os.path.join(directory, "DRAFTS")):
        raise Fail(f"refusing to deploy {directory}: it shows drafts; build it without --drafts")
    npx = shutil.which("npx")
    if npx is None:
        raise Fail("site/deploy.sh: npx not found; install node")
    run(npx, "--yes", f"wrangler@{WRANGLER_VERSION}", "deploy",
        "--config", os.path.join(ROOT, "site", "wrangler.jsonc"),
        "--name", worker, "--assets", directory)


def git(*args):
    return subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True,
                          check=True).stdout.strip()


def staging():
    build = git("rev-parse", "HEAD")
    if git("status", "--porcelain"):
        raise Fail(f"refusing to deploy {build}-dirty: commit or stash the changes first")
    run(sys.executable, os.path.join(ROOT, "site", "build.py"), SITE)
    with open(os.path.join(SITE, "BUILD"), "w") as f:
        f.write(build + "\n")
    # The workflow's checks; a failed one refuses the deploy. The flag check
    # needs an irsync built from this commit.
    run("cargo", "build", "-p", "irsync", cwd=ROOT)
    run(sys.executable, "-m", "unittest", "discover", "-s", os.path.join(ROOT, "site", "tools"),
        "-p", "test_*.py")
    meta = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=ROOT,
                          capture_output=True, text=True, check=True).stdout
    irsync = os.path.join(json.loads(meta)["target_directory"], "debug", "irsync")
    run(sys.executable, os.path.join(ROOT, "site", "tools", "check.py"), "--irsync", irsync, SITE)
    worker_deploy(SITE, "irsync-dev")
    # Copy beside, then swap, so a failed copy never leaves a partial staging copy.
    shutil.rmtree(STAGING + ".new", ignore_errors=True)
    shutil.copytree(SITE, STAGING + ".new")
    shutil.rmtree(STAGING, ignore_errors=True)
    os.rename(STAGING + ".new", STAGING)
    print(f"staged {build}; site/deploy.sh promote ships it to irsync.org")


def promote(allow_unpublished):
    stamp = os.path.join(STAGING, "BUILD")
    if not os.path.isfile(stamp):
        raise Fail(f"refusing to promote: {stamp} is missing; run site/deploy.sh staging first")
    # Promote only what dev.irsync.org serves: someone else may have deployed
    # staging since this machine's copy was made.
    with open(stamp) as f:
        build = f.read().strip()
    try:
        with urllib.request.urlopen(f"{STAGING_URL}/BUILD", timeout=30) as r:
            served = r.read().decode().strip()
    except OSError as e:
        raise Fail(f"refusing to promote: cannot fetch {STAGING_URL}/BUILD: {e}") from None
    if served != build:
        raise Fail(f"refusing to promote: {STAGING} holds {build}, but {STAGING_URL} serves "
                   f"{served}; run site/deploy.sh staging again")
    # irsync.org must not show a version nobody can install yet.
    if not allow_unpublished:
        run(sys.executable, os.path.join(ROOT, "site", "tools", "versions.py"), "promotable",
            os.path.join(STAGING, "VERSIONS"))
    # The dev book lives on dev.irsync.org; the switcher links Dev there.
    shutil.rmtree(PROMOTE, ignore_errors=True)
    shutil.copytree(STAGING, PROMOTE)
    shutil.rmtree(os.path.join(PROMOTE, "dev"), ignore_errors=True)
    worker_deploy(PROMOTE, "irsync-pub")
    print(f"promoted {build}")


def main(argv):
    p = argparse.ArgumentParser(prog="site/deploy.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True, metavar="staging|promote")
    sub.add_parser("staging")
    pr = sub.add_parser("promote")
    pr.add_argument("--allow-unpublished", action="store_true")
    a = p.parse_args(argv)
    try:
        if a.cmd == "staging":
            staging()
        else:
            promote(a.allow_unpublished)
    except (Fail, OSError, subprocess.CalledProcessError) as e:
        print(e, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
