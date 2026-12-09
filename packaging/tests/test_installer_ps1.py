"""Tests for the Windows release installer: packaging/installer/build-installer.py
writing irsync-installer.ps1 from irsync-installer.ps1.in, and, on Windows,
that installer run on fake release zips in Windows PowerShell 5.1 and in
PowerShell 7, with a temporary LOCALAPPDATA and a registry key of its own in
place of the user PATH."""
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
GEN = ROOT / "packaging" / "installer" / "build-installer.py"
TEMPLATE = ROOT / "packaging" / "installer" / "irsync-installer.ps1.in"
TARGETS = ["aarch64-pc-windows-msvc", "x86_64-pc-windows-msvc"]
# The manual pages as HTML, in doc\ in the zip and in the install folder.
PAGES = ["irsync.1.html", "fileset.1.html", "irsync.toml.5.html"]
WINDOWS = sys.platform == "win32"
PWSH = shutil.which("pwsh")


def version():
    for line in (ROOT / "packaging" / "dist" / "dist.toml").read_text().splitlines():
        if line.startswith('version = "'):
            return line.split('"')[1]
    raise AssertionError("no version in dist.toml")


def generate(distrib, out):
    return subprocess.run([sys.executable, str(GEN), str(distrib), str(out)],
                          capture_output=True, text=True)


def write_sums(distrib, sums):
    for target, sha in sums.items():
        (Path(distrib) / f"irsync-{target}.zip.sha256").write_text(f"{sha} *irsync-{target}.zip\n")


class GeneratorTest(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)

    def test_fills_version_url_and_checksums(self):
        sums = {t: c * 64 for t, c in zip(TARGETS, "ab")}
        write_sums(self.tmp, sums)
        out = self.tmp / "irsync-installer.ps1"
        r = generate(self.tmp, out)
        self.assertEqual(r.returncode, 0, r.stderr)
        text = out.read_text()
        v = version()
        self.assertIn(f"$version = '{v}'", text)
        self.assertIn(f"$baseUrl = 'https://github.com/irsync-dev/irsync/releases/download/v{v}'", text)
        self.assertIn(f"$target = 'aarch64-pc-windows-msvc'; $sha = '{'a' * 64}'", text)
        self.assertIn(f"$target = 'x86_64-pc-windows-msvc'; $sha = '{'b' * 64}'", text)
        self.assertNotRegex(text, r"@[A-Z0-9_]+@")

    def test_template_is_ascii(self):
        # Windows PowerShell 5.1 reads a file without a byte order mark in the
        # system's code page.
        self.assertTrue(TEMPLATE.read_bytes().isascii())

    def test_missing_checksum_leaves_no_output(self):
        write_sums(self.tmp, {TARGETS[0]: "a" * 64})
        out = self.tmp / "irsync-installer.ps1"
        r = generate(self.tmp, out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(f"irsync-{TARGETS[1]}.zip.sha256", r.stderr)
        self.assertFalse(out.exists())

    def test_unknown_output_kind_is_refused(self):
        write_sums(self.tmp, {t: "a" * 64 for t in TARGETS})
        r = generate(self.tmp, self.tmp / "irsync-installer.bat")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(".sh or .ps1", r.stderr)

    def test_never_calls_exit(self):
        # exit in a script run through irm | iex closes the user's window.
        for line in TEMPLATE.read_text().splitlines():
            code = line.split("#")[0]
            self.assertNotRegex(code, r"\bexit\b", line)


class InstallTest(unittest.TestCase):
    """The installer itself, on Windows."""

    SHELLS = [s for s in (PWSH, shutil.which("powershell")) if s]

    def setUp(self):
        if not WINDOWS:
            self.skipTest("the installer runs on Windows only")
        if not self.SHELLS:
            self.fail("no PowerShell found")
        self.tmpdir = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)
        self.archives = self.tmp / "archives"
        self.archives.mkdir()
        sums = {}
        for t in TARGETS:
            zpath = self.archives / f"irsync-{t}.zip"
            with zipfile.ZipFile(zpath, "w") as z:
                z.writestr("irsync.exe", f"irsync for {t}")
                z.writestr("fileset.exe", f"fileset for {t}")
                for p in PAGES:
                    z.writestr(f"doc/{p}", f"<title>{p} for {t}</title>")
                z.writestr("README.md", "readme")
            sums[t] = hashlib.sha256(zpath.read_bytes()).hexdigest()
        write_sums(self.archives, sums)
        self.installer = self.tmp / "irsync-installer.ps1"
        r = generate(self.archives, self.installer)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.local = self.tmp / "local"
        self.local.mkdir()
        self.dir = self.local / "Programs" / "irsync"
        import winreg
        self.winreg = winreg
        self.subkey = f"Software\\irsync-installer-test-{uuid.uuid4().hex}"
        self.set_user_path("%USERPROFILE%\\bin;C:\\other", winreg.REG_EXPAND_SZ)
        self.addCleanup(winreg.DeleteKey, winreg.HKEY_CURRENT_USER, self.subkey)

    def set_user_path(self, value, kind):
        with self.winreg.CreateKey(self.winreg.HKEY_CURRENT_USER, self.subkey) as k:
            self.winreg.SetValueEx(k, "Path", 0, kind, value)

    def user_path(self):
        with self.winreg.OpenKey(self.winreg.HKEY_CURRENT_USER, self.subkey) as k:
            # Raw, as stored: winreg does not expand REG_EXPAND_SZ.
            return self.winreg.QueryValueEx(k, "Path")

    def run_installer(self, shell, *args, archives=None):
        env = {k: v for k, v in os.environ.items() if not k.startswith("IRSYNC_")}
        env.update(LOCALAPPDATA=str(self.local),
                   IRSYNC_INSTALLER_ARCHIVE_DIR=str(archives or self.archives),
                   IRSYNC_INSTALLER_ENVIRONMENT_KEY=f"HKCU:\\{self.subkey}")
        # Windows PowerShell must not inherit PowerShell 7's module path.
        if not shell.lower().endswith("pwsh.exe"):
            env.pop("PSModulePath", None)
        return subprocess.run([shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                               "-File", str(self.installer), *args],
                              env=env, capture_output=True, text=True)

    def each_shell(self):
        for shell in self.SHELLS:
            with self.subTest(shell=shell):
                shutil.rmtree(self.dir, ignore_errors=True)
                self.set_user_path("%USERPROFILE%\\bin;C:\\other", self.winreg.REG_EXPAND_SZ)
                yield shell

    def test_installs_both_programs_and_adds_the_folder_to_path(self):
        for shell in self.each_shell():
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((self.dir / "irsync.exe").read_text().startswith("irsync for "))
            self.assertTrue((self.dir / "fileset.exe").is_file())
            for p in PAGES:
                self.assertTrue((self.dir / "doc" / p).read_text().startswith(f"<title>{p}"))
            self.assertFalse((self.dir / "README.md").exists())
            self.assertIn("irsync man", r.stderr)
            value, kind = self.user_path()
            # The %VARIABLE% stays unexpanded, and the kind stays.
            self.assertEqual(value, f"%USERPROFILE%\\bin;C:\\other;{self.dir}")
            self.assertEqual(kind, self.winreg.REG_EXPAND_SZ)
            self.assertIn(f"installed irsync {version()}", r.stderr)

    def test_installing_again_adds_no_second_path_entry(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.user_path()[0].count(str(self.dir)), 1)
            self.assertNotIn("added", r.stderr)
            self.assertEqual(sorted(p.name for p in self.dir.iterdir()),
                             ["doc", "fileset.exe", "irsync.exe"])

    def test_zip_without_the_manual_changes_nothing(self):
        bare = self.tmp / "bare"
        bare.mkdir()
        sums = {}
        for t in TARGETS:
            zpath = bare / f"irsync-{t}.zip"
            with zipfile.ZipFile(zpath, "w") as z:
                z.writestr("irsync.exe", "irsync")
                z.writestr("fileset.exe", "fileset")
            sums[t] = hashlib.sha256(zpath.read_bytes()).hexdigest()
        write_sums(bare, sums)
        r = generate(bare, self.installer)
        self.assertEqual(r.returncode, 0, r.stderr)
        for shell in self.each_shell():
            r = self.run_installer(shell, archives=bare)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("has no doc\\irsync.1.html", r.stderr)
            self.assertFalse(self.dir.exists())

    def test_no_modify_path_leaves_path_alone(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-NoModifyPath")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.user_path()[0], "%USERPROFILE%\\bin;C:\\other")
            self.assertIn("is not on your PATH", r.stderr)

    def test_uninstall_removes_programs_folder_and_path_entry(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("irsync.1.html", r.stderr)
            self.assertFalse(self.dir.exists())
            self.assertEqual(self.user_path()[0], "%USERPROFILE%\\bin;C:\\other")
            # Safe to run twice.
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)

    def test_uninstall_leaves_other_files(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            (self.dir / "notes.txt").write_text("mine")
            self.assertEqual(self.run_installer(shell, "-Uninstall").returncode, 0)
            self.assertEqual([p.name for p in self.dir.iterdir()], ["notes.txt"])

    def test_bad_checksum_changes_nothing(self):
        bad = self.tmp / "bad"
        shutil.copytree(self.archives, bad)
        for t in TARGETS:
            with zipfile.ZipFile(bad / f"irsync-{t}.zip", "a") as z:
                z.writestr("extra.txt", "tampered")
        for shell in self.each_shell():
            r = self.run_installer(shell, archives=bad)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("checksum mismatch", r.stderr)
            self.assertFalse(self.dir.exists())
            self.assertEqual(self.user_path()[0], "%USERPROFILE%\\bin;C:\\other")

    def test_from_installs_an_unpacked_zip(self):
        src = self.tmp / "unpacked"
        src.mkdir()
        (src / "irsync.exe").write_text("from dir")
        for shell in self.each_shell():
            r = self.run_installer(shell, "-From", str(src), archives=self.tmp / "nowhere")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual((self.dir / "irsync.exe").read_text(), "from dir")
            self.assertIn("installed without fileset", r.stderr)
            self.assertIn("installed without the manual", r.stderr)
            self.assertFalse((self.dir / "doc").exists())

    def test_from_without_irsync_changes_nothing(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-From", str(self.tmp))
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("has no irsync.exe", r.stderr)
            self.assertFalse(self.dir.exists())

    def test_from_with_uninstall_is_refused(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Uninstall", "-From", str(self.tmp))
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("cannot go with -Uninstall", r.stderr)

    def test_unknown_flag_is_refused(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Bogus")
            self.assertNotEqual(r.returncode, 0)
            self.assertFalse(self.dir.exists())

    def test_help(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Help")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("usage: irsync-installer.ps1", r.stdout)
            self.assertFalse(self.dir.exists())

    def test_replaces_a_running_program(self):
        # A running program cannot be overwritten on Windows, only renamed.
        ping = Path(os.environ["SystemRoot"]) / "System32" / "PING.EXE"
        shell = self.SHELLS[0]
        self.assertEqual(self.run_installer(shell).returncode, 0)
        shutil.copyfile(ping, self.dir / "irsync.exe")
        proc = subprocess.Popen([str(self.dir / "irsync.exe"), "-n", "30", "127.0.0.1"],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            time.sleep(1)
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((self.dir / "irsync.exe").read_text().startswith("irsync for "))
        finally:
            proc.kill()
            proc.wait()
        # The old copy, once free, goes at the next run.
        self.assertEqual(self.run_installer(shell).returncode, 0)
        self.assertEqual(sorted(p.name for p in self.dir.iterdir()),
                         ["doc", "fileset.exe", "irsync.exe"])


class NotWindowsTest(unittest.TestCase):
    def test_refuses_to_run_elsewhere(self):
        if WINDOWS:
            self.skipTest("this checks the refusal outside Windows")
        if PWSH is None:
            if os.environ.get("CI"):
                self.fail("pwsh is not installed, and CI is set")
            self.skipTest("pwsh is not installed")
        with tempfile.TemporaryDirectory() as tmp:
            write_sums(tmp, {t: "a" * 64 for t in TARGETS})
            out = Path(tmp) / "irsync-installer.ps1"
            self.assertEqual(generate(tmp, out).returncode, 0)
            r = subprocess.run([PWSH, "-NoProfile", "-NonInteractive", "-File", str(out)],
                               capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("install.sh", r.stderr)


if __name__ == "__main__":
    unittest.main()
