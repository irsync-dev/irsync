#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Breadth sweep from book/src/contributing/bug-hunting.md: many seeds, short
runs, both directions, several at a time. Roots of passing runs are deleted
(a pass is reproducible from its seed); roots of failing runs are kept for
diagnosis.

usage: crates/irsync-stress/tools/breadth.sh [EXTRA irsync-stress ARGS...]

Environment (defaults in brackets):
  BIN    directory holding irsync-stress and the tools  [target/release]
  OUT    where roots, per-run logs and summary.txt go    [~/work/irsync-breadth]
  SEEDS  seeds to run, a seq(1) expression               [1 50]
  JOBS   runs at a time                                  [8]
  ITER, STEPS, TOTAL, FILE  size of each run             [20, 200, 4G, 256M]
  CLIENT arguments for the irsync client (after `--`)    [--idle-timeout 300]
  CHECK  a command run as `$CHECK <root>` after each passing run; if it
         fails the run counts as failed (exit=3) and its root is kept.
         paranoid-check.sh compares the final trees with every field
         fileset records, link counts included, which the harness's own
         check does not.                                 [none]
  DURATION  a time budget in seconds. Once it has passed, no new run
         starts and the skipped runs get no line in summary.txt. Runs
         already going finish. [none: every seed runs]

Each run needs up to 2 x TOTAL on disk while it runs; JOBS runs at once.
Extra arguments go to irsync-stress before the root, e.g.
  breadth.sh --filegen-set weights.create_file.hardlink=10
The exit is 0 when every run passed, 1 when one did not, and 2 when a tool
is missing.
"""
import os
import shlex
import sys

import runs


def main(argv):
    if runs.wants_help(argv):
        print(__doc__.strip())
        return 0
    env = os.environ
    bin_dir = env.get("BIN") or os.path.join(runs.REPO, "target", "release")
    out = env.get("OUT") or os.path.join(os.path.expanduser("~"), "work", "irsync-breadth")
    seeds = runs.seq(env.get("SEEDS") or "1 50")
    n_jobs = runs.jobs(8)
    size = {"ITER": "20", "STEPS": "200", "TOTAL": "4G", "FILE": "256M"}
    size = {k: env.get(k) or v for k, v in size.items()}
    client = shlex.split(env.get("CLIENT") or "--idle-timeout 300")
    check = shlex.split(env.get("CHECK", ""))
    runs.need_tools(bin_dir, ["irsync-stress", "irsync", "filegen", "fileset"],
                    "cargo build --workspace --release")
    os.makedirs(out, exist_ok=True)
    # The CHECK command reads BIN (paranoid-check.sh does): it sees this one.
    os.environ["BIN"] = bin_dir

    def run_one(direction, seed):
        name = f"{direction}-{seed}"
        root = os.path.join(out, name)
        log = os.path.join(out, name + ".out")
        rc = runs.run_logged([os.path.join(bin_dir, "irsync-stress"), "--direction", direction,
                              "--seed", str(seed), "--iterations", size["ITER"],
                              "--steps", size["STEPS"], "--max-total-size", size["TOTAL"],
                              "--max-file-size", size["FILE"], "--keep-going", *argv, root,
                              "--", *client], log)
        note = ""
        if rc == 0 and check:
            check_log = os.path.join(out, name + ".check.out")
            if runs.run_logged([*check, root], check_log) != 0:
                rc = 3
                note = " post-check FAILED: " + runs.last_line(check_log)
        return f"{direction} {seed} exit={rc} {runs.last_line(log)}{note}", rc, root

    items = [(d, seed) for seed in seeds for d in ("push", "pull")]
    return runs.sweep(out, items, run_one, n_jobs)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
