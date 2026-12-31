#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = ["psutil==7.2.2"]
# ///
"""Records what a CI job uses of its machine: memory, CPU, disk and network.

usage: tools/ci-monitor.sh record --out DIR [--parent PID] [--log]
       tools/ci-monitor.sh start --out DIR
       tools/ci-monitor.sh stop --out DIR

  record  takes a sample every second until the file DIR/stop appears or the
          process PID ends, then sums up. --log also prints a line every 30
          seconds, for a runner that dies before it can upload the files.
  start   starts record in the background and returns, for a workflow whose
          build does not go through tools/ci.sh.
  stop    ends what start began, and puts the summary on the run's page.

tools/ci.sh runs record itself when IRSYNC_CI_MONITOR=1 is set, as the
workflows do. Into DIR go:

  system.csv     the whole machine, every second
  processes.csv  the busiest processes, every second: the top five by CPU, by
                 memory and by disk traffic (Linux and Windows only)
  steps.csv      each command of tools/ci.sh (written by tools/ci_usage.py)
  crates.csv     build time per crate, from cargo build --timings
  tests.csv      time per test, from nextest's report
  sizes.csv      the build folders, the cargo cache and the programs
  machine.json   processor, cores, memory, runner image, the run and the runner
  summary.md     the peaks
  summary.json   the same as numbers, for a program to read

Command lines may hold secrets and anyone can download the files, so only a
process's name is recorded, and for rustc the crate it builds.
"""
import argparse
import csv
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from xml.etree import ElementTree

import psutil

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FILES = ["system.csv", "processes.csv", "steps.csv", "crates.csv", "tests.csv", "sizes.csv",
         "machine.json", "summary.md", "summary.json", "step", "stop", "done", "pid"]
TOP = 5
LOG_SECONDS = 30
# Walking the build folders at the end may take this long, not more.
WALK_SECONDS = 20
# A disk freeze: nearly all the time stuck waiting for the disk while the CPU
# sits idle, for this long without a break (#1254).
FREEZE_STALLED_PERCENT = 90
FREEZE_CPU_PERCENT = 15
FREEZE_SECONDS = 5
# A stall: the machine barely ran, so the monitor's own samples came late. A
# gap counts when it lost this much time; gaps with less than STALL_BREAK
# seconds between them are one stall, listed when it lost STALL_SECONDS (#1320).
SAMPLE_SECONDS = 1
GAP_SECONDS = 0.5
STALL_BREAK = 10
STALL_SECONDS = 5
GIB = 2**30
COMPILERS = ("rustc", "clippy-driver", "rustdoc")
PROGRAMS = {n + e for n in ("irsync", "fileset", "filegen") for e in ("", ".exe")}


def attempt(f, default=None):
    """f(), or default where this system cannot tell."""
    try:
        return f()
    except (OSError, psutil.Error, NotImplementedError, AttributeError, RuntimeError, ValueError):
        return default


def target_dir():
    return os.path.abspath(os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target"))


def mount_of(path):
    """The mount point, or the drive, that holds path, which may not exist yet."""
    path = os.path.realpath(path)
    while not os.path.ismount(path):
        up = os.path.dirname(path)
        if up == path:
            break
        path = up
    return path


def drives():
    """The drives a build uses: the checkout's, the build folder's, the
    temporary files' and cargo's."""
    return sorted({mount_of(p) for p in (ROOT, target_dir(), tempfile.gettempdir(),
                                         os.path.expanduser("~"))})


def pressure():
    """Linux: microseconds some program has waited for the CPU, memory and
    the disk so far (/proc/pressure). Empty where the kernel does not say."""
    waited = {}
    for what in ("cpu", "memory", "io"):
        try:
            with open(f"/proc/pressure/{what}") as f:
                line = f.readline()
            waited[what] = int(line.rsplit("total=", 1)[1])
        except (OSError, IndexError, ValueError):
            pass
    return waited


def crate_of(cmdline):
    """The crate a rustc command line builds."""
    # A command line too long for Windows (32,767 characters) goes into a file,
    # one argument a line, which cargo keeps until rustc ends.
    if len(cmdline) == 2 and cmdline[1].startswith("@"):
        try:
            with open(cmdline[1][1:], encoding="utf-8") as f:
                cmdline = f.read().splitlines()
        except (OSError, ValueError):
            return ""
    for i, word in enumerate(cmdline):
        if word == "--crate-name" and i + 1 < len(cmdline):
            return cmdline[i + 1]
    return ""


def label(name, crate):
    return f"{name} ({crate})" if crate else name


class Table:
    """A CSV file, written out after every row: the job may be killed."""

    def __init__(self, path, columns):
        self.file = open(path, "w", newline="", encoding="utf-8", errors="replace")
        self.writer = csv.DictWriter(self.file, columns, restval="")
        self.writer.writeheader()
        self.file.flush()

    def rows(self, rows):
        self.writer.writerows(rows)
        self.file.flush()

    def close(self):
        self.file.close()


class Processes:
    """The busiest processes since the last look."""

    COLUMNS = ["time", "pid", "ppid", "name", "crate", "cpu_percent", "rss_bytes",
               "read_bytes_per_s", "write_bytes_per_s", "top_by"]

    def __init__(self):
        self.before = {}
        self.names = {}
        self.at = None

    def sample(self, now, clock):
        seconds = clock - self.at if self.at is not None else None
        seen, rows = {}, []
        for p in psutil.process_iter():
            if p.pid == 0:  # Windows counts idle time as this process's.
                continue
            try:
                with p.oneshot():
                    key = (p.pid, p.create_time())
                    if key not in self.names:
                        self.names[key] = [p.name(), None, p.ppid()]
                    times = p.cpu_times()
                    rss = p.memory_info().rss
                    # macOS has no io_counters at all.
                    io = attempt(lambda: p.io_counters())
            except (psutil.Error, OSError):
                continue
            # FreeBSD counts operations only and gives -1 for bytes.
            read, written = ((io.read_bytes, io.write_bytes) if io and io.read_bytes >= 0
                             else (None, None))
            seen[key] = (times.user + times.system, read, written)
            row = {"time": now, "pid": p.pid, "rss_bytes": rss, "key": key, "process": p,
                   "cpu_percent": 0.0}
            if seconds:
                # A process that is new since the last look did all it did since.
                cpu, r, w = self.before.get(key, (0.0, 0, 0))
                row["cpu_percent"] = round(max(0.0, seen[key][0] - cpu) / seconds * 100, 1)
                if read is not None:
                    row["read_bytes_per_s"] = int(max(0, read - (r or 0)) / seconds)
                    row["write_bytes_per_s"] = int(max(0, written - (w or 0)) / seconds)
            rows.append(row)
        self.before, self.at = seen, clock
        self.names = {k: v for k, v in self.names.items() if k in seen}
        return self.busiest(rows)

    def busiest(self, rows):
        ranks = {"cpu": lambda r: r["cpu_percent"], "memory": lambda r: r["rss_bytes"],
                 "disk": lambda r: r.get("read_bytes_per_s", 0) + r.get("write_bytes_per_s", 0)}
        why = {}
        for name, rank in ranks.items():
            for r in sorted(rows, key=rank, reverse=True)[:TOP]:
                if rank(r) > 0:
                    why.setdefault(r["key"], []).append(name)
        top = []
        for r in rows:
            key, p = r.pop("key"), r.pop("process")
            if key not in why:
                continue
            known = self.names[key]
            if known[1] is None:
                compiler = known[0].lower().removesuffix(".exe") in COMPILERS
                known[1] = crate_of(attempt(p.cmdline, []) or []) if compiler else ""
            r.update(name=known[0], crate=known[1], ppid=known[2], top_by=" ".join(why[key]))
            top.append(r)
        return sorted(top, key=lambda r: r["rss_bytes"], reverse=True)


class System:
    """The whole machine: what it holds now, and what it did since the last look."""

    def __init__(self):
        self.drives = drives()
        self.cores = psutil.cpu_count() or 1
        self.before = None

    def columns(self):
        return (["time", "job", "step", "cpu_percent", "cpu_user", "cpu_system", "cpu_iowait",
                 "cpu_steal", *(f"cpu{i}" for i in range(self.cores)), "load1",
                 "memory_total_bytes", "memory_used_bytes", "memory_available_bytes",
                 "swap_used_bytes", "swap_in_bytes_per_s", "swap_out_bytes_per_s",
                 "stalled_cpu_percent", "stalled_memory_percent", "stalled_io_percent"]
                + [f"{what}:{d}" for d in self.drives for what in ("disk_used_bytes", "disk_free_bytes")]
                + ["disk_read_bytes_per_s", "disk_write_bytes_per_s", "disk_reads_per_s",
                   "disk_writes_per_s", "disk_busy_percent", "net_received_bytes_per_s",
                   "net_sent_bytes_per_s", "processes"])

    def counters(self):
        return {"cpu": psutil.cpu_times(), "cores": psutil.cpu_times(percpu=True),
                "disk": attempt(psutil.disk_io_counters),
                "disks": attempt(lambda: psutil.disk_io_counters(perdisk=True)) or {},
                "net": attempt(psutil.net_io_counters), "swap": attempt(psutil.swap_memory),
                "pressure": pressure()}

    @staticmethod
    def shares(new, old):
        """The percentage of the time since old that went to each kind of work."""
        # Linux counts a guest's time in user and nice too.
        spent = {f: max(0.0, getattr(new, f) - getattr(old, f)) for f in new._fields
                 if f not in ("guest", "guest_nice")}
        whole = sum(spent.values())
        return {f: 100 * s / whole for f, s in spent.items()} if whole else {}

    def sample(self, now, clock):
        c = self.counters()
        memory = psutil.virtual_memory()
        row = {"time": now, "memory_total_bytes": memory.total,
               "memory_used_bytes": memory.total - memory.available,
               "memory_available_bytes": memory.available, "processes": len(psutil.pids())}
        load = attempt(psutil.getloadavg)
        if load:
            row["load1"] = round(load[0], 2)
        if c["swap"]:
            row["swap_used_bytes"] = c["swap"].used
        for d in self.drives:
            usage = attempt(lambda: shutil.disk_usage(d))
            if usage:
                # Not usage.used: a Mac's volumes share their space.
                row[f"disk_used_bytes:{d}"] = usage.total - usage.free
                row[f"disk_free_bytes:{d}"] = usage.free
        if self.before:
            self.since(row, c, *self.before, clock)
        self.before = (c, clock)
        return row

    def since(self, row, new, old, at, clock):
        seconds = max(clock - at, 1e-3)

        def rate(a, b):
            return int(max(0, a - b) / seconds)

        share = self.shares(new["cpu"], old["cpu"])
        if share:
            waiting = share.get("iowait", 0)
            row["cpu_percent"] = round(100 - share.get("idle", 0) - waiting, 1)
            row["cpu_user"] = round(share.get("user", 0) + share.get("nice", 0), 1)
            row["cpu_system"] = round(sum(share.get(k, 0) for k in (
                "system", "irq", "softirq", "interrupt", "dpc")), 1)
            for kind in ("iowait", "steal"):
                if kind in share:
                    row[f"cpu_{kind}"] = round(share[kind], 1)
        for i, (a, b) in enumerate(zip(new["cores"], old["cores"])):
            share = self.shares(a, b)
            if share and i < self.cores:
                row[f"cpu{i}"] = round(100 - share.get("idle", 0) - share.get("iowait", 0), 1)
        for what, waited in new["pressure"].items():
            if what in old["pressure"]:
                row[f"stalled_{what}_percent"] = round(
                    min(100.0, (waited - old["pressure"][what]) / seconds / 1e4), 1)
        if new["swap"] and old["swap"]:
            row["swap_in_bytes_per_s"] = rate(new["swap"].sin, old["swap"].sin)
            row["swap_out_bytes_per_s"] = rate(new["swap"].sout, old["swap"].sout)
        a, b = new["disk"], old["disk"]
        if a and b:
            row["disk_read_bytes_per_s"] = rate(a.read_bytes, b.read_bytes)
            row["disk_write_bytes_per_s"] = rate(a.write_bytes, b.write_bytes)
            row["disk_reads_per_s"] = rate(a.read_count, b.read_count)
            row["disk_writes_per_s"] = rate(a.write_count, b.write_count)
        busy = [d.busy_time - old["disks"][n].busy_time for n, d in new["disks"].items()
                if hasattr(d, "busy_time") and n in old["disks"]]
        if busy:
            row["disk_busy_percent"] = round(min(100.0, max(0, *busy, 0) / seconds / 10), 1)
        a, b = new["net"], old["net"]
        if a and b:
            row["net_received_bytes_per_s"] = rate(a.bytes_recv, b.bytes_recv)
            row["net_sent_bytes_per_s"] = rate(a.bytes_sent, b.bytes_sent)


class Peaks:
    """What the summary tells, kept up to date with every sample."""

    def __init__(self):
        self.samples = 0
        self.seconds = 0.0
        self.sums = {}
        self.highest = {}
        self.lowest = {}
        self.first = {}
        self.at_memory_peak = (None, [])
        self.largest = {}
        # Every unbroken wait for the disk, however short: start, end, job, step.
        self.waits = []
        self.waiting = False
        # Every sample that came late: start, end, seconds lost, job, step.
        self.gaps = []
        self.late = False

    def add(self, row, top, seconds):
        self.samples += 1
        self.seconds += seconds
        waiting = (row.get("stalled_io_percent", 0) > FREEZE_STALLED_PERCENT
                   and row.get("cpu_percent", 100) < FREEZE_CPU_PERCENT)
        if waiting and not self.waiting:
            # A sample tells of the time since the one before it.
            self.waits.append([row["time"] - seconds, row["time"], row.get("job", ""), row.get("step", "")])
        elif waiting:
            self.waits[-1][1] = row["time"]
        self.waiting = waiting
        lost = seconds - SAMPLE_SECONDS
        self.late = lost >= GAP_SECONDS
        if self.late:
            self.gaps.append((row["time"] - seconds, row["time"], lost, row.get("job", ""), row.get("step", "")))
        for k, v in row.items():
            if not isinstance(v, (int, float)) or k == "time":
                continue
            self.first.setdefault(k, v)
            self.sums[k] = self.sums.get(k, 0) + v * seconds
            if k == "memory_used_bytes" and v > self.highest.get(k, -1):
                self.at_memory_peak = (row.get("step"), top[:3])
            self.highest[k] = max(v, self.highest.get(k, v))
            self.lowest[k] = min(v, self.lowest.get(k, v))
        for p in top:
            if p["rss_bytes"] > self.largest.get("rss_bytes", 0):
                self.largest = p

    def average(self, k):
        return self.sums.get(k, 0) / self.seconds if self.seconds else 0

    def freezes(self):
        """The waits long enough to count: start, end, job, step, and whether
        it was still going at the last sample."""
        return [(*w, self.waiting and w is self.waits[-1]) for w in self.waits
                if w[1] - w[0] >= FREEZE_SECONDS]

    def stalls(self):
        """The times the machine barely ran, without the disk freezes: start,
        end, seconds lost, job, step, and whether it was still going at the
        last sample."""
        freezes = self.freezes()
        found = []
        for gap in self.gaps:
            start, end, lost, job, step = gap
            if any(start < f[1] and end > f[0] for f in freezes):
                continue
            going = self.late and gap is self.gaps[-1]
            if found and start - found[-1][1] < STALL_BREAK:
                found[-1][1:3] = end, found[-1][2] + lost
                found[-1][5] = going
            else:
                found.append([start, end, lost, job, step, going])
        return [tuple(s) for s in found if s[2] >= STALL_SECONDS]


def cpu_model():
    if sys.platform.startswith("linux"):
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
        # An arm64 kernel gives numbers only, which lscpu has the names for.
        shown = subprocess.run(["lscpu"], capture_output=True, text=True,
                               env={**os.environ, "LC_ALL": "C"}).stdout
        for line in shown.splitlines():
            if line.strip().lower().startswith("model name:"):
                return line.split(":", 1)[1].strip()
    elif sys.platform == "win32":
        import winreg
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE,
                            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
            return winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
    else:
        name = {"darwin": "machdep.cpu.brand_string"}.get(sys.platform, "hw.model")
        return subprocess.run(["sysctl", "-n", name], capture_output=True, text=True).stdout.strip()
    return ""


def machine():
    env = os.environ
    return {"system": platform.system(), "release": platform.release(), "machine": platform.machine(),
            "cpu": attempt(cpu_model, "") or platform.processor(), "cores": psutil.cpu_count(),
            "physical_cores": attempt(lambda: psutil.cpu_count(logical=False)),
            "memory_bytes": psutil.virtual_memory().total,
            "swap_bytes": attempt(lambda: psutil.swap_memory().total),
            "drives": {d: attempt(lambda: shutil.disk_usage(d).total) for d in drives()},
            # Set on GitHub: the runner image, which run this is, and the runner.
            # GITHUB_JOB is the same for every job of a matrix; the run, its
            # attempt and the runner's name together tell which job it was.
            **{k.lower(): env[k] for k in ("ImageOS", "ImageVersion", "GITHUB_WORKFLOW", "GITHUB_JOB",
                                           "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SHA",
                                           "GITHUB_REF", "RUNNER_NAME") if env.get(k)}}


def folder_sizes(root, deadline):
    """The bytes under root by folder, three levels deep, and the programs in
    it. A file with several names (cargo links its results) counts once. The
    last value says whether the walk finished in time."""
    sizes, programs, linked, todo = {"": 0}, {}, set(), [("", root)]
    while todo:
        if time.monotonic() > deadline:
            return sizes, programs, False
        rel, path = todo.pop()
        try:
            entries = list(os.scandir(path))
        except OSError:
            continue
        for e in entries:
            name = f"{rel}/{e.name}" if rel else e.name
            try:
                if e.is_dir(follow_symlinks=False):
                    todo.append((name, e.path))
                    continue
                st = e.stat(follow_symlinks=False)
            except OSError:
                continue
            folder = rel.rsplit("/", 1)[-1]
            if folder == "distrib" or (e.name in PROGRAMS and folder != "deps"):
                programs[name] = st.st_size
            if st.st_nlink > 1 and st.st_ino:
                if (st.st_dev, st.st_ino) in linked:
                    continue
                linked.add((st.st_dev, st.st_ino))
            parts = rel.split("/") if rel else []
            for depth in range(min(len(parts), 3) + 1):
                key = "/".join(parts[:depth])
                sizes[key] = sizes.get(key, 0) + st.st_size
    return sizes, programs, True


def measure_sizes(out):
    deadline = time.monotonic() + WALK_SECONDS
    cargo = os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo")
    rows = []
    for what, root in (("target", target_dir()), ("cargo", os.path.join(cargo, "registry"))):
        if not os.path.isdir(root):
            continue
        sizes, programs, whole = folder_sizes(root, deadline)
        # Folders under 10 MB say nothing.
        rows += [{"kind": what, "path": k or ".", "bytes": v, "complete": whole}
                 for k, v in sorted(sizes.items()) if not k or v >= 10 * 2**20]
        rows += [{"kind": "program", "path": k, "bytes": v, "complete": True}
                 for k, v in sorted(programs.items())]
    table = Table(os.path.join(out, "sizes.csv"), ["kind", "path", "bytes", "complete"])
    table.rows(rows)
    table.close()
    return rows


def unit_data(html):
    """The build times in a report of cargo build --timings."""
    mark = "const UNIT_DATA = "
    at = html.find(mark)
    return json.JSONDecoder().raw_decode(html, at + len(mark))[0] if at >= 0 else []


def collect_crates(out, began):
    rows = []
    for target in (target_dir(), os.path.join(ROOT, "web", "target"), os.path.join(ROOT, "fuzz", "target")):
        folder = os.path.join(target, "cargo-timings")
        for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
            path = os.path.join(folder, name)
            # cargo-timing.html is a copy of the newest.
            if not name.startswith("cargo-timing-") or os.path.getmtime(path) < began:
                continue
            with open(path, encoding="utf-8") as f:
                units = unit_data(f.read())
            rows += [{"build": name.removeprefix("cargo-timing-").removesuffix(".html"),
                      "crate": u.get("name"), "version": u.get("version"),
                      "target": (u.get("target") or "").strip(), "start": u.get("start"),
                      "seconds": u.get("duration")} for u in units]
    if rows:
        table = Table(os.path.join(out, "crates.csv"),
                      ["build", "crate", "version", "target", "start", "seconds"])
        table.rows(rows)
        table.close()
    return rows


def collect_tests(out, began):
    rows = []
    folder = os.path.join(target_dir(), "nextest")
    for profile in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        path = os.path.join(folder, profile, "junit.xml")
        if not os.path.isfile(path) or os.path.getmtime(path) < began:
            continue
        for case in ElementTree.parse(path).getroot().iter("testcase"):
            bad = case.find("failure") is not None or case.find("error") is not None
            rows.append({"profile": profile, "binary": case.get("classname"), "test": case.get("name"),
                         "seconds": case.get("time"), "result": "failed" if bad else "passed"})
    if rows:
        table = Table(os.path.join(out, "tests.csv"), ["profile", "binary", "test", "seconds", "result"])
        table.rows(rows)
        table.close()
    return rows


def gib(n):
    return f"{n / GIB:.1f} GiB"


def mib(n):
    return f"{n / 2**20:.0f} MiB"


def command_of(step):
    """A step and its command, cut to fit a table on the run's page."""
    command = step["command"].replace("|", "\\|")
    command = command if len(command) <= 80 else command[:77] + "..."
    return f"{step['step']}: `{command}`"


def times_table(head, going_text, found, steps):
    """A table of start, end, seconds, job, step and whether it was still
    going at the end, or nothing when none were found."""
    if not found:
        return []
    lines = ["", head, "| --- | --- | --- |"]
    for start, end, seconds, job, step, going in found:
        ran = [s for s in steps if s["step"] == step and s.get("job", job) == job]
        clock = [time.strftime("%H:%M:%S", time.gmtime(t)) for t in (start, end)]
        lines.append(f"| {clock[0]} to {clock[1]}{f', {going_text} when the job ended' if going else ''} | "
                     f"{seconds} | {command_of(ran[0]) if ran else step} |")
    return lines


def freeze_lines(facts, steps):
    """The disk freezes, and the other times the machine barely ran."""
    def found(times, seconds):
        return [(t["start"], t["end"], seconds(t), t["job"], t["step"], t["still_going"]) for t in times]

    return (times_table("| Disk freezes (UTC) | Seconds | Step |", "still frozen",
                        found(facts["freezes"], lambda t: f"{t['end'] - t['start']:.0f}"), steps)
            + times_table("| Stalls (UTC) | Seconds lost | Step |", "still stalled",
                          found(facts["stalls"],
                                lambda t: f"{t['seconds_lost']:.0f} of {t['end'] - t['start']:.0f}"), steps))


def facts(peaks, sizes, own):
    """What the summary tells, as numbers: summary.json, and what the Markdown
    is written from, so the two cannot disagree. Without what machine.json
    and steps.csv hold. Bytes, seconds, and times as seconds since 1970."""
    def by_name(p):
        # Not the process's number or its time: the name is what one compares.
        return {k: p.get(k) for k in ("name", "crate", "rss_bytes")}

    # A drive's columns are named after it (disk_free_bytes:/), so they get a
    # list of their own. Not each core (cpu0, cpu1, ...): a machine has as
    # many as it has, and system.csv tells of them.
    columns = sorted(k for k in peaks.highest if ":" not in k and not re.fullmatch(r"cpu\d+", k))
    step, top = peaks.at_memory_peak
    return {
        "version": 1,
        "seconds": peaks.seconds,
        "samples": peaks.samples,
        "peak": {k: peaks.highest[k] for k in columns},
        "average": {k: peaks.average(k) for k in columns},
        "total": {k.removesuffix("_per_s"): int(peaks.sums[k]) for k in columns if k.endswith("_bytes_per_s")},
        "drives": [{"drive": drive, "least_free_bytes": peaks.lowest[k],
                    "grown_bytes": peaks.highest[f"disk_used_bytes:{drive}"] - peaks.first[f"disk_used_bytes:{drive}"]}
                   for k in sorted(peaks.lowest) if k.startswith("disk_free_bytes:")
                   for drive in [k.split(":", 1)[1]]],
        "at_memory_peak": {"step": step or "", "processes": [by_name(p) for p in top]},
        "largest_process": by_name(peaks.largest) if peaks.largest else None,
        "freezes": [{"start": start, "end": end, "job": job, "step": step, "still_going": going}
                    for start, end, job, step, going in peaks.freezes()],
        "stalls": [{"start": start, "end": end, "seconds_lost": lost, "job": job, "step": step,
                    "still_going": going} for start, end, lost, job, step, going in peaks.stalls()],
        "sizes": {r["kind"]: {"bytes": r["bytes"], "complete": bool(r["complete"])}
                  for r in sizes if r["path"] == "." and r["kind"] in ("target", "cargo")},
        "monitor_cpu_seconds": own,
    }


def as_json(value):
    """value as JSON text, a fraction cut to a thousandth."""
    def plain(v):
        if isinstance(v, dict):
            return {k: plain(x) for k, x in v.items()}
        if isinstance(v, (list, tuple)):
            return [plain(x) for x in v]
        if isinstance(v, float):
            # JSON has no NaN and no infinity.
            return round(v, 3) if v == v and abs(v) != float("inf") else None
        return v

    return json.dumps(plain(value), indent=1, allow_nan=False) + "\n"


def summary(info, peaks, steps, sizes, own):
    """The peaks as Markdown, for the run's page."""
    return markdown(info, facts(peaks, sizes, own), steps)


def markdown(info, facts, steps):
    """facts as Markdown."""
    high, average, total = facts["peak"], facts["average"], facts["total"]
    title = " ".join(str(info.get(k)) for k in ("system", "machine") if info.get(k))
    job, runner = info.get("github_job"), info.get("runner_name")
    # The runner, because a disk freeze or little memory belongs to a machine.
    lines = [f"### Machine use: {title}{f', {job}' if job else ''}{f' on {runner}' if runner else ''}", "",
             f"{info['cpu']}, {info['cores']} cores, {gib(info['memory_bytes'])} memory, "
             f"{facts['seconds'] / 60:.1f} minutes", "", "| | Peak | Average |", "| --- | --- | --- |"]
    used = high.get("memory_used_bytes", 0)
    lines.append(f"| Memory | {gib(used)} ({100 * used / info['memory_bytes']:.0f}%) | "
                 f"{gib(average.get('memory_used_bytes', 0))} |")
    lines.append(f"| Swap | {gib(high.get('swap_used_bytes', 0))} | {gib(average.get('swap_used_bytes', 0))} |")
    lines.append(f"| CPU | {high.get('cpu_percent', 0):.0f}% | {average.get('cpu_percent', 0):.0f}% |")
    for what in ("read", "write"):
        k = f"disk_{what}_bytes_per_s"
        lines.append(f"| Disk {what} | {mib(high.get(k, 0))}/s | {mib(average.get(k, 0))}/s "
                     f"({gib(total.get(f'disk_{what}_bytes', 0))} in all) |")
    for what, text in (("cpu", "the CPU"), ("memory", "memory"), ("io", "the disk")):
        k = f"stalled_{what}_percent"
        if k in high:
            lines.append(f"| Time stuck waiting for {text} | {high[k]:.0f}% | {average[k]:.0f}% |")
    lines.append("")
    for d in facts["drives"]:
        lines.append(f"- Disk {d['drive']}: at least {gib(d['least_free_bytes'])} free; "
                     f"the job took up to {gib(d['grown_bytes'])}")
    step, top = facts["at_memory_peak"]["step"], facts["at_memory_peak"]["processes"]
    if top:
        names = ", ".join(f"{label(p['name'], p['crate'])} {gib(p['rss_bytes'])}" for p in top)
        lines.append(f"- At the memory peak{f', in step {step}' if step else ''}: {names}")
    if facts["largest_process"]:
        p = facts["largest_process"]
        lines.append(f"- Largest process: {label(p['name'], p['crate'])}, {gib(p['rss_bytes'])}")
    for kind, text in (("target", "the build folder"), ("cargo", "the cargo cache")):
        if kind in facts["sizes"]:
            size = facts["sizes"][kind]
            lines.append(f"- Size of {text}: {'' if size['complete'] else 'over '}{gib(size['bytes'])}")
    lines.append(f"- The monitor itself: {facts['monitor_cpu_seconds']:.1f} s of CPU time, "
                 f"{facts['samples']} samples")
    lines += freeze_lines(facts, steps)
    longest = sorted(steps, key=lambda s: float(s["seconds"]), reverse=True)[:5]
    if longest:
        lines += ["", "| Longest steps | Minutes | Cores busy | Largest process |", "| --- | --- | --- | --- |"]
        for s in longest:
            size = gib(int(s["max_process_bytes"])) if s.get("max_process_bytes") else ""
            lines.append(f"| {command_of(s)} | {float(s['seconds']) / 60:.1f} | "
                         f"{s.get('cores_busy', '')} | {size} |")
    return "\n".join(lines) + "\n\n"


def read_steps(out):
    try:
        with open(os.path.join(out, "steps.csv"), newline="", encoding="utf-8") as f:
            return list(csv.DictReader(f))
    except OSError:
        return []


def current_step(out):
    """The job and the step tools/ci.sh is in, from the file it keeps."""
    try:
        with open(os.path.join(out, "step"), encoding="utf-8") as f:
            job, _, step = f.read().strip().partition(" ")
            return job, step
    except OSError:
        return "", ""


def clear(out):
    """Removes what an earlier run left in out."""
    os.makedirs(out, exist_ok=True)
    for name in FILES:
        attempt(lambda: os.remove(os.path.join(out, name)))


def record(out, parent, log):
    began = time.time()
    info = machine()
    with open(os.path.join(out, "machine.json"), "w", encoding="utf-8") as f:
        json.dump(info, f, indent=1)
    system, processes, peaks = System(), Processes(), Peaks()
    system_table = Table(os.path.join(out, "system.csv"), system.columns())
    process_table = Table(os.path.join(out, "processes.csv"), Processes.COLUMNS)
    stop = os.path.join(out, "stop")
    clock = last = time.monotonic()
    next_log, next_processes, top, warned = clock + LOG_SECONDS, clock, [], False
    while not os.path.exists(stop) and (parent is None or psutil.pid_exists(parent)):
        now = round(time.time(), 2)
        row = system.sample(now, clock)
        row["job"], row["step"] = current_step(out)
        if clock >= next_processes:
            try:
                top = processes.sample(now, clock)
                process_table.rows(top)
            except Exception as e:  # The machine's own numbers go on.
                top = []
                if not warned:
                    print(f"ci-monitor: no processes: {type(e).__name__}: {e}", file=sys.stderr, flush=True)
                warned = True
            # Where a look at every process is slow, look less often: it may
            # take a tenth of one core.
            next_processes = clock + 10 * (time.monotonic() - clock)
        system_table.rows([row])
        peaks.add(row, top, clock - last)
        if log and clock >= next_log:
            next_log = clock + LOG_SECONDS
            free = min((v for k, v in row.items() if k.startswith("disk_free_bytes:")), default=0)
            most = f"; largest {label(top[0]['name'], top[0]['crate'])} {gib(top[0]['rss_bytes'])}" if top else ""
            print(f"[ci-monitor] cpu {row.get('cpu_percent', 0):.0f}%, memory {gib(row['memory_used_bytes'])} "
                  f"of {gib(row['memory_total_bytes'])}, disk {gib(free)} free{most}",
                  file=sys.stderr, flush=True)
        last = clock
        time.sleep(max(0.05, clock + SAMPLE_SECONDS - time.monotonic()))
        clock = time.monotonic()
    system_table.close()
    process_table.close()
    own = sum(psutil.Process().cpu_times()[:2])
    sizes = []
    for collect in (measure_sizes, lambda o: collect_crates(o, began), lambda o: collect_tests(o, began)):
        try:
            rows = collect(out)
            sizes = sizes or rows
        except Exception as e:  # The other files are still worth having.
            print(f"ci-monitor: {type(e).__name__}: {e}", file=sys.stderr, flush=True)
    told = facts(peaks, sizes, own)
    with open(os.path.join(out, "summary.json"), "w", encoding="utf-8") as f:
        f.write(as_json(told))
    with open(os.path.join(out, "summary.md"), "w", encoding="utf-8") as f:
        f.write(markdown(info, told, read_steps(out)))
    with open(os.path.join(out, "done"), "w"):
        pass


def start(out):
    clear(out)
    kw = ({"creationflags": subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP}
          if sys.platform == "win32" else {"start_new_session": True})
    with open(os.path.join(out, "monitor.log"), "w") as f:
        p = subprocess.Popen([sys.executable, os.path.abspath(__file__), "record", "--out", out],
                             stdin=subprocess.DEVNULL, stdout=f, stderr=f, **kw)
    with open(os.path.join(out, "pid"), "w") as f:
        f.write(str(p.pid))
    print(f"ci-monitor: process {p.pid} writes to {out}")


def stop(out):
    if not os.path.exists(os.path.join(out, "system.csv")):
        print(f"ci-monitor: nothing was recorded in {out}")
        return
    with open(os.path.join(out, "stop"), "w"):
        pass
    with open(os.path.join(out, "pid")) as f:
        pid = int(f.read())
    deadline = time.monotonic() + WALK_SECONDS + 40
    while not os.path.exists(os.path.join(out, "done")):
        running = psutil.pid_exists(pid)
        if not running and os.path.exists(os.path.join(out, "done")):
            break
        if not running or time.monotonic() > deadline:
            print("ci-monitor: it " + ("did not end in time" if running else "died")
                  + "; the files it wrote are there, the summary is not")
            with open(os.path.join(out, "monitor.log"), encoding="utf-8", errors="replace") as f:
                print(f.read())
            return
        time.sleep(0.2)
    with open(os.path.join(out, "summary.md"), encoding="utf-8") as f:
        text = f.read()
    print(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)


def main(argv):
    parser = argparse.ArgumentParser(usage=__doc__.split("usage: ", 1)[1].split("\n\n", 1)[0],
                                     description=__doc__.split("\n\n", 2)[2],
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["record", "start", "stop"])
    parser.add_argument("--out", required=True)
    parser.add_argument("--parent", type=int)
    parser.add_argument("--log", action="store_true")
    args = parser.parse_args(argv)
    out = os.path.abspath(args.out)
    if sys.platform == "win32":
        # The run's page and the log are UTF-8, a Windows pipe is not.
        sys.stdout.reconfigure(encoding="utf-8")
    if args.what == "record":
        record(out, args.parent, args.log)
    elif args.what == "start":
        start(out)
    else:
        stop(out)


if __name__ == "__main__":
    main(sys.argv[1:])
