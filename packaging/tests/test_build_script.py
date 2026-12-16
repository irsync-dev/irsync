"""Tests for packaging/dist/build.sh (build.py run by uv), with fake cargo and
rustup on PATH."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BUILD = os.path.join(ROOT, "packaging", "dist", "build.sh")

# Records what cargo was run with, then fails so build.sh stops there.
FAKE_CARGO = """#!/bin/sh
{ echo "args=$*"; echo "CC=${CC-<unset>}"; echo "CXX=${CXX-<unset>}"; echo "RUSTFLAGS=${RUSTFLAGS-<unset>}"; } > "$FAKE_LOG"
exit 3
"""


class BuildScriptTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="build-sh-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        bindir = os.path.join(self.tmp, "bin")
        os.mkdir(bindir)
        for name, body in [("cargo", FAKE_CARGO), ("rustup", "#!/bin/sh\nexit 0\n")]:
            path = os.path.join(bindir, name)
            with open(path, "w") as f:
                f.write(body)
            os.chmod(path, 0o755)
        self.log = os.path.join(self.tmp, "cargo.log")
        self.env = dict(os.environ, PATH=bindir + os.pathsep + os.environ["PATH"],
                        FAKE_LOG=self.log)
        for name in ("IRSYNC_MACOS_SIGNING", "CODESIGN_CERTIFICATE",
                     "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY", "NOTARY_KEY",
                     "NOTARY_KEY_ID", "NOTARY_ISSUER"):
            self.env.pop(name, None)

    def cargo_run(self, **env):
        r = subprocess.run([BUILD], env=dict(self.env, **env), capture_output=True, text=True)
        self.assertEqual(r.returncode, 3, r.stdout + r.stderr)
        with open(self.log) as f:
            return dict(line.rstrip("\n").split("=", 1) for line in f)

    def test_drops_dist_compiler_settings(self):
        # dist sets CC=gcc and CXX=g++ for a generic build. cc-rs would then
        # compile the bundled C code (SQLite) with glibc headers even for a
        # musl target, and the link fails. cargo must pick the compiler itself.
        for target in ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl",
                       "aarch64-apple-darwin"]:
            got = self.cargo_run(CARGO_DIST_TARGET=target, CC="gcc", CXX="g++")
            self.assertEqual(got["CC"], "<unset>", target)
            self.assertEqual(got["CXX"], "<unset>", target)
            self.assertIn(f"--target {target}", got["args"], target)
            self.assertIn("--locked", got["args"], target)

    def test_builds_the_c_runtime_in_on_windows_only(self):
        # On Windows the programs carry the C runtime (crt-static), so they
        # run without the Visual C++ Redistributable. Elsewhere RUSTFLAGS
        # stays as it was.
        for target in ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]:
            got = self.cargo_run(CARGO_DIST_TARGET=target, RUSTFLAGS="-C debuginfo=0")
            self.assertEqual(got["RUSTFLAGS"], "-C debuginfo=0 -C target-feature=+crt-static", target)
        got = self.cargo_run(CARGO_DIST_TARGET="x86_64-unknown-linux-musl", RUSTFLAGS="-C debuginfo=0")
        self.assertEqual(got["RUSTFLAGS"], "-C debuginfo=0")

    def test_dist_runs_build_py_with_uv(self):
        # dist starts the build command itself, and Windows cannot start
        # build.sh, so dist.toml names uv and build.py.
        with open(os.path.join(os.path.dirname(BUILD), "dist.toml")) as f:
            self.assertIn('build-command = ["uv", "run", "--script", "build.py"]', f.read())

    def test_builds_man_pages_into_package_dir(self):
        # Run a copy of build.sh in a fake checkout, with a fake cargo that
        # succeeds and a fake tools/build-man.sh that records its argument.
        repo = os.path.realpath(os.path.join(self.tmp, "repo"))
        pkg = os.path.join(repo, "packaging", "dist")
        os.makedirs(pkg)
        os.makedirs(os.path.join(repo, "tools"))
        shutil.copy(BUILD, pkg)
        shutil.copy(BUILD[:-3] + ".py", pkg)
        shutil.copy(os.path.join(os.path.dirname(BUILD), "macos_signing.py"), pkg)
        shutil.copy(os.path.join(os.path.dirname(BUILD), "dist.toml"), pkg)
        # The fake irsync reports the version in dist.toml, whatever it is:
        # build.sh compares the two.
        with open(os.path.join(pkg, "dist.toml")) as f:
            version = re.search(r'^version = "(.*)"$', f.read(), re.M).group(1)
        target = "aarch64-apple-darwin"
        out = os.path.join(repo, "target", target, "dist")
        man_log = os.path.join(self.tmp, "man.log")
        write = lambda path, body: (open(path, "w").write(body), os.chmod(path, 0o755))
        write(os.path.join(self.tmp, "bin", "cargo"), f"""#!/bin/sh
mkdir -p "{out}"
printf '#!/bin/sh\necho "irsync {version} (fake)"\n' > "{out}/irsync"
printf '#!/bin/sh\n' > "{out}/fileset"
chmod +x "{out}/irsync" "{out}/fileset"
""")
        write(os.path.join(repo, "tools", "build-man.sh"), f"""#!/bin/sh
echo "$*" >> "{man_log}"
for out; do :; done
mkdir -p "$out"
case $1 in
  --format) touch "$out/irsync.1.html" ;;
  *) mkdir -p "$out/man1"; touch "$out/man1/irsync.1" ;;
esac
""")
        # A leftover from an earlier build must not survive.
        for d in ("man", "doc"):
            os.makedirs(os.path.join(pkg, d))
            open(os.path.join(pkg, d, "stale"), "w").close()
        r = subprocess.run([os.path.join(pkg, "build.sh")], capture_output=True, text=True,
                           env=dict(self.env, CARGO_DIST_TARGET=target))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        with open(man_log) as f:
            self.assertEqual(f.read().splitlines(), [
                os.path.join(pkg, "man"),
                f"--format html --platform unix {os.path.join(pkg, 'doc')}"])
        for d in ("man", "doc"):
            self.assertFalse(os.path.exists(os.path.join(pkg, d, "stale")))
        self.assertTrue(os.path.exists(os.path.join(pkg, "man", "man1", "irsync.1")))
        self.assertTrue(os.path.exists(os.path.join(pkg, "doc", "irsync.1.html")))

    def test_signing_is_only_for_mac_targets(self):
        # A workflow that asks a Linux build to sign has a mistake in it;
        # build.sh says so before it builds anything.
        r = subprocess.run([BUILD], capture_output=True, text=True, env=dict(
            self.env, CARGO_DIST_TARGET="x86_64-unknown-linux-musl",
            IRSYNC_MACOS_SIGNING="required"))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not a Mac target", r.stderr)

    def test_brewfile_lists_dists_homebrew_dependencies(self):
        # dist runs "brew bundle exec" in packaging/dist, so the Brewfile
        # there must name what [dist.dependencies.homebrew] does.
        with open(os.path.join(ROOT, "dist-workspace.toml")) as f:
            table = re.search(r"^\[dist\.dependencies\.homebrew\]\n(.*?)(?=^\[|\Z)",
                              f.read(), re.M | re.S).group(1)
        wanted = sorted(re.findall(r'^"?([\w@.+-]+)"? *=', table, re.M))
        with open(os.path.join(os.path.dirname(BUILD), "Brewfile")) as f:
            got = sorted(re.findall(r'^brew "([^"]+)"$', f.read(), re.M))
        self.assertTrue(wanted)
        self.assertEqual(got, wanted)


if __name__ == "__main__":
    unittest.main()
