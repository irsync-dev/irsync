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


class FreezeTests(unittest.TestCase):
    """The disk freezes the summary lists, from samples a second apart."""
    START = 1_800_000_000  # 2027-01-15 08:00:00 UTC
    STEPS = [{"step": "1", "job": "check", "command": "cargo fmt", "seconds": "2"},
             {"step": "2", "job": "check", "command": "cargo nextest run | tee log", "seconds": "60"}]

    def peaks(self, samples, stall_data=True):
        """Peaks after one sample a second: F is frozen, s stalled with a
        busy CPU, anything else is a quiet second."""
        peaks = monitor.Peaks()
        for i, kind in enumerate(samples):
            row = {"time": self.START + i + 1, "job": "check", "step": "1" if i < 3 else "2",
                   "cpu_percent": 5.0 if kind == "F" else 60.0, "memory_used_bytes": 1}
            if stall_data:
                row["stalled_io_percent"] = 99.0 if kind in "Fs" else 2.0
            peaks.add(row, [], 1.0)
        return peaks

    def table(self, peaks):
        info = {"cpu": "x", "cores": 2, "memory_bytes": 2**30}
        lines = monitor.summary(info, peaks, self.STEPS, [], 0.0).splitlines()
        return [line for line in lines if "freeze" in line.lower() or line.startswith("| 0")]

    def test_one_freeze(self):
        peaks = self.peaks("....FFFFFF..")
        self.assertEqual(peaks.freezes(), [(self.START + 4, self.START + 10, "check", "2", False)])
        self.assertEqual(self.table(peaks), [
            "| Disk freezes (UTC) | Seconds | Step |",
            "| 08:00:04 to 08:00:10 | 6 | 2: `cargo nextest run \\| tee log` |"])

    def test_two_freezes(self):
        peaks = self.peaks("FFFFF.." + "." * 60 + "FFFFFFFF.")
        self.assertEqual([(f[0] - self.START, f[1] - self.START, f[3]) for f in peaks.freezes()],
                         [(0, 5, "1"), (67, 75, "2")])
        self.assertEqual(self.table(peaks)[1:], [
            "| 08:00:00 to 08:00:05 | 5 | 1: `cargo fmt` |",
            "| 08:01:07 to 08:01:15 | 8 | 2: `cargo nextest run \\| tee log` |"])

    def test_a_short_stall_is_no_freeze(self):
        # Four seconds, and five with a break in the middle.
        peaks = self.peaks("..FFFF...FFF.FF..")
        self.assertEqual(peaks.freezes(), [])
        self.assertEqual(self.table(peaks), [])

    def test_a_stall_with_a_busy_cpu_is_no_freeze(self):
        self.assertEqual(self.peaks("..ssssssss..").freezes(), [])

    def test_a_freeze_still_going_at_the_end(self):
        peaks = self.peaks("....FFFFFFF")
        self.assertEqual(peaks.freezes(), [(self.START + 4, self.START + 11, "check", "2", True)])
        self.assertEqual(self.table(peaks)[1:], [
            "| 08:00:04 to 08:00:11, still frozen when the job ended | 7 | 2: `cargo nextest run \\| tee log` |"])

    def test_no_stall_data(self):
        peaks = self.peaks("....FFFFFFFF..", stall_data=False)
        self.assertEqual(peaks.freezes(), [])
        self.assertEqual(self.table(peaks), [])

    def test_a_step_that_was_not_recorded(self):
        peaks = self.peaks("FFFFFF.")
        lines = monitor.summary({"cpu": "x", "cores": 2, "memory_bytes": 2**30}, peaks, [], [], 0.0)
        self.assertIn("| 08:00:00 to 08:00:06 | 6 | 1 |", lines)


class HeadingTests(unittest.TestCase):
    INFO = {"system": "Linux", "machine": "x86_64", "cpu": "x", "cores": 2, "memory_bytes": 2**30}

    def heading(self, **more):
        return monitor.summary({**self.INFO, **more}, monitor.Peaks(), [], [], 0.0).splitlines()[0]

    def test_the_heading_names_the_runner(self):
        self.assertEqual(self.heading(github_job="check", runner_name="ci-deb-x64-l-5"),
                         "### Machine use: Linux x86_64, check on ci-deb-x64-l-5")
        self.assertEqual(self.heading(runner_name="ci-deb-x64-l-5"),
                         "### Machine use: Linux x86_64 on ci-deb-x64-l-5")

    def test_the_heading_without_a_runner(self):
        # A developer's machine, and the FreeBSD VM, which gets none of GitHub's variables.
        self.assertEqual(self.heading(github_job="check"), "### Machine use: Linux x86_64, check")
        self.assertEqual(self.heading(), "### Machine use: Linux x86_64")


class StallTests(unittest.TestCase):
    """The stalls the summary lists, from the time between samples."""
    START = FreezeTests.START
    STEPS = FreezeTests.STEPS

    def peaks(self, gaps, frozen=()):
        """Peaks after samples this many seconds apart; those whose number is
        in frozen also show a disk freeze."""
        peaks = monitor.Peaks()
        now = self.START
        for i, seconds in enumerate(gaps):
            now += seconds
            peaks.add({"time": now, "job": "check", "step": "1" if i < 3 else "2", "memory_used_bytes": 1,
                       "cpu_percent": 5.0, "stalled_io_percent": 99.0 if i in frozen else 30.0}, [], seconds)
        return peaks

    def table(self, peaks):
        info = {"cpu": "x", "cores": 2, "memory_bytes": 2**30}
        lines = monitor.summary(info, peaks, self.STEPS, [], 0.0).splitlines()
        return [line for line in lines if line.startswith(("| Stalls", "| Disk freezes", "| 0"))]

    def test_one_stall(self):
        # As in #1312: many gaps, with normal seconds between them.
        peaks = self.peaks([1.0] * 4 + [3.0, 1.0, 1.0, 4.0, 1.0, 2.0] + [1.0] * 20)
        self.assertEqual(peaks.stalls(), [(self.START + 4, self.START + 16, 6.0, "check", "2", False)])
        self.assertEqual(self.table(peaks), [
            "| Stalls (UTC) | Seconds lost | Step |",
            "| 08:00:04 to 08:00:16 | 6 of 12 | 2: `cargo nextest run \\| tee log` |"])

    def test_two_stalls(self):
        peaks = self.peaks([7.0] + [1.0] * 30 + [6.0, 2.0] + [1.0] * 5)
        self.assertEqual([(s[0] - self.START, s[1] - self.START, s[2], s[4]) for s in peaks.stalls()],
                         [(0, 7, 6.0, "1"), (37, 45, 6.0, "2")])
        self.assertEqual(len(self.table(peaks)), 3)

    def test_gaps_too_small_to_count(self):
        # Jitter in every sample, a stall of four seconds, and gaps far apart.
        for gaps in ([1.4] * 100, [1.0, 5.0, 1.0], ([3.0] + [1.0] * 15) * 5):
            peaks = self.peaks(gaps)
            self.assertEqual(peaks.stalls(), [])
            self.assertEqual(self.table(peaks), [])

    def test_a_stall_still_going_at_the_end(self):
        peaks = self.peaks([1.0] * 4 + [4.0, 4.0])
        self.assertEqual(peaks.stalls(), [(self.START + 4, self.START + 12, 6.0, "check", "2", True)])
        self.assertEqual(self.table(peaks)[1:], [
            "| 08:00:04 to 08:00:12, still stalled when the job ended | 6 of 8 | "
            "2: `cargo nextest run \\| tee log` |"])

    def test_a_disk_freeze_is_not_listed_twice(self):
        peaks = self.peaks([1.0] * 4 + [4.0, 5.0] + [1.0] * 5, frozen=(4, 5))
        self.assertEqual(len(peaks.freezes()), 1)
        self.assertEqual(peaks.stalls(), [])
        self.assertEqual(self.table(peaks)[0], "| Disk freezes (UTC) | Seconds | Step |")
        self.assertEqual(len(self.table(peaks)), 2)

    def test_a_stall_next_to_a_disk_freeze(self):
        peaks = self.peaks([1.0] * 4 + [6.0, 1.0, 7.0, 1.0], frozen=(4,))
        self.assertEqual(len(peaks.freezes()), 1)
        self.assertEqual([(s[0] - self.START, s[2]) for s in peaks.stalls()], [(11, 6.0)])


class FactsTests(unittest.TestCase):
    """summary.json: what the Markdown tells, as numbers."""
    START = FreezeTests.START

    def peaks(self):
        peaks = monitor.Peaks()
        rustc = {"time": 0, "pid": 7, "name": "rustc", "crate": "irsync", "rss_bytes": 3 * 2**30, "top_by": "rss"}
        for i, (gap, memory, kind) in enumerate([(1.0, 100, "."), (1.0, 300, "."), (1.0, 200, "."),
                                                 *[(1.0, 200, "F")] * 6, (7.0, 200, "."), (1.0, 200, ".")]):
            peaks.add({"time": self.time(i, gap), "job": "check", "step": "1" if i < 3 else "2",
                       "cpu_percent": 5.0 if kind == "F" else 50.0, "memory_used_bytes": memory,
                       "stalled_io_percent": 99.0 if kind == "F" else 2.0,
                       "disk_read_bytes_per_s": 10, "net_sent_bytes_per_s": 4, "cpu0": 50.0,
                       "disk_used_bytes:/": 1000 + 10 * i, "disk_free_bytes:/": 9000 - 10 * i},
                      [rustc] if i == 1 else [], gap)
        return peaks

    def time(self, i, gap):
        self.now = (self.now if i else self.START) + gap
        return self.now

    def facts(self):
        sizes = [{"kind": "target", "path": ".", "bytes": 5000, "complete": False},
                 {"kind": "target", "path": "debug", "bytes": 4000, "complete": False},
                 {"kind": "cargo", "path": ".", "bytes": 700, "complete": True},
                 {"kind": "program", "path": "irsync", "bytes": 60, "complete": True}]
        return monitor.facts(self.peaks(), sizes, 1.25)

    def test_the_numbers(self):
        f = self.facts()
        self.assertEqual((f["version"], f["samples"], f["seconds"], f["monitor_cpu_seconds"]), (1, 11, 17.0, 1.25))
        self.assertEqual(f["peak"]["memory_used_bytes"], 300)
        self.assertEqual(f["peak"]["cpu_percent"], 50.0)
        # Not each core: system.csv has them.
        self.assertNotIn("cpu0", f["peak"])
        self.assertAlmostEqual(f["average"]["memory_used_bytes"], (100 + 300 + 200 * 15) / 17)
        # What a rate adds up to over the run, without the "per second".
        self.assertEqual(f["total"], {"disk_read_bytes": 170, "net_sent_bytes": 68})
        # A drive is told of once, not as a column of its own in the peaks.
        self.assertEqual(f["drives"], [{"drive": "/", "least_free_bytes": 8900, "grown_bytes": 100}])
        self.assertFalse([k for part in ("peak", "average") for k in f[part] if ":" in k])
        self.assertEqual(f["sizes"], {"target": {"bytes": 5000, "complete": False},
                                      "cargo": {"bytes": 700, "complete": True}})

    def test_processes_by_name_only(self):
        f = self.facts()
        rustc = {"name": "rustc", "crate": "irsync", "rss_bytes": 3 * 2**30}
        self.assertEqual(f["at_memory_peak"], {"step": "1", "processes": [rustc]})
        self.assertEqual(f["largest_process"], rustc)
        self.assertIsNone(monitor.facts(monitor.Peaks(), [], 0.0)["largest_process"])

    def test_freezes_and_stalls(self):
        f = self.facts()
        self.assertEqual(f["freezes"], [{"start": self.START + 3, "end": self.START + 9, "job": "check",
                                         "step": "2", "still_going": False}])
        self.assertEqual(f["stalls"], [{"start": self.START + 9, "end": self.START + 16, "seconds_lost": 6.0,
                                        "job": "check", "step": "2", "still_going": False}])

    def test_the_markdown_tells_the_same(self):
        info = {"cpu": "x", "cores": 2, "memory_bytes": 2**30}
        text = monitor.summary(info, self.peaks(), [], [], 1.25)
        self.assertIn("| 08:00:03 to 08:00:09 | 6 | 2 |", text)
        self.assertIn("| 08:00:09 to 08:00:16 | 6 of 7 | 2 |", text)
        self.assertIn("- At the memory peak, in step 1: rustc (irsync) 3.0 GiB", text)
        self.assertIn("- The monitor itself: 1.2 s of CPU time, 11 samples", text)

    def test_it_is_plain_json(self):
        # No NaN, no endless digits, and nothing of an empty run breaks it.
        for peaks in (self.peaks(), monitor.Peaks()):
            text = monitor.as_json(monitor.facts(peaks, [], 1 / 3))
            self.assertEqual(json.loads(text, parse_constant=self.fail)["monitor_cpu_seconds"], 0.333)
        self.assertNotIn("NaN", monitor.as_json({"a": float("nan"), "b": [float("inf")]}))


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
        with mock.patch.dict(os.environ, {**self.env, "RUNNER_NAME": "ci-test-1"}):
            m = usage.start()
            self.assertIsNotNone(m)
            # The commands, and the tests that run ci.sh, do not see the switch.
            self.assertNotIn("IRSYNC_CI_MONITOR", os.environ)
            m.start_job("check")
            self.wait_for_samples(1)
            # Three seconds for the samples, and longer on a busy machine, until
            # it has used the CPU time checked below (#1278).
            busy = ("import os, time; x = bytearray(200 << 20); end = time.time() + 3\n"
                    "while time.time() < end or os.times().user < 1.5: pass\n"
                    "raise SystemExit(3) # not-in-the-samples")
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
            info = json.load(f)
        self.assertGreater(info["memory_bytes"], 0)
        # With the run and its attempt, the runner's name tells which job this was.
        self.assertEqual(info["runner_name"], "ci-test-1")
        with open(self.page) as f:
            self.assertIn("| Memory |", f.read())
        with open(os.path.join(self.out, "summary.json")) as f:
            facts = json.load(f)
        self.assertEqual(facts["version"], 1)
        self.assertGreater(facts["samples"], 2)
        self.assertGreater(facts["peak"]["memory_used_bytes"], 0)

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
