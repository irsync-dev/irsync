#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Says what the change from BASE to HEAD needs, as four lines ready for
$GITHUB_OUTPUT.

"code=true" if it touches anything CI has to build and test, "code=false" if
it only touches Markdown files, book/, site/ or docs/adr/NEXT-ADR-NUM. The
exceptions are what the man pages are built from: the book chapters and
packaging/man/ that tools/build-man.sh reads and CI checks; and what the web
admin's page takes from the site: the tokens and the Tailwind and daisyUI
versions, which tools/build-web-app.sh reads and CI checks.

"release=true" if it changes code and touches what the release build is made
from or checks (RELEASE), "release=false" if not. CI's release build runs
only then on a pull request (#1019); after a push to main,
already-tested.sh asks for it whenever the push changes code.

"site=true" if it touches what the site is built and checked from (SITE),
"site=false" if not. CI then runs the site's build and check (#612).

"scripts=true" if it changes code and touches the scripts, their tests or
the tools (SCRIPTS), "scripts=false" if not. The tests in .github/scripts/tests
then run on macOS and Windows too (#1068); the workflows job runs them on
Linux for every change. They catch a script that behaves differently on
another system, which only a change to the scripts can bring.

An all-zero or unknown BASE (a new branch, a shallow clone) prints "true" for
all four, and so does a diff git cannot make: when in doubt, test.

With BEFORE and PR, the head of pull request PR before this push and its
number, a push that changes only what is not code prints "code=false" even
(and "release=false" and "scripts=false") when the pull request as a whole changes code, if a run of CI already passed
on BEFORE (#330). A fix to the release notes on a version bump's pull request
then does not run every build again. It counts only when

- BEFORE is an ancestor of HEAD: the push added commits on top, so what was
  tested is still there (after a rebase or a force-push it is not),
- the diff from BEFORE to HEAD touches no code, by the same rules as above
  (so a merge of main that brings code runs the builds),
- a pull_request run of .github/workflows/ci.yml for pull request PR, on
  BEFORE as its head, succeeded.

The run on BEFORE may itself have skipped its builds this way; then the one
before it passed, and so on back to a run that built. Anything in doubt
runs the builds. "site" always comes from the whole pull request. GH_REPO
names the repository; gh needs a token that may read its actions.
"""
import fnmatch
import json
import os
import re
import sys
import subprocess

import releaselib as rl

# The inputs of tools/build-man.py (PAGES there). Keep the two lists together.
MAN_INPUTS = ["book/src/reference/command-line.md", "book/src/reference/management.md",
              "book/src/reference/remote-addresses.md",
              "book/src/reference/files-and-state.md", "book/src/reference/limitations.md",
              "book/src/reference/configuration.md", "book/src/fileset/reference.md",
              "packaging/man/*"]
# What tools/build-web-app.sh takes from site/.
WEB_APP_INPUTS = ["site/tokens.json", "site/package-lock.json", "site/tools/gen_tokens.py"]
DOCS = ["*.md", "book/*", "site/*", "docs/adr/NEXT-ADR-NUM"]
# What CI's release build (the release-build job, tools/ci.py's
# job_release_build) is made from or checks: the packaging, dist and its
# config, what goes into the build's flags and dependencies, the man pages,
# the book's build, and the job itself. A Cargo.toml counts whole, as a diff
# cannot tell its profiles from the rest.
RELEASE = MAN_INPUTS + [
    "packaging/*", "dist-workspace.toml", "Cargo.toml", "Cargo.lock", "*/Cargo.toml",
    "rust-toolchain*", ".cargo/*", "crates/irsync-man/*", ".github/workflows/ci.yml",
    ".github/workflows/release.yml", ".github/workflows/book.yml", ".github/scripts/release-yml*",
    ".github/unzip/*", "tools/ci.py", "tools/ci.sh", "tools/ci.cmd", "tools/build-man*"]
# What the site is built and checked from: the push paths of site.yml, which
# test_workflow_policy.py holds this list to. They include the repository
# docs whose links site/tools/check.py checks (REPO_DOCS, #926). fnmatch's *
# matches a / too.
SITE = ["book/*", "site/*", "README.md", "SECURITY.md", "Cargo.toml", "crates/*", "docs/*",
        ".githooks/*", "tools/*", ".github/workflows/site.yml"]


# What the tests in .github/scripts/tests run or read and could make behave
# differently on macOS and Windows than on Linux: the scripts and workflows,
# the tools, and the packaging and installers (#1068).
SCRIPTS = [".github/*", "tools/*", "packaging/*"]


def matches(path, pats):
    return any(fnmatch.fnmatchcase(path, p) for p in pats)


WORKFLOW = ".github/workflows/ci.yml"


def is_code(path):
    return matches(path, MAN_INPUTS + WEB_APP_INPUTS) or not matches(path, DOCS)


def say(msg):
    print(f"code-changed.sh: {msg}", file=sys.stderr)


def known(sha):
    return bool(sha) and not re.fullmatch(r"0+", sha) and subprocess.run(
        rl.program("git", "cat-file", "-e", f"{sha}^{{commit}}"), stderr=subprocess.DEVNULL).returncode == 0


def changed(base, head, dots):
    """The paths the diff names, or None when git cannot make it. --no-renames:
    a file moved from crates/ to docs/ is a change to both paths."""
    diff = subprocess.run(rl.program("git", "diff", "--no-renames", "--name-only", f"{base}{dots}{head}"),
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    return None if diff.returncode else diff.stdout.splitlines()


def passed_before(before, head, pr):
    """The run that already passed on BEFORE, when the push from BEFORE to
    HEAD changes no code, or None; with the reason why."""
    if not known(before):
        return None, f"the head before the push, {before or 'none'}, is not known"
    if subprocess.run(rl.program("git", "merge-base", "--is-ancestor", before, head),
                      stderr=subprocess.DEVNULL).returncode:
        return None, f"the push does not build on {before} (a rebase or a force-push)"
    paths = changed(before, head, "..")
    if paths is None:
        return None, f"git cannot compare {before} with {head}"
    code = [p for p in paths if is_code(p)]
    if code:
        return None, f"the push changes code: {', '.join(code[:5])}"
    out = rl.gh("api", f"repos/{os.environ['GH_REPO']}/actions/workflows/{os.path.basename(WORKFLOW)}"
                f"/runs?event=pull_request&head_sha={before}&status=success&per_page=100")
    if out is None:
        return None, "GitHub did not list the runs"
    for run in json.loads(out)["workflow_runs"]:
        if (run["event"] == "pull_request" and run["path"] == WORKFLOW
                and run["conclusion"] == "success" and run["head_sha"] == before
                and any(str(p["number"]) == pr for p in run.get("pull_requests") or [])):
            return run, f"run {run['id']} passed on {before}, and the push changes no code"
    return None, f"no run of pull request {pr} passed on {before}"


def run(argv):
    if len(argv) not in (2, 4):
        raise rl.Usage
    base, head = argv[:2]
    # base...head: only what the change itself did, not newer commits on main.
    paths = changed(base, head, "...") if known(base) else None
    if paths is None:
        print("code=true\nrelease=true\nsite=true\nscripts=true")
        return
    code = any(is_code(p) for p in paths)
    if code and len(argv) == 4:
        found, why = passed_before(argv[2], head, argv[3])
        say(f"{'skipping the builds' if found else 'running the builds'}: {why}")
        code = found is None
    release = code and any(matches(p, RELEASE) for p in paths)
    print(f"code={str(code).lower()}")
    print(f"release={str(release).lower()}")
    print(f"site={str(any(matches(p, SITE) for p in paths)).lower()}")
    print(f"scripts={str(code and any(matches(p, SCRIPTS) for p in paths)).lower()}")


if __name__ == "__main__":
    rl.main(run, "code-changed.sh BASE HEAD [BEFORE PR]", __doc__)
