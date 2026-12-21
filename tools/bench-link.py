#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""A repeatable benchmark of a push over a real link: irsync against rsync
over ssh and tar|nc, on the same tree, to the same place.

Usage:
  tools/bench-link.sh init [--ssh DEST] [--port N] SOURCE HOST DEST
  tools/bench-link.sh rsync  [-n RUNS] [--timeout SECONDS]
  tools/bench-link.sh tar_nc [-n RUNS] [--timeout SECONDS]
  tools/bench-link.sh irsync [-n RUNS] [--timeout SECONDS] [--label TEXT] [--irsync BIN] [--pair] [-- FLAGS...]
  tools/bench-link.sh show [SESSION]
  tools/bench-link.sh sessions

init starts a session: it saves SOURCE (a local directory), HOST (a server
irsync has paired with, also the ssh destination unless --ssh names another)
and DEST (a path on HOST; a relative one is under the home directory there),
and takes a snapshot of the environment on both machines: the kernel, the
network buffer limits, and the network card towards the other machine and
its MTU.

rsync, tar_nc and irsync each push SOURCE to DEST RUNS times (default 1) and
add one row per run to the session. Record the baselines you want once, then
run irsync as often as you change its code, flags or config. Each command
first takes the snapshot again and stops when it differs from the session's:
a changed environment needs a new session (init). It also stops when SOURCE
no longer has the entries and bytes it had.

Every run empties DEST first (it does not delete it: a deleted export
directory breaks irsync's automatic export, #374), and afterwards checks that
DEST has as many entries and bytes as SOURCE. A run that takes longer than
--timeout (default 3600 seconds) is stopped and recorded as incomplete. For
each run it records the wall
time; the client's CPU time, that of the programs it starts for the push
(rsync and its ssh, tar and nc, irsync); the server's CPU time, that of all
processes of the user there (systemd's user-UID.slice: the ssh session, rsync,
tar, nc and the irsync daemon, a systemd user service, and processes that
ended during the run too; "-" without that group); the bytes the client's
network card sent and received; and the UDP buffer drops on each machine. The
bytes and drops come from /proc on Linux (RcvbufErrors and SndbufErrors, IPv4
and IPv6) and from netstat on macOS (drops for full socket buffers); elsewhere
they are "-". Keep both machines quiet while it runs, and run nothing else as
that user on the server. The client needs sh, ssh,
tar and, for tar_nc, nc; the server needs sh and the same tools, and no
Python.

irsync runs BIN (default: target/release/irsync of this checkout) as
  BIN -a FLAGS... SOURCE/ HOST:DEST/
and stops when the server's ~/.local/bin/irsync is another build; --pair runs
"BIN pair --yes HOST" first, which installs this build there and restarts the
daemon without asking, also when the server runs an older irsync. The label (default: the commit and the flags) names the row group in
show.

tar_nc listens with "nc -l ADDRESS PORT" on HOST (port 5201 unless --port
says otherwise), or "nc -l -p PORT -s ADDRESS" for a netcat that wants that,
and connects to that address: the one HOST's ssh server sees, IPv4 or IPv6.
The listener says it is ready once ss or netstat shows the port listening,
and refuses a port that is already in use. The port must be open between
the two machines. However a run ends (nc cannot connect, it times out, or
Ctrl-C stops it), pkill ends the listener on HOST.

show prints the session as Markdown: the snapshot, then per method and label
the number of runs and the medians, and the time next to the medians of rsync
and tar_nc. Each run's output is kept in the session's logs/ directory.

Sessions live in $IRSYNC_BENCH_DIR, default
$XDG_STATE_HOME/irsync-bench-link (~/.local/state/irsync-bench-link), one
directory each.
"""

import argparse
import datetime
import json
import os
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

PROG = "bench-link.sh"
ROOT = Path(__file__).resolve().parent.parent
FIELDS = ["n", "when", "method", "label", "version", "flags", "wall_s", "client_cpu_s",
          "server_cpu_s", "rx_bytes", "tx_bytes", "client_drops", "server_drops", "complete"]

# --- What runs on both machines: sh, given on stdin. The server needs no
# Python, so these stay shell, and the client runs the same ones, so both
# sides are measured the same way.

# The CPU this user's processes have used, from systemd's group for the user
# (user-UID.slice): every process of the user, the ssh session and a systemd
# user service such as the irsync daemon included, and those that have ended
# too. Sets cg to the group's path ("" when there is none) and cpu to its
# seconds so far ("-").
USER_CPU_SH = r'''
p=${BENCH_LINK_PROC:-/proc}
cg=$(sed -n 's,^0::\(/user\.slice/user-[0-9]*\.slice\).*,\1,p' "$p/self/cgroup" 2>/dev/null)
stat=${BENCH_LINK_CGROUP:-/sys/fs/cgroup}$cg/cpu.stat
cpu=
if [ -n "$cg" ] && [ -r "$stat" ]; then
    cpu=$(awk '$1 == "usage_usec" { printf "%.2f", $2 / 1e6 }' "$stat")
fi
[ -n "$cpu" ] || { cg=; cpu=-; }
'''

# The environment snapshot: "SIDE key value" lines. $1: client or server,
# $2: the other machine's address.
SNAPSHOT_SH = USER_CPU_SH + r'''
echo "$1 kernel $(uname -sr)"
if [ "$(uname -s)" = Darwin ]; then
    for k in kern.ipc.maxsockbuf net.inet.udp.recvspace net.inet.udp.sendspace \
             net.inet.udp.maxdgram; do
        v=$(sysctl -n "$k" 2>/dev/null) && echo "$1 $k $v"
    done
    case $2 in *:*) family=-inet6 ;; *) family=-inet ;; esac
    dev=$(route -n get "$family" "$2" 2>/dev/null | sed -n 's/^ *interface: *//p' | sed -n 1p)
    if [ -n "$dev" ]; then
        mtu=$(ifconfig "$dev" 2>/dev/null | sed -n 's/.* mtu \([0-9]*\).*/\1/p' | sed -n 1p)
        echo "$1 nic $dev mtu ${mtu:-?}"
    fi
else
    for k in rmem_max wmem_max rmem_default wmem_default; do
        f=$p/sys/net/core/$k
        if [ -r "$f" ]; then echo "$1 net.core.$k $(cat "$f")"; fi
    done
    if [ -r "$p/sys/net/ipv4/udp_mem" ]; then
        echo "$1 net.ipv4.udp_mem $(tr -s '\t ' '  ' <"$p/sys/net/ipv4/udp_mem")"
    fi
    dev=$(ip route get "$2" 2>/dev/null | sed -n 's/.* dev \([^ ]*\).*/\1/p' | sed -n 1p)
    if [ -n "$dev" ]; then
        echo "$1 nic $dev mtu $(cat "/sys/class/net/$dev/mtu" 2>/dev/null || echo "?")"
    fi
fi
if [ "$1" = server ]; then
    echo "server cpu ${cg:-none}"
fi
'''

# The counters, one line: the CPU seconds this user's processes have used so
# far (USER_CPU_SH), UDP buffer drops, and the received and sent bytes of
# network card $1 (none: "- -").
COUNTERS_SH = USER_CPU_SH + r'''
if [ "$(uname -s)" = Darwin ]; then
    drops=$(netstat -s -p udp 2>/dev/null | awk '
        /dropped due to full socket buffers/ { s += $1 } END { print s + 0 }')
elif [ -r "$p/net/snmp" ]; then
    drops=$(cat "$p/net/snmp" "$p/net/snmp6" 2>/dev/null | awk '
        $1 == "Udp:" && !h { for (i = 2; i <= NF; i++) c[$i] = i; h = 1; next }
        $1 == "Udp:" { s += $c["RcvbufErrors"] + $c["SndbufErrors"] }
        $1 == "Udp6RcvbufErrors" || $1 == "Udp6SndbufErrors" { s += $2 }
        END { print s + 0 }')
else
    drops=-
fi
nic=
if [ -z "${1:-}" ]; then
    :
elif [ "$(uname -s)" = Darwin ]; then
    # Ibytes and Obytes, counted from the end: Address may be empty.
    nic=$(netstat -ibn -I "$1" 2>/dev/null | awk '$3 ~ /^<Link/ { print $(NF-4), $(NF-1); exit }')
elif [ -r "$p/net/dev" ]; then
    nic=$(awk -F '[: ]+' -v d="$1" '$2 == d { print $3, $11 }' "$p/net/dev")
fi
[ -n "$nic" ] || nic="- -"
echo "$cpu $drops $nic"
'''

# Entries, and bytes of the regular files, under $1.
TREE_SH = r'''
cd "$1" || exit 1
find . | awk 'END { printf "%d ", NR }'
if find . -maxdepth 0 -printf "" 2>/dev/null; then
    find . -type f -printf '%s\n'
else
    find . -type f -exec stat -f %z {} +
fi | awk '{ s += $1 } END { print s + 0 }'
'''

# Empties directory $1 (made when missing), keeping the directory.
EMPTY_SH = 'mkdir -p "$1" && find "$1" -mindepth 1 -delete'

# Listens on port $2 of address $3 and unpacks what arrives into $1; says
# "ready" once the port is listening, as ss (Linux) or netstat (macOS,
# FreeBSD) shows, and gives up after 10 seconds or when nc ends. It refuses
# a port something already listens on. Without either tool it waits a
# second. A traditional netcat wants -p for the port
# to listen on; the OpenBSD one and ncat take it as is.
LISTEN_SH = r'''
cd "$1" || exit 1
help=$(nc -h 2>&1 || true)
case $help in
    *OpenBSD* | *Ncat* | *ncat*) listen="nc -l $3 $2" ;;
    *"-p port"*) listen="nc -l -p $2 -s $3" ;;
    *) listen="nc -l $2" ;;
esac
if command -v ss >/dev/null 2>&1; then
    ports="ss -ltn"
elif command -v netstat >/dev/null 2>&1; then
    ports="netstat -an"
else
    { $listen | tar xf -; } &
    sleep 1
    echo ready
    wait
    exit
fi
listening() {
    $ports 2>/dev/null | awk -v p="$2" '
        /LISTEN/ { for (i = 1; i <= NF; i++) if ($i ~ "[.:]" p "$") f = 1 }
        END { exit !f }'
}
if listening "$@"; then
    echo "port $2 is in use, maybe by the listener of a run that was stopped" >&2
    exit 1
fi
{ $listen | tar xf -; } &
job=$!
i=0
until listening "$@"; do
    if ! kill -0 "$job" 2>/dev/null; then
        echo "nc could not listen on port $2" >&2
        exit 1
    fi
    i=$((i + 1))
    if [ "$i" -gt 100 ]; then
        echo "port $2 was not listening after 10 seconds" >&2
        exit 1
    fi
    sleep 0.1
done
echo ready
wait
'''

# Stops the listener of LISTEN_SH on port $1, when a run did not end well.
STOP_LISTEN_SH = r'''
pkill -u "$(id -u)" -f "^([^ ]*/)?nc -l.* $1( |\$)" || true
'''


class Stop(Exception):
    """A reason to stop, said as "bench-link.sh: ..." with exit 1."""


def say(msg):
    print(f"{PROG}: {msg}", file=sys.stderr, flush=True)


def state_dir():
    if os.environ.get("IRSYNC_BENCH_DIR"):
        return Path(os.environ["IRSYNC_BENCH_DIR"])
    base = os.environ.get("XDG_STATE_HOME") or os.path.join(Path.home(), ".local", "state")
    return Path(base) / "irsync-bench-link"


def first_line(text):
    return text.splitlines()[0] if text.strip() else ""


def here(code, *args):
    """Runs an sh snippet on this machine; its stdout, stripped."""
    r = subprocess.run(["sh", "-c", code, "sh", *args], capture_output=True, text=True)
    if r.returncode != 0:
        raise Stop(f"a local step failed: {r.stderr.strip()}")
    return r.stdout.strip()


def ssh_command(session, args):
    remote = "sh -s --" + "".join(" " + shlex.quote(a) for a in args)
    return ["ssh", session["ssh"], remote]


def there(session, code, *args, check=True):
    """Runs an sh snippet on the server; its stdout, stripped."""
    r = subprocess.run(ssh_command(session, args), input=code,
                       capture_output=True, text=True)
    if check and r.returncode != 0:
        raise Stop(f"on {session['host']}: {r.stderr.strip() or 'ssh failed'}")
    return r.stdout.strip()


# --- Sessions. ---------------------------------------------------------------

def load_session(name=None):
    state = state_dir()
    if name is None:
        current = state / "current"
        if not current.is_file():
            raise Stop(f"no session yet: start one with {PROG} init SOURCE HOST DEST")
        name = current.read_text().strip()
    d = state / name
    if not (d / "session.json").is_file():
        raise Stop(f"no session {name} in {state}")
    session = json.loads((d / "session.json").read_text())
    session["dir"] = d
    return session


def take_snapshot(session):
    return (here(SNAPSHOT_SH, "client", session["server_ip"]) + "\n"
            + there(session, SNAPSHOT_SH, "server", session["client_ip"]) + "\n")


def check_unchanged(session):
    """Stops when the environment or SOURCE changed since init."""
    was = (session["dir"] / "snapshot").read_text()
    now = take_snapshot(session)
    if now != was:
        old, new = set(was.splitlines()), set(now.splitlines())
        lines = ["the environment changed since this session started:"]
        lines += [f"  was: {l}" for l in was.splitlines() if l not in new]
        lines += [f"  now: {l}" for l in now.splitlines() if l not in old]
        lines.append(f"start a new session: {PROG} init "
                     + " ".join(shlex.quote(s) for s in
                                (session["source"], session["host"], session["dest"])))
        raise Stop("\n".join(lines))
    tree = here(TREE_SH, session["source"])
    if tree != session["source_tree"]:
        raise Stop(f"{session['source']} changed since this session started (entries and "
                   f"bytes: {session['source_tree']}, now {tree}); start a new session")


def route_dev(ip):
    """The network card towards ip, "" when not known."""
    if shutil.which("ip"):
        r = subprocess.run(["ip", "route", "get", ip], capture_output=True, text=True)
        m = re.search(r" dev (\S+)", r.stdout)
    elif shutil.which("route"):
        family = "-inet6" if ":" in ip else "-inet"
        r = subprocess.run(["route", "-n", "get", family, ip], capture_output=True, text=True)
        m = re.search(r"^\s*interface:\s*(\S+)", r.stdout, re.M)
    else:
        return ""
    return m.group(1) if m else ""


# macOS's tar packs a "._NAME" entry of Apple metadata beside every file
# with extended attributes unless told not to: the copy would have up to
# twice the entries of SOURCE, and every run would count as incomplete.
TAR_ENV = dict(os.environ, COPYFILE_DISABLE="1")


def children_cpu():
    """CPU seconds used by this process's children that have ended and been
    waited for, and by their own children that they waited for."""
    t = os.times()
    return t.children_user + t.children_system


def cmd_init(a):
    source = Path(a.source)
    if not source.is_dir():
        raise Stop(f"no directory {a.source}")
    source = str(source.resolve())
    ssh = a.ssh or a.host
    dest = a.dest
    if not dest:
        raise Stop("DEST is empty")
    probe = {"ssh": ssh, "host": a.host}
    if re.search(r"[^A-Za-z0-9._/+-]", dest):
        raise Stop(f"DEST may hold only letters, digits and ._/+-: {dest}")
    if not dest.startswith("/"):
        # Under the home directory on the server.
        dest = there(probe, "pwd") + "/" + dest
    if dest.rstrip("/") == "":
        raise Stop("DEST must not be /: every run empties it")
    conn = there(probe, 'echo "$SSH_CONNECTION"').split()
    if len(conn) != 4:
        raise Stop(f"ssh {ssh} did not say its address (SSH_CONNECTION: {' '.join(conn)})")
    session = {
        "source": source, "host": a.host, "ssh": ssh, "dest": dest, "port": a.port,
        "client_ip": conn[0], "server_ip": conn[2], "client_nic": route_dev(conn[2]),
        "started": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%MZ"),
    }
    say(f"reading {source}")
    session["source_tree"] = here(TREE_SH, source)
    state = state_dir()
    name = datetime.datetime.now().strftime("%Y%m%d-%H%M%S") + "-" + a.host
    d = state / name
    (d / "logs").mkdir(parents=True)
    (d / "session.json").write_text(json.dumps(session, indent=2) + "\n")
    session["dir"] = d
    snapshot = take_snapshot(session)
    (d / "snapshot").write_text(snapshot)
    (d / "results.tsv").write_text("\t".join(FIELDS) + "\n")
    (state / "current").write_text(name + "\n")
    say(f"started session {name} ({source} -> {a.host}:{dest})")
    sys.stderr.write(snapshot)


# --- Runs. -------------------------------------------------------------------

def warm(session):
    """Warms the file cache: the first run should not be the only one to read
    SOURCE from disk."""
    say(f"reading {session['source']} into the cache")
    subprocess.run(["tar", "cf", "-", "-C", session["source"], "."],
                   stdout=subprocess.DEVNULL, check=True, env=TAR_ENV)


def counters(text):
    """CPU seconds, drops, rx bytes, tx bytes; "-" for what is not known."""
    parts = text.split()
    return parts + ["-"] * (4 - len(parts))


def delta(a, b, fmt):
    if "-" in (a, b) or "" in (a, b):
        return "-"
    return fmt % (float(b) - float(a))


class Method:
    """One way to push SOURCE to DEST."""

    name = ""

    def __init__(self, session):
        self.s = session

    def prepare(self, log):
        """What has to happen before the clock starts."""

    def push(self, log, timeout):
        """The push itself; its exit code. subprocess.TimeoutExpired once it
        has taken timeout seconds."""
        raise NotImplementedError

    def finish(self):
        """Cleans up after prepare and push, however the run ended."""


class Rsync(Method):
    name = "rsync"

    def version(self):
        return first_line(subprocess.run(["rsync", "--version"], capture_output=True,
                                         text=True).stdout)

    def push(self, log, timeout):
        return subprocess.run(["rsync", "-a", "-e", "ssh", self.s["source"] + "/",
                               f"{self.s['ssh']}:{self.s['dest']}/"],
                              stdout=log, stderr=log, timeout=timeout).returncode


class TarNc(Method):
    name = "tar_nc"

    def version(self):
        return first_line(subprocess.run(["tar", "--version"], capture_output=True,
                                         text=True).stdout)

    listener = None

    def prepare(self, log):
        self.done = False
        self.out = self.s["dir"] / "logs" / "nc-listen.out"
        self.out_f = open(self.out, "w")
        self.listener = subprocess.Popen(
            ssh_command(self.s, [self.s["dest"], str(self.s["port"]), self.s["server_ip"]]),
            stdin=subprocess.PIPE, stdout=self.out_f, stderr=self.out_f, text=True)
        self.listener.stdin.write(LISTEN_SH)
        self.listener.stdin.close()
        for _ in range(200):
            if "ready" in self.out.read_text():
                return
            if self.listener.poll() is not None:
                break
            time.sleep(0.1)
        raise Stop(f"the listener on {self.s['host']} did not start: "
                   f"{self.out.read_text().strip()}")

    def push(self, log, timeout):
        deadline = time.monotonic() + timeout
        # Close the connection once tar is done, whichever netcat this is.
        r = subprocess.run(["nc", "-h"], capture_output=True, text=True)
        help_text = r.stdout + r.stderr
        send = ["nc"]
        if " -N" in help_text:
            send = ["nc", "-N"]
        elif " -q" in help_text:
            send = ["nc", "-q", "0"]
        tar = subprocess.Popen(["tar", "cf", "-", "-C", self.s["source"], "."],
                               stdout=subprocess.PIPE, stderr=log, env=TAR_ENV)
        try:
            nc = subprocess.run(send + [self.s["server_ip"], str(self.s["port"])],
                                stdin=tar.stdout, stdout=log, stderr=log, timeout=timeout)
        except BaseException:
            tar.kill()
            raise
        finally:
            tar.stdout.close()
            tar.wait()
        if nc.returncode != 0:
            # The listener never got a connection; finish stops it.
            raise Stop(f"nc could not reach {self.s['host']} at {self.s['server_ip']} "
                       f"port {self.s['port']}: is the port open between the machines?")
        listener_rc = self.listener.wait(timeout=max(0, deadline - time.monotonic()))
        self.done = True
        self.out_f.close()
        log.write(self.out.read_text())
        return tar.returncode or nc.returncode or listener_rc

    def finish(self):
        if self.listener is None:
            return
        if not self.done:
            # The listener on the server outlives its ssh, so stop it there
            # too, whether the run failed, stalled or was stopped by hand.
            there(self.s, STOP_LISTEN_SH, str(self.s["port"]), check=False)
            try:
                self.listener.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.listener.kill()
                self.listener.wait()
        self.out_f.close()
        self.listener = None


class Irsync(Method):
    name = "irsync"

    def __init__(self, session, binary, flags):
        super().__init__(session)
        self.binary = binary
        self.flags = flags

    def push(self, log, timeout):
        return subprocess.run([self.binary, "-a", *self.flags, self.s["source"] + "/",
                               f"{self.s['host']}:{self.s['dest']}/"],
                              stdout=log, stderr=log, timeout=timeout).returncode


def run_once(s, method, label, version, flags, timeout):
    """One run of method; False when it was not complete."""
    there(s, EMPTY_SH, s["dest"])
    results = s["dir"] / "results.tsv"
    n = len(results.read_text().splitlines())
    log_path = s["dir"] / "logs" / f"{n}-{method.name}.log"
    say(f"run {n}: {method.name} ({label})")
    with open(log_path, "w") as log:
        try:
            method.prepare(log)
            log.flush()
            c0 = counters(here(COUNTERS_SH, s["client_nic"]))
            s0 = counters(there(s, COUNTERS_SH, ""))
            t0 = time.monotonic()
            cpu0 = children_cpu()
            try:
                rc = method.push(log, timeout)
            except subprocess.TimeoutExpired:
                rc = None
            cpu1 = children_cpu()
            t1 = time.monotonic()
        finally:
            method.finish()
    c1 = counters(here(COUNTERS_SH, s["client_nic"]))
    s1 = counters(there(s, COUNTERS_SH, ""))
    got = there(s, TREE_SH, s["dest"], check=False)
    if rc is None:
        complete = f"no (timed out after {timeout:g} s)"
    elif rc != 0:
        complete = f"no (exit {rc})"
    elif got != s["source_tree"]:
        complete = f"no (entries and bytes: {got} of {s['source_tree']})"
    else:
        complete = "yes"
    wall = "%.1f" % (t1 - t0)
    row = [str(n), datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
           method.name, label, version, flags, wall,
           "%.1f" % (cpu1 - cpu0), delta(s0[0], s1[0], "%.1f"),
           delta(c0[2], c1[2], "%d"), delta(c0[3], c1[3], "%d"),
           delta(c0[1], c1[1], "%d"), delta(s0[1], s1[1], "%d"), complete]
    with open(results, "a") as f:
        f.write("\t".join(c.replace("\t", " ") for c in row) + "\n")
    say(f"  {wall} s, complete: {complete} (log: {log_path})")
    return complete == "yes"


def runs_of(s, method, a, label, version, flags):
    ok = True
    for _ in range(a.n):
        ok = run_once(s, method, label, version, flags, a.timeout) and ok
    return 0 if ok else 1


def cmd_baseline(a):
    s = load_session()
    check_unchanged(s)
    method = Rsync(s) if a.command == "rsync" else TarNc(s)
    warm(s)
    return runs_of(s, method, a, method.name, method.version(), "")


def cmd_irsync(a):
    flags = a.flags[1:] if a.flags[:1] == ["--"] else a.flags
    binary = a.irsync or str(ROOT / "target" / "release" / "irsync")
    if not os.access(binary, os.X_OK):
        raise Stop(f"no irsync at {binary}: build it (cargo build --release -p irsync) "
                   "or name it with --irsync")
    s = load_session()
    check_unchanged(s)
    version = first_line(subprocess.run([binary, "--version"], capture_output=True,
                                        text=True).stdout)
    if a.pair:
        say(f"pairing {s['host']} with {version}")
        log = s["dir"] / "logs" / "pair.log"
        with open(log, "w") as f:
            if subprocess.run([binary, "pair", "--yes", s["host"]], stdout=f, stderr=f).returncode:
                sys.stderr.write(log.read_text())
                raise Stop(f"irsync pair {s['host']} failed")
    theirs = first_line(there(s, '"$HOME/.local/bin/irsync" --version 2>/dev/null',
                              check=False))
    if theirs != version:
        raise Stop(f"{s['host']} runs {theirs or 'no irsync in ~/.local/bin'}, this is "
                   f"{version}: pass --pair to install this build there")
    flag_text = " ".join(flags)
    label = a.label
    if not label:
        r = subprocess.run(["git", "-C", str(ROOT), "describe", "--always", "--dirty"],
                           capture_output=True, text=True)
        label = r.stdout.strip() or "irsync"
        if flag_text:
            label += " " + flag_text
    warm(s)
    return runs_of(s, Irsync(s, binary, flags), a, label, version, flag_text)


# --- Reports. ----------------------------------------------------------------

def cmd_show(a):
    s = load_session(a.session)
    entries, size = s["source_tree"].split()
    print(f"## {s['dir'].name}\n")
    print(f"{s['source']} -> {s['host']}:{s['dest']}, {entries} entries, "
          f"{int(size) / 1e6:.1f} MB, started {s['started']}\n")
    print("| machine | setting | value |")
    print("| --- | --- | --- |")
    for line in (s["dir"] / "snapshot").read_text().splitlines():
        machine, key, *value = line.split(" ")
        print(f"| {machine} | {key} | {' '.join(value)} |")
    print()
    groups, bad = {}, {}
    for line in (s["dir"] / "results.tsv").read_text().splitlines()[1:]:
        row = dict(zip(FIELDS, line.split("\t")))
        key = (row["method"], row["label"])
        if row["complete"] != "yes":
            bad[key] = bad.get(key, 0) + 1
        else:
            groups.setdefault(key, []).append(row)

    def median(rows, field):
        values = [float(r[field]) for r in rows if r[field] not in ("-", "")]
        return statistics.median(values) if values else None

    def num(x, fmt="%g"):
        return "-" if x is None else fmt % x

    def mb(rows, field):
        m = median(rows, field)
        return "-" if m is None else "%.1f" % (m / 1e6)

    def vs(t, b):
        return "-" if t is None or not b else f"{t / b:.2f}×"

    base = {}
    for (method, _), rows in groups.items():
        if method != "irsync" and method not in base:
            base[method] = median(rows, "wall_s")
    print("| method | label | runs | time (s) | vs rsync | vs tar_nc | client CPU (s) "
          "| server CPU (s) | sent (MB) | received (MB) | drops client | drops server |")
    print("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    for (method, label), rows in groups.items():
        t = median(rows, "wall_s")
        print(f"| {method} | {label} | {len(rows)} | {num(t)} | {vs(t, base.get('rsync'))} "
              f"| {vs(t, base.get('tar_nc'))} | {num(median(rows, 'client_cpu_s'))} "
              f"| {num(median(rows, 'server_cpu_s'))} | {mb(rows, 'tx_bytes')} "
              f"| {mb(rows, 'rx_bytes')} | {num(median(rows, 'client_drops'))} "
              f"| {num(median(rows, 'server_drops'))} |")
    for (method, label), count in bad.items():
        print(f"\n{count} incomplete run(s) of {method} ({label}) left out.")


def cmd_sessions(a):
    state = state_dir()
    if not state.is_dir():
        return
    current = state / "current"
    current = current.read_text().strip() if current.is_file() else ""
    for d in sorted(state.iterdir()):
        if (d / "session.json").is_file():
            print(d.name + (" (current)" if d.name == current else ""))


def runs(text):
    if not text.isdigit() or int(text) == 0:
        raise argparse.ArgumentTypeError(f"-n takes a number of runs, not {text}")
    return int(text)


def seconds(text):
    try:
        value = float(text)
    except ValueError:
        value = 0
    if not value > 0 or value == float("inf"):
        raise argparse.ArgumentTypeError(f"--timeout takes a number of seconds, not {text}")
    return value


def port(text):
    if not text.isdigit():
        raise argparse.ArgumentTypeError(f"--port takes a number, not {text}")
    return int(text)


def main():
    p = argparse.ArgumentParser(
        prog=PROG, description=__doc__.split("\n\n")[0],
        epilog="'tools/bench-link.sh COMMAND --help' shows a command's options; "
               "the header of tools/bench-link.py says more.")
    sub = p.add_subparsers(dest="command", required=True, metavar="COMMAND")
    init = sub.add_parser("init", help="start a session")
    init.add_argument("--ssh", metavar="DEST", help="the ssh destination, if not HOST")
    init.add_argument("--port", type=port, default=5201, help="the port tar_nc listens on")
    init.add_argument("source", metavar="SOURCE")
    init.add_argument("host", metavar="HOST")
    init.add_argument("dest", metavar="DEST")
    for name, what in (("rsync", "rsync over ssh"), ("tar_nc", "tar | nc")):
        b = sub.add_parser(name, help=f"record {what} runs")
    ir = sub.add_parser("irsync", help="record irsync runs")
    for b in (sub.choices["rsync"], sub.choices["tar_nc"], ir):
        b.add_argument("-n", type=runs, default=1, metavar="RUNS")
        b.add_argument("--timeout", type=seconds, default=3600, metavar="SECONDS",
                       help="give up on a run after this long (default 3600)")
    ir.add_argument("--label", metavar="TEXT")
    ir.add_argument("--irsync", metavar="BIN")
    ir.add_argument("--pair", action="store_true", help="run BIN pair --yes HOST first")
    ir.add_argument("flags", nargs=argparse.REMAINDER, metavar="-- FLAGS",
                    help="flags for irsync")
    show = sub.add_parser("show", help="print a session as Markdown")
    show.add_argument("session", nargs="?", metavar="SESSION")
    sub.add_parser("sessions", help="list the sessions")
    a = p.parse_args()
    handlers = {"init": cmd_init, "rsync": cmd_baseline, "tar_nc": cmd_baseline,
                "irsync": cmd_irsync, "show": cmd_show, "sessions": cmd_sessions}
    try:
        return handlers[a.command](a) or 0
    except Stop as e:
        for i, line in enumerate(str(e).splitlines()):
            print(line if i and line.startswith(" ") else f"{PROG}: {line}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        say("stopped")
        return 130


if __name__ == "__main__":
    sys.exit(main())
