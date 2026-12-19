#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Write the winget manifests for release TAG into OUT_DIR, one folder per
package: OUT_DIR/<PackageIdentifier>/<version>/, holding the version,
installer and en-US locale manifests. publish-winget.yml sends them to
microsoft/winget-pkgs with komac; the same output, sent by hand, made each
package's first version.

Three packages, one per channel, like install.sh's --beta and --alpha:

  irsync.irsync         stable releases
  irsync.irsync.beta    the newest beta or stable release
  irsync.irsync.alpha   the newest release of any kind

So a stable tag updates all three, a beta tag the last two, an alpha tag the
last one.

Each package installs the release's Windows zip (x64 and arm64) as a portable
package: winget unpacks it and puts the commands irsync and fileset on the
PATH. The zips also carry the offline book, with the man pages inside it,
in doc/book/ (ADR-0051), and `irsync man` shows the manual. The locale
manifest links to the online book of the release's channel on irsync.org.

The checksums come from the release's irsync-<target>.zip.sha256 files,
downloaded with gh (GH_REPO picks the repo), or read from DIR with --from.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
DIST_TOML = os.path.join(HERE, "..", "dist", "dist.toml")
REPO = "irsync-dev/irsync"
TAG_RE = re.compile(r"v([0-9]+\.[0-9]+\.[0-9]+)(-(alpha|beta)\.[0-9]+)?")
MANIFEST_VERSION = "1.10.0"
# winget's architecture name for each Windows target.
TARGETS = [("x64", "x86_64-pc-windows-msvc"), ("arm64", "aarch64-pc-windows-msvc")]
# Windows 10 version 1809: irsync replaces and deletes files in ways that
# version brought in (book/src/reference/limitations.md).
MINIMUM_OS = "10.0.17763.0"
# Package identifier and name per channel, newest-first order of channels.
PACKAGES = {
    "stable": ("irsync.irsync", "irsync"),
    "beta": ("irsync.irsync.beta", "irsync (beta)"),
    "alpha": ("irsync.irsync.alpha", "irsync (alpha)"),
}
# The channels a release of each kind goes to.
CHANNELS = {"stable": ["stable", "beta", "alpha"], "beta": ["beta", "alpha"],
            "alpha": ["alpha"]}


class Failure(Exception):
    pass


def channel_of(tag):
    m = TAG_RE.fullmatch(tag)
    if not m:
        raise Failure(f"{tag} is not a release tag such as v1.2.3 or v1.2.3-beta.4")
    return m.group(3) or "stable"


def checksums(tag, from_dir):
    """Architecture -> upper-case SHA-256 of the release's zip for it."""
    def read(d):
        out = {}
        for arch, target in TARGETS:
            name = f"irsync-{target}.zip"
            path = os.path.join(d, name + ".sha256")
            if not os.path.exists(path):
                raise Failure(f"{tag} has no {name}: Windows zips start with v0.1.0-beta.8")
            with open(path, encoding="utf-8") as f:
                fields = f.read().split()
            if len(fields) != 2 or fields[1].lstrip("*") != name \
                    or not re.fullmatch(r"[0-9a-fA-F]{64}", fields[0]):
                raise Failure(f"{name}.sha256 of {tag} is not one checksum line for {name}")
            out[arch] = fields[0].upper()
        return out

    if from_dir:
        return read(from_dir)
    with tempfile.TemporaryDirectory() as d:
        cmd = ["gh", "release", "download", tag, "--dir", d]
        for _, target in TARGETS:
            cmd += ["--pattern", f"irsync-{target}.zip.sha256"]
        r = subprocess.run(cmd, capture_output=True, text=True)
        if r.returncode != 0 and "no assets match" in r.stderr + r.stdout:
            raise Failure(f"{tag} has no Windows zips: they start with v0.1.0-beta.8")
        if r.returncode != 0:
            raise Failure(f"could not download the Windows checksums of {tag}: "
                          f"{(r.stderr or r.stdout).strip()}")
        return read(d)


def q(value):
    """A YAML scalar: plain where that is safe, else a JSON (YAML
    double-quoted) string."""
    if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ._/()+-]*", value) and not value.endswith(" ") \
            and value.lower() not in ("yes", "no", "true", "false", "null", "on", "off"):
        try:
            float(value)
        except ValueError:
            return value
    return json.dumps(value)


def header(kind):
    return f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{MANIFEST_VERSION}.schema.json\n\n"


def footer(kind):
    return f"ManifestType: {kind}\nManifestVersion: {MANIFEST_VERSION}\n"


def manifests(tag, sums, description):
    """[(path relative to OUT_DIR, text)] for every package TAG goes to."""
    version = tag[1:]
    channel = channel_of(tag)
    files = []
    for ch in CHANNELS[channel]:
        ident, name = PACKAGES[ch]
        top = f"PackageIdentifier: {q(ident)}\nPackageVersion: {q(version)}\n"
        version_yaml = (header("version") + top + "DefaultLocale: en-US\n"
                        + footer("version"))
        installers = "".join(
            f"- Architecture: {arch}\n"
            f"  InstallerUrl: https://github.com/{REPO}/releases/download/{tag}/irsync-{target}.zip\n"
            f"  InstallerSha256: {sums[arch]}\n"
            for arch, target in TARGETS)
        installer_yaml = (
            header("installer") + top
            + f"MinimumOSVersion: {MINIMUM_OS}\n"
            "InstallerType: zip\n"
            "NestedInstallerType: portable\n"
            "NestedInstallerFiles:\n"
            "- RelativeFilePath: irsync.exe\n"
            "  PortableCommandAlias: irsync\n"
            "- RelativeFilePath: fileset.exe\n"
            "  PortableCommandAlias: fileset\n"
            "Installers:\n" + installers + footer("installer"))
        # A moniker must be unique in winget-pkgs: only the stable package
        # takes the short name.
        moniker = "Moniker: irsync\n" if ch == "stable" else ""
        locale_yaml = (
            header("defaultLocale") + top
            + "PackageLocale: en-US\n"
            "Publisher: irsync\n"
            "PublisherUrl: https://irsync.org/\n"
            f"PublisherSupportUrl: https://github.com/{REPO}/issues\n"
            f"PackageName: {q(name)}\n"
            "PackageUrl: https://irsync.org/\n"
            "License: MIT\n"
            f"LicenseUrl: https://github.com/{REPO}/blob/{tag}/LICENSE\n"
            f"ShortDescription: {q(description)}\n"
            + moniker
            + "Tags:\n- backup\n- file-transfer\n- rsync\n- sync\n"
            f"ReleaseNotesUrl: https://github.com/{REPO}/releases/tag/{tag}\n"
            "Documentations:\n"
            "- DocumentLabel: Manual\n"
            f"  DocumentUrl: https://irsync.org/{channel}/\n"
            + footer("defaultLocale"))
        d = os.path.join(ident, version)
        files += [(os.path.join(d, f"{ident}.yaml"), version_yaml),
                  (os.path.join(d, f"{ident}.installer.yaml"), installer_yaml),
                  (os.path.join(d, f"{ident}.locale.en-US.yaml"), locale_yaml)]
    return files


def main():
    p = argparse.ArgumentParser(
        prog="winget-manifests.sh", description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("tag", metavar="TAG", help="the release tag, for example v1.2.3")
    p.add_argument("out_dir", metavar="OUT_DIR", help="where to write; must not exist yet")
    p.add_argument("--from", dest="from_dir", metavar="DIR",
                   help="read the .zip.sha256 files from DIR instead of the release")
    a = p.parse_args()
    try:
        channel_of(a.tag)
        if os.path.exists(a.out_dir):
            raise Failure(f"{a.out_dir} already exists")
        with open(DIST_TOML, "rb") as f:
            description = tomllib.load(f)["package"]["description"]
        files = manifests(a.tag, checksums(a.tag, a.from_dir), description)
    except Failure as e:
        print(f"winget-manifests: {e}", file=sys.stderr)
        return 1
    for rel, text in files:
        path = os.path.join(a.out_dir, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
