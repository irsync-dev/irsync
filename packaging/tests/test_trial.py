"""packaging/trial.sh without docker and brew: what it reads and refuses. The
installs themselves run in candidate-trial.yml."""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "packaging"))
import trial  # noqa: E402

BASE = "https://github.com/irsync-dev/irsync/releases/download/v1.3.0-beta.1/"
FORMULA = f'''class IrsyncBeta < Formula
  if OS.mac?
    url "{BASE}irsync-mac.tar.xz"
  end
  url "{BASE}irsync-linux.tar.xz"
end
'''


class TrialTests(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="trial-")
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def write(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        return path

    def read(self, name):
        with open(os.path.join(self.dir, name), encoding="utf-8", newline="") as f:
            return f.read()

    def trial(self, *args):
        return subprocess.run([sys.executable, os.path.join(ROOT, "packaging", "trial.py"), *args],
                              cwd=self.dir, capture_output=True, text=True)

    def test_version(self):
        self.write("Cargo.toml", '[workspace.package]\nversion = "1.3.0-beta.1"\n')
        r = self.trial("version")
        self.assertEqual((r.returncode, r.stdout), (0, "VERSION=1.3.0-beta.1\nTAG=v1.3.0-beta.1\n"))

    def test_a_dev_version_is_refused(self):
        self.write("Cargo.toml", '[workspace.package]\nversion = "1.3.0-beta.1.dev"\n')
        r = self.trial("version")
        self.assertEqual((r.returncode, r.stdout), (1, ""))
        self.assertIn("not a release version", r.stderr)

    def test_notes(self):
        self.write("CHANGELOG.md", "# Changelog\n\n## Next release\n\n- x\n\n## v1.2.0\n\nold\n")
        self.assertEqual(self.trial("notes", "1.3.0").returncode, 0)
        text = self.read("CHANGELOG.md")
        self.assertEqual(text, "# Changelog\n\n## v1.3.0\n\n" + trial.PLACEHOLDER
                         + "\n\n## Next release\n\n- x\n\n## v1.2.0\n\nold\n")
        # Notes that are there stay, and 1.3.0 is not 1.3.0-beta.1.
        self.trial("notes", "1.3.0")
        self.assertEqual(self.read("CHANGELOG.md"), text)
        self.trial("notes", "1.3.0-beta.1")
        self.assertIn("## v1.3.0-beta.1\n", self.read("CHANGELOG.md"))

    def refused(self, call, message):
        err = tempfile.TemporaryFile("w+")
        self.addCleanup(err.close)
        old, sys.stderr = sys.stderr, err
        try:
            with self.assertRaises(SystemExit) as e:
                call()
        finally:
            sys.stderr = old
        self.assertEqual(e.exception.code, 1)
        err.seek(0)
        self.assertIn(message, err.read())

    def test_formula_reads_local_files(self):
        for name in ["irsync-mac.tar.xz", "irsync-linux.tar.xz"]:
            self.write(name, "")
        text = trial.local_formula(FORMULA, self.dir, "1.3.0-beta.1")
        self.assertIn(f'url "file://{self.dir}/irsync-mac.tar.xz"', text)
        self.assertNotIn("https://", text)

    def test_formula_that_names_a_missing_file(self):
        self.write("irsync-linux.tar.xz", "")
        self.refused(lambda: trial.local_formula(FORMULA, self.dir, "1.3.0-beta.1"),
                     "irsync-mac.tar.xz, which the release lacks")

    def test_formula_of_another_version(self):
        self.refused(lambda: trial.local_formula(FORMULA, self.dir, "1.3.0-beta.2"), "not in the release")

    def test_versions_must_match(self):
        good = "noise\nirsync 1.3.0 (abc 2027-01-01)\nfileset 1.3.0 (abc 2027-01-01)\n"
        trial.check_versions(good, "1.3.0", "here")
        for out in ["", "irsync 1.3.0\n", good.replace("fileset 1.3.0", "fileset 1.3.0-beta.1")]:
            self.refused(lambda out=out: trial.check_versions(out, "1.3.0", "here"), "not version 1.3.0")

    def test_usage(self):
        for args in [[], ["packages"], ["other"]]:
            self.assertEqual(self.trial(*args).returncode, 2, args)


if __name__ == "__main__":
    unittest.main()
