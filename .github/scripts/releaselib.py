"""Shared code of the release programs in .github/scripts (#389): the checks
of tags and versions, and the ways they talk to gh and report errors. It is
a module, not a program: each program imports it from beside itself.

Errors go to stderr as ::error:: lines, which GitHub shows in a run too.
"""
import re
import shutil
import subprocess
import sys
import tomllib

# The Tier 3 targets CI builds (docs/adr/ADR-0043-target-tiers.md) and how
# the release notes name them. They are not dist targets: prerelease-extra.yml
# builds their tarballs, without testing them (#696), and release-extra.yml adds those to a draft release
# (ADR-0045). sign-release.sh accepts them on a release, each with its
# .sha256, and test_workflow_policy.py checks that prerelease-extra.yml
# builds every one.
EXTRA_TARGETS = {
    "x86_64-apple-darwin": "macOS on Intel",
    "x86_64-unknown-freebsd": "FreeBSD on x86_64",
    "aarch64-unknown-freebsd": "FreeBSD on arm64",
}

TAG_RE = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)\.[0-9]+)?")
STABLE_RE = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")


def error(msg):
    print(f"::error::{msg}", file=sys.stderr)


def fail(msg):
    """An ::error:: line, then exit 1."""
    error(msg)
    sys.exit(1)


def main(run, usage, doc):
    """Runs run(argv) and exits with what it returns. -h or --help alone
    prints usage and doc; run raises Usage when the arguments are wrong,
    which exits 2."""
    argv = sys.argv[1:]
    if argv in (["-h"], ["--help"]):
        print(f"usage: {usage}\n\n{doc.strip()}")
        sys.exit(0)
    try:
        sys.exit(run(argv) or 0)
    except Usage:
        print(f"usage: {usage}", file=sys.stderr)
        sys.exit(2)


class Usage(Exception):
    pass


def check_release_tag(tag):
    """True for a pre-release tag, False for a stable one. Any other tag is
    an error: odd tag names must never reach release.yml, which puts the tag
    into shell commands."""
    if not TAG_RE.fullmatch(tag):
        fail(f"Tag '{tag}' is not a release tag. Use vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-alpha.N.")
    return "-" in tag


# The version main holds between releases (ADR-0047): never published, so
# `cargo package` builds against the workspace's own crates.
DEV_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)\.[0-9]+\.dev|-dev)")


def dev_version(version):
    """The dev version main moves to once the release `version` (without
    the v) is published: X.Y.Z-beta.N.dev after a pre-release, and
    X.Y.(Z+1)-dev after a stable release."""
    check_release_tag(f"v{version}")
    if "-" in version:
        return f"{version}.dev"
    x, y, z = version.split(".")
    return f"{x}.{y}.{int(z) + 1}-dev"


def release_order(version):
    """A key that sorts versions (without the v) as releases follow each
    other: alpha, beta, then stable."""
    core, _, pre = version.partition("-")
    channel, _, n = pre.partition(".")
    return ([int(p) for p in core.split(".")],
            {"alpha": 0, "beta": 1, "": 2}[channel], int(n or 0))


def released(version):
    """The version people can install while Cargo.toml holds `version`: the
    release before a dev version (dev_version, the other way round), else the
    version itself."""
    if not DEV_RE.fullmatch(version):
        return version
    if version.endswith(".dev"):
        return version.removesuffix(".dev")
    x, y, z = version.removesuffix("-dev").split(".")
    if z == "0":
        fail(f"{version} follows no release.")
    return f"{x}.{y}.{int(z) - 1}"


def check_main_version(version):
    """main's version (without the v): a release version, or the dev version
    it holds between releases. Anything else is an error."""
    if not DEV_RE.fullmatch(version):
        check_release_tag(f"v{version}")


def release_branch(version):
    """release-X.Y, the branch every release of the line X.Y is cut from.
    version is written without the v."""
    if version.startswith("v"):
        fail(f"Give the version without the v: {version[1:]}, not {version}.")
    check_release_tag(f"v{version}")
    x, y = version.split(".")[:2]
    return f"release-{x}.{y}"


def read_toml(path, *keys):
    with open(path, "rb") as f:
        data = tomllib.load(f)
    for key in keys:
        data = data[key]
    return data


def version_key(v):
    """Orders versions like `sort -V`: runs of digits as numbers, and a
    version before the longer ones it begins (1.2.3 before 1.2.3-beta.1)."""
    return [(int(p), "") if p.isdigit() else (-1, p) for p in re.findall(r"\d+|\D+", v)]


def program(*cmd):
    """cmd with its program looked up on PATH first, as a shell would. A
    program started on Windows finds only .exe files by itself; this finds
    every kind PATHEXT names, such as the fake gh.py the tests put on PATH. A
    Python program found that way runs under this Python, which Windows
    cannot do from the file alone."""
    name, *args = cmd
    path = shutil.which(name) or name
    if path.lower().endswith(".py"):
        return [sys.executable, path, *args]
    return [path, *args]


def run(*cmd, capture=True):
    """Runs cmd; its stderr goes to ours. Returns (exit, stdout without the
    trailing newlines), as $(cmd) gives them."""
    r = subprocess.run(program(*cmd), stdout=subprocess.PIPE if capture else None, text=True)
    return r.returncode, (r.stdout or "").rstrip("\n")


def gh(*args):
    """gh's stdout as $(gh ...) gives it, or None when gh fails."""
    code, out = run("gh", *args)
    return None if code else out


def must(*cmd):
    """Runs cmd, its output passing through; stops with its exit if it fails,
    as set -e does."""
    code = subprocess.run(program(*cmd)).returncode
    if code:
        sys.exit(code)


def gh_lines(endpoint, jq, paginate=False):
    """The lines gh api ENDPOINT --jq JQ prints. A failed call stops the
    program: it must not read as "not there"."""
    out = gh("api", *(["--paginate"] if paginate else []), endpoint, "--jq", jq)
    if out is None:
        fail(f"Could not read {endpoint} from GitHub.")
    return out.split("\n") if out else []
