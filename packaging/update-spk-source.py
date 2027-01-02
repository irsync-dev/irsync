#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Add the Synology packages in SPKS to the packages repo in REPO, keep the
newest KEEP versions per channel and DSM, and write the package sources
that Package Center reads (ADR-0079-synology-packages). Safe to run again
with the same packages.

SPKS holds irsync-VERSION-dsm7-x86_64.spk and irsync-VERSION-dsm6-x86_64.spk
from build-spk.sh, for stable and beta versions; alphas get none.

Channels, as in update-repo.sh, each serving the releases above it too:
stable in synology/ (a stable version only), beta in synology/beta/ (stable
and beta versions). Each has dsm7.json and dsm6.json, listing only the newest
package of its DSM, as https://dist.irsync.org/synology/dsm7.json and so on.
Every run writes all four, so a channel with no package yet is an empty but
valid source.

--base-url points the addresses in the sources elsewhere, to try a copy of
the repo on a NAS before a release: serve it from another machine.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import sys
import tarfile

BASE = "https://dist.irsync.org"
CHANNELS = ["stable", "beta"]
DSMS = [7, 6]
VERSION_RE = re.compile(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta)\.(\d+))?")
SPK_RE = re.compile(r"irsync-(.+)-dsm([67])-x86_64\.spk")
# The icons Package Center shows next to the package: DSM 7's is 64 pixels,
# DSM 6's 72. Taken from the packages, kept beside the channels.
ICONS = {7: "irsync-64.png", 6: "irsync-72.png"}
ICON_256 = "irsync-256.png"


class Refused(Exception):
    pass


def version_key(v):
    """Orders release versions: X.Y.Z-beta.N < X.Y.Z, as update-repo.py."""
    m = VERSION_RE.fullmatch(v)
    rank = {"alpha": 0, "beta": 1, None: 2}[m[4]]
    return (int(m[1]), int(m[2]), int(m[3]), rank, int(m[5] or 0))


def channels_of(v):
    pre = VERSION_RE.fullmatch(v)[4]
    return CHANNELS[CHANNELS.index(pre or "stable"):]


def folder(repo, channel):
    return os.path.join(repo, "synology", *([] if channel == "stable" else [channel]))


def url(base, repo, path):
    return f"{base}/{os.path.relpath(path, repo).replace(os.sep, '/')}"


def name(version, dsm):
    return f"irsync-{version}-dsm{dsm}-x86_64.spk"


def found_in(d):
    """The .spk files of d by version: {version: {dsm: path}}."""
    out = {}
    for n in sorted(os.listdir(d)):
        m = SPK_RE.fullmatch(n)
        if m and os.path.isfile(os.path.join(d, n)):
            out.setdefault(m[1], {})[int(m[2])] = os.path.join(d, n)
    return out


def read_spk(path):
    """The INFO fields and the icons of a package."""
    with tarfile.open(path) as tar:
        info = tar.extractfile("INFO").read().decode()
        icon = tar.extractfile("PACKAGE_ICON.PNG").read()
        icon_256 = tar.extractfile("PACKAGE_ICON_256.PNG").read()
    fields = {}
    for line in info.splitlines():
        key, _, value = line.partition("=")
        fields[key] = value.strip('"')
    return fields, icon, icon_256


def entry(base, repo, path, dsm):
    fields, _, _ = read_spk(path)
    with open(path, "rb") as f:
        data = f.read()
    icons = os.path.join(repo, "synology")
    return {
        "package": fields["package"],
        "version": fields["version"],
        "dname": fields["displayname"],
        "desc": fields["description"],
        "link": url(base, repo, path),
        "md5": hashlib.md5(data).hexdigest(),
        "size": len(data),
        "thumbnail": [url(base, repo, os.path.join(icons, ICONS[dsm])),
                      url(base, repo, os.path.join(icons, ICON_256))],
        "snapshot": [],
        "qinst": True,
        "qupgrade": True,
        "qstart": True,
        "start": True,
        "deppkgs": None,
        "conflictpkgs": None,
        "maintainer": fields["maintainer"],
        "maintainer_url": fields["maintainer_url"],
        "distributor": "irsync",
        "distributor_url": "https://irsync.org",
        "support_url": fields["support_url"],
        "changelog": "",
        "thirdparty": True,
        "beta": False,
    }


def write(path, data):
    """Writes data unless the file holds it already."""
    try:
        with open(path, "rb") as f:
            if f.read() == data:
                return
    except FileNotFoundError:
        pass
    with open(path, "wb") as f:
        f.write(data)


def update(repo, spks, keep, base=BASE):
    new = found_in(spks)
    if not new:
        raise Refused(f"no irsync .spk packages found in {spks}")
    for version, by_dsm in new.items():
        m = VERSION_RE.fullmatch(version)
        if m is None or m[4] == "alpha":
            raise Refused(f"{name(version, next(iter(by_dsm)))}: want a stable or beta "
                          "version (X.Y.Z or X.Y.Z-beta.N)")
        for dsm in DSMS:
            if dsm not in by_dsm:
                raise Refused(f"missing {os.path.join(spks, name(version, dsm))}")

    for channel in CHANNELS:
        d = folder(repo, channel)
        os.makedirs(d, exist_ok=True)
        for version, by_dsm in new.items():
            if channel in channels_of(version):
                for dsm, path in by_dsm.items():
                    dest = os.path.join(d, name(version, dsm))
                    with open(path, "rb") as f:
                        write(dest, f.read())
        have = found_in(d)
        kept = sorted(have, key=version_key)[-keep:]
        for version, by_dsm in have.items():
            if version not in kept:
                for path in by_dsm.values():
                    os.remove(path)
        for dsm in DSMS:
            packages = []
            with_dsm = [v for v in kept if dsm in have[v]]
            if with_dsm:
                packages.append(entry(base, repo, have[with_dsm[-1]][dsm], dsm))
            source = {"packages": packages}
            if dsm == 6:
                source["keyrings"] = []
            write(os.path.join(d, f"dsm{dsm}.json"),
                  (json.dumps(source, indent=2) + "\n").encode())

    # Both channels share the icons: those of the newest version in the repo,
    # not of the newest in SPKS, which may be older. Beta has every version.
    icons = folder(repo, "stable")
    have = found_in(folder(repo, "beta"))
    for dsm in DSMS:
        newest = max((v for v in have if dsm in have[v]), key=version_key)
        _, icon, icon_256 = read_spk(have[newest][dsm])
        write(os.path.join(icons, ICONS[dsm]), icon)
        write(os.path.join(icons, ICON_256), icon_256)


def positive(text):
    if not text.isdigit() or int(text) == 0:
        raise argparse.ArgumentTypeError("keep must be a positive number")
    return int(text)


def main(argv):
    p = argparse.ArgumentParser(prog="update-spk-source.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base-url", default=BASE,
                   help=f"where the repo is served (default: {BASE})")
    p.add_argument("repo", metavar="REPO")
    p.add_argument("spks", metavar="SPKS")
    p.add_argument("keep", metavar="KEEP", type=positive)
    a = p.parse_args(argv)
    try:
        update(os.path.abspath(a.repo), os.path.abspath(a.spks), a.keep, a.base_url.rstrip("/"))
    except (Refused, OSError, KeyError, tarfile.TarError) as e:
        print(f"update-spk-source.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
