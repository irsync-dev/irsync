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
class BuildToolVersionTests(unittest.TestCase):
    """site/build.sh holds Zola, mdbook and d2 against the versions CI builds
    the site with.

    The program runs in a copy of the tree that has only what it reads before
    the build starts. A fake site/tools/gen_tokens.py, its first step after
    the check, fails, and the build stops there.
    """

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="site-build-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        for f in ["site/build.sh", "site/build.py", "site/tools/book_tools.py",
                  "site/tools/pages.py", "site/tools/posts.py", "site/tools/versions.py",
                  "site/tools/draw_blocks.py", "site/tools/tidy_diagrams.py", "site/tokens.json", ".github/workflows/site.yml"]:
            os.makedirs(os.path.dirname(os.path.join(self.tmp, f)), exist_ok=True)
            shutil.copy(ROOT / f, os.path.join(self.tmp, f))
        with open(os.path.join(self.tmp, "site", "tools", "gen_tokens.py"), "w") as f:
            f.write("import sys\nsys.exit(7)\n")
        shutil.copytree(ROOT / "site" / "chart-fonts", os.path.join(self.tmp, "site", "chart-fonts"))
        # Only uv, the stand-in's sh and dirname, and the fakes: no zola or
        # mdbook of this machine's.
        self.bin = os.path.join(self.tmp, "bin")
        os.mkdir(self.bin)
        for u in ["sh", "dirname", "uv"]:
            os.symlink(shutil.which(u), os.path.join(self.bin, u))
        self.fake("zola", f"echo zola {self.pin('ZOLA_VERSION')}")
        self.fake("vl-convert", f"echo vl-convert {self.pin('VL_CONVERT_VERSION')}")

    def fake(self, name, body):
        path = os.path.join(self.bin, name)
        with open(path, "w") as f:
            f.write(f"#!/bin/sh\n{body}\n")
        os.chmod(path, 0o755)

    def build(self, *args):
        # uv finds its cache and the Python it fetched through HOME and these.
        env = {k: v for k, v in os.environ.items()
               if k == "HOME" or k.startswith(("UV_", "XDG_"))}
        return subprocess.run([os.path.join(self.tmp, "site", "build.sh"), *args],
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

    def test_another_zola_stops_the_build(self):
        self.fake("zola", "echo zola 0.0.1")
        for args in ((), ("--dist",)):
            with self.subTest(args):
                r = self.build(*args)
                self.assertEqual(r.returncode, 1, r.stderr)
                self.assertIn(f"the site is built with zola {self.pin('ZOLA_VERSION')}, found 0.0.1", r.stderr)
                self.assertIn("tools/dev-setup.sh", r.stderr)

    def test_missing_zola_stops_the_build(self):
        os.remove(os.path.join(self.bin, "zola"))
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("zola not found; tools/dev-setup.sh installs it", r.stderr)

    def test_vl_convert_is_held_to_its_version(self):
        self.fake("mdbook", f"echo mdbook v{self.pin()}")
        self.diagram_tools()
        self.fake("vl-convert", "echo vl-convert 0.0.1")
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f"drawn with vl-convert {self.pin('VL_CONVERT_VERSION')}, found 0.0.1", r.stderr)
        os.remove(os.path.join(self.bin, "vl-convert"))
        r = self.build()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("vl-convert not found; tools/dev-setup.sh installs it", r.stderr)

    def test_the_dist_page_needs_no_book_tools(self):
        os.remove(os.path.join(self.bin, "vl-convert"))
        # The packages job builds it without mdbook, d2 and vl-convert. The fake zola
        # makes no page, so the build stops there, past the checks.
        r = self.build("--dist")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertNotIn("not found", r.stderr)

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
