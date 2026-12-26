"""Tests for tools/relay-probe-link.py, through tools/relay-probe-link.sh and
uv. run needs Linux; there fakes stand in for pasta, the probe and the
network tools."""
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "tools", "relay-probe-link.sh")

# pasta: runs the script's last command line, the probe, with no sandbox and
# no shaping. The script is the last argument.
PASTA = r"""#!/bin/sh
for a; do script=$a; done
[ -n "$FAKE_SCRIPTS" ] && printf '%s\n---\n' "$script" >> "$FAKE_SCRIPTS"
probe=$(printf '%s\n' "$script" | grep -E '(^|exec ).*probe (iroh|irsync) 1$' | sed 's/^exec //')
exec sh -c "$probe"
"""

# The probe: online after 480 ms as iroh; as irsync after 25 s and two
# retries, or never when FAKE_NEVER is set.
PROBE = r"""#!/bin/sh
[ -n "$FAKE_FAIL" ] && { echo "no network" >&2; exit 1; }
if [ "$1" = iroh ]; then printf 'iroh\t1\t3\t480\t0\n'
elif [ -n "$FAKE_NEVER" ]; then printf 'irsync\t1\t3\tnever\t4\n'
else printf 'irsync\t1\t3\t25000\t2\n'; fi
echo "$1: 1 runs" >&2
"""


def run(*args, env=None, check=True):
    e = dict(os.environ)
    e.update(env or {})
    done = subprocess.run([SCRIPT, *args], capture_output=True, text=True, env=e)
    if check and done.returncode != 0:
        raise AssertionError(f"{args}: exit {done.returncode}\n{done.stdout}{done.stderr}")
    return done


class ScriptTests(unittest.TestCase):
    def test_help_names_the_commands(self):
        out = run("--help").stdout
        for word in ("list", "run", "script", "summary", "relay_probe"):
            self.assertIn(word, out)

    def test_list_gives_every_profile_its_sources(self):
        out = run("list").stdout
        for name in ("clean", "4g-good", "4g-vehicle", "4g-weak", "3g", "udp-blocked"):
            self.assertIn(f"{name}: ", out)
        self.assertIn("arXiv:1909.03875", out)
        self.assertIn("chosen", out)

    def test_the_control_runs_the_probe_and_nothing_else(self):
        out = run("script", "--mode", "iroh", "--probe", "/x/probe", "clean").stdout
        self.assertEqual(out, "exec /x/probe iroh 1\n")

    def test_a_profile_shapes_both_directions_and_wakes_the_radio(self):
        out = run("script", "--mode", "irsync", "--probe", "/x/probe", "4g-vehicle").stdout
        self.assertIn("tc qdisc add dev $IF root handle 1: netem delay 30ms 20ms", out)
        self.assertIn("tc qdisc add dev ifb0 root handle 1: netem delay 30ms 20ms", out)
        self.assertIn("plug release_indefinite", out)
        self.assertIn("\n/x/probe irsync 1\n", out)
        self.assertNotIn("nft", out)

    def test_only_the_blocked_profile_drops_udp(self):
        out = run("script", "--mode", "iroh", "udp-blocked").stdout
        self.assertIn("udp dport != 53 drop", out)

    def test_both_modes_of_a_run_get_the_same_link(self):
        def link(mode):
            text = run("script", "--mode", mode, "--run", "7", "--probe", "p", "4g-weak").stdout
            return text.replace(f"p {mode} 1", "PROBE")
        self.assertEqual(link("iroh"), link("irsync"))

    def test_the_seed_and_the_run_change_the_link(self):
        base = run("script", "--mode", "iroh", "4g-weak").stdout
        self.assertEqual(base, run("script", "--mode", "iroh", "4g-weak").stdout)
        self.assertNotEqual(base, run("script", "--mode", "iroh", "--seed", "2", "4g-weak").stdout)
        self.assertNotEqual(base, run("script", "--mode", "iroh", "--run", "2", "4g-weak").stdout)

    def test_a_blackout_loses_everything_and_ends(self):
        # Some run among the first twenty of 4g-weak has a blackout in it.
        for n in range(1, 21):
            out = run("script", "--mode", "iroh", "--run", str(n), "4g-weak").stdout
            changes = [line for line in out.splitlines() if "netem" in line and "$IF" in line]
            dark = [i for i, line in enumerate(changes) if "loss 100%" in line]
            if dark and dark[-1] + 1 < len(changes):
                self.assertNotIn("loss 100%", changes[dark[-1] + 1])
                return
        self.fail("no blackout in twenty runs")

    def test_an_unknown_profile_is_refused(self):
        done = run("script", "wifi", check=False)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("no profile wifi", done.stderr)

    def test_summary_counts_the_runs_by_time(self):
        rows = [("p", "iroh", 1, 1, 3, 480, 0), ("p", "iroh", 2, 2, 3, 4000, 0),
                ("p", "iroh", 3, 3, 3, 7000, 0), ("p", "iroh", 4, 4, 3, "never", 0),
                ("p", "irsync", 1, 1, 3, 21000, 3)]
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "rows.tsv")
            with open(path, "w") as f:
                f.writelines("\t".join(str(c) for c in row) + "\n" for row in rows)
            lines = run("summary", path).stdout.splitlines()
        self.assertEqual(lines[0].split()[:3], ["profile", "mode", "runs"])
        #                     runs <3 3-5 5-20 >=20 never
        self.assertEqual(lines[1].split()[:8], ["p", "iroh", "4", "1", "1", "1", "0", "1"])
        self.assertEqual(lines[1].split()[8:], ["7.0", "s", "never", "0"])
        self.assertEqual(lines[2].split()[:8], ["p", "irsync", "1", "0", "0", "0", "1", "0"])
        self.assertEqual(lines[2].split()[-1], "1")


@unittest.skipUnless(sys.platform == "linux", "run shapes the link with Linux's tc")
class RunTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = tmp.name
        bin_dir = os.path.join(self.tmp, "bin")
        os.mkdir(bin_dir)
        for name, text in (("pasta", PASTA), ("probe", PROBE), ("ip", "#!/bin/sh\n"),
                           ("tc", "#!/bin/sh\n"), ("nft", "#!/bin/sh\n")):
            path = os.path.join(bin_dir, name)
            with open(path, "w") as f:
                f.write(text)
            os.chmod(path, 0o755)
        self.probe = os.path.join(bin_dir, "probe")
        self.env = {"PATH": bin_dir + os.pathsep + os.environ["PATH"]}

    def test_run_prints_each_run_and_the_summary(self):
        tsv = os.path.join(self.tmp, "rows.tsv")
        scripts = os.path.join(self.tmp, "scripts")
        out = run("run", "-n", "2", "--jobs", "1", "--probe", self.probe, "--tsv", tsv,
                  "clean", "3g", env=dict(self.env, FAKE_SCRIPTS=scripts)).stdout
        rows = [line.split("\t") for line in out.splitlines() if "\t" in line]
        self.assertEqual([r[:3] for r in rows],
                         [[p, m, n] for p in ("clean", "3g") for n in ("1", "2")
                          for m in ("iroh", "irsync")])
        self.assertEqual(rows[0][4:], ["3", "480", "0"])
        self.assertEqual(rows[1][4:], ["3", "25000", "2"])
        # Both modes of a run have the same seed; the next run has another.
        self.assertEqual(rows[4][3], rows[5][3])
        self.assertNotEqual(rows[4][3], rows[6][3])
        with open(tsv) as f:
            self.assertEqual([line.rstrip("\n").split("\t") for line in f], rows)
        table = out.split("\n\n")[-1].splitlines()
        self.assertEqual(table[1].split()[:8], ["clean", "iroh", "2", "2", "0", "0", "0", "0"])
        self.assertEqual(table[4].split()[:8], ["3g", "irsync", "2", "0", "0", "0", "2", "0"])
        self.assertEqual(table[4].split()[-1], "2")
        with open(scripts) as f:
            sent = f.read().split("\n---\n")
        self.assertEqual(sent[0], f"exec {self.probe} iroh 1\n")
        self.assertIn("delay 240ms", sent[4])

    def test_never_is_counted_and_not_timed(self):
        out = run("run", "-n", "1", "--mode", "irsync", "--probe", self.probe, "clean",
                  env=dict(self.env, FAKE_NEVER="1")).stdout
        row = out.split("\n\n")[-1].splitlines()[1].split()
        self.assertEqual(row[:10], ["clean", "irsync", "1", "0", "0", "0", "0", "1", "never",
                                    "never"])

    def test_a_failing_first_run_stops_the_rest(self):
        done = run("run", "-n", "5", "--probe", self.probe, "clean", check=False,
                   env=dict(self.env, FAKE_FAIL="1"))
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("no network", done.stderr)
        self.assertIn("the first run failed", done.stderr)

    def test_a_missing_probe_says_how_to_build_it(self):
        done = run("run", "--probe", os.path.join(self.tmp, "none"), "clean", check=False,
                   env=self.env)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("cargo build -p irsync --example relay_probe", done.stderr)


if __name__ == "__main__":
    unittest.main()
