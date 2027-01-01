"""Tests for the scripts in .github/scripts, with a fake gh (fake_gh.py)."""
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPTS = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(SCRIPTS))
CHECK = os.path.join(SCRIPTS, "check-release-tag.sh")
NOTES = os.path.join(SCRIPTS, "release-notes.sh")
RELEASE_YML = os.path.join(SCRIPTS, "release-yml.sh")
DISTRIBUTE = os.path.join(SCRIPTS, "distribute-check.sh")
CRATES = os.path.join(SCRIPTS, "crates-to-publish.sh")
BUMP = os.path.join(SCRIPTS, "bump-version.sh")
CANDIDATES = os.path.join(SCRIPTS, "candidates.sh")
NEXT_VERSION = os.path.join(SCRIPTS, "next-version.sh")
STRAY = os.path.join(SCRIPTS, "stray-tags.sh")
START = os.path.join(SCRIPTS, "release-start-check.sh")
CHANGELOG = os.path.join(SCRIPTS, "changelog-section.sh")
INSTALL_VERSIONS = os.path.join(SCRIPTS, "install-versions.sh")
PROMOTE = os.path.join(SCRIPTS, "promote-check.sh")
EXTRA = os.path.join(SCRIPTS, "release-extra.sh")
BRANCH = os.path.join(SCRIPTS, "release-branch.sh")
LINE = os.path.join(SCRIPTS, "release-line.sh")
BUMP_BRANCH = os.path.join(SCRIPTS, "bump-branch.sh")
PREP_CHECK = os.path.join(SCRIPTS, "prepare-check.sh")
PREP_BRANCH = os.path.join(SCRIPTS, "prepare-branch.sh")
PREP_BUSY = os.path.join(SCRIPTS, "prepare-busy.sh")
FORMULA_MAN = os.path.join(SCRIPTS, "formula-man-pages.sh")
FORMULA_CHANNEL = os.path.join(SCRIPTS, "formula-channel.sh")
FORMULA = os.path.join(HERE, "fixtures", "irsync.rb")
MACOS_SIGNATURE = os.path.join(SCRIPTS, "macos-signature.sh")
CONTAINER_TAGS = os.path.join(SCRIPTS, "container-tags.sh")
DEDICATED = os.path.join(SCRIPTS, "dedicated-runners.sh")
HEADING = "## What's changed"
# What GitHub's generate-notes returns: its own heading, then the list.
CHANGES = "* a change by @someone\n\n**Full Changelog**: https://example.com/compare"
GENERATED = f"## What's Changed\n{CHANGES}"
# The version main holds between releases (ADR-0047); releaselib.DEV_RE.
DEV_VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)\.[0-9]+\.dev|-dev)")
REL = {"body": "", "isDraft": False, "isPrerelease": False}
# A pipe into grep -q, also when the pipe ends a line and grep starts the
# next, but not ||. test_workflow_policy.py has the same for workflow steps.
PIPE_INTO_GREP_Q = re.compile(r"(?<!\|)\|(?!\|)\s*(\\\n\s*)?grep\s+(-\w*\s+)*-\w*q")


WINDOWS = os.name == "nt"


def command(cmd):
    """cmd as this system can start it. A Windows program cannot start a .sh
    file, so there a script's .sh becomes what the .sh runs: its Python
    program. This Python is the one the .sh would ask uv for (pyproject.toml
    pins the same), and starts faster than uv run."""
    cmd = list(cmd)
    if WINDOWS and cmd and str(cmd[0]).endswith(".sh"):
        return [sys.executable, cmd[0][:-3] + ".py", *cmd[1:]]
    return cmd


def remove_tree(path):
    """shutil.rmtree, which also removes the read-only files git makes, as
    Windows will not delete a read-only file."""
    def writable(func, p, _):
        os.chmod(p, 0o700)
        func(p)
    shutil.rmtree(path, onexc=writable) if os.path.exists(path) else None


def run_program(cmd, **kw):
    return subprocess.run(command(cmd), **kw)


def fake_env(bindir, **extra):
    """os.environ with bindir first on PATH, so the fakes there win. On
    Windows PATHEXT names .PY too, so releaselib.program finds a fake as
    gh.py (see fake_program)."""
    env = dict(os.environ, PATH=bindir + os.pathsep + os.environ["PATH"], **extra)
    if WINDOWS:
        env["PATHEXT"] = os.environ.get("PATHEXT", ".COM;.EXE;.BAT;.CMD") + ";.PY"
    return env


def fake_program(bindir, name, source):
    """Puts a fake program on bindir: the Python source, as name. Windows
    cannot start a file without an extension, so there it is name.py, which
    releaselib.program runs under Python. No symlink: on Windows one needs
    Developer Mode."""
    path = os.path.join(bindir, name + (".py" if WINDOWS else ""))
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("#!/usr/bin/env python3\n" + source)
    os.chmod(path, 0o755)
    return path


def fake_from_file(bindir, name, script):
    """The fake program in the file script (fake_gh.py, ...) on bindir as name."""
    return fake_program(bindir, name,
                        f"import runpy\nrunpy.run_path({script!r}, run_name='__main__')\n")


# The fake dist: insists that allow-dirty is gone, as dist needs it to be.
FAKE_DIST = """import os, sys
if sys.argv[1:3] != ["generate", "--mode=ci"]:
    sys.exit(2)
with open("dist-workspace.toml", encoding="utf-8") as f:
    if "allow-dirty" in f.read():
        sys.exit(3)
with open(".github/workflows/release.yml", "w", encoding="utf-8", newline="") as f:
    f.write(os.environ["FAKE_WORKFLOW"])
"""


class FakeGh(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="gh-")
        self.addCleanup(remove_tree, self.tmp)
        bindir = os.path.join(self.tmp, "bin")
        os.mkdir(bindir)
        fake_from_file(bindir, "gh", os.path.join(HERE, "fake_gh.py"))
        self.state_file = os.path.join(self.tmp, "state.json")
        self.env = fake_env(bindir, FAKE_GH_STATE=self.state_file, GH_REPO="irsync-dev/irsync")
        self.set_state(releases={}, tags=[], generated="* a change by @someone")

    def set_state(self, **kw):
        with open(self.state_file, "w", encoding="utf-8", newline="\n") as f:
            json.dump(kw, f)

    def state(self):
        with open(self.state_file) as f:
            return json.load(f)

    def run_script(self, *args, cwd=None):
        return run_program(list(args), env=self.env, cwd=cwd,
                              capture_output=True, text=True)


def version_fixture(test, cargo, dist, changelog=None):
    """A directory holding Cargo.toml and packaging/dist/dist.toml with these
    versions, a README.md that installs the Cargo.toml version, and a
    CHANGELOG.md: `changelog`, or notes for the Cargo.toml version."""
    d = tempfile.mkdtemp(prefix="ver-")
    test.addCleanup(remove_tree, d)
    os.makedirs(os.path.join(d, "packaging", "dist"))
    with open(os.path.join(d, "Cargo.toml"), "w", encoding="utf-8", newline="\n") as f:
        f.write(f'[workspace]\nmembers = []\n\n[workspace.package]\nversion = "{cargo}"\n'
                f'\n[package]\nversion = "9.9.9"\n')
    with open(os.path.join(d, "packaging", "dist", "dist.toml"), "w", encoding="utf-8", newline="\n") as f:
        f.write(f'[package]\nname = "irsync"\nversion = "{dist}"\n')
    with open(os.path.join(d, "README.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write(f"cargo install irsync@{cargo}\n")
    if changelog is None:
        changelog = f"# Changelog\n\n## v{cargo}\n\nWhat is new.\n"
    with open(os.path.join(d, "CHANGELOG.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write(changelog)
    return d


class CheckTagTests(unittest.TestCase):
    def check(self, *args, cwd=None):
        return run_program([CHECK, *args], cwd=cwd, capture_output=True, text=True)

    def test_release_tags(self):
        for tag, pre in [("v1.2.3", "false"), ("v0.10.0", "false"),
                         ("v1.2.3-beta.1", "true"), ("v1.2.3-alpha.12", "true")]:
            r = self.check(tag)
            self.assertEqual(r.returncode, 0, tag)
            self.assertEqual(r.stdout, f"prerelease={pre}\n", tag)

    def test_other_tags(self):
        for tag in ["v1.2", "1.2.3", "v1.2.3-rc.1", "v1.2.3-beta", "v1.2.3-beta.1.2",
                    "v1.2.3 ", "v1.2.3;id", "v1.2.3\nv1.2.4", "vx.y.z", ""]:
            r = self.check(tag)
            self.assertEqual(r.returncode, 1, repr(tag))
            self.assertIn("not a release tag", r.stderr, repr(tag))
            self.assertEqual(r.stdout, "", repr(tag))

    def test_versions_match(self):
        d = version_fixture(self, "1.2.3-beta.1", "1.2.3-beta.1")
        r = self.check("--versions", "v1.2.3-beta.1", cwd=d)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(r.stdout, "prerelease=true\n")

    def test_cargo_version_differs(self):
        d = version_fixture(self, "1.2.2", "1.2.3")
        r = self.check("--versions", "v1.2.3", cwd=d)
        self.assertEqual(r.returncode, 1)
        self.assertIn("Cargo.toml has version 1.2.2", r.stderr)
        self.assertNotIn("dist.toml", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_dist_version_differs(self):
        d = version_fixture(self, "1.2.3", "1.2.3-beta.1")
        r = self.check("--versions", "v1.2.3", cwd=d)
        self.assertEqual(r.returncode, 1)
        self.assertIn("dist.toml has version 1.2.3-beta.1", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_bad_tag_with_versions(self):
        d = version_fixture(self, "1.2.3", "1.2.3")
        r = self.check("--versions", "v1.2", cwd=d)
        self.assertEqual(r.returncode, 1)
        self.assertIn("not a release tag", r.stderr)

    def test_this_repo(self):
        with open(os.path.join(ROOT, "Cargo.toml")) as f:
            m = re.search(r'^\[workspace\.package\]\nversion = "([^"]+)"', f.read(), re.M)
        if DEV_VERSION.fullmatch(m.group(1)):
            self.skipTest(f"{m.group(1)} is a dev version, not a release (ADR-0047)")
        r = self.check("--versions", "v" + m.group(1), cwd=ROOT)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


@unittest.skipUnless(shutil.which("cargo"), "needs cargo")
class BumpVersionTests(unittest.TestCase):
    """bump-version.sh, in a temporary git repo holding a tiny Cargo workspace."""

    @classmethod
    def setUpClass(cls):
        # The first cargo here installs the repo's toolchain (rust-toolchain.toml)
        # where the runner lacks it, as the script-test runners do. Once, before
        # any test: rustup fails when two installs of it run at once. A
        # setUpClass also keeps this class in one worker of
        # tools/run-unittests.py, so its tests never run cargo side by side
        # (#1078).
        r = run_program(["cargo", "--version"], cwd=ROOT, capture_output=True, text=True)
        if r.returncode != 0:
            raise AssertionError(r.stdout + r.stderr)

    def setUp(self):
        d = self.dir = tempfile.mkdtemp(prefix="bump-")
        self.addCleanup(remove_tree, d)
        self.env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.com",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.com",
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.write("Cargo.toml",
                   '[workspace]\nmembers = ["a"]\nexclude = ["fuzz"]\nresolver = "2"\n\n'
                   '[workspace.metadata.other]\nversion = "9.9.9"\n\n'
                   '[workspace.package]\nedition = "2021"\nversion = "1.2.3"\n')
        self.write("a/Cargo.toml",
                   '[package]\nname = "a"\nversion.workspace = true\nedition.workspace = true\n')
        self.write("a/src/lib.rs", "")
        # Like the real fuzz/: outside the workspace, with a lock file of its
        # own that records a's version.
        self.write("fuzz/Cargo.toml",
                   '[package]\nname = "a-fuzz"\nversion = "0.0.0"\nedition = "2021"\n'
                   'publish = false\n\n[dependencies]\na = { path = "../a" }\n')
        self.write("fuzz/src/lib.rs", "")
        self.write("packaging/dist/dist.toml",
                   '# Keep `version` equal to the workspace version.\n\n'
                   '[package]\nname = "irsync"\nversion = "1.2.3"\nlicense = "MIT"\n')
        # The repo's toolchain, as in the real checkout: a runner may have no
        # default one, and cargo outside the checkout then refuses to start.
        shutil.copy(os.path.join(ROOT, "rust-toolchain.toml"), d)
        self.run_ok("git", "init", "-q", "-b", "main")
        self.run_ok("cargo", "generate-lockfile", "--quiet")
        self.run_ok("cargo", "generate-lockfile", "--quiet", "--manifest-path", "fuzz/Cargo.toml")
        self.run_ok("git", "add", "-A")
        self.run_ok("git", "commit", "-q", "-m", "start")
        # bump-version.sh reads main's version from origin/main.
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")

    def write(self, path, text):
        path = os.path.join(self.dir, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def read(self, path):
        with open(os.path.join(self.dir, path)) as f:
            return f.read()

    def run_ok(self, *args):
        r = run_program(args, cwd=self.dir, env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout

    def bump(self, version):
        return run_program([BUMP, version], cwd=os.path.join(self.dir, "a"), env=self.env,
                              capture_output=True, text=True)

    def test_commits_on_a_bump_branch(self):
        main = self.run_ok("git", "rev-parse", "main").strip()
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.run_ok("git", "branch", "--show-current").strip(),
                         "bump-v1.3.0-beta.1")
        self.assertEqual(self.run_ok("git", "rev-parse", "main").strip(), main)

    def test_hint_goes_through_a_pull_request(self):
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("git push -u origin bump-v1.3.0-beta.1", r.stdout)
        self.assertIn("gh pr create --fill --base main", r.stdout)
        self.assertIn("gh workflow run release-gate.yml --ref release-1.3 -f version=1.3.0-beta.1",
                      r.stdout)
        # The gate ends at a draft; signing it is the last step.
        self.assertEqual(r.stdout.rstrip().splitlines()[-1].strip(),
                         ".github/scripts/sign-release.sh --publish 1.3.0-beta.1")
        self.assertNotIn("git tag", r.stdout)
        self.assertNotIn("git push origin main", r.stdout)

    def test_hint_asks_for_the_release_notes(self):
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("'## v1.3.0-beta.1'", r.stdout)
        # They are no part of the build: only the gate needs them (ADR-0075).
        self.assertLess(r.stdout.index("release-prepare.yml"), r.stdout.index("CHANGELOG.md"))
        self.assertLess(r.stdout.index("CHANGELOG.md"), r.stdout.index("release-gate.yml"))

    def notes_on_main(self, version):
        """Commits notes for version to main, and to origin/main."""
        self.write("CHANGELOG.md", f"# Changelog\n\n## v{version}\n\nNew.\n")
        self.run_ok("git", "add", "CHANGELOG.md")
        self.run_ok("git", "commit", "-q", "-m", "notes")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")

    def test_hint_is_quiet_when_the_notes_are_written(self):
        self.notes_on_main("1.3.0-beta.1")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("CHANGELOG.md", r.stdout)
        self.assertIn("Next:\n  git push -u origin bump-v1.3.0-beta.1", r.stdout)

    def test_a_patch_takes_its_notes_from_main(self):
        # Notes on the release branch alone do not count: the gate reads main's.
        self.run_ok("git", "switch", "-q", "-c", "release-1.2")
        self.write("CHANGELOG.md", "# Changelog\n\n## v1.2.4\n\nNew.\n")
        self.run_ok("git", "add", "CHANGELOG.md")
        self.run_ok("git", "commit", "-q", "-m", "notes")
        r = self.bump("1.2.4")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("CHANGELOG.md on main", r.stdout)

    def test_a_patch_with_its_notes_on_main(self):
        self.run_ok("git", "branch", "release-1.2")
        self.notes_on_main("1.2.4")
        self.run_ok("git", "switch", "-q", "release-1.2")
        r = self.bump("1.2.4")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("CHANGELOG.md", r.stdout)

    def test_bumps_and_commits(self):
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        cargo = self.read("Cargo.toml")
        self.assertIn('[workspace.package]\nedition = "2021"\nversion = "1.3.0-beta.1"\n', cargo)
        self.assertIn('[workspace.metadata.other]\nversion = "9.9.9"\n', cargo)
        dist = self.read("packaging/dist/dist.toml")
        self.assertTrue(dist.startswith("# Keep `version` equal"), dist)
        self.assertIn('version = "1.3.0-beta.1"\nlicense = "MIT"\n', dist)
        self.assertIn('name = "a"\nversion = "1.3.0-beta.1"\n', self.read("Cargo.lock"))
        # The fuzz targets' own lock file too: CI builds them with --locked.
        self.assertIn('name = "a"\nversion = "1.3.0-beta.1"\n', self.read("fuzz/Cargo.lock"))
        self.run_ok("cargo", "metadata", "--locked", "--format-version", "1",
                    "--manifest-path", "fuzz/Cargo.toml")
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"), "Release v1.3.0-beta.1\n")
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")
        self.assertEqual(self.run_ok("git", "show", "--name-only", "--format=").split(),
                         ["Cargo.lock", "Cargo.toml", "fuzz/Cargo.lock", "packaging/dist/dist.toml"])
        self.run_ok(CHECK, "--versions", "v1.3.0-beta.1")

    def test_sets_the_version_the_documentation_installs(self):
        self.write("README.md", "cargo install irsync@1.2.3\n")
        self.write("book/src/introduction.md", "cargo install irsync@1.2.3 fileset@1.2.3\n")
        self.run_ok("git", "add", "-A")
        self.run_ok("git", "commit", "-q", "-m", "docs")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.read("README.md"), "cargo install irsync@1.3.0-beta.1\n")
        self.assertEqual(self.read("book/src/introduction.md"),
                         "cargo install irsync@1.3.0-beta.1 fileset@1.3.0-beta.1\n")
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")
        self.assertNotIn("install-versions.sh", r.stdout)

    def test_names_what_the_documentation_still_promises(self):
        self.write("README.md", "Until v1.3.0 is out, use a beta.\ncargo install irsync@1.2.3\n")
        self.run_ok("git", "add", "-A")
        self.run_ok("git", "commit", "-q", "-m", "docs")
        r = self.bump("1.3.0")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('README.md:1: "Until v1.3.0"', r.stderr)
        self.assertIn("install-versions.sh check 1.3.0", r.stdout)

    def test_path_dependencies_follow_the_version(self):
        # A workspace dependency with a path carries the workspace version too
        # (cargo publish needs it); one without a path is not ours to change.
        cargo = self.read("Cargo.toml")
        self.write("Cargo.toml", cargo + '\n[workspace.dependencies]\n'
                   'prost = "0.14"\n'
                   'a = { path = "a", version = "1.2.3" }\n')
        self.run_ok("git", "commit", "-q", "-am", "path dependency")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        cargo = self.read("Cargo.toml")
        self.assertIn('a = { path = "a", version = "1.3.0-beta.1" }\n', cargo)
        self.assertIn('prost = "0.14"\n', cargo)
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")

    def test_multi_line_path_dependency_is_refused(self):
        # The script edits one-line entries only; a path entry on several lines
        # would keep its old version, so it must stop and name the entry.
        cargo = self.read("Cargo.toml")
        self.write("Cargo.toml", cargo + '\n[workspace.dependencies]\n'
                   'a = { path = "a",\n  version = "1.2.3" }\n')
        self.run_ok("git", "commit", "-q", "-am", "multi-line path dependency")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        r = self.bump("1.3.0-beta.1")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn('"a"', r.stderr)
        self.assertIn("multi-line", r.stderr)
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"), "multi-line path dependency\n")

    def assert_refused(self, r, message):
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(message, r.stderr)
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"), "start\n")
        self.assertIn('version = "1.2.3"', self.read("packaging/dist/dist.toml"))

    def test_bad_versions(self):
        for v in ["1.2", "v1.3.0", "1.3.0-rc.1", "1.3.0;id"]:
            self.assert_refused(self.bump(v), "not a release tag")

    def release_on_main(self, version):
        """Commits `version` on main, as a merged bump would, and makes it
        origin/main."""
        for path, table_start in [("Cargo.toml", "[workspace.package]"),
                                  ("packaging/dist/dist.toml", "[package]")]:
            text = self.read(path)
            at = text.index(table_start)
            head, tail = text[:at], text[at:]
            self.write(path, head + re.sub(r'version = "[^"]*"', f'version = "{version}"',
                                           tail, count=1))
        self.run_ok("cargo", "update", "--workspace", "--quiet")
        self.run_ok("cargo", "update", "--workspace", "--quiet",
                    "--manifest-path", "fuzz/Cargo.toml")
        self.run_ok("git", "commit", "-q", "-am", f"Release v{version}")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")

    def test_dev_after_a_stable_release(self):
        self.run_ok("git", "tag", "v1.2.3")
        main = self.run_ok("git", "rev-parse", "main").strip()
        r = self.bump("--dev")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.run_ok("git", "branch", "--show-current").strip(),
                         "dev-after-v1.2.3")
        self.assertEqual(self.run_ok("git", "rev-parse", "main").strip(), main)
        self.assertIn('[workspace.package]\nedition = "2021"\nversion = "1.2.4-dev"\n',
                      self.read("Cargo.toml"))
        self.assertIn('version = "1.2.4-dev"\nlicense = "MIT"\n',
                      self.read("packaging/dist/dist.toml"))
        self.assertIn('name = "a"\nversion = "1.2.4-dev"\n', self.read("Cargo.lock"))
        self.assertIn('name = "a"\nversion = "1.2.4-dev"\n', self.read("fuzz/Cargo.lock"))
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"),
                         "Move main past v1.2.3\n")
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")
        self.assertEqual(self.run_ok("git", "show", "--name-only", "--format=").split(),
                         ["Cargo.lock", "Cargo.toml", "fuzz/Cargo.lock", "packaging/dist/dist.toml"])
        self.assertIn("git push -u origin dev-after-v1.2.3", r.stdout)
        self.assertIn("gh pr create --fill --base main", r.stdout)
        self.assertNotIn("CHANGELOG", r.stdout)

    def test_dev_after_a_prerelease(self):
        self.release_on_main("1.3.0-beta.2")
        self.run_ok("git", "tag", "v1.3.0-beta.2")
        r = self.bump("--dev")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('version = "1.3.0-beta.2.dev"\n', self.read("Cargo.toml"))
        self.assertEqual(self.run_ok("git", "branch", "--show-current").strip(),
                         "dev-after-v1.3.0-beta.2")

    def test_dev_after_a_release_from_a_candidate(self):
        # main never held the release (ADR-0075): it goes from one dev version
        # to the next, and its documentation names the new release.
        self.write("README.md", "cargo install irsync@1.3.0-beta.9\n")
        self.run_ok("git", "add", "README.md")
        self.release_on_main("1.3.0-beta.9.dev")
        for tag in ["v1.2.3", "v1.3.0-alpha.11", "v1.3.0-beta.9", "v1.3.0-beta.10", "v-odd"]:
            self.run_ok("git", "tag", tag)
        r = self.bump("--dev")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('version = "1.3.0-beta.10.dev"\n', self.read("Cargo.toml"))
        self.assertEqual(self.read("README.md"), "cargo install irsync@1.3.0-beta.10\n")
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"),
                         "Move main past v1.3.0-beta.10\n")
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")

    def test_dev_after_a_stable_release_from_a_candidate(self):
        self.release_on_main("1.3.0-beta.9.dev")
        for tag in ["v1.3.0-beta.9", "v1.3.0"]:
            self.run_ok("git", "tag", tag)
        r = self.bump("--dev")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('version = "1.3.1-dev"\n', self.read("Cargo.toml"))

    def test_dev_after_a_patch_of_an_older_line(self):
        self.release_on_main("1.4.0-alpha.1.dev")
        for tag in ["v1.4.0-alpha.1", "v1.3.7"]:
            self.run_ok("git", "tag", tag)
        r = self.bump("--dev")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("already past the newest release", r.stderr)

    def test_dev_needs_the_release_tag(self):
        self.assert_refused(self.bump("--dev"), "v1.2.3 is not tagged")

    def test_dev_only_on_main(self):
        self.run_ok("git", "tag", "v1.2.3")
        self.run_ok("git", "switch", "-q", "-c", "release-1.2")
        self.assert_refused(self.bump("--dev"), "git switch main")

    def test_dev_twice_is_refused(self):
        self.run_ok("git", "tag", "v1.2.3")
        self.release_on_main("1.2.4-dev")
        r = self.bump("--dev")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("already past the newest release", r.stderr)
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"), "Release v1.2.4-dev\n")

    def test_release_bump_from_a_dev_version(self):
        self.release_on_main("1.3.0-beta.2.dev")
        r = self.bump("1.3.0-beta.3")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('version = "1.3.0-beta.3"\n', self.read("Cargo.toml"))
        self.assertIn("gh pr create --fill --base main", r.stdout)

    def test_same_version(self):
        self.assert_refused(self.bump("1.2.3"), "already 1.2.3")

    def test_uncommitted_changes(self):
        self.write("a/src/lib.rs", "// edit\n")
        self.assert_refused(self.bump("1.3.0"), "uncommitted changes")

    def test_patch_needs_release_branch(self):
        r = self.bump("1.2.4")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("git switch release-1.2", r.stderr)

    def test_patch_on_release_branch(self):
        self.run_ok("git", "switch", "-q", "-c", "release-1.2")
        r = self.bump("1.2.4")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.run_ok("git", "branch", "--show-current").strip(), "bump-v1.2.4")
        self.assertIn("--base release-1.2", r.stdout)
        self.assertIn("--ref release-1.2", r.stdout)

    def test_prerelease_not_on_release_branch(self):
        self.run_ok("git", "switch", "-q", "-c", "release-1.2")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("git switch main", r.stderr)

    def test_prints_prepare_then_gate(self):
        self.release_on_main("1.3.0-alpha.1")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        prepare = "gh workflow run release-prepare.yml --ref main -f version=1.3.0-beta.1"
        gate = "gh workflow run release-gate.yml --ref release-1.3 -f version=1.3.0-beta.1"
        self.assertIn(prepare, r.stdout)
        self.assertIn(gate, r.stdout)
        self.assertLess(r.stdout.index(prepare), r.stdout.index(gate))
        self.assertIn("gh pr create --fill --base main", r.stdout)

    def test_line_main_has_left(self):
        self.set_main_version("1.4.0-alpha.1")
        r = self.bump("1.3.0")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("release-1.3", r.stderr)

    def test_patch_prints_no_prepare(self):
        self.run_ok("git", "switch", "-q", "-c", "release-1.2")
        r = self.bump("1.2.4")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("release-prepare.yml", r.stdout)

    def test_no_origin_main(self):
        self.run_ok("git", "update-ref", "-d", "refs/remotes/origin/main")
        r = self.bump("1.3.0-beta.1")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("git fetch origin", r.stderr)

    def candidate(self, version):
        """Makes a candidate, with an origin that has main."""
        origin = os.path.join(self.dir, "origin.git")
        if not os.path.isdir(origin):
            with open(os.path.join(self.dir, ".git", "info", "exclude"), "a") as f:
                f.write("origin.git/\n")
            self.run_ok("git", "init", "-q", "--bare", origin)
            self.run_ok("git", "remote", "add", "origin", origin)
        return run_program([BUMP, "--candidate", version], cwd=os.path.join(self.dir, "a"),
                           env=self.env, capture_output=True, text=True)

    def test_candidate_is_one_release_commit_on_main(self):
        self.write("README.md", "cargo install irsync@1.2.3\n")
        self.run_ok("git", "add", "README.md")
        self.run_ok("git", "commit", "-q", "-m", "readme")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        main = self.run_ok("git", "rev-parse", "main")
        # As in a workflow's checkout: on no branch.
        self.run_ok("git", "switch", "-q", "--detach")
        r = self.candidate("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        branch = r.stdout.splitlines()[-1]
        self.assertRegex(branch, r"^candidate-1\.3-20[0-9]{6}$")
        self.assertEqual(self.run_ok("git", "branch", "--show-current").strip(), branch)
        self.assertEqual(self.run_ok("git", "log", "-1", "--format=%s"), "Release v1.3.0-beta.1\n")
        self.assertEqual(self.run_ok("git", "rev-parse", "HEAD~1"), main)
        self.assertEqual(self.run_ok("git", "rev-parse", "main"), main)
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")
        self.assertIn('version = "1.3.0-beta.1"\n', self.read("Cargo.toml"))
        self.assertEqual(self.read("README.md"), "cargo install irsync@1.3.0-beta.1\n")
        # It pushes nothing.
        self.assertEqual(self.run_ok("git", "ls-remote", "origin"), "")

    def test_a_second_candidate_of_a_day_gets_a_number(self):
        self.write("README.md", "cargo install irsync@1.2.3\n")
        self.run_ok("git", "add", "README.md")
        self.run_ok("git", "commit", "-q", "-m", "readme")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        names = []
        for _ in range(3):
            self.run_ok("git", "switch", "-q", "--detach", "main")
            r = self.candidate("1.3.0-beta.1")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            names.append(r.stdout.splitlines()[-1])
            self.run_ok("git", "push", "-q", "origin", names[-1])
        # The day may change between two of them.
        if names[0][:22] == names[2][:22]:
            self.assertEqual(names[1:], [names[0] + "-2", names[0] + "-3"])
        self.assertEqual(len(set(names)), 3)

    def test_candidate_only_from_main(self):
        self.write("a/src/lib.rs", "// a commit main does not have\n")
        self.run_ok("git", "commit", "-q", "-am", "elsewhere")
        r = self.candidate("1.3.0-beta.1")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("commit of origin/main", r.stderr)

    def test_candidate_with_documentation_that_waits_for_it(self):
        self.write("README.md", "Until v1.3.0 is out, use a beta.\ncargo install irsync@1.2.3\n")
        self.run_ok("git", "add", "README.md")
        self.run_ok("git", "commit", "-q", "-m", "readme")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        r = self.candidate("1.3.0")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn('README.md:1: "Until v1.3.0"', r.stderr)
        # Everything is as it was.
        self.assertEqual(self.run_ok("git", "status", "--porcelain"), "")
        self.assertEqual(self.run_ok("git", "branch", "--show-current"), "main\n")
        self.assertEqual(self.run_ok("git", "branch", "--list", "candidate-*"), "")

    def test_candidate_stops_when_origin_does_not_answer(self):
        self.run_ok("git", "remote", "add", "origin", os.path.join(self.dir, "missing"))
        r = run_program([BUMP, "--candidate", "1.3.0-beta.1"], cwd=self.dir, env=self.env,
                        capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.run_ok("git", "branch", "--list", "candidate-*"), "")

    def set_main_version(self, version):
        """A commit on main (and origin/main) with this workspace version."""
        cargo = self.read("Cargo.toml").replace('version = "1.2.3"', f'version = "{version}"')
        self.write("Cargo.toml", cargo)
        self.run_ok("git", "commit", "-q", "-am", "main moves on")
        self.run_ok("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        self.run_ok("git", "reset", "-q", "--hard", "HEAD~1")


class NotesTests(FakeGh):
    def notes(self, tag, tags, body="Intro."):
        self.set_state(releases={tag: {"body": body, "isDraft": False, "isPrerelease": False}},
                       tags=tags, generated=GENERATED)
        r = self.run_script(NOTES, tag)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return self.state()

    def test_adds_list(self):
        s = self.notes("v0.2.0", ["v0.1.0", "v0.2.0"])
        self.assertEqual(s["releases"]["v0.2.0"]["body"],
                         f"Intro.\n\n{HEADING}\n\n{CHANGES}\n")

    def test_empty_body(self):
        s = self.notes("v0.2.0", ["v0.2.0"], body="")
        self.assertEqual(s["releases"]["v0.2.0"]["body"],
                         f"{HEADING}\n\n{CHANGES}\n")

    def test_stable_starts_at_previous_stable(self):
        tags = ["v0.1.0", "v0.2.0-alpha.1", "v0.2.0-beta.1", "v0.2.0", "v0.3.0-beta.1",
                "v0.3.0-beta.2", "v0.3.0"]
        s = self.notes("v0.3.0", tags)
        self.assertEqual(s["generate"], {"tag_name": "v0.3.0", "previous_tag_name": "v0.2.0"})

    def test_sorts_by_version(self):
        tags = ["v0.9.0", "v0.10.0", "v0.11.0", "v0.10.1-beta.1", "v0.2.0"]
        self.assertEqual(self.notes("v0.11.0", tags)["generate"]["previous_tag_name"], "v0.10.0")
        self.assertEqual(self.notes("v0.10.0", tags)["generate"]["previous_tag_name"], "v0.9.0")

    def test_ignores_later_tags(self):
        # Running the notes for an older release after a newer one exists.
        tags = ["v0.1.0", "v0.2.0", "v0.3.0", "v1.0.0"]
        self.assertEqual(self.notes("v0.2.0", tags)["generate"]["previous_tag_name"], "v0.1.0")

    def test_first_stable(self):
        tags = ["v0.1.0-alpha.1", "v0.1.0-beta.1", "v0.1.0", "v-odd", "vnext"]
        self.assertEqual(self.notes("v0.1.0", tags)["generate"], {"tag_name": "v0.1.0"})

    def test_prerelease_keeps_default(self):
        s = self.notes("v0.2.0-beta.1", ["v0.1.0", "v0.2.0-beta.1"])
        self.assertEqual(s["generate"], {"tag_name": "v0.2.0-beta.1"})
        self.assertFalse([c for c in s["calls"] if "matching-refs" in " ".join(c)])

    def test_rerun_does_nothing(self):
        body = f"Intro.\n\n{HEADING}\n\n* old list\n"
        s = self.notes("v0.2.0", ["v0.2.0"], body=body)
        self.assertEqual(s["releases"]["v0.2.0"]["body"], body)
        self.assertNotIn("generate", s)
        self.assertFalse([c for c in s["calls"] if c[:2] == ["release", "edit"]])

    def test_twice_adds_once(self):
        self.notes("v0.2.0", ["v0.1.0", "v0.2.0"])
        r = self.run_script(NOTES, "v0.2.0")
        self.assertEqual(r.returncode, 0)
        self.assertEqual(self.state()["releases"]["v0.2.0"]["body"].count(HEADING), 1)

    def test_rerun_github_heading_does_nothing(self):
        body = "Intro.\n\n## What's Changed\n\n* old list\n"
        s = self.notes("v0.2.0", ["v0.2.0"], body=body)
        self.assertEqual(s["releases"]["v0.2.0"]["body"], body)
        self.assertNotIn("generate", s)

    def test_one_heading(self):
        # GitHub's list comes with "## What's Changed"; only ours stays.
        body = self.notes("v0.2.0", ["v0.1.0", "v0.2.0"])["releases"]["v0.2.0"]["body"]
        self.assertEqual(body.lower().count(HEADING.lower()), 1, body)

    def test_empty_list_fails(self):
        self.set_state(releases={"v0.2.0": {"body": "x", "isDraft": False, "isPrerelease": False}},
                       tags=["v0.2.0"], generated="")
        r = self.run_script(NOTES, "v0.2.0")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.state()["releases"]["v0.2.0"]["body"], "x")

    def test_no_release_fails(self):
        r = self.run_script(NOTES, "v0.2.0")
        self.assertNotEqual(r.returncode, 0)


class DistributeCheckTests(FakeGh):
    def setUp(self):
        super().setUp()
        # On a runner GITHUB_REF is always set; here only where a test sets it.
        self.env.pop("GITHUB_REF", None)

    def distribute(self, tag, dry_run, release=None, ref=None, branches=("main",)):
        releases = {tag: release} if release else {}
        self.set_state(releases=releases, tags=[tag], branches=list(branches), generated="x")
        if ref is not None:
            self.env["GITHUB_REF"] = ref
        return self.run_script(DISTRIBUTE, tag, "true" if dry_run else "false")

    def out(self, r):
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return dict(l.split("=", 1) for l in r.stdout.splitlines())

    PUBLISHED = REL
    PRE = {"body": "", "isDraft": False, "isPrerelease": True}

    def test_stable(self):
        self.assertEqual(self.out(self.distribute("v1.2.3", False, self.PUBLISHED)),
                         {"packages": "true", "container": "true", "homebrew": "true", "winget": "true",
                          "crates": "true", "notes": "true"})

    def test_prerelease_tag_gets_everything_in_its_channel(self):
        # #523: alphas and betas go to apt, dnf and Homebrew too, each in its
        # own channel.
        for tag in ("v1.2.3-beta.1", "v1.2.3-alpha.1"):
            with self.subTest(tag=tag):
                self.assertEqual(self.out(self.distribute(tag, False, self.PRE)),
                                 {"packages": "true", "container": "true", "homebrew": "true", "winget": "true",
                                  "crates": "true", "notes": "true"})

    def test_stable_tag_marked_prerelease_gets_no_packages(self):
        self.assertEqual(self.out(self.distribute("v1.2.3", False, self.PRE)),
                         {"packages": "false", "container": "false", "homebrew": "false", "winget": "false",
                          "crates": "false", "notes": "true"})

    def test_dry_run_on_alpha(self):
        self.assertEqual(self.out(self.distribute("v0.1.0-alpha.1", True, self.PRE)),
                         {"packages": "true", "container": "true", "homebrew": "false", "winget": "false",
                          "crates": "true", "notes": "false"})

    def test_dry_run_on_stable(self):
        self.assertEqual(self.out(self.distribute("v1.2.3", True, self.PUBLISHED)),
                         {"packages": "true", "container": "true", "homebrew": "false", "winget": "false",
                          "crates": "true", "notes": "false"})

    def test_no_branch_output(self):
        for tag, rel in [("v1.3.0", self.PUBLISHED), ("v1.3.0-beta.1", self.PRE)]:
            self.assertNotIn("new-branch", self.distribute(tag, False, rel).stdout)

    def test_draft_fails(self):
        r = self.distribute("v1.2.3", False, {"body": "", "isDraft": True, "isPrerelease": False})
        self.assertEqual(r.returncode, 1)
        self.assertIn("draft", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_missing_release_fails(self):
        for dry in (False, True):
            r = self.distribute("v1.2.3", dry)
            self.assertEqual(r.returncode, 1)
            self.assertIn("no GitHub Release", r.stderr)
            self.assertEqual(r.stdout, "")

    def test_distribute_refuses_branch_ref(self):
        r = self.distribute("v1.2.3", False, self.PUBLISHED, ref="refs/heads/main")
        self.assertEqual(r.returncode, 1)
        self.assertIn("gh workflow run release-distribute.yml --ref v1.2.3 -f tag=v1.2.3", r.stderr)
        self.assertEqual(r.stdout, "")
        self.assertEqual(self.state().get("calls", []), [])

    def test_distribute_refuses_other_tag_ref(self):
        r = self.distribute("v1.2.3", False, self.PUBLISHED, ref="refs/tags/v1.2.4")
        self.assertEqual(r.returncode, 1)
        self.assertIn("--ref v1.2.3", r.stderr)

    def test_distribute_accepts_matching_tag_ref(self):
        self.assertEqual(self.out(self.distribute("v1.2.3", False, self.PUBLISHED,
                                              ref="refs/tags/v1.2.3")),
                         {"packages": "true", "container": "true", "homebrew": "true", "winget": "true",
                          "crates": "true", "notes": "true"})

    def test_bad_tag_fails_before_gh(self):
        r = self.distribute("v1.2.3;id", True, self.PUBLISHED)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout, "")
        self.assertEqual(self.state().get("calls", []), [])


class ContainerTagsTests(unittest.TestCase):
    """The tags of a release's container image (ADR-0055)."""

    def tags(self, tag, *released):
        r = run_program([CONTAINER_TAGS, tag, *released], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.startswith("tags="), r.stdout)
        return r.stdout.strip().removeprefix("tags=").split(" ")

    def test_first_stable_release_gets_every_tag(self):
        self.assertEqual(self.tags("v1.2.3"), ["1.2.3", "1.2", "1", "latest", "beta", "alpha"])

    def test_stable_release_is_newer_than_its_betas(self):
        # sort -V would put 1.2.3 before 1.2.3-beta.2; SemVer puts it after.
        self.assertEqual(self.tags("v1.2.3", "v1.2.3-beta.2", "v1.2.3-alpha.1", "v1.2.2"),
                         ["1.2.3", "1.2", "1", "latest", "beta", "alpha"])

    def test_patch_to_an_older_line_moves_only_its_line(self):
        self.assertEqual(self.tags("v1.2.4", "v1.2.3", "v1.3.0"), ["1.2.4", "1.2"])
        self.assertEqual(self.tags("v1.9.1", "v1.9.0", "v2.0.0"), ["1.9.1", "1.9", "1"])

    def test_no_major_tag_before_1_0(self):
        self.assertEqual(self.tags("v0.1.0", "v0.1.0-beta.11"),
                         ["0.1.0", "0.1", "latest", "beta", "alpha"])

    def test_stable_release_behind_a_newer_beta(self):
        self.assertEqual(self.tags("v1.2.3", "v1.3.0-beta.1"), ["1.2.3", "1.2", "1", "latest"])

    def test_beta(self):
        self.assertEqual(self.tags("v0.1.0-beta.12", "v0.1.0-beta.11"),
                         ["0.1.0-beta.12", "beta", "alpha"])
        # beta.10 is newer than beta.9, which a string sort gets wrong.
        self.assertEqual(self.tags("v0.1.0-beta.10", "v0.1.0-beta.9"),
                         ["0.1.0-beta.10", "beta", "alpha"])
        self.assertEqual(self.tags("v1.2.3-beta.2", "v1.2.3"), ["1.2.3-beta.2"])
        self.assertEqual(self.tags("v1.3.0-beta.1", "v1.3.0-alpha.2", "v1.2.0"),
                         ["1.3.0-beta.1", "beta", "alpha"])

    def test_alpha(self):
        self.assertEqual(self.tags("v1.3.0-alpha.2", "v1.2.0"), ["1.3.0-alpha.2", "alpha"])
        self.assertEqual(self.tags("v1.3.0-alpha.2", "v1.3.0-beta.1"), ["1.3.0-alpha.2"])

    def test_other_names_among_the_releases_are_ignored(self):
        self.assertEqual(self.tags("v1.2.3", "nightly", "v9.9.9-rc.1"),
                         ["1.2.3", "1.2", "1", "latest", "beta", "alpha"])

    def test_refuses_a_tag_that_is_no_release(self):
        for tag in ("latest", "1.2.3", "v1.2.3;id", "v1.2.3-rc.1"):
            with self.subTest(tag=tag):
                r = run_program([CONTAINER_TAGS, tag], capture_output=True, text=True)
                self.assertEqual(r.returncode, 1)
                self.assertEqual(r.stdout, "")

    def test_usage(self):
        r = run_program([CONTAINER_TAGS], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)


class FormulaChannelTests(unittest.TestCase):
    """formula-channel.sh: names dist's formula for the release's channel."""

    CONFLICT = '  conflicts_with "irsync-dev/tap/{}", because: "both install irsync and fileset"'

    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="formula-")
        self.addCleanup(remove_tree, self.dir)
        self.path = os.path.join(self.dir, "irsync.rb")
        shutil.copy(FORMULA, self.path)

    def run_script(self, tag, path=None):
        return run_program([FORMULA_CHANNEL, path or self.path, tag], capture_output=True,
                           text=True)

    def read(self, name):
        with open(os.path.join(self.dir, name)) as f:
            return f.read()

    def check(self, tag, name, cls, others):
        r = self.run_script(tag)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), os.path.join(self.dir, name))
        self.assertEqual(os.listdir(self.dir), [name])
        text = self.read(name)
        self.assertTrue(text.startswith(f"class {cls} < Formula\n"), text[:40])
        lines = text.splitlines()
        lic = next(i for i, l in enumerate(lines) if l.startswith("  license "))
        self.assertEqual(lines[lic + 1:lic + 1 + len(others)],
                         [self.CONFLICT.format(o) for o in others])
        with open(FORMULA) as f:
            old = f.read().splitlines()
        self.assertEqual(len(lines), len(old) + len(others))
        return text

    def test_stable(self):
        self.check("v1.2.3", "irsync.rb", "Irsync", ["irsync-beta", "irsync-alpha"])

    def test_beta(self):
        self.check("v1.2.3-beta.4", "irsync-beta.rb", "IrsyncBeta", ["irsync", "irsync-alpha"])

    def test_alpha(self):
        self.check("v1.2.3-alpha.1", "irsync-alpha.rb", "IrsyncAlpha", ["irsync", "irsync-beta"])

    def test_idempotent(self):
        once = self.check("v1.2.3-beta.4", "irsync-beta.rb", "IrsyncBeta",
                          ["irsync", "irsync-alpha"])
        r = self.run_script("v1.2.3-beta.4", os.path.join(self.dir, "irsync-beta.rb"))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.read("irsync-beta.rb"), once)

    def test_bad_tag_fails(self):
        with open(self.path) as f:
            before = f.read()
        r = self.run_script("v1.2.3-rc.1")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(self.read("irsync.rb"), before)

    def test_changed_template_fails(self):
        for old, new in (("class Irsync < Formula", "class Other < Formula"),
                         ('  license "MIT"\n', "")):
            with self.subTest(old=old):
                shutil.copy(FORMULA, self.path)
                with open(self.path) as f:
                    text = f.read().replace(old, new)
                with open(self.path, "w") as f:
                    f.write(text)
                r = self.run_script("v1.2.3-beta.1")
                self.assertEqual(r.returncode, 1)
                self.assertIn("dist change its formula template", r.stderr)
                self.assertEqual(os.listdir(self.dir), ["irsync.rb"])
                self.assertEqual(self.read("irsync.rb"), text)

    # As dist 0.34 writes them, below notes that name a formula themselves.
    NOTES = ("## Release Notes\n\n- New: `brew install irsync-dev/tap/irsync`.\n\n```sh\n"
             "brew install irsync-dev/tap/irsync\n```\n\n## Install irsync 1.2.3\n\n")
    COMMAND = ("### Install prebuilt binaries via Homebrew\n\n```sh\n"
               "brew install irsync-dev/tap/{}\n```\n\n## Download irsync 1.2.3\n")

    def manifest(self, name="irsync", **changes):
        return {"announcement_github_body": self.NOTES + self.COMMAND.format(name),
                "announcement_title": "1.2.3 – é",
                "artifacts": {"irsync.rb": {
                    "install_hint": f"brew install irsync-dev/tap/{name}"}}} | changes

    def name_in_manifest(self, manifest, tag):
        path = os.path.join(self.dir, "dist-manifest.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(manifest, f)
        r = self.run_script(tag, path)
        with open(path, encoding="utf-8") as f:
            return r, json.load(f)

    def test_the_release_page_names_the_channels_formula(self):
        for tag, name in (("v1.2.3", "irsync"), ("v1.2.3-beta.4", "irsync-beta"),
                          ("v1.2.3-alpha.1", "irsync-alpha")):
            # Again on the result: nothing changes.
            for before in ("irsync", name):
                with self.subTest(tag=tag, before=before):
                    r, got = self.name_in_manifest(self.manifest(before), tag)
                    self.assertEqual(r.returncode, 0, r.stderr)
                    self.assertEqual(got, self.manifest(name))

    def test_a_manifest_without_the_command_fails(self):
        for changes in ({"announcement_github_body": self.NOTES}, {"announcement_github_body": None},
                        {"artifacts": {}}):
            with self.subTest(changes=changes):
                before = self.manifest(**changes)
                r, got = self.name_in_manifest(before, "v1.2.3-beta.4")
                self.assertEqual(r.returncode, 1)
                self.assertIn("Did dist change", r.stderr)
                self.assertEqual(got, before)

    @unittest.skipUnless(shutil.which("ruby"), "ruby is not installed")
    def test_result_is_valid_ruby(self):
        self.run_script("v1.2.3-alpha.1")
        r = run_program(["ruby", "-c", os.path.join(self.dir, "irsync-alpha.rb")],
                        capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)


class CratesToPublishTests(unittest.TestCase):
    """crates-to-publish.sh, with a fake cargo and an index in a directory."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="crates-")
        self.addCleanup(remove_tree, self.tmp)
        bindir = os.path.join(self.tmp, "bin")
        os.mkdir(bindir)
        fake_program(bindir, "cargo", "import os, sys\n"
                     "sys.stdout.write(open(os.environ['FAKE_CARGO_METADATA']).read())\n")
        self.metadata = os.path.join(self.tmp, "metadata.json")
        self.index = os.path.join(self.tmp, "index")
        os.mkdir(self.index)
        self.env = fake_env(bindir, FAKE_CARGO_METADATA=self.metadata, CRATES_IO_INDEX=self.index)

    def crates(self, *crates, outside=()):
        """Workspace crates as (name, version) or (name, version, publish),
        and crates outside the workspace."""
        packages, members = [], []
        for c in [*crates, *outside]:
            name, version, publish = (*c, None)[:3]
            pid = f"path+file:///w/{name}#{version}"
            packages.append({"name": name, "version": version, "id": pid, "publish": publish})
            if c in crates:
                members.append(pid)
        with open(self.metadata, "w", encoding="utf-8", newline="\n") as f:
            json.dump({"packages": packages, "workspace_members": members}, f)

    def on_index(self, name, *versions):
        n = name.lower()
        path = (f"{len(n)}/{n}" if len(n) <= 2 else f"3/{n[0]}/{n}" if len(n) == 3
                else f"{n[:2]}/{n[2:4]}/{n}")
        full = os.path.join(self.index, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8", newline="\n") as f:
            for v in versions:
                f.write(json.dumps({"name": name, "vers": v, "deps": []}) + "\n")

    def run_it(self, tag):
        return run_program([CRATES, tag], env=self.env, capture_output=True, text=True)

    def out(self, r):
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return dict(l.split("=", 1) for l in r.stdout.splitlines())

    def test_nothing_published_yet(self):
        self.crates(("irsync", "1.2.3"), ("pbcap", "1.2.3"))
        self.assertEqual(self.out(self.run_it("v1.2.3")),
                         {"publish": "irsync pbcap", "exclude": ""})

    def test_leaves_out_what_crates_io_has(self):
        # A run that stopped halfway: irsync-glob is out, the rest is not.
        self.crates(("irsync", "1.2.3"), ("irsync-glob", "1.2.3"), ("ab", "1.2.3"),
                    ("abc", "1.2.3"))
        self.on_index("irsync-glob", "1.2.2", "1.2.3")
        self.on_index("irsync", "1.2.2")
        self.on_index("ab", "1.2.3")
        self.on_index("abc", "1.2.3-beta.1")
        r = self.run_it("v1.2.3")
        self.assertEqual(self.out(r), {"publish": "abc irsync", "exclude": "ab irsync-glob"})
        self.assertIn("crates.io already has irsync-glob 1.2.3.", r.stderr)

    def test_everything_published(self):
        self.crates(("irsync", "1.2.3-beta.1"))
        self.on_index("irsync", "1.2.3-beta.1")
        r = self.run_it("v1.2.3-beta.1")
        self.assertEqual(self.out(r), {"publish": "", "exclude": "irsync"})
        self.assertIn("nothing to publish", r.stderr)

    def test_skips_unpublishable_and_outside_crates(self):
        self.crates(("irsync", "1.2.3"), ("private", "0.0.1", []),
                    outside=[("serde", "1.0.0")])
        self.assertEqual(self.out(self.run_it("v1.2.3")), {"publish": "irsync", "exclude": ""})

    def test_version_mismatch_fails(self):
        self.crates(("irsync", "1.2.3"), ("pbcap", "1.2.2"))
        r = self.run_it("v1.2.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("pbcap 1.2.2", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_bad_tag_fails(self):
        self.crates(("irsync", "1.2.3"))
        r = self.run_it("v1.2.3;id")
        self.assertEqual(r.returncode, 1)
        self.assertIn("not a release tag", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_usage(self):
        r = run_program([CRATES], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)


class StrayTagTests(FakeGh):
    def stray(self):
        return self.run_script(STRAY)

    def test_no_tags(self):
        r = self.stray()
        self.assertEqual((r.returncode, r.stdout), (0, ""))

    def test_every_tag_has_a_release(self):
        self.set_state(releases={"v1.0.0": REL, "v1.1.0-beta.1": REL},
                       tags=["v1.0.0", "v1.1.0-beta.1"])
        self.assertEqual(self.stray().returncode, 0)

    def test_old_alphas_are_accepted(self):
        self.set_state(releases={}, tags=["v0.1.0-alpha.1", "v0.1.0-alpha.2"])
        self.assertEqual(self.stray().returncode, 0)

    def test_hand_pushed_tag_is_stray(self):
        self.set_state(releases={"v1.0.0": REL}, tags=["v1.0.0", "v1.0.1", "v1.0.10"])
        r = self.stray()
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout, "v1.0.1\nv1.0.10\n")
        self.assertIn("::error::", r.stderr)
        self.assertIn("v1.0.1", r.stderr)

    def test_draft_release_counts(self):
        self.set_state(releases={"v1.0.0": dict(REL, isDraft=True)}, tags=["v1.0.0"])
        self.assertEqual(self.stray().returncode, 0)


class ReleaseBranchTests(unittest.TestCase):
    def branch(self, version):
        return run_program([BRANCH, version], capture_output=True, text=True)

    def test_branches(self):
        for version, want in [("1.3.0-beta.1", "release-1.3"), ("1.3.0-alpha.2", "release-1.3"),
                              ("1.3.0", "release-1.3"), ("1.2.1", "release-1.2"),
                              ("1.20.3", "release-1.20")]:
            r = self.branch(version)
            self.assertEqual((r.returncode, r.stdout), (0, want + "\n"), version)

    def test_bad_names(self):
        for version in ["1.2", "1.2.3-rc.1", "1.2.3;id", ""]:
            r = self.branch(version)
            self.assertNotEqual(r.returncode, 0, repr(version))
            self.assertEqual(r.stdout, "", repr(version))

    def test_leading_v(self):
        r = self.branch("v1.2.1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("without the v", r.stderr)


class DevVersionTests(unittest.TestCase):
    def test_same_rule_as_releaselib(self):
        import sys
        sys.path.insert(0, SCRIPTS)
        import releaselib
        self.assertEqual(DEV_VERSION.pattern, releaselib.DEV_RE.pattern)

    def test_dev_versions(self):
        import sys
        sys.path.insert(0, SCRIPTS)
        import releaselib
        for released, dev in [("1.2.3", "1.2.4-dev"), ("1.3.0-beta.2", "1.3.0-beta.2.dev"),
                              ("0.1.0-alpha.9", "0.1.0-alpha.9.dev")]:
            self.assertEqual(releaselib.dev_version(released), dev)
            self.assertTrue(DEV_VERSION.fullmatch(dev), dev)
            self.assertFalse(DEV_VERSION.fullmatch(released), released)


class BumpBranchTests(unittest.TestCase):
    def bump_branch(self, version, main_version):
        return run_program([BUMP_BRANCH, version, main_version], capture_output=True, text=True)

    def test_bump_branches(self):
        for version, main_version, want in [("1.3.0-beta.1", "1.3.0-alpha.2", "main"),
                                            ("1.3.0", "1.3.0-beta.2", "main"),
                                            ("1.3.0-alpha.1", "1.2.4", "main"),
                                            ("1.3.0-beta.3", "1.4.0-alpha.1", "release-1.3"),
                                            ("1.3.0", "1.4.0-alpha.1", "release-1.3"),
                                            ("1.3.0", "2.0.0-alpha.1", "release-1.3"),
                                            ("1.3.1", "1.3.0", "release-1.3"),
                                            ("1.3.1", "1.3.1", "release-1.3"),
                                            # main on a dev version (ADR-0047)
                                            ("1.3.0-beta.3", "1.3.0-beta.2.dev", "main"),
                                            ("1.3.0", "1.3.0-beta.2.dev", "main"),
                                            ("1.4.0-alpha.1", "1.3.1-dev", "main"),
                                            ("1.3.1", "1.3.1-dev", "release-1.3")]:
            r = self.bump_branch(version, main_version)
            self.assertEqual((r.returncode, r.stdout), (0, want + "\n"), (version, main_version))

    def test_bad_input(self):
        for version, main_version in [("1.3", "1.3.0"), ("v1.3.0", "1.3.0"),
                                      ("1.3.0", "1.3"), ("1.3.0", "x;y"),
                                      ("1.3.0", "1.3.0-rc.1.dev"), ("1.3.0", "1.3.0.dev"),
                                      ("1.3.0.dev", "1.3.0"), ("1.3.0", "1.3.0-beta.1-dev")]:
            r = self.bump_branch(version, main_version)
            self.assertNotEqual(r.returncode, 0, (version, main_version))
            self.assertEqual(r.stdout, "", (version, main_version))


class CandidatesTests(FakeGh):
    """candidates.sh: the list, which is ready, which are old, and how a run
    is judged (ADR-0075)."""
    MAIN = "a" * 40
    MAC = {"name": "test / aarch64-apple-darwin / aarch64-apple-darwin", "conclusion": "cancelled",
           "runner_name": "", "steps": []}
    SUMMARY = {"name": "test / CI result", "conclusion": "failure", "runner_name": "GitHub Actions 1",
               "steps": [{"name": "x"}]}
    TEST = {"name": "test / x86_64-pc-windows-msvc", "conclusion": "failure",
            "runner_name": "GitHub Actions 2", "steps": [{"name": "x"}]}
    GOOD = {"name": "test / deny", "conclusion": "success", "runner_name": "GitHub Actions 3",
            "steps": [{"name": "x"}]}

    @staticmethod
    def name(days, n=1):
        d = datetime.datetime.now(datetime.UTC).date() - datetime.timedelta(days=days)
        return f"candidate-1.3-{d:%Y%m%d}" + (f"-{n}" if n > 1 else "")

    def candidates(self, *made):
        """made: (branch, version, main's commit, state or None)."""
        # Not a candidate, by its name.
        refs, commits, statuses = {"candidate-notes": "f" * 40}, {}, {}
        for i, (branch, version, main, state) in enumerate(made):
            sha = f"{i + 1:040x}"
            refs[branch] = sha
            commits[sha] = {"commit": {"message": f"Release v{version}"}, "parents": [{"sha": main}]}
            statuses[sha] = [{"context": "other", "state": "failure"}]
            if state:
                statuses[sha].append({"context": "candidate", "state": state, "description": "why",
                                      "target_url": "https://example.com/1"})
        self.set_state(releases={}, tags=[], refs=refs, commits=commits, statuses=statuses,
                       branches=list(refs))

    def test_list(self):
        self.candidates((self.name(2), "1.3.0-beta.1", self.MAIN, "failure"),
                        (self.name(0), "1.3.0-beta.1", self.MAIN, "success"),
                        (self.name(0, 10), "1.3.0-beta.1", self.MAIN, None),
                        (self.name(0, 2), "1.3.0-beta.1", self.MAIN, "error"))
        r = self.run_script(CANDIDATES)
        self.assertEqual(r.returncode, 0, r.stderr)
        rows = [line.split() for line in r.stdout.splitlines()[1:]]
        self.assertEqual([row[0] for row in rows],
                         [self.name(0, 10), self.name(0, 2), self.name(0), self.name(2)])
        self.assertEqual(rows[0][3:], ["today", "running"])
        self.assertEqual(rows[1][3:], ["today", "incomplete:", "why", "https://example.com/1"])
        self.assertEqual(rows[2][3], "today")
        self.assertEqual(rows[3][3:6], ["2", "days", "failed:"])

    def test_no_candidates(self):
        self.candidates()
        self.assertIn("no release candidates", self.run_script(CANDIDATES).stdout)

    def test_built(self):
        yesterday, today = self.name(1), self.name(0)
        for made, want in [
                ([], ""),
                ([(yesterday, "1.3.0-beta.1", self.MAIN, "success")], yesterday),
                # Tonight's failed: yesterday's is still the newest ready one.
                ([(yesterday, "1.3.0-beta.1", self.MAIN, "success"),
                  (today, "1.3.0-beta.1", self.MAIN, "failure")], yesterday),
                ([(today, "1.3.0-beta.1", self.MAIN, "failure")], ""),
                ([(today, "1.3.0-beta.1", self.MAIN, None)], ""),
                ([(today, "1.3.0-beta.2", self.MAIN, "success")], ""),
                ([(today, "1.3.0-beta.1", "b" * 40, "success")], "")]:
            with self.subTest(made=made):
                self.candidates(*made)
                r = self.run_script(CANDIDATES, "built", "1.3.0-beta.1", self.MAIN)
                self.assertEqual((r.returncode, r.stdout.strip()), (0, want), r.stderr)

    def test_old(self):
        self.candidates(*((self.name(d), "1.3.0", self.MAIN, "success") for d in (0, 14, 15, 40)))
        r = self.run_script(CANDIDATES, "old")
        self.assertEqual(r.stdout.split(), [self.name(15), self.name(40)])

    def test_a_failed_lookup_stops(self):
        self.set_state(releases={}, tags=[], api_fails=["git/matching-refs/heads/"])
        for args in [(), ("old",), ("built", "1.3.0", self.MAIN)]:
            self.assertEqual(self.run_script(CANDIDATES, *args).returncode, 1, args)

    def judge(self, conclusion, jobs=(), attempt=1, **run):
        run = {"path": ".github/workflows/prerelease.yml", "head_branch": self.name(0),
               "head_sha": self.MAIN, "status": "completed", "conclusion": conclusion,
               "run_attempt": attempt, "html_url": "https://example.com/7", **run}
        self.set_state(releases={}, tags=[], run_ids={"7": run}, run_jobs={"7": list(jobs)})
        r = self.run_script(CANDIDATES, "judge", "7")
        state = self.state()
        status = state.get("statuses", {}).get(self.MAIN, [None])[0]
        return r, status, state.get("reruns", [])

    def test_judge_ready(self):
        r, status, reruns = self.judge("success")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(status, {"context": "candidate", "state": "success",
                                  "description": "every job passed",
                                  "target_url": "https://example.com/7"})
        self.assertEqual(reruns, [])

    def test_judge_no_runner_tries_three_times(self):
        # Runs 52496209711 and 52274668070 ended like this.
        for jobs in [[self.GOOD, self.MAC, self.SUMMARY], [self.GOOD, self.MAC]]:
            for attempt in (1, 2, 3):
                _, status, reruns = self.judge("failure", jobs, attempt)
                self.assertEqual((status["state"], reruns), ("pending", ["7"]))
                self.assertIn(f"no runner for aarch64-apple-darwin, trying again ({attempt} of 3)",
                              status["description"])
            _, status, reruns = self.judge("failure", jobs, 4)
            self.assertEqual((status["state"], reruns), ("error", []))

    def test_judge_failed(self):
        for jobs, want in [([self.TEST, self.SUMMARY], "x86_64-pc-windows-msvc"),
                           # A Mac would not help.
                           ([self.TEST, self.MAC, self.SUMMARY], "x86_64-pc-windows-msvc"),
                           ([self.SUMMARY], "CI result"),
                           ([], "the run ended as failure"),
                           ([dict(self.TEST, name=f"job {i} {'x' * 30}") for i in range(9)], "...")]:
            with self.subTest(want=want):
                _, status, reruns = self.judge("failure", jobs)
                self.assertEqual((status["state"], reruns), ("failure", []))
                self.assertIn(want, status["description"])
                self.assertLessEqual(len(status["description"]), 140)

    def test_judge_leaves_a_run_alone_that_goes_again(self):
        r, status, reruns = self.judge(None, status="in_progress")
        self.assertEqual((r.returncode, status, reruns), (0, None, []))

    def test_judge_without_a_run_takes_those_that_are_due(self):
        # (state before, status of its run, the attempt's start, state after).
        # The statuses are from 03:00.
        names = [self.name(d) for d in range(7)]
        cases = [(None, "completed", "02:45", "success"),
                 (None, "in_progress", "02:45", None),
                 (None, None, "", None),
                 ("pending", "completed", "02:45", "success"),
                 # Done, and then started again by hand.
                 ("failure", "completed", "02:45", "failure"),
                 ("failure", "completed", "09:00", "success"),
                 ("success", "completed", "09:00", "success")]
        self.candidates(*((n, "1.3.0", self.MAIN, c[0]) for n, c in zip(names, cases)))
        state = self.state()
        runs, run_ids = [], {}
        for i, (name, (_, status, start, _)) in enumerate(zip(names, cases)):
            sha = state["refs"][name]
            for s in state["statuses"][sha]:
                s["updated_at"] = "2027-01-02T03:00:00Z"
            if status is None:
                continue
            run = {"id": i, "path": ".github/workflows/prerelease.yml", "head_branch": name,
                   "head_sha": sha, "status": status, "conclusion": "success", "run_attempt": 1,
                   "run_started_at": f"2027-01-02T{start}:00Z", "html_url": f"https://example.com/new/{i}"}
            runs.append(run)
            run_ids[str(i)] = run
        self.set_state(**{**state, "workflow_runs": runs, "run_ids": run_ids})
        r = self.run_script(CANDIDATES, "judge")
        self.assertEqual(r.returncode, 0, r.stderr)
        after = self.state()
        got = [next((s for s in after["statuses"][after["refs"][n]] if s["context"] == "candidate"), {})
               for n in names]
        self.assertEqual([s.get("state") for s in got], [c[3] for c in cases])
        self.assertEqual([i for i, s in enumerate(got) if "/new/" in s.get("target_url", "")], [0, 3, 5])
        self.assertIn("no prerelease run yet", r.stdout)
        self.assertIn("run 1 is still going", r.stdout)

    def test_judge_refuses_other_runs(self):
        for run in [{"path": ".github/workflows/ci.yml"}, {"head_branch": "main"},
                    {"head_branch": "release-1.3"}, {"head_branch": "candidate-x"}]:
            with self.subTest(run=run):
                r, status, reruns = self.judge("failure", [self.MAC], **run)
                self.assertEqual((r.returncode, status, reruns), (1, None, []))


class NextVersionTests(FakeGh):
    """next-version.sh, in a directory with a packaging/next-release."""

    def next(self, text, tags=(), **state):
        d = tempfile.mkdtemp(prefix="next-")
        self.addCleanup(remove_tree, d)
        os.mkdir(os.path.join(d, "packaging"))
        if text is not None:
            with open(os.path.join(d, "packaging", "next-release"), "w", encoding="utf-8",
                      newline="\n") as f:
                f.write(text)
        self.set_state(releases={}, tags=list(tags), **state)
        return self.run_script(NEXT_VERSION, cwd=d)

    def test_versions(self):
        for text, tags, want in [
                ("1.3.0-alpha\n", [], "1.3.0-alpha.1"),
                ("1.3.0-beta\n", ["v1.3.0-alpha.4"], "1.3.0-beta.1"),
                # By number, not by name: 10 comes after 9.
                ("1.3.0-beta\n", ["v1.3.0-beta.9", "v1.3.0-beta.10", "v1.3.0-beta.2"],
                 "1.3.0-beta.11"),
                ("1.3.0-beta", ["v1.2.0", "v1.3.0-alpha.7"], "1.3.0-beta.1"),
                ("1.3.0\n", ["v1.3.0-beta.2"], "1.3.0")]:
            with self.subTest(text=text, tags=tags):
                r = self.next(text, tags)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(r.stdout, want + "\n")

    def test_a_version_that_is_out_already(self):
        for text, tags in [("1.3.0\n", ["v1.3.0"]), ("1.3.0-beta\n", ["v1.3.0-beta.2", "v1.3.0"]),
                           ("1.3.0-alpha\n", ["v1.3.0-alpha.1", "v1.3.0-beta.1"])]:
            with self.subTest(text=text):
                r = self.next(text, tags)
                self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
                self.assertIn(f"packaging/next-release says {text.strip()}", r.stderr)
                self.assertEqual(r.stdout, "")

    def test_bad_files(self):
        for text in ["", "1.3.0-beta.1\n", "1.3.1\n", "v1.3.0\n", "1.3.0-rc\n",
                     "1.3.0\n1.4.0\n", "1.3.0;id\n"]:
            with self.subTest(text=text):
                r = self.next(text)
                self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
                self.assertIn("must be one line", r.stderr)
        self.assertIn("There is no packaging/next-release", self.next(None).stderr)

    def test_failed_lookup_stops(self):
        # It must not read as "no beta yet", which would be beta.1 again.
        r = self.next("1.3.0-beta\n", ["v1.3.0-beta.4"], api_fails=["git/matching-refs/tags/"])
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout, "")

    def test_this_repo(self):
        with open(os.path.join(ROOT, "packaging", "next-release"), encoding="utf-8") as f:
            self.assertRegex(f.read(), r"^[0-9]+\.[0-9]+\.0(-alpha|-beta)?\n\Z")


class ReleaseLineTests(FakeGh):
    def line(self, version, tags=()):
        self.set_state(releases={}, tags=list(tags))
        return self.run_script(LINE, version)

    def test_first_alpha(self):
        r = self.line("1.3.0-alpha.1")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.3\nfirst=true\n")
        self.assertNotIn("::warning::", r.stderr)

    def test_first_beta_warns(self):
        r = self.line("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.3\nfirst=true\n")
        self.assertIn("::warning::", r.stderr)
        self.assertIn("not the usual order", r.stderr)

    def test_first_stable_warns(self):
        r = self.line("1.3.0")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("::warning::", r.stderr)
        self.assertIn("not the usual order", r.stderr)

    def test_allowed_steps(self):
        for tags, version in [(["v1.3.0-alpha.1"], "1.3.0-alpha.2"),
                              (["v1.3.0-alpha.2"], "1.3.0-beta.1"),
                              (["v1.3.0-beta.1"], "1.3.0-beta.2"),
                              (["v1.3.0-alpha.2"], "1.3.0"),
                              (["v1.3.0-beta.2"], "1.3.0"),
                              (["v1.3.0"], "1.3.1"),
                              (["v1.3.0", "v1.3.1"], "1.3.2")]:
            with self.subTest(tags=tags, version=version):
                r = self.line(version, tags)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(r.stdout, "line=1.3\nfirst=false\n")
                self.assertNotIn("::warning::", r.stderr)

    def test_refused_steps(self):
        for tags, version, newest in [(["v1.3.0-beta.1"], "1.3.0-alpha.3", "1.3.0-beta.1"),
                                      (["v1.3.0"], "1.3.0-beta.3", "1.3.0"),
                                      (["v1.3.0-beta.2"], "1.3.0-beta.2", "1.3.0-beta.2"),
                                      (["v1.3.0-beta.2"], "1.3.0-beta.1", "1.3.0-beta.2"),
                                      (["v1.3.1"], "1.3.1", "1.3.1")]:
            with self.subTest(tags=tags, version=version):
                r = self.line(version, tags)
                self.assertEqual(r.returncode, 1)
                self.assertIn("::error::", r.stderr)
                self.assertIn(newest, r.stderr)
                self.assertEqual(r.stdout, "")

    def test_prerelease_of_patch_refused(self):
        r = self.line("1.3.1-beta.1", ["v1.3.0"])
        self.assertEqual(r.returncode, 1)
        self.assertIn("Pre-releases are only of X.Y.0", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_line_prefix_is_not_a_match(self):
        r = self.line("1.2.0-alpha.1", ["v1.20.0-beta.1"])
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.2\nfirst=true\n")

    def test_old_tags_count(self):
        r = self.line("0.1.0-alpha.3", ["v0.1.0-alpha.1", "v0.1.0-alpha.2", "v0.1.0-beta.6"])
        self.assertEqual(r.returncode, 1)
        self.assertIn("0.1.0-beta.6", r.stderr)

    def test_failed_lookup_stops(self):
        self.set_state(releases={}, tags=[], api_fails=["git/matching-refs/tags/"])
        r = self.run_script(LINE, "1.3.0-alpha.1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("Could not read", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_bad_version(self):
        for version in ["v1.3.0", "1.3", "1.3.0-rc.1"]:
            r = self.line(version)
            self.assertNotEqual(r.returncode, 0, version)
            self.assertEqual(r.stdout, "", version)


class PrepareCheckTests(FakeGh):
    def setUp(self):
        super().setUp()
        self.env["GITHUB_REF"] = "refs/heads/main"
        self.set_state(releases={"v1.3.0-alpha.1": REL}, tags=["v1.3.0-alpha.1"],
                       branches=["main", "release-1.3"])

    def check(self, version, fixed=None, files=None):
        files = files or version
        d = version_fixture(self, files, files)
        return self.run_script(PREP_CHECK, version, *([fixed] if fixed is not None else []), cwd=d)

    def update_state(self, **kw):
        state = self.state()
        state.update(kw)
        self.set_state(**state)

    def assert_refused(self, r, *messages):
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("::error::", r.stderr)
        for m in messages:
            self.assertIn(m, r.stderr)
        self.assertEqual(r.stdout, "")

    def test_ok(self):
        r = self.check("1.3.0-beta.1")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.3\nbranch=release-1.3\nfixed=\n"
                         "version=1.3.0-beta.1\ncandidate=\n")

    def test_new_line_ok(self):
        # The first release of a line: no branch, no tags yet.
        self.set_state(releases={}, tags=[], branches=["main"])
        r = self.check("1.4.0-alpha.1")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.4\nbranch=release-1.4\nfixed=\n"
                         "version=1.4.0-alpha.1\ncandidate=\n")

    def test_not_on_main(self):
        self.env["GITHUB_REF"] = "refs/heads/release-1.3"
        self.assert_refused(self.check("1.3.0-beta.1"), "--ref main")

    def test_patch_refused(self):
        self.assert_refused(self.check("1.3.1"),
                            "gh workflow run release-gate.yml --ref release-1.3 -f version=1.3.1")

    def test_main_not_bumped(self):
        self.assert_refused(self.check("1.3.0-beta.1", files="1.3.0-alpha.1"),
                            "bump-version.sh 1.3.0-beta.1")

    def test_main_left_the_line(self):
        self.assert_refused(self.check("1.3.0", files="1.4.0-alpha.1"), "--base release-1.3",
                            "--ref release-1.3")

    def test_stable_out_refused(self):
        self.update_state(releases={"v1.3.0": REL}, tags=["v1.3.0"])
        self.assert_refused(self.check("1.3.0-beta.3"), "v1.3.0")

    def test_tag_exists_refused(self):
        self.update_state(releases={"v1.3.0-beta.1": REL}, tags=["v1.3.0-alpha.1", "v1.3.0-beta.1"])
        self.assert_refused(self.check("1.3.0-beta.1"), "v1.3.0-beta.1")

    def test_order_refused(self):
        self.update_state(tags=["v1.3.0-beta.2"])
        self.assert_refused(self.check("1.3.0-alpha.2"), "v1.3.0-beta.2")

    def test_draft_refused(self):
        self.update_state(releases={"v1.3.0-alpha.1": REL,
                                    "v1.3.0-beta.1": dict(REL, isDraft=True)})
        self.assert_refused(self.check("1.3.0-beta.2"), "v1.3.0-beta.1")

    def test_draft_of_other_line_is_fine(self):
        self.update_state(releases={"v1.3.0-alpha.1": REL,
                                    "v1.30.0-beta.1": dict(REL, isDraft=True)})
        self.assertEqual(self.check("1.3.0-beta.1").returncode, 0)

    def test_gate_running_refused(self):
        for status in ["queued", "in_progress", "waiting"]:
            with self.subTest(status=status):
                self.update_state(runs=[{"workflow": "release-gate.yml", "status": "completed"},
                                        {"workflow": "release-gate.yml", "status": status}])
                self.assert_refused(self.check("1.3.0-beta.1"), "release gate")

    def test_finished_gate_is_fine(self):
        self.update_state(runs=[{"workflow": "release-gate.yml", "status": "completed"},
                                {"workflow": "site.yml", "status": "in_progress"}])
        self.assertEqual(self.check("1.3.0-beta.1").returncode, 0)

    def test_failed_lookup_stops(self):
        for path in ["git/matching-refs/tags/", "releases"]:
            with self.subTest(path=path):
                self.update_state(api_fails=[path])
                self.assert_refused(self.check("1.3.0-beta.1"), "Could not read")

    def test_failed_fixed_branch_lookup_stops(self):
        self.update_state(branches=["main", "release-1.3", "fix-1.3"],
                          api_fails=["git/matching-refs/heads/"])
        self.assert_refused(self.check("1.3.0-beta.1", "fix-1.3"), "Could not read")

    def test_fixed_branch_name_refused(self):
        for fixed in ["release-1.3-fix", "release-1.3", "pinned/x", "main", "-x", "a b", "a;b"]:
            with self.subTest(fixed=fixed):
                self.update_state(calls=[])
                self.assert_refused(self.check("1.3.0-beta.1", fixed))
                self.assertEqual(self.state()["calls"], [])

    def test_fixed_branch_missing(self):
        self.assert_refused(self.check("1.3.0-beta.1", "fix-1.3"), "fix-1.3")

    def test_fixed_branch_ok(self):
        self.update_state(branches=["main", "release-1.3", "fix-1.3"])
        r = self.check("1.3.0-beta.1", "fix-1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "line=1.3\nbranch=release-1.3\nfixed=fix-1.3\n"
                         "version=1.3.0-beta.1\ncandidate=\n")

    def test_empty_fixed_branch_is_none(self):
        r = self.check("1.3.0-beta.1", "")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("fixed=\n", r.stdout)

    CANDIDATE = "candidate-1.3-20261231"

    def candidate(self, name=CANDIDATE, version="1.3.0-beta.1", state="success", **kw):
        """Runs the check for the candidate name. main has moved on, and holds
        a dev version, as it does between releases."""
        sha = "c" * 40
        status = {"context": "candidate", "state": state, "description": "why",
                  "target_url": "https://example.com/1"}
        self.update_state(**{
            "branches": ["main", "release-1.3", name], "refs": {"main": "a" * 40,
                                                                "release-1.3": "b" * 40, name: sha},
            "commits": {sha: {"commit": {"message": f"Release v{version}"},
                              "parents": [{"sha": "d" * 40}]}},
            "statuses": {sha: [status] if state else []}, **kw})
        d = version_fixture(self, "1.3.0-alpha.1.dev", "1.3.0-alpha.1.dev")
        return self.run_script(PREP_CHECK, "--candidate", name, cwd=d)

    def test_candidate_ok(self):
        for name in [self.CANDIDATE, self.CANDIDATE + "-2"]:
            r = self.candidate(name)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout, "line=1.3\nbranch=release-1.3\nfixed=\n"
                             f"version=1.3.0-beta.1\ncandidate={'c' * 40}\n")

    def test_candidate_not_on_main(self):
        self.env["GITHUB_REF"] = "refs/heads/candidate-1.3-20261231"
        self.assert_refused(self.candidate(), "--ref main", "candidate=candidate-1.3-20261231")

    def test_candidate_not_ready(self):
        for state, says in [("failure", "failed"), ("error", "incomplete"), ("pending", "running"),
                            (None, "running")]:
            with self.subTest(state=state):
                self.assert_refused(self.candidate(state=state), f"is not ready but {says}")

    def test_candidate_name_refused(self):
        for name in ["main", "release-1.3", "candidate-notes", "candidate-1.3-2026;id", ""]:
            with self.subTest(name=name):
                self.assert_refused(self.candidate(name), "is no release candidate")

    def test_candidate_gone(self):
        self.assert_refused(self.candidate(branches=["main"]), "There is no release candidate")

    def test_candidate_of_another_line(self):
        self.assert_refused(self.candidate(version="1.4.0-alpha.1"), "not of its line")

    def test_candidate_of_a_patch(self):
        self.assert_refused(self.candidate(version="1.3.1"), "is a patch")

    def test_candidate_released_already(self):
        for version, tag in [("1.3.0-beta.1", "v1.3.0-beta.1"), ("1.3.0-beta.1", "v1.3.0")]:
            with self.subTest(tag=tag):
                self.assert_refused(self.candidate(version=version, tags=[tag]),
                                    f"{tag} is released already")

    def test_candidate_out_of_order(self):
        self.assert_refused(self.candidate(tags=["v1.3.0-beta.2"]), "v1.3.0-beta.2")

    def test_candidate_while_a_release_is_under_way(self):
        self.assert_refused(
            self.candidate(releases={"v1.3.0-beta.1": dict(REL, isDraft=True)}), "is waiting")

    def test_candidate_failed_lookup_stops(self):
        for path in ["git/matching-refs/heads/", "git/matching-refs/tags/", "commits/"]:
            with self.subTest(path=path):
                self.assert_refused(self.candidate(api_fails=[path]), "Could not read")


class PrepareBranchTests(unittest.TestCase):
    """prepare-branch.sh in a clone of a local bare repository."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="prep-")
        self.addCleanup(remove_tree, self.tmp)
        self.env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.com",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.com",
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.origin = os.path.join(self.tmp, "origin.git")
        self.git(self.tmp, "init", "-q", "--bare", "-b", "main", self.origin)
        self.dev = os.path.join(self.tmp, "dev")
        self.git(self.tmp, "clone", "-q", self.origin, self.dev)
        self.git(self.dev, "switch", "-q", "-c", "main")
        self.commit("f.txt", "one\ntwo\nthree\n", "start")
        self.git(self.dev, "push", "-q", "origin", "main")

    def git(self, cwd, *args):
        r = run_program(["git", *args], cwd=cwd, env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout.strip()

    def commit(self, path, text, subject):
        with open(os.path.join(self.dev, path), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        self.git(self.dev, "add", path)
        self.git(self.dev, "commit", "-q", "-m", subject)
        return self.git(self.dev, "rev-parse", "HEAD")

    def on(self, branch, start=None):
        if start:
            self.git(self.dev, "switch", "-q", "-C", branch, start)
        else:
            self.git(self.dev, "switch", "-q", branch)

    def push(self, *refs):
        self.git(self.dev, "push", "-q", "-f", "origin", *refs)

    def remote(self, branch):
        r = run_program(["git", "rev-parse", "--verify", "-q", f"refs/heads/{branch}"],
                           cwd=self.origin, env=self.env, capture_output=True, text=True)
        return r.stdout.strip() or None

    def prepare(self, *args, hook=None, main=None):
        """Runs the script; main is the commit the checks saw (default: main now)."""
        work = os.path.join(self.tmp, "work")
        remove_tree(work)
        self.git(self.tmp, "clone", "-q", self.origin, work)
        if hook:
            path = os.path.join(work, ".git", "hooks", "pre-push")
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(hook)
            os.chmod(path, 0o755)
        if main is None:
            main = self.remote("main")
        line, *rest = args
        return run_program([PREP_BRANCH, line, main, *rest], cwd=work, env=self.env,
                              capture_output=True, text=True)

    def own_commit(self):
        """release-1.3 at the first main commit plus one commit of its own."""
        self.on("release-1.3", "main")
        sha = self.commit("fix.txt", "fix\n", "A fix only for 1.3")
        self.push("release-1.3")
        self.on("main")
        return sha

    def test_creates_branch(self):
        r = self.prepare("1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote("release-1.3"), self.remote("main"))
        self.assertIn("created release-1.3", r.stdout)

    def test_fast_forward(self):
        self.push("main:release-1.3")
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        r = self.prepare("1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote("release-1.3"), self.remote("main"))

    def test_rebase_keeps_own_commit(self):
        self.own_commit()
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        r = self.prepare("1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        tip = self.remote("release-1.3")
        self.assertEqual(self.git(self.origin, "rev-parse", tip + "^"), self.remote("main"))
        self.assertEqual(self.git(self.origin, "log", "-1", "--format=%s", tip), "A fix only for 1.3")
        self.assertEqual(self.git(self.origin, "show", tip + ":fix.txt"), "fix")
        self.assertEqual(self.git(self.origin, "log", "-1", "--format=%cn", tip), "irsync release bot")
        self.assertIn("rebased release-1.3", r.stdout)

    def test_rebase_drops_commit_main_has(self):
        sha = self.own_commit()
        self.git(self.dev, "cherry-pick", sha)
        self.push("main")
        r = self.prepare("1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote("release-1.3"), self.remote("main"))

    def conflict(self):
        self.on("release-1.3", "main")
        self.commit("f.txt", "one\nTWO on 1.3\nthree\n", "Change two for 1.3")
        self.push("release-1.3")
        self.on("main")
        self.commit("f.txt", "one\nTWO on main\nthree\n", "Change two on main")
        self.push("main")

    def test_conflict_changes_nothing(self):
        self.conflict()
        before = self.remote("release-1.3")
        r = self.prepare("1.3")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)
        self.assertIn("f.txt", r.stderr)
        self.assertIn("fixed-branch=", r.stderr)

    def test_lease_protects(self):
        self.own_commit()
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        # Someone pushes to release-1.3 while the script is about to push.
        other = os.path.join(self.tmp, "other")
        # Forward slashes: the hook is sh, which reads a backslash as an escape.
        origin, other = (p.replace(os.sep, "/") for p in (self.origin, other))
        hook = (f"#!/bin/sh\nset -e\nrm -f \"$0\"\n"
                f"git clone -q '{origin}' '{other}'\ncd '{other}'\n"
                "git switch -q release-1.3\n"
                "git -c user.name=o -c user.email=o@example.com commit -q --allow-empty -m late\n"
                "git push -q origin release-1.3\n")
        r = self.prepare("1.3", hook=hook)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(self.git(self.origin, "log", "-1", "--format=%s", "release-1.3"), "late")

    def fixed(self, base, subjects_and_texts, name="fix-1.3"):
        self.on(name, base)
        for subject, text in subjects_and_texts:
            self.commit("f.txt", text, subject)
        self.push(name)
        self.on("main")

    def test_fixed_branch_ok(self):
        self.conflict()
        self.fixed("main", [("Change two for 1.3", "one\nTWO on both\nthree\n")])
        tip = self.remote("fix-1.3")
        r = self.prepare("1.3", "fix-1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote("release-1.3"), tip)
        self.assertIsNone(self.remote("fix-1.3"))

    def test_fixed_branch_adds_commit_refused(self):
        self.conflict()
        before = self.remote("release-1.3")
        self.fixed("main", [("Change two for 1.3", "one\nTWO on both\nthree\n"),
                            ("Something new", "one\nTWO\nthree\n")])
        r = self.prepare("1.3", "fix-1.3")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)
        self.assertIsNotNone(self.remote("fix-1.3"))

    def test_fixed_branch_not_on_main_refused(self):
        self.conflict()
        before = self.remote("release-1.3")
        self.fixed("main~1", [("Change two for 1.3", "one\nTWO on both\nthree\n")])
        r = self.prepare("1.3", "fix-1.3")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)

    def test_fixed_branch_with_merge_refused(self):
        self.conflict()
        before = self.remote("release-1.3")
        self.on("side", "main")
        self.commit("s.txt", "s\n", "Change two for 1.3")
        self.on("fix-1.3", "main")
        self.git(self.dev, "merge", "-q", "--no-ff", "-m", "merge", "side")
        self.push("fix-1.3")
        r = self.prepare("1.3", "fix-1.3")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)

    def test_main_moved_since_the_check(self):
        self.own_commit()
        checked = self.remote("main")
        before = self.remote("release-1.3")
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        r = self.prepare("1.3", main=checked)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("main moved", r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)

    def make_candidate(self, base="main", name="candidate-1.3-20261231", version="1.3.0-beta.1"):
        """A candidate on GitHub: one commit on top of base."""
        self.on(name, base)
        sha = self.commit("version", version + "\n" + name + "\n", f"Release v{version}")
        self.push(name)
        self.on("main")
        return sha

    def promote(self, sha, line="1.3"):
        return self.prepare("--candidate", sha, main=line)

    def assert_moved(self, sha):
        r = self.promote(sha)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.remote("release-1.3"), sha)
        return r

    def assert_stays(self, sha, *messages):
        before = self.remote("release-1.3")
        r = self.promote(sha)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        for m in messages:
            self.assertIn(m, r.stderr)
        self.assertEqual(self.remote("release-1.3"), before)

    def test_candidate_creates_the_branch(self):
        self.assertIn("created release-1.3", self.assert_moved(self.make_candidate()).stdout)

    def test_candidate_after_candidate(self):
        # Each release leaves its own commit on the branch, and its tag on that.
        first = self.make_candidate()
        self.assert_moved(first)
        self.git(self.dev, "tag", "v1.3.0-beta.1", first)
        self.push("v1.3.0-beta.1")
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        second = self.make_candidate(name="candidate-1.3-20270101", version="1.3.0-beta.2")
        # main may move on after the candidate was made.
        self.commit("g.txt", "h\n", "main moves on again")
        self.push("main")
        self.assertIn("moved release-1.3", self.assert_moved(second).stdout)
        # A second time changes nothing.
        self.assertIn("already", self.assert_moved(second).stdout)

    def test_candidate_lacks_a_fix(self):
        self.own_commit()
        self.assert_stays(self.make_candidate(), "A fix only for 1.3", "git cherry-pick -x")

    def test_candidate_has_the_fix(self):
        fix = self.own_commit()
        self.git(self.dev, "cherry-pick", fix)
        self.push("main")
        self.assert_moved(self.make_candidate())

    def test_candidate_has_the_fix_in_another_form(self):
        # A conflict made the two differ; -x in either message links them.
        for where, day in [("main", "20270101"), ("release-1.3", "20270102")]:
            with self.subTest(names_the_other=where):
                if self.remote("release-1.3"):
                    self.git(self.dev, "push", "-q", "origin", "--delete", "release-1.3")
                on_main, on_line = f"{where}-a\n", f"{where}-b\n"
                start = self.git(self.dev, "rev-parse", "main")
                if where == "main":
                    self.on("release-1.3", start)
                    fix = self.commit("x.txt", on_line, "The fix")
                    self.on("main")
                    self.commit("x.txt", on_main, f"The fix\n\n(cherry picked from commit {fix})")
                else:
                    fix = self.commit("x.txt", on_main, "The fix")
                    self.on("release-1.3", start)
                    self.commit("x.txt", on_line, f"The fix\n\n(cherry picked from commit {fix})")
                    self.on("main")
                self.push("main", "release-1.3")
                self.assert_moved(self.make_candidate(name=f"candidate-1.3-{day}"))

    def test_back_to_an_older_candidate(self):
        older = self.make_candidate()
        self.commit("g.txt", "g\n", "main moves on")
        self.push("main")
        newer = self.make_candidate(name="candidate-1.3-20270101")
        self.assert_moved(newer)
        self.assert_moved(older)
        # But never behind what is released.
        self.assert_moved(newer)
        self.git(self.dev, "tag", "v1.3.0-beta.1", newer)
        self.push("v1.3.0-beta.1")
        self.assert_stays(older, "main moves on")

    def test_candidate_must_be_a_candidate(self):
        self.push("main:release-1.3")
        main = self.remote("main")
        gone = self.make_candidate()
        self.git(self.dev, "push", "-q", "origin", "--delete", "candidate-1.3-20261231")
        other = self.make_candidate(name="candidate-1.4-20261231")
        self.on("side", "main")
        self.commit("s.txt", "s\n", "not on main")
        two = self.make_candidate(base="side", name="candidate-1.3-20270102")
        for sha, message in [(main, "No branch candidate-1.3-"), (gone, "No branch candidate-1.3-"),
                             (other, "No branch candidate-1.3-"),
                             (two, "not one commit on top of main"), ("nonsense", "full commit")]:
            with self.subTest(message=message, sha=sha):
                self.assert_stays(sha, message)

    def test_bad_main_sha(self):
        r = self.prepare("1.3", main="nonsense")
        self.assertNotEqual(r.returncode, 0)
        self.assertIsNone(self.remote("release-1.3"))

    def test_bad_arguments(self):
        for args in [("1.3.0",), ("x",), ("1.3", "pinned/x"), ("1.3", "main")]:
            with self.subTest(args=args):
                self.assertNotEqual(self.prepare(*args).returncode, 0)


class PrepareBusyTests(FakeGh):
    """prepare-busy.sh: is a release of the line under way?"""

    def setUp(self):
        super().setUp()
        self.set_state(releases={"v1.3.0-alpha.1": REL}, tags=["v1.3.0-alpha.1"],
                       branches=["main", "release-1.3"])

    def busy(self, **kw):
        state = self.state()
        state.update(kw)
        self.set_state(**state)
        return self.run_script(PREP_BUSY, "1.3")

    def test_idle(self):
        r = self.busy()
        self.assertEqual((r.returncode, r.stdout), (0, ""), r.stderr)

    def test_draft(self):
        r = self.busy(releases={"v1.3.0-beta.1": dict(REL, isDraft=True)})
        self.assertEqual(r.returncode, 1)
        self.assertIn("v1.3.0-beta.1", r.stderr)

    def test_draft_of_other_line(self):
        self.assertEqual(self.busy(releases={"v1.30.0-beta.1": dict(REL, isDraft=True)}).returncode, 0)

    def test_gate_running(self):
        r = self.busy(runs=[{"workflow": "release-gate.yml", "status": "in_progress"}])
        self.assertEqual(r.returncode, 1)
        self.assertIn("release gate", r.stderr)

    def test_failed_lookup_stops(self):
        r = self.busy(api_fails=["releases"])
        self.assertEqual(r.returncode, 1)
        self.assertIn("Could not read", r.stderr)

    def test_bad_line(self):
        self.assertNotEqual(self.run_script(PREP_BUSY, "1.3.0").returncode, 0)


class StartCheckTests(FakeGh):
    def setUp(self):
        super().setUp()
        # On a runner GITHUB_REF is always set; here only where a test sets it.
        self.env.pop("GITHUB_REF", None)
        self.set_state(releases={}, tags=[], branches=["main", "release-1.3"])

    def start(self, version, ref=None, files=None, changelog=None):
        files = files or version
        d = version_fixture(self, files, files, changelog)
        if ref:
            self.env["GITHUB_REF"] = ref
        return self.run_script(START, version, cwd=d)

    def test_documentation_that_installs_another_version(self):
        d = version_fixture(self, "1.3.0-beta.1", "1.3.0-beta.1")
        with open(os.path.join(d, "README.md"), "w", encoding="utf-8", newline="\n") as f:
            f.write("cargo install irsync@1.2.0\n")
        r = self.run_script(START, "1.3.0-beta.1", cwd=d)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("README.md:1: irsync@1.2.0 should name 1.3.0-beta.1", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_prerelease_from_release_branch(self):
        r = self.start("1.3.0-beta.1", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "tag=v1.3.0-beta.1\nprerelease=true\nbranch=release-1.3\n")

    def test_minor_from_release_branch(self):
        self.set_state(releases={"v1.3.0-beta.2": REL}, tags=["v1.3.0-beta.2"],
                       branches=["main", "release-1.3"])
        r = self.start("1.3.0", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "tag=v1.3.0\nprerelease=false\nbranch=release-1.3\n")
        self.assertNotIn("::warning::", r.stderr)

    def test_patch_from_release_branch(self):
        self.set_state(releases={"v1.2.0": REL}, tags=["v1.2.0"], branches=["main", "release-1.2"])
        r = self.start("1.2.1", "refs/heads/release-1.2")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "tag=v1.2.1\nprerelease=false\nbranch=release-1.2\n")

    def test_wrong_branch(self):
        self.set_state(releases={}, tags=[], branches=["main", "release-1.2", "release-1.3"])
        for version, ref, want in [("1.2.1", "refs/heads/main", "--ref release-1.2"),
                                   ("1.3.0-beta.1", "refs/heads/main", "--ref release-1.3"),
                                   ("1.3.0-beta.1", "refs/heads/release-1.2", "--ref release-1.3"),
                                   ("1.3.0", "refs/tags/v1.3.0", "--ref release-1.3")]:
            r = self.start(version, ref)
            self.assertEqual(r.returncode, 1, version)
            self.assertIn(f"gh workflow run release-gate.yml {want} -f version={version}", r.stderr)

    def test_branch_missing_points_to_prepare(self):
        self.set_state(releases={}, tags=[], branches=["main"])
        r = self.start("1.3.0-beta.1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("gh workflow run release-prepare.yml --ref main -f version=1.3.0-beta.1",
                      r.stderr)

    def test_order_refused(self):
        self.set_state(releases={"v1.3.0": REL}, tags=["v1.3.0"], branches=["main", "release-1.3"])
        r = self.start("1.3.0-beta.3", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("v1.3.0", r.stderr)
        self.assertNotIn("tag=", r.stdout)

    def test_first_beta_warns(self):
        r = self.start("1.3.0-beta.1", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("::warning::", r.stderr)

    def test_tag_exists_points_to_distribute(self):
        self.set_state(releases={"v1.3.0": REL}, tags=["v1.3.0"], branches=["main", "release-1.3"])
        r = self.start("1.3.0", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("gh workflow run release-distribute.yml --ref v1.3.0 -f tag=v1.3.0", r.stderr)

    def test_failed_lookup_stops(self):
        # A failed gh call must not read as "the tag (or branch) is not there".
        for path in ["git/matching-refs/tags/", "git/matching-refs/heads/"]:
            with self.subTest(path=path):
                self.set_state(releases={}, tags=[], branches=["main", "release-1.3"],
                               api_fails=[path])
                r = self.start("1.3.0", "refs/heads/release-1.3")
                self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
                self.assertIn(f"Could not read repos/irsync-dev/irsync/{path}", r.stderr)
                self.assertNotIn("tag=", r.stdout)

    def test_tag_pushed_by_hand(self):
        self.set_state(releases={}, tags=["v1.3.0"], branches=["main", "release-1.3"])
        r = self.start("1.3.0", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("pushed by hand", r.stderr)

    def test_stray_tag_blocks(self):
        self.set_state(releases={}, tags=["v1.2.9"], branches=["main", "release-1.3"])
        r = self.start("1.3.0", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("v1.2.9", r.stderr)

    def test_patch_without_branch(self):
        self.set_state(releases={}, tags=[], branches=["main"])
        r = self.start("1.2.1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("release-1.2", r.stderr)

    def test_branch_prefix_is_not_a_match(self):
        # release-1.20 must not count as release-1.2
        self.set_state(releases={}, tags=[], branches=["main", "release-1.20"])
        self.assertEqual(self.start("1.2.1").returncode, 1)

    def test_files_disagree(self):
        r = self.start("1.3.0", "refs/heads/release-1.3", files="1.2.0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("Cargo.toml has version 1.2.0", r.stderr)

    def test_leading_v(self):
        r = self.start("v1.3.0", "refs/heads/release-1.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("without the v", r.stderr)

    def test_no_release_notes(self):
        # Notes for another version do not count.
        r = self.start("1.3.0", "refs/heads/release-1.3",
                       changelog="# Changelog\n\n## v1.3.0-beta.1\n\nOlder.\n")
        self.assertEqual(r.returncode, 1)
        self.assertIn("CHANGELOG.md has no section '## v1.3.0'", r.stderr)
        self.assertNotIn("tag=", r.stdout)


class ChangelogTests(unittest.TestCase):

    """changelog-section.sh, in a directory holding only a CHANGELOG.md."""

    def section(self, version, text):
        d = tempfile.mkdtemp(prefix="notes-")
        self.addCleanup(remove_tree, d)
        if text is not None:
            with open(os.path.join(d, "CHANGELOG.md"), "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
        return run_program([CHANGELOG, version], cwd=d, capture_output=True, text=True)

    def refused(self, version, text, message):
        r = self.section(version, text)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(message, r.stderr)
        self.assertEqual(r.stdout, "")

    def test_prints_the_section(self):
        text = ("# Changelog\n\nIntro.\n\n## v1.3.0\n\nNew things.\n\n### Upgrading\n\n- one\n"
                "\n## v1.3.0-beta.1\n\nOlder.\n")
        r = self.section("1.3.0", text)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), "New things.\n\n### Upgrading\n\n- one")
        r = self.section("1.3.0-beta.1", text)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), "Older.")

    def test_no_file(self):
        self.refused("1.3.0", None, "There is no CHANGELOG.md")

    def test_no_section(self):
        self.refused("1.3.0", "# Changelog\n\n## v1.2.0\n\nOld.\n", "has no section '## v1.3.0'")

    def test_longer_version_is_not_a_match(self):
        # The heading must be the whole line: v1.3.0 is not v1.3.0-beta.1.
        self.refused("1.3.0", "## v1.3.0-beta.1\n\nText.\n", "has no section '## v1.3.0'")
        self.refused("1.3.0", "## 1.3.0\n\nText.\n", "has no section '## v1.3.0'")

    def test_empty_section(self):
        self.refused("1.3.0", "## v1.3.0\n\n   \n## v1.2.0\n\nOld.\n", "is empty")
        self.refused("1.3.0", "## v1.3.0\n", "is empty")

    def test_heading_twice(self):
        self.refused("1.3.0", "## v1.3.0\n\nA.\n\n## v1.3.0\n\nB.\n", "2 times")


class InstallVersionsTests(unittest.TestCase):
    """install-versions.sh, in a directory with a Cargo.toml and documentation."""

    def docs(self, version="1.3.0-beta.2", **files):
        """A directory at `version`, whose files are the given texts:
        readme, crate, book and contributing."""
        d = self.dir = version_fixture(self, version, version)
        paths = {"readme": "README.md", "crate": "crates/irsync/README.md",
                 "book": "book/src/how-to/install.md",
                 "contributing": "book/src/contributing/releasing.md"}
        os.remove(os.path.join(d, "README.md"))
        for name, text in files.items():
            path = os.path.join(d, paths[name])
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(text)

    def tool(self, *args):
        return run_program([INSTALL_VERSIONS, *args], cwd=self.dir, capture_output=True, text=True)

    def passes(self, *args):
        r = self.tool(*args)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def refused(self, message, *args):
        r = self.tool(*args)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(message, r.stderr)

    def test_an_old_version_is_refused_everywhere(self):
        good = "cargo install irsync@1.3.0-beta.2 fileset@1.3.0-beta.2\n"
        for name, path in [("readme", "README.md"), ("crate", "crates/irsync/README.md"),
                           ("book", "book/src/how-to/install.md")]:
            for old in ["cargo install fileset@1.3.0-beta.1", "`irsync@1.2.0`.",
                        "cosign verify ghcr.io/irsync-dev/irsync:1.3.0-beta.1 "]:
                with self.subTest(name, old=old):
                    self.docs(**{name: good + old + "\n"})
                    self.refused(f"{path}:2: ", "check", "1.3.0-beta.2")

    def test_beta_12_is_not_beta_1(self):
        self.docs(readme="cargo install irsync@1.3.0-beta.12\n")
        self.passes("check", "1.3.0-beta.12")
        self.refused("should name 1.3.0-beta.1", "check", "1.3.0-beta.1")

    def test_versions_that_install_nothing_are_left_alone(self):
        self.docs(readme="cargo install irsync@1.3.0-beta.2\nFrom v1.0.0 on. uv@0.1.0\n"
                         "ghcr.io/irsync-dev/irsync:beta\n",
                  contributing="cargo info irsync@1.2.3\n")
        self.passes("check", "1.3.0-beta.2")

    def test_no_version_at_all_is_refused(self):
        self.docs(readme="Install it.\n", contributing="irsync@1.3.0\n")
        self.refused("No place in the documentation", "check", "1.3.0")

    def test_set_then_check(self):
        crlf = "a\r\n`ghcr.io/irsync-dev/irsync:1.2.0`\r\n"
        self.docs(readme="irsync@1.2.0 fileset@1.1.0-beta.1, uv@0.1.0\n", book=crlf,
                  crate="irsync@1.3.0\n", contributing="irsync@1.2.3\n")
        r = self.tool("set", "1.3.0")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.split(), ["README.md", "book/src/how-to/install.md"])
        with open(os.path.join(self.dir, "README.md"), encoding="utf-8") as f:
            self.assertEqual(f.read(), "irsync@1.3.0 fileset@1.3.0, uv@0.1.0\n")
        with open(os.path.join(self.dir, "book/src/how-to/install.md"), encoding="utf-8",
                  newline="") as f:
            self.assertEqual(f.read(), crlf.replace("1.2.0", "1.3.0"))
        self.passes("check", "1.3.0")

    def test_a_release_spoken_of_as_still_to_come(self):
        for text in ["Until v1.3.0 is out, add `--beta`", "Until\nv1.3.0 is out",
                     "Until irsync 1.3.0 is out", "Until the first stable release,\nv1.3.0, is out",
                     "Drop it once v1.3.0 is out", "The first one will be v1.3.0."]:
            with self.subTest(text):
                self.docs(readme=f"irsync@1.3.0-beta.2\n{text}\n")
                self.passes("check", "1.3.0-beta.2")
                self.passes("set", "1.3.0")
                self.refused("README.md:2: ", "check", "1.3.0")
                self.passes("set", "1.4.0-beta.1")
                self.refused("README.md:2: ", "check", "1.4.0-beta.1")

    def test_current(self):
        # Between releases main holds a dev version (ADR-0047), and the
        # documentation goes on naming the release before it.
        for holds, names in [("1.3.0-beta.2", "1.3.0-beta.2"), ("1.3.0", "1.3.0"),
                             ("1.3.0-beta.2.dev", "1.3.0-beta.2"), ("1.3.1-dev", "1.3.0")]:
            with self.subTest(holds):
                self.docs(holds, readme=f"irsync@{names}\n")
                self.passes("check", "--current")
                self.docs(holds, readme="irsync@1.2.9\n")
                self.refused(f"should name {names}", "check", "--current")

    def test_wrong_arguments(self):
        self.docs(readme="irsync@1.3.0\n")
        for args in [[], ["check"], ["get", "1.3.0"], ["set", "1.3.0", "x"]]:
            self.assertEqual(self.tool(*args).returncode, 2, args)
        self.refused("not a release tag", "set", "1.3.0-rc.1")
        self.refused("not a release tag", "set", "--current")

    def test_this_repo(self):
        r = run_program([INSTALL_VERSIONS, "check", "--current"], cwd=ROOT, capture_output=True,
                        text=True)
        self.assertEqual(r.returncode, 0, r.stderr)


CODE_CHANGED = os.path.join(SCRIPTS, "code-changed.sh")
CI_RESULT = os.path.join(SCRIPTS, "ci-result.sh")


class DedicatedRunnersTests(unittest.TestCase):
    """dedicated-runners.sh: may this run use the dedicated runners
    (ADR-0066-dedicated-runners)? Only if a core maintainer is behind all
    of it."""

    LARGE = ["self-hosted", "zrh", "debian-13", "amd64", "large"]
    SMALL = ["self-hosted", "zrh", "debian-13", "amd64", "small"]
    FREEBSD = ["self-hosted", "zrh", "freebsd-14", "amd64", "large"]
    ARM64 = ["self-hosted", "zrh", "debian-13", "arm64", "large"]
    MACOS = ["self-hosted", "zrh", "macosx-26", "arm64", "large"]
    FREEBSD_ARM64 = ["self-hosted", "zrh", "freebsd-14", "arm64", "large"]
    WINDOWS_ARM64 = ["self-hosted", "zrh", "windows-11", "arm64", "large"]
    REPO = "owner/repo"

    def pull_request(self, author="core", head="owner/repo"):
        return {"pull_request": {"user": {"login": author},
                                 "head": {"repo": {"full_name": head}}}}

    def run_rule(self, event_name="push", event=None, actor="core", triggering="core",
                 users="core, other", switch=None, not_dedicated="", event_text=None,
                 repo="Owner/Repo"):
        """(the output as a dict, stderr)."""
        folder = tempfile.mkdtemp(prefix="event-")
        self.addCleanup(remove_tree, folder)
        path = os.path.join(folder, "event.json")
        if event_text is not None or event is not None:
            with open(path, "w", encoding="utf-8") as f:
                f.write(event_text if event_text is not None else json.dumps(event))
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("GITHUB_", "DEDICATED_", "NOT_DEDICATED"))}
        env.update(GITHUB_EVENT_NAME=event_name, GITHUB_EVENT_PATH=path,
                   GITHUB_ACTOR=actor, GITHUB_TRIGGERING_ACTOR=triggering,
                   GITHUB_REPOSITORY=repo, NOT_DEDICATED=not_dedicated)
        if users is not None:
            env["DEDICATED_RUNNER_USERS"] = users
        if switch is not None:
            env["DEDICATED_RUNNERS"] = switch
        r = run_program([DEDICATED], env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = r.stdout.splitlines()
        self.assertEqual([line.split("=", 1)[0] for line in lines],
                         ["dedicated", "large", "small", "freebsd", "arm64", "macos",
                          "freebsd_arm64", "windows_arm64"])
        return dict(line.split("=", 1) for line in lines), r.stderr

    def dedicated(self, *args, **kw):
        out, _ = self.run_rule(*args, **kw)
        self.assertIn(out["dedicated"], ("true", "false"))
        return out["dedicated"] == "true"

    def test_push_by_a_core_maintainer(self):
        out, _ = self.run_rule(event={})
        self.assertEqual(out["dedicated"], "true")
        self.assertEqual(json.loads(out["large"]), self.LARGE)
        self.assertEqual(json.loads(out["small"]), self.SMALL)
        self.assertEqual(json.loads(out["freebsd"]), self.FREEBSD)
        self.assertEqual(json.loads(out["arm64"]), self.ARM64)
        self.assertEqual(json.loads(out["macos"]), self.MACOS)
        self.assertEqual(json.loads(out["freebsd_arm64"]), self.FREEBSD_ARM64)
        self.assertEqual(json.loads(out["windows_arm64"]), self.WINDOWS_ARM64)

    def test_no_label_of_githubs_own(self):
        # macos-26 is GitHub's own Mac: with it, a job could land on either.
        # windows-11-arm is GitHub's own Windows on ARM64.
        out, _ = self.run_rule(event={})
        for name in ("large", "small", "freebsd", "arm64", "macos", "freebsd_arm64",
                     "windows_arm64"):
            labels = json.loads(out[name])
            self.assertEqual(labels[0], "self-hosted", name)
            self.assertNotIn("macos-26", labels, name)
            self.assertNotIn("windows-11-arm", labels, name)

    def test_labels_also_when_not_dedicated(self):
        # Each job falls back to its own GitHub runner; the labels never change.
        out, _ = self.run_rule(event={}, actor="x")
        self.assertEqual(out["dedicated"], "false")
        self.assertEqual(json.loads(out["large"]), self.LARGE)

    def test_own_pull_request(self):
        self.assertTrue(self.dedicated("pull_request", self.pull_request()))

    def test_outsiders_pull_request_started_by_a_core_maintainer(self):
        self.assertFalse(self.dedicated("pull_request", self.pull_request(author="x")))

    def test_pull_request_from_a_fork(self):
        self.assertFalse(self.dedicated("pull_request", self.pull_request(head="core/repo")))

    def test_somebody_else_behind_the_run(self):
        self.assertFalse(self.dedicated(event={}, triggering="x"))
        self.assertFalse(self.dedicated(event={}, actor="x"))
        self.assertFalse(self.dedicated("pull_request", self.pull_request(), triggering="x"))

    def test_the_list(self):
        self.assertTrue(self.dedicated(event={}, actor="CORE", triggering="Core",
                                       users=" Other ,,core "))
        self.assertTrue(self.dedicated(event={}, users="other core"))
        self.assertFalse(self.dedicated(event={}, users="cor"))
        self.assertFalse(self.dedicated(event={}, users="corex"))
        self.assertFalse(self.dedicated(event={}, users=""))
        self.assertFalse(self.dedicated(event={}, users=None))

    def test_the_switch(self):
        self.assertFalse(self.dedicated(event={}, switch=" OFF "))
        self.assertTrue(self.dedicated(event={}, switch="on"))
        self.assertTrue(self.dedicated(event={}, switch=""))

    def test_prerelease_runs_stay_on_github(self):
        self.assertFalse(self.dedicated(event={}, not_dedicated="1"))

    def test_started_by_hand(self):
        self.assertTrue(self.dedicated("workflow_dispatch", {}))

    def test_other_events_stay_on_github(self):
        for name in ("schedule", "workflow_run", "merge_group", "pull_request_target",
                     "issue_comment", "workflow_call", "", "PUSH"):
            self.assertFalse(self.dedicated(name, self.pull_request()), name)

    def test_an_unreadable_event_stays_on_github(self):
        self.assertFalse(self.dedicated("pull_request"))  # no file
        for text in ("<html>", "[]", '{"pull_request": []}',
                     '{"pull_request": {"user": null, "head": {"repo": {"full_name": "owner/repo"}}}}',
                     '{"pull_request": {"user": {"login": "core"}, "head": {"repo": null}}}'):
            self.assertFalse(self.dedicated("pull_request", event_text=text), text)

    def test_no_says_why(self):
        _, err = self.run_rule(event={}, actor="x")
        self.assertTrue(err.startswith("dedicated runners: no ("), err)
        _, err = self.run_rule(event={})
        self.assertEqual(err, "")


class CodeChangedTests(unittest.TestCase):
    """code-changed.sh: does a change touch anything CI has to test?"""

    def setUp(self):
        self.repo = tempfile.mkdtemp(prefix="repo-")
        self.addCleanup(remove_tree, self.repo)
        self.git("init", "-q")
        self.write("crates/x.rs", "fn main() {}\n")
        self.base = self.commit()

    def git(self, *args):
        return run_program(["git", "-c", "user.name=t", "-c", "user.email=t@t",
                               *args], cwd=self.repo, check=True,
                              capture_output=True, text=True).stdout.strip()

    def write(self, path, text):
        full = os.path.join(self.repo, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        return self.git("rev-parse", "HEAD")

    def changed(self, base, head):
        """{"code": "true" or "false", "release" and "site" the same}."""
        r = run_program([CODE_CHANGED, base, head], cwd=self.repo,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        out = dict(line.split("=", 1) for line in r.stdout.splitlines())
        self.assertEqual(sorted(out), ["code", "release", "scripts", "site"])
        return out

    def test_docs_only_change_is_not_code(self):
        self.write("README.md", "hi\n")
        self.write("book/src/x.md", "hi\n")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "false")

    def test_numbering_an_adr_is_not_code(self):
        self.write("docs/adr/ADR-0001-x.md", "hi\n")
        self.write("docs/adr/NEXT-ADR-NUM", "0002 after ADR-0001-x\n")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "false")

    def test_site_only_change_is_not_code(self):
        self.write("site/index.html", "<p>hi</p>\n")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "false")

    def test_mixed_change_is_code(self):
        self.write("book/a.md", "hi\n")
        self.write("crates/x.rs", "fn main() { }\n")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "true")

    def test_code_renamed_to_docs_is_code(self):
        self.git("mv", "crates/x.rs", "README.md")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "true")

    def test_man_page_sources_are_code(self):
        # tools/build-man.sh builds the man pages from these, and CI checks it.
        for path in ["book/src/reference/command-line.md",
                     "book/src/reference/management.md",
                     "book/src/reference/remote-addresses.md",
                     "book/src/reference/files-and-state.md",
                     "book/src/reference/limitations.md",
                     "book/src/reference/configuration.md",
                     "book/src/fileset/reference.md",
                     "packaging/man/irsync.md"]:
            # Each path on its own: a change from the previous commit.
            base = self.git("rev-parse", "HEAD")
            self.write(path, "changed\n")
            self.assertEqual(self.changed(base, self.commit())["code"], "true", path)

    def test_web_app_inputs_in_the_site_are_code(self):
        # tools/build-web-app.sh builds the web admin panel's app with these, and
        # CI compares it.
        for path in ["site/tokens.json", "site/package-lock.json", "site/tools/gen_tokens.py"]:
            base = self.git("rev-parse", "HEAD")
            self.write(path, "changed\n")
            self.assertEqual(self.changed(base, self.commit())["code"], "true", path)

    def test_other_book_chapter_is_not_code(self):
        self.write("book/src/reference/metrics.md", "changed\n")
        self.assertEqual(self.changed(self.base, self.commit())["code"], "false")

    def test_zero_base_is_code(self):
        self.write("README.md", "hi\n")
        head = self.commit()
        self.assertEqual(self.changed("0" * 40, head)["code"], "true")

    def test_unknown_base_is_code(self):
        self.write("README.md", "hi\n")
        head = self.commit()
        self.assertEqual(self.changed("1" * 40, head)["code"], "true")

    def test_release_inputs_need_the_release_build(self):
        # What the release build is made from, or checks (#1019).
        for path in ["packaging/dist/build.py", "packaging/installer/install.sh",
                     "packaging/man/irsync.md", "book/src/reference/command-line.md",
                     "dist-workspace.toml", "Cargo.toml", "Cargo.lock", "crates/x/Cargo.toml",
                     "rust-toolchain.toml", ".cargo/config.toml", "crates/irsync-man/pages/x.txt",
                     ".github/workflows/ci.yml", ".github/workflows/release.yml",
                     ".github/workflows/book.yml", ".github/scripts/release-yml.py",
                     ".github/unzip/unzip", "tools/ci.py", "tools/ci.sh", "tools/build-man.py"]:
            base = self.git("rev-parse", "HEAD")
            self.write(path, f"changed for {path}\n")
            self.assertEqual(self.changed(base, self.commit())["release"], "true", path)

    def test_other_code_skips_the_release_build(self):
        self.write("crates/x.rs", "fn main() { }\n")
        self.write("crates/x/tests/t.rs", "#[test] fn t() {}\n")
        self.write("tools/x.py", "x = 1\n")
        out = self.changed(self.base, self.commit())
        self.assertEqual((out["code"], out["release"]), ("true", "false"))

    def test_docs_skip_the_release_build(self):
        self.write("CHANGELOG.md", "hi\n")
        self.assertEqual(self.changed(self.base, self.commit())["release"], "false")

    def test_unknown_base_needs_the_release_build(self):
        self.write("README.md", "hi\n")
        head = self.commit()
        self.assertEqual(self.changed("1" * 40, head)["release"], "true")

    def test_unknown_base_needs_the_site(self):
        self.write("packaging/x", "hi\n")
        head = self.commit()
        self.assertEqual(self.changed("1" * 40, head)["site"], "true")

    def test_site_sources_need_the_site(self):
        # What site.yml builds from, docs or not (#612).
        for path in ["book/src/x.md", "site/index.html", "README.md", "SECURITY.md", "Cargo.toml",
                     "crates/x.rs", "docs/adr/x.md", ".githooks/pre-push",
                     "tools/x.py", ".github/workflows/site.yml"]:
            base = self.git("rev-parse", "HEAD")
            self.write(path, "changed\n")
            self.assertEqual(self.changed(base, self.commit())["site"], "true", path)

    def test_other_files_skip_the_site(self):
        self.write(".github/workflows/ci.yml", "on: push\n")
        self.write("packaging/man/x", "hi\n")
        self.write("CHANGELOG.md", "hi\n")
        out = self.changed(self.base, self.commit())
        self.assertEqual(out, {"code": "true", "release": "true", "site": "false", "scripts": "true"})

    def test_script_changes_run_the_script_tests_everywhere(self):
        # What the tests in .github/scripts/tests run or read; a change there
        # can make them behave differently on macOS or Windows (#1068).
        for path in [".github/scripts/x.py", ".github/scripts/tests/test_x.py",
                     ".github/workflows/ci.yml", "tools/x.py", "packaging/installer/install.sh"]:
            base = self.git("rev-parse", "HEAD")
            self.write(path, f"changed for {path}\n")
            self.assertEqual(self.changed(base, self.commit())["scripts"], "true", path)

    def test_other_changes_leave_the_script_tests_to_linux(self):
        self.write("crates/x.rs", "fn main() { }\n")
        self.write("Cargo.toml", "version = 2\n")
        out = self.changed(self.base, self.commit())
        self.assertEqual((out["code"], out["scripts"]), ("true", "false"))
        base = self.git("rev-parse", "HEAD")
        self.write("README.md", "hi\n")
        self.assertEqual(self.changed(base, self.commit())["scripts"], "false")

    def test_unknown_base_runs_the_script_tests(self):
        self.write("README.md", "hi\n")
        head = self.commit()
        self.assertEqual(self.changed("1" * 40, head)["scripts"], "true")


CI = ".github/workflows/ci.yml"


class CodeChangedPushTests(FakeGh):
    """code-changed.sh BASE HEAD BEFORE PR: a push to a pull request that
    changes code, which adds only docs on top of a head CI passed on (#330)."""

    def setUp(self):
        super().setUp()
        self.repo = os.path.join(self.tmp, "repo")
        os.mkdir(self.repo)
        self.git("init", "-q")
        self.write("crates/x.rs", "fn main() {}\n")
        self.base = self.commit()
        # The bump: code, with its release notes.
        self.write("Cargo.toml", "version = 2\n")
        self.write("CHANGELOG.md", "## v2\n")
        self.before = self.commit()
        # The fix to the notes.
        self.write("CHANGELOG.md", "## v2\n\nBetter.\n")
        self.head = self.commit()
        self.set_state(workflow_runs=[self.pr_run()])

    def pr_run(self, **kw):
        return {"id": 11, "event": "pull_request", "path": CI, "conclusion": "success",
                "head_sha": self.before, "pull_requests": [{"number": 7}], **kw}

    def git(self, *args):
        return run_program(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args],
                              cwd=self.repo, check=True, capture_output=True,
                              text=True).stdout.strip()

    def write(self, path, text):
        full = os.path.join(self.repo, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        return self.git("rev-parse", "HEAD")

    def changed(self, before=None, pr="7"):
        r = self.run_script(CODE_CHANGED, self.base, self.head,
                            self.before if before is None else before, pr, cwd=self.repo)
        self.assertEqual(r.returncode, 0, r.stderr)
        return dict(line.split("=", 1) for line in r.stdout.splitlines())

    def runs(self, *runs):
        self.set_state(workflow_runs=list(runs))

    def test_a_docs_push_on_a_passed_head_skips_the_builds(self):
        # The release build too, though the pull request changes Cargo.toml.
        self.assertEqual(self.changed(),
                         {"code": "false", "release": "false", "site": "true", "scripts": "false"})

    def test_without_before_the_whole_pull_request_counts(self):
        r = self.run_script(CODE_CHANGED, self.base, self.head, cwd=self.repo)
        self.assertEqual(r.stdout, "code=true\nrelease=true\nsite=true\nscripts=false\n")
        self.assertEqual(self.state().get("calls", []), [])

    def test_an_empty_zero_or_unknown_before_runs_the_builds(self):
        # An opened or reopened pull request has no BEFORE.
        for before in ["", "0" * 40, "1" * 40]:
            self.assertEqual(self.changed(before=before)["code"], "true", before)

    def test_a_push_that_changes_code_runs_the_builds(self):
        self.write("crates/x.rs", "fn main() { }\n")
        self.head = self.commit()
        self.assertEqual(self.changed()["code"], "true")

    def test_a_push_that_changes_a_man_page_source_runs_the_builds(self):
        self.write("book/src/reference/command-line.md", "changed\n")
        self.head = self.commit()
        self.assertEqual(self.changed()["code"], "true")

    def test_any_commit_of_the_push_counts(self):
        # The code is in an earlier commit of the push, the last only docs.
        self.write("crates/x.rs", "fn main() { }\n")
        self.commit()
        self.write("README.md", "hi\n")
        self.head = self.commit()
        self.assertEqual(self.changed()["code"], "true")

    def test_a_rebase_runs_the_builds(self):
        # BEFORE is no longer in the branch's history.
        self.git("checkout", "-q", "--detach", self.base)
        self.write("CHANGELOG.md", "## v2\n\nBetter.\n")
        self.write("Cargo.toml", "version = 2\n")
        self.head = self.commit()
        self.assertEqual(self.changed()["code"], "true")

    def test_a_merge_of_main_with_code_runs_the_builds(self):
        self.git("checkout", "-q", "-b", "upstream", self.base)
        self.write("crates/y.rs", "fn y() {}\n")
        self.commit()
        self.git("checkout", "-q", self.head)
        self.git("merge", "-q", "--no-edit", "upstream")
        self.head = self.git("rev-parse", "HEAD")
        self.assertEqual(self.changed()["code"], "true")

    def test_a_failed_or_unfinished_run_does_not_count(self):
        for conclusion in ["failure", "cancelled", None]:
            self.runs(self.pr_run(conclusion=conclusion))
            self.assertEqual(self.changed()["code"], "true", conclusion)

    def test_no_run_on_before_runs_the_builds(self):
        self.runs(self.pr_run(head_sha=self.head))
        self.assertEqual(self.changed()["code"], "true")

    def test_only_a_pull_request_run_of_ci_counts(self):
        for run in [self.pr_run(event="push"), self.pr_run(path=".github/workflows/x.yml")]:
            self.runs(run)
            self.assertEqual(self.changed()["code"], "true", run)

    def test_another_pull_requests_run_does_not_count(self):
        for prs in [[{"number": 8}], []]:
            self.runs(self.pr_run(pull_requests=prs))
            self.assertEqual(self.changed()["code"], "true", prs)

    def test_any_passing_run_counts(self):
        # A failed run, then a passing rerun.
        self.runs(self.pr_run(id=10, conclusion="failure"), self.pr_run())
        self.assertEqual(self.changed()["code"], "false")

    def test_github_failing_runs_the_builds(self):
        self.set_state(workflow_runs=[self.pr_run()], api_fails=["actions/"])
        self.assertEqual(self.changed()["code"], "true")

    def test_a_docs_only_pull_request_asks_github_nothing(self):
        self.base = self.before
        self.assertEqual(self.changed()["code"], "false")
        self.assertEqual(self.state().get("calls", []), [])


ALREADY_TESTED = os.path.join(SCRIPTS, "already-tested.sh")


class GitRepoGh(FakeGh):
    """A FakeGh with a git repository of its own, for already-tested.sh."""

    def setUp(self):
        super().setUp()
        self.repo = os.path.join(self.tmp, "repo")
        os.mkdir(self.repo)
        self.git("init", "-q", "-b", "main")

    def git(self, *args, cwd=None):
        return run_program(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args],
                              cwd=cwd or self.repo, check=True, capture_output=True,
                              text=True).stdout.strip()

    def write(self, path, text):
        full = os.path.join(self.repo, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        return self.git("rev-parse", "HEAD")

    def outputs(self, before=None):
        """{"code": ..., "release": ..., "site": ...}; site is always "false"."""
        r = self.run_script(ALREADY_TESTED, before or self.before, self.sha, cwd=self.repo)
        self.assertEqual(r.returncode, 0, r.stderr)
        out = dict(line.split("=", 1) for line in r.stdout.splitlines())
        self.assertEqual(sorted(out), ["code", "release", "scripts", "site"])
        self.assertEqual(out["site"], "false")
        return out

    def code(self, before=None):
        """"true" or "false"."""
        return self.outputs(before)["code"]

    def change(self, **state):
        s = self.state()
        s.update(state)
        self.set_state(**s)


class AlreadyTestedTests(GitRepoGh):
    """already-tested.sh: did a pull request run already pass on exactly what
    a push to main brings (#601)?"""

    def setUp(self):
        super().setUp()
        self.write("crates/x.rs", "fn main() {}\n")
        self.write("Cargo.lock", "# v1\n")
        self.before = self.commit()
        self.write("crates/x.rs", "fn main() { }\n")
        self.sha = self.commit()
        self.tree = self.git("rev-parse", "HEAD^{tree}")
        self.head = "a" * 40
        self.set_state(pulls={self.sha: [self.head]},
                       artifacts=[{"name": f"ci-passed-{self.tree}", "run": 11}],
                       run_ids={"11": self.pr_run()})

    def pr_run(self, **kw):
        return {"event": "pull_request", "path": CI, "conclusion": "success",
                "head_sha": self.head, **kw}

    def test_a_tree_a_pull_request_run_passed_on_is_tested(self):
        self.assertEqual(self.code(), "false")

    def test_no_artifact_for_the_tree_is_not_tested(self):
        self.change(artifacts=[{"name": "ci-passed-" + "b" * 40, "run": 11}])
        self.assertEqual(self.code(), "true")

    def test_an_expired_artifact_does_not_count(self):
        self.change(artifacts=[{"name": f"ci-passed-{self.tree}", "run": 11, "expired": True}])
        self.assertEqual(self.code(), "true")

    def test_a_failed_or_unfinished_run_does_not_count(self):
        for conclusion in ["failure", "cancelled", None]:
            self.change(run_ids={"11": self.pr_run(conclusion=conclusion)})
            self.assertEqual(self.code(), "true", conclusion)

    def test_only_a_pull_request_run_of_ci_counts(self):
        for run in [self.pr_run(event="push"), self.pr_run(path=".github/workflows/x.yml")]:
            self.change(run_ids={"11": run})
            self.assertEqual(self.code(), "true", run)

    def test_another_pull_requests_run_does_not_count(self):
        # A run of some other pull request could name its artifact after any
        # tree; it counts only for the pull request the commit belongs to.
        self.change(run_ids={"11": self.pr_run(head_sha="c" * 40)})
        self.assertEqual(self.code(), "true")

    def test_a_commit_of_no_pull_request_is_not_tested(self):
        self.change(pulls={})
        self.assertEqual(self.code(), "true")

    def test_a_push_changing_a_cache_input_runs_in_full(self):
        # Only runs on main save the caches; a skipped run would not.
        for path in ["Cargo.lock", "crates/x/Cargo.toml", "rust-toolchain.toml",
                     "fuzz/Cargo.lock", ".cargo/config.toml", CI]:
            self.write(path, f"changed for {path}\n")
            self.sha = self.commit()
            tree = self.git("rev-parse", "HEAD^{tree}")
            self.change(pulls={self.sha: [self.head]},
                        artifacts=[{"name": f"ci-passed-{tree}", "run": 11}])
            self.assertEqual(self.code(before=self.git("rev-parse", "HEAD~1")), "true", path)

    def test_the_whole_push_counts_not_its_last_commit(self):
        # A rebase merge pushes several commits; an earlier one changes Cargo.lock.
        self.write("Cargo.lock", "# v2\n")
        self.commit()
        self.write("crates/x.rs", "fn main() {  }\n")
        self.sha = self.commit()
        tree = self.git("rev-parse", "HEAD^{tree}")
        self.change(pulls={self.sha: [self.head]},
                    artifacts=[{"name": f"ci-passed-{tree}", "run": 11}])
        self.assertEqual(self.code(), "true")

    def test_an_unknown_or_zero_before_runs_in_full(self):
        self.assertEqual(self.code(before="0" * 40), "true")
        self.assertEqual(self.code(before="1" * 40), "true")

    def test_github_failing_runs_in_full(self):
        for endpoint in ["commits/", "actions/artifacts", "actions/runs/"]:
            self.change(api_fails=[endpoint])
            self.assertEqual(self.code(), "true", endpoint)

    def test_a_push_of_code_runs_the_release_build_even_when_tested(self):
        # The pull request run may have skipped it (#1019): main always runs it.
        # main runs the script tests on every system whenever it builds (#1068).
        self.assertEqual(self.outputs(),
                         {"code": "false", "release": "true", "site": "false", "scripts": "true"})

    def test_a_push_of_docs_skips_the_release_build(self):
        self.write("README.md", "hi\n")
        self.sha = self.commit()
        self.assertEqual(self.outputs(before=self.git("rev-parse", "HEAD~1"))["release"], "false")

    def test_an_unknown_or_zero_before_runs_the_release_build(self):
        for before in ["0" * 40, "1" * 40]:
            self.assertEqual(self.outputs(before=before)["release"], "true", before)


class AlreadyTestedEarlierTests(GitRepoGh):
    """already-tested.sh after a pull request whose last push only added docs
    and so skipped the builds (#330): a passing run on an earlier commit of the
    pull request counts when the rest changes no code (#656)."""

    def setUp(self):
        super().setUp()
        self.write("crates/x.rs", "fn main() {}\n")
        self.write("README.md", "# x\n")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        self.git("checkout", "-q", "-b", "pr")
        self.write("crates/x.rs", "fn main() { }\n")
        self.built = self.commit()  # the commit whose run built and passed
        self.git("checkout", "-q", "main")
        # main moves on with docs; the run merged the pull request into this.
        self.write("README.md", "# x, again\n")
        self.base = self.commit()
        self.tested = self.merged_tree(self.base, self.built)

    def merged_tree(self, base, commit):
        """The tree a pull request run on COMMIT tests, made in a copy of
        the repository so that this one does not hold it yet."""
        copy = os.path.join(self.tmp, f"copy-{base[:8]}-{commit[:8]}")
        self.git("clone", "-q", "--no-local", self.repo, copy)
        return self.git("merge-tree", "--write-tree", base, commit, cwd=copy).splitlines()[0]

    def merge(self, pr_change=("CHANGELOG.md", "notes\n")):
        """Adds PR_CHANGE on top of the built commit, then merges the pull
        request into main; sets before and sha as the push of the merge."""
        self.git("checkout", "-q", "pr")
        self.write(*pr_change)
        self.head = self.commit()
        self.git("checkout", "-q", "main")
        self.before = self.git("rev-parse", "HEAD")
        self.git("merge", "-q", "--no-ff", "-m", "merge", "pr")
        self.sha = self.git("rev-parse", "HEAD")
        self.set_state(pulls={self.sha: [self.head]},
                       workflow_runs=[self.pr_run()],
                       artifacts=[{"name": f"ci-passed-{self.tested}", "run": 21}],
                       run_ids={})

    def pr_run(self, **kw):
        return {"id": 21, "event": "pull_request", "path": CI, "conclusion": "success",
                "head_sha": self.built, "pull_requests": [{"number": 1}], **kw}

    def test_a_docs_push_after_a_passing_run_is_tested(self):
        self.merge()
        self.assertEqual(self.code(), "false")

    def test_a_code_push_after_the_run_is_not_tested(self):
        self.merge(pr_change=("crates/y.rs", "fn y() {}\n"))
        self.assertEqual(self.code(), "true")

    def test_main_gaining_code_since_the_run_is_not_tested(self):
        self.write("crates/z.rs", "fn z() {}\n")
        self.commit()
        self.merge()
        self.assertEqual(self.code(), "true")

    def test_main_gaining_docs_since_the_run_is_tested(self):
        self.write("book/x.md", "more\n")
        self.commit()
        self.merge()
        self.assertEqual(self.code(), "false")

    def test_a_run_of_another_pull_request_does_not_count(self):
        self.merge()
        for prs in [[{"number": 2}], [], None]:
            self.change(workflow_runs=[self.pr_run(pull_requests=prs)])
            self.assertEqual(self.code(), "true", prs)

    def test_a_failed_or_other_run_does_not_count(self):
        self.merge()
        for run in [self.pr_run(conclusion="failure"), self.pr_run(event="push"),
                    self.pr_run(path=".github/workflows/x.yml")]:
            self.change(workflow_runs=[run])
            self.assertEqual(self.code(), "true", run)

    def test_an_expired_or_other_artifact_does_not_count(self):
        self.merge()
        for artifact in [{"name": f"ci-passed-{self.tested}", "run": 21, "expired": True},
                         {"name": f"other-{self.tested}", "run": 21},
                         {"name": f"ci-passed-{self.tested}", "run": 22}]:
            self.change(artifacts=[artifact])
            self.assertEqual(self.code(), "true", artifact)

    def test_a_tree_no_merge_of_the_commit_makes_does_not_count(self):
        # The run claims a tree it cannot have tested: here, the one the
        # merge would have made with code on main that main never had.
        self.merge()
        self.git("checkout", "-q", "-b", "elsewhere", self.base)
        self.write("crates/z.rs", "fn z() {}\n")
        other = self.commit()
        self.git("checkout", "-q", "main")
        tree = self.merged_tree(other, self.built)
        self.git("branch", "-q", "-D", "elsewhere")
        self.git("reflog", "expire", "--expire=now", "--all")
        self.git("gc", "-q", "--prune=now")
        self.change(artifacts=[{"name": f"ci-passed-{tree}", "run": 21}])
        self.assertEqual(self.code(), "true")
        for name in ["ci-passed-" + "b" * 40, "ci-passed-HEAD", "ci-passed---help"]:
            self.change(artifacts=[{"name": name, "run": 21}])
            self.assertEqual(self.code(), "true", name)

    def test_github_failing_runs_in_full(self):
        self.merge()
        for endpoint in ["actions/workflows/", "actions/runs/"]:
            self.change(api_fails=[endpoint])
            self.assertEqual(self.code(), "true", endpoint)


class CiResultTests(unittest.TestCase):
    """ci-result.sh: one pass/fail for the whole CI run."""

    def run_result(self, needs):
        return run_program([CI_RESULT, json.dumps(needs)],
                              capture_output=True, text=True)

    def test_all_success_passes(self):
        r = self.run_result({"a": {"result": "success"}, "b": {"result": "skipped"}})
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_skipped_fuzz_build_passes(self):
        # A docs-only pull request skips fuzz-build like the other builds.
        r = self.run_result({"changes": {"result": "success"}, "fuzz-build": {"result": "skipped"}})
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_cancelled_need_fails(self):
        r = self.run_result({"a": {"result": "success"}, "check": {"result": "cancelled"}})
        self.assertEqual(r.returncode, 1)
        self.assertIn("check", r.stderr)

    def test_failure_need_fails(self):
        r = self.run_result({"deny": {"result": "failure"}})
        self.assertEqual(r.returncode, 1)
        self.assertIn("deny", r.stderr)

    def test_a_pass_counts_as_tested(self):
        self.assertEqual(self.run_result({"a": {"result": "success"}}).stdout, "tested=true\n")


class CiResultMacTests(FakeGh):
    """ci-result.sh --ask-mac: green when GitHub never started the Mac's job
    in macos.yml, red when that job ran and did not pass (#1107)."""

    MAC = "aarch64-apple-darwin"
    MACOS = ".github/workflows/macos.yml"

    def setUp(self):
        super().setUp()
        self.env.update(CI_RESULT_WAIT="0", GITHUB_EVENT_NAME="pull_request", HEAD_SHA="a" * 40, PR="12")

    def job(self, conclusion="success", runner="GitHub Actions 1", steps=9):
        return {"name": f"{self.MAC} / {self.MAC}", "conclusion": conclusion, "runner_name": runner,
                "steps": [{"name": "s"}] * steps}

    def queued(self):
        return self.job(None, runner="", steps=0)

    def unstarted(self):
        """As GitHub lists a job it cancelled for want of a runner."""
        return self.job("cancelled", runner="", steps=0)

    def mac_run(self, id=7, status="completed", pr=12, **kw):
        return {"id": id, "status": status, "path": self.MACOS, "head_sha": "a" * 40,
                "display_title": f"macOS, #{pr}", "html_url": f"https://github.com/run/{id}", **kw}

    def ask(self, flags=("--ask-mac",), check="success", **needs):
        needs = {"check": check, **needs}
        return self.run_script(CI_RESULT, *flags,
                               json.dumps({n: {"result": r} for n, r in needs.items()}))

    def result(self, *jobs, status="completed", **kw):
        """The result when macos.yml's run has these jobs: a list for each
        time ci-result.sh looks."""
        self.set_state(workflow_runs=[self.mac_run(status=status)], run_jobs={"7": [list(j) for j in jobs]})
        return self.ask(**kw)

    def assert_passes(self, r, tested):
        self.assertEqual((r.returncode, r.stdout), (0, f"tested={tested}\n"), r.stderr)

    def assert_fails(self, r, *words):
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(r.stdout, "")
        for word in words:
            self.assertIn(word, r.stderr)

    def test_a_mac_that_passed_counts_as_tested(self):
        self.assert_passes(self.result([self.job()]), "true")

    def test_a_mac_that_never_started_passes_untested(self):
        r = self.result([self.unstarted()])
        self.assert_passes(r, "false")
        self.assertIn("::warning::Not tested on macOS", r.stderr)

    def test_a_mac_that_ran_and_did_not_pass_fails(self):
        for conclusion in ["failure", "timed_out", "cancelled"]:
            with self.subTest(conclusion):
                r = self.result([self.job(conclusion)])
                self.assert_fails(r, f"{self.MAC}: {conclusion}", "https://github.com/run/7")

    def test_it_waits_for_a_mac_that_is_not_done(self):
        running = self.job(None)
        for last, check in [(self.job(), lambda r: self.assert_passes(r, "true")),
                            (self.job("failure"), lambda r: self.assert_fails(r, "failure")),
                            (self.unstarted(), lambda r: self.assert_passes(r, "false"))]:
            # First its run waits for another one, then for a Mac.
            looks = [[], [self.queued()], [running], [running], [last]]
            check(self.result(*looks, status="in_progress"))

    def test_it_waits_for_a_running_mac_longer_than_for_a_queued_one(self):
        r = self.result(*[[self.job(None)]] * 35, [self.job("failure")], status="in_progress")
        self.assert_fails(r, "failure")

    def test_a_mac_still_queued_in_the_end_never_started(self):
        self.assert_passes(self.result([self.queued()], status="queued"), "false")

    def test_a_run_that_ended_without_the_job_never_started_it(self):
        # On main a newer push takes the place of a run that waits.
        self.assert_passes(self.result([]), "false")
        skipped = self.job("skipped", runner="", steps=0)
        self.assert_passes(self.result([skipped]), "false")

    def test_the_newest_run_of_this_pull_request_counts(self):
        # A draft's run is on the same commit, and so is one of a pull
        # request with the same branch.
        self.set_state(workflow_runs=[self.mac_run(9), self.mac_run(7), self.mac_run(11, pr=13)],
                       run_jobs={"7": [self.job("failure")], "9": [self.job()], "11": [self.job("failure")]})
        self.assert_passes(self.ask(), "true")

    def test_a_push_has_no_pull_request(self):
        self.env.update(GITHUB_EVENT_NAME="push", PR="")
        self.set_state(workflow_runs=[self.mac_run(display_title="macOS, main")],
                       run_jobs={"7": [self.job("failure")]})
        self.assert_fails(self.ask(), "failure")

    def test_no_run_or_no_answer_fails(self):
        self.set_state(workflow_runs=[self.mac_run(pr=13)])
        self.assert_fails(self.ask(), "no run for this commit")
        self.set_state(workflow_runs=[self.mac_run()])
        self.assert_fails(self.ask(), "did not list its jobs")

    def test_a_run_that_fails_or_needs_no_build_does_not_ask(self):
        self.set_state()
        self.assert_fails(self.ask(deny="failure"), "deny: failure")
        self.assert_fails(self.ask(check="failure"), "check: failure")
        self.assert_passes(self.ask(check="skipped"), "true")
        self.assertNotIn("calls", self.state())

    def test_a_prerelease_run_does_not_ask(self):
        # It has the Mac among its own jobs, and a Mac that never started
        # fails it.
        self.set_state()
        self.assert_fails(self.ask(flags=(), check="abandoned"), "check: abandoned")
        self.assertNotIn("calls", self.state())


class FormulaManPagesTests(unittest.TestCase):
    """formula-man-pages.sh: adds the lines for the man pages, the book and
    tab completion to dist's formula."""

    ANCHOR = 'leftover_contents = Dir["*"] - doc_files'
    MAN1 = '    man1.install Dir["man/man1/*.1"]'
    MAN5 = '    man5.install Dir["man/man5/*.5"]'
    DOC = '    doc.install "doc/book"'
    # Runs `irsync completions bash` (zsh, fish) at install time (ADR-0054).
    IRSYNC = '    generate_completions_from_executable(bin/"irsync", "completions")'
    FILESET = '    generate_completions_from_executable(bin/"fileset", "completions")'
    LINES = (MAN1, MAN5, DOC, IRSYNC, FILESET)

    def setUp(self):
        d = tempfile.mkdtemp(prefix="formula-")
        self.addCleanup(remove_tree, d)
        self.path = os.path.join(d, "irsync.rb")
        shutil.copy(FORMULA, self.path)

    def text(self):
        with open(self.path) as f:
            return f.read()

    def write(self, text):
        with open(self.path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def run_script(self):
        return run_program([FORMULA_MAN, self.path], capture_output=True, text=True)

    def test_inserts_before_leftovers(self):
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = self.text().splitlines()
        for want in self.LINES:
            self.assertEqual(lines.count(want), 1)
        anchor = next(i for i, l in enumerate(lines) if self.ANCHOR in l)
        self.assertEqual(lines[anchor - len(self.LINES):anchor], list(self.LINES))
        last_bin = max(i for i, l in enumerate(lines) if "bin.install " in l)
        self.assertLess(last_bin, lines.index(self.MAN1))

    def test_only_these_lines_added(self):
        self.run_script()
        with open(FORMULA) as f:
            old = f.read().splitlines()
        new = self.text().splitlines()
        self.assertEqual(len(new), len(old) + len(self.LINES))
        self.assertEqual([l for l in new if l not in self.LINES], old)

    def test_idempotent(self):
        self.run_script()
        once = self.text()
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.text(), once)

    def test_already_present_with_other_indent_is_unchanged(self):
        text = self.text().replace(
            "    " + self.ANCHOR,
            '  man1.install Dir["man/man1/*.1"]\n\tman5.install Dir["man/man5/*.5"]\n'
            '  doc.install "doc/book" \n'
            '  generate_completions_from_executable(bin/"irsync", "completions")\n'
            '  generate_completions_from_executable(bin/"fileset", "completions")\n    ' + self.ANCHOR)
        self.write(text)
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.text(), text)

    def test_some_lines_present_fails(self):
        # The man page lines alone are what the script added before #558, and
        # the three without completion what it added before #367.
        for have in ([self.MAN1], [self.MAN1, self.MAN5], [self.DOC],
                     [self.MAN1, self.MAN5, self.DOC]):
            with self.subTest(have=have):
                self.write(self.text_with(have))
                r = self.run_script()
                self.assertEqual(r.returncode, 1)
                self.assertIn("only some of the", r.stderr)
                self.assertEqual(self.text(), self.text_with(have))

    def text_with(self, have):
        with open(FORMULA) as f:
            text = f.read()
        return text.replace("    " + self.ANCHOR, "\n".join(have) + "\n    " + self.ANCHOR)

    def test_missing_anchor_fails(self):
        text = self.text().replace(self.ANCHOR, "leftovers = []")
        self.write(text)
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("leftover_contents", r.stderr)
        self.assertEqual(self.text(), text)

    def test_duplicate_anchor_fails(self):
        text = self.text()
        text = text.replace("  end\nend\n", "    " + self.ANCHOR + "\n  end\nend\n")
        self.assertEqual(text.count(self.ANCHOR), 2)
        self.write(text)
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("leftover_contents", r.stderr)
        self.assertEqual(self.text(), text)

    @unittest.skipUnless(shutil.which("ruby"), "ruby is not installed")
    def test_result_is_valid_ruby(self):
        self.run_script()
        r = run_program(["ruby", "-c", self.path], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)


class ReleaseYmlTests(unittest.TestCase):
    """release-yml.sh, in a temp git repo, with a fake dist that writes a canned workflow."""
    CONFIG = '[dist]\ncargo-dist-version = "9.9.9"\nci = "github"\nallow-dirty = ["ci"]\n'
    OLD = "old release.yml\n"
    CREATE = ('          gh release create "$TAG" --title "$T" --notes-file n.txt'
              ' artifacts/*\n')
    DRAFT = CREATE.replace(" artifacts/*", " --draft artifacts/*")
    CLEANUP = "          rm -f artifacts/*-dist-manifest.json\n"
    COPY = ("          # Our own copy, not the artifact: the artifact list can miss it.\n"
            "          cp dist-manifest.json artifacts/dist-manifest.json\n")
    STRIP = ("          # dist ends sha256.sum with an empty line, which shasum on macOS\n"
             "          # warns about (#518). Before the attest step, which hashes it.\n"
             "          sed -i '/^$/d' artifacts/sha256.sum\n")

    def setUp(self):
        self.repo = tempfile.mkdtemp(prefix="relyml-")
        self.addCleanup(remove_tree, self.repo)
        run_program(["git", "init", "-q", self.repo], check=True)
        os.makedirs(os.path.join(self.repo, ".github", "workflows"))
        self.write_repo("dist-workspace.toml", self.CONFIG)
        self.write_repo(".github/workflows/release.yml", self.OLD)
        self.write_repo(".github/build-setup.yml", "# uv\n- name: Install uv\n  uses: o/r@x\n")
        os.makedirs(os.path.join(self.repo, "tools"))
        self.write_repo("tools/dev-setup.py", self.dev_setup())
        bindir = os.path.join(self.repo, "fakebin")
        os.mkdir(bindir)
        fake_program(bindir, "dist", FAKE_DIST)
        self.bindir = bindir

    def write_repo(self, name, text):
        with open(os.path.join(self.repo, name), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)

    def read_repo(self, name):
        with open(os.path.join(self.repo, name)) as f:
            return f.read()

    # dist gives the whole workflow write access; release-yml.sh makes it read.
    TOP_WRITE = 'permissions:\n  "contents": "write"\n'
    TOP_READ = 'permissions:\n  "contents": "read"\n'

    # The dist builds release-yml.sh installs, and fake pins for them, as
    # tools/dev-setup.py holds them.
    DIST_PINS = {
        "x86_64-unknown-linux-musl": "1" * 64,
        "aarch64-unknown-linux-musl": "2" * 64,
        "x86_64-apple-darwin": "3" * 64,
        "aarch64-apple-darwin": "4" * 64,
        "x86_64-pc-windows-msvc": "5" * 64,
    }

    @classmethod
    def dev_setup(cls, version="9.9.9", pins=None):
        pins = cls.DIST_PINS if pins is None else pins
        return ('TOOL_HASHES_FOR = {\n    "cargo-nextest": "1.0.0",\n'
                f'    "cargo-dist": "{version}",\n}}\nTOOL_SHA256 = {{\n'
                + "".join(f'    "cargo-dist:{t}": "{s}",\n' for t, s in pins.items())
                + "}\n")

    # What dist writes to install itself: a curl | sh in plan, and in
    # build-local-artifacts the installer the plan names, after a rustup step
    # for builds in a container.
    PLAN = ("  plan:\n    steps:\n      - name: Install dist\n"
            "        # we specify bash to get pipefail\n        shell: bash\n"
            "        run: \"curl --proto '=https' --tlsv1.2 -LsSf "
            "https://github.com/axodotdev/cargo-dist/releases/download/v9.9.9/"
            "cargo-dist-installer.sh | sh\"\n"
            "      - name: Cache dist\n")
    RUSTUP = ("      - name: Install Rust non-interactively if not already installed\n"
              "        if: ${{ matrix.container }}\n        run: |\n          curl x | sh\n")
    MATRIX = "      - name: Install dist\n        run: ${{ matrix.install_dist.run }}\n"

    @staticmethod
    def installed(dest, pins):
        """The Install dist step's body that release-yml.sh writes."""
        builds = [("Linux-X64", "x86_64-unknown-linux-musl"),
                  ("Linux-ARM64", "aarch64-unknown-linux-musl"),
                  ("macOS-X64", "x86_64-apple-darwin"),
                  ("macOS-ARM64", "aarch64-apple-darwin"),
                  ("Windows-X64", "x86_64-pc-windows-msvc"),
                  ("Windows-ARM64", "x86_64-pc-windows-msvc")]
        cases = "".join(
            f"            {r}) t={t} ext={'zip' if 'windows' in t else 'tar.xz'}"
            f" sum={pins[t]} ;;\n" for r, t in builds)
        return (
            "        # A dist build checked against its pin in tools/dev-setup.py, in place\n"
            "        # of dist's installer script (release-yml.sh).\n"
            "        shell: bash\n        run: |\n"
            '          case "$RUNNER_OS-$RUNNER_ARCH" in\n' + cases
            + '            *) echo "no pinned dist build for $RUNNER_OS-$RUNNER_ARCH" >&2; exit 1 ;;\n'
            "          esac\n"
            "          curl --proto '=https' --tlsv1.2 -fsSL -o \"$RUNNER_TEMP/dist.$ext\" "
            '"https://github.com/axodotdev/cargo-dist/releases/download/v9.9.9/cargo-dist-$t.$ext"\n'
            "          if command -v sha256sum > /dev/null; then\n"
            '            echo "$sum  $RUNNER_TEMP/dist.$ext" | sha256sum --check -\n'
            "          else\n"
            '            echo "$sum  $RUNNER_TEMP/dist.$ext" | shasum -a 256 --check -\n'
            "          fi\n"
            f'          mkdir -p "{dest}"\n'
            '          if [ "$ext" = zip ]; then\n'
            '            pwsh -NoProfile -Command "Expand-Archive -LiteralPath \\"$RUNNER_TEMP/dist.zip\\"'
            ' -DestinationPath \\"$RUNNER_TEMP/cargo-dist-$t\\""\n'
            f'            cp "$RUNNER_TEMP/cargo-dist-$t/dist.exe" "{dest}/"\n'
            "          else\n"
            '            tar -xJf "$RUNNER_TEMP/dist.tar.xz" -C "$RUNNER_TEMP"\n'
            f'            cp "$RUNNER_TEMP/cargo-dist-$t/dist" "{dest}/"\n'
            "          fi\n"
            f'          echo "{dest}" >> "$GITHUB_PATH"\n')

    # What dist writes for .github/build-setup.yml, in build-local-artifacts.
    SETUP = '      - name: "Install uv"\n        uses: "o/r@x"\n'
    LOCAL_HEAD = ("  # Build them\n  build-local-artifacts:\n    needs:\n      - plan\n"
                  "    runs-on: ${{ matrix.runner }}\n    steps:\n")
    BUILD = "      - name: Build artifacts\n        run: |\n          dist build\n"
    LOCAL = LOCAL_HEAD + RUSTUP + SETUP + MATRIX + BUILD
    # What release-yml.sh adds for the Mac signing (ADR-0048).
    MAC = ("(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-')) && "
           "contains(join(matrix.targets, ','), '-apple-darwin')")
    # The offline book, built once for every build (ADR-0051).
    BOOK_JOB = ("  # The offline book (ADR-0051), built once on Linux for every build:\n"
                "  # the Unix one and the Windows one (release-yml.sh).\n"
                "  book:\n    uses: ./.github/workflows/book.yml\n    with:\n      artifact: book\n\n")
    BOOK_STEP = ("      - name: Fetch the book\n"
                 "        uses: actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333"
                 "\n        with:\n          name: book\n"
                 "          path: ${{ runner.temp }}/book\n")
    BOOK_ENV = ("          # The book of the job `book`, for this system (ADR-0051).\n"
                "          IRSYNC_BOOK_DIR: ${{ runner.temp }}/book/"
                "${{ runner.os == 'Windows' && 'windows' || 'unix' }}\n")
    LOCAL_HEAD_WRITTEN = (
        "  # Build them\n  build-local-artifacts:\n    needs:\n      - plan\n      - book\n"
        "    runs-on: ${{ matrix.runner }}\n    timeout-minutes: 60\n"
        "    # The signing secrets, for a Mac build of a release-* or candidate-*\n"
        "    # branch only (ADR-0048, release-yml.sh).\n"
        f"    environment: ${{{{ {MAC} && 'macos-signing' || '' }}}}\n    steps:\n")
    # What the build uses of its machine (#1103), never on a release branch.
    MONITOR_START = (
        "      - name: Start the resource monitor\n"
        "        if: ${{ !(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-')) }}\n"
        "        continue-on-error: true\n        shell: bash\n        run: |\n"
        '          echo "IRSYNC_CARGO_TIMINGS=1" >> "$GITHUB_ENV"\n'
        '          tools/ci-monitor.sh start --out "$RUNNER_TEMP/ci-monitor"\n')
    MONITOR_STOP = (
        "      - name: Stop the resource monitor\n"
        "        if: ${{ always() && !(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-')) }}\n"
        "        continue-on-error: true\n        shell: bash\n"
        '        run: tools/ci-monitor.sh stop --out "$RUNNER_TEMP/ci-monitor"\n'
        "      - name: Upload the resource measurements\n"
        "        if: always()\n        continue-on-error: true\n"
        "        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9\n"
        "        with:\n"
        "          name: ci-monitor-dist-${{ join(matrix.targets, '_') }}-${{ github.run_attempt }}\n"
        "          path: ${{ runner.temp }}/ci-monitor/\n"
        "          if-no-files-found: ignore\n          retention-days: 30\n")
    BUILD_WRITTEN = (
        BOOK_STEP + MONITOR_START
        + "      - name: Build artifacts\n"
        "        # ADR-0048: required on a Mac build of a release-* or candidate-*\n"
        "        # branch, empty elsewhere (packaging/dist/macos_signing.py). The secrets are\n"
        "        # empty without the macos-signing environment.\n"
        "        env:\n"
        + BOOK_ENV
        + f"          IRSYNC_MACOS_SIGNING: ${{{{ {MAC} && 'required' || '' }}}}\n"
        + "".join(f"          {n}: ${{{{ secrets.{n} }}}}\n" for n in (
            "CODESIGN_CERTIFICATE", "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY",
            "NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"))
        + "        run: |\n          dist build\n" + MONITOR_STOP)
    GLOBAL = "  build-global-artifacts:\n    steps:\n      - id: cargo-dist\n"

    # dist's trigger: by hand, with the tag.
    TRIGGER = ("on:\n  workflow_dispatch:\n    inputs:\n      tag:\n"
               "        description: Release Tag\n        required: true\n"
               "        default: dry-run\n        type: string\n")
    CALL = ("on:\n  # Only prerelease.yml calls it, as a dry run (#683, ADR-0045).\n"
            "  workflow_call:\n"
            "    inputs:\n      tag:\n        required: true\n        type: string\n")

    def run_script(self, mode, create_lines=1, cleanup_lines=1, local=LOCAL, global_=GLOBAL,
                   top=TOP_WRITE, plan=PLAN, trigger=TRIGGER):
        workflow = (top + trigger + "jobs:\n" + plan + local + global_ + "  host:\n" + self.CLEANUP * cleanup_lines
                    + self.CREATE * create_lines + "done\n")
        env = fake_env(self.bindir, FAKE_WORKFLOW=workflow)
        return run_program([RELEASE_YML, mode], cwd=self.repo, env=env,
                              capture_output=True, text=True)

    def test_write_lets_only_prerelease_call_it(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        text = self.read_repo(".github/workflows/release.yml")
        self.assertIn(self.CALL + "jobs:\n", text)
        self.assertNotIn("workflow_dispatch", text)

    def test_no_dispatch_trigger_fails(self):
        r = self.run_script("write", trigger="on:\n  push:\n")
        self.assertEqual(r.returncode, 1)
        self.assertIn("workflow_dispatch trigger", r.stderr)
        self.assertEqual(self.read_repo(".github/workflows/release.yml"), self.OLD)

    def test_write_gives_each_job_its_time_limit(self):
        plan = self.PLAN.replace("  plan:\n", '  plan:\n    runs-on: "ubuntu-22.04"\n')
        r = self.run_script("write", plan=plan)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('  plan:\n    runs-on: "ubuntu-22.04"\n    timeout-minutes: 15\n',
                      self.read_repo(".github/workflows/release.yml"))

    def test_a_job_without_a_time_limit_fails(self):
        local = self.LOCAL + "  surprise:\n    runs-on: ubuntu-latest\n"
        r = self.run_script("write", local=local)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no time limit for the job surprise", r.stderr)
        self.assert_untouched()

    def assert_untouched(self):
        self.assertEqual(self.read_repo("dist-workspace.toml"), self.CONFIG)
        self.assertEqual(self.read_repo(".github/workflows/release.yml"), self.OLD)

    PLAN_WRITTEN = ("  plan:\n    steps:\n      - name: Install dist\n"
                    + installed("$HOME/.cargo/bin", DIST_PINS) + "      - name: Cache dist\n")
    LOCAL_WRITTEN = (LOCAL_HEAD_WRITTEN + SETUP + "      - name: Install dist\n"
                     + installed("$RUNNER_TEMP/dist-bin", DIST_PINS) + BUILD_WRITTEN)
    WRITTEN = (TOP_READ + CALL + "jobs:\n" + PLAN_WRITTEN + BOOK_JOB + LOCAL_WRITTEN
               + GLOBAL.replace("      - id:", SETUP + "      - id:")
               + "  host:\n" + CLEANUP + COPY + STRIP + DRAFT + "done\n")

    def test_write_adds_draft_before_artifacts(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.read_repo(".github/workflows/release.yml"),
                         self.WRITTEN)
        self.assertEqual(self.read_repo("dist-workspace.toml"), self.CONFIG)

    def test_no_setup_step_fails(self):
        # dist did not put .github/build-setup.yml's step in, so there is
        # nothing to copy to build-global-artifacts.
        r = self.run_script("write", local="  build-local-artifacts:\n    steps:\n")
        self.assertEqual(r.returncode, 1)
        self.assertIn("'Install uv'", r.stderr)
        self.assert_untouched()

    def test_write_copies_every_setup_step(self):
        # .github/build-setup.yml has more than one step: the unzip stand-in
        # for Windows comes before uv (#572). All of them go to
        # build-global-artifacts, in order.
        self.write_repo(".github/build-setup.yml",
                        "- name: Put an unzip on PATH\n  run: x\n- name: Install uv\n  uses: o/r@x\n")
        setup = '      - name: "Put an unzip on PATH"\n        run: "x"\n' + self.SETUP
        local = self.LOCAL_HEAD + self.RUSTUP + setup + self.MATRIX + self.BUILD
        r = self.run_script("write", local=local)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("  build-global-artifacts:\n    steps:\n" + setup + "      - id: cargo-dist\n",
                      self.read_repo(".github/workflows/release.yml"))

    def test_setup_steps_apart_fail(self):
        self.write_repo(".github/build-setup.yml",
                        "- name: Put an unzip on PATH\n  run: x\n- name: Install uv\n  uses: o/r@x\n")
        local = ('  build-local-artifacts:\n    steps:\n      - name: "Put an unzip on PATH"\n'
                 '        run: "x"\n      - name: Other\n' + self.SETUP)
        r = self.run_script("write", local=local)
        self.assertEqual(r.returncode, 1)
        self.assertIn("not all in a row", r.stderr)
        self.assert_untouched()

    def test_every_build_waits_for_the_book(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        text = self.read_repo(".github/workflows/release.yml")
        self.assertIn(self.BOOK_JOB + "  build-local-artifacts:\n", text.replace("  # Build them\n", ""))
        self.assertIn("    needs:\n      - plan\n      - book\n", text)
        self.assertIn(self.BOOK_STEP + self.MONITOR_START + "      - name: Build artifacts\n", text)
        self.assertIn(self.BOOK_ENV, text)

    def test_no_needs_fails(self):
        local = self.LOCAL.replace("    needs:\n      - plan\n", "")
        r = self.run_script("write", local=local)
        self.assertEqual(r.returncode, 1)
        self.assertIn("needs", r.stderr)
        self.assert_untouched()

    def test_no_build_step_fails(self):
        # The Mac signing secrets go on dist's "Build artifacts" step (ADR-0048).
        r = self.run_script("write", local=self.LOCAL.replace(self.BUILD, ""))
        self.assertEqual(r.returncode, 1)
        self.assertIn("'Build artifacts' step", r.stderr)
        self.assert_untouched()

    def test_no_global_build_step_fails(self):
        r = self.run_script("write", global_="  build-global-artifacts:\n    steps:\n")
        self.assertEqual(r.returncode, 1)
        self.assertIn("build-global-artifacts", r.stderr)
        self.assert_untouched()

    def test_no_create_line_fails(self):
        r = self.run_script("write", create_lines=0)
        self.assertEqual(r.returncode, 1)
        self.assertIn("found 0", r.stderr)
        self.assert_untouched()

    def test_two_create_lines_fail(self):
        r = self.run_script("write", create_lines=2)
        self.assertEqual(r.returncode, 1)
        self.assertIn("found 2", r.stderr)
        self.assert_untouched()

    def test_write_copies_the_manifest_into_artifacts(self):
        # Right after dist's cleanup, so the attest step and the release see it.
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(self.CLEANUP + self.COPY, self.read_repo(".github/workflows/release.yml"))

    def test_write_strips_the_empty_line_from_the_checksums(self):
        # In the cleanup step too, so the attest step hashes the fixed file.
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(self.CLEANUP + self.COPY + self.STRIP,
                      self.read_repo(".github/workflows/release.yml"))

    def test_write_makes_the_top_level_permission_read_only(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        written = self.read_repo(".github/workflows/release.yml")
        self.assertTrue(written.startswith(self.TOP_READ), written)
        self.assertNotIn('"contents": "write"', written)

    def test_no_top_level_write_fails(self):
        for top in ["", self.TOP_WRITE * 2]:
            with self.subTest(top=top):
                r = self.run_script("write", top=top)
                self.assertEqual(r.returncode, 1)
                self.assertIn("top-level contents: write", r.stderr)
                self.assert_untouched()

    def test_dist_comes_from_a_checked_archive(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        written = self.read_repo(".github/workflows/release.yml")
        self.assertNotRegex(written, r"\| *(sh|bash|iex)\b")
        self.assertNotIn("installer.sh", written)
        self.assertNotIn("matrix.install_dist", written)
        self.assertIn(self.PLAN_WRITTEN, written)
        self.assertIn(self.LOCAL_WRITTEN, written)
        for pin in self.DIST_PINS.values():
            self.assertIn(f"sum={pin} ", written)

    def test_rustup_step_is_dropped(self):
        r = self.run_script("write")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("Install Rust", self.read_repo(".github/workflows/release.yml"))

    def test_no_hashes_for_the_dist_version_fails(self):
        self.write_repo("tools/dev-setup.py", self.dev_setup(version="9.9.8"))
        r = self.run_script("write")
        self.assertEqual(r.returncode, 1)
        self.assertIn("no hashes for cargo-dist 9.9.9", r.stderr)
        self.assert_untouched()

    def test_a_missing_pin_fails(self):
        pins = {t: s for t, s in self.DIST_PINS.items() if t != "aarch64-apple-darwin"}
        self.write_repo("tools/dev-setup.py", self.dev_setup(pins=pins))
        r = self.run_script("write")
        self.assertEqual(r.returncode, 1)
        self.assertIn("aarch64-apple-darwin", r.stderr)
        self.assert_untouched()

    def test_a_container_in_the_config_fails(self):
        # Without the rustup step, a build in a container would have no Rust.
        config = self.CONFIG + '[dist.github-custom-runners.x86_64-unknown-linux-musl]\ncontainer = "x"\n'
        self.write_repo("dist-workspace.toml", config)
        r = self.run_script("write")
        self.assertEqual(r.returncode, 1)
        self.assertIn("container", r.stderr)
        self.assertEqual(self.read_repo("dist-workspace.toml"), config)

    def test_a_changed_dist_install_fails(self):
        cases = {
            "plan": dict(plan=self.PLAN.replace("| sh", "| bash")),
            "matrix": dict(local=self.LOCAL.replace("matrix.install_dist.run", "x")),
            "rustup": dict(local=self.LOCAL.replace(self.RUSTUP, "")),
        }
        for name, kwargs in cases.items():
            with self.subTest(name):
                r = self.run_script("write", **kwargs)
                self.assertEqual(r.returncode, 1)
                self.assertIn("did dist change its template?", r.stderr)
                self.assert_untouched()

    def test_no_cleanup_line_fails(self):
        for n in [0, 2]:
            with self.subTest(cleanup_lines=n):
                r = self.run_script("write", cleanup_lines=n)
                self.assertEqual(r.returncode, 1)
                self.assertIn(f"found {n}", r.stderr)
                self.assertIn("dist-manifest.json", r.stderr)
                self.assert_untouched()

    def test_check_fails_with_a_diff(self):
        r = self.run_script("check")
        self.assertEqual(r.returncode, 1)
        self.assertIn("-old release.yml", r.stdout)
        self.assertIn("+" + self.DRAFT.rstrip("\n"), r.stdout)
        self.assert_untouched()

    def test_check_passes_after_write(self):
        self.assertEqual(self.run_script("write").returncode, 0)
        r = self.run_script("check")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.read_repo(".github/workflows/release.yml"),
                         self.WRITTEN)
        self.assertEqual(self.read_repo("dist-workspace.toml"), self.CONFIG)

    def test_dist_failure_restores_files(self):
        fake_program(self.bindir, "dist",
                     "import sys\nopen('.github/workflows/release.yml', 'w', newline='').write('junk\\n')\n"
                     "sys.exit(1)\n")
        r = self.run_script("write")
        self.assertNotEqual(r.returncode, 0)
        self.assert_untouched()

    def test_usage(self):
        r = self.run_script("nonsense")
        self.assertEqual(r.returncode, 2)


SIGN = os.path.join(SCRIPTS, "sign-release.sh")
MINISIGN_FIXTURES = os.path.join(HERE, "fixtures", "minisign")
TEST_KEY = os.path.join(MINISIGN_FIXTURES, "test.key")
TEST_PUB = os.path.join(MINISIGN_FIXTURES, "test.pub")
TEST_PQ_KEY = os.path.join(MINISIGN_FIXTURES, "test-pq.key")
TEST_PQ_PUB = os.path.join(MINISIGN_FIXTURES, "test-pq.pub")


def read_fixture(path):
    with open(path) as f:
        return f.read()


# The keys file of a release: an Ed25519 key and a post-quantum one
# (ADR-0076-minisign2-signatures).
TEST_KEYS = read_fixture(TEST_PUB) + read_fixture(TEST_PQ_PUB)
# A public key nobody has the secret key for.
OTHER_PUB = ("untrusted comment: some other key\n"
             "RWQBAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fICEiIyQlJico\n")


COMMIT = "0123abcd" * 5


def release_targets():
    import tomllib
    with open(os.path.join(ROOT, "dist-workspace.toml"), "rb") as f:
        return tomllib.load(f)["dist"]["targets"]


def sha256(text):
    import hashlib
    return hashlib.sha256(text.encode()).hexdigest()


class SignTests(FakeGh):
    """sign-release.sh, with fake gh and minisign (fake_minisign.py)."""

    REAL_MINISIGN = None

    def setUp(self):
        super().setUp()
        bindir = os.path.join(self.tmp, "bin")
        fake_from_file(bindir, "minisign", os.path.join(HERE, "fake_minisign.py"))
        self.minisign_log = os.path.join(self.tmp, "minisign.log")
        open(self.minisign_log, "w", encoding="utf-8", newline="\n").close()
        keys_file = os.path.join(self.tmp, "release-keys.pub")
        with open(keys_file, "w", encoding="utf-8", newline="\n") as f:
            f.write(TEST_KEYS)
        self.env.update(FAKE_MINISIGN_LOG=self.minisign_log, IRSYNC_SIGN_KEYS_FILE=keys_file)
        if self.REAL_MINISIGN:
            self.env["FAKE_MINISIGN_REAL"] = self.REAL_MINISIGN
        self.files = {}
        for t in release_targets():
            ext = "zip" if t.endswith("-windows-msvc") else "tar.xz"
            self.files[f"irsync-{t}.{ext}"] = f"archive for {t}"
        self.files["source.tar.gz"] = "source"
        for name in list(self.files):
            self.files[name + ".sha256"] = f"{sha256(self.files[name])} *{name}\n"
        self.files["irsync-installer.sh"] = "#!/bin/sh\n"
        self.files["irsync-installer.ps1"] = "param()\n"
        self.files["irsync.rb"] = "class Irsync\nend\n"
        self.files["dist-manifest.json"] = "{}"
        self.files["sha256.sum"] = "".join(
            f"{sha256(c)} *{n}\n" for n, c in self.files.items()
            if not n.endswith(".sha256")) + "\n"
        self.release = {"body": "", "isDraft": True, "isPrerelease": False, "databaseId": 42,
                        "targetCommitish": COMMIT, "immutable": False,
                        "assets": dict(self.files)}
        self.tags = []
        self.extra_state = {"keys_at_commit": TEST_KEYS, "attested_commit": COMMIT,
                            "attested_ref": "refs/heads/release-1.2"}

    def sign(self, *opts, answer="y\n", version="1.2.3", keys=None, publish=True):
        self.set_state(releases={f"v{version}": self.release}, tags=self.tags,
                       generated="", **self.extra_state)
        open(self.minisign_log, "w", encoding="utf-8", newline="\n").close()
        if keys is not None:
            path = os.path.join(self.tmp, "keys.pub")
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(keys)
            self.env["IRSYNC_SIGN_KEYS_FILE"] = path
            self.set_state(**dict(self.state(), keys_at_commit=keys))
        if publish:
            opts = ("--publish", *opts)
        return run_program([SIGN, "--key", TEST_KEY, "--pq-key", TEST_PQ_KEY, *opts, version],
                           env=self.env, input=answer, capture_output=True, text=True)

    def signatures(self):
        """The names of the signatures every release file must get."""
        return sorted(n + s for n in self.files for s in (".minisig", ".minisig2"))

    def calls(self, *prefix):
        return [c for c in self.state().get("calls", []) if c[:len(prefix)] == list(prefix)]

    def minisign_calls(self):
        with open(self.minisign_log) as f:
            return [json.loads(l) for l in f]

    def signing_calls(self):
        return [c for c in self.minisign_calls() if c[0] == "-S"]

    def uploaded(self):
        return [os.path.basename(a) for c in self.calls("release", "upload")
                for a in c[3:] if not a.startswith("-")]

    def assert_refused(self, r, *words):
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        for w in words:
            self.assertIn(w, r.stderr)

    def assert_nothing_signed(self):
        self.assertEqual(self.signing_calls(), [])
        self.assertEqual(self.calls("release", "upload"), [])
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])

    def test_signs_uploads_publishes_and_distributes(self):
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(COMMIT, r.stdout)
        for name in self.files:
            self.assertIn(name, r.stdout)
        # Twice: the post-quantum key first, then the Ed25519 one.
        signing = self.signing_calls()
        self.assertEqual([c[c.index("-s") + 1] for c in signing], [TEST_PQ_KEY, TEST_KEY])
        for call in signing:
            self.assertEqual(call[call.index("-t") + 1], "irsync v1.2.3")
            self.assertEqual(sorted(os.path.basename(f) for f in call[call.index("-m") + 1:]),
                             sorted(self.files))
        upload = self.calls("release", "upload")
        self.assertEqual(len(upload), 1)
        self.assertEqual(upload[0][2], "v1.2.3")
        self.assertIn("--clobber", upload[0])
        self.assertEqual(sorted(self.uploaded()), self.signatures())
        calls = self.state()["calls"]
        patch = calls.index(["api", "-X", "PATCH", "repos/irsync-dev/irsync/releases/42",
                             "-F", "draft=false", "-f", "make_latest=legacy"])
        self.assertLess(calls.index(upload[0]), patch)
        distribute = calls.index(["workflow", "run", "release-distribute.yml", "--ref", "v1.2.3",
                              "-f", "tag=v1.2.3"])
        self.assertLess(patch, distribute)
        # Then it rebuilds the staging site: the tag exists now, so the site
        # build reads the release from it.
        site = calls.index(["run", "list", "--workflow", "site.yml", "--branch", "main",
                            "--event", "push", "--limit", "1", "--json", "databaseId",
                            "--jq", ".[0].databaseId // empty"])
        rerun = calls.index(["run", "rerun", "7001"])
        self.assertLess(distribute, site)
        self.assertLess(site, rerun)
        self.assertEqual(calls[-1], calls[rerun])
        self.assertIn("Rebuilding the staging site (run 7001), so it shows v1.2.3 as published.\n",
                      r.stdout)
        # It says how to move main past the release (ADR-0047), before the
        # site: that step needs a pull request of its own.
        dev = r.stdout.index("  .github/scripts/bump-version.sh --dev\n")
        self.assertIn("main", r.stdout[:dev].splitlines()[-1])
        self.assertLess(dev, r.stdout.index("Rebuilding the staging site"))
        # It ends by saying how to promote the site; it does not start it.
        self.assertTrue(r.stdout.endswith(
            "To put v1.2.3 on irsync.org: wait for that run, check that https://dev.irsync.org/ shows it, then run:\n"
            "  gh workflow run site.yml --ref main\n"), r.stdout)

    def test_publish_survives_a_failed_site_rerun(self):
        # The release is published by then: a site that cannot be rebuilt is
        # a message, not a failure.
        self.extra_state["site_rerun_fails"] = True
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(self.state()["releases"]["v1.2.3"]["isDraft"])
        self.assertIn("Could not rebuild the staging site.", r.stdout)
        self.assertIn("gh run rerun", r.stdout)
        self.assertNotIn("Rebuilding the staging site", r.stdout)
        self.assertTrue(r.stdout.endswith(
            "To put v1.2.3 on irsync.org: wait for that run, check that https://dev.irsync.org/ shows it, then run:\n"
            "  gh workflow run site.yml --ref main\n"), r.stdout)

    def test_publish_survives_no_site_run(self):
        self.extra_state["no_site_run"] = True
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.calls("run", "rerun"), [])
        self.assertIn("Could not rebuild the staging site.", r.stdout)
        self.assertTrue(r.stdout.endswith(
            "To put v1.2.3 on irsync.org: wait for that run, check that https://dev.irsync.org/ shows it, then run:\n"
            "  gh workflow run site.yml --ref main\n"), r.stdout)
        rel = self.state()["releases"]["v1.2.3"]
        self.assertFalse(rel["isDraft"])
        for name in self.files:
            # By line: minisign on Windows ends its lines in CR LF.
            self.assertIn("trusted comment: irsync v1.2.3",
                          rel["assets"][name + ".minisig"].splitlines())

    def test_publishes_with_make_latest_legacy(self):
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.state()["patched"], {"draft": "false", "make_latest": "legacy"})
        self.assertEqual(self.calls("release", "edit"), [])

    def test_refuses_published_release(self):
        self.release["isDraft"] = False
        r = self.sign()
        self.assert_refused(r, "not a draft",
                            "gh workflow run release-distribute.yml --ref v1.2.3 -f tag=v1.2.3")
        self.assertEqual(self.calls("release", "download"), [])
        self.assert_nothing_signed()

    def test_refuses_missing_release(self):
        self.set_state(releases={}, tags=[])
        r = run_program([SIGN, "--pq-key", TEST_PQ_KEY, "1.2.3"], env=self.env, input="y\n",
                           capture_output=True, text=True)
        self.assert_refused(r, "v1.2.3")
        self.assert_nothing_signed()

    def test_refuses_missing_file(self):
        del self.release["assets"]["irsync.rb"]
        r = self.sign()
        self.assert_refused(r, "missing", "irsync.rb")
        self.assert_nothing_signed()

    def test_refuses_extra_file(self):
        self.release["assets"]["notes.txt"] = "hello"
        r = self.sign()
        self.assert_refused(r, "notes.txt")
        self.assert_nothing_signed()

    def test_refuses_signature_of_unknown_file(self):
        self.release["assets"]["notes.txt.minisig"] = "old"
        r = self.sign()
        self.assert_refused(r, "notes.txt.minisig")
        self.assert_nothing_signed()

    def test_refuses_checksum_mismatch(self):
        target = release_targets()[0]
        cases = [
            # The tarball no longer matches its .sha256 nor sha256.sum.
            (f"irsync-{target}.tar.xz", "changed", f"irsync-{target}.tar.xz"),
            # Only sha256.sum is wrong.
            ("sha256.sum", self.files["sha256.sum"].replace(
                sha256(self.files["irsync.rb"]), sha256("other")), "irsync.rb"),
            # Only the .sha256 file is wrong.
            ("source.tar.gz.sha256", f"{sha256('other')} *source.tar.gz\n", "source.tar.gz"),
        ]
        for name, content, named in cases:
            with self.subTest(name=name):
                self.release["assets"] = dict(self.files, **{name: content})
                r = self.sign()
                self.assert_refused(r, "checksum", named)
                self.assert_nothing_signed()

    def test_refuses_failed_attestation(self):
        self.extra_state["bad_attestations"] = ["irsync.rb"]
        r = self.sign()
        self.assert_refused(r, "attestation", "irsync.rb")
        self.assert_nothing_signed()
        attest = self.calls("attestation", "verify")
        self.assertIn(["--repo", "irsync-dev/irsync", "--signer-workflow",
                       "irsync-dev/irsync/.github/workflows/release-gate.yml",
                       "--source-digest", COMMIT, "--source-ref", "refs/heads/release-1.2",
                       "--deny-self-hosted-runners"],
                      [c[3:] for c in attest])

    def add_tier3(self, target="x86_64-unknown-freebsd", checksum=True):
        name = f"irsync-{target}.tar.xz"
        self.release["assets"][name] = f"tarball for {target}"
        if checksum:
            self.release["assets"][name + ".sha256"] = f"{sha256(f'tarball for {target}')}  {name}\n"
        return name

    def test_signs_tier3_tarballs_attested_by_release_extra(self):
        name = self.add_tier3()
        r = self.sign(publish=False)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        signed = [os.path.basename(f) for f in
                  self.signing_calls()[0][self.signing_calls()[0].index("-m") + 1:]]
        self.assertIn(name, signed)
        self.assertIn(name + ".sha256", signed)
        signer = {os.path.basename(c[2]): c[c.index("--signer-workflow") + 1]
                  for c in self.calls("attestation", "verify")}
        extra = "irsync-dev/irsync/.github/workflows/release-extra.yml"
        gate = "irsync-dev/irsync/.github/workflows/release-gate.yml"
        self.assertEqual(signer[name], extra)
        self.assertEqual(signer[name + ".sha256"], extra)
        self.assertEqual({signer[f] for f in self.files}, {gate})

    def test_refuses_a_tier3_tarball_without_its_checksum(self):
        self.add_tier3(checksum=False)
        r = self.sign()
        self.assert_refused(r, "missing these files", "irsync-x86_64-unknown-freebsd.tar.xz.sha256")
        self.assert_nothing_signed()

    def test_refuses_a_tier3_tarball_that_does_not_match(self):
        name = self.add_tier3()
        self.release["assets"][name] = "changed"
        r = self.sign()
        self.assert_refused(r, "checksum", name)
        self.assert_nothing_signed()

    def test_attestation_must_name_the_commit_and_release_branch(self):
        for key, value in [("attested_commit", "f" * 40),
                           ("attested_ref", "refs/heads/some-branch")]:
            with self.subTest(key=key):
                self.extra_state[key] = value
                r = self.sign()
                self.assert_refused(r, "attestation")
                self.assert_nothing_signed()
                del self.extra_state[key]

    def test_commit_must_be_a_full_sha(self):
        for commit in ["0123abcd", "main", "0123ABCD" * 5]:
            with self.subTest(commit=commit):
                self.release["targetCommitish"] = commit
                r = self.sign()
                self.assert_refused(r, "full commit id")
                self.assertEqual(self.calls("release", "download"), [])
                self.assert_nothing_signed()

    def test_commit_must_be_on_the_release_branch(self):
        for version, branch in [("1.2.3", "release-1.2"), ("1.3.0", "release-1.3")]:
            for status in ["identical", "ahead"]:
                with self.subTest(version=version, status=status):
                    self.extra_state.update(compare=status,
                                            attested_ref=f"refs/heads/{branch}")
                    r = self.sign(version=version, publish=False)
                    self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
                    self.assertEqual(self.calls("api")[0][1],
                                     f"repos/irsync-dev/irsync/compare/{COMMIT}...{branch}")
            for status in ["behind", "diverged"]:
                with self.subTest(version=version, status=status):
                    self.extra_state["compare"] = status
                    r = self.sign(version=version)
                    self.assert_refused(r, COMMIT, branch, status)
                    self.assertEqual(self.calls("release", "download"), [])
                    self.assert_nothing_signed()

    def test_keys_must_match_the_commit(self):
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(["api", f"repos/irsync-dev/irsync/contents/packaging/signing/"
                       f"release-keys.pub?ref={COMMIT}", "--jq", ".content | @base64d"],
                      self.calls("api"))
        self.extra_state["keys_at_commit"] = OTHER_PUB
        r = self.sign()
        self.assert_refused(r, "not the same", COMMIT)
        self.assertEqual(self.calls("release", "download"), [])
        self.assert_nothing_signed()

    def test_keys_file_missing_at_the_commit(self):
        del self.extra_state["keys_at_commit"]
        r = self.sign()
        self.assert_refused(r, "release-keys.pub", COMMIT)
        self.assert_nothing_signed()

    def test_answer_no_signs_nothing(self):
        for answer in ["n\n", "\n", ""]:
            with self.subTest(answer=answer):
                r = self.sign(answer=answer)
                self.assert_refused(r)
                self.assertIn("Sign these files? [y/N]", r.stdout + r.stderr)
                self.assert_nothing_signed()

    def test_without_publish_stops_after_upload(self):
        r = self.sign(publish=False)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        # The key's path as bash's printf %q writes it: a backslash (Windows) doubled.
        key = TEST_KEY.replace("\\", "\\\\")
        pq_key = TEST_PQ_KEY.replace("\\", "\\\\")
        self.assertIn(f"--key {key} --pq-key {pq_key} --publish 1.2.3", r.stdout)
        self.assertEqual(sorted(self.uploaded()), self.signatures())
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])
        self.assertTrue(self.state()["releases"]["v1.2.3"]["isDraft"])
        self.assertNotIn("irsync.org", r.stdout)
        self.assertEqual(self.calls("run"), [])

    def test_replaces_stale_signatures(self):
        self.release["assets"]["irsync.rb.minisig"] = "stale"
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("--clobber", self.calls("release", "upload")[0])
        self.assertIn("irsync.rb.minisig", self.uploaded())
        new = self.state()["releases"]["v1.2.3"]["assets"]["irsync.rb.minisig"]
        self.assertIn("trusted comment: irsync v1.2.3", new.splitlines())

    def test_reads_is_immutable_before_signing(self):
        # An old gh does not know isImmutable; it must fail in step 2.
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        first = self.calls("release", "view")[0]
        self.assertIn("isImmutable", first[first.index("--json") + 1].split(","))

    def test_checksum_on_a_last_line_without_newline(self):
        lines = [l for l in self.files["sha256.sum"].splitlines() if l]
        good = "\n".join(lines)
        bad = "\n".join(lines[:-1] + [f"{sha256('other')} {lines[-1].split()[1]}"])
        named = lines[-1].split()[1].lstrip("*")
        with self.subTest("good"):
            self.release["assets"] = dict(self.files, **{"sha256.sum": good})
            r = self.sign(publish=False)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        with self.subTest("bad"):
            self.release["assets"] = dict(self.files, **{"sha256.sum": bad})
            r = self.sign()
            self.assert_refused(r, "checksum", named)
            self.assert_nothing_signed()

    def test_verifies_prehashed_only(self):
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        verify = [c for c in self.minisign_calls() if c[0] == "-V"]
        self.assertTrue(verify)
        for c in verify:
            self.assertIn("-H", c)

    def test_refuses_publish_when_an_asset_is_swapped(self):
        target = release_targets()[0]
        for name in [f"irsync-{target}.tar.xz", "sha256.sum.minisig"]:
            with self.subTest(name=name):
                self.extra_state["swap_on_upload"] = {name: "swapped"}
                r = self.sign()
                self.assert_refused(r, name, "not the ones that were signed", "still a draft")
                self.assertEqual(self.calls("api", "-X", "PATCH"), [])
                self.assertEqual(self.calls("workflow"), [])

    def test_refuses_publish_when_an_asset_is_added(self):
        self.extra_state["swap_on_upload"] = {"notes.txt": "hello"}
        r = self.sign()
        self.assert_refused(r, "not the ones that were signed")
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])

    def test_refuses_publish_when_the_release_changed(self):
        self.extra_state["new_id_on_upload"] = 43
        r = self.sign()
        self.assert_refused(r, "release 43, not 42")
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])

    def test_no_distribute_when_an_asset_changed_on_publish(self):
        self.extra_state["swap_on_publish"] = {"irsync.rb": "swapped"}
        r = self.sign()
        self.assert_refused(r, "irsync.rb", "release-distribute.yml has not been started")
        self.assertEqual(len(self.calls("api", "-X", "PATCH")), 1)
        self.assertEqual(self.calls("workflow"), [])

    def test_refuses_publish_when_a_signature_is_missing(self):
        self.extra_state["drop_upload"] = ["irsync.rb.minisig"]
        r = self.sign()
        self.assert_refused(r, "irsync.rb.minisig")
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])

    def sign_without_key(self, minisign_version):
        """sign(), but with no --key: minisign's default key, in a home
        directory of its own, and the fake minisign saying it is
        minisign_version."""
        if self.REAL_MINISIGN:
            self.skipTest("the fake minisign's version only")
        home = os.path.join(self.tmp, "home")
        os.makedirs(os.path.join(home, ".minisign"), exist_ok=True)
        shutil.copy(TEST_KEY, os.path.join(home, ".minisign", "minisign.key"))
        shutil.copy(TEST_PQ_KEY, os.path.join(home, ".minisign", "minisign2.key"))
        self.env.update(HOME=home, USERPROFILE=home, FAKE_MINISIGN_VERSION=minisign_version)
        self.set_state(releases={"v1.2.3": self.release}, tags=self.tags, generated="",
                       **self.extra_state)
        return run_program([SIGN, "--publish", "1.2.3"], env=self.env, input="y\n",
                           capture_output=True, text=True)

    def test_default_keys(self):
        # Without --key, minisign 2 is told -E, for its Ed25519 key. The
        # post-quantum key is always named, its default too, so that a
        # missing one can't quietly become the Ed25519 key.
        r = self.sign_without_key("minisign 2.0.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        pq, ed = self.signing_calls()
        self.assertEqual(os.path.basename(pq[pq.index("-s") + 1]), "minisign2.key")
        self.assertNotIn("-E", pq)
        self.assertIn("-E", ed)
        self.assertNotIn("-s", ed)
        self.assertEqual(sorted(self.uploaded()), self.signatures())

    def test_a_key_file_gets_no_e_flag(self):
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        for call in self.signing_calls():
            self.assertNotIn("-E", call)

    def test_old_minisign_refused(self):
        # minisign 0.x can't make the post-quantum signatures.
        for version in ("minisign 0.12", "minisign 0.9", "something else"):
            with self.subTest(version=version):
                r = self.sign_without_key(version)
                self.assertEqual(r.returncode, 1)
                self.assertIn("needs minisign 2 or newer", r.stderr)
                self.assertEqual(self.signing_calls(), [])

    def test_missing_post_quantum_key_refused(self):
        r = run_program([SIGN, "--key", TEST_KEY, "--pq-key", os.path.join(self.tmp, "none.key"),
                         "1.2.3"], env=self.env, input="y\n", capture_output=True, text=True)
        self.assert_refused(r, "none.key", "--pq-key")
        self.assertEqual(self.signing_calls(), [])
        self.assertEqual(self.state().get("calls", []), [])

    def run_with_keys(self, key, pq_key):
        self.set_state(releases={"v1.2.3": self.release}, tags=self.tags, generated="",
                       **self.extra_state)
        return run_program([SIGN, "--key", key, "--pq-key", pq_key, "--publish", "1.2.3"],
                           env=self.env, input="y\n", capture_output=True, text=True)

    def test_keys_given_the_wrong_way_round_still_sign_both_kinds(self):
        # The key file decides what minisign writes, so each kind still
        # gets its file, checked against a key of its kind.
        r = self.run_with_keys(TEST_PQ_KEY, TEST_KEY)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(sorted(self.uploaded()), self.signatures())

    def test_one_kind_of_key_alone_refused(self):
        for key, missing in [(TEST_KEY, ".minisig2"), (TEST_PQ_KEY, ".minisig")]:
            with self.subTest(missing=missing):
                r = self.run_with_keys(key, key)
                self.assert_refused(r, f"minisign wrote no irsync", missing,
                                    "Nothing was uploaded")
                self.assertEqual(self.calls("release", "upload"), [])
                self.assertEqual(self.calls("api", "-X", "PATCH"), [])

    def test_keys_file_without_the_post_quantum_key_refused(self):
        r = self.sign(keys=read_fixture(TEST_PUB))
        self.assert_refused(r, ".minisig2 does not verify", "--pq-key")
        self.assertEqual(self.calls("release", "upload"), [])

    def test_replaces_stale_post_quantum_signatures(self):
        self.release["assets"]["irsync.rb.minisig2"] = "stale"
        r = self.sign()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        new = self.state()["releases"]["v1.2.3"]["assets"]["irsync.rb.minisig2"]
        self.assertIn("trusted comment: irsync v1.2.3", new.splitlines())

    def test_post_quantum_signature_of_a_stray_file_refused(self):
        self.release["assets"]["notes.txt.minisig2"] = "old"
        r = self.sign()
        self.assert_refused(r, "notes.txt.minisig2")
        self.assert_nothing_signed()

    def test_refuses_publish_when_a_post_quantum_signature_is_missing(self):
        self.extra_state["drop_upload"] = ["irsync.rb.minisig2"]
        r = self.sign()
        self.assert_refused(r, "irsync.rb.minisig2")
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])

    def test_wrong_key_refused(self):
        r = self.sign(keys=OTHER_PUB)
        self.assert_refused(r, "does not verify")
        self.assertEqual(self.calls("release", "upload"), [])
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])

    def test_any_key_in_the_keys_file_will_do(self):
        r = self.sign(keys=OTHER_PUB + TEST_KEYS)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_refuses_publish_when_tag_exists(self):
        self.tags = ["v1.2.3"]
        r = self.sign()
        self.assert_refused(r, "v1.2.3", "tag")
        self.assertEqual(self.calls("api", "-X", "PATCH"), [])
        self.assertEqual(self.calls("workflow"), [])

    def test_no_distribute_unless_immutable(self):
        self.extra_state["not_immutable"] = True
        r = self.sign()
        self.assert_refused(r, "immutable")
        self.assertEqual(len(self.calls("api", "-X", "PATCH")), 1)
        self.assertEqual(self.calls("workflow"), [])
        self.assertNotIn("irsync.org", r.stdout)
        self.assertEqual(self.calls("run"), [])

    def test_bad_version_fails_before_gh(self):
        for version in ["v1.2.3", "1.2", "1.2.3;id"]:
            with self.subTest(version=version):
                r = self.sign(version=version)
                self.assertNotEqual(r.returncode, 0)
                self.assertEqual(self.state().get("calls", []), [])
                self.assertEqual(self.minisign_calls(), [])

    def test_usage(self):
        for args in [[], ["--bogus", "1.2.3"], ["1.2.3", "1.2.4"], ["--key"], ["--pq-key"],
                     ["--no-publish", "1.2.3"]]:
            with self.subTest(args=args):
                r = run_program([SIGN, *args], env=self.env, capture_output=True, text=True)
                self.assertEqual(r.returncode, 2)


def real_minisign():
    path = shutil.which("minisign")
    if not path:
        return None
    r = run_program([path, "-v"], capture_output=True, text=True)
    m = re.match(r"minisign (\d+)\.(\d+)", r.stdout + r.stderr)
    # minisign 2 or newer: it makes both kinds of signature
    # (ADR-0076-minisign2-signatures).
    return path if m and int(m[1]) >= 2 else None


class RealMinisignSignTests(SignTests):
    """The same tests, with the real minisign doing the signing and checking.

    They skip without minisign 2 or newer, but fail when the CI
    environment variable is set, as on GitHub, so CI can't pass without
    running them.
    """

    REAL_MINISIGN = real_minisign()

    def setUp(self):
        if not self.REAL_MINISIGN:
            if os.environ.get("CI"):
                self.fail("needs minisign 2 or newer on PATH (CI is set, so this fails "
                          "instead of skipping)")
            self.skipTest("needs minisign 2 or newer")
        super().setUp()



class PromoteTests(FakeGh):
    """promote-check.sh: the prerelease run the gate releases (ADR-0045)."""
    SHA = "a" * 40
    OLD = "b" * 40
    RUN = 4242
    TARGETS = ["aarch64-apple-darwin", "x86_64-unknown-linux-musl"]
    WANT = (["artifacts-plan-dist-manifest", "artifacts-build-global", "cargo-dist-cache"]
            + [f"artifacts-build-local-{t}" for t in TARGETS])

    def setUp(self):
        super().setUp()
        self.dir = tempfile.mkdtemp(prefix="promote-")
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)
        with open(os.path.join(self.dir, "dist-workspace.toml"), "w", encoding="utf-8", newline="\n") as f:
            f.write("[dist]\ntargets = [" + ", ".join(f'"{t}"' for t in self.TARGETS) + "]\n")

    def good_run(self, **kw):
        return {"id": self.RUN, "event": "workflow_dispatch",
                "path": ".github/workflows/prerelease.yml", "status": "completed",
                "conclusion": "success", "head_sha": self.SHA, "head_branch": "release-1.3", **kw}

    def promote(self, run="", run_info=None, artifacts=None, tip=None, listed=None, **state):
        info = self.good_run() if run_info is None else run_info
        if artifacts is None:
            artifacts = [{"name": n, "run": self.RUN} for n in self.WANT]
        self.set_state(**{"releases": {}, "tags": [],
                          "run_ids": {str(self.RUN): info},
                          "workflow_runs": [info] if listed is None else listed,
                          "artifacts": artifacts,
                          "refs": {"release-1.3": tip or self.SHA}, **state})
        return self.run_script(PROMOTE, "v1.3.0", "release-1.3", self.SHA, run, cwd=self.dir)

    def assert_refused(self, r, *words):
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertEqual(r.stdout, "")
        for w in words:
            self.assertIn(w, r.stderr)

    def test_takes_the_newest_green_run_of_the_tip(self):
        r = self.promote()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, f"run={self.RUN}\n")
        listed = [c for c in self.state()["calls"] if "workflows/prerelease.yml/runs" in " ".join(c)]
        self.assertEqual(len(listed), 1)
        self.assertIn(f"?status=success&head_sha={self.SHA}", " ".join(listed[0]))

    def test_takes_the_run_of_a_candidate(self):
        # release-prepare.yml moved release-1.3 to the candidate's commit.
        for name in ["candidate-1.3-20261231", "candidate-1.3-20261231-2"]:
            for run in ["", str(self.RUN)]:
                with self.subTest(name=name, run=run):
                    r = self.promote(run=run, run_info=self.good_run(head_branch=name))
                    self.assertEqual((r.returncode, r.stdout), (0, f"run={self.RUN}\n"), r.stderr)

    def test_other_branches_at_the_same_commit_do_not_count(self):
        for name in ["candidate-1.30-20261231", "candidate-1.3-x", "main", "candidate-1.3", None]:
            with self.subTest(name=name):
                info = self.good_run(head_branch=name)
                self.assert_refused(self.promote(run_info=info), "No green prerelease run")
                self.assert_refused(self.promote(run=str(self.RUN), run_info=info), "ran on")

    def test_takes_a_run_by_id(self):
        r = self.promote(run=str(self.RUN), listed=[])
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, f"run={self.RUN}\n")
        self.assertFalse([c for c in self.state()["calls"] if "/runs?" in " ".join(c)])

    def test_no_green_run_of_the_tip(self):
        self.assert_refused(self.promote(listed=[]), "No green prerelease run of release-1.3",
                            "gh workflow run prerelease.yml --ref release-1.3")

    def test_run_id_must_be_a_number(self):
        for run in ["12a", "-1", "1 2", "$(x)"]:
            self.assert_refused(self.promote(run=run), "is not a run id")

    def test_unknown_run(self):
        self.assert_refused(self.promote(run="999"), "Could not read")

    def test_run_of_another_workflow(self):
        r = self.promote(run=str(self.RUN), run_info=self.good_run(path=".github/workflows/ci.yml"))
        self.assert_refused(r, "is a run of .github/workflows/ci.yml, not of "
                               ".github/workflows/prerelease.yml")

    def test_run_that_failed(self):
        for conclusion in ["failure", "cancelled", None]:
            info = self.good_run(conclusion=conclusion,
                                 status="in_progress" if conclusion is None else "completed")
            self.assert_refused(self.promote(run=str(self.RUN), run_info=info), "did not succeed")

    def test_run_of_another_branch(self):
        r = self.promote(run=str(self.RUN), run_info=self.good_run(head_branch="main"))
        self.assert_refused(r, "ran on main, not on release-1.3")

    def test_run_of_another_commit(self):
        r = self.promote(run=str(self.RUN), run_info=self.good_run(head_sha=self.OLD))
        self.assert_refused(r, f"built {self.OLD}, but the gate runs on {self.SHA}")

    def test_branch_moved_on(self):
        self.assert_refused(self.promote(tip=self.OLD),
                            f"release-1.3 moved on to {self.OLD} since the gate started")

    def test_expired_files(self):
        artifacts = [{"name": n, "run": self.RUN, "expired": n == "artifacts-build-global"}
                     for n in self.WANT]
        self.assert_refused(self.promote(artifacts=artifacts), "have expired",
                            "artifacts-build-global", "90 days")

    def test_missing_files(self):
        artifacts = [{"name": n, "run": self.RUN} for n in self.WANT
                     if n != "artifacts-build-local-x86_64-unknown-linux-musl"]
        self.assert_refused(self.promote(artifacts=artifacts),
                            "lacks files a release is made from: "
                            "artifacts-build-local-x86_64-unknown-linux-musl")

    def test_extra_files_are_fine(self):
        artifacts = ([{"name": n, "run": self.RUN} for n in self.WANT]
                     + [{"name": "ci-passed-x", "run": self.RUN, "expired": True}])
        self.assertEqual(self.promote(artifacts=artifacts).returncode, 0)

    def test_failed_lookup_stops(self):
        for endpoint in ["actions/workflows/", "actions/runs/", "git/ref/"]:
            self.assert_refused(self.promote(api_fails=[endpoint]), "Could not read")

    def test_odd_arguments(self):
        self.set_state(releases={}, tags=[])
        for args in [("v1.3", "release-1.3", self.SHA, ""),
                     ("v1.3.0", "main", self.SHA, ""),
                     ("v1.3.0", "release-1.3", "abc", "")]:
            r = self.run_script(PROMOTE, *args, cwd=self.dir)
            self.assertEqual(r.returncode, 1, args)
        r = self.run_script(PROMOTE, "v1.3.0", "release-1.3", self.SHA, cwd=self.dir)
        self.assertEqual(r.returncode, 2)


class ReleaseExtraTests(FakeGh):
    """release-extra.sh: which Tier 3 tarballs go onto a draft, and its notes
    section (ADR-0045)."""
    SHA = "a" * 40
    OLD = "b" * 40
    RUN = 5151
    ALL = ["x86_64-apple-darwin", "x86_64-unknown-freebsd", "aarch64-unknown-freebsd"]

    def good_run(self, **kw):
        return {"id": self.RUN, "event": "workflow_dispatch",
                "path": ".github/workflows/prerelease-extra.yml", "status": "completed",
                "conclusion": "success", "head_sha": self.SHA, "head_branch": "release-1.3", **kw}

    def state_for(self, built=None, assets=(), draft=True, commit=None, run_info=None,
                  listed=None, body="Notes.\n", **state):
        info = self.good_run() if run_info is None else run_info
        built = self.ALL if built is None else built
        self.set_state(**{
            "releases": {"v1.3.0": {"body": body, "isDraft": draft, "isPrerelease": False,
                                    "targetCommitish": commit or self.SHA,
                                    "assets": {a: "x" for a in assets}}},
            "tags": [], "run_ids": {str(self.RUN): info},
            "workflow_runs": [info] if listed is None else listed,
            "artifacts": [{"name": f"irsync-{t}", "run": self.RUN} for t in built], **state})

    def check(self, run="", branch="release-1.3", **state):
        self.state_for(**state)
        return self.run_script(EXTRA, "check", "1.3.0", branch, self.SHA, run)

    def outputs(self, r):
        self.assertEqual(r.returncode, 0, r.stderr)
        return dict(l.split("=", 1) for l in r.stdout.splitlines())

    def assert_refused(self, r, *words):
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertEqual(r.stdout, "")
        for w in words:
            self.assertIn(w, r.stderr)

    def test_adds_every_tarball_of_the_newest_green_run(self):
        out = self.outputs(self.check())
        self.assertEqual(out, {"tag": "v1.3.0", "run": str(self.RUN),
                               "targets": " ".join(self.ALL), "skipped": ""})

    def test_adds_only_what_the_run_built(self):
        out = self.outputs(self.check(built=["x86_64-unknown-freebsd"]))
        self.assertEqual(out["targets"], "x86_64-unknown-freebsd")
        self.assertEqual(out["skipped"], "x86_64-apple-darwin aarch64-unknown-freebsd")

    def test_expired_tarball_is_skipped(self):
        self.state_for()
        s = self.state()
        s["artifacts"][0]["expired"] = True
        self.set_state(**s)
        r = self.run_script(EXTRA, "check", "1.3.0", "release-1.3", self.SHA, "")
        self.assertEqual(self.outputs(r)["skipped"], "x86_64-apple-darwin")

    def test_leaves_out_what_the_draft_has(self):
        out = self.outputs(self.check(assets=["irsync-x86_64-apple-darwin.tar.xz"]))
        self.assertEqual(out["targets"], "x86_64-unknown-freebsd aarch64-unknown-freebsd")
        out = self.outputs(self.check(assets=[f"irsync-{t}.tar.xz" for t in self.ALL]))
        self.assertEqual(out["targets"], "")

    def test_takes_a_run_by_id(self):
        out = self.outputs(self.check(run=str(self.RUN), listed=[]))
        self.assertEqual(out["run"], str(self.RUN))

    def test_wrong_branch(self):
        self.assert_refused(self.check(branch="main"),
                            "Start release-extra.yml on release-1.3, not on main")

    def test_no_release(self):
        self.set_state(releases={}, tags=[])
        r = self.run_script(EXTRA, "check", "1.3.0", "release-1.3", self.SHA, "")
        self.assert_refused(r, "There is no release v1.3.0")

    def test_published_release(self):
        self.assert_refused(self.check(draft=False), "v1.3.0 is published", "immutable")

    def test_draft_at_another_commit(self):
        self.assert_refused(self.check(commit=self.OLD),
                            f"The draft v1.3.0 is at {self.OLD}, but release-1.3 is at {self.SHA}")

    def test_no_green_run(self):
        self.assert_refused(self.check(listed=[]), "No green prerelease-extra run of release-1.3",
                            "gh workflow run prerelease-extra.yml --ref release-1.3")

    def test_odd_run_id(self):
        self.assert_refused(self.check(run="1;2"), "is not a run id")

    def test_run_of_another_workflow_branch_or_commit(self):
        for kw, words in [({"path": ".github/workflows/prerelease.yml"}, "not of .github/workflows/prerelease-extra.yml"),
                          ({"conclusion": "failure"}, "did not finish green"),
                          ({"head_branch": "main"}, "ran on main, not on release-1.3"),
                          ({"head_sha": self.OLD}, f"built {self.OLD}, but the draft")]:
            with self.subTest(kw=kw):
                self.assert_refused(self.check(run=str(self.RUN), run_info=self.good_run(**kw)),
                                    words)

    def notes(self, **state):
        self.state_for(**state)
        r = self.run_script(EXTRA, "notes", "1.3.0")
        self.assertEqual(r.returncode, 0, r.stderr)
        return self.state()["releases"]["v1.3.0"]["body"]

    def test_notes_list_the_tier3_tarballs_on_the_draft(self):
        body = self.notes(assets=["irsync-x86_64-unknown-freebsd.tar.xz",
                                  "irsync-x86_64-apple-darwin.tar.xz", "irsync.rb",
                                  "irsync-riscv64gc-unknown-freebsd.tar.xz"])
        self.assertTrue(body.startswith("Notes.\n\n## Best-effort builds\n"), body)
        self.assertIn("- `irsync-x86_64-apple-darwin.tar.xz`: macOS on Intel\n"
                      "- `irsync-x86_64-unknown-freebsd.tar.xz`: FreeBSD on x86_64\n", body)
        # Only the Tier 3 tarballs the draft has.
        self.assertNotIn("riscv64gc", body)
        self.assertNotIn("aarch64-unknown-freebsd", body)
        body = self.notes(assets=["irsync-aarch64-unknown-freebsd.tar.xz"])
        self.assertIn("- `irsync-aarch64-unknown-freebsd.tar.xz`: FreeBSD on arm64\n", body)

    def test_notes_replace_the_section_written_before(self):
        old = ("Notes.\n\n## Best-effort builds\n\nold text\n- `irsync-x86_64-apple-darwin.tar.xz`"
               ": macOS on Intel\n")
        body = self.notes(body=old, assets=[f"irsync-{t}.tar.xz" for t in self.ALL])
        self.assertEqual(body.count("## Best-effort builds"), 1)
        self.assertNotIn("old text", body)
        self.assertIn("FreeBSD on x86_64", body)

    def test_notes_keep_a_later_section(self):
        old = "Notes.\n\n## Best-effort builds\n\nstale words\n\n## Later\n\nkept\n"
        body = self.notes(body=old, assets=["irsync-x86_64-apple-darwin.tar.xz"])
        self.assertIn("## Later\n\nkept", body)
        self.assertNotIn("stale words", body)

    def test_notes_without_tier3_tarballs_have_no_section(self):
        body = self.notes(body="Notes.\n\n## Best-effort builds\n\nold\n", assets=["irsync.rb"])
        self.assertEqual(body, "Notes.\n")

    def test_notes_refuse_a_published_release(self):
        self.state_for(draft=False)
        r = self.run_script(EXTRA, "notes", "1.3.0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("published", r.stderr)
        self.assertFalse(self.calls_edit())

    def calls_edit(self):
        return [c for c in self.state()["calls"] if c[:2] == ["release", "edit"]]

    def test_usage(self):
        self.set_state(releases={}, tags=[])
        for args in [(), ("check", "1.3.0"), ("notes",), ("other", "1.3.0")]:
            self.assertEqual(self.run_script(EXTRA, *args).returncode, 2, args)



def macho(identifier="org.irsync.irsync", team="A1B2C3D4E5", flags=0x10000, cms=None,
          signed=True, version=0x20500):
    """A thin arm64 Mach-O file with a code signature built as codesign
    builds one, for macos-signature.sh: a SuperBlob with a code directory
    and, unless cms is b"", a CMS blob. The CMS bytes only need what the
    script looks for: the certificate names and the timestamp's OID."""
    import struct
    if cms is None:
        cms = (b"0\x82..Developer ID Application: Jane Doe (" + team.encode() + b")"
               b"..Developer ID Certification Authority..Apple Root CA.."
               + bytes.fromhex("060b2a864886f70d010910020e") + b"..")
    ident = identifier.encode() + b"\0"
    team_b = team.encode() + b"\0" if team else b""
    head = 88  # a v0x20500 code directory's fixed part
    cd_body = ident + team_b
    ident_off = head
    team_off = head + len(ident) if team else 0
    cd = struct.pack(">IIIIIIIIIBBBBIIIQQQQ", 0xFADE0C02, head + len(cd_body), version, flags,
                     0, ident_off, 0, 0, 0, 32, 2, 0, 12, 0, 0, team_off, 0, 0, 0, 0)
    cd = cd[:head].ljust(head, b"\0") + cd_body
    wrapper = struct.pack(">II", 0xFADE0B01, 8 + len(cms)) + cms
    entries = [(0, cd), (0x10000, wrapper)]
    off = 12 + 8 * len(entries)
    index, body = b"", b""
    for slot, blob in entries:
        index += struct.pack(">II", slot, off + len(body))
        body += blob
    sig = struct.pack(">III", 0xFADE0CC0, off + len(body), len(entries)) + index + body
    cmds = []
    if signed:
        sigoff = 4096
        cmds.append(struct.pack("<IIII", 0x1D, 16, sigoff, len(sig)))
    # A harmless load command before it, as real files have many.
    cmds.insert(0, struct.pack("<II", 0x2A, 16) + b"\0" * 8)
    header = struct.pack("<IiiIIIII", 0xFEEDFACF, 0x0100000C, 0, 2, len(cmds),
                         sum(map(len, cmds)), 0, 0)
    data = (header + b"".join(cmds)).ljust(4096, b"\0")
    return data + sig if signed else data


def fat(*images):
    """A universal binary of images."""
    import struct
    out = struct.pack(">II", 0xCAFEBABE, len(images))
    off = 4096
    table, body = b"", b""
    for img in images:
        table += struct.pack(">iiIII", 0x0100000C, 0, off + len(body), len(img), 12)
        body += img.ljust((len(img) + 4095) // 4096 * 4096, b"\0")
    return (out + table).ljust(4096, b"\0") + body


class MacosSignatureTests(unittest.TestCase):
    """macos-signature.sh: the release gate's check of the Mac tarballs."""

    TEAM = "A1B2C3D4E5"

    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="macos-signature-")
        self.addCleanup(remove_tree, self.dir)
        # A copy of the script in a repo of its own, with its own team file.
        scripts = os.path.join(self.dir, "repo", ".github", "scripts")
        os.makedirs(scripts)
        for name in ("macos-signature.sh", "macos-signature.py", "releaselib.py"):
            shutil.copy2(os.path.join(SCRIPTS, name), scripts)
        self.script = os.path.join(scripts, "macos-signature.sh")
        os.makedirs(os.path.join(self.dir, "repo", "packaging", "signing"))
        self.set_team(self.TEAM + "\n")

    def set_team(self, text):
        with open(os.path.join(self.dir, "repo", "packaging", "signing", "apple-team-id"),
                  "w") as f:
            f.write(text)

    def tarball(self, irsync=None, fileset=None, name="irsync-aarch64-apple-darwin"):
        import io
        import tarfile
        path = os.path.join(self.dir, name + ".tar.xz")
        with tarfile.open(path, "w:xz") as tar:
            for b, data in (("irsync", irsync), ("fileset", fileset)):
                if data is False:
                    continue
                if data is None:
                    data = macho(identifier="org.irsync." + b)
                info = tarfile.TarInfo(f"{name}/{b}")
                info.size = len(data)
                info.mode = 0o755
                tar.addfile(info, io.BytesIO(data))
        return path

    def run_check(self, *paths):
        return run_program([self.script, *paths], capture_output=True, text=True)

    def test_accepts_developer_id_signed_binaries(self):
        path = self.tarball()
        r = self.run_check(path)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"Developer ID signed for team {self.TEAM}", r.stdout)

    def test_accepts_a_universal_binary(self):
        both = fat(macho(identifier="org.irsync.irsync"), macho(identifier="org.irsync.irsync"))
        r = self.run_check(self.tarball(irsync=both))
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_refuses_what_is_not_signed_for_release(self):
        cases = {
            "not signed at all": macho(signed=False),
            "signed ad hoc": macho(flags=0x2 | 0x20000, team="", cms=b""),
            "identifier 'irsync'": macho(identifier="irsync"),
            "team Z9Z9Z9Z9Z9, not A1B2C3D4E5": macho(team="Z9Z9Z9Z9Z9"),
            "team (none)": macho(team=""),
            "no hardened runtime": macho(flags=0),
            "no CMS signature": macho(cms=b""),
            "no Developer ID Application certificate":
                macho(cms=b"Apple Development: Jane Doe (A1B2C3D4E5)"),
            "Developer ID Certification Authority":
                macho(cms=b"Developer ID Application: Jane Doe (A1B2C3D4E5)"
                          + bytes.fromhex("060b2a864886f70d010910020e")),
            "no secure timestamp":
                macho(cms=b"Developer ID Application: Jane Doe (A1B2C3D4E5) "
                          b"Developer ID Certification Authority"),
        }
        for want, data in cases.items():
            with self.subTest(want=want):
                r = self.run_check(self.tarball(irsync=data))
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn(want, r.stderr)
                self.assertIn("irsync-aarch64-apple-darwin/irsync:", r.stderr)
                self.assertNotIn("/fileset:", r.stderr)

    def test_refuses_one_bad_slice(self):
        both = fat(macho(identifier="org.irsync.irsync"), macho(flags=0))
        r = self.run_check(self.tarball(irsync=both))
        self.assertEqual(r.returncode, 1)
        self.assertIn("no hardened runtime", r.stderr)

    def test_needs_both_programs(self):
        r = self.run_check(self.tarball(fileset=False))
        self.assertEqual(r.returncode, 1)
        self.assertIn("has no fileset", r.stderr)

    def test_checks_every_tarball(self):
        good = self.tarball()
        bad = self.tarball(fileset=macho(identifier="org.irsync.fileset", flags=0),
                           name="irsync-x86_64-apple-darwin")
        r = self.run_check(good, bad)
        self.assertEqual(r.returncode, 1)
        self.assertIn("irsync-x86_64-apple-darwin/fileset: no hardened runtime", r.stderr)

    def test_refuses_garbage(self):
        r = self.run_check(self.tarball(irsync=b"#!/bin/sh\necho hi\n"))
        self.assertEqual(r.returncode, 1)
        self.assertIn("not a 64-bit Mach-O file", r.stderr)
        path = os.path.join(self.dir, "broken.tar.xz")
        with open(path, "wb") as f:
            f.write(b"not xz")
        r = self.run_check(path)
        self.assertEqual(r.returncode, 1)
        self.assertIn("cannot read it", r.stderr)

    def test_needs_a_team_file(self):
        self.set_team("Jane Doe\n")
        r = self.run_check(self.tarball())
        self.assertEqual(r.returncode, 1)
        self.assertIn("10-character Apple team ID", r.stderr)
        os.remove(os.path.join(self.dir, "repo", "packaging", "signing", "apple-team-id"))
        r = self.run_check(self.tarball())
        self.assertEqual(r.returncode, 1)
        self.assertIn("apple-team-id", r.stderr)

    def test_the_team_file_matches_the_repo(self):
        # The real file holds a team ID the script accepts.
        with open(os.path.join(ROOT, "packaging", "signing", "apple-team-id")) as f:
            self.assertRegex(f.read(), r"\A[A-Z0-9]{10}\n\Z")


class NoPipeIntoGrepQTests(unittest.TestCase):
    """A script with pipefail must not pipe into grep -q.

    grep -q stops reading at the first match. Whatever writes into the pipe
    after that fails (SIGPIPE), and pipefail turns the match into a miss: a
    signed file read as missing, an existing tag read as not there. It
    depends on timing, so it fails only now and then. Search a variable with
    <<< instead.
    """

    def test_no_pipe_into_grep_q(self):
        files = run_program(["git", "ls-files", "-z"], cwd=ROOT, capture_output=True,
                               text=True, check=True).stdout.split("\0")
        found = []
        for name in files:
            path = os.path.join(ROOT, name)
            if not os.path.isfile(path) or os.path.islink(path):
                continue
            try:
                with open(path) as f:
                    text = f.read()
            except UnicodeDecodeError:
                continue
            if not (name.endswith(".sh") or text.startswith("#!") and "sh" in text.split("\n", 1)[0]):
                continue
            if "pipefail" not in text:
                continue
            for m in PIPE_INTO_GREP_Q.finditer(text):
                found.append(f"{name}:{text.count(chr(10), 0, m.start()) + 1}: {m.group(0)!r}")
        self.assertEqual(found, [])

    def test_the_check_finds_one(self):
        for text in ["    printf '%s\\n' \"$x\" | grep -qxF -- \"$y\" || bad=1",
                     "if gh api \"$url\" --jq '.[].ref' |\n    grep -qxF -- \"$ref\"; then",
                     "gh api \"$url\" \\\n  | grep -q x"]:
            self.assertRegex(text, PIPE_INTO_GREP_Q)

    def test_the_check_skips_or(self):
        self.assertNotRegex("[ -f x ] || grep -q y z", PIPE_INTO_GREP_Q)

if __name__ == "__main__":
    unittest.main()
