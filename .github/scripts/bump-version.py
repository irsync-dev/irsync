#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prepares a release commit: sets VERSION (for example 1.2.3 or
1.2.3-beta.1, without a "v") in Cargo.toml ([workspace.package], and the
version of each path entry in [workspace.dependencies]) and in
packaging/dist/dist.toml, updates Cargo.lock and fuzz/Cargo.lock to match, and
sets the version the documentation tells people to install
(install-versions.sh). It commits these files as "Release vVERSION" on a new
branch, bump-vVERSION. When the documentation still speaks of this release as
one to come, it lists the lines to rewrite.
The release notes are not its work: when CHANGELOG.md on main has no section
for the version yet, it says so at the end. They go to main, also for a patch,
any time before the release gate starts (ADR-0075).

Run bump-version.sh on the branch the bump goes to (bump-branch.sh has the
rule): main for a pre-release or X.Y.0 while main is on the line X.Y,
otherwise release-X.Y. It reads main's version from origin/main, so fetch
first. That branch only takes changes through a pull request, so the program
does not push and does not tag: open the pull request and merge it once "CI
result" passes. After a bump on main, release-prepare.yml creates or rebases
release-X.Y onto main. Then start the release gate on release-X.Y. The gate
ends at a draft release; sign-release.sh signs it, and with --publish
publishes it, which creates the tag. The program prints those commands at the
end.

Run it anywhere in the repo, with no uncommitted changes to tracked files.

With --dev instead of a VERSION, it moves main past the newest release, once
that is published (ADR-0047): to X.Y.Z-beta.N.dev after a pre-release,
X.Y.(Z+1)-dev after a stable release. Such a version is never published, so
packing the crates builds them against each other and not against the copies
on crates.io. The newest release is the highest release tag; when main holds
a release version itself, after a bump on main, it is that one. Run it on
main, up to date, with the tags fetched. It commits the same files, with the
documentation naming the release, as "Move main past vVERSION" on a new
branch, dev-after-vVERSION, for a pull request to main. It stops when main is
past the newest release already.

With --candidate VERSION, it makes the commit of a release candidate
(ADR-0075) on top of the commit you are on, which must be one of origin/main:
the same files, also as "Release vVERSION", on a new branch
candidate-X.Y-YYYYMMDD (the date in UTC; with -2, -3 and so on at the end
when GitHub has that branch already). next-version.sh prints the VERSION. It
stops when the documentation still speaks of this release as one to come:
that has to be fixed on main first. It does not push. It prints the name of
the branch as its last line.
"""
import datetime
import os
import re
import subprocess
import sys
import tempfile
import tomllib

import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))


def sibling(name, *args, **kw):
    """Runs the program name beside this one, with the same Python."""
    return subprocess.run([sys.executable, os.path.join(HERE, name), *args], **kw)


def out(*cmd):
    """cmd's stdout, as $(cmd) gives it; stops with its exit if it fails, as
    set -e does."""
    code, text = rl.run(*cmd)
    if code:
        sys.exit(code)
    return text


def set_version(version, path, table):
    """Replaces the `version = "..."` line inside the given table of the file,
    leaving everything else (comments, layout, other tables) as it is."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    # The table header, then its lines up to the next header.
    pattern = (r'(^\[' + re.escape(table) + r'\][ \t]*\n(?:(?!\[).*\n)*?)'
               r'version = "[^"]*"[ \t]*$')
    text, n = re.subn(pattern, lambda m: m.group(1) + f'version = "{version}"',
                      text, count=1, flags=re.M)
    if n != 1:
        sys.exit(f"error: no version line in [{table}] of {path}")
    # "\n": the files keep their LF line endings on Windows too.
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def set_path_dependency_versions(version, path):
    """Sets the `version` of every entry of [workspace.dependencies] that has
    a `path` (our own crates, which a publish needs a version for) to
    `version`. Other entries, and the layout, stay as they are. Entries are
    on one line, as in the file; one that spans several lines stops the
    program with an error naming it."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    m = re.search(r'^\[workspace\.dependencies\][ \t]*\n(?:(?!\[).*\n?)*', text, flags=re.M)
    if not m:
        return
    for name, spec in tomllib.loads(text).get("workspace", {}).get("dependencies", {}).items():
        if isinstance(spec, dict) and "path" in spec and not re.search(
                r'^' + re.escape(name) + r' = \{.*\bpath = ".*\}[ \t]*(#.*)?$', m.group(0), flags=re.M):
            sys.exit(f'error: the path entry "{name}" in [workspace.dependencies] of {path} '
                     "is multi-line; write it on one line")

    def fix(line):
        if not re.match(r'[\w-]+ = \{.*\bpath = "', line):
            return line
        return re.sub(r'\bversion = "[^"]*"', f'version = "{version}"', line)
    section = "".join(fix(line) for line in m.group(0).splitlines(keepends=True))
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text[:m.start()] + section + text[m.end():])


def write_version(version):
    """Sets `version` in Cargo.toml, dist.toml and both lock files; a
    non-zero exit code when cargo refuses."""
    set_path_dependency_versions(version, "Cargo.toml")
    set_version(version, "Cargo.toml", "workspace.package")
    set_version(version, "packaging/dist/dist.toml", "package")
    # Write the new version into Cargo.lock without touching any other package.
    rl.must("cargo", "update", "--workspace", "--quiet")
    meta = ["cargo", "metadata", "--locked", "--format-version", "1"]
    code = subprocess.run(rl.program(*meta), stdout=subprocess.DEVNULL).returncode
    if code:
        return code
    # The fuzz targets are a project of their own, outside the workspace, with
    # a lock file of their own. It records the workspace crates' versions too,
    # and CI builds it with --locked. --workspace here takes in the crates it
    # uses by path, and nothing from crates.io.
    rl.must("cargo", "update", "--manifest-path", "fuzz/Cargo.toml", "--workspace", "--quiet")
    return subprocess.run(rl.program("cargo", "metadata", "--manifest-path", "fuzz/Cargo.toml",
                                     "--locked", "--format-version", "1"),
                          stdout=subprocess.DEVNULL).returncode


FILES = ["Cargo.toml", "Cargo.lock", "fuzz/Cargo.lock", "packaging/dist/dist.toml"]


def uncommitted():
    """True, after saying so, when tracked files have uncommitted changes."""
    if subprocess.run(rl.program("git", "diff", "--quiet", "HEAD", "--")).returncode:
        print("error: there are uncommitted changes. Commit or stash them first.", file=sys.stderr)
        return True
    return False


def main_has_notes(version):
    """True when CHANGELOG.md on origin/main has the notes of version."""
    r = subprocess.run(rl.program("git", "show", "origin/main:CHANGELOG.md"),
                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    if r.returncode:
        return False
    with tempfile.TemporaryDirectory() as d:
        with open(os.path.join(d, "CHANGELOG.md"), "wb") as f:
            f.write(r.stdout)
        return sibling("changelog-section.py", version, cwd=d, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL).returncode == 0


def run_dev():
    """bump-version.sh --dev: main moves past the release it holds."""
    os.chdir(out("git", "rev-parse", "--show-toplevel"))
    if uncommitted():
        return 1
    holds = released = rl.read_toml("Cargo.toml", "workspace", "package", "version")
    if rl.DEV_RE.fullmatch(holds):
        # A release made from a candidate was never on main (ADR-0075).
        tags = [t[1:] for t in out("git", "tag", "--list", "v*").split("\n") if rl.TAG_RE.fullmatch(t)]
        released = max(tags, key=rl.release_order, default=None)
        if not released or rl.release_order(released) <= rl.release_order(rl.released(holds)):
            print(f"error: main is already past the newest release here: it holds {holds}. If a "
                  "newer one is published, fetch its tag: git fetch --tags", file=sys.stderr)
            return 1
    rl.check_release_tag(f"v{released}")
    tag = f"v{released}"
    if subprocess.run(rl.program("git", "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}"),
                      stdout=subprocess.DEVNULL).returncode:
        print(f"error: {tag} is not tagged. Publish it first (sign-release.sh --publish), "
              "then fetch the tag: git fetch --tags", file=sys.stderr)
        return 1
    current = out("git", "branch", "--show-current")
    if current != "main":
        print(f"error: only main moves past a release, but you are on "
              f"{current or 'a detached HEAD'}.", file=sys.stderr)
        print("Run: git switch main && git pull --ff-only", file=sys.stderr)
        return 1
    version = rl.dev_version(released)
    branch = f"dev-after-{tag}"
    if subprocess.run(rl.program("git", "rev-parse", "--verify", "--quiet", f"refs/heads/{branch}"),
                      stdout=subprocess.DEVNULL).returncode == 0:
        print(f"error: the branch {branch} already exists.", file=sys.stderr)
        return 1
    code = write_version(version)
    if code:
        return code
    for path, keys in [("Cargo.toml", ("workspace", "package", "version")),
                       ("packaging/dist/dist.toml", ("package", "version"))]:
        if rl.read_toml(path, *keys) != version:
            print(f"error: {path} does not hold {version} after the change.", file=sys.stderr)
            return 1
    # main's documentation names the newest release, which a candidate's
    # commit set only on its own branch.
    r = sibling("install-versions.py", "set", released, stdout=subprocess.PIPE, text=True)
    if r.returncode:
        return r.returncode
    docs = r.stdout.splitlines()
    rl.must("git", "switch", "--quiet", "-c", branch)
    rl.must("git", "commit", "--quiet", "-m", f"Move main past {tag}", "--", *FILES, *docs)
    rl.must("git", "log", "--oneline", "-1")
    print(f"""
main moves to {version}, which is never published (ADR-0047). Next:
  git push -u origin {branch}
  gh pr create --fill --base main
  # once "CI result" passes:
  gh pr merge --merge""")
    return 0


def candidate_branch(version):
    """A name for a new candidate branch of version that GitHub does not have."""
    line = rl.release_branch(version).removeprefix("release-")
    name = f"candidate-{line}-{datetime.datetime.now(datetime.UTC):%Y%m%d}"
    # A failed call stops the program; it must not read as "none there".
    refs = out("git", "ls-remote", "--heads", "origin", f"refs/heads/{name}*")
    taken = {ref.split("refs/heads/")[1] for ref in refs.splitlines()}
    n, branch = 1, name
    while branch in taken:
        n += 1
        branch = f"{name}-{n}"
    return branch


def run_candidate(version):
    """bump-version.sh --candidate: the commit of a release candidate."""
    os.chdir(out("git", "rev-parse", "--show-toplevel"))
    tag = f"v{version}"
    rl.check_release_tag(tag)
    if uncommitted():
        return 1
    if subprocess.run(rl.program("git", "merge-base", "--is-ancestor", "HEAD", "origin/main"),
                      stderr=subprocess.DEVNULL).returncode:
        print("error: a candidate is made from a commit of origin/main, and this is none. "
              "Run: git fetch origin && git switch --detach origin/main", file=sys.stderr)
        return 1
    branch = candidate_branch(version)
    docs = []
    try:
        code = write_version(version)
        if not code:
            code = sibling("check-release-tag.py", "--versions", tag,
                           stdout=subprocess.DEVNULL).returncode
        if not code:
            r = sibling("install-versions.py", "set", version, stdout=subprocess.PIPE, text=True)
            docs = r.stdout.splitlines()
            # The gate makes the same check, and a candidate can't be changed.
            code = r.returncode or sibling("install-versions.py", "check", version).returncode
        if not code:
            rl.must("git", "switch", "--quiet", "-c", branch)
            # Empty when main holds this version already, after a bump by hand.
            rl.must("git", "commit", "--quiet", "--allow-empty", "-m", f"Release {tag}", "--",
                    *FILES, *docs)
    finally:
        # Nothing to restore once it is committed.
        rl.must("git", "restore", "--", *FILES, *docs)
    if code:
        return code
    rl.must("git", "log", "--oneline", "-1")
    print(branch)
    return 0


def run(argv):
    if argv == ["--dev"]:
        return run_dev()
    if len(argv) == 2 and argv[0] == "--candidate":
        return run_candidate(argv[1])
    if len(argv) != 1:
        raise rl.Usage
    version = argv[0]
    tag = f"v{version}"

    os.chdir(out("git", "rev-parse", "--show-toplevel"))

    # Same rules as the release gate, so a version that passes here passes there.
    rl.check_release_tag(tag)

    if uncommitted():
        return 1

    if sibling("check-release-tag.py", "--versions", tag, stdout=subprocess.DEVNULL,
               stderr=subprocess.DEVNULL).returncode == 0:
        print(f"error: the version is already {version}.", file=sys.stderr)
        return 1

    # The branch the bump goes to; the version is already valid here.
    r = subprocess.run(rl.program("git", "show", "origin/main:Cargo.toml"), stdout=subprocess.PIPE,
                       stderr=subprocess.DEVNULL, text=True)
    if r.returncode:
        print("error: can't read Cargo.toml on origin/main. Run: git fetch origin",
              file=sys.stderr)
        return 1
    main_version = tomllib.loads(r.stdout)["workspace"]["package"]["version"]
    b = sibling("bump-branch.py", version, main_version, stdout=subprocess.PIPE, text=True)
    if b.returncode:
        return b.returncode
    base = b.stdout.rstrip("\n")
    release_branch = rl.release_branch(version)
    current = out("git", "branch", "--show-current")
    if current != base:
        print(f"error: the version bump for {version} goes to {base} (main is at {main_version}), "
              f"but you are on {current or 'a detached HEAD'}.", file=sys.stderr)
        print(f"Run: git switch {base} && git pull --ff-only", file=sys.stderr)
        return 1

    branch = f"bump-{tag}"
    if subprocess.run(rl.program("git", "rev-parse", "--verify", "--quiet", f"refs/heads/{branch}"),
                      stdout=subprocess.DEVNULL).returncode == 0:
        print(f"error: the branch {branch} already exists.", file=sys.stderr)
        return 1

    code = write_version(version)
    if code:
        return code
    # Make sure the right keys changed: this is the gate's own check.
    code = sibling("check-release-tag.py", "--versions", tag, stdout=subprocess.DEVNULL).returncode
    if code:
        return code
    # A release takes the README files and the book along as they are now.
    r = sibling("install-versions.py", "set", version, stdout=subprocess.PIPE, text=True)
    if r.returncode:
        return r.returncode
    docs = r.stdout.splitlines()

    rl.must("git", "switch", "--quiet", "-c", branch)
    rl.must("git", "commit", "--quiet", "-m", f"Release {tag}", "--", *FILES, *docs)
    rl.must("git", "log", "--oneline", "-1")

    notes = ""
    # What only a person can fix: "Until v0.1.0 is out" in the release 0.1.0.
    # The gate refuses the release with it, and so does CI.
    if docs and sibling("install-versions.py", "check", version).returncode:
        notes = (f"  # fix the lines of the documentation named above, commit them, and check:\n"
                 f"  .github/scripts/install-versions.sh check {version}\n") + notes
    # The gate takes the notes from main and refuses a release without them.
    changelog = ""
    if not main_has_notes(version):
        changelog = (f"  # any time before the gate: write the release notes in CHANGELOG.md on main,\n"
                     f"  # under the heading '## {tag}', in a pull request (AGENTS.md, Release notes)\n")
    prepare = ""
    if base == "main":
        prepare = (f"  # create or rebase {release_branch} onto main:\n"
                   f"  gh workflow run release-prepare.yml --ref main -f version={version}\n")

    print(f"""
Next:
{notes}  git push -u origin {branch}
  gh pr create --fill --base {base}
  # once "CI result" passes:
  gh pr merge --merge
{prepare}{changelog}  gh workflow run release-gate.yml --ref {release_branch} -f version={version}
  # once the gate has made the draft: sign it, check it on GitHub, then publish:
  .github/scripts/sign-release.sh {version}
  .github/scripts/sign-release.sh --publish {version}""")


if __name__ == "__main__":
    rl.main(run, "bump-version.sh VERSION | --dev | --candidate VERSION   "
            "(VERSION: for example 1.2.3 or 1.2.3-beta.1)",
            __doc__)
