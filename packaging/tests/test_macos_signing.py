"""Tests for packaging/dist/macos_signing.py, with fake security, codesign,
ditto and xcrun on PATH (ADR-0048)."""
import base64
import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "packaging", "dist"))
import macos_signing as ms  # noqa: E402

TEAM = "A1B2C3D4E5"
PEM = "-----BEGIN PRIVATE KEY-----\nMIGTAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBHkwdwIBAQQg\n-----END PRIVATE KEY-----\n"

# Each fake appends "NAME ARGS" to $FAKE_LOG.
FAKE_SECURITY = r"""#!/bin/sh
echo "security $*" >> "$FAKE_LOG"
if [ "$1 $2 $3" = "list-keychains -d user" ] && [ $# -eq 3 ]; then
  echo '    "/Users/runner/Library/Keychains/login.keychain-db"'
fi
if [ "$1" = import ] && [ -n "$FAKE_IMPORT_FAILS" ]; then
  echo "security: SecKeychainItemImport: MAC verification failed (wrong password?) $*" >&2
  exit 1
fi
exit 0
"""

FAKE_CODESIGN = r"""#!/bin/sh
echo "codesign $*" >> "$FAKE_LOG"
case $1 in
  --display)
    for last; do :; done
    name=$(basename "$last")
    {
      echo "Executable=$last"
      echo "Identifier=${FAKE_IDENTIFIER-org.irsync.$name}"
      echo "Format=Mach-O thin (arm64)"
      echo "CodeDirectory v=20500 size=1234 flags=${FAKE_FLAGS-0x10000(runtime)} hashes=30+7 location=embedded"
      echo "Authority=${FAKE_AUTHORITY-Developer ID Application: Jane Doe (A1B2C3D4E5)}"
      echo "Authority=Developer ID Certification Authority"
      echo "Authority=Apple Root CA"
      echo "${FAKE_TIME-Timestamp}=Dec 16, 2026 at 02:00:00"
      echo "TeamIdentifier=${FAKE_TEAM-A1B2C3D4E5}"
    } >&2
    ;;
esac
exit 0
"""

FAKE_DITTO = r"""#!/bin/sh
echo "ditto $* $(ls "$3" | tr '\n' ' ')" >> "$FAKE_LOG"
: > "$4"
"""

FAKE_XCRUN = r"""#!/bin/sh
echo "xcrun $*" >> "$FAKE_LOG"
case $2 in
  submit)
    echo "Conducting pre-submission checks for irsync-notarize.zip..."
    printf '{"id":"2efe2717-52ef-43a5-96dc-0797e4ca1041","status":"%s","message":"Processing complete"}\n' "${FAKE_STATUS-Accepted}"
    ;;
  log) echo '{"issues":[{"message":"The binary is not signed with a valid Developer ID certificate."}]}' ;;
esac
"""


def settings_env(**over):
    env = {
        "IRSYNC_MACOS_SIGNING": "required",
        "CODESIGN_CERTIFICATE": base64.b64encode(b"p12 bytes").decode(),
        "CODESIGN_CERTIFICATE_PASSWORD": "hunter2 secret",
        "CODESIGN_IDENTITY": f"Developer ID Application: Jane Doe ({TEAM})",
        "NOTARY_KEY": PEM,
        "NOTARY_KEY_ID": "ABC123DEFG",
        "NOTARY_ISSUER": "69a6de7e-0000-0000-0000-000000000000",
    }
    env.update(over)
    return env


class SettingsTests(unittest.TestCase):
    def test_not_required_when_empty(self):
        self.assertFalse(ms.required({}))
        self.assertFalse(ms.required({"IRSYNC_MACOS_SIGNING": ""}))
        self.assertTrue(ms.required({"IRSYNC_MACOS_SIGNING": "required"}))

    def test_refuses_an_unknown_mode(self):
        # A typo must not turn signing off quietly.
        with self.assertRaisesRegex(ms.SigningError, "only be empty or 'required'"):
            ms.required({"IRSYNC_MACOS_SIGNING": "yes"})

    def test_names_every_missing_secret(self):
        # GitHub passes a secret that isn't set as an empty string.
        env = settings_env(NOTARY_KEY="", NOTARY_ISSUER="  ")
        del env["CODESIGN_IDENTITY"]
        with self.assertRaises(ms.SigningError) as e:
            ms.settings(env)
        msg = str(e.exception)
        for name in ("CODESIGN_IDENTITY", "NOTARY_KEY", "NOTARY_ISSUER"):
            self.assertIn(name, msg)
        self.assertNotIn("NOTARY_KEY_ID", msg)

    def test_takes_the_team_from_the_identity(self):
        self.assertEqual(ms.settings(settings_env())["team"], TEAM)

    def test_refuses_another_kind_of_identity(self):
        for identity in ["Apple Distribution: Jane Doe (A1B2C3D4E5)",
                         "Developer ID Application: Jane Doe",
                         "Developer ID Installer: Jane Doe (A1B2C3D4E5)"]:
            with self.assertRaisesRegex(ms.SigningError, "Developer ID Application"):
                ms.settings(settings_env(CODESIGN_IDENTITY=identity))

    def test_notary_key_as_pem_or_base64(self):
        self.assertEqual(ms.notary_key(PEM), PEM)
        self.assertEqual(ms.notary_key("  " + PEM + "\n\n"), PEM)
        b64 = base64.b64encode(PEM.encode()).decode()
        self.assertEqual(ms.notary_key(b64), PEM)
        # As `base64` wraps it on some systems.
        self.assertEqual(ms.notary_key("\n".join(b64[i:i + 76] for i in range(0, len(b64), 76))),
                         PEM)

    def test_notary_key_refuses_anything_else(self):
        for value in ["not a key", base64.b64encode(b"not a key either").decode()]:
            with self.assertRaisesRegex(ms.SigningError, "NOTARY_KEY"):
                ms.notary_key(value)

    def test_certificate_must_be_base64(self):
        self.assertEqual(ms.certificate(base64.b64encode(b"\x00\x01p12").decode()), b"\x00\x01p12")
        with self.assertRaisesRegex(ms.SigningError, "not base64"):
            ms.certificate("this is ! not base64")


@unittest.skipIf(os.name == "nt", "the fakes are shell scripts")
class SignAndNotarizeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="macos-signing-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        bindir = os.path.join(self.tmp, "bin")
        os.mkdir(bindir)
        for name, body in [("security", FAKE_SECURITY), ("codesign", FAKE_CODESIGN),
                           ("ditto", FAKE_DITTO), ("xcrun", FAKE_XCRUN)]:
            path = os.path.join(bindir, name)
            with open(path, "w") as f:
                f.write(body)
            os.chmod(path, 0o755)
        self.log = os.path.join(self.tmp, "log")
        self.paths = []
        for name in ("irsync", "fileset"):
            path = os.path.join(self.tmp, name)
            with open(path, "w") as f:
                f.write("binary")
            self.paths.append(path)
        saved = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(saved)))
        os.environ["PATH"] = bindir + os.pathsep + os.environ["PATH"]
        os.environ["FAKE_LOG"] = self.log

    def calls(self):
        with open(self.log) as f:
            return f.read().splitlines()

    def test_skips_when_not_required(self):
        self.assertFalse(ms.sign_and_notarize(self.paths, {}))
        self.assertFalse(os.path.exists(self.log))

    def test_signs_checks_and_notarizes(self):
        self.assertTrue(ms.sign_and_notarize(self.paths, settings_env()))
        calls = self.calls()
        signs = [c for c in calls if c.startswith("codesign --force")]
        self.assertEqual(len(signs), 2)
        for c, name in zip(signs, ("irsync", "fileset")):
            self.assertIn(f"--sign Developer ID Application: Jane Doe ({TEAM})", c)
            self.assertIn("--options runtime --timestamp", c)
            self.assertIn(f"--identifier org.irsync.{name} ", c)
        self.assertEqual(sum(c.startswith("codesign --verify --strict") for c in calls), 2)
        # Both binaries in one zip, then one submission that waits.
        ditto = next(c for c in calls if c.startswith("ditto"))
        self.assertIn("fileset irsync", ditto)
        submit = next(c for c in calls if c.startswith("xcrun notarytool submit"))
        self.assertIn("--key-id ABC123DEFG --issuer 69a6de7e-0000-0000-0000-000000000000", submit)
        self.assertIn("--wait", submit)
        # The order: sign, check, then notarize.
        self.assertLess(calls.index(signs[-1]), calls.index(submit))

    def test_never_logs_the_passwords(self):
        ms.sign_and_notarize(self.paths, settings_env())
        # The fakes see them (they're arguments), but an error must not show them.
        os.environ["FAKE_IMPORT_FAILS"] = "1"
        with self.assertRaises(ms.SigningError) as e:
            ms.sign_and_notarize(self.paths, settings_env())
        self.assertNotIn("hunter2 secret", str(e.exception))
        self.assertIn("***", str(e.exception))

    def test_puts_the_keychains_back_and_deletes_its_own(self):
        os.environ["FAKE_IMPORT_FAILS"] = "1"
        with self.assertRaises(ms.SigningError):
            ms.sign_and_notarize(self.paths, settings_env())
        calls = self.calls()
        self.assertIn('security list-keychains -d user -s '
                      '/Users/runner/Library/Keychains/login.keychain-db', calls)
        self.assertTrue(calls[-1].startswith("security delete-keychain "), calls[-1])

    def test_removes_the_keys_it_wrote(self):
        tmp_before = set(os.listdir(tempfile.gettempdir()))
        ms.sign_and_notarize(self.paths, settings_env())
        left = {n for n in set(os.listdir(tempfile.gettempdir())) - tmp_before
                if n.startswith("irsync-signing-")}
        self.assertEqual(left, set())

    def test_refuses_a_rejected_notarization_with_its_log(self):
        os.environ["FAKE_STATUS"] = "Invalid"
        with self.assertRaises(ms.SigningError) as e:
            ms.sign_and_notarize(self.paths, settings_env())
        self.assertIn("'Invalid', not Accepted", str(e.exception))
        self.assertIn("not signed with a valid Developer ID", str(e.exception))
        self.assertTrue(any(c.startswith("xcrun notarytool log 2efe2717") for c in self.calls()))

    def test_check_refuses_a_bad_signature(self):
        cases = [
            ("FAKE_TEAM", "Z9Z9Z9Z9Z9", "TeamIdentifier"),
            ("FAKE_IDENTIFIER", "irsync", "Identifier"),
            ("FAKE_FLAGS", "0x0(none)", "hardened runtime"),
            ("FAKE_TIME", "Signed Time", "secure timestamp"),
            ("FAKE_AUTHORITY", "Apple Development: Jane Doe (A1B2C3D4E5)", "Developer ID"),
        ]
        for var, value, want in cases:
            with self.subTest(var=var):
                os.environ[var] = value
                try:
                    with self.assertRaisesRegex(ms.SigningError, want):
                        ms.check(self.paths[0], TEAM)
                finally:
                    del os.environ[var]
        ms.check(self.paths[0], TEAM)


if __name__ == "__main__":
    unittest.main()
