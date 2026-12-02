#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The campaign matrix of book/src/contributing/bug-hunting.md: one breadth.sh
sweep per row, each aiming filegen or the client at one part of irsync.
Every passing run gets clean-check.sh (paranoid check, no .part left over).

usage: crates/irsync-stress/tools/matrix.sh [ROW...]     (default: every row, in order)

Rows: hardlink rename rename-off sparse metadata timestamps symlinks deletion
  listing longnames parallel1 parallel512 checksum minimal bigfile paranoid
  concurrent concurrent-paranoid net-concurrent net-concurrent-paranoid

Environment (defaults in brackets):
  BIN    directory holding irsync-stress and the tools  [target/release]
  BASE   one breadth.sh OUT per row goes below it       [~/work/irsync-matrix-<date>]
  SEEDS  seeds for the rows that do not set their own   [101 120]
  NETBIN directory holding the fault build, for the net-* rows
         [target/netsim/release]
  DRY    if set, only check that filegen accepts every row's settings

Rows set their own run size where it matters (see ROWS in matrix.py); the
rest use breadth.sh's defaults. `bigfile` needs up to 4 x 2 x 16G of disk.
Rows missing on purpose: --max-delete (the harness counts client exit 25
as its own error), xattrs (irsync has no -X). The checksum row reuses
seeds 1 to 20, the default sweep's, so a difference points at -c.
The paranoid row runs --paranoid on a tree nothing writes to during the
sync (the harness mutates only between syncs): it tests that the clone,
second-hash and re-check paths sync correctly, not that they catch changes.
The four concurrent rows are the ones that do catch changes: filegen writes
to the source while each sync runs (irsync-stress --concurrent, see
book/src/contributing/bug-hunting.md). Each has a one-hour budget (DURATION
3600: no new run starts after it; runs going finish) and covers push and
pull as separate runs. The net-* rows run crates/irsync-netstress/tools/sweep.sh
instead of breadth.sh, on the fault build, and refuse to start without it:
  cargo build --release --workspace --features netsim --target-dir target/netsim
"""
import os
import shlex
import subprocess
import sys
import tempfile
import time

import runs

TOOLS = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(TOOLS, "..", "..", ".."))
SWEEP = os.path.join(REPO, "crates", "irsync-netstress", "tools", "sweep.py")

KINDS = """create_file append truncate overwrite_range rewrite punch_hole delete_file mkdir
  rmdir remove_tree rename rename_over symlink repoint_symlink delete_symlink hardlink mkfifo
  chmod set_mtime set_xattr chown mknod""".split()


def col(kind, weight):
    """Column kind set to weight in every row of filegen's transition matrix."""
    return [w for k in KINDS for w in ("--filegen-set", f"weights.{k}.{kind}={weight}")]


def sets(*pairs):
    return [w for p in pairs for w in ("--filegen-set", p)]


# A row is (environment overrides, irsync-stress arguments). A row with NET
# set runs sweep.sh (irsync-netstress) instead of breadth.sh.
IDLE = "--idle-timeout 300"
ROWS = {
    "hardlink": ({}, col("hardlink", 10) + col("rename", 8) + col("rename_over", 8)),
    "rename": ({}, col("rename", 15) + col("rename_over", 10) + col("overwrite_range", 5)),
    "rename-off": ({"CLIENT": IDLE + " --no-rename-detection"},
                   col("rename", 15) + col("rename_over", 10) + col("overwrite_range", 5)),
    "sparse": ({"CLIENT": IDLE + " -S"},
               col("punch_hole", 10) + sets("content.pattern_fraction=0.5")),
    "metadata": ({}, col("chmod", 10) + sets("chmod.special_weight=0.5")),
    "timestamps": ({}, sets("mtime.recent=0.3", "mtime.distant=0.2", "mtime.future=0.5",
                            "mtime.future_years=50", "mtime.distant_years=70")),
    "symlinks": ({}, col("repoint_symlink", 10)
                 + sets("symlink.dangling=0.5", "symlink.absolute=0.5")),
    "deletion": ({"CLIENT": IDLE + " --delete-before"},
                 col("remove_tree", 5) + sets("remove_tree_max_entries=5000")),
    "listing": ({"ITER": "10", "STEPS": "5000", "FILE": "8M"},
                sets("size_distribution.small.weight=0.95", "max_depth=64",
                     "names.classes.unicode=30", "names.classes.awkward=30")),
    "longnames": ({}, sets("names.classes.long=30", "max_depth=64")),
    "parallel1": ({"CLIENT": IDLE + " --parallel 1"}, []),
    "parallel512": ({"CLIENT": IDLE + " --parallel 512", "ITER": "10", "STEPS": "5000",
                     "FILE": "8M"}, sets("size_distribution.small.weight=0.95")),
    "checksum": ({"CLIENT": IDLE + " -c", "SEEDS": "1 20"}, []),
    "paranoid": ({"CLIENT": IDLE + " --paranoid"}, []),
    "concurrent": ({"CLIENT": IDLE, "DURATION": "3600", "SEEDS": "1 1000", "ITER": "10",
                    "TOTAL": "1G", "FILE": "64M"}, ["--concurrent"]),
    "concurrent-paranoid": ({"CLIENT": IDLE + " --paranoid", "DURATION": "3600",
                             "SEEDS": "1 1000", "ITER": "10", "TOTAL": "1G", "FILE": "64M"},
                            ["--concurrent"]),
    "net-concurrent": ({"NET": "1", "DURATION": "3600", "SEEDS": "1 1000"}, ["--concurrent"]),
    "net-concurrent-paranoid": ({"NET": "1", "CLIENT": "--paranoid", "DURATION": "3600",
                                 "SEEDS": "1 1000"}, ["--concurrent"]),
    "minimal": ({"ITER": "200", "STEPS": "1", "SEEDS": "101 108"}, []),
    "bigfile": ({"CLIENT": "-c --idle-timeout 10", "ITER": "5", "STEPS": "20", "TOTAL": "16G",
                 "FILE": "8G", "SEEDS": "101 104", "JOBS": "4"},
                sets("size_distribution.large_weight=1")),
}
ALL = """hardlink rename rename-off sparse metadata timestamps symlinks deletion listing
  longnames parallel1 parallel512 checksum minimal bigfile paranoid
  concurrent concurrent-paranoid net-concurrent net-concurrent-paranoid""".split()


def filegen_rejects(bin_dir, args):
    """filegen's complaint about the --filegen-set words of args, after a
    one-step dry run, or None when it takes them."""
    # Only the --filegen-set words go to filegen; --concurrent is the harness's.
    words = ["--set" if a == "--filegen-set" else a for a in args if a != "--concurrent"]
    with tempfile.TemporaryDirectory() as t:
        os.mkdir(os.path.join(t, "tree"))
        try:
            r = subprocess.run([os.path.join(bin_dir, "filegen"), "run", "--seed", "1",
                                "--steps", "1", "--dry-run", "--out-dir",
                                os.path.join(t, "out"), *words, os.path.join(t, "tree")],
                               capture_output=True, text=True)
        except OSError as e:
            return str(e)
        return None if r.returncode == 0 else r.stdout + r.stderr


def main(argv):
    if argv[:1] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    env = os.environ
    bin_dir = env.get("BIN") or os.path.join(REPO, "target", "release")
    base = env.get("BASE") or os.path.join(os.path.expanduser("~"), "work",
                                           "irsync-matrix-" + time.strftime("%Y-%m-%d"))
    netbin = env.get("NETBIN") or os.path.join(REPO, "target", "netsim", "release")
    rows = argv or ALL
    for r in rows:
        if r not in ROWS:
            print(f"unknown row: {r}", file=sys.stderr)
            return 2

    # A one-step dry run per row: a typo in a setting fails here, not mid-campaign.
    for r in rows:
        problem = filegen_rejects(bin_dir, ROWS[r][1])
        if problem is not None:
            print(f"row {r}: filegen rejects its settings:", file=sys.stderr)
            print(problem, end="" if problem.endswith("\n") else "\n", file=sys.stderr)
            return 2
    print("settings ok for:", *rows)
    if env.get("DRY"):
        return 0

    # The net-* rows need the fault build: refuse now, not an hour in.
    for r in rows:
        netstress = os.path.join(netbin, "irsync-netstress")
        if "NET" in ROWS[r][0] and not os.access(netstress, os.X_OK):
            print(f"row {r}: missing {netstress}; build it with:", file=sys.stderr)
            print("  cargo build --release --workspace --features netsim --target-dir target/netsim",
                  file=sys.stderr)
            return 2

    os.makedirs(base, exist_ok=True)
    for r in rows:
        overrides, args = ROWS[r]
        shown = " ".join(f"{k}={shlex.quote(v)}" for k, v in overrides.items())
        print(f"=== {r}  start {time.strftime('%H:%M:%S')}  env: {shown or 'defaults'}",
              flush=True)
        run_env = dict(env, OUT=os.path.join(base, r), BIN=bin_dir,
                       SEEDS=env.get("SEEDS") or "101 120")
        if "NET" in overrides:
            run_env["BIN"] = netbin
            program = SWEEP
        else:
            check = os.path.join(TOOLS, "clean-check.py")
            run_env["CHECK"] = shlex.join([sys.executable, check])
            program = os.path.join(TOOLS, "breadth.py")
        run_env.update({k: v for k, v in overrides.items() if k != "NET"})
        # The sweep's last line (its totals); its errors go straight through.
        done = subprocess.run([sys.executable, program, *args], env=run_env,
                              stdout=subprocess.PIPE, text=True).stdout.splitlines()
        if done:
            print(done[-1], flush=True)
    print(f"=== matrix done {time.strftime('%H:%M:%S')}")
    bad = 0
    for r in rows:
        summary = os.path.join(base, r, "summary.txt")
        if not os.path.exists(summary):
            print(f"{r:<24} no summary.txt")
            bad += 1
            continue
        total, n = runs.counts(summary)
        print(f"{r:<24} runs={total} bad={n}")
        bad += n
    return 0 if bad == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
