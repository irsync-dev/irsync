#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Builds and checks the container image of a release (ADR-0055).
publish-container.yml runs it; it works the same on your own computer, with
docker and its buildx plugin.

  image.sh context ARCHIVES OUT
      Lays out the build context in OUT, which must not exist: the files
      of the two Linux tarballs in ARCHIVES (irsync-x86_64-unknown-linux-musl
      and irsync-aarch64-unknown-linux-musl, .tar.xz each with its .sha256),
      as OUT/amd64 and OUT/arm64, the empty folders the image mounts
      (OUT/volumes and OUT/shared) and the Dockerfile. Each tarball must match its .sha256.

  image.sh build CONTEXT VERSION REVISION EPOCH (--push IMAGE | --load NAME)
          [--builder NAME]
      Builds the image from CONTEXT. VERSION is the release without the v,
      REVISION its commit, EPOCH the commit's time in seconds, which every
      file and the image's creation date take, so the same files build the
      same image. --push builds both platforms and pushes them to IMAGE
      (such as ghcr.io/irsync-dev/irsync) under their digest only, with no
      tag, and prints the digest of the index. --load builds linux/amd64
      only and loads it into docker as NAME.

  image.sh smoke REF VERSION
      Checks the image REF: it runs as uid 65532, prints VERSION, and
      started with no command on fresh volumes, sets up and runs the daemon
      and the panel: the daemon must print its endpoint id and the
      panel its one-time setup code, and the image's health check must
      find both well. Run as another user, it must reach a
      folder mounted under /data. Removes what it made.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
# Docker's name for each platform, and the Rust target built for it.
ARCHES = {"amd64": "x86_64-unknown-linux-musl", "arm64": "aarch64-unknown-linux-musl"}
# What each platform's folder takes from its tarball.
FILES = ["irsync", "fileset", "LICENSE"]
# The folders the image mounts (book/src/how-to/run-in-a-container.md), owned
# by the image's user, by the folder of the context that holds them: the
# Dockerfile gives each its own mode.
VOLUMES = {"volumes": ["config", "state"], "shared": ["data"]}
UID = "65532"
# Another user the smoke check runs the image as: TrueNAS's user for apps.
OTHER_USER = "568:568"
# What a fresh container without a command must print (`irsync serve` marks
# each child's lines): the daemon's id, and the panel's setup code.
SMOKE_LINES = ["daemon: endpoint id:", "panel:   one-time code:"]
TITLE = "irsync"
DESCRIPTION = ("rsync-style file sync that survives network drops and needs no open ports. "
               "Runs the irsync daemon.")
LABELS = {
    "org.opencontainers.image.title": TITLE,
    "org.opencontainers.image.description": DESCRIPTION,
    "org.opencontainers.image.url": "https://irsync.org",
    "org.opencontainers.image.documentation": "https://irsync.org/book/how-to/run-in-a-container.html",
    "org.opencontainers.image.source": "https://github.com/irsync-dev/irsync",
    "org.opencontainers.image.vendor": "irsync",
    "org.opencontainers.image.licenses": "MIT",
}


def die(msg):
    print(f"image.sh: {msg}", file=sys.stderr)
    sys.exit(1)


USAGE = ("usage: image.sh context ARCHIVES OUT\n"
         "       image.sh build CONTEXT VERSION REVISION EPOCH (--push IMAGE | --load NAME) "
         "[--builder NAME]\n"
         "       image.sh smoke REF VERSION")


def usage():
    print(USAGE, file=sys.stderr)
    sys.exit(2)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def context(archives, out):
    if os.path.exists(out):
        die(f"{out} exists; give a new folder")
    # Check every tarball before writing anything.
    for target in ARCHES.values():
        tarball = os.path.join(archives, f"irsync-{target}.tar.xz")
        for path in (tarball, tarball + ".sha256"):
            if not os.path.isfile(path):
                die(f"{path} not found")
        with open(tarball + ".sha256") as f:
            want = (f.read().split() or [""])[0].lower()
        if sha256(tarball) != want:
            die(f"{tarball} does not match its .sha256")
    os.makedirs(out)
    for arch, target in ARCHES.items():
        dest = os.path.join(out, arch)
        os.mkdir(dest)
        with tarfile.open(os.path.join(archives, f"irsync-{target}.tar.xz")) as tar:
            for name in FILES:
                member = f"irsync-{target}/{name}"
                try:
                    info = tar.getmember(member)
                except KeyError:
                    die(f"irsync-{target}.tar.xz has no {member}")
                if not info.isfile():
                    die(f"{member} in irsync-{target}.tar.xz is not a plain file")
                with tar.extractfile(info) as src, open(os.path.join(dest, name), "wb") as dst:
                    shutil.copyfileobj(src, dst)
    for folder, names in VOLUMES.items():
        for name in names:
            os.makedirs(os.path.join(out, folder, name))
    shutil.copy(os.path.join(HERE, "Dockerfile"), os.path.join(out, "Dockerfile"))
    print(f"context in {out}")


def build_command(ctx, version, revision, epoch, push=None, load=None, builder=None):
    """The docker buildx command for build(), as a list."""
    created = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(epoch)))
    labels = dict(LABELS, **{
        "org.opencontainers.image.version": version,
        "org.opencontainers.image.revision": revision,
        "org.opencontainers.image.created": created,
    })
    cmd = ["docker", "buildx", "build"]
    if builder:
        cmd += ["--builder", builder]
    # Our own provenance (actions/attest) and signature (cosign) go on the
    # index instead of BuildKit's: its attestations appear as an extra
    # "unknown/unknown" platform that some NAS app stores show.
    cmd += ["--provenance=false", "--sbom=false", "--pull"]
    for key, value in labels.items():
        cmd += ["--label", f"{key}={value}"]
    if push:
        for key, value in labels.items():
            cmd += ["--annotation", f"index,manifest:{key}={value}"]
        cmd += ["--platform", ",".join(f"linux/{a}" for a in ARCHES),
                "--output", f"type=image,name={push},push-by-digest=true,name-canonical=true,"
                            "push=true,rewrite-timestamp=true"]
    else:
        cmd += ["--platform", "linux/amd64",
                "--output", f"type=docker,name={load},rewrite-timestamp=true"]
    return cmd


def build(argv):
    if len(argv) < 6:
        usage()
    ctx, version, revision, epoch, *opts = argv
    if not epoch.isdigit():
        die(f"EPOCH must be seconds since 1970, not {epoch!r}")
    push = load = builder = None
    while opts:
        if len(opts) < 2:
            usage()
        flag, value, *opts = opts
        if flag == "--push":
            push = value
        elif flag == "--load":
            load = value
        elif flag == "--builder":
            builder = value
        else:
            usage()
    if (push is None) == (load is None):
        usage()
    with tempfile.TemporaryDirectory() as tmp:
        meta = os.path.join(tmp, "metadata.json")
        cmd = build_command(ctx, version, revision, epoch, push, load, builder)
        cmd += ["--metadata-file", meta, ctx]
        env = dict(os.environ, SOURCE_DATE_EPOCH=epoch)
        r = subprocess.run(cmd, env=env, stdout=sys.stderr)
        if r.returncode:
            die("docker buildx build failed")
        if push:
            with open(meta) as f:
                digest = json.load(f).get("containerimage.digest", "")
            if not digest.startswith("sha256:"):
                die(f"buildx reported no digest for {push}")
            print(digest)


def docker(*args, check=True):
    r = subprocess.run(["docker", *args], capture_output=True, text=True)
    if check and r.returncode:
        die(f"docker {' '.join(args)} failed:\n{r.stdout}{r.stderr}")
    return r


def smoke(argv):
    if len(argv) != 2:
        usage()
    ref, version = argv
    user = docker("image", "inspect", "--format", "{{.Config.User}}", ref).stdout.strip()
    if user.split(":")[0] != UID:
        die(f"{ref} runs as {user!r}, not as uid {UID}")
    out = docker("run", "--rm", ref, "--version").stdout
    if version not in out:
        die(f"{ref} --version printed {out.strip()!r}, not version {version}")
    suffix = f"irsync-smoke-{os.getpid()}"
    vols = [f"{suffix}-{v}" for v in ("config", "state")]
    mounts = ["-v", f"{vols[0]}:/config", "-v", f"{vols[1]}:/state"]
    shared = f"{suffix}-shared"
    try:
        # As another user (`--user`, as on a NAS), a folder mounted under
        # /data must be in reach (#1322).
        docker("run", "--rm", "--user", OTHER_USER,
               "--tmpfs", "/config:mode=0777", "--tmpfs", "/state:mode=0777",
               "-v", f"{shared}:/data/shared", ref, "export", "add", "shared:/data/shared")
        # No command: `serve --setup`, which makes the keys itself.
        docker("run", "-d", "--name", suffix, *mounts, ref)
        deadline = time.monotonic() + 60
        logs = ""
        while time.monotonic() < deadline:
            r = docker("logs", suffix)
            logs = r.stdout + r.stderr
            if all(want in logs for want in SMOKE_LINES):
                break
            if docker("inspect", "--format", "{{.State.Running}}", suffix).stdout.strip() != "true":
                die(f"the container stopped:\n{logs}")
            time.sleep(1)
        else:
            missing = [w for w in SMOKE_LINES if w not in logs]
            die(f"no {missing} in the container's output within 60 s:\n{logs}")
        while True:
            health = docker("inspect", "--format", "{{.State.Health.Status}}", suffix).stdout.strip()
            if health == "healthy":
                break
            if time.monotonic() >= deadline:
                said = docker("exec", suffix, "/usr/local/bin/irsync", "health", check=False)
                die(f"the container is {health}, not healthy, within 60 s:\n"
                    f"{said.stdout}{said.stderr}")
            time.sleep(1)
        listed = docker("exec", suffix, "/usr/local/bin/irsync", "id", "list").stdout
        for role in ("daemon", "panel"):
            if role not in listed:
                die(f"irsync id list in the container shows no {role} key:\n{listed}")
        endpoint = next(l for l in logs.splitlines() if SMOKE_LINES[0] in l)
        print(f"{ref}: ok ({endpoint.strip()})")
    finally:
        docker("rm", "-f", suffix, check=False)
        docker("volume", "rm", *vols, shared, check=False)


def main(argv):
    if argv in (["-h"], ["--help"]):
        print(f"{USAGE}\n\n{__doc__.strip()}")
        return
    if not argv:
        usage()
    verb, *rest = argv
    if verb == "context":
        if len(rest) != 2:
            usage()
        context(*rest)
    elif verb == "build":
        build(rest)
    elif verb == "smoke":
        smoke(rest)
    else:
        usage()


if __name__ == "__main__":
    main(sys.argv[1:])
