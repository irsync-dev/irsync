"""Tests for the stress tools run by uv (#389): breadth, sweep, matrix,
paranoid-check and clean-check, and tools/wireshark/open-capture, each
through its .sh stand-in, with small fake programs in place of the
harnesses, filegen, fileset and wireshark."""
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
STRESS = os.path.join(ROOT, "crates", "irsync-stress", "tools")
sys.path.insert(0, STRESS)
import runs  # noqa: E402

# irsync-stress ... --direction D --seed S ... ROOT -- CLIENT...: logs its
# arguments, makes the root's trees, and fails the seeds in FAIL_SEEDS.
# LEAVE_PART leaves a staging file in the destination.
STRESS_FAKE = """#!/bin/sh
prev=; root=; seed=; dir=
for a; do
    if [ "$a" = "--" ]; then root=$prev; break; fi
    case $prev in --seed) seed=$a ;; --direction) dir=$a ;; esac
    prev=$a
done
printf '%s\\n' "$*" >"$LOG/$dir-$seed.args"
mkdir -p "$root/DST/data" "$root/SRC/data"
if [ -n "${LEAVE_PART:-}" ]; then : >"$root/DST/data/.irsync.f.part"; fi
echo "run $dir $seed"
case " ${FAIL_SEEDS:-} " in *" $seed "*) echo "failed iteration"; exit 1 ;; esac
echo "all passed"
"""

# irsync-netstress --profile P --direction D --seed S ... ROOT [-- CLIENT...]
NETSTRESS_FAKE = """#!/bin/sh
prev=; root=; seed=; dir=; profile=
for a; do
    if [ "$a" = "--" ]; then break; fi
    case $prev in --seed) seed=$a ;; --direction) dir=$a ;; --profile) profile=$a ;; esac
    prev=$a; root=$a
done
printf '%s\\n' "$*" >"$LOG/$profile-$dir-$seed.args"
mkdir -p "$root"
echo "outages 3"
"""

IRSYNC_FAKE = """#!/bin/sh
if [ "$1" = --version ]; then echo "irsync 1.0.0${NETSIM:+ [netsim]}"; fi
"""

# filegen logs its arguments; FILEGEN_FAIL makes it refuse them.
FILEGEN_FAKE = """#!/bin/sh
printf '%s\\n' "$*" >>"$LOG/filegen.args"
if [ -n "${FILEGEN_FAIL:-}" ]; then echo "unknown setting: weights.x" >&2; exit 1; fi
"""

FILESET_FAKE = """#!/bin/sh
printf '%s\\n' "$*" >>"$LOG/fileset.args"
if [ -n "${FILESET_FAIL:-}" ]; then echo "differs: f"; exit 1; fi
"""


def uv_dirs():
    """uv's cache and Python directories, so a test's HOME does not make uv
    fetch Python again."""
    env = {}
    for var, cmd in (("UV_CACHE_DIR", ["uv", "cache", "dir"]),
                     ("UV_PYTHON_INSTALL_DIR", ["uv", "python", "dir"])):
        if shutil.which("uv"):
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.returncode == 0 and r.stdout.strip():
                env[var] = r.stdout.strip()
    return env


UV_DIRS = uv_dirs()
NEEDS_UV = unittest.skipUnless(shutil.which("uv") or os.environ.get("UV_TESTS_REQUIRED"),
                               "needs uv")


class SeqTests(unittest.TestCase):
    def test_seq_reads_like_seq(self):
        self.assertEqual(runs.seq("3"), [1, 2, 3])
        self.assertEqual(runs.seq("101 104"), [101, 102, 103, 104])
        self.assertEqual(runs.seq("1 2 6"), [1, 3, 5])
        self.assertEqual(runs.seq("5 -2 1"), [5, 3, 1])
        self.assertEqual(runs.seq("3 1"), [])
        for bad in ("", "a", "1 0 5", "1 2 3 4"):
            with self.assertRaises(SystemExit):
                runs.seq(bad)

    def test_counts_reads_the_exit_word(self):
        with tempfile.NamedTemporaryFile("w", delete=False) as f:
            f.write("push 1 exit=0 says exit=1\npull 1 exit=10 x\n\npush 2 exit=0\n")
        self.addCleanup(os.unlink, f.name)
        self.assertEqual(runs.counts(f.name), (3, 1))


@NEEDS_UV
class ToolTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="stress-tools-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.bin = os.path.join(self.tmp, "bin")
        self.log = os.path.join(self.tmp, "log")
        self.out = os.path.join(self.tmp, "out")
        os.makedirs(self.bin)
        os.makedirs(self.log)
        for name, text in (("irsync-stress", STRESS_FAKE), ("irsync-netstress", NETSTRESS_FAKE),
                           ("irsync", IRSYNC_FAKE), ("filegen", FILEGEN_FAKE),
                           ("fileset", FILESET_FAKE)):
            self.write_exe(os.path.join(self.bin, name), text)
        self.env = dict(os.environ, BIN=self.bin, OUT=self.out, LOG=self.log,
                        HOME=os.path.join(self.tmp, "home"), **UV_DIRS)
        for var in ("SEEDS", "JOBS", "CLIENT", "CHECK", "DURATION", "PROFILES", "DRY",
                    "BASE", "NETBIN", "ITER", "STEPS", "TOTAL", "FILE", "NETSIM"):
            self.env.pop(var, None)

    def write_exe(self, path, text):
        with open(path, "w") as f:
            f.write(text)
        os.chmod(path, 0o755)

    def run_tool(self, script, *args, **env):
        p = subprocess.run([os.path.join(ROOT, script), *args], capture_output=True,
                           text=True, env=dict(self.env, **env), timeout=300)
        return p.returncode, p.stdout, p.stderr

    def summary(self, out=None):
        with open(os.path.join(out or self.out, "summary.txt")) as f:
            return sorted(f.read().splitlines())

    def args_of(self, name):
        with open(os.path.join(self.log, name + ".args")) as f:
            return f.read().splitlines()

    # breadth

    def test_breadth_needs_the_tools(self):
        os.unlink(os.path.join(self.bin, "fileset"))
        rc, _, err = self.run_tool("crates/irsync-stress/tools/breadth.sh")
        self.assertEqual(rc, 2)
        self.assertIn("missing " + os.path.join(self.bin, "fileset"), err)

    def test_breadth_keeps_the_roots_of_failed_runs_only(self):
        rc, out, err = self.run_tool("crates/irsync-stress/tools/breadth.sh", SEEDS="1 2",
                                     FAIL_SEEDS="2", JOBS="2")
        self.assertEqual(rc, 1, err)
        self.assertEqual(self.summary(), ["pull 1 exit=0 all passed",
                                          "pull 2 exit=1 failed iteration",
                                          "push 1 exit=0 all passed",
                                          "push 2 exit=1 failed iteration"])
        self.assertIn("sweep done: 4 runs, 2 with failures or errors", out)
        self.assertFalse(os.path.exists(os.path.join(self.out, "push-1")))
        self.assertTrue(os.path.isdir(os.path.join(self.out, "push-2")))
        with open(os.path.join(self.out, "pull-2.out")) as f:
            self.assertEqual(f.read(), "run pull 2\nfailed iteration\n")

    def test_breadth_passes_its_arguments_on(self):
        rc, _, err = self.run_tool("crates/irsync-stress/tools/breadth.sh", "--filegen-set", "a.b=1",
                                   SEEDS="7 7", CLIENT="-c --x 'a b'", ITER="3", TOTAL="1G")
        self.assertEqual(rc, 0, err)
        root = os.path.join(self.out, "push-7")
        self.assertEqual(self.args_of("push-7"), [
            "--direction push --seed 7 --iterations 3 --steps 200 --max-total-size 1G "
            f"--max-file-size 256M --keep-going --filegen-set a.b=1 {root} -- -c --x a b"])

    def test_breadth_default_client(self):
        rc, _, err = self.run_tool("crates/irsync-stress/tools/breadth.sh", SEEDS="1")
        self.assertEqual(rc, 0, err)
        self.assertTrue(self.args_of("pull-1")[0].endswith(" -- --idle-timeout 300"))

    def test_breadth_counts_a_failed_check_as_exit_3(self):
        check = os.path.join(self.tmp, "check")
        self.write_exe(check, '#!/bin/sh\necho "checking $2"\necho "bad tree $1 $2"\nexit 1\n')
        rc, _, err = self.run_tool("crates/irsync-stress/tools/breadth.sh", SEEDS="1",
                                   CHECK=f"{check} 'one arg'")
        self.assertEqual(rc, 1, err)
        root = os.path.join(self.out, "push-1")
        self.assertIn(f"push 1 exit=3 all passed post-check FAILED: bad tree one arg {root}",
                      self.summary())
        self.assertTrue(os.path.isdir(root))

    def test_breadth_starts_nothing_after_its_time(self):
        rc, out, err = self.run_tool("crates/irsync-stress/tools/breadth.sh", SEEDS="1 3",
                                     DURATION="0")
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.summary(), [])
        self.assertIn("sweep done: 0 runs, 0 with failures", out)

    # sweep

    def test_sweep_needs_the_fault_build(self):
        rc, _, err = self.run_tool("crates/irsync-netstress/tools/sweep.sh")
        self.assertEqual(rc, 2)
        self.assertIn("is not a fault build", err)

    def test_sweep_runs_every_profile_and_direction(self):
        rc, out, err = self.run_tool("crates/irsync-netstress/tools/sweep.sh", "--iterations", "3",
                                     NETSIM="1", SEEDS="5 5", PROFILES="a b")
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.summary(), ["a pull 5 exit=0 outages 3", "a push 5 exit=0 outages 3",
                                          "b pull 5 exit=0 outages 3", "b push 5 exit=0 outages 3"])
        root = os.path.join(self.out, "a-push-5")
        self.assertEqual(self.args_of("a-push-5"),
                         [f"--profile a --direction push --seed 5 --keep-going --iterations 3 {root}"])
        self.assertFalse(os.path.exists(root))
        self.assertIn("sweep done: 4 runs, 0 with failures", out)

    def test_sweep_client_arguments_follow_a_double_dash(self):
        rc, _, err = self.run_tool("crates/irsync-netstress/tools/sweep.sh", NETSIM="1", SEEDS="1",
                                   PROFILES="a", CLIENT="--paranoid")
        self.assertEqual(rc, 0, err)
        self.assertTrue(self.args_of("a-pull-1")[0].endswith(" -- --paranoid"))

    # matrix

    def test_matrix_dry_run_checks_the_settings_with_filegen(self):
        rc, out, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "hardlink", "concurrent",
                                     DRY="1")
        self.assertEqual(rc, 0, err)
        self.assertEqual(out, "settings ok for: hardlink concurrent\n")
        hardlink, concurrent = self.args_of("filegen")
        self.assertIn("--set weights.create_file.hardlink=10 --set weights.append.hardlink=10",
                      hardlink)
        self.assertNotIn("--filegen-set", hardlink)
        self.assertTrue(hardlink.startswith("run --seed 1 --steps 1 --dry-run --out-dir "))
        self.assertNotIn("--concurrent", concurrent)

    def test_matrix_stops_on_rejected_settings(self):
        rc, out, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "sparse", FILEGEN_FAIL="1")
        self.assertEqual(rc, 2)
        self.assertIn("row sparse: filegen rejects its settings:\nunknown setting: weights.x", err)
        self.assertEqual(out, "")

    def test_matrix_refuses_an_unknown_row(self):
        rc, _, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "hardlink", "nope")
        self.assertEqual(rc, 2)
        self.assertIn("unknown row: nope", err)

    def test_matrix_net_rows_need_the_fault_build(self):
        netbin = os.path.join(self.tmp, "netbin")
        os.makedirs(netbin)
        rc, _, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "minimal", "net-concurrent",
                                   NETBIN=netbin, BASE=os.path.join(self.tmp, "base"))
        self.assertEqual(rc, 2)
        self.assertIn(f"row net-concurrent: missing {netbin}/irsync-netstress", err)
        self.assertFalse(os.path.exists(os.path.join(self.tmp, "base")))

    def test_matrix_runs_its_rows_through_breadth_and_clean_check(self):
        base = os.path.join(self.tmp, "base")
        rc, out, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "parallel1", "checksum",
                                     BASE=base, SEEDS="3 3")
        self.assertEqual(rc, 0, err)
        lines = out.splitlines()
        self.assertEqual(lines[0], "settings ok for: parallel1 checksum")
        self.assertRegex(lines[1], r"^=== parallel1  start \d\d:\d\d:\d\d  "
                                   r"env: CLIENT='--idle-timeout 300 --parallel 1'$")
        self.assertIn("sweep done: 2 runs, 0 with failures or errors", lines[2])
        self.assertRegex(lines[3], r"^=== checksum  start .*  env: CLIENT='--idle-timeout 300 -c'"
                                   r" SEEDS='1 20'$")
        self.assertIn("sweep done: 40 runs, 0 with failures or errors", lines[4])
        self.assertEqual(lines[6:], ["parallel1                runs=2 bad=0",
                                     "checksum                 runs=40 bad=0"])
        # The row's client and seeds, and every run checked by clean-check.
        self.assertTrue(self.args_of("push-3")[0].endswith(" -- --idle-timeout 300 -c"))
        root = os.path.join(base, "parallel1", "pull-3")
        with open(os.path.join(self.log, "fileset.args")) as f:
            checks = f.read().splitlines()
        self.assertEqual(len(checks), 42)
        self.assertIn(f"check -q --paranoid --manifest {root}/SRC/data/.fileset.sqlite "
                      f"{root}/DST/data", checks)

    def test_matrix_counts_leftover_part_files(self):
        base = os.path.join(self.tmp, "base")
        rc, out, err = self.run_tool("crates/irsync-stress/tools/matrix.sh", "parallel1", BASE=base,
                                     SEEDS="1", LEAVE_PART="1")
        self.assertEqual(rc, 1, err)
        self.assertIn("parallel1                runs=2 bad=2", out)
        self.assertIn("push 1 exit=3 all passed post-check FAILED: leftover .part files: 1",
                      self.summary(os.path.join(base, "parallel1")))

    # paranoid-check and clean-check

    def make_root(self, part=None):
        root = os.path.join(self.tmp, "root")
        for tree in ("SRC", "DST"):
            os.makedirs(os.path.join(root, tree, "data", "d"), exist_ok=True)
        if part:
            open(os.path.join(root, part), "w").close()
        return root

    def test_paranoid_check_runs_fileset_on_the_root(self):
        root = self.make_root()
        rc, _, err = self.run_tool("crates/irsync-stress/tools/paranoid-check.sh", root)
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.args_of("fileset"), [
            f"check -q --paranoid --manifest {root}/SRC/data/.fileset.sqlite {root}/DST/data"])
        rc, out, _ = self.run_tool("crates/irsync-stress/tools/paranoid-check.sh", root, FILESET_FAIL="1")
        self.assertEqual((rc, out), (1, "differs: f\n"))

    def test_clean_check_finds_leftover_part_files(self):
        root = self.make_root()
        self.assertEqual(self.run_tool("crates/irsync-stress/tools/clean-check.sh", root)[:2], (0, ""))
        part = os.path.join(root, "SRC", "data", "d", ".irsync.x.part")
        open(part, "w").close()
        rc, out, _ = self.run_tool("crates/irsync-stress/tools/clean-check.sh", root)
        self.assertEqual((rc, out), (1, f"{part}\nleftover .part files: 1\n"))

    def test_clean_check_fails_with_the_paranoid_check(self):
        root = self.make_root(part="DST/data/.irsync.y.part")
        rc, out, _ = self.run_tool("crates/irsync-stress/tools/clean-check.sh", root, FILESET_FAIL="1")
        self.assertEqual((rc, out), (1, "differs: f\n"))

    def test_checks_need_a_root(self):
        for script in ("paranoid-check.sh", "clean-check.sh"):
            rc, _, err = self.run_tool("crates/irsync-stress/tools/" + script)
            self.assertEqual(rc, 2, script)
            self.assertIn("usage: " + script, err)

    # open-capture

    def test_open_capture_starts_wireshark_with_the_profile(self):
        self.write_exe(os.path.join(self.bin, "wireshark"),
                       "#!/bin/sh\nfor a; do printf '%s\\n' \"$a\"; done >\"$LOG/wireshark.args\"\n")
        path = self.bin + os.pathsep + self.env["PATH"]
        rc, _, err = self.run_tool("tools/wireshark/open-capture.sh", "my.pcapng", PATH=path)
        self.assertEqual(rc, 0, err)
        proto = os.path.join(ROOT, "crates", "irsync-proto", "proto")
        self.assertEqual(self.args_of("wireshark"), [
            "-o", "protobuf.default_type:irsync.capture.v1.Record",
            "-o", f'uat:protobuf_search_paths:"{proto}","TRUE"', "my.pcapng"])

    def test_open_capture_without_wireshark(self):
        # The stand-in needs uv and dirname.
        path = os.pathsep.join([self.bin, os.path.dirname(shutil.which("uv")),
                                os.path.dirname(shutil.which("dirname"))])
        if shutil.which("wireshark", path=path):
            self.skipTest("wireshark is next to uv or dirname")
        rc, _, err = self.run_tool("tools/wireshark/open-capture.sh", "my.pcapng", PATH=path)
        self.assertEqual(rc, 127)
        self.assertIn("wireshark is not on PATH", err)


if __name__ == "__main__":
    unittest.main()
