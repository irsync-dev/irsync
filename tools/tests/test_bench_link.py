"""Tests for tools/bench-link.py, through tools/bench-link.sh and uv, run
against this machine: a fake ssh runs the server's commands here, and a fake
irsync copies with cp."""
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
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
SSH_CONNECTION="127.0.0.1 50000 127.0.0.1 22"; export SSH_CONNECTION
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
"""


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

    def run_script(self, *args, ok=True, env=None):
        p = subprocess.run([SCRIPT, *args], env=dict(self.env, **(env or {})),
                           capture_output=True, text=True, timeout=120)
        if ok:
            self.assertEqual(p.returncode, 0, f"{args}:\n{p.stdout}\n{p.stderr}")
        return p

    def init(self, *extra, env=None):
        return self.run_script("init", *extra, "--port", str(free_port()),
                               self.src, "myserver", self.dest, env=env)

    def rows(self):
        state = os.path.join(self.tmp, "state")
        with open(os.path.join(state, "current")) as f:
            session = f.read().strip()
        with open(os.path.join(state, session, "results.tsv")) as f:
            lines = [line.rstrip("\n").split("\t") for line in f]
        return [dict(zip(lines[0], line)) for line in lines[1:]]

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

    def test_irsync_stops_when_the_server_runs_another_build(self):
        self.init()
        p = self.run_script("irsync", "--irsync", self.irsync, ok=False)
        self.assertEqual(p.returncode, 1)
        self.assertIn("pass --pair", p.stderr)
        self.assertEqual(self.rows(), [])
        # --pair puts this build there first.
        self.run_script("irsync", "--irsync", self.irsync, "--pair")
        with open(self.log) as f:
            self.assertEqual(f.readline().strip(), "pair myserver")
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
