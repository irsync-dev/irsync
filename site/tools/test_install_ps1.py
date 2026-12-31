"""Tests for site/install.ps1, run with PowerShell 7 (pwsh) on any system.

The same cases as test_install.py, for the Windows installer's first stage:
which release it picks, and that it checks the release installer's minisign
signature before it runs it.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "install.ps1"
BASE = "https://github.com/irsync-dev/irsync/releases/download"
ROOT = Path(__file__).resolve().parent.parent.parent
FIXTURES = Path(__file__).resolve().parent / "fixtures" / "minisign"
PWSH = shutil.which("pwsh")
WINDOWS = sys.platform == "win32"


def need_pwsh(test):
    if PWSH is None:
        if os.environ.get("CI"):
            test.fail("pwsh is not installed, and CI is set")
        test.skipTest("pwsh is not installed")


def base_env(path):
    """The environment for a run: this one without irsync's variables, with
    PATH as given (plus, on Windows, the system folder cmd.exe is in)."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("IRSYNC_")}
    if WINDOWS:
        path = os.pathsep.join([path, os.path.join(os.environ["SystemRoot"], "System32")])
    env["PATH"] = path
    return env


def run_pwsh(args, env):
    return subprocess.run([PWSH, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT), *args],
                          env=env, capture_output=True, text=True)


class PickTest(unittest.TestCase):
    def setUp(self):
        need_pwsh(self)

    def run_install(self, tags, *args):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "releases.json"
            path.write_text(json.dumps([{"tag_name": t, "draft": False} for t in tags]))
            env = base_env(tmp)
            env.update(IRSYNC_INSTALL_RELEASES_FILE=str(path), IRSYNC_INSTALL_DRY_RUN="1")
            return run_pwsh(args, env)

    def picked(self, tags, *args):
        r = self.run_install(tags, *args)
        self.assertEqual(r.returncode, 0, r.stderr)
        words = r.stdout.split()
        self.assertEqual(words[:2], ["would", "install"], r.stdout)
        return words[2]

    def test_default_picks_latest_stable(self):
        self.assertEqual(self.picked(["v0.2.1", "v0.3.0-beta.2", "v0.2.0"]), "v0.2.1")

    def test_beta_newer_than_stable(self):
        tags = ["v0.2.1", "v0.3.0-beta.2", "v0.3.0-alpha.5"]
        self.assertEqual(self.picked(tags, "-Beta"), "v0.3.0-beta.2")

    def test_beta_falls_back_when_stable_is_newer(self):
        self.assertEqual(self.picked(["v0.3.0", "v0.3.0-beta.2"], "-Beta"), "v0.3.0")

    def test_alpha_takes_newest_of_all(self):
        tags = ["v0.2.1", "v0.3.0-beta.1", "v0.3.0-alpha.7"]
        self.assertEqual(self.picked(tags, "-Alpha"), "v0.3.0-beta.1")

    def test_alpha_newer_than_beta(self):
        tags = ["v0.2.1", "v0.3.0-beta.1", "v0.4.0-alpha.1"]
        self.assertEqual(self.picked(tags, "-Alpha"), "v0.4.0-alpha.1")

    def test_numeric_ordering(self):
        tags = ["v0.9.0", "v0.10.0", "v0.10.0-beta.9", "v0.10.0-beta.10"]
        self.assertEqual(self.picked(tags), "v0.10.0")
        self.assertEqual(self.picked(tags, "-Beta"), "v0.10.0")

    def test_beta_number_ordering(self):
        self.assertEqual(self.picked(["v0.1.0-beta.9", "v0.1.0-beta.10"], "-Beta"), "v0.1.0-beta.10")

    def test_ignores_unknown_tag_shapes(self):
        self.assertEqual(self.picked(["v0.2.1", "nightly", "v0.3.0-rc.1"], "-Alpha"), "v0.2.1")

    def test_huge_version_is_ignored(self):
        self.assertEqual(self.picked(["v0.2.1", "v1234567890.0.0"]), "v0.2.1")

    def test_no_stable_release_yet(self):
        r = self.run_install(["v0.1.0-alpha.1"])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("-Alpha", r.stderr)

    def test_url(self):
        r = self.run_install(["v0.2.1"])
        self.assertIn(f"{BASE}/v0.2.1/irsync-installer.ps1", r.stdout)

    def test_flags_pass_through(self):
        r = self.run_install(["v0.2.1"], "-NoModifyPath")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.rstrip().endswith(" -NoModifyPath"), r.stdout)
        r = self.run_install(["v0.2.1"], "-Uninstall", "-Beta")
        self.assertTrue(r.stdout.rstrip().endswith(" -Uninstall"), r.stdout)

    def test_setup_flags_pass_through(self):
        r = self.run_install(["v0.2.1"], "-Client", "no", "-Yes")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.rstrip().endswith(" -Client no -Yes"), r.stdout)
        r = self.run_install(["v0.2.1"], "-Daemon", "yes", "-NoService")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.rstrip().endswith(" -Daemon yes -NoService"), r.stdout)

    def test_a_bad_client_value_is_refused(self):
        r = self.run_install(["v0.2.1"], "-Client", "maybe")
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("would install", r.stdout)

    def test_unknown_flag_is_refused(self):
        r = self.run_install(["v0.2.1"], "-Bogus")
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("would install", r.stdout)

    def test_github_unreachable(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = base_env(tmp)
            env.update(IRSYNC_INSTALL_RELEASES_FILE=str(Path(tmp) / "missing.json"),
                       IRSYNC_INSTALL_DRY_RUN="1")
            r = run_pwsh([], env)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("could not reach GitHub", r.stderr)


class SignatureTest(unittest.TestCase):
    """install.ps1 checks the installer's minisign signature before running it."""

    def setUp(self):
        need_pwsh(self)
        # On Windows a virus scanner may still hold a program just copied
        # here; a folder left behind in the temp dir does no harm.
        self.tmpdir = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.test_key = (FIXTURES / "test.pub").read_text().splitlines()[1]
        self.test_pq_key = (FIXTURES / "test-pq.pub").read_text().splitlines()[1]

    def add_minisign(self, version=None):
        """The real minisign, which must be 2 or newer. With `version`, it
        says it is that version, as a minisign 0.x would: it then checks
        only the Ed25519 signature."""
        real = shutil.which("minisign")
        if real is None:
            if os.environ.get("CI"):
                self.fail("minisign is not installed, and CI is set")
            self.skipTest("minisign is not installed")
        out = subprocess.run([real, "-v"], capture_output=True, text=True).stdout
        if not re.match(r"minisign ([2-9]|\d\d)", out):
            self.fail(f"these tests need minisign 2 or newer, not {out.strip()!r}")
        if version is not None:
            real = os.path.realpath(real)
            if WINDOWS:
                (self.bin / "minisign.cmd").write_text(
                    f'@echo off\r\nif "%1"=="-v" (echo minisign {version}& exit /b 0)\r\n'
                    f'"{real}" %*\r\nexit /b %errorlevel%\r\n')
            else:
                stub = self.bin / "minisign"
                stub.write_text(f'#!/bin/sh\nif [ "$1" = -v ]; then echo "minisign {version}"; '
                                f'exit 0; fi\nexec "{real}" "$@"\n')
                stub.chmod(0o755)
            return
        name = "minisign.exe" if WINDOWS else "minisign"
        # Contents only: on Windows the read-only flag would block the clean-up.
        shutil.copyfile(os.path.realpath(real), self.bin / name)
        if not WINDOWS:
            (self.bin / name).chmod(0o755)

    def add_irsync(self, help_text, help_status, status, log=None):
        """A stand-in irsync: verify-signature --help prints help_text and
        exits help_status; any other call logs its arguments and exits status."""
        if WINDOWS:
            lines = ["@echo off",
                     f'if "%1 %2"=="verify-signature --help" (echo {help_text}& exit /b {help_status})']
            if log:
                lines.append(f'echo %* > "{log}"')
            lines.append(f"exit /b {status}")
            (self.bin / "irsync.cmd").write_text("\r\n".join(lines) + "\r\n")
        else:
            body = [f'if [ "$1 $2" = "verify-signature --help" ]; then echo "{help_text}"; exit {help_status}; fi']
            if log:
                body.append(f"printf '%s\\n' \"$*\" > '{log}'")
            body.append(f"exit {status}")
            stub = self.bin / "irsync"
            stub.write_text("#!/bin/sh\n" + "\n".join(body) + "\n")
            stub.chmod(0o755)

    def download_dir(self, sig, sig2, installer):
        d = self.tmp / "dl"
        d.mkdir(exist_ok=True)
        text = installer if installer is not None else (FIXTURES / "irsync-installer.ps1").read_text()
        (d / "irsync-installer.ps1").write_text(text, newline="\n")
        for name, ext in ((sig, ".minisig"), (sig2, ".minisig2")):
            if name is not None:
                shutil.copy(FIXTURES / name, d / f"irsync-installer.ps1{ext}")
        return d

    def run_install(self, *args, tag="v9.9.9", sig="irsync-installer.ps1.minisig",
                    sig2="irsync-installer.ps1.minisig2", keys=None, pq_keys=None,
                    installer=None):
        releases = self.tmp / "releases.json"
        releases.write_text(json.dumps([{"tag_name": tag, "draft": False}]))
        env = base_env(str(self.bin))
        env.update(IRSYNC_INSTALL_RELEASES_FILE=str(releases),
                   IRSYNC_INSTALL_DOWNLOAD_DIR=str(self.download_dir(sig, sig2, installer)),
                   IRSYNC_INSTALL_PUBLIC_KEYS=keys or self.test_key,
                   IRSYNC_INSTALL_PQ_PUBLIC_KEYS=pq_keys or self.test_pq_key)
        return run_pwsh(args, env)

    def assert_ran(self, r):
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("fake installer ran", r.stdout)

    def assert_stopped(self, r, message):
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("fake installer ran", r.stdout)
        self.assertIn(message, r.stderr)
        self.assertNotIn("good signature", r.stderr)

    def test_keys_match_release_keys_file(self):
        pub = (ROOT / "packaging" / "signing" / "release-keys.pub").read_text()
        lines = [l for l in pub.splitlines() if l and not l.startswith("untrusted comment:")]
        # Only the Ed25519 keys ("RW"). Given a post-quantum key ("U0"), an
        # irsync up to v0.1.0-beta.11 stops with an error, and v0.1.0-beta.12
        # gives up when it meets one first (ADR-0076-minisign2-signatures,
        # decision 4).
        # The post-quantum keys ("U0") are a list of their own.
        for name, prefix in (("keys", "RW"), ("pqKeys", "U0")):
            wanted = [l for l in lines if l.startswith(prefix)]
            self.assertTrue(wanted, f"no {prefix} key in release-keys.pub")
            m = re.search(rf"^\s*\${name} = '([^']*)'", SCRIPT.read_text(), re.MULTILINE)
            self.assertIsNotNone(m, f"no ${name} = in install.ps1")
            self.assertEqual(m.group(1).split(), wanted)

    def test_ascii_only(self):
        # Windows PowerShell 5.1 reads a file without a byte order mark in the
        # system's code page.
        self.assertTrue(SCRIPT.read_bytes().isascii())

    def test_good_signature_with_minisign(self):
        # minisign 2 checks the post-quantum signature of a release from
        # v0.1.0-beta.13 on, and only that one.
        self.add_minisign()
        r = self.run_install(sig=None)
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.ps1 (checked with "
                      "minisign), trusted comment: irsync v9.9.9", r.stderr)
        self.assertNotIn("also has a post-quantum signature", r.stderr)

    def test_good_signature_with_minisign_0(self):
        self.add_minisign(version="0.12")
        r = self.run_install(sig2=None)
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.ps1 (checked with minisign), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        self.assertIn("this release also has a post-quantum signature; install minisign 2 "
                      "or a newer irsync to check that one instead", r.stderr)

    def test_missing_post_quantum_signature_fails(self):
        # A good .minisig is no stand-in for a missing .minisig2.
        self.add_minisign()
        r = self.run_install(sig2=None)
        self.assert_stopped(r, "missing signature: could not download "
                               f"{BASE}/v9.9.9/irsync-installer.ps1.minisig2")

    def test_ed25519_signature_as_post_quantum_fails(self):
        self.add_minisign()
        self.assert_stopped(self.run_install(sig2="irsync-installer.ps1.minisig"),
                            "does not match")

    def test_post_quantum_signature_by_another_key_fails(self):
        self.add_minisign()
        r = self.run_install(pq_keys="U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2")
        self.assert_stopped(r, "does not match")

    def test_post_quantum_wrong_tag_comment_fails(self):
        self.add_minisign()
        r = self.run_install(sig2="irsync-installer.ps1.v9.9.8.minisig2")
        self.assert_stopped(r, "does not match")

    def test_older_release_checks_the_ed25519_signature(self):
        self.add_minisign()
        tag = "v0.1.0-beta.12"
        r = self.run_install("-Beta", tag=tag, sig="irsync-installer.ps1.v0.1.0-beta.12.minisig",
                             sig2=None)
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.ps1 (checked with minisign), "
                      f"trusted comment: irsync {tag}", r.stderr)
        self.assertNotIn("also has a post-quantum signature", r.stderr)

    def test_which_releases_have_a_post_quantum_signature(self):
        log = self.tmp / "irsync.log"
        self.add_irsync("minisign signature, FILE.minisig2", 0, 0, log)
        for tag, ext in [("v0.1.0-beta.8", ".minisig"), ("v0.1.0-beta.10", ".minisig"),
                         ("v0.1.0-beta.12", ".minisig"), ("v0.1.0-beta.13", ".minisig2"),
                         ("v0.1.0-beta.20", ".minisig2"), ("v0.1.0-beta.100", ".minisig2"),
                         ("v0.1.0", ".minisig2"), ("v1.0.0", ".minisig2")]:
            with self.subTest(tag=tag):
                r = self.run_install("-Alpha", tag=tag)
                self.assert_ran(r)
                call = log.read_text()
                self.assertRegex(call, rf"--signature \S+installer\.ps1{re.escape(ext)}\b")
                self.assertNotRegex(call, rf"installer\.ps1{re.escape(ext)}2")
                key = self.test_pq_key if ext == ".minisig2" else self.test_key
                self.assertEqual(re.findall(r"--public-key (\S+)", call), [key])

    def test_minisign_2_comes_before_an_older_irsync(self):
        self.add_minisign()
        self.add_irsync("check a minisign signature", 0, 99)
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.ps1 (checked with minisign)",
                      r.stderr)

    def test_good_post_quantum_signature_with_irsync(self):
        log = self.tmp / "irsync.log"
        self.add_irsync("minisign signature, FILE.minisig2", 0, 0, log)
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.ps1 (checked with irsync), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        call = log.read_text()
        self.assertEqual(re.findall(r"--public-key (\S+)", call), [self.test_pq_key])

    def test_flags_reach_the_installer(self):
        self.add_minisign()
        r = self.run_install("-NoModifyPath")
        self.assert_ran(r)
        self.assertIn("NoModifyPath=True Uninstall=False", r.stdout)

    def test_good_signature_with_irsync(self):
        log = self.tmp / "irsync.log"
        self.add_irsync("check a minisign signature", 0, 0, log)
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.ps1 (checked with irsync), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        # This irsync does not name .minisig2 in its help: it gets the
        # Ed25519 signature and keys alone, never a post-quantum key.
        self.assertIn("also has a post-quantum signature", r.stderr)
        call = log.read_text()
        self.assertIn(f"--public-key {self.test_key}", call)
        self.assertNotIn(self.test_pq_key, call)
        self.assertIn("irsync v9.9.9", call)
        self.assertIn("--signature", call)

    def test_bad_signature_fails(self):
        self.add_minisign(version="0.12")
        other = "RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ"
        self.assert_stopped(self.run_install(keys=other), "does not match")

    def test_tampered_installer_fails(self):
        self.add_minisign()
        r = self.run_install(installer='Write-Output "fake installer ran: evil"\n')
        self.assert_stopped(r, "does not match")

    def test_failing_irsync_stops(self):
        self.add_irsync("minisign", 0, 1)
        self.assert_stopped(self.run_install(), "does not match")

    def test_irsync_usage_error_is_not_a_bad_signature(self):
        self.add_irsync("minisign", 0, 2)
        r = self.run_install()
        self.assert_stopped(r, "irsync could not check the signature")
        self.assertNotIn("does not match", r.stderr)

    def test_missing_signature_fails(self):
        self.add_minisign(version="0.12")
        r = self.run_install(sig=None)
        self.assert_stopped(r, "missing signature")
        self.assertIn("irsync-installer.ps1.minisig", r.stderr)

    def test_wrong_tag_comment_fails(self):
        self.add_minisign(version="0.12")
        self.assert_stopped(self.run_install(sig="irsync-installer.ps1.v9.9.8.minisig"), "does not match")

    def test_legacy_signature_fails(self):
        self.add_minisign(version="0.12")
        self.assert_stopped(self.run_install(sig="irsync-installer.ps1.legacy.minisig"), "does not match")

    def test_old_irsync_on_path_falls_through(self):
        self.add_minisign()
        self.add_irsync("error: unrecognized subcommand", 2, 0)
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("(checked with minisign)", r.stderr)

    def test_no_verifier_warns(self):
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("cannot check the installer's signature", r.stderr)

    def test_no_verifier_require_signature_fails(self):
        r = self.run_install("-RequireSignature")
        self.assert_stopped(r, "cannot check the installer's signature")
        self.assertNotIn("installing", r.stderr)

    def test_before_windows_builds_is_refused(self):
        self.add_minisign()
        for tag in ["v0.1.0-alpha.4", "v0.1.0-beta.1", "v0.1.0-beta.7"]:
            self.assert_stopped(self.run_install("-Alpha", tag=tag), "has no Windows build")

    def test_first_windows_release_is_checked(self):
        self.add_minisign()
        # Signed for v9.9.9, so the next release after beta.7 fails the check
        # rather than being refused by name.
        r = self.run_install("-Beta", tag="v0.1.0-beta.8")
        self.assert_stopped(r, "does not match")

    def test_truncated_script_does_nothing(self):
        # A download cut short anywhere must run nothing: no partial work.
        text = SCRIPT.read_text()
        for cut in (len(text) // 3, len(text) // 2, len(text) - 3):
            short = self.tmp / f"short{cut}.ps1"
            short.write_text(text[:cut], newline="\n")
            env = base_env(str(self.bin))
            env.update(IRSYNC_INSTALL_RELEASES_FILE=str(self.tmp / "none.json"),
                       IRSYNC_INSTALL_DRY_RUN="1")
            r = subprocess.run([PWSH, "-NoProfile", "-NonInteractive", "-File", str(short)],
                               env=env, capture_output=True, text=True)
            self.assertNotIn("would install", r.stdout)
            self.assertNotIn("could not reach GitHub", r.stderr, cut)

    def test_downloads_are_https_only(self):
        text = SCRIPT.read_text()
        self.assertIn("$uri.Scheme -ne 'https'", text)
        self.assertIn("AllowAutoRedirect = $false", text)


if __name__ == "__main__":
    unittest.main()


@unittest.skipIf(WINDOWS, "the gh stand-in is a shell script")
class DraftTest(unittest.TestCase):
    """-UntrustedReleaseTesting VERSION: the draft release, through gh (#516)."""

    def setUp(self):
        need_pwsh(self)
        self.tmpdir = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.log = self.tmp / "gh.log"
        self.files = self.tmp / "draft-files"
        self.files.mkdir()
        # The draft's installer shows what it was given and where the zips are.
        (self.files / "irsync-installer.ps1").write_text(
            "param([switch]$NoModifyPath, [switch]$Uninstall)\n"
            "Write-Output \"draft installer ran: NoModifyPath=$NoModifyPath Uninstall=$Uninstall\"\n"
            "Get-ChildItem -Name $env:IRSYNC_INSTALLER_ARCHIVE_DIR\n")
        (self.files / "irsync-x86_64-pc-windows-msvc.zip").write_text("zip")

    def add_gh(self, draft="true", fail_view=False):
        view = "exit 1" if fail_view else f"echo {draft}; exit 0"
        stub = self.bin / "gh"
        stub.write_text(f"""#!/bin/sh
printf '%s\\n' "$*" >> '{self.log}'
case "$1 $2" in
  "release view") {view} ;;
  "release download")
    while [ $# -gt 0 ]; do [ "$1" = --dir ] && dir=$2; shift; done
    cp '{self.files}'/* "$dir"/; exit 0 ;;
esac
exit 3
""")
        stub.chmod(0o755)

    def run_install(self, *args):
        # Only what the gh stand-in needs, so a real gh on the machine (as on
        # GitHub's runners) is never found.
        for tool in ("sh", "cp"):
            if not (self.bin / tool).exists():
                (self.bin / tool).symlink_to(shutil.which(tool))
        env = base_env(str(self.bin))
        # Lets install.ps1 run off Windows, as in the other tests.
        env["IRSYNC_INSTALL_DOWNLOAD_DIR"] = str(self.tmp / "unused")
        return run_pwsh(args, env)

    def assert_stopped(self, r, message):
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("draft installer ran", r.stdout)
        self.assertIn(message, r.stderr)

    def test_installs_the_draft_with_its_installer(self):
        self.add_gh()
        r = self.run_install("-UntrustedReleaseTesting", "1.2.0-beta.3", "-NoModifyPath")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("draft installer ran: NoModifyPath=True Uninstall=False", r.stdout)
        self.assertIn("irsync-x86_64-pc-windows-msvc.zip", r.stdout)
        self.assertIn("WARNING: installing the DRAFT release v1.2.0-beta.3", r.stderr)
        self.assertIn("NO SIGNATURE IS CHECKED", r.stderr)
        calls = self.log.read_text()
        self.assertIn("release view v1.2.0-beta.3 --repo irsync-dev/irsync --json isDraft", calls)
        self.assertIn("release download v1.2.0-beta.3 --repo irsync-dev/irsync", calls)

    def test_published_release_refused(self):
        self.add_gh(draft="false")
        self.assert_stopped(self.run_install("-UntrustedReleaseTesting", "1.2.0"),
                            "is published, not a draft")

    def test_missing_release_refused(self):
        self.add_gh(fail_view=True)
        self.assert_stopped(self.run_install("-UntrustedReleaseTesting", "1.2.0"),
                            "could not find the release v1.2.0")

    def test_require_signature_refused(self):
        self.add_gh()
        self.assert_stopped(self.run_install("-UntrustedReleaseTesting", "1.2.0",
                                             "-RequireSignature"),
                            "cannot go with -RequireSignature")
        self.assertFalse(self.log.exists())

    def test_bad_versions_refused(self):
        self.add_gh()
        for version, message in (("v1.2.0", "without the v"), ("1.2", "not a release version"),
                                 ("1.2.0-rc.1", "not a release version"),
                                 ("1.2.0;id", "not a release version")):
            with self.subTest(version=version):
                self.assert_stopped(self.run_install("-UntrustedReleaseTesting", version),
                                    message)
        self.assertFalse(self.log.exists())

    def test_without_gh(self):
        self.assert_stopped(self.run_install("-UntrustedReleaseTesting", "1.2.0"), "needs gh")
