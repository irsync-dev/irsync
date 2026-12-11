"""What breadth.py and sweep.py share: the seed list, the time budget,
running several programs at a time, and summary.txt. A module, not a
program: run breadth.sh or crates/irsync-netstress/tools/sweep.sh."""
import os
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

# The repository's root, for the default BIN of both sweeps.
REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))


def seq(expr):
    """The seeds a seq(1) expression names: "LAST", "FIRST LAST" or
    "FIRST STEP LAST", whole numbers only."""
    try:
        nums = [int(w) for w in expr.split()]
    except ValueError:
        nums = []
    if len(nums) == 1:
        return list(range(1, nums[0] + 1))
    if len(nums) == 2:
        return list(range(nums[0], nums[1] + 1))
    if len(nums) == 3 and nums[1] != 0:
        first, step, last = nums
        return list(range(first, last + (1 if step > 0 else -1), step))
    raise SystemExit(f"SEEDS: not a seq(1) expression of whole numbers: {expr!r}")


def deadline():
    """When DURATION, if set, runs out, as a time.time() value; else None."""
    duration = os.environ.get("DURATION", "")
    if not duration:
        return None
    try:
        return time.time() + int(duration)
    except ValueError:
        raise SystemExit(f"DURATION: not a number of seconds: {duration!r}")


def jobs(default):
    value = os.environ.get("JOBS") or str(default)
    try:
        n = int(value)
    except ValueError:
        n = 0
    if n < 1:
        raise SystemExit(f"JOBS: not a positive number: {value!r}")
    return n


def tool(bin_dir, name):
    """The program name in bin_dir: name.exe on Windows."""
    return os.path.join(bin_dir, name + (".exe" if os.name == "nt" else ""))


def need_tools(bin_dir, names, hint):
    """Exit 2 unless every program in names is in bin_dir."""
    for name in names:
        path = tool(bin_dir, name)
        if not (os.path.isfile(path) and os.access(path, os.X_OK)):
            print(f"missing {path} ({hint})", file=sys.stderr)
            sys.exit(2)


def last_line(path):
    """The last line of the file, as tail -1 prints it, or "" if there is none."""
    try:
        with open(path, "rb") as f:
            lines = f.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return ""
    return lines[-1] if lines else ""


def run_logged(cmd, log, env=None):
    """Runs cmd with its output, stdout and stderr, in the file log; its exit."""
    with open(log, "wb") as out:
        try:
            return subprocess.run(cmd, stdout=out, stderr=subprocess.STDOUT,
                                  stdin=subprocess.DEVNULL, env=env).returncode
        except OSError as e:
            out.write(f"{cmd[0]}: {e}\n".encode())
            return 127


def exit_of(line):
    """The number after exit= in a summary line, or None."""
    for word in line.split():
        if word.startswith("exit="):
            try:
                return int(word[5:])
            except ValueError:
                return None
    return None


def counts(summary):
    """(runs, bad) of a summary.txt: its lines, and those whose exit is not 0."""
    with open(summary, encoding="utf-8", errors="replace") as f:
        lines = [line for line in f.read().splitlines() if line]
    return len(lines), sum(1 for line in lines if exit_of(line) != 0)


def sweep(out, items, run_one, n_jobs):
    """Calls run_one(*item) for each item, n_jobs at a time, until the time
    budget is spent. run_one returns (line, rc, root): line goes into
    out/summary.txt as soon as the run ends, and root is deleted when rc is
    0. Prints the totals and returns the exit: 0 when every run passed."""
    summary = os.path.join(out, "summary.txt")
    open(summary, "w").close()
    lock = threading.Lock()
    until = deadline()

    def one(item):
        # Out of time: start nothing and leave no line for this run.
        if until is not None and time.time() >= until:
            return
        line, rc, root = run_one(*item)
        with lock, open(summary, "a", encoding="utf-8") as f:
            f.write(line + "\n")
        if rc == 0:
            shutil.rmtree(root, ignore_errors=True)

    pool = ThreadPoolExecutor(max_workers=n_jobs)
    try:
        for future in [pool.submit(one, item) for item in items]:
            future.result()
    except KeyboardInterrupt:
        # The runs got the same SIGINT from the terminal; start no more.
        pool.shutdown(wait=False, cancel_futures=True)
        print("interrupted; see " + summary, file=sys.stderr)
        return 130
    pool.shutdown()
    total, bad = counts(summary)
    print(f"sweep done: {total} runs, {bad} with failures or errors; see {summary}")
    return 0 if bad == 0 else 1


def wants_help(argv):
    """True when the first argument asks for help: the rest of the arguments
    go to the harness, so only the first is looked at."""
    return argv[:1] in (["-h"], ["--help"])
