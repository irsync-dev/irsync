#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Keeps .github/workflows/release.yml. dist writes it, with two changes: the
release is made as a draft (`gh release create --draft`), so a maintainer
can sign the files before anyone sees them, and the workflow's token may only
read the repo; the one job that writes, host, asks for its own rights.

dist-workspace.toml has allow-dirty = ["ci"], so dist no longer manages
release.yml, and `dist generate --check` ignores it. release-yml.sh does that
job instead. It takes the dist config without the allow-dirty line, runs
`dist generate --mode=ci`, and adds --draft.

  write  regenerate release.yml
  check  fail, with a diff, if release.yml is not what write would make

Never edit release.yml by hand. Run release-yml.sh from anywhere in the repo.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

import releaselib as rl

NAME = "release-yml.sh"
CONFIG = "dist-workspace.toml"
WORKFLOW = ".github/workflows/release.yml"
JOB_RE = re.compile(r"  [A-Za-z0-9_-]+:")


def die(msg):
    print(f"{NAME}: {msg}", file=sys.stderr)
    sys.exit(1)


def read_lines(path):
    """The lines of path, without their newlines, as sed and awk see them."""
    with open(path, encoding="utf-8", newline="") as f:
        text = f.read()
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def write_lines(path, lines):
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write("".join(line + "\n" for line in lines))


def generate(tmp):
    """Runs dist on the real files and fixes up what it wrote; returns the
    lines of the new release.yml. The caller puts the real files back."""
    write_lines(CONFIG, [l for l in read_lines(os.path.join(tmp, "config"))
                         if not l.startswith("allow-dirty = ")])
    try:
        code = subprocess.run(["dist", "generate", "--mode=ci"],
                              stdout=subprocess.DEVNULL).returncode
    except FileNotFoundError:
        print(f"{NAME}: dist: command not found", file=sys.stderr)
        sys.exit(127)
    if code:
        sys.exit(code)

    lines = read_lines(WORKFLOW)
    found = sum("gh release create" in l for l in lines)
    if found != 1:
        die(f"expected one 'gh release create' line in what dist wrote, found {found}; "
            "did dist change its template?")
    lines = [re.sub(r"(gh release create .*) artifacts/\*", r"\1 --draft artifacts/*", l, count=1)
             for l in lines]
    create = next(l for l in lines if "gh release create" in l)
    if " --draft artifacts/*" not in create:
        die("could not add --draft before artifacts/*; did dist change its template?")

    # dist gives the whole workflow write access to the repo. Only the host
    # job creates the release, and it asks for contents: write itself; plan,
    # the builds and announce only read. OpenSSF Scorecard counts a top-level
    # write against the repo (Token-Permissions).
    top = ["permissions:", '  "contents": "write"']
    found = sum(lines[i:i + 2] == top for i in range(len(lines) - 1))
    if found != 1:
        die(f"expected one top-level contents: write in what dist wrote, found {found}; "
            "did dist change its template?")
    i = next(i for i in range(len(lines) - 1) if lines[i:i + 2] == top)
    lines[i + 1] = '  "contents": "read"'

    # The host job attaches artifacts/* to the release. dist-manifest.json
    # gets there through the artifact list, read seconds after the manifest is
    # uploaded, and that list can miss it: the beta.6 drafts had no manifest,
    # so sign-release.sh refused them. The host job's own copy, written by
    # `dist host` a few steps earlier, goes in directly instead, before the
    # attest step.
    cleanup = "rm -f artifacts/*-dist-manifest.json"
    line = f"          {cleanup}"
    found = lines.count(line)
    if found != 1:
        die(f"expected one '{cleanup}' line in what dist wrote, found {found}; "
            "did dist change its template?")
    i = lines.index(line) + 1
    lines[i:i] = ["          # Our own copy, not the artifact: the artifact list can miss it.",
                  "          cp dist-manifest.json artifacts/dist-manifest.json"]

    # uv, for the build scripts (packaging/dist/build.sh and
    # packaging/installer/build-installer.sh run their .py under uv, #389).
    # dist puts the steps of .github/build-setup.yml (github-build-setup) into
    # build-local-artifacts only; build-global-artifacts, which builds the
    # installer, gets the same steps here, all of them, as dist wrote them.
    names = [m.group(1) for l in read_lines(".github/build-setup.yml")
             if (m := re.fullmatch(r"- name: (.*)", l))]
    first = names[0] if names else ""
    starts = [f'      - name: "{n}"' for n in names]
    # Its steps, in a row, each starting with the name that is next.
    setup, on, step = [], False, 0
    for l in lines:
        if step < len(starts) and l == starts[step]:
            on = True
            step += 1
            setup.append(l)
            continue
        if on and (l.startswith("      - ") or JOB_RE.fullmatch(l)):
            break
        if on:
            setup.append(l)
    if setup and step != len(starts):
        die(f"the steps of .github/build-setup.yml are not all in a row in what dist wrote "
            f"(found {step} of {len(starts)}); did dist change its template?")
    if not setup:
        die(f"no '{first}' step from .github/build-setup.yml in what dist wrote; "
            "did dist change its template?")
    out, job, done = [], None, False
    for l in lines:
        if JOB_RE.fullmatch(l):
            job = l.strip()
        if job == "build-global-artifacts:" and l == "      - id: cargo-dist" and not done:
            out.extend(setup)
            done = True
        out.append(l)
    if not done:
        die("no '- id: cargo-dist' step in build-global-artifacts; "
            "did dist change its template?")
    return out


def run(argv):
    if len(argv) != 1 or argv[0] not in ("write", "check"):
        raise rl.Usage
    mode = argv[0]

    code, top = rl.run("git", "rev-parse", "--show-toplevel")
    if code:
        return code
    os.chdir(top)

    # Removed however this program ends, also when a copy below fails.
    with tempfile.TemporaryDirectory() as tmp:
        # dist cannot be pointed at another config, so it works on the real
        # files. Put them back however this program ends, once there are
        # copies to put back.
        try:
            shutil.copyfile(CONFIG, os.path.join(tmp, "config"))
            shutil.copyfile(WORKFLOW, os.path.join(tmp, "workflow"))
        except OSError as e:
            die(f"{e.filename}: {e.strerror}")

        def restore():
            shutil.copyfile(os.path.join(tmp, "config"), CONFIG)
            shutil.copyfile(os.path.join(tmp, "workflow"), WORKFLOW)

        try:
            generated = os.path.join(tmp, "generated")
            write_lines(generated, generate(tmp))
            restore()
            if mode == "write":
                shutil.copyfile(generated, WORKFLOW)
                # The restore below copies from these copies; make the new
                # file the one it keeps.
                shutil.copyfile(generated, os.path.join(tmp, "workflow"))
                print(f"{NAME}: wrote {WORKFLOW}")
            elif subprocess.run(["diff", "-u", WORKFLOW, generated]).returncode:
                die(f"{WORKFLOW} is not what dist makes; run .github/scripts/{NAME} write")
        finally:
            restore()


if __name__ == "__main__":
    rl.main(run, "release-yml.sh write|check", __doc__)
