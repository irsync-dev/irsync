"""Tests for packaging/winget/winget-manifests.py: which packages a release
goes to, and what their manifests say. Where winget is installed (Windows),
winget itself validates them too."""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
GEN = ROOT / "packaging" / "winget" / "winget-manifests.py"
TARGETS = {"x64": "x86_64-pc-windows-msvc", "arm64": "aarch64-pc-windows-msvc"}
WINGET = shutil.which("winget")


def description():
    for line in (ROOT / "packaging" / "dist" / "dist.toml").read_text().splitlines():
        if line.startswith('description = "'):
            return json.loads(line.split("=", 1)[1])
    raise AssertionError("no description in dist.toml")


class ManifestTest(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)
        self.sums = self.tmp / "sums"
        self.sums.mkdir()
        self.out = self.tmp / "out"
        for arch, c in zip(TARGETS, "ab"):
            self.write_sum(TARGETS[arch], c * 64)

    def write_sum(self, target, sha, name=None):
        name = name or f"irsync-{target}.zip"
        (self.sums / f"irsync-{target}.zip.sha256").write_text(f"{sha} *{name}\n")

    def generate(self, tag, *extra):
        return subprocess.run([sys.executable, str(GEN), tag, str(self.out), "--from",
                               str(self.sums), *extra], capture_output=True, text=True)

    def ok(self, tag):
        r = self.generate(tag)
        self.assertEqual(r.returncode, 0, r.stderr)
        return sorted(p.relative_to(self.out).as_posix()
                      for p in self.out.rglob("*") if p.is_file())

    def read(self, ident, version, kind):
        name = {"version": f"{ident}.yaml", "installer": f"{ident}.installer.yaml",
                "locale": f"{ident}.locale.en-US.yaml"}[kind]
        return (self.out / ident / version / name).read_text()

    def files_of(self, ident, version):
        return [f"{ident}/{version}/{ident}{s}"
                for s in (".installer.yaml", ".locale.en-US.yaml", ".yaml")]

    def test_stable_goes_to_all_three(self):
        self.assertEqual(self.ok("v1.2.3"), sorted(
            self.files_of("irsync.irsync", "1.2.3")
            + self.files_of("irsync.irsync.beta", "1.2.3")
            + self.files_of("irsync.irsync.alpha", "1.2.3")))

    def test_beta_goes_to_beta_and_alpha(self):
        self.assertEqual(self.ok("v1.2.3-beta.4"), sorted(
            self.files_of("irsync.irsync.beta", "1.2.3-beta.4")
            + self.files_of("irsync.irsync.alpha", "1.2.3-beta.4")))

    def test_alpha_goes_to_alpha_only(self):
        self.assertEqual(self.ok("v1.2.3-alpha.1"),
                         self.files_of("irsync.irsync.alpha", "1.2.3-alpha.1"))

    def test_version_manifest(self):
        self.ok("v1.2.3-beta.4")
        text = self.read("irsync.irsync.beta", "1.2.3-beta.4", "version")
        self.assertIn("PackageIdentifier: irsync.irsync.beta\n", text)
        self.assertIn("PackageVersion: 1.2.3-beta.4\n", text)
        self.assertIn("DefaultLocale: en-US\n", text)
        self.assertIn("ManifestType: version\n", text)

    def test_installer_has_both_zips_and_both_commands(self):
        self.ok("v1.2.3")
        text = self.read("irsync.irsync", "1.2.3", "installer")
        base = "https://github.com/irsync-dev/irsync/releases/download/v1.2.3"
        for arch, c in zip(TARGETS, "AB"):
            self.assertIn(f"- Architecture: {arch}\n"
                          f"  InstallerUrl: {base}/irsync-{TARGETS[arch]}.zip\n"
                          f"  InstallerSha256: {c * 64}\n", text)
        self.assertIn("InstallerType: zip\nNestedInstallerType: portable\n", text)
        self.assertIn("- RelativeFilePath: irsync.exe\n  PortableCommandAlias: irsync\n", text)
        self.assertIn("- RelativeFilePath: fileset.exe\n  PortableCommandAlias: fileset\n", text)
        self.assertIn("MinimumOSVersion: 10.0.17763.0\n", text)

    def test_locale_links_the_channels_book(self):
        self.ok("v1.2.3")
        for ident in ("irsync.irsync", "irsync.irsync.beta", "irsync.irsync.alpha"):
            # The book of the release's own channel, whichever package.
            self.assertIn("  DocumentUrl: https://irsync.org/stable/\n",
                          self.read(ident, "1.2.3", "locale"))
        shutil.rmtree(self.out)
        self.ok("v1.2.3-alpha.1")
        self.assertIn("  DocumentUrl: https://irsync.org/alpha/\n",
                      self.read("irsync.irsync.alpha", "1.2.3-alpha.1", "locale"))

    def test_locale(self):
        self.ok("v1.2.3")
        text = self.read("irsync.irsync.beta", "1.2.3", "locale")
        self.assertIn("PackageName: irsync (beta)\n", text)
        self.assertIn("License: MIT\n", text)
        self.assertIn("LicenseUrl: https://github.com/irsync-dev/irsync/blob/v1.2.3/LICENSE\n", text)
        self.assertIn("ReleaseNotesUrl: https://github.com/irsync-dev/irsync/releases/tag/v1.2.3\n",
                      text)
        line = re.search(r"^ShortDescription: (.*)$", text, re.M).group(1)
        self.assertEqual(json.loads(line), description())

    def test_only_stable_has_the_moniker(self):
        self.ok("v1.2.3")
        self.assertIn("Moniker: irsync\n", self.read("irsync.irsync", "1.2.3", "locale"))
        for ident in ("irsync.irsync.beta", "irsync.irsync.alpha"):
            self.assertNotIn("Moniker:", self.read(ident, "1.2.3", "locale"))

    def test_refuses_a_bad_tag(self):
        r = self.generate("1.2.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("is not a release tag", r.stderr)
        self.assertFalse(self.out.exists())

    def test_refuses_an_existing_out_dir(self):
        self.out.mkdir()
        r = self.generate("v1.2.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("already exists", r.stderr)

    def test_missing_checksum(self):
        (self.sums / "irsync-aarch64-pc-windows-msvc.zip.sha256").unlink()
        r = self.generate("v1.2.3")
        self.assertEqual(r.returncode, 1)
        self.assertIn("has no irsync-aarch64-pc-windows-msvc.zip", r.stderr)
        self.assertFalse(self.out.exists())

    def test_bad_checksum_files(self):
        for sha, name in (("a" * 63, None), ("a" * 64, "irsync-other.zip")):
            self.write_sum("x86_64-pc-windows-msvc", sha, name)
            r = self.generate("v1.2.3")
            self.assertEqual(r.returncode, 1, sha)
            self.assertIn("is not one checksum line", r.stderr)
            self.assertFalse(self.out.exists())

    @unittest.skipUnless(WINGET, "winget is not installed")
    def test_winget_validates_them(self):
        self.ok("v1.2.3")
        for d in sorted(self.out.glob("*/*")):
            r = subprocess.run([WINGET, "validate", "--manifest", str(d),
                                "--disable-interactivity"], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{d}: {r.stdout}{r.stderr}")


if __name__ == "__main__":
    unittest.main()
