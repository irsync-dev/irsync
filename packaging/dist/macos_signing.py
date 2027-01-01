"""Signs and notarizes the Mac binaries, for build.py (ADR-0048).

Only the Mac builds of a release-* or candidate-* branch (ADR-0075) do this:
release.yml and prerelease-extra.yml set IRSYNC_MACOS_SIGNING=required there, and give the
build the secrets of the macos-signing environment. Everywhere else
(main, pull requests, a developer's machine) IRSYNC_MACOS_SIGNING is empty
and the binaries keep the ad-hoc signature the linker gives them.

Signing uses a keychain of its own, made for this build and deleted after
it, so the runner's keychains are left as they were. Each binary gets the
hardened runtime and a secure timestamp, which notarization needs, and a
fixed identifier (org.irsync.NAME), which macOS ties its privacy grants to.
Notarizing sends both binaries to Apple's notary service in one zip and
waits for the answer; anything but Accepted fails the build. A bare binary
can't be stapled: Gatekeeper looks the ticket up online on first run.

docs/APPLE_DEVELOPER_SETUP.md says how to make the certificate, the API
key and the secrets.
"""
import base64
import binascii
import json
import os
import re
import secrets
import shutil
import subprocess
import tempfile

SECRETS = ("CODESIGN_CERTIFICATE", "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY",
           "NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER")
IDENTITY_RE = re.compile(r"Developer ID Application: .+ \(([A-Z0-9]{10})\)")
IDENTIFIER_PREFIX = "org.irsync."
# How long notarytool waits for Apple's answer. Usually minutes.
NOTARY_TIMEOUT = "1h"


class SigningError(Exception):
    pass


def required(env):
    """Whether this build must sign and notarize; refuses a value it does
    not know, so a typo in a workflow can't turn signing off."""
    mode = env.get("IRSYNC_MACOS_SIGNING", "")
    if mode not in ("", "required"):
        raise SigningError(f"IRSYNC_MACOS_SIGNING is {mode!r}; it may only be empty or 'required'")
    return mode == "required"


def settings(env):
    """The six secrets, checked. GitHub gives a secret that is not set as an
    empty string, so empty counts as missing."""
    missing = [name for name in SECRETS if not env.get(name, "").strip()]
    if missing:
        raise SigningError("signing is required, but these are not set: " + ", ".join(missing)
                           + " (the macos-signing environment; docs/APPLE_DEVELOPER_SETUP.md)")
    s = {name: env[name].strip() for name in SECRETS}
    # The password may have spaces at its ends; take it as it is.
    s["CODESIGN_CERTIFICATE_PASSWORD"] = env["CODESIGN_CERTIFICATE_PASSWORD"]
    m = IDENTITY_RE.fullmatch(s["CODESIGN_IDENTITY"])
    if not m:
        raise SigningError("CODESIGN_IDENTITY must look like "
                           "'Developer ID Application: NAME (TEAMID)', with a 10-character team")
    s["team"] = m.group(1)
    return s


def notary_key(value):
    """The .p8 key as PEM text. The secret may hold the file as it is, or
    base64 of it (docs/APPLE_DEVELOPER_SETUP.md allows both)."""
    if "-----BEGIN PRIVATE KEY-----" in value:
        return value.strip() + "\n"
    try:
        text = base64.b64decode("".join(value.split()), validate=True).decode("ascii")
    except (binascii.Error, UnicodeDecodeError):
        text = ""
    if "-----BEGIN PRIVATE KEY-----" not in text:
        raise SigningError("NOTARY_KEY is neither a .p8 key (-----BEGIN PRIVATE KEY-----) "
                           "nor base64 of one")
    return text.strip() + "\n"


def certificate(value):
    try:
        return base64.b64decode("".join(value.split()), validate=True)
    except binascii.Error:
        raise SigningError("CODESIGN_CERTIFICATE is not base64 (base64 -i DeveloperID.p12)") from None


def _run(cmd, secret=(), **kw):
    """Runs cmd and fails with its output. Arguments in secret are never
    shown."""
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if r.returncode:
        shown = " ".join("***" if a in secret else a for a in cmd)
        out = (r.stdout + r.stderr).strip()
        for a in secret:
            out = out.replace(a, "***")
        raise SigningError(f"{shown} failed (exit {r.returncode}): {out}")
    return r.stdout + r.stderr


def _keychains():
    out = _run(["security", "list-keychains", "-d", "user"])
    return [line.strip().strip('"') for line in out.splitlines() if line.strip()]


def sign(paths, s, tmp):
    """Signs each binary with a keychain made in tmp, then checks it."""
    keychain = os.path.join(tmp, "irsync-signing.keychain-db")
    password = secrets.token_hex(24)
    p12 = os.path.join(tmp, "DeveloperID.p12")
    fd = os.open(p12, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(certificate(s["CODESIGN_CERTIFICATE"]))
    cert_password = s["CODESIGN_CERTIFICATE_PASSWORD"]
    hide = (password, cert_password)

    _run(["security", "create-keychain", "-p", password, keychain], hide)
    before = _keychains()
    try:
        _run(["security", "set-keychain-settings", "-lut", "21600", keychain])
        _run(["security", "unlock-keychain", "-p", password, keychain], hide)
        _run(["security", "import", p12, "-k", keychain, "-P", cert_password,
              "-f", "pkcs12", "-T", "/usr/bin/codesign"], hide)
        os.remove(p12)
        _run(["security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:",
              "-s", "-k", password, keychain], hide)
        # On the search list too, so codesign finds the chain up to Apple's root.
        _run(["security", "list-keychains", "-d", "user", "-s", keychain, *before])
        for path in paths:
            name = os.path.basename(path)
            _run(["codesign", "--force", "--sign", s["CODESIGN_IDENTITY"], "--keychain", keychain,
                  "--options", "runtime", "--timestamp",
                  "--identifier", IDENTIFIER_PREFIX + name, path])
    finally:
        try:
            _run(["security", "list-keychains", "-d", "user", "-s", *before])
        finally:
            _run(["security", "delete-keychain", keychain])
    for path in paths:
        check(path, s["team"])


def check(path, team):
    """Fails unless path is signed for notarization by team: a valid
    signature, the hardened runtime, a secure timestamp and our identifier."""
    _run(["codesign", "--verify", "--strict", "--verbose=2", path])
    info = _run(["codesign", "--display", "--verbose=4", path])
    name = os.path.basename(path)
    want = {
        "Identifier": IDENTIFIER_PREFIX + name,
        "TeamIdentifier": team,
    }
    fields = dict(line.split("=", 1) for line in info.splitlines() if "=" in line)
    for key, value in want.items():
        if fields.get(key) != value:
            raise SigningError(f"{name}: {key} is {fields.get(key)!r}, not {value!r}")
    # "CodeDirectory v=20500 size=... flags=0x10000(runtime) hashes=..."
    if "(runtime)" not in fields.get("CodeDirectory v", ""):
        raise SigningError(f"{name}: no hardened runtime")
    if "Timestamp=" not in info:
        raise SigningError(f"{name}: no secure timestamp")
    if "Authority=Developer ID Application: " not in info:
        raise SigningError(f"{name}: not signed with a Developer ID Application certificate")


def notarize(paths, s, tmp):
    """Sends the binaries to Apple's notary service and waits for Accepted."""
    key = os.path.join(tmp, f"AuthKey_{s['NOTARY_KEY_ID']}.p8")
    fd = os.open(key, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(notary_key(s["NOTARY_KEY"]))
    auth = ["--key", key, "--key-id", s["NOTARY_KEY_ID"], "--issuer", s["NOTARY_ISSUER"]]

    folder = os.path.join(tmp, "notarize")
    os.mkdir(folder)
    for path in paths:
        shutil.copy2(path, os.path.join(folder, os.path.basename(path)))
    archive = os.path.join(tmp, "irsync-notarize.zip")
    _run(["ditto", "-c", "-k", folder, archive])

    out = _run(["xcrun", "notarytool", "submit", archive, *auth, "--wait",
                "--timeout", NOTARY_TIMEOUT, "--output-format", "json"])
    try:
        result = json.loads(out[out.index("{"):out.rindex("}") + 1])
    except ValueError:
        raise SigningError(f"notarytool gave no result: {out.strip()}") from None
    status, ident = result.get("status"), result.get("id", "")
    print(f"build.sh: notarization {ident}: {status}")
    if status != "Accepted":
        log = ""
        if ident:
            try:
                log = _run(["xcrun", "notarytool", "log", ident, *auth])
            except SigningError as e:
                log = str(e)
        raise SigningError(f"notarization {ident or '(no id)'} ended {status!r}, not Accepted"
                           + (f"\n{log.strip()}" if log else ""))


def sign_and_notarize(paths, env):
    """Does the whole job when IRSYNC_MACOS_SIGNING=required; says so and
    returns False when it is not."""
    if not required(env):
        print("build.sh: IRSYNC_MACOS_SIGNING is not set: the Mac binaries keep their "
              "ad-hoc signature (ADR-0048)")
        return False
    s = settings(env)
    with tempfile.TemporaryDirectory(prefix="irsync-signing-") as tmp:
        sign(paths, s, tmp)
        notarize(paths, s, tmp)
    print(f"build.sh: signed and notarized {', '.join(os.path.basename(p) for p in paths)} "
          f"for team {s['team']}")
    return True
