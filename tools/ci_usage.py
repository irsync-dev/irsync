"""What each command of tools/ci.py used, as the system counted it, and the
monitor that samples the machine beside them (tools/ci-monitor.py). A module
of ci.py, not a program.

It measures only when IRSYNC_CI_MONITOR=1 is set, as the workflows do. What
goes wrong here never fails a run: it says so once and the commands go on.
"""
import csv
import ctypes
import os
import signal
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
COLUMNS = ["step", "job", "command", "start", "end", "seconds", "exit_code", "signal", "user_seconds",
           "system_seconds", "cores_busy", "max_process_bytes", "max_group_bytes", "page_faults",
           "page_faults_from_disk", "read_operations", "write_operations", "read_bytes", "write_bytes",
           "switches_waiting", "switches_pushed_off", "processes"]
# The monitor takes up to 20 s to measure the build folders at the end.
STOP_SECONDS = 60
# Jobs that build with packaging/dist/build.py, which takes this to add
# --timings itself. Not the others: their tests check build.py's commands.
TIMED_BUILDS = ("release-build", "freebsd-build", "freebsd-cross")


class Accounting(ctypes.Structure):
    """JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION"""
    _fields_ = [("user", ctypes.c_int64), ("kernel", ctypes.c_int64),
                ("period_user", ctypes.c_int64), ("period_kernel", ctypes.c_int64),
                ("page_faults", ctypes.c_uint32), ("processes", ctypes.c_uint32),
                ("active", ctypes.c_uint32), ("terminated", ctypes.c_uint32),
                ("reads", ctypes.c_uint64), ("writes", ctypes.c_uint64), ("others", ctypes.c_uint64),
                ("read_bytes", ctypes.c_uint64), ("write_bytes", ctypes.c_uint64),
                ("other_bytes", ctypes.c_uint64)]


class Limits(ctypes.Structure):
    """JOBOBJECT_EXTENDED_LIMIT_INFORMATION; only the peaks matter here."""
    _fields_ = [("process_time", ctypes.c_int64), ("job_time", ctypes.c_int64),
                ("flags", ctypes.c_uint32), ("min_set", ctypes.c_size_t), ("max_set", ctypes.c_size_t),
                ("active_limit", ctypes.c_uint32), ("affinity", ctypes.c_size_t),
                ("priority", ctypes.c_uint32), ("scheduling", ctypes.c_uint32),
                ("io", ctypes.c_uint64 * 6), ("process_memory", ctypes.c_size_t),
                ("job_memory", ctypes.c_size_t), ("peak_process", ctypes.c_size_t),
                ("peak_job", ctypes.c_size_t)]


class JobObject:
    """A Windows job object: it counts a process and all it starts. It sets
    no limits, so it changes nothing for them. What the process starts before
    it is added, in its first microseconds, would be missed."""

    def __init__(self, process):
        k = self.kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateJobObjectW.restype = ctypes.c_void_p
        k.CreateJobObjectW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p]
        k.AssignProcessToJobObject.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        k.QueryInformationJobObject.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p,
                                                ctypes.c_uint32, ctypes.c_void_p]
        k.CloseHandle.argtypes = [ctypes.c_void_p]
        self.handle = k.CreateJobObjectW(None, None)
        if not self.handle or not k.AssignProcessToJobObject(self.handle, int(process._handle)):
            raise ctypes.WinError(ctypes.get_last_error())

    def query(self, number, info):
        if not self.kernel.QueryInformationJobObject(self.handle, number, ctypes.byref(info),
                                                     ctypes.sizeof(info), None):
            raise ctypes.WinError(ctypes.get_last_error())
        return info

    def usage(self):
        a, l = self.query(8, Accounting()), self.query(9, Limits())
        self.kernel.CloseHandle(self.handle)
        return {"user_seconds": a.user / 1e7, "system_seconds": a.kernel / 1e7,
                "page_faults": a.page_faults, "processes": a.processes,
                "read_operations": a.reads, "write_operations": a.writes,
                "read_bytes": a.read_bytes, "write_bytes": a.write_bytes,
                "max_process_bytes": l.peak_process, "max_group_bytes": l.peak_job}


def unix_usage(r):
    """A command's rusage, which covers the children it waited for. Its
    largest process is not the sum of those that ran side by side."""
    return {"user_seconds": r.ru_utime, "system_seconds": r.ru_stime,
            # macOS counts bytes, the others KiB.
            "max_process_bytes": r.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
            "page_faults": r.ru_minflt, "page_faults_from_disk": r.ru_majflt,
            "read_operations": r.ru_inblock, "write_operations": r.ru_oublock,
            "switches_waiting": r.ru_nvcsw, "switches_pushed_off": r.ru_nivcsw}


def with_timings(cmd):
    """The command with cargo's --timings, where cargo builds: a report of the
    build time of each crate in target/cargo-timings."""
    for words in (["cargo", "nextest", "run"], ["cargo", "build"], ["cargo", "clippy"], ["cargo", "test"]):
        if cmd[:len(words)] == words:
            return [*words, "--timings", *cmd[len(words):]]
    return cmd


def signal_name(returncode):
    if returncode >= 0:
        return ""
    try:
        return signal.Signals(-returncode).name
    except ValueError:
        return str(-returncode)


class Monitor:
    def __init__(self, out):
        self.out = out
        self.job = ""
        self.count = 0
        self.process = None
        self.warned = False
        os.makedirs(out, exist_ok=True)
        for name in ("system.csv", "processes.csv", "crates.csv", "tests.csv", "sizes.csv",
                     "machine.json", "summary.md", "summary.json", "stop", "done"):
            if os.path.exists(os.path.join(out, name)):
                os.remove(os.path.join(out, name))
        with open(os.path.join(out, "steps.csv"), "w", newline="", encoding="utf-8") as f:
            csv.writer(f).writerow(COLUMNS)
        self.note()
        cmd = ["uv", "run", "--quiet", "--script", os.path.join(HERE, "ci-monitor.py"), "record",
               "--out", out, "--parent", str(os.getpid())]
        if os.environ.get("GITHUB_ACTIONS") == "true":
            cmd.append("--log")
        self.process = subprocess.Popen(cmd, stdin=subprocess.DEVNULL)

    def warn(self, e):
        if not self.warned:
            print(f"ci.sh: the monitor failed, the run goes on: {type(e).__name__}: {e}",
                  file=sys.stderr, flush=True)
        self.warned = True

    def note(self):
        """Tells the monitor which job and step the run is in."""
        path = os.path.join(self.out, "step")
        try:
            with open(path, "w", encoding="utf-8") as f:
                f.write(f"{self.job} {self.count or ''}\n")
        except OSError as e:  # On Windows, while the monitor reads it.
            if not isinstance(e, PermissionError):
                self.warn(e)

    def start_job(self, job):
        self.job = job
        self.note()
        if job in TIMED_BUILDS:
            os.environ["IRSYNC_CARGO_TIMINGS"] = "1"
        else:
            os.environ.pop("IRSYNC_CARGO_TIMINGS", None)

    def run(self, cmd, **kw):
        """As subprocess.run(cmd, **kw).returncode, and a line in steps.csv."""
        self.count += 1
        self.note()
        start, clock = time.time(), time.monotonic()
        p = subprocess.Popen(with_timings(cmd), **kw)
        used = {}
        try:
            if sys.platform == "win32":
                try:
                    counted = JobObject(p)
                except Exception as e:
                    counted = None
                    self.warn(e)
                p.wait()
                if counted:
                    try:
                        used = counted.usage()
                    except Exception as e:
                        self.warn(e)
            else:
                _, status, usage = os.wait4(p.pid, 0)
                p.returncode = os.waitstatus_to_exitcode(status)
                used = unix_usage(usage)
        except BaseException:
            # As subprocess.run does, on Ctrl-C.
            p.kill()
            p.wait()
            raise
        try:
            self.write(cmd, start, time.monotonic() - clock, p.returncode, used)
        except Exception as e:
            self.warn(e)
        return p.returncode

    def write(self, cmd, start, seconds, returncode, used):
        busy = used.get("user_seconds", 0) + used.get("system_seconds", 0)
        row = {"step": self.count, "job": self.job, "command": " ".join(cmd), "start": round(start, 2),
               "end": round(start + seconds, 2), "seconds": round(seconds, 2), "exit_code": returncode,
               "signal": signal_name(returncode) if sys.platform != "win32" else "", **used}
        for k in ("user_seconds", "system_seconds"):
            if k in row:
                row[k] = round(row[k], 2)
        if used and seconds > 0:
            row["cores_busy"] = round(busy / seconds, 2)
        with open(os.path.join(self.out, "steps.csv"), "a", newline="", encoding="utf-8") as f:
            csv.DictWriter(f, COLUMNS, restval="").writerow(row)

    def stop(self):
        """Ends the monitor and puts its summary on the run's page."""
        try:
            with open(os.path.join(self.out, "stop"), "w"):
                pass
            try:
                self.process.wait(STOP_SECONDS)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                raise
            print(f"ci.sh: what the run used of the machine is in {self.out}", flush=True)
            page = os.environ.get("GITHUB_STEP_SUMMARY")
            if page:
                with open(os.path.join(self.out, "summary.md"), encoding="utf-8") as f:
                    text = f.read()
                with open(page, "a", encoding="utf-8") as f:
                    f.write(text)
        except Exception as e:
            self.warn(e)


def folder():
    """Where the files go: IRSYNC_CI_MONITOR_DIR, or on GitHub a folder the
    workflows upload, or one in the build folder."""
    given = os.environ.get("IRSYNC_CI_MONITOR_DIR")
    if given:
        return os.path.abspath(given)
    if os.environ.get("GITHUB_ACTIONS") == "true":
        return os.path.join(os.environ.get("RUNNER_TEMP") or tempfile.gettempdir(), "ci-monitor")
    return os.path.abspath(os.path.join(os.environ.get("CARGO_TARGET_DIR") or "target", "ci-monitor"))


def start():
    """The monitor, started, or None when it is off or does not start. The
    commands do not see the switch: the tests run tools/ci.sh themselves."""
    if os.environ.pop("IRSYNC_CI_MONITOR", "") != "1":
        return None
    try:
        return Monitor(folder())
    except Exception as e:
        print(f"ci.sh: no monitor, the run goes on: {type(e).__name__}: {e}", file=sys.stderr, flush=True)
        return None
