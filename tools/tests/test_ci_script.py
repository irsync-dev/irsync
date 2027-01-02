"""Tests for tools/ci.sh: the freebsd-build, freebsd-cross, fuzz, workflows, miri, coverage, check, typecheck and quick jobs."""
import ast
import contextlib
import importlib.util
import io
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def workspace_crates():
    """The names of the workspace's crates, read from crates/*/Cargo.toml."""
    names = []
    for d in sorted(os.listdir(os.path.join(ROOT, "crates"))):
        manifest = os.path.join(ROOT, "crates", d, "Cargo.toml")
        if os.path.isfile(manifest):
            with open(manifest, "rb") as f:
                names.append(tomllib.load(f)["package"]["name"])
    return names
CI = os.path.join(ROOT, "tools", "ci.sh")
# The program tools/ci.sh runs under uv (#389).
CI_PY = os.path.join(ROOT, "tools", "ci.py")
# The netstress tests' fault binaries, built before the tests start, with the
# same arguments crates/irsync-netstress/tests/e2e.rs builds them with, so
# that build finds them done and the test's time limit covers only the test.


def ci_program():
    """tools/ci.py, parsed."""
    with open(CI_PY) as f:
        return ast.parse(f.read())


def ci_constant(name):
    """The value of a top-level NAME = literal in tools/ci.py."""
    for node in ci_program().body:
        if isinstance(node, ast.Assign) and any(getattr(t, "id", None) == name for t in node.targets):
            return ast.literal_eval(node.value)
    raise AssertionError(f"no {name} in tools/ci.py")


def ci_job_runs(job):
    """The commands job_NAME in tools/ci.py hands run(), in order, each as
    its words: a literal as it is, anything else as its source."""
    fn = "job_" + job.replace("-", "_")
    for node in ci_program().body:
        if isinstance(node, ast.FunctionDef) and node.name == fn:
            calls = [c for c in ast.walk(node) if isinstance(c, ast.Call)
                     and getattr(c.func, "id", None) in ("run", "run_quiet")
                     and c.args and isinstance(c.args[0], ast.List)]
            calls.sort(key=lambda c: (c.lineno, c.col_offset))
            return [[e.value if isinstance(e, ast.Constant) else ast.unparse(e) for e in c.args[0].elts]
                    for c in calls]
    raise AssertionError(f"no {fn} in tools/ci.py")

# Real programs tools/ci.sh runs, before a job and in check; cargo and rustup are fakes.
UTILS = ["bash", "env", "dirname", "uname", "awk", "sed", "mkdir", "mktemp", "rm", "tr", "sh", "sleep"]
# What uname prints in Git Bash, which ci.sh takes for Windows.
WINDOWS = "echo MINGW64_NT-10.0-26100"
# The fakes check needs on Windows, beyond the PATH of UTILS: none.
WINDOWS_FAKES = {}
# What the fake cargo prints for the smoke run's irsync daemon and client id.
DAEMON_ID = "d" * 64
DAEMON_ADDR = "127.0.0.1:9"
CLIENT_ID = "c" * 64
# A uv that says it is CI's version and runs everything else with the real
# one: tools/sync-fuzz-lock.sh and tools/typecheck-target.sh are Python
# programs that run under uv (#389). The real uv finds its cache and the
# Python it fetched through UV_ENV, as HOME is the test's own.
REAL_UV = shutil.which("uv")
UV_ENV = {}
if REAL_UV:
    for var, cmd in (("UV_CACHE_DIR", ["cache", "dir"]), ("UV_PYTHON_INSTALL_DIR", ["python", "dir"])):
        UV_ENV[var] = os.environ.get(var) or subprocess.run(
            [REAL_UV, *cmd], capture_output=True, text=True, check=True).stdout.strip()
    # The Python the programs pin, by its path, so uv never searches the
    # tests' PATH of fakes for it. That matters where uv has no Python to
    # download (FreeBSD: pkg's python315), and finds it on PATH otherwise.
    _py = subprocess.run([REAL_UV, "python", "find", "==3.15.*"], capture_output=True, text=True)
    if _py.returncode == 0 and not os.environ.get("UV_PYTHON"):
        UV_ENV["UV_PYTHON"] = _py.stdout.strip()
# The script tests (SCRIPT_TESTS in tools/ci.py) take minutes: it logs them
# to $FAKE_UV_LOG, if set, instead of running them.
FAKE_UV = f"""case "$*" in
  --version) echo "uv 0.14.0" ;;
  "run --locked --project .github/scripts/tests "*)
    [ -z "$FAKE_UV_LOG" ] || printf '%s\\n' "uv $*" >> "$FAKE_UV_LOG" ;;
  *) exec "{REAL_UV}" "$@" ;;
esac"""
# The pinned nightly, whatever its date, on a Linux machine.
RUSTUP = """case "$*" in
  *-vV) printf 'rustc 1.0.0-nightly\\nhost: x86_64-unknown-linux-gnu\\n' ;;
  *) echo "rustc 1.0.0-nightly" ;;
esac"""


@unittest.skipUnless(REAL_UV or os.environ.get("UV_TESTS_REQUIRED"), "needs uv")
class CiScriptTests(unittest.TestCase):
    def test_help_lists_freebsd_build(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  freebsd-build ")

    @unittest.skipIf(platform.system() == "FreeBSD", "the job runs there")
    def test_freebsd_build_refuses_elsewhere(self):
        r = subprocess.run([CI, "freebsd-build"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("ci.sh: freebsd-build runs on FreeBSD x86_64 and arm64 only", r.stderr)

    def test_help_lists_freebsd_cross(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  freebsd-cross ")

    def test_freebsd_cross_runs_on_linux_only(self):
        r = self.run_with(["freebsd-cross"], "exit 0", uname="echo FreeBSD")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("ci.sh: freebsd-cross runs on Linux only", r.stderr)

    # A clang that finds an ld.lld (any file will do), and pandoc and mandoc.
    CROSS_TOOLS = {"clang": '[ "$1" = --print-prog-name=ld.lld ] && echo /bin/sh; exit 0',
                   "curl": "exit 0", "pandoc": "exit 0", "mandoc": "exit 0"}

    def test_freebsd_cross_needs_clang_and_lld(self):
        r = self.run_with(["freebsd-cross"], "exit 0", uname="echo Linux",
                          fakes={**self.CROSS_TOOLS, "clang": None})
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("ci.sh: clang not found; tools/dev-setup.sh", r.stderr)
        # clang prints the bare name when it finds no ld.lld.
        r = self.run_with(["freebsd-cross"], "exit 0", uname="echo Linux",
                          fakes={**self.CROSS_TOOLS, "clang": 'echo "$1" | sed s/--print-prog-name=//'})
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("ci.sh: ld.lld not found for clang; tools/dev-setup.sh", r.stderr)

    def test_freebsd_cross_refuses_a_base_that_is_not_the_pinned_one(self):
        # The first address fails, as after the release's end of life; the
        # archive serves a file of another hash. Nothing is unpacked or built.
        target = tempfile.mkdtemp(prefix="ci-cross-target-")
        self.addCleanup(shutil.rmtree, target, ignore_errors=True)
        log = os.path.join(target, "curl.log")
        curl = f"""[ "$1" = --version ] && exit 0
echo "$*" >> "{log}"
case "$*" in *download.freebsd.org*) exit 22 ;; esac
while [ "$1" != -o ]; do shift; done; echo not-base > "$2"
"""
        r = self.run_with(["freebsd-cross"], 'echo "cargo called" >&2; exit 0', uname="echo Linux",
                          fakes={**self.CROSS_TOOLS, "curl": curl}, env={"CARGO_TARGET_DIR": target})
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(f"not the pinned {ci_constant('FREEBSD_BASE_SHA256')}", r.stderr)
        self.assertNotIn("cargo called", r.stderr)
        with open(log) as f:
            urls = [l.split()[-1] for l in f]
        release = ci_constant("FREEBSD_BASE_RELEASE")
        self.assertEqual(urls, [u.format(release=release) for u in ci_constant("FREEBSD_BASE_URLS")])
        # No system root is left, whole or half.
        self.assertEqual(os.listdir(os.path.join(target, "freebsd-sysroot")), [])

    def test_freebsd_cross_builds_then_packs(self):
        runs = ci_job_runs("freebsd-cross")
        build = runs.index(["env", "f'CARGO_DIST_TARGET={target}'", "packaging/dist/build.sh"])
        pack = runs.index(["packaging/tarball.sh", "target", "packaging/dist", "target/distrib"])
        self.assertLess(build, pack)
        self.assertEqual(ci_constant("FREEBSD_CROSS_TARGET"), "aarch64-unknown-freebsd")
        # FreeBSD 14, whose binaries run on every later 14 (ci.py says why).
        self.assertRegex(ci_constant("FREEBSD_BASE_RELEASE"), r"^14\.[0-9]+-RELEASE$")
        self.assertRegex(ci_constant("FREEBSD_BASE_SHA256"), r"^[0-9a-f]{64}$")

    def run_with(self, args, cargo, env=None, rustup=RUSTUP, uname=None, fakes=None):
        """Runs tools/ci.sh on a PATH of the real UTILS, a fake rustup and
        the given fake cargo. uname puts a fake uname, a shell command that
        prints, in place of the real one; fakes maps the names of more fake
        programs to their shell bodies."""
        tmp = tempfile.mkdtemp(prefix="ci-script-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        for u in UTILS:
            if u == "uname" and uname is not None:
                continue
            os.symlink(shutil.which(u), os.path.join(tmp, u))
        more = [("uname", uname)] if uname is not None else []
        # A fake of None leaves that program out.
        fakes = {"uv": FAKE_UV, **(fakes or {})}
        for name, body in (("cargo", cargo), ("rustup", rustup), *more, *fakes.items()):
            if body is None:
                continue
            with open(os.path.join(tmp, name), "w") as f:
                f.write(f"#!/bin/sh\n{body}\n")
            os.chmod(os.path.join(tmp, name), 0o755)
        return subprocess.run([CI, *args], capture_output=True, text=True,
                              env={"PATH": tmp, "HOME": tmp, **UV_ENV, **(env or {})})

    def test_help_lists_fuzz_jobs(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  fuzz-build ")
        self.assertRegex(r.stdout, r"(?m)^  fuzz ")

    def test_fuzz_build_needs_cargo_fuzz(self):
        # A cargo without the fuzz subcommand, as cargo says it.
        r = self.run_with(["fuzz-build"], 'echo "error: no such command: \\`$1\\`" >&2; exit 101')
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("cargo-fuzz not found; tools/dev-setup.sh", r.stderr)

    def test_fuzz_build_refuses_a_stale_lock_first(self):
        # cargo fuzz has no --locked; cargo metadata --locked fails on a
        # fuzz/Cargo.lock that is out of date, before anything is built.
        r = self.run_with(["fuzz-build"], "exit 0")
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = [l for l in r.stdout.splitlines() if l.startswith("== cargo ")]
        self.assertRegex(lines[0], r"^== cargo \+\S+ metadata --locked --format-version 1 "
                                   r"--manifest-path fuzz/Cargo\.toml$")
        self.assertIn(" fuzz build ", lines[1])

    def test_fuzz_seconds_reaches_libfuzzer(self):
        # A cargo-fuzz that passes and runs nothing.
        r = self.run_with(["fuzz"], "exit 0", env={"FUZZ_SECONDS": "7"})
        self.assertEqual(r.returncode, 0, r.stderr)
        runs = [l for l in r.stdout.splitlines() if " fuzz run " in l]
        self.assertTrue(runs, r.stdout)
        for line in runs:
            self.assertIn(" -max_total_time=7 ", line + " ")
        # Every target, each with its own corpus and its seeds.
        targets = sorted(f[:-3] for f in os.listdir(os.path.join(ROOT, "fuzz", "fuzz_targets")))
        in_crates = {"manifest": "crates/fileset/testdata/fuzz-seeds",
                     "pbwalk": "crates/pbwalk/testdata/fuzz-seeds"}
        for t in targets:
            seeds = in_crates.get(t, f"fuzz/seeds/{t}")
            self.assertTrue(os.listdir(os.path.join(ROOT, seeds)), t)
            self.assertTrue(any(f" {t} fuzz/corpus/{t} {seeds} " in l for l in runs), t)

    def test_workflows_needs_zizmor(self):
        r = self.run_with(["workflows"], "exit 0")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("zizmor not found; tools/dev-setup.sh", r.stderr)

    def test_help_lists_miri(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  miri ")

    def test_miri_needs_the_pinned_nightly(self):
        # A rustup without the nightly: the job stops before cargo runs.
        r = self.run_with(["miri"], 'echo "cargo called" >&2; exit 0',
                          rustup='echo "error: toolchain not installed" >&2; exit 1')
        self.assertNotEqual(r.returncode, 0)
        self.assertRegex(r.stderr, r"Rust nightly-\S+ \(fuzz/rust-toolchain\.toml\) not found")
        self.assertNotIn("cargo called", r.stderr)

    def test_miri_needs_the_miri_component(self):
        r = self.run_with(["miri"], 'case "$2" in miri) exit 1 ;; esac; exit 0')
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Miri not found; tools/dev-setup.sh", r.stderr)

    def test_miri_runs_each_listed_crate_with_the_nightly(self):
        # The fake cargo logs its arguments one per line, so a word that
        # reached it whole, or two words glued together, shows.
        log = os.path.join(tempfile.mkdtemp(prefix="ci-miri-log-"), "args")
        self.addCleanup(shutil.rmtree, os.path.dirname(log), ignore_errors=True)
        r = self.run_with(["miri"], f'[ "$2" = miri ] && [ "$3" = test ] && '
                                    f'{{ printf "%s\\n" "$@"; echo END; }} >> {log}; exit 0')
        self.assertEqual(r.returncode, 0, r.stderr)
        runs = [l for l in r.stdout.splitlines() if l.startswith("== cargo ")]
        self.assertTrue(runs, r.stdout)
        for line in runs:
            self.assertRegex(line, r"^== cargo \+nightly-\S+ miri test --locked -p \S+")
        self.assertTrue(any(" -p irsync-glob" in l for l in runs), runs)
        self.assertTrue(any(" -p irsync-proto" in l for l in runs), runs)
        # job_miri splits a multi-word entry into words on purpose: each
        # word must reach cargo as an argument of its own.
        with open(log) as f:
            calls = [c.strip("\n").split("\n") for c in f.read().split("END\n") if c.strip()]
        args = [c[c.index("-p") + 1:] for c in calls]
        self.assertIn(["irsync", "--test", "sub_chunk"], args)
        self.assertIn(["fileset", "--lib", "--", "compare::", "escape::", "glob::"], args)
        self.assertIn(["fileset", "--lib", "wtf8::"], args)
        self.assertIn(["irsync-platform", "--lib", "wtf8::"], args)

    def test_miri_only_when_named(self):
        # Slow: never part of a run of every job.
        self.assertIn("check", ci_constant("ALL_JOBS"))
        self.assertNotIn("miri", ci_constant("ALL_JOBS"))

    # The coverage job. This rustup has the llvm-tools component.
    LLVM_TOOLS = 'case "$*" in "component list"*) echo llvm-tools-x ;; *) echo "rustc 1.0.0" ;; esac'

    def test_help_lists_coverage(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  coverage ")

    def test_coverage_only_when_named(self):
        # Runs every test a second time: never part of a run of every job.
        self.assertIn("check", ci_constant("ALL_JOBS"))
        self.assertNotIn("coverage", ci_constant("ALL_JOBS"))

    def test_coverage_needs_cargo_llvm_cov(self):
        r = self.run_with(["coverage"], 'case "$1" in llvm-cov) exit 101 ;; esac; exit 0',
                          rustup=self.LLVM_TOOLS)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("cargo-llvm-cov not found; tools/dev-setup.sh", r.stderr)

    def test_coverage_needs_llvm_tools(self):
        r = self.run_with(["coverage"], 'echo "cargo $*" >&2; exit 0')
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("the llvm-tools component of Rust not found; tools/dev-setup.sh", r.stderr)
        self.assertNotIn("cargo llvm-cov nextest", r.stderr)

    def test_coverage_runs_every_test_and_writes_the_summary(self):
        tmp = tempfile.mkdtemp(prefix="ci-coverage-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        # Two source files with test modules: one at the top level, with a
        # function after it and a test module in a file of its own, and one
        # inside another module.
        sources = {
            "crates/pbwalk/src/walk.rs": [
                "pub fn walk() -> u32 {", "    1", "}", "",
                "#[cfg(test)]", "#[allow(clippy::unwrap_used)]", "mod tests {", "    #[test]", "    fn walks() {",
                "        assert_eq!(super::walk(), 1);", "    }", "}", "",
                "pub fn after() {}", "#[cfg(test)]", "mod more_tests;"],
            "crates/irsync-glob/src/lib.rs": [
                "pub mod inner {", "    pub fn f() {}", "",
                "    #[cfg(test)]", "    mod tests {", "        #[test]", "        fn t() {}", "    }", "}"],
        }
        for path, lines in sources.items():
            os.makedirs(os.path.dirname(f"{tmp}/{path}"), exist_ok=True)
            with open(f"{tmp}/{path}", "w") as f:
                f.write("\n".join(lines) + "\n")
        walk, glob, missing = (f"{tmp}/crates/pbwalk/src/walk.rs", f"{tmp}/crates/irsync-glob/src/lib.rs",
                               f"{tmp}/crates/pbwalk/src/lib.rs")
        # walk_a and walk_b: one function in two test binaries.
        lcov = f"""SF:{walk}
FN:1,walk_a
FN:9,walks_a
FN:1,walk_b
FN:14,after_a
FNDA:3,walk_a
FNDA:1,walks_a
FNDA:0,walk_b
FNDA:0,after_a
FNF:3
FNH:2
DA:1,3
DA:2,3
DA:9,1
DA:10,1
DA:14,0
LF:5
LH:4
end_of_record
SF:{glob}
FN:2,f
FN:7,t
FNDA:1,f
FNDA:1,t
FNF:2
FNH:2
DA:2,1
DA:7,1
LF:2
LH:2
end_of_record
SF:{missing}
DA:1,1
DA:2,0
LF:2
LH:1
end_of_record
"""
        # A cargo that logs each call with the name the counts are written
        # under, and writes the lcov file where the last argument says.
        cargo = f"""echo "$LLVM_PROFILE_FILE_NAME: $*" >> {tmp}/calls
case "$*" in
  *"report --lcov"*) while [ $# -gt 1 ]; do shift; done; printf '%s' '{lcov}' > "$1" ;;
esac
exit 0"""
        r = self.run_with(["coverage"], cargo, rustup=self.LLVM_TOOLS,
                          env={"CARGO_TARGET_DIR": f"{tmp}/target", "GITHUB_STEP_SUMMARY": f"{tmp}/step"})
        self.assertEqual(r.returncode, 0, r.stderr)
        with open(f"{tmp}/calls") as f:
            calls = [c for c in f.read().splitlines() if " llvm-cov " in c and "--version" not in c]
        out = f"{tmp}/target/coverage"
        self.assertEqual(calls, [
            # Before the run: --no-report keeps what an earlier one recorded.
            ": llvm-cov clean --workspace",
            # No %p in the name: a file per test process fills the disk.
            "irsync-%8m.profraw: llvm-cov nextest --no-report --locked --workspace --all-features "
            "--profile ci --run-ignored all",
            f": llvm-cov report --lcov --output-path {out}/lcov.info",
        ])
        # The test modules' lines and functions are gone, the file that
        # can't be read is kept whole, and the totals are counted again.
        with open(f"{out}/lcov.info") as f:
            self.assertEqual(f.read(), f"""SF:{walk}
FN:1,walk_a
FN:1,walk_b
FN:14,after_a
FNDA:3,walk_a
FNDA:0,walk_b
FNDA:0,after_a
FNF:2
FNH:1
DA:1,3
DA:2,3
DA:14,0
LF:3
LH:2
end_of_record
SF:{glob}
FN:2,f
FNDA:1,f
FNF:1
FNH:1
DA:2,1
LF:1
LH:1
end_of_record
SF:{missing}
DA:1,1
DA:2,0
LF:2
LH:1
end_of_record
""")
        want = """## Test coverage

The tests run 66.7% of the lines (4 of 6). The test modules inside source files are not counted.

| Crate | Lines | Run by a test | Share |
| --- | ---: | ---: | ---: |
| irsync-glob | 1 | 1 | 100.0% |
| pbwalk | 5 | 3 | 60.0% |
"""
        for path in (f"{out}/summary.md", f"{tmp}/step"):
            with open(path) as f:
                self.assertEqual(f.read(), want, path)
        self.assertIn(want, r.stdout)

    def test_coverage_fails_when_a_test_does(self):
        tmp = tempfile.mkdtemp(prefix="ci-coverage-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        r = self.run_with(["coverage"], 'case "$*" in *" nextest --no-report "*) exit 100 ;; esac; exit 0',
                          rustup=self.LLVM_TOOLS, env={"CARGO_TARGET_DIR": f"{tmp}/target"})
        self.assertEqual(r.returncode, 100)
        self.assertNotIn(" report ", r.stdout)

    def run_check(self, args, uname, fakes=None, fail=None, env=None,
                  built=("filegen", "fileset", "irsync")):
        """Runs ci.sh with a fake cargo that succeeds and logs each call as
        one line. Returns the result and the logged calls, cargo's and the
        other fakes' (`python3 ...`), in order. With fail, a
        substring of a cargo call's arguments: that call exits 1. An
        `irsync daemon` prints its id and address as the real one does at
        start, and `irsync id show` prints a client id. The programs the
        tests build are fakes too, in a target directory of their own,
        self.target, which log by their path and fail and print the same
        way."""
        log = os.path.join(tempfile.mkdtemp(prefix="ci-check-log-"), "calls")
        self.addCleanup(shutil.rmtree, os.path.dirname(log), ignore_errors=True)
        self.target = os.path.join(os.path.dirname(log), "target")
        # printf, not echo: dash's echo reads the backslash in tools\bench-link.cmd.
        logging = {n: f"printf '%s\\n' \"{n} $*\" >> {log}; exit 0" for n in (*(fakes or ()), "cmd")}
        # Not logged: uv only has to be there, and git lists the .cmd
        # stand-ins that the Windows check runs (cmd, logged).
        quiet = {"git": 'case "$*" in "ls-files"*) echo tools/bench-link.cmd ;; esac'}
        prints = ('case "$*" in '
                  f'*" daemon "*) printf "endpoint id: {DAEMON_ID}\\nlistening on: {DAEMON_ADDR}\\n" ;; '
                  f'*" id show") echo {CLIENT_ID} ;; '
                  # Where cargo unpacks the probe crate of remove_unpacked_crates.
                  '*/tmp-registry*) echo "{\\"packages\\": [{\\"name\\": \\"unpack-probe\\", \\"manifest_path\\": '
                  '\\"$HOME/.cargo/registry/src/-0123/unpack-probe-0.0.0/Cargo.toml\\"}]}" ;; '
                  # Where the netstress tests take their fault binaries from.
                  f'*"nextest run"*) printf "netsim bins %s\\n" "$IRSYNC_NETSIM_BIN_DIR" >> {log}; '
                  # What a test leaves in its temporary folder.
                  '[ -z "$FAKE_LEFTOVER" ] || mkdir "$TMPDIR/$FAKE_LEFTOVER" ;; '
                  # Where the pack builds.
                  f'"package "*) printf "pack target %s\\n" "$CARGO_TARGET_DIR" >> {log} ;; '
                  'esac; ')

        def fake(name):
            """A fake that logs as NAME and its arguments, and fails on fail."""
            stop = f'case "{name} $*" in *"{fail}"*) exit 1 ;; esac; ' if fail else ""
            return f'printf "%s\\n" "{name} $*" >> {log}; {stop}{prints}exit 0'

        # Where the tests' build is: under the target's own folder when
        # CARGO_BUILD_TARGET names one, as on GitHub.
        debug = os.path.join(self.target, (env or {}).get("CARGO_BUILD_TARGET", ""), "debug")
        os.makedirs(debug)
        for p in built:
            for exe in (p, p + ".exe"):
                with open(os.path.join(debug, exe), "w") as f:
                    f.write(f"#!/bin/sh\n{fake('$0')}\n")
                os.chmod(os.path.join(debug, exe), 0o755)
        r = self.run_with(args, fake("cargo"), uname=uname, fakes={**quiet, **logging},
                          env={"CARGO_TARGET_DIR": self.target, "FAKE_UV_LOG": log, **(env or {})})
        calls = []
        if os.path.exists(log):
            with open(log) as f:
                calls = f.read().splitlines()
        return r, calls

    def runner(self, name):
        """The option that starts each test through own_temp_dir (#1341)."""
        return f"""--config target.'cfg(all())'.runner=["{self.target}/debug/examples/{name}"]"""

    def test_windows_check_runs_the_whole_workspace(self):
        # No python3, pandoc, mandoc or rsync on the path: check needs none.
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(calls[0], "cargo nextest --version")
        scope = "--workspace"
        self.assertEqual(calls[1:8], [
            "cargo fmt --all --check",
            # tools/sync-fuzz-lock.sh --check: its one cargo call; the fake
            # exits 0 with no output, which the script takes as a good lock.
            "cargo metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml",
            # The release-script tests, which run in Windows' check (#720).
            " ".join(ci_constant("SCRIPT_TESTS")),
            f"cargo clippy --locked {scope} --all-targets --all-features -- -D warnings",
            f"cargo nextest run --locked {scope} --all-features --profile ci --run-ignored all "
            + self.runner("own_temp_dir.exe"),
            f"netsim bins {self.target}/debug",
            f"cargo test --locked {scope} --all-features --doc",
        ])
        # Before the smoke run, no crate by name.
        self.assertFalse([c for c in calls[:8] if " -p " in c], calls)
        # One clippy only: the build without OpenTelemetry is checked elsewhere.
        self.assertEqual(len([c for c in calls if c.startswith("cargo clippy")]), 1)

    def test_check_refuses_temporary_folders_the_tests_leave(self):
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES, env={"FAKE_LEFTOVER": ".tmpAbC123"})
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("left 1 temporary folders in ", r.stderr)
        self.assertRegex(r.stderr, r"  \.tmpAbC123, \d\d:\d\d:\d\d UTC: empty\n")
        # It stops there, and keeps the folder to look at.
        self.assertFalse([c for c in calls if c.endswith("--doc")], calls)
        folder = re.search(r"folders in (.*):", r.stderr)[1]
        self.addCleanup(shutil.rmtree, folder, ignore_errors=True)
        self.assertEqual(os.listdir(folder), [".tmpAbC123"])

    def test_check_removes_the_tests_temporary_folder(self):
        tmp = tempfile.mkdtemp(prefix="ci-check-tmp-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        # Not a folder of the tempfile crate: nothing to refuse, but it goes too.
        r, _ = self.run_check(["check"], WINDOWS, WINDOWS_FAKES,
                              env={"TMPDIR": tmp, "FAKE_LEFTOVER": "other"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual([n for n in os.listdir(tmp) if n.startswith("irsync-")], [])

    def test_windows_check_ends_with_the_smoke_run(self):
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        smoke = calls[8:24]
        # Last, each Python program's .cmd stand-in, through cmd.exe (#389).
        self.assertEqual(calls[24:], ["cmd //c tools\\bench-link.cmd --help"])
        self.assertEqual(len(smoke), 16, smoke)
        # Each program is the one the tests built, run as it is: a cargo
        # run -p would build it again for that package alone (#599).
        debug = os.path.join(self.target, "debug")
        filegen, fileset = f"{debug}/filegen.exe", f"{debug}/fileset.exe"
        for c in smoke:
            self.assertRegex(c, rf"^{debug}/(filegen|fileset|irsync)\.exe ")
        # filegen starts fresh from a seed, then resumes from the state file
        # it left in the output directory.
        self.assertRegex(smoke[0], rf"^{filegen} run --seed 1 --steps \d+ ")
        self.assertRegex(smoke[11], rf"^{filegen} run --resume \S+ --steps \d+ ")
        # fileset: init and check, then, after filegen's changes, update and
        # check again.
        for c in (smoke[1], smoke[2], smoke[12], smoke[13]):
            self.assertTrue(c.startswith(fileset + " "), c)
        verbs = [c.split()[1] for c in (smoke[1], smoke[2], smoke[12], smoke[13])]
        self.assertEqual(verbs, ["init", "check", "update", "check"])
        # The output directory is beside the tree, not inside it.
        first = smoke[0].split()
        out = first[first.index("--out-dir") + 1]
        tree = first[-1]
        top = os.path.dirname(tree)
        self.assertEqual(os.path.dirname(out), top)
        self.assertNotEqual(out, tree)
        self.assertIn(f"--resume {out}/filegen-1.state.yaml ", smoke[11])
        for c in (smoke[1], smoke[2], smoke[12], smoke[13], smoke[11]):
            self.assertTrue(c.endswith(" " + tree), c)
        # Then irsync, which has no local copy: a daemon exports the tree,
        # a client pulls it into a copy beside it, each with its key in a
        # home of its own there, made on purpose: irsync makes no key itself.
        client, server = f"{top}/client", f"{top}/server"
        irsync = f"{debug}/irsync.exe --identity"
        copy = f"{top}/copy"
        pull = f"{irsync} {client}/id_ed25519 -q --address {DAEMON_ADDR} -a -c --delete {DAEMON_ID}:m/ {copy}/"
        self.assertEqual(smoke[3:10], [
            f"{irsync} {client}/id_ed25519 id add",
            f"{irsync} {server}/id_ed25519 id add daemon",
            f"{irsync} {client}/id_ed25519 id show",
            f"{irsync} {server}/id_ed25519 export add m:{tree}",
            f"{irsync} {server}/id_ed25519 grant add m {CLIENT_ID}",
            f"{irsync} {server}/id_ed25519 daemon --listen 127.0.0.1:0",
            pull,
        ])
        # fileset checks the copy against the tree's manifest, after the
        # first pull and again after the second, which brings filegen's
        # changes into the same copy.
        check_copy = f"{fileset} check --quiet --manifest {tree}/.fileset.sqlite {copy}"
        self.assertEqual(smoke[10], check_copy)
        self.assertEqual(smoke[14:], [pull, check_copy])
        # No cargo after the tests: nothing is built again.
        self.assertFalse([c for c in calls[8:] if c.startswith("cargo ")], calls)
        # The temporary directory is gone.
        self.assertFalse(os.path.exists(top))

    def test_release_build_runs_the_smoke_run_with_the_archives_programs(self):
        # The tests run a debug build, so the release build is the one place
        # the optimised irsync and fileset copy files (#711): each release
        # job unpacks its archive and hands its programs to the smoke run.
        calls = {}
        for node in ci_program().body:
            if isinstance(node, ast.FunctionDef):
                calls[node.name] = [ast.unparse(c) for c in ast.walk(node) if isinstance(c, ast.Call)]
        for job in ("job_release_build", "job_release_build_windows"):
            smoke = [c for c in calls[job] if c.startswith("release_smoke_run(")]
            self.assertEqual(len(smoke), 1, (job, calls[job]))
            self.assertIn("unpacked", smoke[0])
        # filegen only makes the tree: a debug build of it, then the shared
        # smoke run with the archive's fileset and irsync.
        self.assertIn(["cargo", "build", "--locked", "-p", "filegen"],
                      [[e.value for e in c.args[0].elts]
                       for c in ast.walk(next(n for n in ci_program().body
                                              if getattr(n, "name", "") == "release_smoke_run"))
                       if isinstance(c, ast.Call) and getattr(c.func, "id", None) == "run"])
        smoke = [c for c in calls["release_smoke_run"] if c.startswith("smoke_run(")]
        self.assertEqual(smoke, ["smoke_run(built('filegen'), f'{programs}/fileset{exe}', "
                                 "f'{programs}/irsync{exe}')"])

    def test_linux_release_build_runs_it_again_without_getrandom(self):
        # As on a kernel older than 3.17, where an aws-lc built without the
        # kernel's headers aborts (#1420).
        src = {n.name: ast.unparse(n) for n in ci_program().body if isinstance(n, ast.FunctionDef)}
        self.assertIn("old_kernel_smoke_run(", src["job_release_build"])
        self.assertNotIn("old_kernel_smoke_run(", src["job_release_build_windows"])
        self.assertIn("inject=getrandom:error=ENOSYS", src["old_kernel_smoke_run"])
        self.assertIn("smoke_run(built('filegen'), f'{programs}/fileset', wrapper)",
                      src["old_kernel_smoke_run"])

    def test_check_needs_uv(self):
        # uv runs tools/ci.py and the other Python programs: without it the
        # stand-in stops before anything else, as a stand-in does (#389).
        r = self.run_with(["check"], 'echo "cargo $*"; exit 0', uname=WINDOWS, fakes={"uv": None})
        self.assertEqual(r.returncode, 127, r.stderr)
        self.assertIn("ci.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)", r.stderr)
        self.assertNotIn("cargo fmt", r.stdout)

    def test_bare_run_on_windows_is_check_only(self):
        r, calls = self.run_check([], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("ci.sh: on Windows only check runs\n", r.stdout)
        self.assertIn("==== check", r.stdout)
        self.assertEqual([l for l in r.stdout.splitlines() if l.startswith("==== ")], ["==== check"])
        self.assertFalse([c for c in calls if c.startswith("cargo deny")], calls)

    def test_check_elsewhere_still_takes_the_workspace(self):
        # A Linux uname, so the run is the same on every host. The tools the
        # check needs there are fakes that succeed and log their calls. The
        # list is what tools/ci.sh on main ran for Linux, word for word.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Linux", fakes)
        self.assertEqual(r.returncode, 0, r.stderr)
        targets = sorted(f for f in os.listdir(os.path.join(ROOT, "fuzz", "fuzz_targets")) if f.endswith(".rs"))
        targets = " ".join(f"fuzz/fuzz_targets/{t}" for t in targets)
        self.assertEqual(calls, [
            # the checks for tools before the job
            "cargo nextest --version",
            "rsync --version",
            "python3 --version",
            "pandoc --version",
            "mandoc -T ascii /dev/null",
            # job_check
            "cargo fmt --all --check",
            f"rustfmt --edition 2021 --check {targets}",
            # tools/sync-fuzz-lock.sh --check
            "cargo metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml",
            "python3 tools/run-unittests.py -s tools/tests",
            "cargo clippy --locked --workspace --all-targets --all-features -- -D warnings",
            "cargo clippy --locked --workspace --all-targets --no-default-features -- -D warnings",
            # the netstress tests take the fault binaries from the tests'
            # own build, which --all-features makes one (#1073)
            "cargo nextest run --locked --workspace --all-features --profile ci --run-ignored all "
            + self.runner("own_temp_dir"),
            f"netsim bins {self.target}/debug",
            "cargo test --locked --workspace --all-features --doc",
            # the flags the book shows, against the irsync the tests built:
            # no build of its own, which would compile again (#599)
            f"python3 site/tools/check.py --irsync {self.target}/debug/irsync",
            # where cargo unpacked the crates of this worktree's last pack
            "cargo metadata --quiet --offline --format-version 1 "
            f"--manifest-path {self.target}/package/unpack-probe/Cargo.toml "
            "--config source.crates-io.replace-with='packed' "
            f"--config source.packed.local-registry='{self.target}/package/tmp-registry'",
            "cargo clean --locked " + " ".join(f"-p {c}" for c in workspace_crates()),
            "cargo package --locked --allow-dirty --workspace",
            f"pack target {self.target}",
        ])

    def test_check_on_github_packs_outside_the_cached_target(self):
        # The pack's builds would fill the Rust cache, which saves target/:
        # on GitHub it builds under RUNNER_TEMP instead (#1073).
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        temp = tempfile.mkdtemp(prefix="ci-runner-temp-")
        self.addCleanup(shutil.rmtree, temp, ignore_errors=True)
        r, calls = self.run_check(["check"], "echo Linux", fakes,
                                  env={"GITHUB_ACTIONS": "true", "RUNNER_TEMP": temp,
                                       "CARGO_BUILD_TARGET": "x86_64-unknown-linux-musl"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"pack target {temp}/pack-target", calls)
        probe = [c for c in calls if "unpack-probe/Cargo.toml" in c]
        self.assertTrue(probe and f"{temp}/pack-target/package/" in probe[0], calls)

    def test_check_on_github_packs_on_the_x86_64_linux_job_only(self):
        # Packing gives the same result on both Linux jobs; the x86_64 one
        # ends first, so only it packs (#1065).
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        for target, packs in (("x86_64-unknown-linux-musl", 1), ("aarch64-unknown-linux-musl", 0),
                              ("x86_64-unknown-linux-gnu", 0), ("", 0)):
            with self.subTest(target=target):
                r, calls = self.run_check(["check"], "echo Linux", fakes,
                                          env={"GITHUB_ACTIONS": "true", "CARGO_BUILD_TARGET": target})
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(len([c for c in calls if c.startswith("cargo package")]), packs, calls)
        # Off GitHub, Linux packs whatever the target.
        r, calls = self.run_check(["check"], "echo Linux", fakes,
                                  env={"CARGO_BUILD_TARGET": "aarch64-unknown-linux-musl"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len([c for c in calls if c.startswith("cargo package")]), 1, calls)

    def test_check_without_the_built_irsync_fails_plainly(self):
        # The flag check takes the irsync the tests built. Without it, the
        # check says so instead of building it or running something else.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Linux", fakes, built=())
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(f"ci.sh: {self.target}/debug/irsync is missing: the tests should have built it",
                      r.stderr)
        self.assertFalse([c for c in calls if "check.py" in c or c.startswith("cargo build")], calls)

    def test_check_packs_the_whole_workspace(self):
        # Each crate is packed and built from its packed files, so a file
        # that reaches outside its crate fails here and not at publish time.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Linux", fakes)
        self.assertEqual(r.returncode, 0, r.stderr)
        packs = [c for c in calls if c.startswith("cargo package")]
        self.assertEqual(len(packs), 1, calls)
        self.assertIn("--workspace", packs[0])
        self.assertNotIn("--no-verify", packs[0])

    def test_check_cleans_every_crate_before_it_packs(self):
        # A pack at an unchanged version builds on what an earlier pack
        # compiled, as cargo takes a registry crate of the same version to be
        # unchanged; the clean right before it drops those copies.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Linux", fakes)
        self.assertEqual(r.returncode, 0, r.stderr)
        at = [i for i, c in enumerate(calls) if c.startswith("cargo package")][0]
        clean = calls[at - 1].split()
        self.assertEqual(clean[:3], ["cargo", "clean", "--locked"], calls)
        self.assertEqual(clean[3::2], ["-p"] * len(workspace_crates()), clean)
        names = clean[4::2]
        self.assertIn("irsync-proto", names)
        self.assertEqual(sorted(names), sorted(workspace_crates()))
        self.assertEqual(len(names), len(os.listdir(os.path.join(ROOT, "crates"))))

    def test_check_on_githubs_macos_does_not_pack(self):
        # Linux packs on GitHub; on the slow macOS runner it took eight
        # minutes. A Mac of your own still packs.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Darwin", fakes, env={"GITHUB_ACTIONS": "true"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse([c for c in calls if c.startswith("cargo package")], calls)
        r, calls = self.run_check(["check"], "echo Darwin", fakes)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len([c for c in calls if c.startswith("cargo package")]), 1, calls)

    def test_check_on_windows_does_not_pack(self):
        # Packing is the same on every system, and its second build of every
        # crate filled the disk of GitHub's Windows runner (#490).
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse([c for c in calls if c.startswith("cargo package")], calls)

    def test_check_on_githubs_windows_leaves_the_fuzz_lock_to_linux(self):
        # On GitHub's Windows runners the check fetched the index and the
        # fuzz-only crates, 26 to 46 s on CI's slowest job (#600); the
        # answer is the same on every system, and Linux gives it. A Windows
        # machine of your own still checks.
        lock = "cargo metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml"
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES, env={"GITHUB_ACTIONS": "true"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn(lock, calls)
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(lock, calls)
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        r, calls = self.run_check(["check"], "echo Linux", fakes, env={"GITHUB_ACTIONS": "true"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(lock, calls)

    def test_check_on_github_leaves_clippy_to_typecheck(self):
        # typecheck runs the same clippy for every platform on every pull
        # request. On Windows it took 4 to 5 minutes of CI's slowest jobs
        # (#988); on Linux and macOS it was 30 to 50 s more (#1076). A
        # machine of your own runs it. The clippy without default features,
        # which typecheck does not run, stays on Linux and macOS.
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        github = {"GITHUB_ACTIONS": "true"}
        for uname, fake, env, all_features, no_default in [
            (WINDOWS, WINDOWS_FAKES, github, 0, 0),
            (WINDOWS, WINDOWS_FAKES, None, 1, 0),
            ("echo Darwin", fakes, github, 0, 1),
            ("echo Darwin", fakes, None, 1, 1),
            ("echo Linux", fakes, github, 0, 1),
            ("echo Linux", fakes, None, 1, 1),
        ]:
            with self.subTest(uname=uname, env=env):
                r, calls = self.run_check(["check"], uname, fake, env=env)
                self.assertEqual(r.returncode, 0, r.stderr)
                clippy = [c for c in calls if c.startswith("cargo clippy")]
                self.assertEqual(len([c for c in clippy if "--all-features" in c]), all_features, calls)
                self.assertEqual(len([c for c in clippy if "--no-default-features" in c]), no_default,
                                 calls)

    def test_check_on_github_runs_the_tool_tests_on_one_linux_job(self):
        # Their result is the same on both Linux jobs; the x86_64 one
        # ends first, so only it runs them (#1076).
        # macOS runs them too, and a Linux machine of your own whatever its
        # target.
        tool_tests = "python3 tools/run-unittests.py -s tools/tests"
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        for uname, env, want in [
            ("echo Linux", {"GITHUB_ACTIONS": "true", "CARGO_BUILD_TARGET": "x86_64-unknown-linux-musl"}, 1),
            ("echo Linux", {"GITHUB_ACTIONS": "true", "CARGO_BUILD_TARGET": "aarch64-unknown-linux-musl"}, 0),
            ("echo Linux", {"GITHUB_ACTIONS": "true", "CARGO_BUILD_TARGET": "x86_64-unknown-linux-gnu"}, 0),
            ("echo Linux", {"CARGO_BUILD_TARGET": "aarch64-unknown-linux-musl"}, 1),
            ("echo Darwin", {"GITHUB_ACTIONS": "true"}, 1),
        ]:
            with self.subTest(uname=uname, env=env):
                r, calls = self.run_check(["check"], uname, fakes, env=env)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(calls.count(tool_tests), want, calls)

    def test_script_tests_run_by_name_only(self):
        # CI's windows-scripts job. workflows and check run them otherwise.
        self.assertNotIn("script-tests", ci_constant("ALL_JOBS"))
        r, calls = self.run_check(["script-tests"], WINDOWS, WINDOWS_FAKES)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(calls, [" ".join(ci_constant("SCRIPT_TESTS"))])

    def test_check_runs_the_script_tests_on_macos_and_windows(self):
        # The workflows job runs them on Linux; check runs them on macOS and
        # Windows, so every system runs them in CI (#720). Not on GitHub's
        # Windows: there the windows-scripts job does, next to it (#988).
        # GitHub's Intel Mac included since minisign 2 has a build for it (#767).
        # CI_SKIP_SCRIPT_TESTS=1, which CI sets when a change touches no
        # script, leaves them to the workflows job (#1068).
        script_tests = " ".join(ci_constant("SCRIPT_TESTS"))
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "rustfmt")}
        github = {"GITHUB_ACTIONS": "true"}
        skip = {"GITHUB_ACTIONS": "true", "CI_SKIP_SCRIPT_TESTS": "1"}
        for uname, fake, env, want in [
            (WINDOWS, WINDOWS_FAKES, None, True),
            (WINDOWS, WINDOWS_FAKES, github, False),
            (WINDOWS, WINDOWS_FAKES, {"CI_SKIP_SCRIPT_TESTS": "1"}, False),
            ("echo Darwin", fakes, None, True),
            ("echo Darwin", fakes, github, True),
            ("echo Darwin", fakes, skip, False),
            ("echo Darwin", fakes, {"GITHUB_ACTIONS": "true", "CI_SKIP_SCRIPT_TESTS": ""}, True),
            ("echo Linux", fakes, None, False),
            ("echo Linux", fakes, github, False),
        ]:
            with self.subTest(uname=uname, env=env):
                r, calls = self.run_check(["check"], uname, fake, env=env)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(calls.count(script_tests), int(want), calls)

    def test_check_on_githubs_windows_and_macos_takes_their_profiles(self):
        # On GitHub's slow Windows and macOS runners nextest leaves out slow
        # tests that Linux runs (.config/nextest.toml, #598). A machine of
        # your own, and Linux, take the plain ci profile.
        def profiles(calls):
            return [c.split("--profile ")[1].split()[0]
                    for c in calls if c.startswith("cargo nextest run")]
        fakes = {n: "" for n in ("python3", "rsync", "pandoc", "mandoc", "touch", "rustfmt")}
        github = {"GITHUB_ACTIONS": "true"}
        for uname, fake, env, want in [
            (WINDOWS, WINDOWS_FAKES, github, "ci-windows"),
            (WINDOWS, WINDOWS_FAKES, None, "ci"),
            ("echo Darwin", fakes, github, "ci-macos"),
            ("echo Darwin", fakes, None, "ci"),
            ("echo Linux", fakes, github, "ci"),
        ]:
            with self.subTest(uname=uname, env=env):
                r, calls = self.run_check(["check"], uname, fake, env=env)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(profiles(calls), [want], calls)
                # No build of the fault binaries of its own: the netstress
                # tests take the tests' build, netsim through --all-features
                # (#1073).
                self.assertFalse([c for c in calls if "--features netsim" in c], calls)
                self.assertIn(f"netsim bins {self.target}/debug", calls)

    def test_a_failing_smoke_step_fails_the_check(self):
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES, fail="fileset.exe update ")
        self.assertNotEqual(r.returncode, 0)
        # The calls stop at the failing update: no check after it.
        self.assertIn("fileset.exe update ", calls[-1])
        # Two checks before it: the tree's and the first copy's.
        self.assertEqual(len([c for c in calls if "fileset.exe check " in c]), 2, calls)
        self.assertNotIn("passed", r.stdout)
        # The temporary directory is gone all the same.
        tree = calls[-1].split()[-1]
        self.assertTrue(tree.endswith("/tree"), tree)
        self.assertFalse(os.path.exists(os.path.dirname(tree)))

    def test_a_daemon_that_does_not_start_fails_the_check(self):
        # The daemon exits before it prints where it listens.
        r, calls = self.run_check(["check"], WINDOWS, WINDOWS_FAKES, fail=" daemon --listen ")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("ci.sh: the smoke run's irsync daemon did not start", r.stderr)
        self.assertIn(" daemon --listen ", calls[-1])
        self.assertNotIn("passed", r.stdout)
        tree = [c for c in calls if "filegen.exe run --seed " in c][0].split()[-1]
        self.assertFalse(os.path.exists(os.path.dirname(tree)))

    def test_job_builds_then_packs(self):
        runs = ci_job_runs("freebsd-build")
        build = runs.index(["env", "f'CARGO_DIST_TARGET={target}'", "packaging/dist/build.sh"])
        pack = runs.index(["packaging/tarball.sh", "target", "packaging/dist", "target/distrib"])
        self.assertLess(build, pack)
        # Before both, where a FAT32 volume is named: the tests on it (#1304),
        # then those of the UDP sockets (#1355).
        fat = runs.index(["cargo", "test", "--locked", "-p", "irsync-platform", "--all-features",
                          "--", "FREEBSD_FAT_TESTS"])
        udp = runs.index(["cargo", "test", "--locked", "-p", "irsync-platform", "--all-features",
                          "--", "FREEBSD_UDP_TESTS"])
        self.assertLess(fat, udp)
        self.assertLess(udp, build)
        # Each filter names a module that is there and holds tests, or cargo
        # would run none and pass.
        for name in ["FREEBSD_FAT_TESTS", "FREEBSD_UDP_TESTS"]:
            module = ci_constant(name)
            self.assertRegex(module, r"^(\w+::)+$")
            path = os.path.join(ROOT, "crates", "irsync-platform", "src", *module.split("::")[:-1]) + ".rs"
            with open(path) as f:
                self.assertGreaterEqual(f.read().count("#[test]"), 3, name)
        # Both CPUs, by what FreeBSD's uname -m says.
        self.assertEqual(ci_constant("FREEBSD_TARGETS"),
                         {"amd64": "x86_64-unknown-freebsd", "arm64": "aarch64-unknown-freebsd"})

    def typecheck_lines(self):
        """tools/typecheck-targets as (target, [crate to leave out, ...]) pairs."""
        with open(os.path.join(ROOT, "tools", "typecheck-targets")) as f:
            words = [l.split("#")[0].split() for l in f]
        return [(w[0], w[1:]) for w in words if w]

    def run_typecheck(self, fail=None, missing=(), uname=None):
        """Runs the typecheck job with a fake cargo that logs each call as
        one line, and a rustup with every listed target installed but those
        in missing. With fail, a substring of a cargo call: that call exits 1."""
        log = os.path.join(tempfile.mkdtemp(prefix="ci-typecheck-log-"), "calls")
        self.addCleanup(shutil.rmtree, os.path.dirname(log), ignore_errors=True)
        stop = f'case "$*" in *"{fail}"*) exit 1 ;; esac; ' if fail else ""
        targets = "\\n".join(t for t, _ in self.typecheck_lines() if t not in missing)
        rustup = f"""case "$*" in
  "target list --installed") printf '{targets}\\n' ;;
  *) echo "rustc 1.0.0" ;;
esac"""
        r = self.run_with(["typecheck"], f'echo "cargo $*" >> {log}; {stop}exit 0', rustup=rustup,
                          uname=uname, fakes=WINDOWS_FAKES if uname == WINDOWS else None)
        calls = []
        if os.path.exists(log):
            with open(log) as f:
                calls = f.read().splitlines()
        return r, calls

    def test_help_lists_typecheck(self):
        r = subprocess.run([CI, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertRegex(r.stdout, r"(?m)^  typecheck ")

    def test_typecheck_only_when_named(self):
        # Eight clippy runs: never part of a run of every job.
        self.assertIn("check", ci_constant("ALL_JOBS"))
        self.assertNotIn("typecheck", ci_constant("ALL_JOBS"))

    def test_typecheck_covers_every_platform(self):
        targets = [t for t, _ in self.typecheck_lines()]
        for cpu in ("x86_64", "aarch64"):
            for rest in ("unknown-linux-musl", "unknown-linux-gnu", "apple-darwin", "unknown-freebsd",
                         "pc-windows-msvc"):
                self.assertIn(f"{cpu}-{rest}", targets)

    def test_typecheck_runs_the_workspace_without_what_each_target_leaves_out(self):
        r, calls = self.run_typecheck()
        self.assertEqual(r.returncode, 0, r.stderr)
        want = [f"cargo clippy --locked --workspace {''.join('--exclude ' + c + ' ' for c in out)}"
                f"--all-targets --all-features --target {t} -- -D warnings" for t, out in self.typecheck_lines()]
        self.assertEqual(calls[:-1], want)

    def test_typecheck_ends_with_a_run_without_the_tests(self):
        # With --all-targets the tests' dependencies turn on features for
        # every crate, which hides a feature that forgot to ask for what it
        # needs (#1456).
        r, calls = self.run_typecheck()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(calls[-1], "cargo clippy --locked --workspace --all-features"
                                    " --target x86_64-unknown-linux-musl -- -D warnings")

    def test_typecheck_names_a_failure_without_the_tests(self):
        r, _ = self.run_typecheck(fail="--workspace --all-features ")
        self.assertEqual(r.returncode, 1)
        self.assertIn("ci.sh: typecheck failed for: x86_64-unknown-linux-musl (without the tests)\n", r.stderr)

    def test_typecheck_leaves_out_nothing(self):
        # A new crate is checked everywhere unless a line leaves it out, and
        # no platform has a crate it cannot check today. arm64 Windows checks
        # the crates that build ring too.
        for t, out in self.typecheck_lines():
            self.assertEqual(out, [], t)

    def test_typecheck_runs_on_windows_when_named(self):
        # A bare ci.sh runs only check there; typecheck has to be named.
        r, calls = self.run_typecheck(uname=WINDOWS)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(calls), len(self.typecheck_lines()) + 1)
        self.assertTrue(all(c.startswith("cargo clippy --locked ") for c in calls), calls)

    def test_typecheck_goes_on_after_a_failure_and_names_it(self):
        r, calls = self.run_typecheck(fail="--target x86_64-apple-darwin ")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(len(calls), len(self.typecheck_lines()) + 1)
        self.assertIn("ci.sh: typecheck failed for: x86_64-apple-darwin\n", r.stderr)

    def test_typecheck_needs_the_targets(self):
        r, calls = self.run_typecheck(missing=("aarch64-unknown-freebsd",))
        self.assertEqual(r.returncode, 1)
        self.assertIn("ci.sh: Rust target aarch64-unknown-freebsd not installed; tools/dev-setup.sh installs it",
                      r.stderr)
        self.assertEqual(calls, [])


class QuickTests(unittest.TestCase):
    """The quick job in tools/ci.py (#988), on a small git repository of its
    own. cargo does not run: run() is a stand-in that keeps the commands."""

    CLIPPY = ["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--all-features",
              "--", "-D", "warnings"]
    FMT = ["cargo", "fmt", "--all", "--check"]

    def setUp(self):
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="ci-quick-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        spec = importlib.util.spec_from_file_location("ci", CI_PY)
        self.ci = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.ci)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(self.tmp)
        env = {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1", "CARGO_TARGET_DIR": "",
               **{f"GIT_{who}_{what}": value for who in ("AUTHOR", "COMMITTER")
                  for what, value in (("NAME", "t"), ("EMAIL", "t@example.com"))}}
        patch = mock.patch.dict(os.environ, env)
        patch.start()
        self.addCleanup(patch.stop)
        for var in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):  # set inside a git hook
            os.environ.pop(var, None)
        self.put("Cargo.toml", "[workspace]\n")
        self.put("README.md")
        self.put(".gitignore", "target/\n")
        for crate in ("low", "high"):
            self.put(f"crates/{crate}/Cargo.toml", f'[package]\nname = "{crate}"\n')
            self.put(f"crates/{crate}/src/lib.rs")
        for test in ("resume", "cli", "slow_one"):
            self.put(f"crates/high/tests/{test}.rs")
        self.put("crates/high/tests/common/mod.rs")
        self.put(".config/nextest.toml", '[profile.quick]\nglobal-timeout = "30s"\n'
                 'default-filter = "not (binary(slow_one) | binary(slow_two))"\n')
        self.git("init", "-q", "-b", "main")
        self.commit()
        self.git("checkout", "-q", "-b", "work")

    def put(self, path, text="// text\n"):
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
        with open(path, "a") as f:
            f.write(text)

    def git(self, *args):
        subprocess.run(["git", *args], check=True, capture_output=True)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")

    def quick(self, base="main", fail=None, junit=None):
        """Runs the job. The commands it ran, what it printed at the end, and
        whether it failed. fail: a word of the command that fails. junit: the
        report of the integration tests, which then exit with 100."""
        ran = []

        def run(cmd, check=True, **kw):
            ran.append(cmd)
            rc = 1 if fail and fail in cmd else 0
            if junit is not None and "--test" in cmd:
                self.put("target/nextest/quick/junit.xml", junit)
                rc = 100
            if rc and check:
                raise self.ci.Failed(rc)
            return rc

        class Clippy:
            def __init__(self, cmd, env):
                ran.append(cmd)
                envs.append(env)

            def finish(self):
                if fail and fail in ran[1]:
                    raise failure(1)

            def stop(self):
                stopped.append(True)

        failure, envs, stopped = self.ci.Failed, [], []
        self.clippy_envs, self.clippy_stopped = envs, stopped
        self.ci.base = base
        failed = False
        with mock.patch.object(self.ci, "run", run), mock.patch.object(self.ci, "Beside", Clippy), contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()):
            try:
                self.ci.job_quick()
            except self.ci.Failed:
                failed = True
        return ran, "\n".join(self.ci.closing), failed

    def units(self, *crates):
        return ["cargo", "nextest", "run", "--locked", "--workspace", "--all-features",
                "--profile", "quick-units", "--no-tests", "pass", "--lib",
                "-E", " | ".join(f"package(={c})" for c in crates)]

    def files(self, *files):
        return ["cargo", "nextest", "run", "--locked", "--workspace", "--all-features", "--profile", "quick",
                "--no-tests", "pass", *(w for f in files for w in ("--test", f)),
                "-E", " | ".join(f"binary_id(=high::{f})" for f in files)]

    def test_a_changed_crate_gets_clippy_and_its_unit_tests(self):
        self.put("crates/low/src/lib.rs")
        self.commit()
        ran, _, failed = self.quick()
        self.assertFalse(failed)
        self.assertEqual(ran, [self.FMT, self.CLIPPY, self.units("low")])

    def test_uncommitted_staged_and_new_files_count(self):
        self.put("crates/low/src/lib.rs")
        self.git("add", "-A")
        self.put("crates/high/src/new.rs")
        ran, _, _ = self.quick()
        self.assertEqual(ran[2:], [self.units("high", "low")])

    def test_a_changed_test_file_runs_without_the_crates_unit_tests(self):
        self.put("crates/high/tests/resume.rs")
        self.put("crates/high/tests/cli.rs")
        ran, _, _ = self.quick()
        self.assertEqual(ran, [self.FMT, self.CLIPPY, self.files("cli", "resume")])

    def test_a_slow_test_file_is_left_to_ci_and_named(self):
        self.put("crates/high/tests/slow_one.rs")
        ran, end, _ = self.quick()
        self.assertEqual(ran, [self.FMT, self.CLIPPY])
        self.assertIn("slow_one", end)
        self.assertNotIn("slow_two", end)

    def test_shared_helpers_are_only_compiled(self):
        self.put("crates/high/tests/common/mod.rs")
        ran, end, _ = self.quick()
        self.assertEqual(ran, [self.FMT, self.CLIPPY])
        self.assertIn("tests/common", end)

    def test_a_removed_test_file_is_not_asked_for(self):
        os.remove("crates/high/tests/resume.rs")
        ran, _, _ = self.quick()
        self.assertEqual(ran, [self.FMT, self.CLIPPY])

    def test_dependencies_run_every_unit_test(self):
        for path in ("Cargo.lock", "Cargo.toml", "rust-toolchain.toml", "crates/low/Cargo.toml"):
            with self.subTest(path=path):
                self.put(path, "# text\n")
                ran, _, _ = self.quick()
                self.assertEqual(ran[2:], [self.units("high", "low")])
                self.git("reset", "-q", "--hard")
                self.git("clean", "-qfd")

    def test_a_change_without_rust_runs_only_the_formatting(self):
        self.put("README.md")
        self.put("book/src/page.md")
        self.put("crates/low/README.md")
        ran, _, _ = self.quick()
        self.assertEqual(ran, [self.FMT])

    def test_base_is_the_branch_below_in_a_stack(self):
        self.put("crates/low/src/lib.rs")
        self.commit()
        self.git("checkout", "-q", "-b", "upper")
        self.put("crates/high/src/lib.rs")
        self.commit()
        self.assertEqual(self.quick()[0][2:], [self.units("high", "low")])
        self.assertEqual(self.quick(base="work")[0][2:], [self.units("high")])

    def test_what_main_gained_since_does_not_count(self):
        self.put("crates/low/src/lib.rs")
        self.commit()
        self.git("checkout", "-q", "main")
        self.put("crates/high/src/lib.rs")
        self.commit()
        self.git("checkout", "-q", "work")
        self.assertEqual(self.quick()[0][2:], [self.units("low")])

    def test_programs_the_unit_tests_run_are_built_first(self):
        self.put("crates/stress/Cargo.toml", '[package]\nname = "irsync-stress"\n')
        self.put("crates/stress/src/lib.rs")
        self.commit()
        self.put("crates/stress/src/lib.rs")
        ran, _, failed = self.quick(base="work")
        self.assertFalse(failed)
        self.assertEqual(ran[2:], [
            ["cargo", "build", "--locked", "--workspace", "--all-features", "--bin", "filegen"],
            self.units("irsync-stress"),
        ])

    def test_unit_programs_names_every_program_the_stress_tests_run(self):
        # The stress crate finds its programs with workspace_bin("NAME"): a
        # new one there needs its line in UNIT_PROGRAMS, or quick fails in
        # a new worktree (#1074).
        found = set()
        for here, _, names in os.walk(os.path.join(ROOT, "crates", "irsync-stress", "src")):
            for name in names:
                if name.endswith(".rs"):
                    with open(os.path.join(here, name), encoding="utf-8") as f:
                        found |= set(re.findall(r'workspace_bin\("([\w-]+)"\)', f.read()))
        self.assertTrue(found)
        self.assertEqual(found, set(self.ci.UNIT_PROGRAMS["irsync-stress"]))

    def test_an_unknown_base_fails(self):
        ran, _, failed = self.quick(base="nowhere")
        self.assertTrue(failed)
        self.assertEqual(ran, [])

    def test_a_formatting_failure_stops_it(self):
        self.put("crates/low/src/lib.rs")
        ran, _, failed = self.quick(fail="fmt")
        self.assertTrue(failed)
        self.assertEqual(ran, [self.FMT])

    def test_a_clippy_failure_fails_it(self):
        self.put("crates/low/src/lib.rs")
        _, _, failed = self.quick(fail="clippy")
        self.assertTrue(failed)

    def test_clippy_runs_beside_the_tests_in_a_build_folder_of_its_own(self):
        # cargo locks a build folder, so in the same one they would wait for
        # each other.
        self.put("crates/low/src/lib.rs")
        self.quick()
        self.assertEqual(self.clippy_envs[0]["CARGO_TARGET_DIR"], os.path.join("target", "quick-clippy"))
        self.assertEqual(self.clippy_stopped, [])

    def test_a_failing_test_stops_clippy(self):
        self.put("crates/low/src/lib.rs")
        _, _, failed = self.quick(fail="--lib")
        self.assertTrue(failed)
        self.assertEqual(self.clippy_stopped, [True])

    def test_beside_shows_the_output_at_the_end_and_fails_as_the_command(self):
        code = "import os, sys; print(os.environ['WORD']); sys.exit(int(os.environ['RC']))"
        for rc in (0, 3):
            with self.subTest(rc=rc), contextlib.redirect_stdout(io.StringIO()) as out:
                env = dict(os.environ, WORD="hello", RC=str(rc))
                beside = self.ci.Beside([sys.executable, "-c", code], env)
                if rc:
                    with self.assertRaises(self.ci.Failed) as e:
                        beside.finish()
                    self.assertEqual(e.exception.code, rc)
                else:
                    beside.finish()
                self.assertIn("hello", out.getvalue())

    def test_the_slow_unit_tests_of_the_profile_exist(self):
        with open(os.path.join(ROOT, ".config", "nextest.toml"), "rb") as f:
            names = re.findall(r"test\(=([\w:]+)\)", tomllib.load(f)["profile"]["quick-units"]["default-filter"])
        self.assertTrue(names)
        code = subprocess.run(["grep", "-rhoE", r"fn \w+\(", os.path.join(ROOT, "crates"), "--include=*.rs"],
                              capture_output=True, text=True).stdout
        for name in names:
            self.assertTrue(f"fn {name.split('::')[-1]}(" in code, f"no test {name}")

    @staticmethod
    def junit(*cases):
        """A nextest report of (test, seconds it ran, failure type or None)."""
        body = "".join(f'<testcase name="{n}" classname="high::cli" timestamp="2026-12-20T13:00:00.000+01:00" '
                       f'time="{s}">' + (f'<failure message="m" type="{f}">m</failure>' if f else "")
                       + "</testcase>" for n, s, f in cases)
        return (f'<?xml version="1.0" encoding="UTF-8"?><testsuites name="nextest-run" '
                f'timestamp="2026-12-20T13:00:00.000+01:00" time="30.0"><testsuite name="high::cli">'
                f"{body}</testsuite></testsuites>")

    def test_tests_stopped_by_the_limit_are_left_to_ci(self):
        self.put("crates/high/tests/cli.rs")
        _, end, failed = self.quick(junit=self.junit(("fine", 1, None), ("long", 30.004, "test abort")))
        self.assertFalse(failed)
        self.assertIn("30 s", end)
        self.assertIn("high::cli long", end)
        self.assertNotIn("fine", end)

    def test_a_real_failure_fails_also_when_the_limit_stopped_others(self):
        self.put("crates/high/tests/cli.rs")
        for case in (("bad", 1, "test failure with exit code 101"), ("crash", 2, "test abort")):
            with self.subTest(case=case):
                _, _, failed = self.quick(junit=self.junit(case, ("long", 30.004, "test abort")))
                self.assertTrue(failed)
                os.remove("target/nextest/quick/junit.xml")

    def test_a_report_of_an_earlier_run_does_not_count(self):
        # The build failed, so nextest wrote no report.
        self.put("target/nextest/quick/junit.xml", self.junit(("long", 30.004, "test abort")))
        self.put("crates/high/tests/cli.rs")
        _, _, failed = self.quick(fail="--test")
        self.assertTrue(failed)

    def test_it_says_how_long_it_took_and_what_ci_still_has_to_do(self):
        self.put("crates/low/src/lib.rs")
        _, end, _ = self.quick()
        self.assertRegex(end, r"quick took \d+ s")
        self.assertIn("Left to CI:", end)

    def test_only_when_named(self):
        self.assertIn("quick", ci_constant("ALL_JOBS") + self.ci.JOBS)
        self.assertNotIn("quick", ci_constant("ALL_JOBS"))

    def test_base_needs_quick_and_a_value(self):
        for argv in (["--base", "main"], ["check", "--base", "main"], ["quick", "--base"]):
            with self.subTest(argv=argv), contextlib.redirect_stderr(io.StringIO()) as e:
                self.assertEqual(self.ci.main(argv), 2)
                self.assertIn("--base", e.getvalue())

    def test_the_slow_files_of_the_profile_exist(self):
        os.chdir(ROOT)
        slow, limit = self.ci.quick_profile()
        self.assertEqual(limit, 30)
        self.assertIn("onboard_e2e", slow)
        for name in slow:
            self.assertTrue(os.path.isfile(f"crates/irsync/tests/{name}.rs"), name)


@unittest.skipUnless(shutil.which("cargo"), "needs cargo")
class RemoveUnpackedCratesTests(unittest.TestCase):
    """remove_unpacked_crates in tools/ci.py, with the real cargo on small
    workspaces and a CARGO_HOME of their own. No network."""

    def setUp(self):
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="ci-unpacked-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.env = {k: v for k, v in os.environ.items()
                    if k not in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "CARGO_BUILD_BUILD_DIR")}
        self.env.update(CARGO_HOME=os.path.join(self.tmp, "home"), CARGO_NET_OFFLINE="true")
        spec = importlib.util.spec_from_file_location("ci", CI_PY)
        self.ci = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.ci)

    def workspace(self, name, function):
        """A workspace of two crates, the second calling FUNCTION of the first."""
        top = os.path.join(self.tmp, name)
        files = {
            "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n',
            "crates/low/src/lib.rs": f"pub fn {function}() {{}}\n",
            "crates/high/src/lib.rs": f"pub fn high() {{ low::{function}() }}\n",
        }
        for crate, deps in (("low", ""), ("high", '[dependencies]\nlow = { path = "../low", version = "0.1.0" }\n')):
            files[f"crates/{crate}/Cargo.toml"] = (f'[package]\nname = "{crate}"\nversion = "0.1.0"\n'
                                                   f'edition = "2021"\n{deps}')
        for path, text in files.items():
            os.makedirs(os.path.dirname(os.path.join(top, path)), exist_ok=True)
            with open(os.path.join(top, path), "w") as f:
                f.write(text)
        # The repository's Rust, not the machine's default one.
        shutil.copy(os.path.join(ROOT, "rust-toolchain.toml"), top)
        return top

    def pack(self, top):
        """cargo clean and cargo package, as job_check runs them."""
        subprocess.run(["cargo", "clean", "-p", "low", "-p", "high"], cwd=top, env=self.env,
                       capture_output=True)
        return subprocess.run(["cargo", "package", "--allow-dirty", "--workspace"], cwd=top, env=self.env,
                              capture_output=True, text=True)

    def remove(self, top):
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(top)
        with mock.patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            self.ci.remove_unpacked_crates("target")
        os.chdir(here)

    def unpacked(self):
        src = os.path.join(self.env["CARGO_HOME"], "registry", "src")
        return {d: sorted(os.listdir(os.path.join(src, d))) for d in os.listdir(src)}

    def test_a_pack_after_a_change_at_the_same_version_passes(self):
        top = self.workspace("one", "old")
        r = self.pack(top)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.workspace("one", "new")
        # What this is for: cargo builds high against the low it unpacked
        # before (#947). When this fails, cargo may have mended that, and
        # remove_unpacked_crates can go.
        r = self.pack(top)
        self.assertNotEqual(r.returncode, 0, r.stderr)
        self.assertIn("cannot find function `new` in crate `low`", r.stderr)
        self.remove(top)
        r = self.pack(top)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_other_worktrees_keep_their_unpacked_crates(self):
        # Another worktree may be packing right now.
        one, two = self.workspace("one", "old"), self.workspace("two", "old")
        r = self.pack(one)
        self.assertEqual(r.returncode, 0, r.stderr)
        before = self.unpacked()
        r = self.pack(two)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self.unpacked()), 2)
        # Also when target/, which cargo clean empties, is gone.
        shutil.rmtree(os.path.join(two, "target"))
        self.remove(two)
        self.assertEqual(self.unpacked(), before)

    def test_before_the_first_pack_it_leaves_nothing_behind(self):
        self.remove(self.workspace("one", "old"))
        self.assertEqual(self.unpacked(), {})

    def test_it_removes_nothing_when_cargo_names_another_folder(self):
        top = self.workspace("one", "old")
        keep = os.path.join(self.tmp, "keep", "unpack-probe-0.0.0")
        os.makedirs(keep)
        self.ci.output = lambda cmd, **kw: (
            '{"packages": [{"name": "unpack-probe", "manifest_path": "%s/Cargo.toml"}]}' % keep)
        with self.assertRaises(self.ci.Failed), contextlib.redirect_stderr(io.StringIO()) as e:
            self.remove(top)
        self.assertIn("unpacked", e.getvalue())
        self.assertTrue(os.path.isdir(keep))


class RefuseLeftoversTests(unittest.TestCase):
    """refuse_leftovers, after the tests of `tools/ci.sh check` passed."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        spec = importlib.util.spec_from_file_location("ci", CI_PY)
        self.ci = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.ci)

    def test_it_says_what_was_left_and_when_it_was_made(self):
        os.makedirs(os.path.join(self.tmp, ".tmpA", "index"))
        os.mkdir(os.path.join(self.tmp, ".tmpA", "root"))
        with open(os.path.join(self.tmp, ".tmpA", "index", "x.sqlite"), "w"):
            pass
        os.mkdir(os.path.join(self.tmp, ".tmpB"))
        with self.assertRaises(self.ci.Failed), contextlib.redirect_stderr(io.StringIO()) as e:
            self.ci.refuse_leftovers(self.tmp)
        self.assertRegex(e.getvalue(),
                         r"\.tmpA, \d\d:\d\d:\d\d UTC: index/, index/x\.sqlite, root/\n")
        self.assertRegex(e.getvalue(), r"\.tmpB, \d\d:\d\d:\d\d UTC: empty\n")

    def test_it_names_the_test_that_left_a_folder(self):
        # As crates/irsync-stress/examples/own_temp_dir.rs lays them out.
        os.makedirs(os.path.join(self.tmp, "4711", ".tmpA", "index"))
        with open(os.path.join(self.tmp, "4711.test"), "w", encoding="utf-8") as f:
            f.write("irsync::gc old_state_goes\n")
        # One that left nothing is not named.
        os.mkdir(os.path.join(self.tmp, "4712"))
        with open(os.path.join(self.tmp, "4712.test"), "w", encoding="utf-8") as f:
            f.write("irsync::gc clean\n")
        with self.assertRaises(self.ci.Failed), contextlib.redirect_stderr(io.StringIO()) as e:
            self.ci.refuse_leftovers(self.tmp)
        self.assertIn("left 1 temporary folders in ", e.getvalue())
        self.assertRegex(e.getvalue(),
                         r"  4711/\.tmpA, \d\d:\d\d:\d\d UTC, by irsync::gc old_state_goes: index/\n")
        self.assertNotIn("clean", e.getvalue())

    def test_it_removes_the_folder_when_nothing_was_left(self):
        top = os.path.join(self.tmp, "t")
        os.makedirs(os.path.join(top, "4711"))
        with open(os.path.join(top, "4711.test"), "w", encoding="utf-8") as f:
            f.write("irsync::gc clean\n")
        self.ci.refuse_leftovers(top)
        self.assertFalse(os.path.exists(top))


if __name__ == "__main__":
    unittest.main()
