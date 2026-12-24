"""Tests for tools/bench-link.py, through tools/bench-link.sh and uv, run
against this machine: a fake ssh runs the server's commands here, and a fake
irsync copies with cp."""
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "tools", "bench-link.sh")

# ssh HOST CMD... runs CMD here, as the server would, and says where it
# was reached from.
SSH = """#!/bin/sh
while [ $# -gt 0 ]; do
    case $1 in
        -o|-l|-p|-i|-F) shift 2 ;;
        -*) shift ;;
        *) break ;;
    esac
done
shift
SSH_CONNECTION=${FAKE_SSH_CONNECTION:-"127.0.0.1 50000 127.0.0.1 22"}; export SSH_CONNECTION
# Like a real server's, the command is out of reach of the client's Ctrl-C.
if [ -n "${FAKE_SSH_DETACH:-}" ]; then exec setsid sh -c "$*"; fi
exec sh -c "$*"
"""

# irsync -a [FLAGS...] SRC/ HOST:DEST/ copies SRC into DEST; "pair" puts
# this build on the server. FAKE_IRSYNC_PARTIAL leaves one file out.
IRSYNC = """#!/bin/sh
case $1 in
    --version) echo "irsync 9.9.9 (test)"; exit 0 ;;
    pair) echo "$*" >>"$LOG"; mkdir -p "$HOME/.local/bin"; cp "$0" "$HOME/.local/bin/irsync"; exit 0 ;;
esac
echo "$*" >>"$LOG"
for a; do src=$prev; prev=$a; done
dest=${prev#*:}
cp -R "$src". "$dest"
if [ -n "${FAKE_IRSYNC_PARTIAL:-}" ]; then rm "$dest/a/f1"; fi
if [ -n "${FAKE_IRSYNC_STALL:-}" ]; then exec sleep 60; fi
if [ -n "${FAKE_CPU_STAT:-}" ]; then echo "usage_usec 3500000" >"$FAKE_CPU_STAT"; fi
"""

# macOS's tools, for the macOS paths on any system. netstat counts its calls
# per mode in $FAKE_NETSTAT_N-s and -ibn: each call adds 1 drop, or 1000
# bytes received and 3000 sent.
MAC_TOOLS = {
    "uname": """#!/bin/sh
case ${1:-} in
    -s) echo Darwin ;;
    *) echo "Darwin 25.6.0" ;;
esac
""",
    "sysctl": """#!/bin/sh
[ "$1" = -n ] && shift
case $1 in
    kern.ipc.maxsockbuf) echo 8388608 ;;
    net.inet.udp.recvspace) echo 786896 ;;
    *) exit 1 ;;
esac
""",
    "route": """#!/bin/sh
# route -n get -inet|-inet6 ADDRESS; like macOS's, it wants -inet6 for IPv6.
case $4 in *:*) [ "$3" = -inet6 ] || { echo "route: bad address: $4" >&2; exit 68; } ;; esac
printf '   route to: %s\n  interface: en7\n' "$4"
""",
    "ifconfig": """#!/bin/sh
printf '%s: flags=8863<UP,BROADCAST> mtu 9000\n\toptions=567<RXCSUM>\n' "$1"
""",
    "netstat": """#!/bin/sh
count=$FAKE_NETSTAT_N$1
n=$(cat "$count" 2>/dev/null || echo 0)
n=$((n + 1))
echo $n >"$count"
case $1 in
    -s) printf 'udp:\n\t5 datagrams received\n\t\t%d dropped due to full socket buffers\n' $n ;;
    -ibn)
        echo "Name  Mtu   Network     Address            Ipkts Ierrs     Ibytes    Opkts Oerrs     Obytes  Coll"
        echo "en7   9000  <Link#20>   1c:1d:d3:ec:ea:9e      9     0 $((n * 1000))       9     0 $((n * 3000))     0"
        echo "en7   9000  10.0.0/24   10.0.0.2               9     - $((n * 1000))       9     - $((n * 3000))     -" ;;
esac
""",
}


def uv_dirs():
    """uv's cache and Python directories, as this user has them: the tests give
    the script a HOME of its own, and uv should not fetch Python again there."""
    env = {}
    for var, cmd in (("UV_CACHE_DIR", ["uv", "cache", "dir"]),
                     ("UV_PYTHON_INSTALL_DIR", ["uv", "python", "dir"])):
        if shutil.which("uv"):
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.returncode == 0 and r.stdout.strip():
                env[var] = r.stdout.strip()
    return env


UV_DIRS = uv_dirs()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class BenchLinkTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="bench-link-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.bin = os.path.join(self.tmp, "bin")
        self.home = os.path.join(self.tmp, "home")
        self.src = os.path.join(self.tmp, "src")
        self.dest = os.path.join(self.tmp, "dest")
        self.log = os.path.join(self.tmp, "irsync.log")
        os.makedirs(self.bin)
        os.makedirs(os.path.join(self.src, "a", "b"))
        os.makedirs(self.home)
        with open(os.path.join(self.src, "a", "f1"), "wb") as f:
            f.write(os.urandom(50000))
        with open(os.path.join(self.src, "a", "b", "f2"), "w") as f:
            f.write("hello\n")
        os.symlink("f1", os.path.join(self.src, "a", "link"))
        self.write_exe(os.path.join(self.bin, "ssh"), SSH)
        self.irsync = os.path.join(self.tmp, "irsync")
        self.write_exe(self.irsync, IRSYNC)
        self.env = dict(os.environ, PATH=self.bin + os.pathsep + os.environ["PATH"],
                        HOME=self.home, LOG=self.log,
                        IRSYNC_BENCH_DIR=os.path.join(self.tmp, "state"), **UV_DIRS)
        self.env.pop("XDG_STATE_HOME", None)
        self.env.pop("BENCH_LINK_PROC", None)

    def write_exe(self, path, text):
        with open(path, "w") as f:
            f.write(text)
        os.chmod(path, 0o755)

    def run_script(self, *args, ok=True, env=None, timeout=120):
        p = subprocess.run([SCRIPT, *args], env=dict(self.env, **(env or {})),
                           capture_output=True, text=True, timeout=timeout)
        if ok:
            self.assertEqual(p.returncode, 0, f"{args}:\n{p.stdout}\n{p.stderr}")
        return p

    def init(self, *extra, env=None):
        return self.run_script("init", *extra, "--port", str(free_port()),
                               self.src, "myserver", self.dest, env=env)

    def session(self):
        state = os.path.join(self.tmp, "state")
        with open(os.path.join(state, "current")) as f:
            name = f.read().strip()
        with open(os.path.join(state, name, "session.json")) as f:
            return json.load(f)

    def rows(self):
        state = os.path.join(self.tmp, "state")
        with open(os.path.join(state, "current")) as f:
            session = f.read().strip()
        with open(os.path.join(state, session, "results.tsv")) as f:
            lines = [line.rstrip("\n").split("\t") for line in f]
        return [dict(zip(lines[0], line)) for line in lines[1:]]

    def fake_user_group(self, usage_usec="1000000"):
        """A /proc and a cgroup tree that put the user in user-1000.slice; the
        environment for them, and the group's cpu.stat."""
        proc = os.path.join(self.tmp, "proc")
        os.makedirs(os.path.join(proc, "self"))
        with open(os.path.join(proc, "self", "cgroup"), "w") as f:
            f.write("0::/user.slice/user-1000.slice/session-3.scope\n")
        cgroup = os.path.join(self.tmp, "cgroup")
        group = os.path.join(cgroup, "user.slice", "user-1000.slice")
        os.makedirs(group)
        stat = os.path.join(group, "cpu.stat")
        with open(stat, "w") as f:
            f.write(f"usage_usec {usage_usec}\nuser_usec 1\nsystem_usec 1\n")
        return {"BENCH_LINK_PROC": proc, "BENCH_LINK_CGROUP": cgroup}, stat

    def snapshot(self):
        state = os.path.join(self.tmp, "state")
        with open(os.path.join(state, "current")) as f:
            session = f.read().strip()
        with open(os.path.join(state, session, "snapshot")) as f:
            return f.read().splitlines()

    def install_on_server(self):
        os.makedirs(os.path.join(self.home, ".local", "bin"))
        shutil.copy(self.irsync, os.path.join(self.home, ".local", "bin", "irsync"))

    @unittest.skipUnless(shutil.which("rsync"), "needs rsync")
    def test_baselines_and_irsync_runs_make_one_table(self):
        self.init()
        os.makedirs(self.dest)
        stale = os.path.join(self.dest, "stale")
        open(stale, "w").close()
        self.run_script("rsync", "-n", "2")
        self.assertFalse(os.path.exists(stale), "DEST was not emptied")
        methods = ["rsync", "rsync"]
        if sys.platform.startswith("linux") and shutil.which("nc"):
            self.run_script("tar_nc")
            methods.append("tar_nc")
        self.install_on_server()
        self.run_script("irsync", "--irsync", self.irsync, "--label", "first")
        self.run_script("irsync", "-n", "2", "--irsync", self.irsync, "--", "--fsync")
        rows = self.rows()
        self.assertEqual([r["method"] for r in rows], methods + ["irsync"] * 3)
        self.assertTrue(all(r["complete"] == "yes" for r in rows), rows)
        self.assertEqual(rows[-1]["flags"], "--fsync")
        self.assertTrue(rows[-1]["label"].endswith(" --fsync"), rows[-1])
        self.assertEqual(rows[-1]["version"], "irsync 9.9.9 (test)")
        with open(self.log) as f:
            calls = f.read().splitlines()
        # The script resolves SOURCE (on macOS, /var is /private/var).
        src = os.path.realpath(self.src)
        self.assertEqual(calls[-1], f"-a --fsync {src}/ myserver:{self.dest}/")
        out = self.run_script("show").stdout
        self.assertIn("| rsync | rsync | 2 |", out)
        self.assertIn("| irsync | first | 1 |", out)
        self.assertIn("| server | kernel |", out)

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc")
                         and socket.has_ipv6, "needs Linux, nc and IPv6")
    def test_tar_nc_reaches_a_server_it_sees_over_ipv6(self):
        # The listener must take connections on the address the client
        # dials, not only IPv4's (OpenBSD's nc -l PORT listens on 0.0.0.0).
        env = {"FAKE_SSH_CONNECTION": "::1 50000 ::1 22"}
        self.init(env=env)
        self.run_script("tar_nc", env=env, timeout=60)
        self.assertEqual([r["method"] for r in self.rows()], ["tar_nc"])

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc"),
                         "needs Linux and nc")
    def test_tar_leaves_out_apple_metadata(self):
        # macOS's tar adds a "._NAME" entry beside each file with extended
        # attributes unless COPYFILE_DISABLE is set; the copy would then
        # never match SOURCE. Every tar that packs SOURCE gets it.
        real_tar = shutil.which("tar")
        calls = os.path.join(self.tmp, "tar.calls")
        self.write_exe(os.path.join(self.bin, "tar"), f"""#!/bin/sh
echo "$1 ${{COPYFILE_DISABLE:-unset}}" >>{calls}
exec {real_tar} "$@"
""")
        self.init()
        self.run_script("tar_nc", timeout=60)
        self.assertEqual(self.rows()[0]["complete"], "yes")
        with open(calls) as f:
            packs = [line.split() for line in f if line.startswith("cf ")]
        self.assertTrue(packs, "tar never packed SOURCE")
        self.assertEqual({p[1] for p in packs}, {"1"}, packs)

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc"),
                         "needs Linux and nc")
    def test_tar_nc_stops_when_nc_cannot_connect(self):
        # The client's nc fails without a word (OpenBSD's does, without -v);
        # the run must stop, not wait for the listener for ever, and leave
        # no listener behind on the server.
        real_nc = shutil.which("nc")
        self.write_exe(os.path.join(self.bin, "nc"), f"""#!/bin/sh
for a; do case $a in -l|-h) exec {real_nc} "$@" ;; esac; done
exit 1
""")
        self.init()
        p = self.run_script("tar_nc", ok=False, timeout=60)
        self.assertEqual(p.returncode, 1, p.stderr)
        self.assertIn("could not reach", p.stderr)
        port = self.session()["port"]
        left = subprocess.run(["pgrep", "-a", "-u", str(os.getuid()), "-f", f"nc -l.* {port}"],
                              capture_output=True, text=True).stdout
        self.assertEqual(left, "", "a listener was left behind")

    def fake_nc(self, listen="", send=""):
        """An nc that runs listen (sh) before it listens and send instead of
        connecting; empty: the real nc's."""
        real_nc = shutil.which("nc")
        self.write_exe(os.path.join(self.bin, "nc"), f"""#!/bin/sh
for a; do
    case $a in
        -h) exec {real_nc} "$@" ;;
        -l) {listen or ':'}; exec {real_nc} "$@" ;;
    esac
done
{send or f'exec {real_nc} "$@"'}
""")

    def listeners(self):
        port = self.session()["port"]
        return subprocess.run(["pgrep", "-a", "-u", str(os.getuid()), "-f", f"nc -l.* {port}"],
                              capture_output=True, text=True).stdout

    def stop_listeners(self):
        subprocess.run(["pkill", "-u", str(os.getuid()), "-f",
                        f"nc -l.* {self.session()['port']}"], capture_output=True)

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc")
                         and shutil.which("setsid"), "needs Linux, nc and setsid")
    def test_tar_nc_stops_its_listener_on_ctrl_c(self):
        # The client's nc stalls; Ctrl-C reaches the client's programs but,
        # as with a real ssh, not the listener on the server.
        started = os.path.join(self.tmp, "nc-started")
        self.fake_nc(send=f'touch {started}; exec sleep 60')
        env = {"FAKE_SSH_DETACH": "1"}
        self.init(env=env)
        self.addCleanup(self.stop_listeners)
        p = subprocess.Popen([SCRIPT, "tar_nc"], env=dict(self.env, **env),
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                             start_new_session=True)
        for _ in range(300):
            if os.path.exists(started) or p.poll() is not None:
                break
            time.sleep(0.1)
        self.assertTrue(os.path.exists(started), "the client's nc never started")
        self.assertNotEqual(self.listeners(), "", "no listener to stop")
        os.killpg(p.pid, signal.SIGINT)
        _, err = p.communicate(timeout=60)
        self.assertNotEqual(p.returncode, 0, err)
        self.assertEqual(self.listeners(), "", "a listener was left behind")
        self.assertEqual(self.rows(), [])

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc")
                         and shutil.which("ss"), "needs Linux, nc and ss")
    def test_tar_nc_waits_until_the_listener_listens(self):
        # A slow server: nc takes two seconds to listen.
        self.fake_nc(listen="sleep 2")
        self.init()
        self.run_script("tar_nc", timeout=60)
        self.assertEqual([r["complete"] for r in self.rows()], ["yes"])

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc"),
                         "needs Linux and nc")
    def test_tar_nc_says_why_the_listener_did_not_start(self):
        # The port is taken, say by a listener a run left behind.
        self.init()
        with socket.socket() as taken:
            taken.bind(("127.0.0.1", self.session()["port"]))
            taken.listen()
            p = self.run_script("tar_nc", ok=False, timeout=60)
        self.assertEqual(p.returncode, 1, p.stderr)
        self.assertIn("did not start", p.stderr)
        self.assertIn("is in use", p.stderr)
        self.assertEqual(self.rows(), [])

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("nc"),
                         "needs Linux and nc")
    def test_a_stalled_tar_nc_run_times_out_and_stops_its_listener(self):
        self.fake_nc(send="exec sleep 60")
        self.init()
        self.addCleanup(self.stop_listeners)
        p = self.run_script("tar_nc", "--timeout", "2", ok=False, timeout=60)
        self.assertEqual(p.returncode, 1, p.stderr)
        self.assertEqual([r["complete"] for r in self.rows()], ["no (timed out after 2 s)"])
        self.assertEqual(self.listeners(), "", "a listener was left behind")

    def test_a_stalled_irsync_run_times_out(self):
        self.init()
        self.install_on_server()
        start = time.monotonic()
        p = self.run_script("irsync", "-n", "2", "--timeout", "1", "--irsync", self.irsync,
                            ok=False, env={"FAKE_IRSYNC_STALL": "1"}, timeout=60)
        self.assertEqual(p.returncode, 1, p.stderr)
        self.assertLess(time.monotonic() - start, 30)
        self.assertEqual([r["complete"] for r in self.rows()],
                         ["no (timed out after 1 s)"] * 2)
        self.assertIn("--timeout takes", self.run_script("rsync", "--timeout", "0",
                                                          ok=False).stderr)

    def test_irsync_stops_when_the_server_runs_another_build(self):
        self.init()
        p = self.run_script("irsync", "--irsync", self.irsync, ok=False)
        self.assertEqual(p.returncode, 1)
        self.assertIn("pass --pair", p.stderr)
        self.assertEqual(self.rows(), [])
        # --pair puts this build there first.
        self.run_script("irsync", "--irsync", self.irsync, "--pair")
        with open(self.log) as f:
            self.assertEqual(f.readline().strip(), "pair --yes myserver")
        self.assertEqual([r["complete"] for r in self.rows()], ["yes"])

    def test_an_incomplete_run_fails_and_is_left_out(self):
        self.init()
        self.install_on_server()
        p = self.run_script("irsync", "--irsync", self.irsync, ok=False,
                            env={"FAKE_IRSYNC_PARTIAL": "1"})
        self.assertEqual(p.returncode, 1, p.stderr)
        rows = self.rows()
        self.assertTrue(rows[0]["complete"].startswith("no (entries and bytes"), rows)
        self.assertIn("1 incomplete run(s) of irsync", self.run_script("show").stdout)

    def test_a_changed_environment_stops_every_command(self):
        proc = os.path.join(self.tmp, "proc")
        os.makedirs(os.path.join(proc, "sys", "net", "core"))
        rmem = os.path.join(proc, "sys", "net", "core", "rmem_max")
        with open(rmem, "w") as f:
            f.write("212992\n")
        env = {"BENCH_LINK_PROC": proc}
        # Linux's settings, on any system.
        self.write_exe(os.path.join(self.bin, "uname"),
                       '#!/bin/sh\n[ "$1" = -s ] && echo Linux || echo "Linux 6.1.0"\n')
        self.init(env=env)
        self.install_on_server()
        with open(rmem, "w") as f:
            f.write("16777216\n")
        for args in (["rsync"], ["tar_nc"], ["irsync", "--irsync", self.irsync]):
            p = self.run_script(*args, ok=False, env=env)
            self.assertEqual(p.returncode, 1, p.stderr)
            self.assertIn("was: client net.core.rmem_max 212992", p.stderr)
            self.assertIn("now: client net.core.rmem_max 16777216", p.stderr)
            self.assertIn("start a new session", p.stderr)
        self.assertEqual(self.rows(), [])

    def test_server_cpu_is_that_of_the_users_systemd_group(self):
        env, stat = self.fake_user_group()
        self.init(env=env)
        self.assertIn("server cpu /user.slice/user-1000.slice", self.snapshot())
        self.install_on_server()
        self.run_script("irsync", "--irsync", self.irsync, env=dict(env, FAKE_CPU_STAT=stat))
        row = self.rows()[0]
        self.assertEqual(row["server_cpu_s"], "2.5", row)
        # The client's is that of the programs it started, whatever the system.
        float(row["client_cpu_s"])

    def test_without_a_user_group_the_server_cpu_is_unknown(self):
        proc = os.path.join(self.tmp, "proc")
        os.makedirs(proc)
        env = {"BENCH_LINK_PROC": proc}
        self.init(env=env)
        self.assertIn("server cpu none", self.snapshot())
        self.install_on_server()
        self.run_script("irsync", "--irsync", self.irsync, env=env)
        row = self.rows()[0]
        self.assertEqual(row["server_cpu_s"], "-", row)
        float(row["client_cpu_s"])

    def test_a_mac_reports_its_bytes_and_drops(self):
        for name, text in MAC_TOOLS.items():
            self.write_exe(os.path.join(self.bin, name), text)
        env = {"FAKE_NETSTAT_N": os.path.join(self.tmp, "netstat-n"),
               "FAKE_SSH_CONNECTION": "::1 50000 ::1 22"}
        self.init(env=env)
        snapshot = self.snapshot()
        for line in ("client kernel Darwin 25.6.0", "client kern.ipc.maxsockbuf 8388608",
                     "client net.inet.udp.recvspace 786896", "client nic en7 mtu 9000",
                     "server nic en7 mtu 9000"):
            self.assertIn(line, snapshot)
        self.install_on_server()
        self.run_script("irsync", "--irsync", self.irsync, env=env)
        row = self.rows()[0]
        # Each machine's drops are read twice around the other's: two calls.
        self.assertEqual((row["rx_bytes"], row["tx_bytes"], row["client_drops"],
                          row["server_drops"]), ("1000", "3000", "2", "2"), row)

    def test_a_changed_source_stops(self):
        self.init()
        with open(os.path.join(self.src, "new"), "w") as f:
            f.write("x")
        p = self.run_script("rsync", ok=False)
        self.assertIn("changed since this session started", p.stderr)

    def test_bad_arguments_are_refused(self):
        for dest, want in (("/", "must not be /"), ("/a b", "may hold only"),
                           ("a'b", "may hold only")):
            p = self.run_script("init", self.src, "myserver", dest, ok=False)
            self.assertEqual(p.returncode, 1, p.stderr)
            self.assertIn(want, p.stderr)
        p = self.run_script("rsync", ok=False)
        self.assertIn("no session yet", p.stderr)
        self.assertEqual(self.run_script("bogus", ok=False).returncode, 2)
        self.init()
        self.assertIn("-n takes a number", self.run_script("rsync", "-n", "x", ok=False).stderr)

    def test_a_relative_dest_is_under_the_home_on_the_server(self):
        self.run_script("init", self.src, "myserver", "bench/dest")
        state = os.path.join(self.tmp, "state")
        with open(os.path.join(state, "current")) as f:
            session = f.read().strip()
        with open(os.path.join(state, session, "session.json")) as f:
            saved = json.load(f)
        # The fake ssh runs in this test's working directory, its "home".
        self.assertEqual(saved["dest"], f"{os.getcwd()}/bench/dest")

    def test_sessions_lists_them_and_marks_the_current(self):
        self.init()
        out = self.run_script("sessions").stdout.splitlines()
        self.assertEqual(len(out), 1)
        self.assertTrue(out[0].endswith("-myserver (current)"), out)


if __name__ == "__main__":
    unittest.main()
