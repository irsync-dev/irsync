#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Network-fault sweep: many seeds, every profile, both directions, several
at a time. Roots of passing runs are deleted (a pass is reproducible from its
seed); roots of failing runs are kept for diagnosis.

usage: crates/irsync-netstress/tools/sweep.sh [EXTRA irsync-netstress ARGS...]

Needs the fault build (it refuses to start without it):
  cargo build --release --workspace --features netsim --target-dir target/netsim

Environment (defaults in brackets):
  BIN      directory holding irsync-netstress, irsync and the tools
           [target/netsim/release]
  OUT      where roots, per-run logs and summary.txt go
           [~/work/irsync-netstress-<date>]
  SEEDS    seeds to run, a seq(1) expression                  [1 10]
  JOBS     runs at a time                                     [4]
  PROFILES profiles to run, a space-separated list    [4g-vehicle dsl-video]
  CLIENT   arguments for the irsync client, after `--`  [none]
  DURATION a time budget in seconds. Once it has passed, no new run
           starts and the skipped runs get no line in summary.txt. Runs
           already going finish.                 [none: every seed runs]

A run takes up to about 10 minutes. The exit is 1 if any run's exit was not
0 (1 failed iteration, 2 rig error, 3 faults did not bite, 4 with
--concurrent: no changed file was placed), and 2 when the fault build is
missing.
Extra arguments go to irsync-netstress before the root, e.g.
  sweep.sh --iterations 3
The concurrent mode (filegen writes to the source during each sync) is
  sweep.sh --concurrent
"""
import os
import shlex
import subprocess
import sys
import time

# runs.py, shared with breadth.py.
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                "..", "..", "irsync-stress", "tools"))
import runs  # noqa: E402


def main(argv):
    if runs.wants_help(argv):
        print(__doc__.strip())
        return 0
    env = os.environ
    bin_dir = env.get("BIN") or os.path.join(runs.REPO, "target", "netsim", "release")
    out = env.get("OUT") or os.path.join(os.path.expanduser("~"), "work",
                                         "irsync-netstress-" + time.strftime("%Y-%m-%d"))
    seeds = runs.seq(env.get("SEEDS") or "1 10")
    n_jobs = runs.jobs(4)
    profiles = (env.get("PROFILES") or "4g-vehicle dsl-video").split()
    client = env.get("CLIENT", "")
    client = ["--", *shlex.split(client)] if client else []
    runs.need_tools(bin_dir, ["irsync-netstress", "irsync", "filegen", "fileset"],
                    "see the build command in sweep.py's header")
    irsync = os.path.join(bin_dir, "irsync")
    version = subprocess.run([irsync, "--version"], capture_output=True, text=True).stdout
    if not version.rstrip("\n").endswith(" [netsim]"):
        print(f"{irsync} is not a fault build (--version does not end with [netsim])",
              file=sys.stderr)
        return 2
    os.makedirs(out, exist_ok=True)
    os.environ["BIN"] = bin_dir

    def run_one(profile, direction, seed):
        name = f"{profile}-{direction}-{seed}"
        root = os.path.join(out, name)
        log = os.path.join(out, name + ".out")
        rc = runs.run_logged([os.path.join(bin_dir, "irsync-netstress"), "--profile", profile,
                              "--direction", direction, "--seed", str(seed), "--keep-going",
                              *argv, root, *client], log)
        return f"{profile} {direction} {seed} exit={rc} {runs.last_line(log)}", rc, root

    items = [(p, d, seed) for seed in seeds for p in profiles for d in ("push", "pull")]
    return runs.sweep(out, items, run_one, n_jobs)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
