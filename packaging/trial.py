#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Tries the files of a release before anything is published (ADR-0075):
installs them the way users will, from local files. candidate-trial.yml runs
it in every run of a release candidate, after it built the packages, the
formula and the image with the scripts that publish them. It uses no secret
and publishes nothing.

  trial.sh version
      Prints "VERSION=X" and "TAG=vX" for the version in Cargo.toml, which
      must be a release version; ready for $GITHUB_ENV.

  trial.sh notes VERSION
      Gives CHANGELOG.md in the current folder a placeholder section for
      VERSION when it has none, so dist can write the release's notes. The
      real ones are written after the build.

  trial.sh packages REPO VERSION
      Installs irsync from the apt and dnf repo in REPO (update-repo.sh), from
      the channel of VERSION, in a Debian and a Fedora container without a
      network. apt and dnf check the signatures with the key in REPO. Needs
      docker.

  trial.sh formula FORMULA FILES VERSION
      Installs the Homebrew formula FORMULA, with its downloads read from the
      folder FILES, from a tap it makes and removes again. brew checks the
      checksums. Needs brew.

  trial.sh installer FILES VERSION
      Runs the release's installer in FILES (irsync-installer.sh, or .ps1 on
      Windows) with the archives there, in a home folder of its own, and then
      uninstalls.

Each installed irsync and fileset must print VERSION.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

VERSION_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(alpha|beta)\.[0-9]+)?")
PROGRAMS = ["irsync", "fileset"]
DOWNLOADS = "https://github.com/irsync-dev/irsync/releases/download/"
REPO_URL = "https://dist.irsync.org"
TAP = "irsync-trial/local"
PLACEHOLDER = "A trial run. The release notes are written after the build."

# Each container installs from our repo alone, so nothing else can provide
# irsync, and has no network, so nothing comes from the public one.
DEBIAN = "debian:stable-slim@sha256:09afc6087a444deec19abd798c3329eb75ced50e45e37455e4fe638ef4bc84db"
FEDORA = "fedora:latest@sha256:a7d72ba2745b100a3351087472e5ee7b2450af7cf331e7673007e3817612839c"
APT = """set -eu
rm -rf /etc/apt/sources.list /etc/apt/sources.list.d/*
echo "deb [signed-by=/repo/irsync.gpg] file:/repo/apt $CHANNEL main" >/etc/apt/sources.list.d/irsync.list
apt-get update
apt-get install -y irsync
"""
DNF = f"""set -eu
sed 's#{REPO_URL}#file:///repo#' "/repo/$REPO_ID.repo" >/etc/yum.repos.d/irsync.repo
dnf install -y --repo="$REPO_ID" irsync
"""
PRINT_VERSIONS = "".join(f"{p} --version\n" for p in PROGRAMS)


def die(msg):
    print(f"trial.sh: {msg}", file=sys.stderr)
    sys.exit(1)


def channel_of(version):
    m = VERSION_RE.fullmatch(version)
    if m is None:
        die(f"{version} is not a release version (X.Y.Z, X.Y.Z-beta.N or X.Y.Z-alpha.N)")
    return m[1] or "stable"


def run(*cmd, **kw):
    """Runs cmd, its output passing through; a failure ends the trial."""
    print(f"== {' '.join(cmd[:6])}{' ...' if len(cmd) > 6 else ''}", flush=True)
    r = subprocess.run(cmd, check=False, **kw)
    if r.returncode:
        die(f"{cmd[0]} failed with exit {r.returncode}")
    return r


def check_versions(out, version, where):
    """out is what each program of PROGRAMS printed for --version, at its end."""
    lines = out.strip().splitlines()[-len(PROGRAMS):]
    for program, line in zip(PROGRAMS, lines + [""] * len(PROGRAMS)):
        if line.split()[:2] != [program, version]:
            die(f"{program} {where} printed {line!r}, not version {version}")
    print(f"ok: irsync and fileset {version} {where}", flush=True)


def programs_print(folder, version, where, suffix="", env=None):
    out = ""
    for p in PROGRAMS:
        path = os.path.join(folder, p + suffix)
        if not os.path.exists(path):
            die(f"{path} was not installed")
        out += run(path, "--version", env=env, stdout=subprocess.PIPE, text=True).stdout
    check_versions(out, version, where)


def print_version():
    with open("Cargo.toml", "rb") as f:
        version = tomllib.load(f)["workspace"]["package"]["version"]
    channel_of(version)
    print(f"VERSION={version}\nTAG=v{version}")


def notes(version):
    channel_of(version)
    with open("CHANGELOG.md", encoding="utf-8", newline="") as f:
        text = f.read()
    if re.search(rf"^## v{re.escape(version)}[ \t]*\r?$", text, re.M):
        print(f"CHANGELOG.md has the notes of {version} already.")
        return
    at = re.search(r"^## ", text, re.M)
    at = at.start() if at else len(text)
    with open("CHANGELOG.md", "w", encoding="utf-8", newline="") as f:
        f.write(f"{text[:at]}## v{version}\n\n{PLACEHOLDER}\n\n{text[at:]}")
    print(f"Added a placeholder for the notes of {version}.")


def packages(repo, version):
    channel = channel_of(version)
    repo = os.path.abspath(repo)
    repo_id = "irsync" if channel == "stable" else f"irsync-{channel}"
    for image, script, where in [(DEBIAN, APT, "from the apt repo"), (FEDORA, DNF, "from the dnf repo")]:
        # Pulled first: the container itself has no network.
        run("docker", "pull", "--quiet", image)
        out = run("docker", "run", "--rm", "--network", "none", "-v", f"{repo}:/repo:ro",
                  "-e", f"CHANNEL={channel}", "-e", f"REPO_ID={repo_id}", image,
                  "sh", "-c", script + PRINT_VERSIONS, stdout=subprocess.PIPE, text=True).stdout
        print(out, flush=True)
        check_versions(out, version, where)


def local_formula(text, files, version):
    """The formula with its downloads from the release read from files."""
    base = f"{DOWNLOADS}v{version}/"
    urls = re.findall(r'^\s*url "([^"]*)"', text, re.M)
    if not urls:
        die("the formula has no url")
    for url in urls:
        if not url.startswith(base):
            die(f"the formula downloads {url}, which is not in the release v{version}")
        if not os.path.isfile(os.path.join(files, url[len(base):])):
            die(f"the formula downloads {url[len(base):]}, which the release lacks")
    return text.replace(base, f"file://{files}/")


def formula(path, files, version):
    channel_of(version)
    name = os.path.basename(path).removesuffix(".rb")
    with open(path, encoding="utf-8") as f:
        text = local_formula(f.read(), os.path.abspath(files), version)
    env = dict(os.environ, HOMEBREW_NO_AUTO_UPDATE="1", HOMEBREW_NO_ANALYTICS="1",
               HOMEBREW_NO_INSTALL_CLEANUP="1", HOMEBREW_NO_ENV_HINTS="1")
    full = f"{TAP}/{name}"

    def brew(*args):
        return run("brew", *args, env=env, stdout=subprocess.PIPE, text=True).stdout.strip()

    brew("tap-new", "--no-git", TAP)
    try:
        dest = os.path.join(brew("--repository", TAP), "Formula")
        os.makedirs(dest, exist_ok=True)
        with open(os.path.join(dest, name + ".rb"), "w", encoding="utf-8") as f:
            f.write(text)
        print(brew("install", "--formula", full))
        prefix = brew("--prefix", full)
        programs_print(os.path.join(prefix, "bin"), version, "from the formula")
        for page in ["man/man1/irsync.1", "man/man1/fileset.1", "man/man5/irsync.toml.5"]:
            base = os.path.join(prefix, "share", page)
            if not os.path.exists(base) and not os.path.exists(base + ".gz"):
                die(f"the formula did not install {page}")
        if not os.path.isfile(os.path.join(prefix, "share", "doc", name, "book", "index.html")):
            die("the formula did not install the book")
        print("ok: the formula installs the man pages and the book")
        brew("uninstall", "--formula", full)
    finally:
        subprocess.run(["brew", "untap", "--force", TAP], env=env, check=False)


def installer(files, version):
    channel_of(version)
    files = os.path.abspath(files)
    windows = sys.platform == "win32"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("XDG_") and k != "ZDOTDIR"}
        env["IRSYNC_INSTALLER_ARCHIVE_DIR"] = files
        if windows:
            # A profile and a user PATH of its own, as in tools/ci.py.
            env |= {"USERPROFILE": home, "APPDATA": os.path.join(home, "Roaming"),
                    "LOCALAPPDATA": os.path.join(home, "Local"),
                    "IRSYNC_INSTALLER_DOCUMENTS": os.path.join(home, "Documents"),
                    "IRSYNC_INSTALLER_ENVIRONMENT_KEY": "HKCU:\\Software\\irsync-trial"}
            for name in ("Roaming", "Local", "Documents"):
                os.makedirs(os.path.join(home, name))
            # Windows PowerShell 5.1, which every Windows has.
            start = ["powershell", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                     "-File", os.path.join(files, "irsync-installer.ps1")]
            install, uninstall = ["-Client", "yes", "-Daemon", "no", "-Yes"], ["-Uninstall"]
            folder, suffix = os.path.join(home, "Local", "Programs", "irsync"), ".exe"
        else:
            env["HOME"] = home
            start = ["sh", os.path.join(files, "irsync-installer.sh")]
            install, uninstall = ["--client=yes", "--daemon=no", "--yes"], ["--uninstall"]
            folder, suffix = os.path.join(home, ".local", "bin"), ""
        run(*start, *install, env=env, stdin=subprocess.DEVNULL)
        programs_print(folder, version, "from the installer", suffix, env)
        run(*start, *uninstall, env=env, stdin=subprocess.DEVNULL)
        left = [p for p in PROGRAMS if os.path.exists(os.path.join(folder, p + suffix))]
        if left:
            die(f"the installer's uninstall left {', '.join(left)}")
        print("ok: uninstalled")
    if windows:
        subprocess.run(["reg", "delete", "HKCU\\Software\\irsync-trial", "/f"], check=False,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


USAGE = ("usage: trial.sh version | notes VERSION | packages REPO VERSION\n"
         "       | formula FORMULA FILES VERSION | installer FILES VERSION")


def main(argv):
    match argv:
        case ["-h"] | ["--help"]:
            print(f"{USAGE}\n\n{__doc__.strip()}")
        case ["version"]:
            print_version()
        case ["notes", version]:
            notes(version)
        case ["packages", repo, version]:
            packages(repo, version)
        case ["formula", path, files, version]:
            formula(path, files, version)
        case ["installer", files, version]:
            installer(files, version)
        case _:
            print(USAGE, file=sys.stderr)
            sys.exit(2)


if __name__ == "__main__":
    main(sys.argv[1:])
