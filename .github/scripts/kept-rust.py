#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Keeps Rust's folders on a dedicated runner's own disk from job to job
(docs/adr/ADR-0066-dedicated-runners.md, #1139), in place of GitHub's cache.

    kept-rust.sh take NAME FOLDER   before Rust is installed
    kept-rust.sh keep NAME FOLDER   at the end of the job, also a failed one

NAME is the job's own (and its target's), so two jobs never share a build
folder. FOLDER is the build folder in the checkout, such as target.

Between jobs the build folder lies in ~/.cache/irsync-ci/builds/NAME, where
the checkout's cleanup does not reach it. On Windows, when the build is on
another drive than the home, it is DRIVE:\\irsync-ci instead: a folder cannot
be moved to another drive. take moves the folder into place and keep moves it
back, so every path in the build is the one it has on GitHub's runners. When a
job dies before keep, the next checkout or take deletes the folder, and the
next build starts afresh.

take first makes room. It deletes

- the job's build folder, when it is older than 30 days or takes more than
  30 % of the disk;
- the other jobs' build folders, the longest unused first, while less than
  35 % of the disk is free;
- the toolchains, when they are older than a week.

It writes two settings to $GITHUB_ENV: KEPT_RUSTUP_HOME, the folder for the
toolchains, and CARGO_INCREMENTAL=0, which rust-cache sets elsewhere.
Cargo's downloads need nothing: they stay in ~/.cargo.

A folder it cannot move or delete costs time, not the job: it says so and
exits 0.
"""
import argparse
import os
import re
import shutil
import sys
import time

DAY = 24 * 3600
MAX_BUILD_AGE = 30 * DAY
MAX_TOOLCHAIN_AGE = 7 * DAY
MAX_SHARE = 0.30
MIN_FREE = 0.35


def say(msg):
    print(f"kept-rust: {msg}", flush=True)


def store(folder, path=os.path):
    """Where everything lies between jobs, on the drive of folder."""
    home = path.expanduser("~")
    drive = path.splitdrive(path.abspath(folder))[0]
    if drive.lower() != path.splitdrive(home)[0].lower():
        return path.join(drive + path.sep, "irsync-ci")
    return path.join(home, ".cache", "irsync-ci")


def size(folder):
    """The bytes folder takes on the disk; a file with two names counts once."""
    total, seen = 0, set()
    for parent, _, files in os.walk(folder):
        for name in files:
            try:
                st = os.lstat(os.path.join(parent, name))
            except OSError:
                continue
            if st.st_nlink > 1:
                if (st.st_dev, st.st_ino) in seen:
                    continue
                seen.add((st.st_dev, st.st_ino))
            total += st.st_blocks * 512 if hasattr(st, "st_blocks") else st.st_size
    return total


def age(born):
    """Seconds since the time in the file born; None without a readable one."""
    try:
        with open(born, encoding="utf-8") as f:
            return time.time() - float(f.read())
    except (OSError, ValueError):
        return None


def set_born(born):
    with open(born, "w", encoding="utf-8") as f:
        f.write(f"{time.time():.0f}\n")


def too_old(born, limit):
    a = age(born)
    return a is None or a > limit


def why_delete(build, born, disk):
    """The reason to delete the job's own build folder, or None."""
    if too_old(born, MAX_BUILD_AGE):
        return "older than 30 days"
    used = size(build)
    say(f"the build folder holds {used / 2**30:.1f} GiB")
    return "too large" if used > MAX_SHARE * disk else None


def free_disk(builds, name):
    """Deletes other jobs' build folders until enough of the disk is free."""
    others = [e for e in os.scandir(builds) if e.name != name and e.is_dir(follow_symlinks=False)]
    for e in sorted(others, key=lambda e: e.stat().st_mtime):
        disk = shutil.disk_usage(builds)
        if disk.free >= MIN_FREE * disk.total:
            return
        say(f"deleting the build folder of {e.name}: the disk is filling up")
        shutil.rmtree(e.path)


def take(name, folder):
    root = store(folder)
    builds = os.path.join(root, "builds")
    mine = os.path.join(builds, name)
    build, born = os.path.join(mine, "build"), os.path.join(mine, "born")
    os.makedirs(mine, exist_ok=True)
    if os.path.isdir(folder):
        # Only one outside the checkout is still there.
        say(f"deleting the {folder} that a job that died left")
        shutil.rmtree(folder)
    if os.path.isdir(build):
        reason = why_delete(build, born, shutil.disk_usage(root).total)
        if reason:
            say(f"deleting the build folder: {reason}")
            shutil.rmtree(build)
    free_disk(builds, name)
    if os.path.isdir(build):
        os.rename(build, folder)
        say(f"{folder} is the one of the last job")
    else:
        set_born(born)
        say(f"{folder} starts empty")


def toolchains(folder):
    """The folder for the toolchains, emptied once a week."""
    home = os.path.join(store(folder), "rustup")
    born = home + ".born"
    if too_old(born, MAX_TOOLCHAIN_AGE):
        if os.path.isdir(home):
            say("deleting the toolchains: older than a week")
            shutil.rmtree(home)
        os.makedirs(home, exist_ok=True)
        set_born(born)
    return home


def keep(name, folder):
    if not os.path.isdir(folder):
        say(f"there is no {folder} to keep")
        return
    # The finished archives: the next job must not find old ones.
    shutil.rmtree(os.path.join(folder, "distrib"), ignore_errors=True)
    build = os.path.join(store(folder), "builds", name, "build")
    if os.path.isdir(build):
        shutil.rmtree(build)
    os.rename(folder, build)
    say(f"kept {folder} for the next job")


def attempt(f, *args):
    """f(*args), or None with a warning on the run's page."""
    try:
        return f(*args)
    except OSError as e:
        print(f"::warning::kept-rust: {e}", flush=True)
        return None


def job_name(text):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]*", text):
        raise argparse.ArgumentTypeError(f"not a plain name: {text!r}")
    return text


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("what", choices=("take", "keep"))
    p.add_argument("name", type=job_name)
    p.add_argument("folder")
    a = p.parse_args()
    if a.what == "keep":
        attempt(keep, a.name, a.folder)
        return 0
    attempt(take, a.name, a.folder)
    settings = ["CARGO_INCREMENTAL=0"]
    home = attempt(toolchains, a.folder)
    if home is not None:
        settings.append(f"KEPT_RUSTUP_HOME={home}")
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as f:
        f.write("".join(s + "\n" for s in settings))
    return 0


if __name__ == "__main__":
    sys.exit(main())
