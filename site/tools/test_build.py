import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SITE_YML = ROOT / ".github" / "workflows" / "site.yml"


@unittest.skipUnless(shutil.which("uv") or os.environ.get("UV_TESTS_REQUIRED"), "needs uv")
class BuildMdbookVersionTests(unittest.TestCase):
    """site/build.sh holds mdbook against the version CI builds the site with.

    The program runs in a copy of the tree that has only what it reads before
    the build starts. A fake site/tools/gen_tokens.py, its first step after
    the check, fails, and the build stops there.
    """

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="site-build-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        for f in ["site/build.sh", "site/build.py", "site/tools/book_tools.py",
                  "site/tools/parts.py", ".github/workflows/site.yml"]:
            os.makedirs(os.path.dirname(os.path.join(self.tmp, f)), exist_ok=True)
            shutil.copy(ROOT / f, os.path.join(self.tmp, f))
        with open(os.path.join(self.tmp, "site", "tools", "gen_tokens.py"), "w") as f:
            f.write("import sys\nsys.exit(7)\n")
        # Only uv, the stand-in's sh and dirname, and the fakes: no mdbook of
        # this machine's.
        self.bin = os.path.join(self.tmp, "bin")
        os.mkdir(self.bin)
        for u in ["sh", "dirname", "uv"]:
            os.symlink(shutil.which(u), os.path.join(self.bin, u))

    def fake(self, name, body):
        path = os.path.join(self.bin, name)
        with open(path, "w") as f:
            f.write(f"#!/bin/sh\n{body}\n")
        os.chmod(path, 0o755)

    def build(self):
        # uv finds its cache and the Python it fetched through HOME and these.
        env = {k: v for k, v in os.environ.items()
               if k == "HOME" or k.startswith(("UV_", "XDG_"))}
        return subprocess.run([os.path.join(self.tmp, "site", "build.sh")],
                              env=dict(env, PATH=self.bin), capture_output=True, text=True)

    def pin(self, name="MDBOOK_VERSION"):
        return re.search(rf"^ *{name}: *([0-9.]+)$", SITE_YML.read_text(), re.M).group(1)

    def diagram_tools(self, d2=None):
        """mdbook-d2, which prints no version, and d2, at CI's version or d2."""
        self.fake("mdbook-d2", "exit 2")
        self.fake("d2", f"echo v{d2 or self.pin('D2_VERSION')}")

    def test_ci_version_builds(self):
        self.fake("mdbook", f"echo mdbook v{self.pin()}")
        self.diagram_tools()
        r = self.build()
        # Past the check: only the fake tool's failure.
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(r.stderr, "site/build.sh: gen_tokens.py failed\n")

    def test_another_version_stops_the_build(self):
        self.fake("mdbook", "echo mdbook v0.0.1")
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f"the book is built with mdbook {self.pin()}, found 0.0.1", r.stderr)
        self.assertIn("tools/dev-setup.sh", r.stderr)

    def test_missing_mdbook_stops_the_build(self):
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("mdbook not found; tools/dev-setup.sh installs it", r.stderr)

    def test_another_d2_stops_the_build(self):
        self.fake("mdbook", f"echo mdbook v{self.pin()}")
        self.diagram_tools(d2="0.0.1")
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f"the book is built with d2 {self.pin('D2_VERSION')}, found 0.0.1", r.stderr)

    def test_missing_d2_stops_the_build(self):
        self.fake("mdbook", f"echo mdbook v{self.pin()}")
        self.fake("mdbook-d2", "exit 2")
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("d2 not found; tools/dev-setup.sh installs it", r.stderr)

    def test_missing_mdbook_d2_stops_the_build(self):
        self.fake("mdbook", f"echo mdbook v{self.pin()}")
        self.fake("d2", f"echo v{self.pin('D2_VERSION')}")
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("mdbook-d2 not found; tools/dev-setup.sh installs it", r.stderr)


if __name__ == "__main__":
    unittest.main()
