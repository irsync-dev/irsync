#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Keeps .github/workflows/release.yml. dist writes it, with these changes: it
only builds, called by prerelease.yml (its trigger is workflow_call, not
workflow_dispatch); the release is made as a draft (`gh release create --draft`), so a maintainer
can sign the files before anyone sees them; the workflow's token may only
read the repo, and the one job that writes, host, asks for its own rights;
and dist itself is installed from a release archive checked against its pin
in tools/dev-setup.py, not by dist's installer script, which runs unchecked.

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
DEV_SETUP = "tools/dev-setup.py"
# Each job's time limit in minutes, a few times its longest run, so a hung
# step fails the job instead of holding the release open for GitHub's
# default 6 hours (#644). The builds took up to 27 minutes.
TIMEOUTS = {
    "plan": 15,
    "build-local-artifacts": 60,
    "build-global-artifacts": 20,
    "host": 20,
    "announce": 10,
}
# The step dist writes into plan, and the one it writes into
# build-local-artifacts, which runs the installer the plan names
# (curl | sh, or irm | iex on Windows).
INSTALL_STEP = "      - name: Install dist"
PLAN_INSTALL_RE = re.compile(
    r"""        run: "curl --proto '=https' --tlsv1\.2 -LsSf """
    r"""https://github\.com/axodotdev/cargo-dist/releases/download/v[^/]+/"""
    r'cargo-dist-installer\.sh \| sh"')
MATRIX_INSTALL = "        run: ${{ matrix.install_dist.run }}"
# rustup by curl | sh, for a build in a container. None of ours is.
RUSTUP_STEP = "      - name: Install Rust non-interactively if not already installed"
# Each runner of the release ($RUNNER_OS-$RUNNER_ARCH) and the dist build it
# runs: the musl one on Linux, x86_64 on Windows (dist has no ARM64 Windows
# build; it runs emulated).
DIST_BUILDS = [
    ("Linux-X64", "x86_64-unknown-linux-musl"),
    ("Linux-ARM64", "aarch64-unknown-linux-musl"),
    ("macOS-X64", "x86_64-apple-darwin"),
    ("macOS-ARM64", "aarch64-apple-darwin"),
    ("Windows-X64", "x86_64-pc-windows-msvc"),
    ("Windows-ARM64", "x86_64-pc-windows-msvc"),
]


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
        code = subprocess.run(rl.program("dist", "generate", "--mode=ci"),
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

    # Only prerelease.yml runs the workflow, as a dry run (#683): the same
    # build, with the files kept on the run and nothing published. The
    # release gate makes the release from such a run's files (ADR-0045), so
    # nothing may start release.yml by hand: dist's workflow_dispatch trigger
    # becomes a workflow_call.
    dispatch = ["on:", "  workflow_dispatch:", "    inputs:", "      tag:",
                "        description: Release Tag", "        required: true",
                "        default: dry-run", "        type: string"]
    found = sum(lines[i:i + len(dispatch)] == dispatch for i in range(len(lines)))
    if found != 1:
        die(f"expected one workflow_dispatch trigger with a tag input in what dist wrote, "
            f"found {found}; did dist change its template?")
    i = next(i for i in range(len(lines)) if lines[i:i + len(dispatch)] == dispatch)
    lines[i + 1:i + len(dispatch)] = [
        "  # Only prerelease.yml calls it, as a dry run (#683, ADR-0045).", "  workflow_call:",
        "    inputs:", "      tag:", "        required: true", "        type: string"]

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
    #
    # dist also ends sha256.sum with an empty line, which shasum on macOS
    # warns about ("1 line is improperly formatted", #518). The same step
    # drops it, so the attest step hashes the file as it is released.
    cleanup = "rm -f artifacts/*-dist-manifest.json"
    line = f"          {cleanup}"
    found = lines.count(line)
    if found != 1:
        die(f"expected one '{cleanup}' line in what dist wrote, found {found}; "
            "did dist change its template?")
    i = lines.index(line) + 1
    lines[i:i] = ["          # Our own copy, not the artifact: the artifact list can miss it.",
                  "          cp dist-manifest.json artifacts/dist-manifest.json",
                  "          # dist ends sha256.sum with an empty line, which shasum on macOS",
                  "          # warns about (#518). Before the attest step, which hashes it.",
                  "          sed -i '/^$/d' artifacts/sha256.sum"]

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
    return add_monitor(add_book(sign_macos(pin_dist(add_timeouts(out)))))


def add_timeouts(lines):
    """Puts each job's timeout-minutes after its runs-on line."""
    out, job = [], None
    for l in lines:
        out.append(l)
        if JOB_RE.fullmatch(l):
            job = l.strip().rstrip(":")
        elif l.startswith("    runs-on: ") and job is not None:
            if job not in TIMEOUTS:
                die(f"no time limit for the job {job} dist wrote; add it to TIMEOUTS")
            out.append(f"    timeout-minutes: {TIMEOUTS[job]}")
    return out


def dist_pins():
    """dist's version and the SHA-256 of each build in DIST_BUILDS, from
    dist-workspace.toml and tools/dev-setup.py."""
    config = [l for l in read_lines(CONFIG) if not l.lstrip().startswith("#")]
    if any("container" in l for l in config):
        die(f"{CONFIG} names a container; release-yml.sh drops dist's rustup step, "
            "which a build in a container needs")
    version = next((m.group(1) for l in config
                    if (m := re.fullmatch(r'cargo-dist-version = "(.*)"', l))), None)
    if not version:
        die(f"no cargo-dist-version in {CONFIG}")
    try:
        setup = "\n".join(read_lines(DEV_SETUP))
    except OSError as e:
        die(f"{e.filename}: {e.strerror}")
    m = re.search(r'^ *"cargo-dist": "([^"]+)",', setup, re.M)
    if not m or m.group(1) != version:
        die(f"{DEV_SETUP} has no hashes for cargo-dist {version} (TOOL_HASHES_FOR); "
            "update them with cargo-dist-version")
    pins = {}
    for _, target in DIST_BUILDS:
        m = re.search(rf'^ *"cargo-dist:{re.escape(target)}": "([0-9a-f]{{64}})",', setup, re.M)
        if not m:
            die(f"{DEV_SETUP} has no SHA-256 for cargo-dist on {target} (TOOL_SHA256)")
        pins[target] = m.group(1)
    return version, pins


def install_dist(version, pins, dest):
    """The body of an Install dist step: download the runner's dist build,
    check it against its pin, and put it in dest, on PATH."""
    cases = [f"            {runner}) t={target} ext={'zip' if 'windows' in target else 'tar.xz'}"
             f" sum={pins[target]} ;;" for runner, target in DIST_BUILDS]
    url = f"https://github.com/axodotdev/cargo-dist/releases/download/v{version}/cargo-dist-$t.$ext"
    return [
        "        # A dist build checked against its pin in tools/dev-setup.py, in place",
        "        # of dist's installer script (release-yml.sh).",
        "        shell: bash",
        "        run: |",
        '          case "$RUNNER_OS-$RUNNER_ARCH" in',
        *cases,
        '            *) echo "no pinned dist build for $RUNNER_OS-$RUNNER_ARCH" >&2; exit 1 ;;',
        "          esac",
        "          curl --proto '=https' --tlsv1.2 -fsSL -o \"$RUNNER_TEMP/dist.$ext\" " f'"{url}"',
        "          if command -v sha256sum > /dev/null; then",
        '            echo "$sum  $RUNNER_TEMP/dist.$ext" | sha256sum --check -',
        "          else",
        '            echo "$sum  $RUNNER_TEMP/dist.$ext" | shasum -a 256 --check -',
        "          fi",
        f'          mkdir -p "{dest}"',
        '          if [ "$ext" = zip ]; then',
        '            pwsh -NoProfile -Command "Expand-Archive -LiteralPath \\"$RUNNER_TEMP/dist.zip\\"'
        ' -DestinationPath \\"$RUNNER_TEMP/cargo-dist-$t\\""',
        f'            cp "$RUNNER_TEMP/cargo-dist-$t/dist.exe" "{dest}/"',
        "          else",
        '            tar -xJf "$RUNNER_TEMP/dist.tar.xz" -C "$RUNNER_TEMP"',
        f'            cp "$RUNNER_TEMP/cargo-dist-$t/dist" "{dest}/"',
        "          fi",
        f'          echo "{dest}" >> "$GITHUB_PATH"',
    ]


def step_end(lines, i):
    """The index of the line after the step that starts at lines[i]."""
    j = i + 1
    while j < len(lines) and not (lines[j].startswith("      - ") or JOB_RE.fullmatch(lines[j])):
        j += 1
    return j


def pin_dist(lines):
    """Installs dist from a checked archive in plan and build-local-artifacts,
    and drops the rustup step, which only a build in a container runs."""
    version, pins = dist_pins()

    found = [i for i, l in enumerate(lines) if PLAN_INSTALL_RE.fullmatch(l)]
    if len(found) != 1:
        die(f"expected one dist installer (curl | sh) in plan in what dist wrote, "
            f"found {len(found)}; did dist change its template?")
    start = max((i for i in range(found[0]) if lines[i] == INSTALL_STEP), default=None)
    if start is None or step_end(lines, start) != found[0] + 1:
        die("the dist installer in plan is not in an 'Install dist' step; "
            "did dist change its template?")
    # plan uploads ~/.cargo/bin/dist for the later jobs (Cache dist).
    lines[start + 1:found[0] + 1] = install_dist(version, pins, "$HOME/.cargo/bin")

    found = [i for i, l in enumerate(lines) if l == MATRIX_INSTALL]
    if len(found) != 1 or lines[found[0] - 1] != INSTALL_STEP:
        die(f"expected one 'Install dist' step with {MATRIX_INSTALL.strip()} in what dist "
            f"wrote, found {len(found)}; did dist change its template?")
    lines[found[0]:found[0] + 1] = install_dist(version, pins, "$RUNNER_TEMP/dist-bin")

    found = [i for i, l in enumerate(lines) if l == RUSTUP_STEP]
    if len(found) != 1:
        die(f"expected one rustup step in what dist wrote, found {len(found)}; "
            "did dist change its template?")
    del lines[found[0]:step_end(lines, found[0])]
    return lines


# On a release-* or candidate-* branch, the Mac build signs and notarizes the
# binaries (ADR-0048, ADR-0075): packaging/dist/build.py does it, with the
# secrets of the macos-signing environment, which only those may use. The
# job asks for that environment only then; everywhere else the build has
# no secrets and keeps the ad-hoc signature.
SHIPPED = ("(startsWith(github.ref, 'refs/heads/release-') || "
           "startsWith(github.ref, 'refs/heads/candidate-'))")
MAC_RELEASE = (f"{SHIPPED} && "
               "contains(join(matrix.targets, ','), '-apple-darwin')")
BUILD_STEP = "      - name: Build artifacts"
SIGNING_SECRETS = ["CODESIGN_CERTIFICATE", "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY",
                   "NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"]


def sign_macos(lines):
    """Gives build-local-artifacts the macos-signing environment for a Mac
    build of a SHIPPED branch, and its build step the signing secrets."""
    start = lines.index("  build-local-artifacts:")
    end = next(i for i in range(start + 1, len(lines)) if JOB_RE.fullmatch(lines[i]))
    job = lines[start:end]
    timeout = f"    timeout-minutes: {TIMEOUTS['build-local-artifacts']}"
    if job.count(timeout) != 1 or job.count(BUILD_STEP) != 1:
        die("build-local-artifacts has no timeout-minutes or no 'Build artifacts' step; "
            "did dist change its template?")
    step = job.index(BUILD_STEP)
    if not job[step + 1].startswith("        run:"):
        die("the 'Build artifacts' step does not go on with run:; did dist change its template?")
    job[step + 1:step + 1] = [
        "        # ADR-0048: required on a Mac build of a release-* or candidate-*",
        "        # branch, empty elsewhere (packaging/dist/macos_signing.py). The secrets are",
        "        # empty without the macos-signing environment.",
        "        env:",
        f"          IRSYNC_MACOS_SIGNING: ${{{{ {MAC_RELEASE} && 'required' || '' }}}}",
        *(f"          {name}: ${{{{ secrets.{name} }}}}" for name in SIGNING_SECRETS),
    ]
    i = job.index(timeout) + 1
    job[i:i] = [
        "    # The signing secrets, for a Mac build of a release-* or candidate-*",
        "    # branch only (ADR-0048, release-yml.sh).",
        f"    environment: ${{{{ {MAC_RELEASE} && 'macos-signing' || '' }}}}",
    ]
    return lines[:start] + job + lines[end:]


# The offline book (ADR-0051): built once, on Linux, by the reusable
# workflow book.yml, for every build; each build takes the one for its
# system through IRSYNC_BOOK_DIR (packaging/dist/build.py).
BOOK_JOB = [
    "  # The offline book (ADR-0051), built once on Linux for every build:",
    "  # the Unix one and the Windows one (release-yml.sh).",
    "  book:",
    "    uses: ./.github/workflows/book.yml",
    "    with:",
    "      artifact: book",
    "",
]
BOOK_STEP = [
    "      - name: Fetch the book",
    # As dist pins it, without a version comment (test_workflow_policy.py).
    "        uses: actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333",
    "        with:",
    "          name: book",
    "          path: ${{ runner.temp }}/book",
]
BOOK_ENV = [
    "          # The book of the job `book`, for this system (ADR-0051).",
    "          IRSYNC_BOOK_DIR: ${{ runner.temp }}/book/"
    "${{ runner.os == 'Windows' && 'windows' || 'unix' }}",
]


def add_book(lines):
    """Adds the job book before build-local-artifacts, which waits for it,
    fetches its files and hands them to its build step."""
    start = lines.index("  build-local-artifacts:")
    end = next(i for i in range(start + 1, len(lines)) if JOB_RE.fullmatch(lines[i]))
    job = lines[start:end]
    if "    needs:" not in job:
        die("build-local-artifacts has no needs:; did dist change its template?")
    i = job.index("    needs:") + 1
    while i < len(job) and job[i].startswith("      - "):
        i += 1
    job[i:i] = ["      - book"]
    step = job.index(BUILD_STEP)
    if "        env:" not in job[step:]:
        die("the 'Build artifacts' step has no env:; did dist change its template?")
    env = job.index("        env:", step) + 1
    job[env:env] = BOOK_ENV
    job[step:step] = BOOK_STEP
    # Before the comment lines that go with build-local-artifacts.
    top = start
    while top > 0 and lines[top - 1].startswith("  #"):
        top -= 1
    return lines[:top] + BOOK_JOB + lines[top:start] + job + lines[end:]


# What each build uses of its machine (tools/ci-monitor.py), as tools/ci.sh
# records it in the other jobs. Never on a SHIPPED branch: its build has the
# signing secrets, and we ship what it makes. Nothing here can fail a build.
NOT_A_RELEASE = f"!{SHIPPED}"
MONITOR_START = [
    "      - name: Start the resource monitor",
    f"        if: ${{{{ {NOT_A_RELEASE} }}}}",
    "        continue-on-error: true",
    "        shell: bash",
    "        run: |",
    '          echo "IRSYNC_CARGO_TIMINGS=1" >> "$GITHUB_ENV"',
    '          tools/ci-monitor.sh start --out "$RUNNER_TEMP/ci-monitor"',
]
MONITOR_STOP = [
    "      - name: Stop the resource monitor",
    f"        if: ${{{{ always() && {NOT_A_RELEASE} }}}}",
    "        continue-on-error: true",
    "        shell: bash",
    '        run: tools/ci-monitor.sh stop --out "$RUNNER_TEMP/ci-monitor"',
    "      - name: Upload the resource measurements",
    "        if: always()",
    "        continue-on-error: true",
    # As dist pins it, without a version comment (test_workflow_policy.py).
    "        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9",
    "        with:",
    "          name: ci-monitor-dist-${{ join(matrix.targets, '_') }}-${{ github.run_attempt }}",
    "          path: ${{ runner.temp }}/ci-monitor/",
    "          if-no-files-found: ignore",
    "          retention-days: 30",
]


def add_monitor(lines):
    """Records the build step of build-local-artifacts: starts the monitor
    before it, and stops it and uploads its files after it."""
    if lines.count(BUILD_STEP) != 1:
        die("expected one 'Build artifacts' step; did dist change its template?")
    i = lines.index(BUILD_STEP)
    end = step_end(lines, i)
    return lines[:i] + MONITOR_START + lines[i:end] + MONITOR_STOP + lines[end:]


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
            elif subprocess.run(rl.program("diff", "-u", WORKFLOW, generated)).returncode:
                die(f"{WORKFLOW} is not what dist makes; run .github/scripts/{NAME} write")
        finally:
            restore()


if __name__ == "__main__":
    rl.main(run, "release-yml.sh write|check", __doc__)
