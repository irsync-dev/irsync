#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Turn the x86_64 Linux release archive into two Synology packages, one for
DSM 7 and one for DSM 6, from the same files (ADR-0079-synology-packages).

ARCHIVES holds irsync-x86_64-unknown-linux-musl.tar.xz. VERSION is the
release's version, X.Y.Z or X.Y.Z-beta.N. OUT gets
irsync-VERSION-dsm7-x86_64.spk and irsync-VERSION-dsm6-x86_64.spk.

The package runs irsync serve --setup as its own user, never root. The files
both packages share are in packaging/synology/; the icons there were made
once from site/favicon.svg. The same input gives the same bytes.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
import re
import sys
import tarfile

HERE = os.path.dirname(os.path.abspath(__file__))
SHARED = os.path.join(HERE, "synology")
ARCHIVE = "irsync-x86_64-unknown-linux-musl.tar.xz"
NAME = "irsync"
SCRIPTS = ["preinst", "postinst", "preuninst", "postuninst", "preupgrade", "postupgrade",
           "start-stop-status"]
ICON_SIZES = [16, 24, 32, 48, 64, 72, 256]
# The x86_64 platforms of each DSM, as SynoCommunity's spksrc names them.
# The generic x86_64 covers models whose platform is not listed; DSM 6 also
# takes the generic x86 (a DS1511+ says x86).
ARCH = {
    7: "apollolake avoton braswell broadwell broadwellnk broadwellnkv2 broadwellntbap bromolow "
       "cedarview denverton epyc7002 epyc7003 epyc7003ntb geminilake geminilakenk grantley "
       "icelaked kvmx64 purley r1000 r1000nk v1000 v1000nk x86_64",
    6: "apollolake avoton braswell broadwell broadwellnk broadwellntbap bromolow cedarview "
       "denverton dockerx64 geminilake grantley purley kvmx64 v1000 x86 x86_64",
}
# The oldest DSM of each: 7.0 GM, and 6.2 GM.
OS_MIN_VER = {7: "7.0-40000", 6: "6.2-23739"}
# The package icon: DSM 7 shows 64 pixels, DSM 6 72.
ICON = {7: 64, 6: 72}
# A stable release's build number in the package version: above any beta's.
STABLE_BUILD = 1000


def fail(msg):
    print(f"build-spk.sh: {msg}", file=sys.stderr)
    sys.exit(1)


def package_version(version):
    """DSM orders X.Y.Z-B by the build number B, so a beta N of X.Y.Z is
    X.Y.Z-N and the release X.Y.Z-1000: betas before their release."""
    m = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-beta\.(\d+))?", version)
    if m is None:
        fail(f"version {version}: want X.Y.Z or X.Y.Z-beta.N (alphas get no package)")
    if m.group(2) is None:
        return f"{m.group(1)}-{STABLE_BUILD}"
    beta = int(m.group(2))
    if not 0 < beta < STABLE_BUILD:
        fail(f"version {version}: the beta number must be from 1 to {STABLE_BUILD - 1}")
    return f"{m.group(1)}-{beta}"


def read_archive(path):
    """irsync, fileset and LICENSE from the archive, and irsync's time, which
    every file in the packages gets."""
    if not os.path.isfile(path):
        fail(f"missing {path}")
    found = {}
    with tarfile.open(path) as tar:
        for m in tar.getmembers():
            base = os.path.basename(m.name)
            if m.isfile() and base in ("irsync", "fileset", "LICENSE"):
                found[base] = (tar.extractfile(m).read(), m.mtime)
    for need in ("irsync", "fileset", "LICENSE"):
        if need not in found:
            fail(f"{path}: {need} not found")
    return {k: v[0] for k, v in found.items()}, found["irsync"][1]


def read(*parts):
    with open(os.path.join(SHARED, *parts), "rb") as f:
        return f.read()


class Tar:
    """A tar archive in memory with fixed owners, modes and times."""

    def __init__(self, mtime):
        self.buf = io.BytesIO()
        self.tar = tarfile.open(fileobj=self.buf, mode="w", format=tarfile.USTAR_FORMAT)
        self.mtime = mtime

    def _info(self, name, mode):
        ti = tarfile.TarInfo(name)
        ti.mode, ti.mtime = mode, self.mtime
        ti.uid = ti.gid = 0
        ti.uname = ti.gname = "root"
        return ti

    def dir(self, name):
        ti = self._info(name, 0o755)
        ti.type = tarfile.DIRTYPE
        self.tar.addfile(ti)

    def file(self, name, data, mode=0o644):
        ti = self._info(name, mode)
        ti.size = len(data)
        self.tar.addfile(ti, io.BytesIO(data))

    def bytes(self):
        self.tar.close()
        return self.buf.getvalue()


def package_tgz(files, mtime):
    t = Tar(mtime)
    t.dir("app")
    t.file("app/config", read("app", "config"))
    t.dir("app/images")
    for size in ICON_SIZES:
        t.file(f"app/images/{NAME}-{size}.png", read("icons", f"{NAME}-{size}.png"))
    t.file(f"app/{NAME}.sc", read("app", f"{NAME}.sc"))
    t.dir("bin")
    t.file("bin/fileset", files["fileset"], 0o755)
    t.file("bin/irsync", files["irsync"], 0o755)
    t.file("LICENSE", files["LICENSE"])
    # gzip -n: no name, no time.
    return gzip.compress(t.bytes(), compresslevel=9, mtime=0)


def info(dsm, version, pkg):
    fields = [
        ("package", NAME),
        ("version", package_version(version)),
        ("displayname", NAME),
        ("description", "irsync copies a directory tree from one machine to another and keeps "
                        "the copy up to date. This package runs the irsync daemon and its web "
                        f"admin panel. Release {version}."),
        ("maintainer", NAME),
        ("maintainer_url", "https://irsync.org"),
        ("support_url", "https://irsync.org/book/"),
        ("arch", ARCH[dsm]),
        ("os_min_ver", OS_MIN_VER[dsm]),
        # DSM's main menu and Package Center's Open button lead to the panel.
        ("dsmuidir", "app"),
        ("dsmappname", "org.irsync.panel"),
        ("adminprotocol", "https"),
        ("adminport", "8733"),
        ("adminurl", "/"),
        ("checksum", hashlib.md5(pkg).hexdigest()),
    ]
    for key, value in fields:
        assert '"' not in value and "\n" not in value, key
    return "".join(f'{k}="{v}"\n' for k, v in fields).encode()


def privilege(dsm):
    p = {"defaults": {"run-as": "package"}, "username": NAME}
    if dsm == 6:
        # DSM 6 has no data folder that outlives an upgrade: these scripts
        # keep it, and need root for it. start-stop-status stays the user's.
        p["ctrl-script"] = [{"action": s, "run-as": "root"} for s in SCRIPTS
                            if s != "start-stop-status"]
    return (json.dumps(p, indent=2) + "\n").encode()


def resource():
    # The panel's port, so DSM's firewall offers to open it.
    return (json.dumps({"port-config": {"protocol-file": f"app/{NAME}.sc"}}, indent=2)
            + "\n").encode()


def spk(dsm, version, pkg, mtime):
    t = Tar(mtime)
    t.file("INFO", info(dsm, version, pkg))
    t.file("PACKAGE_ICON.PNG", read("icons", f"{NAME}-{ICON[dsm]}.png"))
    t.file("PACKAGE_ICON_256.PNG", read("icons", f"{NAME}-256.png"))
    t.dir("conf")
    t.file("conf/privilege", privilege(dsm))
    t.file("conf/resource", resource())
    t.file("package.tgz", pkg)
    t.dir("scripts")
    for s in sorted(SCRIPTS):
        t.file(f"scripts/{s}", read("scripts", s), 0o755)
    return t.bytes()


def main(argv):
    p = argparse.ArgumentParser(prog="build-spk.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("archives", metavar="ARCHIVES")
    p.add_argument("version", metavar="VERSION")
    p.add_argument("out", metavar="OUT")
    a = p.parse_args(argv)
    package_version(a.version)
    files, mtime = read_archive(os.path.join(a.archives, ARCHIVE))
    pkg = package_tgz(files, mtime)
    os.makedirs(a.out, exist_ok=True)
    for dsm in (7, 6):
        path = os.path.join(a.out, f"{NAME}-{a.version}-dsm{dsm}-x86_64.spk")
        with open(path, "wb") as f:
            f.write(spk(dsm, a.version, pkg, mtime))
        print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
