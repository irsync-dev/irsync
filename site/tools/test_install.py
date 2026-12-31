import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "install.sh"
BASE = "https://github.com/irsync-dev/irsync/releases/download"
ROOT = Path(__file__).resolve().parent.parent.parent
FIXTURES = Path(__file__).resolve().parent / "fixtures" / "minisign"
# The shell that runs install.sh: INSTALLER_TEST_SHELL=bash or dash, else sh.
# CI runs these tests under both (#389).
SHELL_PATH = shutil.which(os.environ.get("INSTALLER_TEST_SHELL", "sh"))


def tool_path(tool):
    """Where a tool linked into a bare PATH comes from; sh is the shell under test."""
    return SHELL_PATH if tool == "sh" else shutil.which(tool)


class InstallTest(unittest.TestCase):
    def run_install(self, tags, *args, releases_file=None):
        with tempfile.TemporaryDirectory() as tmp:
            path = releases_file or str(Path(tmp) / "releases.json")
            if releases_file is None:
                Path(path).write_text(json.dumps([{"tag_name": t, "draft": False} for t in tags]))
            env = {
                "PATH": "/usr/bin:/bin",
                "IRSYNC_INSTALL_RELEASES_FILE": path,
                "IRSYNC_INSTALL_DRY_RUN": "1",
            }
            return subprocess.run(
                [SHELL_PATH, str(SCRIPT), *args], env=env, capture_output=True, text=True
            )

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
        self.assertEqual(self.picked(tags, "--beta"), "v0.3.0-beta.2")

    def test_beta_falls_back_when_stable_is_newer(self):
        self.assertEqual(self.picked(["v0.3.0", "v0.3.0-beta.2"], "--beta"), "v0.3.0")

    def test_alpha_takes_newest_of_all(self):
        tags = ["v0.2.1", "v0.3.0-beta.1", "v0.3.0-alpha.7"]
        self.assertEqual(self.picked(tags, "--alpha"), "v0.3.0-beta.1")

    def test_alpha_newer_than_beta(self):
        tags = ["v0.2.1", "v0.3.0-beta.1", "v0.4.0-alpha.1"]
        self.assertEqual(self.picked(tags, "--alpha"), "v0.4.0-alpha.1")

    def test_numeric_ordering(self):
        tags = ["v0.9.0", "v0.10.0", "v0.10.0-beta.9", "v0.10.0-beta.10"]
        self.assertEqual(self.picked(tags), "v0.10.0")
        self.assertEqual(self.picked(tags, "--beta"), "v0.10.0")

    def test_beta_number_ordering(self):
        tags = ["v0.1.0-beta.9", "v0.1.0-beta.10"]
        self.assertEqual(self.picked(tags, "--beta"), "v0.1.0-beta.10")

    def test_no_stable_release_yet(self):
        r = self.run_install(["v0.1.0-alpha.1"])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("--alpha", r.stderr)

    def test_args_pass_through(self):
        r = self.run_install(["v0.2.1"], "--no-modify-path")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.strip().endswith("--no-modify-path"), r.stdout)

    def test_setup_flags_pass_through(self):
        r = self.run_install(["v0.2.1"], "--client=no", "--daemon=yes", "--yes", "--no-service")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(
            r.stdout.strip().endswith("--client=no --daemon=yes --yes --no-service"), r.stdout)

    def test_args_pass_through_after_channel(self):
        r = self.run_install(["v0.2.1", "v0.3.0-beta.1"], "--beta", "--no-modify-path")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("v0.3.0-beta.1", r.stdout)
        self.assertNotIn("--beta", r.stdout)
        self.assertTrue(r.stdout.strip().endswith("--no-modify-path"), r.stdout)

    def test_url(self):
        r = self.run_install(["v0.2.1"])
        self.assertIn(f"{BASE}/v0.2.1/irsync-installer.sh", r.stdout.split())

    def test_github_unreachable(self):
        r = self.run_install([], releases_file="/nonexistent/releases.json")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("could not reach GitHub", r.stderr)
        self.assertIn("rate limit", r.stderr)

    def test_ignores_unknown_tag_shapes(self):
        self.assertEqual(self.picked(["v0.2.1", "nightly", "v0.3.0-rc.1"], "--alpha"), "v0.2.1")


class SignatureHarness(unittest.TestCase):
    """Runs install.sh with only the tools a test puts on PATH."""

    # What install.sh needs besides a verifier.
    TOOLS = ["sh", "grep", "sed", "awk", "mktemp", "rm", "cat", "printf"]

    def setUp(self):
        self.tmpdir = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmpdir.cleanup)
        self.tmp = Path(self.tmpdir.name)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for tool in self.TOOLS:
            (self.bin / tool).symlink_to(tool_path(tool))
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
        if version is None:
            (self.bin / "minisign").symlink_to(real)
        else:
            self.add_stub("minisign", f"""
if [ "$1" = -v ]; then echo "minisign {version}"; exit 0; fi
exec {real} "$@"
""")

    def add_stub(self, name, body):
        stub = self.bin / name
        stub.write_text("#!/bin/sh\n" + body)
        stub.chmod(0o755)

    def download_dir(self, sig="irsync-installer.sh.minisig",
                     sig2="irsync-installer.sh.minisig2", installer=None):
        d = self.tmp / "dl"
        d.mkdir(exist_ok=True)
        text = (installer if installer is not None
                else (FIXTURES / "irsync-installer.sh").read_text())
        (d / "irsync-installer.sh").write_text(text)
        for name, ext in ((sig, ".minisig"), (sig2, ".minisig2")):
            if name is not None:
                shutil.copy(FIXTURES / name, d / f"irsync-installer.sh{ext}")
        return d

    def run_install(self, *args, tag="v9.9.9", sig="irsync-installer.sh.minisig",
                    sig2="irsync-installer.sh.minisig2", keys=None, pq_keys=None,
                    installer=None):
        releases = self.tmp / "releases.json"
        releases.write_text(json.dumps([{"tag_name": tag, "draft": False}]))
        env = {
            "PATH": str(self.bin),
            "TMPDIR": str(self.tmp),
            "IRSYNC_INSTALL_RELEASES_FILE": str(releases),
            "IRSYNC_INSTALL_DOWNLOAD_DIR": str(self.download_dir(sig, sig2, installer)),
            "IRSYNC_INSTALL_PUBLIC_KEYS": keys or self.test_key,
            "IRSYNC_INSTALL_PQ_PUBLIC_KEYS": pq_keys or self.test_pq_key,
        }
        return subprocess.run([str(self.bin / "sh"), str(SCRIPT), *args], env=env,
                              capture_output=True, text=True)

    def assert_ran(self, r):
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("fake installer ran", r.stdout)

    def assert_stopped(self, r, message):
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(r.stdout, "", "the installer must not run")
        self.assertIn(message, r.stderr)
        self.assertNotIn("good signature", r.stderr)



class SignatureTest(SignatureHarness):
    """install.sh checks the installer's minisign signature before running it."""

    def test_keys_match_release_keys_file(self):
        pub = (ROOT / "packaging" / "signing" / "release-keys.pub").read_text()
        lines = [l for l in pub.splitlines() if l and not l.startswith("untrusted comment:")]
        # Only the Ed25519 keys ("RW"). Given a post-quantum key ("U0"), an
        # irsync up to v0.1.0-beta.11 stops with an error, and v0.1.0-beta.12
        # gives up when it meets one first (ADR-0076-minisign2-signatures,
        # decision 4).
        # The post-quantum keys ("U0") are a list of their own.
        for name, prefix in (("keys", "RW"), ("pq_keys", "U0")):
            wanted = [l for l in lines if l.startswith(prefix)]
            self.assertTrue(wanted, f"no {prefix} key in release-keys.pub")
            m = re.search(rf'^\s*{name}="([^"]*)"', SCRIPT.read_text(), re.MULTILINE)
            self.assertIsNotNone(m, f"no {name}= in install.sh")
            self.assertEqual(m.group(1).split(), wanted)

    def test_good_signature_with_minisign(self):
        # minisign 2 checks the post-quantum signature of a release from
        # v0.1.0-beta.13 on, and only that one.
        self.add_minisign()
        r = self.run_install(sig=None)
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.sh (checked with "
                      "minisign), trusted comment: irsync v9.9.9", r.stderr)
        self.assertNotIn("also has a post-quantum signature", r.stderr)

    def test_good_signature_with_minisign_0(self):
        # minisign 0.x knows only the Ed25519 kind, and says so.
        self.add_minisign(version="0.12")
        r = self.run_install(sig2=None)
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.sh (checked with minisign), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        self.assertIn("this release also has a post-quantum signature; install minisign 2 "
                      "or a newer irsync to check that one instead", r.stderr)

    def test_missing_post_quantum_signature_fails(self):
        # A good .minisig is no stand-in for a missing .minisig2.
        self.add_minisign()
        r = self.run_install(sig2=None)
        self.assert_stopped(r, "missing signature: could not download "
                               f"{BASE}/v9.9.9/irsync-installer.sh.minisig2")

    def test_ed25519_signature_as_post_quantum_fails(self):
        self.add_minisign()
        r = self.run_install(sig2="irsync-installer.sh.minisig")
        self.assert_stopped(r, "does not match")

    def test_post_quantum_signature_by_another_key_fails(self):
        self.add_minisign()
        r = self.run_install(pq_keys="U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2")
        self.assert_stopped(r, "does not match")

    def test_post_quantum_wrong_tag_comment_fails(self):
        self.add_minisign()
        r = self.run_install(sig2="irsync-installer.sh.v9.9.8.minisig2")
        self.assert_stopped(r, "does not match")

    def test_older_release_checks_the_ed25519_signature(self):
        # Before v0.1.0-beta.13 there is no .minisig2 to check.
        self.add_minisign()
        tag = "v0.1.0-beta.12"
        r = self.run_install("--beta", tag=tag, sig="irsync-installer.sh.v0.1.0-beta.12.minisig",
                             sig2=None)
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.sh (checked with minisign), "
                      f"trusted comment: irsync {tag}", r.stderr)
        self.assertNotIn("also has a post-quantum signature", r.stderr)

    def test_which_releases_have_a_post_quantum_signature(self):
        log = self.tmp / "irsync.log"
        self.add_stub("irsync", f"""
if [ "$1 $2" = "verify-signature --help" ]; then echo "minisign signature, FILE.minisig2"; exit 0; fi
printf '%s\\n' "$*" > {log}
exit 0
""")
        for tag, ext in [("v0.1.0-beta.5", ".minisig"),
                         ("v0.1.0-beta.9", ".minisig"), ("v0.1.0-beta.10", ".minisig"),
                         ("v0.1.0-beta.12", ".minisig"), ("v0.1.0-beta.13", ".minisig2"),
                         ("v0.1.0-beta.20", ".minisig2"), ("v0.1.0-beta.100", ".minisig2"),
                         ("v0.1.0", ".minisig2"), ("v0.2.0-alpha.1", ".minisig2"),
                         ("v1.0.0", ".minisig2")]:
            with self.subTest(tag=tag):
                r = self.run_install("--alpha", tag=tag)
                self.assert_ran(r)
                call = log.read_text()
                self.assertRegex(call, rf"--signature \S+/installer\.sh{re.escape(ext)} ")
                key = self.test_pq_key if ext == ".minisig2" else self.test_key
                self.assertEqual(re.findall(r"--public-key (\S+)", call), [key])

    def test_minisign_2_comes_before_an_older_irsync(self):
        self.add_minisign()
        self.add_stub("irsync", """
if [ "$1 $2" = "verify-signature --help" ]; then echo "check a minisign signature"; exit 0; fi
echo "old irsync was called: $*" >&2
exit 99
""")
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.sh (checked with minisign)",
                      r.stderr)
        self.assertNotIn("old irsync was called", r.stderr)

    def test_good_signature_with_irsync(self):
        log = self.tmp / "irsync.log"
        self.add_stub("irsync", f"""
if [ "$1 $2" = "verify-signature --help" ]; then echo "check a minisign signature"; exit 0; fi
printf '%s\\n' "$*" > {log}
exit 0
""")
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.sh (checked with irsync), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        # This irsync does not name .minisig2 in its help: it gets the
        # Ed25519 signature and keys alone, never a post-quantum key.
        self.assertIn("also has a post-quantum signature", r.stderr)
        call = log.read_text()
        self.assertIn(f"--public-key {self.test_key}", call)
        self.assertNotIn(self.test_pq_key, call)
        self.assertRegex(call, r"--signature \S+/installer\.sh\.minisig ")
        self.assertIn("--trusted-comment irsync v9.9.9", call)
        self.assertIn("--signature", call)

    def test_good_post_quantum_signature_with_irsync(self):
        log = self.tmp / "irsync.log"
        self.add_stub("irsync", f"""
if [ "$1 $2" = "verify-signature --help" ]; then echo "minisign signature, FILE.minisig2"; exit 0; fi
printf '%s\\n' "$*" > {log}
exit 0
""")
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("good post-quantum signature on irsync-installer.sh (checked with irsync), "
                      "trusted comment: irsync v9.9.9", r.stderr)
        call = log.read_text()
        self.assertEqual(re.findall(r"--public-key (\S+)", call), [self.test_pq_key])
        self.assertRegex(call, r"--signature \S+/installer\.sh\.minisig2 ")

    def test_bad_signature_fails(self):
        self.add_minisign(version="0.12")
        other = "RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ"
        self.assert_stopped(self.run_install(keys=other), "does not match")

    def test_tampered_installer_fails(self):
        self.add_minisign()
        r = self.run_install(installer="#!/bin/sh\necho fake installer ran: evil\n")
        self.assert_stopped(r, "does not match")

    def test_failing_irsync_stops(self):
        self.add_stub("irsync", """
if [ "$1" = verify-signature ] && [ "$2" = --help ]; then echo minisign; exit 0; fi
exit 1
""")
        self.assert_stopped(self.run_install(), "does not match")

    def test_irsync_usage_error_is_not_a_bad_signature(self):
        self.add_stub("irsync", """
if [ "$1" = verify-signature ] && [ "$2" = --help ]; then echo minisign; exit 0; fi
echo "irsync: unexpected argument" >&2
exit 2
""")
        r = self.run_install()
        self.assert_stopped(r, "irsync could not check the signature")
        self.assertIn("irsync: unexpected argument", r.stderr)
        self.assertNotIn("does not match", r.stderr)

    def test_missing_signature_fails(self):
        self.add_minisign(version="0.12")
        r = self.run_install(sig=None)
        self.assert_stopped(r, "missing signature")
        self.assertIn("irsync-installer.sh.minisig", r.stderr)

    def test_wrong_tag_comment_fails(self):
        self.add_minisign(version="0.12")
        r = self.run_install(sig="irsync-installer.sh.v9.9.8.minisig")
        self.assert_stopped(r, "does not match")

    def test_old_irsync_on_path_falls_through(self):
        self.add_minisign()
        self.add_stub("irsync", f"""
if [ "$1 $2" = "verify-signature --help" ]; then echo "error: unrecognized subcommand"; exit 2; fi
echo "old irsync was called: $*" >&2
exit 99
""")
        r = self.run_install()
        self.assert_ran(r)
        self.assertNotIn("old irsync was called", r.stderr)

    def test_no_verifier_warns(self):
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("cannot check the installer's signature (install minisign or OpenSSL to check it); "
                      "relying on HTTPS and checksums", r.stderr)

    def test_no_verifier_require_signature_fails(self):
        r = self.run_install("--require-signature")
        self.assert_stopped(r, "cannot check the installer's signature")

    def test_no_verifier_require_signature_downloads_nothing(self):
        r = self.run_install("--require-signature", sig=None)
        self.assert_stopped(r, "cannot check the installer's signature")
        self.assertNotIn("missing signature", r.stderr)

    def test_require_signature_not_passed_on(self):
        self.add_minisign()
        for flags in (["--require-signature", "--beta"], ["--beta", "--require-signature"]):
            r = self.run_install(*flags, "--no-modify-path")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), "fake installer ran: --no-modify-path")

    def test_require_signature_with_a_verifier_runs(self):
        self.add_minisign()
        self.assert_ran(self.run_install("--require-signature"))

    def test_before_first_signed_is_refused(self):
        # Even with no verifier: an unsigned old release is never installed.
        for tag in ["v0.1.0-beta.4", "v0.1.0-beta.1", "v0.1.0-alpha.3"]:
            with self.subTest(tag=tag):
                r = self.run_install("--alpha", tag=tag, sig=None)
                self.assert_stopped(r, "from before v0.1.0-beta.5")

    def test_legacy_signature_fails(self):
        self.add_minisign(version="0.12")
        r = self.run_install(sig="irsync-installer.sh.legacy.minisig")
        self.assert_stopped(r, "does not match")

    def test_huge_version_is_ignored(self):
        # Some awks (BusyBox) turn 2147483648 into a negative number.
        r = self.run_install(tag="v2147483648.0.0")
        self.assert_stopped(r, "no stable release yet")

    def test_busybox_awk(self):
        busybox = shutil.which("busybox")
        if busybox is None:
            self.skipTest("busybox is not installed")
        (self.bin / "awk").unlink()
        (self.bin / "awk").symlink_to(busybox)
        self.add_minisign()
        self.assert_ran(self.run_install())
        self.assert_stopped(self.run_install(tag="v2147483648.0.0"), "no stable release yet")

    def test_first_signed_is_checked(self):
        r = self.run_install("--beta", "--require-signature", tag="v0.1.0-beta.5")
        self.assert_stopped(r, "cannot check the installer's signature")


class OpenSSLSignatureTest(SignatureHarness):
    """With neither irsync nor minisign, OpenSSL checks the signature."""

    def add_openssl(self):
        real = shutil.which("openssl")
        # macOS's LibreSSL has no Ed25519, so install.sh does not use it.
        if real is None or subprocess.run([real, "genpkey", "-algorithm", "ED25519"],
                                          capture_output=True).returncode:
            if os.environ.get("CI"):
                self.fail("needs OpenSSL 1.1.1 or newer, and CI is set")
            self.skipTest("needs OpenSSL 1.1.1 or newer")
        (self.bin / "openssl").symlink_to(real)
        (self.bin / "tail").symlink_to(tool_path("tail"))

    def test_good_signature_with_openssl(self):
        self.add_openssl()
        r = self.run_install("--require-signature")
        self.assert_ran(r)
        self.assertIn("good signature on irsync-installer.sh (checked with openssl), "
                      "trusted comment: irsync v9.9.9", r.stderr)

    def test_openssl_tries_every_key(self):
        self.add_openssl()
        other = "RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ"
        self.assert_ran(self.run_install(keys=f"{other}\n{self.test_key}"))

    def test_openssl_wrong_key_fails(self):
        self.add_openssl()
        other = "RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ"
        self.assert_stopped(self.run_install(keys=other), "does not match")

    def test_openssl_tampered_installer_fails(self):
        self.add_openssl()
        r = self.run_install(installer="#!/bin/sh\necho fake installer ran: evil\n")
        self.assert_stopped(r, "does not match")

    def test_openssl_wrong_tag_comment_fails(self):
        self.add_openssl()
        r = self.run_install(sig="irsync-installer.sh.v9.9.8.minisig")
        self.assert_stopped(r, "does not match")

    def test_openssl_changed_trusted_comment_fails(self):
        # The v9.9.8 signature with its comment line edited to say v9.9.9:
        # the file signature still holds, the comment signature does not.
        self.add_openssl()
        lines = (FIXTURES / "irsync-installer.sh.v9.9.8.minisig").read_text().splitlines()
        lines[2] = "trusted comment: irsync v9.9.9"
        edited = self.tmp / "edited.minisig"
        edited.write_text("\n".join(lines) + "\n")
        # An absolute path: download_dir's FIXTURES / sig is then this file.
        self.assert_stopped(self.run_install(sig=str(edited)), "does not match")

    def test_openssl_legacy_signature_fails(self):
        self.add_openssl()
        r = self.run_install(sig="irsync-installer.sh.legacy.minisig")
        self.assert_stopped(r, "does not match")

    def test_openssl_missing_signature_fails(self):
        self.add_openssl()
        self.assert_stopped(self.run_install(sig=None), "missing signature")

    def test_openssl_checks_the_ed25519_signature_and_says_so(self):
        self.add_openssl()
        r = self.run_install(sig2=None)
        self.assert_ran(r)
        self.assertIn("(checked with openssl)", r.stderr)
        self.assertIn("also has a post-quantum signature", r.stderr)

    def test_minisign_comes_before_openssl(self):
        self.add_openssl()
        self.add_minisign()
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("(checked with minisign)", r.stderr)

    def test_openssl_without_ed25519_is_no_verifier(self):
        # macOS's LibreSSL: no Ed25519 key generation, so it is not used.
        self.add_stub("openssl", "exit 1\n")
        r = self.run_install()
        self.assert_ran(r)
        self.assertIn("cannot check the installer's signature", r.stderr)


class DraftTest(SignatureHarness):
    """--untrusted-release-testing VERSION: the draft release, through gh (#516)."""

    def add_gh(self, draft="true", fail_view=False, files=True):
        log = self.tmp / "gh.log"
        dl = self.tmp / "draft-files"
        dl.mkdir(exist_ok=True)
        if files:
            # The draft's installer shows what it was given and where the
            # tarballs are.
            (dl / "irsync-installer.sh").write_text(
                '#!/bin/sh\necho "draft installer ran: $* from=${IRSYNC_INSTALLER_ARCHIVE_DIR-}"\n'
                'ls "$IRSYNC_INSTALLER_ARCHIVE_DIR"\n')
            (dl / "irsync-x86_64-unknown-linux-musl.tar.xz").write_text("tarball")
        view = "exit 1" if fail_view else f"echo {draft}"
        self.add_stub("gh", f"""
printf '%s\\n' "$*" >> {log}
case $1 in
  release)
    case $2 in
      view) {view}; exit 0 ;;
      download)
        while [ $# -gt 0 ]; do [ "$1" = --dir ] && dir=$2; shift; done
        cp {dl}/* "$dir"/ 2>/dev/null; exit 0 ;;
    esac ;;
esac
exit 3
""")
        for tool in ("cp", "ls"):
            if not (self.bin / tool).exists():
                (self.bin / tool).symlink_to(tool_path(tool))
        return log

    def test_installs_the_draft_with_its_installer(self):
        log = self.add_gh()
        r = self.run_install("--untrusted-release-testing", "1.2.0-beta.3", "--no-modify-path")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("draft installer ran: --no-modify-path from=", r.stdout)
        self.assertIn("irsync-x86_64-unknown-linux-musl.tar.xz", r.stdout)
        self.assertIn("WARNING: installing the DRAFT release v1.2.0-beta.3", r.stderr)
        self.assertIn("NO SIGNATURE IS CHECKED", r.stderr)
        calls = log.read_text()
        self.assertIn("release view v1.2.0-beta.3 --repo irsync-dev/irsync --json isDraft", calls)
        self.assertIn("release download v1.2.0-beta.3 --repo irsync-dev/irsync", calls)
        # Nothing from the public releases list, and no signature check.
        self.assertNotIn("good signature", r.stderr)

    def test_with_a_channel_flag_first(self):
        self.add_gh()
        r = self.run_install("--beta", "--untrusted-release-testing", "1.2.0")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("draft installer ran:", r.stdout)

    def test_uninstall_passes_through(self):
        self.add_gh()
        r = self.run_install("--untrusted-release-testing", "1.2.0", "--uninstall")
        self.assertIn("draft installer ran: --uninstall", r.stdout)

    def test_published_release_refused(self):
        self.add_gh(draft="false")
        r = self.run_install("--untrusted-release-testing", "1.2.0")
        self.assert_stopped(r, "is published, not a draft")

    def test_missing_release_refused(self):
        self.add_gh(fail_view=True)
        self.assert_stopped(self.run_install("--untrusted-release-testing", "1.2.0"),
                            "could not find the release v1.2.0")

    def test_draft_without_installer_refused(self):
        self.add_gh(files=False)
        self.assert_stopped(self.run_install("--untrusted-release-testing", "1.2.0"),
                            "has no irsync-installer.sh")

    def test_require_signature_refused(self):
        log = self.add_gh()
        for flags in (["--require-signature", "--untrusted-release-testing", "1.2.0"],
                      ["--untrusted-release-testing", "1.2.0", "--require-signature"]):
            with self.subTest(flags=flags):
                self.assert_stopped(self.run_install(*flags),
                                    "cannot go with --require-signature")
        self.assertFalse(log.exists())

    def test_bad_versions_refused(self):
        log = self.add_gh()
        for version, message in (("v1.2.0", "without the v"), ("1.2", "not a release version"),
                                 ("1.2.0-rc.1", "not a release version"),
                                 ("1.2.0;id", "not a release version")):
            with self.subTest(version=version):
                self.assert_stopped(self.run_install("--untrusted-release-testing", version),
                                    message)
        self.assertFalse(log.exists())

    def test_missing_version_refused(self):
        self.add_gh()
        self.assert_stopped(self.run_install("--untrusted-release-testing"), "needs a version")

    def test_without_gh(self):
        self.assert_stopped(self.run_install("--untrusted-release-testing", "1.2.0"),
                            "needs gh")


class ShellTest(unittest.TestCase):
    def test_truncated_script_does_nothing(self):
        lines = SCRIPT.read_text().rstrip("\n").split("\n")
        self.assertEqual(lines[-1], 'main "$@"')
        with tempfile.TemporaryDirectory() as tmp:
            releases = Path(tmp) / "releases.json"
            releases.write_text(json.dumps([{"tag_name": "v0.2.1"}]))
            env = {
                "PATH": "/usr/bin:/bin",
                "IRSYNC_INSTALL_RELEASES_FILE": str(releases),
                "IRSYNC_INSTALL_DRY_RUN": "1",
            }
            # Cut at every line boundary and mid-line before the last line.
            for n in range(1, len(lines)):
                part = "\n".join(lines[:n]) + "\n"
                r = subprocess.run(
                    [SHELL_PATH, "-s", "--", "--no-modify-path"],
                    input=part, env=env, capture_output=True, text=True,
                )
                # A syntax error on stderr is fine; installing anything is not.
                self.assertEqual(r.stdout, "", f"cut after line {n}")
                self.assertNotIn("installing", r.stderr, f"cut after line {n}")

    def test_posix_sh(self):
        subprocess.run([SHELL_PATH, "-n", str(SCRIPT)], check=True)
        dash = shutil.which("dash")
        if dash:
            subprocess.run([dash, "-n", str(SCRIPT)], check=True)


FAKE_FETCHER = """#!/bin/sh
# Logs its arguments, then prints a releases list for the API URL and a
# do-nothing installer for anything else. `--help` lists --https-only
# unless FAKE_NO_HTTPS_ONLY is set (BusyBox wget has no such flag).
if [ "$1" = --help ]; then
  [ -n "${FAKE_NO_HTTPS_ONLY-}" ] || echo "  --https-only   only follow secure HTTPS links"
  exit 0
fi
printf '%s\\n' "$*" >> "$FAKE_LOG"
for a in "$@"; do
  case $a in
    https://api.github.com/*) printf '[{"tag_name": "v1.2.3", "draft": false}]\\n'; exit 0 ;;
  esac
done
printf 'exit 0\\n'
"""

# What install.sh runs besides the downloader.
TOOLS = ["sh", "grep", "sed", "awk", "mktemp", "rm", "cat", "printf"]


class FetchFlagsTest(unittest.TestCase):
    """install.sh's own downloads must refuse plain HTTP, even after a redirect."""

    def run_with(self, fetcher, extra_env=None, expect_ok=True):
        with tempfile.TemporaryDirectory() as tmp:
            bindir = Path(tmp) / "bin"
            bindir.mkdir()
            for tool in TOOLS:
                (bindir / tool).symlink_to(tool_path(tool))
            fake = bindir / fetcher
            fake.write_text(FAKE_FETCHER)
            fake.chmod(0o755)
            log = Path(tmp) / "calls.log"
            env = {"PATH": str(bindir), "FAKE_LOG": str(log), "TMPDIR": tmp,
                   **(extra_env or {})}
            r = subprocess.run([str(bindir / "sh"), str(SCRIPT)], env=env,
                               capture_output=True, text=True)
            if not expect_ok:
                return r, log
            self.assertEqual(r.returncode, 0, r.stderr)
            calls = log.read_text().splitlines()
            self.assertEqual(len(calls), 2, calls)
            return calls

    def test_curl_downloads_are_https_only(self):
        for call in self.run_with("curl"):
            self.assertIn("--proto =https", call)
            self.assertIn("--tlsv1.2", call)

    def test_wget_downloads_are_https_only(self):
        for call in self.run_with("wget"):
            self.assertIn("--https-only", call)

    def test_wget_without_https_only_refuses(self):
        r, log = self.run_with("wget", {"FAKE_NO_HTTPS_ONLY": "1"}, expect_ok=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("install curl", r.stderr)
        self.assertNotIn("could not reach GitHub", r.stderr)
        self.assertFalse(log.exists(), "nothing may be downloaded")


if __name__ == "__main__":
    unittest.main()
