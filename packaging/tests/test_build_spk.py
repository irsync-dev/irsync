"""Tests for build-spk.sh, the Synology packages (ADR-0079-synology-packages).

They build both packages from a fake release archive, open them, and run
their scripts with the variables DSM sets, on this machine. Whether DSM
accepts them is checked by hand on a NAS (the ADR says when).
"""
import hashlib
import io
import json
import os
import shutil
import signal
import subprocess
import tarfile
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.dirname(HERE)
BUILD = os.path.join(PKG, "build-spk.sh")
ARCHIVE = "irsync-x86_64-unknown-linux-musl.tar.xz"
SCRIPTS = ["preinst", "postinst", "preuninst", "postuninst", "preupgrade", "postupgrade",
           "start-stop-status"]
# A fake irsync: --version, config list and set (kept in a file), and serve,
# which writes what it was started with and then waits to be stopped. With
# FAKE_SERVE=dies, serve stops at once, as on a bad config; with
# FAKE_SERVE=stuck it ignores SIGTERM and has a helper in a session of its own,
# as irsync serve starts the daemon and the panel, which has a helper too.
FAKE_IRSYNC = r"""#!/bin/sh
conf="$XDG_CONFIG_HOME/fake.conf"
case "$1" in
  --version) echo "irsync 9.9.9 (fake)" ;;
  config)
    case "$2" in
      list) [ -f "$conf" ] && cat "$conf"; exit 0 ;;
      set) k=$3; shift 3; mkdir -p "$XDG_CONFIG_HOME"; echo "$k = $*" >> "$conf" ;;
    esac ;;
  serve)
    [ "$FAKE_SERVE" = dies ] && { echo "bad config" >&2; exit 1; }
    if [ "$FAKE_SERVE" = stuck ]; then
      trap '' TERM
      setsid sh -c 'sleep 300 & echo "$$ $!" > "$HOME/h.tmp"; mv "$HOME/h.tmp" "$HOME/helpers"; wait' &
      while :; do sleep 0.1; done
    fi
    { echo "args: $*"; echo "user: $(id -un)"; echo "XDG_CONFIG_HOME=$XDG_CONFIG_HOME"
      echo "XDG_STATE_HOME=$XDG_STATE_HOME"; echo "HOME=$HOME"; } > "$HOME/serve-started.tmp"
    mv "$HOME/serve-started.tmp" "$HOME/serve-started"
    trap 'echo stopped > "$HOME/serve-stopped"; exit 0' TERM
    while :; do sleep 0.1; done ;;
esac
"""


def make_archive(folder, with_fileset=True):
    os.makedirs(folder, exist_ok=True)
    path = os.path.join(folder, ARCHIVE)
    top = "irsync-x86_64-unknown-linux-musl/"
    files = {"irsync": (FAKE_IRSYNC, 0o755), "LICENSE": ("license text\n", 0o644),
             "README.md": ("readme\n", 0o644)}
    if with_fileset:
        files["fileset"] = ("#!/bin/sh\necho fileset\n", 0o755)
    with tarfile.open(path, "w:xz") as tar:
        for name, (text, mode) in files.items():
            data = text.encode()
            ti = tarfile.TarInfo(top + name)
            ti.size, ti.mode, ti.mtime = len(data), mode, 1767225600
            tar.addfile(ti, io.BytesIO(data))
    return path


def build(archives, version, out):
    return subprocess.run([BUILD, archives, version, out], capture_output=True, text=True)


def members(spk):
    with tarfile.open(spk) as tar:
        return {m.name: (m, tar.extractfile(m).read() if m.isfile() else None)
                for m in tar.getmembers()}


def info(spk):
    text = members(spk)["INFO"][1].decode()
    pairs = {}
    for line in text.splitlines():
        key, _, value = line.partition("=")
        assert value.startswith('"') and value.endswith('"'), line
        pairs[key] = value[1:-1]
    return pairs


class Built(unittest.TestCase):
    """Both packages of one build, for the tests that only read them."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp()
        make_archive(os.path.join(cls.tmp, "in"))
        cls.out = os.path.join(cls.tmp, "out")
        r = build(os.path.join(cls.tmp, "in"), "0.1.0-beta.12", cls.out)
        if r.returncode:
            raise AssertionError(f"build failed: {r.stderr}")
        cls.spk = {dsm: os.path.join(cls.out, f"irsync-0.1.0-beta.12-dsm{dsm}-x86_64.spk")
                   for dsm in (6, 7)}

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp)

    def test_writes_one_package_per_dsm(self):
        self.assertEqual(sorted(os.listdir(self.out)),
                         ["irsync-0.1.0-beta.12-dsm6-x86_64.spk",
                          "irsync-0.1.0-beta.12-dsm7-x86_64.spk"])

    def test_the_outer_archive_is_a_plain_tar(self):
        for spk in self.spk.values():
            with open(spk, "rb") as f:
                head = f.read(512)
            self.assertEqual(head[257:262], b"ustar", spk)

    def test_info_fields(self):
        for dsm, spk in self.spk.items():
            i = info(spk)
            self.assertEqual(i["package"], "irsync")
            self.assertEqual(i["displayname"], "irsync")
            self.assertEqual(i["maintainer"], "irsync")
            self.assertEqual(i["adminport"], "8733")
            self.assertEqual(i["adminprotocol"], "https")
            self.assertEqual(i["dsmuidir"], "app")
            self.assertIn("geminilake", i["arch"].split())
            # The generic name too, for models that are not in the list.
            self.assertIn("x86_64", i["arch"].split())
            self.assertIn("0.1.0-beta.12", i["description"])
            pkg = members(spk)["package.tgz"][1]
            self.assertEqual(i["checksum"], hashlib.md5(pkg).hexdigest())

    def test_os_min_ver_per_dsm(self):
        self.assertEqual(info(self.spk[7])["os_min_ver"], "7.0-40000")
        self.assertEqual(info(self.spk[6])["os_min_ver"], "6.2-23739")

    def test_privilege_runs_as_the_package_user(self):
        for dsm, spk in self.spk.items():
            p = json.loads(members(spk)["conf/privilege"][1])
            self.assertEqual(p["defaults"], {"run-as": "package"})
            self.assertEqual(p["username"], "irsync")
            roots = {c["action"] for c in p.get("ctrl-script", []) if c["run-as"] == "root"}
            if dsm == 7:
                self.assertEqual(roots, set())
            else:
                # DSM 6 keeps the data itself across an upgrade (point 3).
                self.assertEqual(roots, set(SCRIPTS) - {"start-stop-status"})

    def test_resource_declares_the_panel_port(self):
        for spk in self.spk.values():
            m = members(spk)
            r = json.loads(m["conf/resource"][1])
            sc_name = r["port-config"]["protocol-file"]
            with tarfile.open(fileobj=io.BytesIO(m["package.tgz"][1])) as tar:
                sc = tar.extractfile(sc_name).read().decode()
            self.assertIn('dst.ports="8733/tcp"', sc)

    def test_icons_per_dsm(self):
        from struct import unpack
        sizes = {7: 64, 6: 72}
        for dsm, spk in self.spk.items():
            m = members(spk)
            for name, size in (("PACKAGE_ICON.PNG", sizes[dsm]), ("PACKAGE_ICON_256.PNG", 256)):
                data = m[name][1]
                self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n", name)
                self.assertEqual(unpack(">II", data[16:24]), (size, size), (dsm, name))

    def test_scripts_are_there_and_executable(self):
        for spk in self.spk.values():
            m = members(spk)
            for name in SCRIPTS:
                ti, data = m[f"scripts/{name}"]
                self.assertEqual(ti.mode, 0o755, name)
                r = subprocess.run(["sh", "-n"], input=data, capture_output=True)
                self.assertEqual(r.returncode, 0, (name, r.stderr))

    def test_program_runs_from_package_tgz(self):
        m = members(self.spk[7])
        with tempfile.TemporaryDirectory() as d:
            with tarfile.open(fileobj=io.BytesIO(m["package.tgz"][1])) as tar:
                names = tar.getnames()
                tar.extractall(d, filter="data")
            for need in ("bin/irsync", "bin/fileset", "LICENSE", "app/config"):
                self.assertIn(need, names)
            r = subprocess.run([os.path.join(d, "bin", "irsync"), "--version"],
                               capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), "irsync 9.9.9 (fake)")

    def test_menu_link_opens_the_panel(self):
        m = members(self.spk[7])
        with tarfile.open(fileobj=io.BytesIO(m["package.tgz"][1])) as tar:
            config = json.loads(tar.extractfile("app/config").read())
            names = tar.getnames()
        (entry,) = config[".url"].values()
        self.assertEqual((entry["type"], entry["protocol"], entry["port"]), ("url", "https", "8733"))
        for size in (16, 24, 32, 48, 64, 72, 256):
            self.assertIn("app/" + entry["icon"].format(size), names)

    def test_owners_and_times_are_fixed(self):
        for spk in self.spk.values():
            m = members(spk)
            with tarfile.open(spk) as outer, \
                    tarfile.open(fileobj=io.BytesIO(m["package.tgz"][1])) as inner:
                infos = outer.getmembers() + inner.getmembers()
            for ti in infos:
                self.assertEqual((ti.uid, ti.gid, ti.uname, ti.gname), (0, 0, "root", "root"), ti.name)
                self.assertEqual(ti.mtime, 1767225600, ti.name)


class Build(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.archives = os.path.join(self.tmp, "in")

    def test_two_builds_give_the_same_bytes(self):
        make_archive(self.archives)
        a, b = os.path.join(self.tmp, "a"), os.path.join(self.tmp, "b")
        self.assertEqual(build(self.archives, "0.1.0", a).returncode, 0)
        time.sleep(1.1)
        self.assertEqual(build(self.archives, "0.1.0", b).returncode, 0)
        for name in os.listdir(a):
            with open(os.path.join(a, name), "rb") as fa, open(os.path.join(b, name), "rb") as fb:
                self.assertEqual(fa.read(), fb.read(), name)

    def test_package_versions_order_betas_before_their_release(self):
        make_archive(self.archives)
        out = os.path.join(self.tmp, "out")
        for version, want in (("0.1.0-beta.12", "0.1.0-12"), ("0.1.0", "0.1.0-1000"),
                              ("1.2.3-beta.1", "1.2.3-1")):
            self.assertEqual(build(self.archives, version, out).returncode, 0, version)
            self.assertEqual(info(os.path.join(out, f"irsync-{version}-dsm7-x86_64.spk"))["version"],
                             want)

    def test_refuses_other_versions(self):
        make_archive(self.archives)
        for version in ("0.1.0-alpha.3", "0.1.0-rc.1", "0.1", "v0.1.0", "0.1.0-beta.1000"):
            r = build(self.archives, version, os.path.join(self.tmp, "out"))
            self.assertNotEqual(r.returncode, 0, version)
            self.assertIn(version, r.stderr)

    def test_a_missing_archive_fails_clearly(self):
        os.makedirs(self.archives)
        r = build(self.archives, "0.1.0", os.path.join(self.tmp, "out"))
        self.assertEqual(r.returncode, 1)
        self.assertIn(f"missing {os.path.join(self.archives, ARCHIVE)}", r.stderr)

    def test_an_archive_without_fileset_fails_clearly(self):
        make_archive(self.archives, with_fileset=False)
        r = build(self.archives, "0.1.0", os.path.join(self.tmp, "out"))
        self.assertEqual(r.returncode, 1)
        self.assertIn("fileset", r.stderr)


class Scripts(unittest.TestCase):
    """The package's scripts, run here with the variables DSM gives them."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp()
        make_archive(os.path.join(cls.tmp, "in"))
        out = os.path.join(cls.tmp, "out")
        r = build(os.path.join(cls.tmp, "in"), "0.1.0", out)
        if r.returncode:
            raise AssertionError(f"build failed: {r.stderr}")
        cls.spk = os.path.join(out, "irsync-0.1.0-dsm7-x86_64.spk")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp)

    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.root)
        self.dest = os.path.join(self.root, "appstore", "irsync")
        self.scripts = os.path.join(self.root, "scripts")
        os.makedirs(self.dest)
        m = members(self.spk)
        with tarfile.open(fileobj=io.BytesIO(m["package.tgz"][1])) as tar:
            tar.extractall(self.dest, filter="data")
        os.makedirs(self.scripts)
        for name in SCRIPTS:
            path = os.path.join(self.scripts, name)
            with open(path, "wb") as f:
                f.write(m[f"scripts/{name}"][1])
            os.chmod(path, 0o755)
        self.volumes = os.path.join(self.root, "volume")
        for v in ("1", "2"):
            os.makedirs(self.volumes + v)
        self.addCleanup(self.stop_quietly)

    def env(self, dsm, **extra):
        env = {"PATH": os.environ["PATH"], "SYNOPKG_PKGNAME": "irsync",
               "SYNOPKG_PKGDEST": self.dest, "IRSYNC_SPK_VOLUMES": self.volumes + "[0-9]*",
               "IRSYNC_SPK_START_WAIT": "1", "IRSYNC_SPK_STOP_WAIT": "2"}
        if dsm == 7:
            env["SYNOPKG_PKGVAR"] = os.path.join(self.root, "var")
            os.makedirs(env["SYNOPKG_PKGVAR"], exist_ok=True)
        env.update(extra)
        return env

    def var(self, dsm):
        return os.path.join(self.root, "var") if dsm == 7 else os.path.join(self.dest, "var")

    def run_script(self, name, dsm, *args, **extra):
        return subprocess.run([os.path.join(self.scripts, name), *args], env=self.env(dsm, **extra),
                              capture_output=True, text=True, timeout=60)

    def stop_quietly(self):
        for dsm in (6, 7):
            if os.path.exists(os.path.join(self.var(dsm), "irsync.pid")):
                self.run_script("start-stop-status", dsm, "stop")

    def wait_for(self, path):
        for _ in range(100):
            if os.path.exists(path):
                return
            time.sleep(0.05)
        self.fail(f"{path} never appeared")

    def test_start_status_stop(self):
        for dsm in (7, 6):
            with self.subTest(dsm=dsm):
                if dsm == 6:
                    self.assertEqual(self.run_script("postinst", dsm).returncode, 0)
                var = self.var(dsm)
                self.assertEqual(self.run_script("start-stop-status", dsm, "status").returncode, 3)
                self.assertEqual(self.run_script("start-stop-status", dsm, "start").returncode, 0)
                self.wait_for(os.path.join(var, "serve-started"))
                with open(os.path.join(var, "serve-started")) as f:
                    started = f.read()
                self.assertIn("args: serve --setup\n", started)
                self.assertIn(f"XDG_CONFIG_HOME={var}/config", started)
                self.assertIn(f"XDG_STATE_HOME={var}/state", started)
                self.assertIn(f"HOME={var}", started)
                self.assertEqual(self.run_script("start-stop-status", dsm, "status").returncode, 0)
                # A second start leaves the running one alone.
                with open(os.path.join(var, "irsync.pid")) as f:
                    pid = f.read()
                self.assertEqual(self.run_script("start-stop-status", dsm, "start").returncode, 0)
                with open(os.path.join(var, "irsync.pid")) as f:
                    self.assertEqual(f.read(), pid)
                self.assertEqual(self.run_script("start-stop-status", dsm, "stop").returncode, 0)
                self.wait_for(os.path.join(var, "serve-stopped"))
                self.assertEqual(self.run_script("start-stop-status", dsm, "status").returncode, 3)
                self.assertFalse(os.path.exists(os.path.join(var, "irsync.pid")))

    def test_start_fails_when_irsync_stops_at_once(self):
        for dsm in (7, 6):
            with self.subTest(dsm=dsm):
                var = self.var(dsm)
                r = self.run_script("start-stop-status", dsm, "start", FAKE_SERVE="dies")
                self.assertEqual(r.returncode, 1)
                self.assertFalse(os.path.exists(os.path.join(var, "irsync.pid")))
                with open(os.path.join(var, "irsync.log")) as f:
                    log = f.read()
                self.assertIn("bad config\n", log)
                self.assertIn("irsync stopped right after its start", log)
                self.assertEqual(self.run_script("start-stop-status", dsm, "status").returncode, 3)

    @unittest.skipUnless(os.path.exists("/proc/self/status"), "DSM is Linux: needs /proc")
    def test_a_forced_stop_ends_the_helpers_too(self):
        var = self.var(7)
        r = self.run_script("start-stop-status", 7, "start", FAKE_SERVE="stuck")
        self.assertEqual(r.returncode, 0)
        self.wait_for(os.path.join(var, "helpers"))
        with open(os.path.join(var, "helpers")) as f:
            pids = [int(p) for p in f.read().split()]
        with open(os.path.join(var, "irsync.pid")) as f:
            pids.append(int(f.read()))
        self.addCleanup(self.kill_quietly, pids)
        self.assertEqual([p for p in pids if not self.alive(p)], [])
        self.assertEqual(self.run_script("start-stop-status", 7, "stop").returncode, 0)
        for _ in range(100):
            left = [p for p in pids if self.alive(p)]
            if not left:
                break
            time.sleep(0.05)
        self.assertEqual(left, [])

    @staticmethod
    def alive(pid):
        """Whether pid runs; one that ended but was not collected does not."""
        try:
            with open(f"/proc/{pid}/stat") as f:
                return f.read().rpartition(")")[2].split()[0] != "Z"
        except (FileNotFoundError, ProcessLookupError):
            return False

    @classmethod
    def kill_quietly(cls, pids):
        for pid in pids:
            if cls.alive(pid):
                os.kill(pid, signal.SIGKILL)

    def test_status_after_a_crash_says_not_running(self):
        var = self.var(7)
        os.makedirs(var, exist_ok=True)
        with open(os.path.join(var, "irsync.pid"), "w") as f:
            f.write("999999\n")
        self.assertEqual(self.run_script("start-stop-status", 7, "status").returncode, 3)

    def test_a_long_log_is_rotated_while_irsync_runs(self):
        # irsync runs for months; DSM asks for the status now and then, and
        # that keeps the log from filling the disk.
        var = self.var(7)
        self.run_script("start-stop-status", 7, "start")
        self.wait_for(os.path.join(var, "serve-started"))
        log = os.path.join(var, "irsync.log")
        with open(log, "a") as f:
            f.write("x" * 5_000_001)
        self.assertEqual(self.run_script("start-stop-status", 7, "status").returncode, 0)
        self.assertEqual(os.path.getsize(log), 0)
        self.assertGreater(os.path.getsize(log + ".1"), 5_000_000)

    def test_log_names_the_log_file(self):
        r = self.run_script("start-stop-status", 7, "log")
        self.assertEqual(r.stdout.strip(), os.path.join(self.var(7), "irsync.log"))

    def test_first_start_sets_browse_roots_to_the_volumes(self):
        var = self.var(7)
        self.run_script("start-stop-status", 7, "start")
        self.wait_for(os.path.join(var, "serve-started"))
        with open(os.path.join(var, "config", "fake.conf")) as f:
            self.assertEqual(f.read(), f"daemon.browse_roots = {self.volumes}1 {self.volumes}2\n")
        # Set once: a later start leaves the user's choice alone.
        self.run_script("start-stop-status", 7, "stop")
        with open(os.path.join(var, "config", "fake.conf"), "w") as f:
            f.write("daemon.browse_roots = /volume1/photos\n")
        os.remove(os.path.join(var, "serve-started"))
        self.run_script("start-stop-status", 7, "start")
        self.wait_for(os.path.join(var, "serve-started"))
        with open(os.path.join(var, "config", "fake.conf")) as f:
            self.assertEqual(f.read(), "daemon.browse_roots = /volume1/photos\n")

    def test_dsm6_upgrade_keeps_the_data(self):
        upgrade = os.path.join(self.root, "upgrade-tmp")
        os.makedirs(upgrade)
        var = self.var(6)
        self.assertEqual(self.run_script("postinst", 6).returncode, 0)
        os.makedirs(os.path.join(var, "config", "irsync"))
        with open(os.path.join(var, "config", "irsync", "daemon_ed25519"), "w") as f:
            f.write("key\n")
        self.assertEqual(self.run_script("preupgrade", 6,
                                         SYNOPKG_TEMP_UPGRADE_FOLDER=upgrade).returncode, 0)
        # DSM replaces the package's folder.
        shutil.rmtree(var)
        self.assertEqual(self.run_script("postinst", 6).returncode, 0)
        self.assertEqual(self.run_script("postupgrade", 6,
                                         SYNOPKG_TEMP_UPGRADE_FOLDER=upgrade).returncode, 0)
        with open(os.path.join(var, "config", "irsync", "daemon_ed25519")) as f:
            self.assertEqual(f.read(), "key\n")
        self.assertEqual(os.listdir(upgrade), [])

    def test_dsm6_upgrade_drops_what_a_failed_one_left(self):
        upgrade = os.path.join(self.root, "upgrade-tmp")
        kept = os.path.join(upgrade, "var")
        os.makedirs(kept)
        with open(os.path.join(kept, "removed-since"), "w") as f:
            f.write("old\n")
        var = self.var(6)
        os.makedirs(var)
        with open(os.path.join(var, "key"), "w") as f:
            f.write("new\n")
        self.assertEqual(self.run_script("preupgrade", 6,
                                         SYNOPKG_TEMP_UPGRADE_FOLDER=upgrade).returncode, 0)
        self.assertEqual(os.listdir(kept), ["key"])

    def test_dsm6_upgrade_keeps_the_leftover_when_there_is_no_data(self):
        # An upgrade that failed before postupgrade put the data back leaves
        # an empty data folder: the leftover holds the only keys.
        upgrade = os.path.join(self.root, "upgrade-tmp")
        kept = os.path.join(upgrade, "var")
        os.makedirs(kept)
        with open(os.path.join(kept, "key"), "w") as f:
            f.write("only\n")
        os.makedirs(self.var(6))
        self.assertEqual(self.run_script("preupgrade", 6,
                                         SYNOPKG_TEMP_UPGRADE_FOLDER=upgrade).returncode, 0)
        self.assertEqual(os.listdir(kept), ["key"])

    def test_dsm7_install_scripts_touch_nothing(self):
        for name in ("postinst", "preupgrade", "postupgrade"):
            r = self.run_script(name, 7, SYNOPKG_TEMP_UPGRADE_FOLDER=os.path.join(self.root, "none"))
            self.assertEqual(r.returncode, 0, (name, r.stderr))
        self.assertFalse(os.path.exists(os.path.join(self.dest, "var")))
        self.assertFalse(os.path.exists(os.path.join(self.root, "none")))


if __name__ == "__main__":
    unittest.main()
