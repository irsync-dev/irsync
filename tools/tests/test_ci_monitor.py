"""Tests for tools/ci-monitor.py and tools/ci_usage.py: what a CI job uses of its machine."""
import csv
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, "tools", path))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# The system's python3 runs these tests and has no psutil; what is tested
# here in this process does not call it.
with mock.patch.dict(sys.modules, {"psutil": types.ModuleType("psutil")}):
    monitor = load("ci_monitor", "ci-monitor.py")
usage = load("ci_usage", "ci_usage.py")


def rows(folder, name):
    with open(os.path.join(folder, name), newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


class PartsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="ci-monitor-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)

    def test_only_the_crate_of_a_command_line(self):
        self.assertEqual(monitor.crate_of(["rustc", "--crate-name", "irsync", "--cfg", "x"]), "irsync")
        self.assertEqual(monitor.crate_of(["rustc", "--crate-name"]), "")
        self.assertEqual(monitor.crate_of(["rustc", "-vV"]), "")

    def test_the_crate_of_a_command_line_in_a_file(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "args")
            with open(path, "w", encoding="utf-8") as f:
                f.write("--crate-name\nirsync\n--edition=2024\n")
            self.assertEqual(monitor.crate_of(["rustc.exe", "@" + path]), "irsync")
            self.assertEqual(monitor.crate_of(["rustc.exe", "@" + path + "-gone"]), "")

    @unittest.skipUnless(sys.platform.startswith("linux"), "reads /proc/cpuinfo")
    def test_a_processor_without_a_name_in_cpuinfo(self):
        lscpu = mock.Mock(stdout="Architecture:  aarch64\n  Model name:  Neoverse-N2\n")
        with mock.patch("builtins.open", mock.mock_open(read_data="CPU part\t: 0xd49\n")), \
                mock.patch.object(monitor.subprocess, "run", return_value=lscpu):
            self.assertEqual(monitor.cpu_model(), "Neoverse-N2")

    def test_build_times_from_cargos_report(self):
        html = 'x\nconst UNIT_DATA = [\n {"name": "a", "duration": 1.5}\n];\nconst CONCURRENCY_DATA = [];'
        self.assertEqual(monitor.unit_data(html), [{"name": "a", "duration": 1.5}])
        self.assertEqual(monitor.unit_data("nothing"), [])

    def test_folder_sizes_count_a_linked_file_once(self):
        os.makedirs(os.path.join(self.tmp, "debug", "deps"))
        path = os.path.join(self.tmp, "debug", "deps", "irsync-1")
        with open(path, "wb") as f:
            f.write(b"x" * 1000)
        os.link(path, os.path.join(self.tmp, "debug", "irsync"))
        sizes, programs, whole = monitor.folder_sizes(self.tmp, time.monotonic() + 60)
        self.assertTrue(whole)
        self.assertEqual(sizes[""], 1000)
        self.assertEqual(programs, {"debug/irsync": 1000})
        self.assertFalse(monitor.folder_sizes(self.tmp, 0)[2])

    def test_timings_go_to_the_commands_that_build(self):
        for cmd, expected in (
                (["cargo", "clippy", "--locked", "--", "-D", "warnings"],
                 ["cargo", "clippy", "--timings", "--locked", "--", "-D", "warnings"]),
                (["cargo", "nextest", "run", "--locked"], ["cargo", "nextest", "run", "--timings", "--locked"]),
                (["cargo", "fmt", "--all"], ["cargo", "fmt", "--all"]),
                (["cargo", "nextest", "--version"], ["cargo", "nextest", "--version"]),
                (["python3", "x"], ["python3", "x"])):
            self.assertEqual(usage.with_timings(cmd), expected)

    def test_off_unless_asked_for(self):
        with mock.patch.dict(os.environ, {"IRSYNC_CI_MONITOR": ""}):
            self.assertIsNone(usage.start())

    def test_without_uv_the_run_goes_on(self):
        env = {"IRSYNC_CI_MONITOR": "1", "IRSYNC_CI_MONITOR_DIR": self.tmp, "PATH": self.tmp}
        with mock.patch.dict(os.environ, env), mock.patch("sys.stderr"):
            self.assertIsNone(usage.start())

    def test_windows_structures_have_their_size(self):
        # What QueryInformationJobObject expects on 64-bit Windows.
        self.assertEqual(usage.ctypes.sizeof(usage.Accounting), 96)
        self.assertEqual(usage.ctypes.sizeof(usage.Limits), 144)


@unittest.skipUnless(shutil.which("uv") or os.environ.get("UV_TESTS_REQUIRED"), "needs uv")
class RecordTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="ci-monitor-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.out = os.path.join(self.tmp, "out")
        self.page = os.path.join(self.tmp, "page.md")
        self.env = {"IRSYNC_CI_MONITOR": "1", "IRSYNC_CI_MONITOR_DIR": self.out,
                    "GITHUB_STEP_SUMMARY": self.page, "CARGO_TARGET_DIR": os.path.join(self.tmp, "target")}

    def wait_for_samples(self, count):
        deadline = time.monotonic() + 60
        path = os.path.join(self.out, "system.csv")
        while not os.path.exists(path) or len(rows(self.out, "system.csv")) < count:
            self.assertLess(time.monotonic(), deadline, "the monitor took no samples")
            time.sleep(0.2)

    def test_a_run_gives_every_file(self):
        with mock.patch.dict(os.environ, self.env):
            m = usage.start()
            self.assertIsNotNone(m)
            # The commands, and the tests that run ci.sh, do not see the switch.
            self.assertNotIn("IRSYNC_CI_MONITOR", os.environ)
            m.start_job("check")
            self.wait_for_samples(1)
            busy = ("import time; x = bytearray(200 << 20); end = time.time() + 3\n"
                    "while time.time() < end: pass\nraise SystemExit(3) # not-in-the-samples")
            self.assertEqual(m.run([sys.executable, "-c", busy]), 3)
            self.assertEqual(m.run([sys.executable, "-c", "import os; os.kill(os.getpid(), 9)"]), -9)
            with self.assertRaises(FileNotFoundError):
                m.run(["no-such-command"])
            m.stop()
        first, second = rows(self.out, "steps.csv")
        self.assertEqual((first["step"], first["job"], first["exit_code"]), ("1", "check", "3"))
        self.assertGreater(int(first["max_process_bytes"]), 200 << 20)
        self.assertGreater(float(first["user_seconds"]), 1)
        self.assertEqual(second["signal"], "SIGKILL")
        samples = rows(self.out, "system.csv")
        self.assertGreater(len(samples), 2)
        self.assertIn("check", {s["job"] for s in samples})
        self.assertTrue(all(int(s["memory_used_bytes"]) > 0 for s in samples))
        self.assertTrue(rows(self.out, "processes.csv"))
        with open(os.path.join(self.out, "processes.csv")) as f:
            self.assertNotIn("not-in-the-samples", f.read())
        with open(os.path.join(self.out, "machine.json")) as f:
            self.assertGreater(json.load(f)["memory_bytes"], 0)
        with open(self.page) as f:
            self.assertIn("| Memory |", f.read())

    def test_start_and_stop_in_two_commands(self):
        script = os.path.join(ROOT, "tools", "ci-monitor.sh")
        env = dict(os.environ, **self.env)
        r = subprocess.run([script, "start", "--out", self.out], env=env, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.wait_for_samples(2)
        r = subprocess.run([script, "stop", "--out", self.out], env=env, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("| Memory |", r.stdout)
        with open(self.page) as f:
            self.assertIn("| Memory |", f.read())

    def test_stop_says_when_the_monitor_died(self):
        script = os.path.join(ROOT, "tools", "ci-monitor.sh")
        env = dict(os.environ, **self.env)
        subprocess.run([script, "start", "--out", self.out], env=env, check=True, capture_output=True, timeout=120)
        self.wait_for_samples(1)
        with open(os.path.join(self.out, "pid")) as f:
            os.kill(int(f.read()), 9)
        r = subprocess.run([script, "stop", "--out", self.out], env=env, capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("it died", r.stdout)

    def test_stop_without_a_start_says_so(self):
        r = subprocess.run([os.path.join(ROOT, "tools", "ci-monitor.sh"), "stop", "--out", self.out],
                           capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("nothing was recorded", r.stdout)


if __name__ == "__main__":
    unittest.main()
