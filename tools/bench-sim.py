#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""A repeatable benchmark of a push over a simulated link, on one machine:
a daemon and a client of this checkout, talking through irsync's network
simulator (netsim) on loopback.

Usage:
  tools/bench-sim.sh tree big DIR (--size BYTES | --like SOURCE)
  tools/bench-sim.sh tree photos DIR
  tools/bench-sim.sh run [-n RUNS] [--profile NAME]... [--receiver-cpus LIST]
                         [--irsync BIN] [--label TEXT] [--results FILE] [--work DIR]
                         [--quiet LOAD] [--timeout SECONDS] SOURCE... [-- FLAGS...]
  tools/bench-sim.sh show [--ref SOURCE] FILE

tree makes a test tree in DIR, which must not exist yet: "big" is one file
of random bytes, of --size bytes or as many as SOURCE holds; "photos" is a
made-up photo library from a fixed seed, the same on every machine: 60
random 6 MiB "photos" in albums, 20 of them stored again in a later album and
10 again next to themselves as "IMG_n (1).jpg", and 330 random 20 KiB
thumbnails, 30 of them twice. Random bytes do not compress.

run pushes each SOURCE (a directory) over each profile (default: test-far
and test-far-loss-even), RUNS times (default 3), in rounds: every source and
profile once, then again, so a slow spell of the machine is spread over all of
them. The netsim seed is the run's number, so runs with loss lose different
packets; --seed N gives every run the same seed, to repeat one. Each run starts a daemon of BIN (default: target/release/irsync of
this checkout, which must be built with --features netsim) on 127.0.0.1,
pinned to the CPUs in --receiver-cpus (default 0, one CPU, like a small
server), and runs the client pinned to the other CPUs:

  BIN -a -v FLAGS... SOURCE/ bench:bench/

The daemon's state and the destination live in --work (default: a new
directory in /dev/shm, so the disk adds no noise). Each run first empties the
destination and the daemon's state, and afterwards checks that the
destination has as many entries and bytes as SOURCE. Both sides start every
run cold: no index, no session to resume. Before each run it waits
until the machine is quiet: the load average over a minute below --quiet
(default: a quarter of the CPUs), for at most 30 minutes, then runs anyway; it
records the load and the disk pressure (PSI) at the start. A run that takes
longer than --timeout (default 3600 seconds) is stopped and recorded as
incomplete. Each run adds a row to --results (default
$XDG_STATE_HOME/irsync-bench-sim/results.tsv): the commit, the label (default:
the commit and the flags), the source, the profile, the wall time, the
daemon's CPU time, the bytes the client sent, the packets netsim dropped for
loss on both sides, the load, the disk pressure and whether it was
complete. Each run's logs are kept next to the results, in a folder named
after them: RESULTS-logs/ for RESULTS.tsv.

show prints the results as Markdown: per label, source and profile, the
number of complete runs and the median wall time with the range, and with
--ref SOURCE each median as a multiple of that source's median on the same
profile and label (a large file of the same size is a good reference: its
time is what the link, congestion control and the receiver's CPU allow).

Linux only: it pins processes to CPUs and reads /proc.
"""

import argparse
import datetime
import os
import random
import re
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROFILES = ["test-far", "test-far-loss-even"]
COLUMNS = ["run", "started", "commit", "label", "source", "profile", "wall_s",
           "daemon_cpu_s", "sent_bytes", "loss_drops", "load1", "psi_io_some10",
           "complete"]


class Stop(Exception):
    """A reason to stop, for the user."""


def say(msg):
    print(f"bench-sim: {msg}", file=sys.stderr, flush=True)


# --- Trees. -------------------------------------------------------------------

def tree_size(root):
    """Entries and bytes under root, symlinks counted but not followed."""
    entries = size = 0
    for d, dirs, files in os.walk(root):
        for name in dirs + files:
            entries += 1
            p = os.path.join(d, name)
            if os.path.isfile(p) and not os.path.islink(p):
                size += os.lstat(p).st_size
    return entries, size


def write_random(path, size, rng):
    with open(path, "wb") as f:
        left = size
        while left:
            n = min(left, 1 << 20)
            f.write(rng.randbytes(n))
            left -= n


def make_big(dest, size):
    dest.mkdir(parents=True)
    write_random(dest / "big.bin", size, random.Random(1))


def make_photos(dest):
    rng = random.Random(7)
    dest.mkdir(parents=True)
    photos = []
    for i in range(60):
        p = dest / "2024" / f"album-{i // 10}" / f"IMG_{i:04d}.jpg"
        p.parent.mkdir(parents=True, exist_ok=True)
        write_random(p, 6 << 20, rng)
        photos.append(p)
    best = dest / "2025" / "best-of"
    best.mkdir(parents=True)
    for i, p in enumerate(photos[:20]):
        shutil.copyfile(p, best / f"IMG_{i:04d}.jpg")
    for p in photos[20:30]:
        shutil.copyfile(p, p.with_name(p.stem + " (1).jpg"))
    thumbs = dest / ".thumbs"
    thumbs.mkdir()
    for i in range(300):
        write_random(thumbs / f"{i:04d}.jpg", 20 << 10, rng)
    for i in range(30):
        shutil.copyfile(thumbs / f"{i:04d}.jpg", thumbs / f"dup-{i:04d}.jpg")


def cmd_tree(a):
    dest = Path(a.dir)
    if dest.exists():
        raise Stop(f"{dest} exists already; tree makes a new directory")
    if a.kind == "big":
        if (a.size is None) == (a.like is None):
            raise Stop("tree big takes --size BYTES or --like SOURCE")
        size = a.size if a.size is not None else tree_size(a.like)[1]
        make_big(dest, size)
    else:
        make_photos(dest)
    entries, size = tree_size(dest)
    say(f"made {dest}: {entries} entries, {size} bytes")
    return 0


# --- Runs. --------------------------------------------------------------------

def linux_only():
    if not sys.platform.startswith("linux") or not hasattr(os, "sched_setaffinity"):
        raise Stop("run works on Linux only: it pins processes to CPUs and reads /proc")


def cpu_list(text):
    cpus = set()
    for part in text.split(","):
        lo, _, hi = part.partition("-")
        cpus.update(range(int(lo), int(hi or lo) + 1))
    return cpus


def load1():
    return float(Path("/proc/loadavg").read_text().split()[0])


def psi_io():
    try:
        line = Path("/proc/pressure/io").read_text().splitlines()[0]
    except OSError:
        return "-"
    m = re.search(r"avg10=([0-9.]+)", line)
    return m.group(1) if m else "-"


def wait_quiet(limit, max_wait=1800):
    deadline = time.monotonic() + max_wait
    said = False
    while load1() >= limit and time.monotonic() < deadline:
        if not said:
            say(f"waiting for a quiet machine: load {load1():.1f}, want below {limit:g}")
            said = True
        time.sleep(15)


def cpu_seconds(pid):
    """User and system CPU time of a running process, from /proc."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def commit():
    r = subprocess.run(["git", "-C", str(ROOT), "describe", "--always", "--dirty"],
                       capture_output=True, text=True)
    return r.stdout.strip() or "-"


def empty(d):
    for child in d.iterdir():
        if child.is_dir() and not child.is_symlink():
            shutil.rmtree(child)
        else:
            child.unlink()


class Bench:
    """A daemon and a client of one irsync, set up once in a work directory."""

    def __init__(self, binary, work):
        self.binary = binary
        self.work = work
        self.dest = work / "dest"
        self.port = free_port()
        for side in ("d", "c"):
            for sub in ("cfg", "state", "data"):
                (work / side / sub).mkdir(parents=True, exist_ok=True)
        self.dest.mkdir(exist_ok=True)
        self.irsync("d", "id", "add", "daemon")
        self.irsync("c", "id", "add", "client")
        did = self.id_of("d", "daemon")
        cid = self.id_of("c", "client")
        cfg = work / "d" / "cfg" / "irsync" / "irsync.toml"
        cfg.parent.mkdir(parents=True, exist_ok=True)
        cfg.write_text(f"""config_version = 2

[daemon]
listen = ["127.0.0.1:{self.port}"]

[clients.c]
client_id = "{cid}"

[exports.bench]
path = "{self.dest}"
rw = ["c"]
""")
        cfg.chmod(0o600)
        self.irsync("c", "server", "add", "bench", did, "--address", f"127.0.0.1:{self.port}")

    def env(self, side, netsim=None):
        e = dict(os.environ)
        base = self.work / side
        e.update(XDG_CONFIG_HOME=str(base / "cfg"), XDG_STATE_HOME=str(base / "state"),
                 XDG_DATA_HOME=str(base / "data"))
        e.pop("IRSYNC_NETSIM", None)
        if netsim:
            e["IRSYNC_NETSIM"] = netsim
        return e

    def irsync(self, side, *args):
        r = subprocess.run([self.binary, *args], env=self.env(side), capture_output=True,
                           text=True)
        if r.returncode:
            raise Stop(f"irsync {' '.join(args)} failed: {(r.stderr or r.stdout).strip()}")
        return r.stdout

    def id_of(self, side, name):
        for line in self.irsync(side, "id", "list").splitlines():
            parts = line.split()
            if len(parts) >= 2 and parts[0] == name:
                return parts[1]
        raise Stop(f"irsync id list has no {name}")

    def reset(self):
        """An empty destination and no daemon state from an earlier run, so
        no run resumes another."""
        empty(self.dest)
        for sub in ("state", "data"):
            for side in ("d", "c"):
                shutil.rmtree(self.work / side / sub, ignore_errors=True)
                (self.work / side / sub).mkdir()


def netsim_value(profile, side, seed):
    return f"profile={profile},side={side},seed={seed},stream=0"


def last_counts(*logs):
    """Packets netsim dropped for loss, both sides together: each side's last
    counts line covers what it sent. On a push the client sends the data and
    the daemon mostly acknowledgements, so the daemon's count alone says
    little."""
    total, seen = 0, False
    for text in logs:
        m = re.findall(r"netsim: counts .*?loss_drops=(\d+)", text)
        if m:
            total += int(m[-1])
            seen = True
    return str(total) if seen else "-"


def run_once(bench, a, n, source, profile, flags, label, results, logs):
    bench.reset()
    seed = a.seed if a.seed is not None else n
    wait_quiet(a.quiet)
    load, psi = "%.1f" % load1(), psi_io()
    receiver = cpu_list(a.receiver_cpus)
    others = set(range(os.cpu_count())) - receiver or receiver
    dlog_path = logs / f"{n}-daemon.log"
    clog_path = logs / f"{n}-client.log"
    say(f"run {n}: {source.name} over {profile} ({label})")
    with open(dlog_path, "w") as dlog:
        daemon = subprocess.Popen(
            [bench.binary, "daemon", "-vv"], env=bench.env("d", netsim_value(profile, "daemon", seed)),
            stdout=dlog, stderr=dlog, preexec_fn=lambda: os.sched_setaffinity(0, receiver))
        try:
            for _ in range(300):
                if "listening on:" in dlog_path.read_text() or daemon.poll() is not None:
                    break
                time.sleep(0.1)
            text = dlog_path.read_text()
            if "listening on:" not in text:
                raise Stop(f"the daemon did not start; see {dlog_path}")
            if f"netsim active profile={profile} " not in text:
                raise Stop(f"{bench.binary} does not simulate the link: build it with "
                           "cargo build --release -p irsync --features netsim")
            cpu0 = cpu_seconds(daemon.pid)
            t0 = time.monotonic()
            with open(clog_path, "w") as clog:
                try:
                    rc = subprocess.run(
                        [bench.binary, "-a", "-v", *flags, f"{source}/", "bench:bench/"],
                        env=bench.env("c", netsim_value(profile, "client", seed)),
                        stdout=clog, stderr=clog, timeout=a.timeout,
                        preexec_fn=lambda: os.sched_setaffinity(0, others)).returncode
                except subprocess.TimeoutExpired:
                    rc = None
            wall = time.monotonic() - t0
            cpu = cpu_seconds(daemon.pid) - cpu0
        finally:
            daemon.send_signal(signal.SIGTERM)
            try:
                daemon.wait(timeout=30)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()
    ctext = clog_path.read_text()
    m = re.search(r"^sent ([0-9,]+) bytes", ctext, re.M)
    sent = m.group(1).replace(",", "") if m else "-"
    want, got = tree_size(source), tree_size(bench.dest)
    if rc is None:
        complete = f"no (timed out after {a.timeout:g} s)"
    elif rc:
        complete = f"no (exit {rc})"
    elif got != want:
        complete = f"no (entries and bytes: {got} of {want})"
    else:
        complete = "yes"
    row = [str(n), datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
           commit(), label, source.name, profile, "%.1f" % wall, "%.1f" % cpu, sent,
           last_counts(dlog_path.read_text(), ctext), load, psi, complete]
    with open(results, "a") as f:
        f.write("\t".join(c.replace("\t", " ") for c in row) + "\n")
    say(f"  {wall:.1f} s, daemon CPU {cpu:.1f} s, complete: {complete}")
    return complete == "yes"


def results_file(a):
    if a.results:
        return Path(a.results)
    state = os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")
    return Path(state) / "irsync-bench-sim" / "results.tsv"


def cmd_run(a):
    linux_only()
    flags = a.flags
    sources = [Path(s).resolve() for s in a.sources]
    for s in sources:
        if not s.is_dir():
            raise Stop(f"{s} is not a directory")
    binary = a.irsync or str(ROOT / "target" / "release" / "irsync")
    if not os.access(binary, os.X_OK):
        raise Stop(f"no irsync at {binary}: build it (cargo build --release -p irsync "
                   "--features netsim) or name it with --irsync")
    profiles = a.profile or PROFILES
    results = results_file(a)
    results.parent.mkdir(parents=True, exist_ok=True)
    if not results.exists():
        results.write_text("\t".join(COLUMNS) + "\n")
    logs = results.parent / f"{results.stem}-logs"
    logs.mkdir(exist_ok=True)
    label = a.label or " ".join([commit(), *flags])
    if a.quiet is None:
        a.quiet = max(1.0, os.cpu_count() / 4)
    if a.work:
        work = Path(a.work)
        work.mkdir(parents=True, exist_ok=True)
    else:
        base = "/dev/shm" if os.path.isdir("/dev/shm") else None
        work = Path(tempfile.mkdtemp(prefix="irsync-bench-sim-", dir=base))
    say(f"work directory {work}, results {results}")
    bench = Bench(binary, work)
    n = len(results.read_text().splitlines())
    ok = True
    try:
        for _ in range(a.n):
            for source in sources:
                for profile in profiles:
                    ok = run_once(bench, a, n, source, profile, flags, label, results, logs) and ok
                    n += 1
    finally:
        if not a.work:
            shutil.rmtree(work, ignore_errors=True)
    return 0 if ok else 1


# --- Reports. -----------------------------------------------------------------

def read_rows(path):
    lines = Path(path).read_text().splitlines()
    head = lines[0].split("\t")
    return [dict(zip(head, line.split("\t"))) for line in lines[1:] if line.strip()]


def cmd_show(a):
    rows = [r for r in read_rows(a.file) if r["complete"] == "yes"]
    groups = {}
    for r in rows:
        groups.setdefault((r["label"], r["source"], r["profile"]), []).append(r)
    med = {k: statistics.median(float(r["wall_s"]) for r in v) for k, v in groups.items()}
    print("| Label | Source | Profile | Runs | Wall (median) | Range | Daemon CPU |"
          + (f" vs {a.ref} |" if a.ref else ""))
    print("| --- | --- | --- | --- | --- | --- | --- |" + (" --- |" if a.ref else ""))
    for (label, source, profile), v in sorted(groups.items()):
        walls = [float(r["wall_s"]) for r in v]
        cpu = statistics.median(float(r["daemon_cpu_s"]) for r in v)
        line = (f"| {label} | {source} | {profile} | {len(v)} | {med[(label, source, profile)]:.1f} s"
                f" | {min(walls):.1f}–{max(walls):.1f} s | {cpu:.1f} s |")
        if a.ref:
            ref = med.get((label, a.ref, profile))
            line += f" {med[(label, source, profile)] / ref:.2f}× |" if ref else " - |"
        print(line)
    return 0


def main():
    p = argparse.ArgumentParser(prog="bench-sim", description=__doc__.split("\n\n")[0],
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)
    t = sub.add_parser("tree", help="make a test tree")
    t.add_argument("kind", choices=["big", "photos"])
    t.add_argument("dir", metavar="DIR")
    t.add_argument("--size", type=int, help="bytes of the big file")
    t.add_argument("--like", metavar="SOURCE", help="as many bytes as SOURCE holds")
    r = sub.add_parser("run", help="push sources over simulated links")
    r.add_argument("-n", type=int, default=3, help="runs of each source and profile")
    r.add_argument("--profile", action="append", help="a netsim profile; repeat for more")
    r.add_argument("--receiver-cpus", default="0", help="the daemon's CPUs, like 0 or 0-1")
    r.add_argument("--irsync", metavar="BIN")
    r.add_argument("--label")
    r.add_argument("--results", metavar="FILE")
    r.add_argument("--work", metavar="DIR")
    r.add_argument("--quiet", type=float, metavar="LOAD")
    r.add_argument("--timeout", type=float, default=3600)
    r.add_argument("--seed", type=int, help="the netsim seed of every run")
    r.add_argument("sources", nargs="+", metavar="SOURCE")
    s = sub.add_parser("show", help="print the results as Markdown")
    s.add_argument("--ref", metavar="SOURCE")
    s.add_argument("file", metavar="FILE")
    argv = sys.argv[1:]
    flags = []
    if "--" in argv:
        i = argv.index("--")
        argv, flags = argv[:i], argv[i + 1:]
    a = p.parse_args(argv)
    if a.command == "run":
        a.flags = flags
    try:
        return {"tree": cmd_tree, "run": cmd_run, "show": cmd_show}[a.command](a)
    except Stop as e:
        say(str(e))
        return 2


if __name__ == "__main__":
    sys.exit(main())
