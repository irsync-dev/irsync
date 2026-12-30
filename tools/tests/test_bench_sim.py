"""Tests for tools/bench-sim.py, through tools/bench-sim.sh and uv. run
needs Linux; there a fake irsync stands in for the daemon and the client."""
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "tools", "bench-sim.sh")

# Enough of irsync for bench-sim: ids, a server entry, a daemon that says it
# listens and that netsim is on, and a client that copies SRC into the
# daemon's export (two levels above its config, in dest/).
IRSYNC = r"""#!/bin/sh
case "$1 $2" in
    "id add") exit 0 ;;
    "id list") case $XDG_CONFIG_HOME in */d/cfg) echo "daemon DID" ;; *) echo "client CID" ;; esac; exit 0 ;;
    "server add") exit 0 ;;
esac
[ -n "${FAKE_SEED_LOG:-}" ] && echo "$IRSYNC_NETSIM" | tr , '\n' | grep seed= >> "$FAKE_SEED_LOG"
if [ "$1" = daemon ]; then
    echo "listening on: 127.0.0.1:1"
    p=${IRSYNC_NETSIM#profile=}; p=${p%%,*}
    [ -n "${FAKE_NO_NETSIM:-}" ] || echo "WARN netsim active profile=$p side=Daemon"
    echo "WARN netsim: counts sent=10 queue_drops=0 loss_drops=3 outage_drops=0"
    trap 'exit 0' TERM
    while :; do sleep 0.1; done
fi
for a; do src=$prev; prev=$a; done
dest=$XDG_CONFIG_HOME/../../dest
cp -R "$src". "$dest"
[ -n "${FAKE_PARTIAL:-}" ] && rm -f "$dest/f1"
echo "irsync: warning: netsim: counts sent=99 queue_drops=0 loss_drops=40 outage_drops=0" >&2
echo "sent 1,234 bytes  received 5 bytes  10.00 bytes/sec"
"""


def run(*args, env=None, check=True):
    e = dict(os.environ)
    e.update(env or {})
    r = subprocess.run([SCRIPT, *args], capture_output=True, text=True, env=e)
    if check and r.returncode:
        raise AssertionError(f"bench-sim {' '.join(args)}: exit {r.returncode}\n{r.stderr}")
    return r


class TreeTest(unittest.TestCase):
    def test_big_like_a_source_has_its_bytes(self):
        with tempfile.TemporaryDirectory() as t:
            src = os.path.join(t, "src")
            os.makedirs(os.path.join(src, "a"))
            for name, n in (("a/f", 1000), ("g", 234)):
                with open(os.path.join(src, name), "wb") as f:
                    f.write(b"x" * n)
            big = os.path.join(t, "big")
            run("tree", "big", big, "--like", src)
            self.assertEqual(os.listdir(big), ["big.bin"])
            self.assertEqual(os.path.getsize(os.path.join(big, "big.bin")), 1234)

    def test_photos_are_the_same_every_time(self):
        with tempfile.TemporaryDirectory() as t:
            run("tree", "photos", os.path.join(t, "p1"))
            run("tree", "photos", os.path.join(t, "p2"))
            files = []
            for d, _, fs in os.walk(os.path.join(t, "p1")):
                files += [os.path.relpath(os.path.join(d, f), os.path.join(t, "p1")) for f in fs]
            self.assertEqual(len(files), 420)
            for rel in ("2024/album-0/IMG_0000.jpg", "2025/best-of/IMG_0000.jpg",
                        "2024/album-2/IMG_0020 (1).jpg", ".thumbs/dup-0000.jpg"):
                with open(os.path.join(t, "p1", rel), "rb") as a, \
                        open(os.path.join(t, "p2", rel), "rb") as b:
                    self.assertEqual(a.read(), b.read(), rel)
            with open(os.path.join(t, "p1", "2024/album-0/IMG_0000.jpg"), "rb") as a, \
                    open(os.path.join(t, "p1", "2025/best-of/IMG_0000.jpg"), "rb") as b:
                self.assertEqual(a.read(), b.read())

    def test_refuses_an_existing_directory(self):
        with tempfile.TemporaryDirectory() as t:
            r = run("tree", "photos", t, check=False)
            self.assertEqual(r.returncode, 2)
            self.assertIn("exists already", r.stderr)


class ShowTest(unittest.TestCase):
    def test_medians_ranges_and_ratio_to_the_reference(self):
        head = "run\tstarted\tcommit\tlabel\tsource\tprofile\twall_s\tdaemon_cpu_s\tsent_bytes\tloss_drops\tload1\tpsi_io_some10\tcomplete\n"
        rows = [("big", "test-far", "40.0"), ("big", "test-far", "44.0"), ("usr", "test-far", "120.0"),
                ("usr", "test-far", "140.0"), ("usr", "test-far", "999.0")]
        with tempfile.TemporaryDirectory() as t:
            path = os.path.join(t, "r.tsv")
            with open(path, "w") as f:
                f.write(head)
                for i, (src, prof, wall) in enumerate(rows):
                    done = "no (exit 1)" if wall == "999.0" else "yes"
                    f.write(f"{i}\t-\tabc\tL\t{src}\t{prof}\t{wall}\t10.0\t1\t0\t0.5\t0.0\t{done}\n")
            out = run("show", "--ref", "big", path).stdout
            plain = run("show", path).stdout
        self.assertEqual(plain.splitlines()[0].count("|"), plain.splitlines()[1].count("|"))
        self.assertEqual(out.splitlines()[0].count("|"), out.splitlines()[1].count("|"))
        self.assertIn("| L | big | test-far | 2 | 42.0 s | 40.0–44.0 s | 10.0 s | 1.00× |", out)
        self.assertIn("| L | usr | test-far | 2 | 130.0 s | 120.0–140.0 s | 10.0 s | 3.10× |", out)


@unittest.skipUnless(sys.platform.startswith("linux"), "run pins CPUs, Linux only")
class RunTest(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        self.dir = self.t.name
        self.src = os.path.join(self.dir, "src")
        os.makedirs(os.path.join(self.src, "sub"))
        for name in ("f1", "sub/f2"):
            with open(os.path.join(self.src, name), "w") as f:
                f.write(name)
        self.bin = os.path.join(self.dir, "irsync")
        with open(self.bin, "w") as f:
            f.write(IRSYNC)
        os.chmod(self.bin, 0o755)
        self.results = os.path.join(self.dir, "out", "r.tsv")

    def tearDown(self):
        self.t.cleanup()

    def bench(self, env=None, check=True, extra=()):
        return run("run", "-n", "2", "--profile", "test-far", "--irsync", self.bin,
                   "--results", self.results, "--work", os.path.join(self.dir, "work"),
                   "--quiet", "1000", "--label", "L", *extra, self.src, env=env, check=check)

    def rows(self):
        with open(self.results) as f:
            return [line.rstrip("\n").split("\t") for line in f][1:]

    def test_records_complete_runs(self):
        self.bench()
        rows = self.rows()
        self.assertEqual(len(rows), 2)
        for row in rows:
            self.assertEqual(row[3:6], ["L", "src", "test-far"])
            self.assertEqual(row[8], "1234")
            self.assertEqual(row[9], "43")  # 3 by the daemon, 40 by the client
            self.assertEqual(row[12], "yes")
        logs = os.path.join(self.dir, "out", "r-logs")
        self.assertTrue(os.path.exists(os.path.join(logs, "2-client.log")))

    def test_a_missing_file_makes_the_run_incomplete(self):
        r = self.bench(env={"FAKE_PARTIAL": "1"}, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertTrue(self.rows()[0][12].startswith("no (entries and bytes"))

    def test_a_seed_is_passed_to_both_sides(self):
        self.bench(extra=["--seed", "77"], env={"FAKE_SEED_LOG": os.path.join(self.dir, "seeds")})
        with open(os.path.join(self.dir, "seeds")) as f:
            seeds = sorted(set(f.read().split()))
        self.assertEqual(seeds, ["seed=77"])

    def test_refuses_a_build_without_netsim(self):
        r = self.bench(env={"FAKE_NO_NETSIM": "1"}, check=False)
        self.assertEqual(r.returncode, 2)
        self.assertIn("--features netsim", r.stderr)


if __name__ == "__main__":
    unittest.main()
