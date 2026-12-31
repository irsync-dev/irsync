"""Tests for kept-rust.py: Rust's folders on a dedicated runner's disk (#1139)."""
import collections
import contextlib
import importlib.util
import io
import ntpath
import os
import posixpath
import shutil
import tempfile
import time
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
Usage = collections.namedtuple("Usage", "total used free")
DAY = 24 * 3600


def load():
    spec = importlib.util.spec_from_file_location(
        "kept_rust", os.path.join(os.path.dirname(HERE), "kept-rust.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class KeptRustScriptTests(unittest.TestCase):
    def setUp(self):
        self.kept = load()
        self.real_store = self.kept.store
        self.tmp = tempfile.mkdtemp(prefix="kept-rust-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.store = os.path.join(self.tmp, "store")
        self.target = os.path.join(self.tmp, "checkout", "target")
        os.makedirs(os.path.dirname(self.target))
        self.env = os.path.join(self.tmp, "env")
        # A disk with room, until a test says otherwise.
        self.disk = lambda: Usage(10**9, 0, 10**9)
        for p in (mock.patch.object(self.kept, "store", lambda _: self.store),
                  mock.patch.object(self.kept.shutil, "disk_usage", lambda _: self.disk()),
                  mock.patch.dict(os.environ, GITHUB_ENV=self.env)):
            p.start()
            self.addCleanup(p.stop)

    def run_it(self, what, name="job"):
        out = io.StringIO()
        with mock.patch("sys.argv", ["kept-rust", what, name, self.target]), \
                contextlib.redirect_stdout(out):
            self.assertEqual(self.kept.main(), 0)
        return out.getvalue()

    def put(self, path, text="x"):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)

    def build(self, name="job", text="x"):
        """A job that takes its folder, builds one file and keeps it."""
        self.run_it("take", name)
        self.put(os.path.join(self.target, "debug", "irsync"), text)
        self.run_it("keep", name)
        self.assertFalse(os.path.exists(self.target))

    def kept_builds(self):
        builds = os.path.join(self.store, "builds")
        return {n for n in os.listdir(builds) if os.path.isdir(os.path.join(builds, n, "build"))}

    def age(self, born, days):
        self.put(os.path.join(self.store, born), str(time.time() - days * DAY))

    def test_the_next_job_finds_the_build_folder(self):
        self.build()
        self.run_it("take")
        self.assertEqual(os.listdir(self.target), ["debug"])

    def test_another_job_does_not(self):
        self.build("one")
        self.run_it("take", "two")
        self.assertFalse(os.path.exists(self.target))
        self.assertEqual(self.kept_builds(), {"one"})

    def test_finished_archives_are_not_kept(self):
        self.run_it("take")
        self.put(os.path.join(self.target, "distrib", "irsync.tar.xz"))
        self.put(os.path.join(self.target, "release", "irsync"))
        self.run_it("keep")
        self.run_it("take")
        self.assertEqual(os.listdir(self.target), ["release"])

    def test_a_job_that_died_leaves_the_next_one_a_fresh_start(self):
        self.build()
        self.run_it("take")
        shutil.rmtree(self.target)  # the next checkout
        self.assertIn("starts empty", self.run_it("take"))

    def test_a_folder_older_than_30_days_goes(self):
        self.build()
        self.age("builds/job/born", 29)
        self.assertIn("the last job", self.run_it("take"))
        self.run_it("keep")
        # Using it does not make it younger.
        self.age("builds/job/born", 31)
        self.assertIn("older than 30 days", self.run_it("take"))
        self.assertFalse(os.path.exists(self.target))
        self.assertLess(self.kept.age(os.path.join(self.store, "builds", "job", "born")), DAY)

    def test_a_folder_that_takes_too_much_of_the_disk_goes(self):
        self.build(text="x" * 100_000)
        self.disk = lambda: Usage(200_000, 0, 200_000)
        self.assertIn("too large", self.run_it("take"))
        self.assertFalse(os.path.exists(self.target))

    def test_a_full_disk_costs_the_longest_unused_folder(self):
        for i, name in enumerate(("old", "job", "new")):
            self.build(name)
            os.utime(os.path.join(self.store, "builds", name), (1000 + i, 1000 + i))
        # Enough is free as soon as one folder is gone.
        self.disk = lambda: Usage(10**9, 0, 10**9 if len(self.kept_builds()) < 3 else 10**8)
        self.run_it("take")
        self.assertEqual(self.kept_builds(), {"new"})
        self.assertTrue(os.path.isdir(self.target))

    def test_settings_for_the_later_steps(self):
        self.run_it("take")
        home = os.path.join(self.store, "rustup")
        with open(self.env) as f:
            self.assertEqual(f.read(), f"CARGO_INCREMENTAL=0\nKEPT_RUSTUP_HOME={home}\n")

    def test_toolchains_go_after_a_week(self):
        self.run_it("take")
        toolchain = os.path.join(self.store, "rustup", "toolchains", "1.0", "rustc")
        self.put(toolchain)
        self.run_it("take", "other")
        self.assertTrue(os.path.exists(toolchain))
        self.age("rustup.born", 8)
        self.run_it("take", "other")
        self.assertFalse(os.path.exists(toolchain))

    def test_the_store_is_on_the_drive_of_the_build_folder(self):
        # A folder cannot be moved to another drive. On our Windows runners
        # the home is on C: and the builds are on D:.
        home = {"USERPROFILE": "C:\\Users\\runner", "HOME": "/home/runner"}
        with mock.patch.dict(os.environ, home):
            for path, folder, store in (
                    (ntpath, "D:\\t", "D:\\irsync-ci"),
                    (ntpath, "c:\\a\\target", "C:\\Users\\runner\\.cache\\irsync-ci"),
                    (posixpath, "/work/target", "/home/runner/.cache/irsync-ci")):
                with self.subTest(folder):
                    self.assertEqual(self.real_store(folder, path), store)

    def test_a_folder_a_dead_job_left_goes(self):
        # Outside the checkout (CARGO_TARGET_DIR), no checkout removes it.
        self.build(text="kept")
        self.put(os.path.join(self.target, "debug", "half"))
        self.assertIn("a job that died left", self.run_it("take"))
        self.assertEqual(os.listdir(os.path.join(self.target, "debug")), ["irsync"])
        # And with nothing kept, the next build starts afresh.
        self.assertIn("starts empty", self.run_it("take"))
        self.assertFalse(os.path.exists(self.target))

    def test_nothing_to_keep(self):
        self.run_it("take")
        self.assertIn("there is no", self.run_it("keep"))

    def test_a_failed_move_warns_and_goes_on(self):
        self.build()
        with mock.patch.object(self.kept.os, "rename", side_effect=OSError("another disk")):
            self.assertIn("::warning::", self.run_it("take"))
        with open(self.env) as f:
            self.assertIn("KEPT_RUSTUP_HOME=", f.read())

    def test_a_name_stays_in_its_folder(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.run_it("take", "../job")


if __name__ == "__main__":
    unittest.main()
