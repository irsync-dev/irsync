"""tools/run-unittests.py runs a suite on every core and reports as
unittest does (#1078)."""
import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
RUNNER = os.path.join(ROOT, "tools", "run-unittests.py")

_spec = importlib.util.spec_from_file_location("run_unittests", RUNNER)
runner = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(runner)

# Each outcome unittest knows, and a subtest that fails.
MIXED = '''
import unittest

class Mixed(unittest.TestCase):
    def test_pass(self):
        pass

    def test_fail(self):
        self.assertEqual(1, 2)

    def test_error(self):
        raise RuntimeError("boom")

    @unittest.skip("not here")
    def test_skip(self):
        pass

    @unittest.expectedFailure
    def test_expected(self):
        self.fail()

    def test_subtests(self):
        for i in range(3):
            with self.subTest(i=i):
                self.assertNotEqual(i, 1)
'''

# Writes "<test> <pid>" to $LOG for each test, and "<class> setUpClass"
# when the class fixture runs.
FIXTURES = '''
import os
import unittest

def log(line):
    with open(os.environ["LOG"], "a") as f:
        f.write(line + "\\n")

class Plain(unittest.TestCase):
    def test_a(self):
        log(f"plain.a {os.getpid()}")

    def test_b(self):
        log(f"plain.b {os.getpid()}")

class Built(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        log("Built setUpClass")

    def test_a(self):
        log(f"built.a {os.getpid()}")

    def test_b(self):
        log(f"built.b {os.getpid()}")

    def test_c(self):
        log(f"built.c {os.getpid()}")
'''


class RunUnittestsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="run-unittests-")
        self.addCleanup(shutil.rmtree, self.tmp)

    def suite(self, **files):
        for name, text in files.items():
            with open(os.path.join(self.tmp, f"{name}.py"), "w") as f:
                f.write(textwrap.dedent(text))

    def run_it(self, *args, env=None):
        return subprocess.run([sys.executable, RUNNER, "-s", self.tmp, *args], capture_output=True,
                              text=True, env=dict(os.environ, **(env or {})), cwd=self.tmp)

    def unittest(self):
        return subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", self.tmp],
                              capture_output=True, text=True, cwd=self.tmp)

    @staticmethod
    def summary(stderr):
        """The count and the verdict, the lines that end unittest's report."""
        ran = re.search(r"^Ran (\d+) tests? in", stderr, re.M).group(1)
        return ran, stderr.rstrip().splitlines()[-1]

    def test_reports_as_unittest_does(self):
        self.suite(test_mixed=MIXED)
        r, plain = self.run_it("-j", "3"), self.unittest()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(plain.returncode, 1, plain.stderr)
        self.assertEqual(self.summary(r.stderr), self.summary(plain.stderr))
        self.assertEqual(self.summary(r.stderr)[1],
                         "FAILED (failures=2, errors=1, skipped=1, expected failures=1)")
        # Each failure with its traceback, under unittest's heading.
        self.assertIn("FAIL: test_fail (test_mixed.Mixed.test_fail)", r.stderr)
        self.assertIn("AssertionError: 1 != 2", r.stderr)
        self.assertIn("ERROR: test_error (test_mixed.Mixed.test_error)", r.stderr)
        self.assertIn("RuntimeError: boom", r.stderr)
        self.assertIn("FAIL: test_subtests (test_mixed.Mixed.test_subtests) (i=1)", r.stderr)

    def test_verbose_names_each_test(self):
        self.suite(test_mixed=MIXED)
        r = self.run_it("-v")
        self.assertIn("test_pass (test_mixed.Mixed.test_pass) ... ok", r.stderr)
        self.assertIn("test_skip (test_mixed.Mixed.test_skip) ... skipped 'not here'", r.stderr)

    def test_passes_when_every_test_does(self):
        self.suite(test_ok="import unittest\nclass T(unittest.TestCase):\n    def test_a(self): pass\n")
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.summary(r.stderr), ("1", "OK"))

    def test_no_tests_exit_5_as_unittest_does(self):
        r, plain = self.run_it(), self.unittest()
        self.assertEqual((r.returncode, plain.returncode), (5, 5), r.stderr)
        self.assertIn("NO TESTS RAN", r.stderr)

    def test_a_module_that_does_not_import_is_an_error(self):
        self.suite(test_broken="import no_such_module_here\n")
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("ModuleNotFoundError", r.stderr)
        self.assertEqual(self.summary(r.stderr), ("1", "FAILED (errors=1)"))

    def test_a_class_with_setupclass_stays_in_one_worker(self):
        self.suite(test_fixtures=FIXTURES)
        log = os.path.join(self.tmp, "log")
        r = self.run_it("-j", "4", env={"LOG": log})
        self.assertEqual(r.returncode, 0, r.stderr)
        with open(log) as f:
            lines = f.read().splitlines()
        self.assertEqual(lines.count("Built setUpClass"), 1, lines)
        built = {line.split()[1] for line in lines if line.startswith("built.")}
        self.assertEqual(len(built), 1, lines)
        self.assertEqual(len([line for line in lines if line.startswith("plain.")]), 2, lines)

    def test_a_worker_puts_back_the_directory_and_environment(self):
        self.suite(test_state='''
            import os
            import unittest
            START = os.getcwd()

            class State(unittest.TestCase):
                def test_1_moves(self):
                    os.chdir(os.path.dirname(START))
                    os.environ["RUN_UNITTESTS_LEAK"] = "1"

                def test_2_finds_it_as_it_was(self):
                    self.assertEqual(os.getcwd(), START)
                    self.assertNotIn("RUN_UNITTESTS_LEAK", os.environ)
            ''')
        r = self.run_it("-j", "1")
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_jobs_keep_fixtures_whole(self):
        # Discovery imports the module, as the runner's own does.
        self.suite(test_fixtures=FIXTURES, test_module_fixture='''
            import unittest

            def setUpModule():
                pass

            class One(unittest.TestCase):
                def test_x(self): pass

            class Two(unittest.TestCase):
                def test_y(self): pass
            ''')
        self.addCleanup(sys.path.remove, self.tmp)
        self.addCleanup(sys.modules.pop, "test_module_fixture", None)
        self.addCleanup(sys.modules.pop, "test_fixtures", None)
        jobs = runner.jobs(runner.discover(self.tmp, "test*.py", None))
        self.assertIn(["test_fixtures.Built.test_a", "test_fixtures.Built.test_b",
                       "test_fixtures.Built.test_c"], jobs)
        self.assertIn(["test_module_fixture.One.test_x", "test_module_fixture.Two.test_y"], jobs)
        self.assertIn(["test_fixtures.Plain.test_a"], jobs)
        self.assertIn(["test_fixtures.Plain.test_b"], jobs)
        # The fixtures first, so a long one does not start last.
        self.assertEqual([len(j) > 1 for j in jobs], [True, True, False, False])


if __name__ == "__main__":
    unittest.main()
