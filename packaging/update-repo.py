#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Add the .deb and .rpm files in PACKAGES to the apt and dnf repo in REPO,
keep the newest KEEP versions per architecture and format, and regenerate and
sign the metadata. Safe to run again with the same packages.

Environment: GPG_KEY_ID (required) selects the signing key; GNUPGHOME is
honoured; GPG_PASSPHRASE is optional (otherwise gpg-agent decides).
Needs gpg, rpmsign, apt-ftparchive, createrepo_c and gzip.
"""
import argparse
import glob
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
DEB_ARCHES = ["amd64", "arm64"]
RPM_ARCHES = ["x86_64", "aarch64"]


def version_key(v):
    """Orders versions like `sort -V`: runs of digits as numbers."""
    return [(0, int(part), "") if part.isdigit() else (1, 0, part)
            for part in re.findall(r"\d+|\D+", v)]


def prune(found, keep):
    """Remove all but the newest keep of found, a list of (version, path)."""
    found = sorted(found, key=lambda vp: version_key(vp[0]))
    for _, path in found[:-keep] if len(found) > keep else []:
        os.remove(path)


def positive(text):
    if not text.isdigit() or int(text) == 0:
        raise argparse.ArgumentTypeError("keep must be a positive number")
    return int(text)


def update(repo, pkgs, keep, key, tmp):
    run = lambda *cmd, **kw: subprocess.run(list(cmd), check=True, **kw)

    # gpg options. The passphrase goes through a private file, never the
    # command line.
    gpg_base = ["--batch", "--yes"]
    passphrase = os.environ.get("GPG_PASSPHRASE", "")
    if passphrase:
        pass_file = os.path.join(tmp, "pass")
        fd = os.open(pass_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as f:
            f.write(passphrase)
        gpg_base += ["--pinentry-mode", "loopback", "--passphrase-file", pass_file]
    gpg_opts = gpg_base + ["--local-user", key]

    # rpmsign calls %__gpg; point it at a wrapper that adds our options.
    real_gpg = shutil.which("gpg")
    if real_gpg is None:
        raise OSError("gpg not found")
    wrapper = os.path.join(tmp, "gpg-wrapper")
    with open(wrapper, "w") as f:
        f.write(f'#!/bin/sh\nexec {shlex.join([real_gpg, *gpg_base])} "$@"\n')
    os.chmod(wrapper, 0o700)

    # ---- add packages ----
    debs = sorted(p for a in DEB_ARCHES for p in glob.glob(os.path.join(pkgs, f"irsync_*_{a}.deb")))
    rpms = sorted(p for a in RPM_ARCHES
                  for p in glob.glob(os.path.join(pkgs, f"irsync-*-1.{a}.rpm")))
    if not debs and not rpms:
        print(f"update-repo.sh: no irsync .deb or .rpm packages found in {pkgs}", file=sys.stderr)
        return 1

    # Sign the rpms in a temp dir first, so an unsigned rpm never enters the
    # repo and pruning cannot remove a file we still have to sign.
    rpm_defs = ["--define", f"_gpg_name {key}", "--define", f"__gpg {wrapper}"]
    if os.environ.get("GNUPGHOME"):
        rpm_defs += ["--define", f"_gpg_path {os.environ['GNUPGHOME']}"]
    signing = os.path.join(tmp, "rpms")
    os.mkdir(signing)
    for f in rpms:
        shutil.copyfile(f, os.path.join(signing, os.path.basename(f)))
    signed = sorted(glob.glob(os.path.join(signing, "*.rpm")))
    if signed:
        run("rpmsign", *rpm_defs, "--addsign", *signed)

    pool = os.path.join(repo, "apt", "pool", "main", "i", "irsync")
    os.makedirs(pool, exist_ok=True)
    for f in debs:
        shutil.copyfile(f, os.path.join(pool, os.path.basename(f)))
    for arch in RPM_ARCHES:
        d = os.path.join(repo, "rpm", arch)
        os.makedirs(d, exist_ok=True)
        for f in glob.glob(os.path.join(signing, f"irsync-*-1.{arch}.rpm")):
            shutil.copyfile(f, os.path.join(d, os.path.basename(f)))

    # ---- prune ----
    for arch in DEB_ARCHES:
        suffix = f"_{arch}.deb"
        prune([(os.path.basename(f)[len("irsync_"):-len(suffix)], f)
               for f in glob.glob(os.path.join(pool, f"irsync_*{suffix}"))], keep)
    for arch in RPM_ARCHES:
        suffix = f"-1.{arch}.rpm"
        prune([(os.path.basename(f)[len("irsync-"):-len(suffix)], f)
               for f in glob.glob(os.path.join(repo, "rpm", arch, f"irsync-*{suffix}"))], keep)

    # ---- apt metadata ----
    apt = os.path.join(repo, "apt")
    dist = os.path.join(apt, "dists", "stable")
    for name in ("Release", "InRelease", "Release.gpg"):
        try:
            os.remove(os.path.join(dist, name))
        except FileNotFoundError:
            pass
    for arch in DEB_ARCHES:
        d = os.path.join(dist, "main", f"binary-{arch}")
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, "Packages"), "wb") as f:
            run("apt-ftparchive", "--arch", arch, "packages", "pool/main/i/irsync",
                cwd=apt, stdout=f)
        with open(os.path.join(d, "Packages.gz"), "wb") as f:
            run("gzip", "-9", "-n", "-c", os.path.join(d, "Packages"), stdout=f)
    release = os.path.join(tmp, "Release")
    with open(release, "wb") as f:
        run("apt-ftparchive",
            "-o", "APT::FTPArchive::Release::Origin=irsync",
            "-o", "APT::FTPArchive::Release::Label=irsync",
            "-o", "APT::FTPArchive::Release::Suite=stable",
            "-o", "APT::FTPArchive::Release::Codename=stable",
            "-o", "APT::FTPArchive::Release::Architectures=amd64 arm64",
            "-o", "APT::FTPArchive::Release::Components=main",
            "release", dist, stdout=f)
    shutil.move(release, os.path.join(dist, "Release"))
    run("gpg", *gpg_opts, "--clearsign", "-o", os.path.join(dist, "InRelease"),
        os.path.join(dist, "Release"))
    run("gpg", *gpg_opts, "--armor", "--detach-sign", "-o", os.path.join(dist, "Release.gpg"),
        os.path.join(dist, "Release"))

    # ---- rpm repo metadata (packages are already signed) ----
    for arch in RPM_ARCHES:
        d = os.path.join(repo, "rpm", arch)
        shutil.rmtree(os.path.join(d, "repodata"), ignore_errors=True)
        run("createrepo_c", "--quiet", d)
        repomd = os.path.join(d, "repodata", "repomd.xml")
        run("gpg", *gpg_opts, "--armor", "--detach-sign", "-o", repomd + ".asc", repomd)

    # ---- keys and static files ----
    with open(os.path.join(repo, "irsync.asc"), "wb") as f:
        run("gpg", "--batch", "--armor", "--export", key, stdout=f)
    with open(os.path.join(repo, "irsync.gpg"), "wb") as f:
        run("gpg", "--batch", "--export", key, stdout=f)
    for name in ("index.html", "irsync.repo", "CNAME"):
        shutil.copyfile(os.path.join(HERE, "repo", name), os.path.join(repo, name))
    return 0


def main(argv):
    p = argparse.ArgumentParser(prog="update-repo.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("repo", metavar="REPO")
    p.add_argument("pkgs", metavar="PACKAGES")
    p.add_argument("keep", metavar="KEEP", type=positive)
    a = p.parse_args(argv)
    key = os.environ.get("GPG_KEY_ID")
    if not key:
        print("update-repo.sh: GPG_KEY_ID must be set", file=sys.stderr)
        return 1
    os.makedirs(a.repo, exist_ok=True)
    try:
        with tempfile.TemporaryDirectory() as tmp:
            return update(os.path.abspath(a.repo), os.path.abspath(a.pkgs), a.keep, key, tmp)
    except subprocess.CalledProcessError as e:
        print(f"update-repo.sh: {e.cmd[0]} failed with exit {e.returncode}", file=sys.stderr)
        return 1
    except OSError as e:
        print(f"update-repo.sh: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
