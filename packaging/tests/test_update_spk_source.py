"""Tests for update-spk-source.sh: the Synology package sources on
dist.irsync.org (ADR-0079-synology-packages, point 7)."""
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest

from test_build_spk import build, make_archive

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.dirname(HERE)
UPDATE = os.path.join(PKG, "update-spk-source.sh")
BASE = "https://dist.irsync.org"


def spk_name(version, dsm):
    return f"irsync-{version}-dsm{dsm}-x86_64.spk"


class Sources(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.root = tempfile.mkdtemp()
        cls.archives = os.path.join(cls.root, "in")
        make_archive(cls.archives)
        cls.built = {}

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.root)

    def setUp(self):
        self.repo = tempfile.mkdtemp(dir=self.root)

    def spks(self, version):
        """Both packages of version, built once."""
        if version not in self.built:
            out = os.path.join(self.root, "spk-" + version)
            r = build(self.archives, version, out)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.built[version] = out
        return self.built[version]

    def update(self, versions, keep=3, check=True):
        for v in versions:
            r = subprocess.run([UPDATE, self.repo, self.spks(v), str(keep)], capture_output=True,
                               text=True)
            if check:
                self.assertEqual(r.returncode, 0, r.stderr)
        return r

    def source(self, channel, dsm):
        path = os.path.join(self.repo, "synology", *([] if channel == "stable" else [channel]),
                            f"dsm{dsm}.json")
        with open(path) as f:
            return json.load(f)

    def versions(self, channel, dsm):
        return [p["version"] for p in self.source(channel, dsm)["packages"]]

    def folder(self, channel):
        return os.path.join(self.repo, "synology", *([] if channel == "stable" else [channel]))

    def files(self, channel):
        return sorted(n for n in os.listdir(self.folder(channel)) if n.endswith(".spk"))

    def snapshot(self):
        found = {}
        for top, _, names in os.walk(self.repo):
            for n in names:
                with open(os.path.join(top, n), "rb") as f:
                    found[os.path.relpath(os.path.join(top, n), self.repo)] = f.read()
        return found

    def test_a_stable_release_goes_into_both_sources(self):
        self.update(["0.1.0"])
        for channel in ("stable", "beta"):
            self.assertEqual(self.files(channel), [spk_name("0.1.0", 6), spk_name("0.1.0", 7)])
            for dsm in (6, 7):
                self.assertEqual(self.versions(channel, dsm), ["0.1.0-1000"])

    def test_a_beta_goes_into_the_beta_source_only(self):
        self.update(["0.1.0", "0.2.0-beta.1"])
        self.assertEqual(self.files("stable"), [spk_name("0.1.0", 6), spk_name("0.1.0", 7)])
        for dsm in (6, 7):
            self.assertEqual(self.versions("stable", dsm), ["0.1.0-1000"])
            self.assertEqual(self.versions("beta", dsm), ["0.2.0-1"])

    def test_before_any_stable_release_the_stable_source_is_empty(self):
        self.update(["0.1.0-beta.1"])
        for dsm in (6, 7):
            self.assertEqual(self.source("stable", dsm)["packages"], [])
            self.assertEqual(self.versions("beta", dsm), ["0.1.0-1"])

    def test_each_source_lists_its_own_dsm_newest_only(self):
        self.update(["0.1.0-beta.9", "0.1.0-beta.10", "0.1.0-beta.2"])
        for dsm in (6, 7):
            (entry,) = self.source("beta", dsm)["packages"]
            self.assertEqual(entry["version"], "0.1.0-10")
            self.assertEqual(entry["link"], f"{BASE}/synology/beta/{spk_name('0.1.0-beta.10', dsm)}")

    def test_entry_fields(self):
        self.update(["0.1.0"])
        for channel, sub in (("stable", "synology"), ("beta", "synology/beta")):
            for dsm in (6, 7):
                (entry,) = self.source(channel, dsm)["packages"]
                path = os.path.join(self.repo, sub, spk_name("0.1.0", dsm))
                with open(path, "rb") as f:
                    data = f.read()
                self.assertEqual(entry["package"], "irsync")
                self.assertEqual(entry["dname"], "irsync")
                self.assertIn("0.1.0", entry["desc"])
                self.assertEqual(entry["link"], f"{BASE}/{sub}/{spk_name('0.1.0', dsm)}")
                self.assertEqual(entry["md5"], hashlib.md5(data).hexdigest())
                self.assertEqual(entry["size"], len(data))
                self.assertEqual((entry["qinst"], entry["qupgrade"], entry["qstart"]),
                                 (True, True, True))
                self.assertFalse(entry["beta"])
                self.assertEqual(len(entry["thumbnail"]), 2)
                for url in entry["thumbnail"]:
                    self.assertTrue(url.startswith(BASE + "/synology/"), url)
                    rel = url[len(BASE) + 1:]
                    self.assertTrue(os.path.isfile(os.path.join(self.repo, rel)), rel)

    def test_dsm6_sources_have_keyrings(self):
        self.update(["0.1.0"])
        for channel in ("stable", "beta"):
            self.assertEqual(self.source(channel, 6)["keyrings"], [])
            self.assertNotIn("keyrings", self.source(channel, 7))

    def test_keeps_the_newest_versions_per_folder(self):
        self.update(["0.1.0-beta.1", "0.1.0-beta.2", "0.1.0"], keep=2)
        self.assertEqual(self.files("beta"), [spk_name("0.1.0-beta.2", 6), spk_name("0.1.0-beta.2", 7),
                                              spk_name("0.1.0", 6), spk_name("0.1.0", 7)])
        self.assertEqual(self.files("stable"), [spk_name("0.1.0", 6), spk_name("0.1.0", 7)])

    def test_newer_betas_never_push_out_the_stable_release(self):
        self.update(["0.1.0", "0.2.0-beta.1", "0.2.0-beta.2", "0.2.0-beta.3", "0.2.0-beta.4"])
        self.assertEqual(self.files("stable"), [spk_name("0.1.0", 6), spk_name("0.1.0", 7)])
        self.assertNotIn(spk_name("0.1.0", 7), self.files("beta"))
        for dsm in (6, 7):
            self.assertEqual(self.versions("stable", dsm), ["0.1.0-1000"])
            self.assertEqual(self.versions("beta", dsm), ["0.2.0-4"])

    def test_an_older_version_leaves_the_icons_alone(self):
        # 0.1.0 with other icons than 0.2.0, as after a new logo.
        old = os.path.join(self.root, "old-icons")
        os.makedirs(old)
        for dsm in (6, 7):
            n = spk_name("0.1.0", dsm)
            with tarfile.open(os.path.join(self.spks("0.1.0"), n)) as src, \
                    tarfile.open(os.path.join(old, n), "w") as dst:
                for m in src.getmembers():
                    data = src.extractfile(m).read() if m.isfile() else b""
                    if m.name.startswith("PACKAGE_ICON"):
                        data = b"old icon"
                        m.size = len(data)
                    dst.addfile(m, io.BytesIO(data))

        def icons():
            return {n: d for n, d in self.snapshot().items() if n.endswith(".png")}

        def add_old():
            r = subprocess.run([UPDATE, self.repo, old, "3"], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)

        add_old()
        self.assertEqual(set(icons().values()), {b"old icon"})
        self.update(["0.2.0"])
        new = icons()
        self.assertEqual(len(new), 3)
        self.assertNotIn(b"old icon", new.values())
        add_old()
        self.assertEqual(icons(), new)

    def test_running_again_changes_nothing(self):
        self.update(["0.1.0", "0.2.0-beta.1"])
        before = self.snapshot()
        self.update(["0.2.0-beta.1"])
        self.update(["0.1.0"])
        self.assertEqual(self.snapshot(), before)

    def test_another_base_url_for_a_test_copy(self):
        # To try the sources on a NAS before a release, served from another
        # machine.
        r = subprocess.run([UPDATE, "--base-url", "http://test-host:8000", self.repo,
                            self.spks("0.1.0"), "3"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        (entry,) = self.source("beta", 7)["packages"]
        self.assertEqual(entry["link"],
                         f"http://test-host:8000/synology/beta/{spk_name('0.1.0', 7)}")
        for url in entry["thumbnail"]:
            self.assertTrue(url.startswith("http://test-host:8000/synology/"), url)

    def test_refuses_an_alpha(self):
        d = os.path.join(self.root, "alpha")
        os.makedirs(d, exist_ok=True)
        src = self.spks("0.1.0")
        for dsm in (6, 7):
            shutil.copyfile(os.path.join(src, spk_name("0.1.0", dsm)),
                            os.path.join(d, spk_name("0.1.0-alpha.1", dsm)))
        r = subprocess.run([UPDATE, self.repo, d, "3"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("0.1.0-alpha.1", r.stderr)

    def test_refuses_a_version_without_both_packages(self):
        d = os.path.join(self.root, "half")
        os.makedirs(d, exist_ok=True)
        shutil.copyfile(os.path.join(self.spks("0.1.0"), spk_name("0.1.0", 7)),
                        os.path.join(d, spk_name("0.1.0", 7)))
        r = subprocess.run([UPDATE, self.repo, d, "3"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn(spk_name("0.1.0", 6), r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.repo, "synology")))

    def test_refuses_an_empty_folder(self):
        d = os.path.join(self.root, "empty")
        os.makedirs(d, exist_ok=True)
        r = subprocess.run([UPDATE, self.repo, d, "3"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no irsync .spk", r.stderr)


if __name__ == "__main__":
    unittest.main()
