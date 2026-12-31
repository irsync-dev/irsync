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
# The offline book, with the man pages as HTML inside it, in doc\book\ in the
# zip and in the install folder (ADR-0051).
PAGES = ["index.html", "man/irsync.1.html", "man/fileset.1.html", "man/irsync.toml.5.html",
         "theme/irsync.css"]
# Where releases before the book put the HTML man pages.
OLD_PAGES = ["irsync.1.html", "fileset.1.html", "irsync.toml.5.html"]
WINDOWS = sys.platform == "win32"
# What the installer adds to each PowerShell profile (ADR-0054).
NOTE = "# Added by the irsync installer; 'install.ps1 -Uninstall' removes it."
LOAD_LINE = ('if (Test-Path -LiteralPath "$env:LOCALAPPDATA\\Programs\\irsync\\shell\\irsync.ps1") '
             '{ . "$env:LOCALAPPDATA\\Programs\\irsync\\shell\\irsync.ps1" }')
PWSH = shutil.which("pwsh")


def version():
    for line in (ROOT / "packaging" / "dist" / "dist.toml").read_text().splitlines():
        if line.startswith('version = "'):
            return line.split('"')[1]
    raise AssertionError("no version in dist.toml")


def generate(distrib, out):
    return subprocess.run([sys.executable, str(GEN), str(distrib), str(out)],
                          capture_output=True, text=True)


# The release's irsync.exe: logs its arguments, one run a line, to
# FAKE_IRSYNC_LOG, prints a line on stdout, and fails `setup` when
# FAKE_IRSYNC_SETUP_FAIL is set. Built once with Windows PowerShell's C#
# compiler; a marker appended to the program tells the copies apart.
FAKE_IRSYNC_CS = r"""
using System;
using System.IO;
public static class FakeIrsync {
    public static int Main(string[] args) {
        // `completions powershell`: a completer that offers one word,
        // "pair", for the program it is named as (irsync or fileset).
        // FAKE_COMPLETIONS_FAIL makes it fail.
        if (args.Length == 2 && args[0] == "completions") {
            if (!String.IsNullOrEmpty(Environment.GetEnvironmentVariable("FAKE_COMPLETIONS_FAIL"))) {
                return 1;
            }
            string name = Path.GetFileNameWithoutExtension(
                System.Reflection.Assembly.GetEntryAssembly().Location);
            Console.WriteLine("Register-ArgumentCompleter -Native -CommandName '" + name
                + "' -ScriptBlock { param($w, $a, $c) "
                + "[System.Management.Automation.CompletionResult]::new('pair', 'pair', 'ParameterValue', 'pair') }");
            return 0;
        }
        string log = Environment.GetEnvironmentVariable("FAKE_IRSYNC_LOG");
        if (!String.IsNullOrEmpty(log)) {
            File.AppendAllText(log, String.Join(" ", args) + "\n");
        }
        Console.WriteLine("client FAKEID");
        if (args.Length > 0 && args[0] == "setup"
                && !String.IsNullOrEmpty(Environment.GetEnvironmentVariable("FAKE_IRSYNC_SETUP_FAIL"))) {
            Console.Error.WriteLine("irsync: setup: it broke");
            return 1;
        }
        return 0;
    }
}
"""


def build_fake_irsync(out):
    """Compile FAKE_IRSYNC_CS to the program `out`, with Windows PowerShell."""
    src = Path(out).with_suffix(".cs")
    src.write_text(FAKE_IRSYNC_CS)
    cmd = (f"Add-Type -TypeDefinition (Get-Content -Raw -LiteralPath '{src}') "
           f"-OutputAssembly '{out}' -OutputType ConsoleApplication")
    r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", cmd],
                       capture_output=True, text=True)
    if r.returncode or not Path(out).is_file():
        raise AssertionError(f"could not build the fake irsync.exe:\n{r.stdout}{r.stderr}")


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
        self.fake = self.tmp / "fake-irsync.exe"
        build_fake_irsync(self.fake)
        self.irsync_log = self.tmp / "irsync.log"
        sums = {}
        for t in TARGETS:
            zpath = self.archives / f"irsync-{t}.zip"
            with zipfile.ZipFile(zpath, "w") as z:
                z.writestr("irsync.exe", self.irsync_for(f"irsync for {t}"))
                z.writestr("fileset.exe", self.irsync_for(f"fileset for {t}"))
                for p in PAGES:
                    z.writestr(f"doc/book/{p}", f"<title>{p} for {t}</title>")
                z.writestr("README.md", "readme")
            sums[t] = hashlib.sha256(zpath.read_bytes()).hexdigest()
        write_sums(self.archives, sums)
        self.installer = self.tmp / "irsync-installer.ps1"
        r = generate(self.archives, self.installer)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.local = self.tmp / "local"
        self.local.mkdir()
        # Stands for the Documents folder, which holds the PowerShell profiles.
        self.docs = self.tmp / "docs"
        self.docs.mkdir()
        self.dir = self.local / "Programs" / "irsync"
        import winreg
        self.winreg = winreg
        self.subkey = f"Software\\irsync-installer-test-{uuid.uuid4().hex}"
        self.set_user_path("%USERPROFILE%\\bin;C:\\other", winreg.REG_EXPAND_SZ)
        self.addCleanup(winreg.DeleteKey, winreg.HKEY_CURRENT_USER, self.subkey)

    def profiles(self):
        """Both profiles: the CI runners have PowerShell 7 as well as 5.1."""
        return [self.docs / "WindowsPowerShell" / "profile.ps1",
                self.docs / "PowerShell" / "profile.ps1"]

    def irsync_for(self, marker):
        """The fake irsync.exe with `marker` at its end."""
        return self.fake.read_bytes() + marker.encode()

    def marker(self):
        """What the installed irsync.exe ends with."""
        data = (self.dir / "irsync.exe").read_bytes()
        return data[len(self.fake.read_bytes()):].decode()

    def irsync_calls(self):
        if not self.irsync_log.exists():
            return []
        return self.irsync_log.read_text().splitlines()

    def set_user_path(self, value, kind):
        with self.winreg.CreateKey(self.winreg.HKEY_CURRENT_USER, self.subkey) as k:
            self.winreg.SetValueEx(k, "Path", 0, kind, value)

    def user_path(self):
        with self.winreg.OpenKey(self.winreg.HKEY_CURRENT_USER, self.subkey) as k:
            # Raw, as stored: winreg does not expand REG_EXPAND_SZ.
            return self.winreg.QueryValueEx(k, "Path")

    def run_installer(self, shell, *args, archives=None, env=None):
        extra = env or {}
        env = {k: v for k, v in os.environ.items() if not k.startswith("IRSYNC_")}
        env.update(extra)
        env.update(FAKE_IRSYNC_LOG=str(self.irsync_log))
        env.update(LOCALAPPDATA=str(self.local),
                   IRSYNC_INSTALLER_ARCHIVE_DIR=str(archives or self.archives),
                   IRSYNC_INSTALLER_ENVIRONMENT_KEY=f"HKCU:\\{self.subkey}",
                   IRSYNC_INSTALLER_DOCUMENTS=str(self.docs))
        # Windows PowerShell must not inherit PowerShell 7's module path.
        # os.environ holds the name in upper case on Windows (PSMODULEPATH),
        # so drop it whatever its case.
        if not shell.lower().endswith("pwsh.exe"):
            for k in [k for k in env if k.upper() == "PSMODULEPATH"]:
                del env[k]
        return subprocess.run([shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                               "-File", str(self.installer), *args],
                              env=env, capture_output=True, text=True)

    def each_shell(self):
        for shell in self.SHELLS:
            with self.subTest(shell=shell):
                shutil.rmtree(self.dir, ignore_errors=True)
                self.irsync_log.unlink(missing_ok=True)
                self.set_user_path("%USERPROFILE%\\bin;C:\\other", self.winreg.REG_EXPAND_SZ)
                shutil.rmtree(self.docs, ignore_errors=True)
                self.docs.mkdir()
                yield shell

    def test_installs_both_programs_and_adds_the_folder_to_path(self):
        for shell in self.each_shell():
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue(self.marker().startswith("irsync for "))
            self.assertTrue((self.dir / "fileset.exe").is_file())
            for p in PAGES:
                self.assertTrue((self.dir / "doc" / "book" / p).read_text().startswith(f"<title>{p}"))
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
                             ["doc", "fileset.exe", "irsync.exe", "shell"])
            for profile in self.profiles():
                self.assertEqual(profile.read_text().count(LOAD_LINE), 1, profile)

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
            self.assertIn("has no doc\\book\\index.html", r.stderr)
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
            self.assertIn("book", r.stderr)
            self.assertFalse(self.dir.exists())
            self.assertEqual(self.user_path()[0], "%USERPROFILE%\\bin;C:\\other")
            # Safe to run twice.
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)

    def test_upgrade_removes_the_old_pages_and_book(self):
        for shell in self.each_shell():
            (self.dir / "doc" / "book").mkdir(parents=True)
            (self.dir / "doc" / "book" / "gone.html").write_text("old")
            for p in OLD_PAGES:
                (self.dir / "doc" / p).write_text("old")
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual([p.name for p in (self.dir / "doc").iterdir()], ["book"])
            self.assertFalse((self.dir / "doc" / "book" / "gone.html").exists())

    def test_install_leaves_no_half_book_behind(self):
        # The new book is copied beside the old one and swapped in, as in
        # install.sh: no staging folder stays, and the old book is gone.
        for shell in self.each_shell():
            (self.dir / "doc" / "book").mkdir(parents=True)
            (self.dir / "doc" / "book" / "gone.html").write_text("old")
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(sorted(p.name for p in (self.dir / "doc").iterdir()), ["book"])
            self.assertFalse((self.dir / "doc" / "book" / "gone.html").exists())
            self.assertTrue((self.dir / "doc" / "book" / "index.html").is_file())

    def test_uninstall_removes_an_old_install_too(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            for p in OLD_PAGES:
                (self.dir / "doc" / p).write_text("old")
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertFalse(self.dir.exists())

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
        (src / "irsync.exe").write_bytes(self.irsync_for("from dir"))
        for shell in self.each_shell():
            r = self.run_installer(shell, "-From", str(src), archives=self.tmp / "nowhere")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.marker(), "from dir")
            self.assertEqual(self.irsync_calls(), ["setup"])
            self.assertIn("installed without fileset", r.stderr)
            self.assertIn("installed without the book", r.stderr)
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

    def test_runs_setup_after_placing_the_files(self):
        for shell in self.each_shell():
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.irsync_calls(), ["setup"])
            # Its key lines are dropped; the installer speaks on stderr.
            self.assertEqual(r.stdout, "")
            self.assertNotIn("FAKEID", r.stderr)
            self.assertIn(f"installed irsync {version()}", r.stderr)

    def test_passes_client_and_yes_to_setup(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Client", "no", "-Yes")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.irsync_calls(), ["setup --client=no --yes"])

    def test_passes_daemon_and_no_service_to_setup(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Daemon", "yes", "-NoService")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.irsync_calls(), ["setup --daemon=yes --no-service"])

    def test_a_bad_daemon_value_changes_nothing(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Daemon", "maybe")
            self.assertNotEqual(r.returncode, 0)
            self.assertFalse(self.dir.exists())
            self.assertEqual(self.irsync_calls(), [])

    def test_a_bad_client_value_changes_nothing(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-Client", "maybe")
            self.assertNotEqual(r.returncode, 0)
            self.assertFalse(self.dir.exists())
            self.assertEqual(self.irsync_calls(), [])

    def test_a_failed_setup_fails_the_install_and_keeps_the_files(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, env={"FAKE_IRSYNC_SETUP_FAIL": "1"})
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("setup: it broke", r.stderr)
            self.assertIn("run it again: irsync setup", r.stderr)
            self.assertTrue((self.dir / "irsync.exe").is_file())

    def test_uninstall_removes_the_daemon_first_and_takes_no_setup_flags(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            self.irsync_log.unlink()
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.irsync_calls(), ["setup --client=no --daemon=no"])
            self.assertFalse((self.dir / "irsync.exe").exists())
            for flag in (["-Yes"], ["-Daemon", "no"], ["-NoService"]):
                r = self.run_installer(shell, "-Uninstall", *flag)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("not with -Uninstall", r.stderr)

    def test_a_failed_setup_only_warns_on_uninstall(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            r = self.run_installer(shell, "-Uninstall", env={"FAKE_IRSYNC_SETUP_FAIL": "1"})
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("warning: irsync setup --daemon=no failed", r.stderr)
            self.assertFalse((self.dir / "irsync.exe").exists())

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
            self.assertTrue(self.marker().startswith("irsync for "))
        finally:
            proc.kill()
            proc.wait()
        # The old copy, once free, goes at the next run.
        self.assertEqual(self.run_installer(shell).returncode, 0)
        self.assertEqual(sorted(p.name for p in self.dir.iterdir()),
                         ["doc", "fileset.exe", "irsync.exe", "shell"])

    # Tab completion: shell\irsync.ps1 and the line in each profile.

    def test_writes_the_script_and_adds_the_line_to_each_profile(self):
        for shell in self.each_shell():
            r = self.run_installer(shell)
            self.assertEqual(r.returncode, 0, r.stderr)
            script = (self.dir / "shell" / "irsync.ps1").read_text(encoding="utf-8-sig")
            self.assertIn("-CommandName 'irsync'", script)
            self.assertIn("-CommandName 'fileset'", script)
            for profile in self.profiles():
                self.assertEqual(profile.read_bytes().decode(), f"{NOTE}\r\n{LOAD_LINE}\r\n")
            self.assertIn("profile", r.stderr)
            self.assertNotIn("completions", self.irsync_log.read_text() if self.irsync_log.exists() else "")

    def test_appends_to_a_profile_and_uninstall_restores_it(self):
        for shell in self.each_shell():
            mine = self.docs / "WindowsPowerShell" / "profile.ps1"
            mine.parent.mkdir(parents=True)
            # UTF-8 with a byte order mark, LF line ends and no last newline.
            body = "\N{ZERO WIDTH NO-BREAK SPACE}Set-Alias ll Get-ChildItem\n# caf\N{LATIN SMALL LETTER E WITH ACUTE}"
            mine.write_bytes(body.encode("utf-8"))
            self.assertEqual(self.run_installer(shell).returncode, 0)
            self.assertEqual(mine.read_bytes().decode("utf-8"),
                             body + f"\n\n{NOTE}\n{LOAD_LINE}\n")
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(mine.read_bytes().decode("utf-8"), body + "\n")
            # The profile it made goes.
            self.assertFalse((self.docs / "PowerShell" / "profile.ps1").exists())
            self.assertFalse(self.dir.exists())

    def test_no_modify_path_edits_no_profile(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, "-NoModifyPath")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((self.dir / "shell" / "irsync.ps1").is_file())
            self.assertEqual(list(self.docs.iterdir()), [])
            self.assertIn(LOAD_LINE, r.stderr)

    def test_uninstall_leaves_a_line_without_its_note(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            mine = self.profiles()[0]
            mine.write_text(f"# mine\n{LOAD_LINE}\n")
            r = self.run_installer(shell, "-Uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(mine.read_text(), f"# mine\n{LOAD_LINE}\n")
            self.assertIn(str(mine), r.stderr)

    def test_failed_completions_warn_and_add_no_line(self):
        for shell in self.each_shell():
            r = self.run_installer(shell, env={"FAKE_COMPLETIONS_FAIL": "1"})
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("warning", r.stderr)
            self.assertFalse((self.dir / "shell").exists())
            self.assertEqual(list(self.docs.iterdir()), [])

    def test_powershell_completes_irsync_from_the_profile(self):
        for shell in self.each_shell():
            self.assertEqual(self.run_installer(shell).returncode, 0)
            for profile, ps in zip(self.profiles(), [shutil.which("powershell"), PWSH]):
                if not ps:
                    continue
                env = dict(os.environ, LOCALAPPDATA=str(self.local))
                ask = f". '{profile}'; (TabExpansion2 'irsync p' 8).CompletionMatches.CompletionText"
                r = subprocess.run([ps, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                                    "-Command", ask], env=env, capture_output=True, text=True)
                self.assertEqual((r.returncode, r.stdout.strip()), (0, "pair"), r.stderr)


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
