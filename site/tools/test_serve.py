"""Tests of site/serve.py: one build at a time, and the last good site stays."""

import contextlib
import io
import shutil
import sys
import tempfile
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import serve  # noqa: E402


class ServeTests(unittest.TestCase):
    def setUp(self):
        self.target = Path(tempfile.mkdtemp(prefix="site-serve-"))
        self.addCleanup(shutil.rmtree, self.target, ignore_errors=True)
        # What serve.py prints for the person who runs it.
        for quiet in (contextlib.redirect_stdout, contextlib.redirect_stderr):
            self.enterContext(quiet(io.StringIO()))

    def build(self, text, code=0):
        """A build that writes `text` into its folder, then ends with `code`."""
        def run(out):
            for folder in (Path(out), Path(out + "-dist")):
                shutil.rmtree(folder, ignore_errors=True)
                folder.mkdir()
                (folder / "index.html").write_text(text, encoding="utf-8")
            return code
        return run

    def served(self, name="site"):
        return (self.target / name / "index.html").read_text(encoding="utf-8")

    def test_a_good_build_takes_the_place_of_the_last_one(self):
        for text in ("one", "two"):
            self.assertTrue(serve.rebuild(self.build(text), str(self.target)))
            self.assertEqual(self.served(), text)
            self.assertEqual(self.served("site-dist"), text)
        self.assertEqual(sorted(p.name for p in self.target.iterdir()), ["site", "site-dist"])

    def test_a_failed_build_leaves_the_last_good_one(self):
        serve.rebuild(self.build("good"), str(self.target))
        self.assertFalse(serve.rebuild(self.build("half", code=1), str(self.target)))
        self.assertEqual(self.served(), "good")

    def test_the_last_good_site_is_there_while_a_build_runs(self):
        serve.rebuild(self.build("good"), str(self.target))
        seen = []

        def run(out):
            self.build("next")(out)
            seen.append(self.served())
            return 0
        serve.rebuild(run, str(self.target))
        self.assertEqual(seen, ["good"])
        self.assertEqual(self.served(), "next")

    def test_changes_during_a_build_start_one_more_after_it(self):
        changed = threading.Event()
        changed.set()
        log = []

        def build():
            log.append("build")
            if len(log) == 1:
                changed.set()
                changed.set()
            return True
        while serve.build_if_changed(changed, build, lambda: log.append("reload"), wait=0, settle=0):
            pass
        self.assertEqual(log, ["build", "reload", "build", "reload"])

    def test_a_failed_build_does_not_reload(self):
        changed = threading.Event()
        changed.set()
        log = []
        serve.build_if_changed(changed, lambda: False, lambda: log.append("reload"), wait=0, settle=0)
        self.assertEqual(log, [])

    def test_only_changes_of_files_start_a_build(self):
        changed = threading.Event()
        serve.listen(["Need to install the following packages:\n", "\n"], changed)
        self.assertFalse(changed.is_set())
        serve.listen(["change:site/tailwind.css\n"], changed)
        self.assertTrue(changed.is_set())


if __name__ == "__main__":
    unittest.main()
