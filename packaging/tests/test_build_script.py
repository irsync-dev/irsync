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
{ echo "args=$*"; echo "CC=${CC-<unset>}"; echo "CXX=${CXX-<unset>}"; echo "RUSTFLAGS=${RUSTFLAGS-<unset>}"
  env | grep '^CFLAGS_'; } > "$FAKE_LOG"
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
        # Stand-ins for the kernel's headers, which a Mac has not, and which
        # Linux has for its own CPU only.
        self.include = os.path.join(self.tmp, "include")
        for d in ("linux", "asm-generic", "x86_64-linux-gnu/asm", "aarch64-linux-gnu/asm"):
            os.makedirs(os.path.join(self.include, d))
        open(os.path.join(self.include, "linux", "random.h"), "w").close()
        self.env["IRSYNC_KERNEL_INCLUDE"] = self.include
        for name in ("IRSYNC_MACOS_SIGNING", "CODESIGN_CERTIFICATE",
                     "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY", "NOTARY_KEY",
                     "NOTARY_KEY_ID", "NOTARY_ISSUER"):
            self.env.pop(name, None)

    def bare_checkout(self):
        """build.sh and what it reads in a checkout of its own, so a test
        never touches this one's target/. Returns the checkout."""
        repo = os.path.realpath(tempfile.mkdtemp(prefix="repo-", dir=self.tmp))
        pkg = os.path.join(repo, "packaging", "dist")
        os.makedirs(pkg)
        for name in ("build.sh", "build.py", "macos_signing.py", "dist.toml"):
            shutil.copy(os.path.join(os.path.dirname(BUILD), name), pkg)
        return repo

    def cargo_run(self, repo=None, **env):
        build = os.path.join(repo or self.bare_checkout(), "packaging", "dist", "build.sh")
        r = subprocess.run([build], env=dict(self.env, **env), capture_output=True, text=True)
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

    def test_gives_musl_targets_the_kernel_headers(self):
        # Without <linux/random.h> aws-lc has no way back to /dev/urandom, and
        # irsync aborts on kernels older than 3.17 (#1420).
        for cpu in ("x86_64", "aarch64"):
            repo = self.bare_checkout()
            headers = os.path.join(repo, "target", "kernel-headers", f"{cpu}-unknown-linux-musl")
            name = f"CFLAGS_{cpu}_unknown_linux_musl"
            # Twice: the links of the build before are no obstacle.
            for given, want in (({}, f"-isystem {headers}"), ({name: "-g"}, f"-g -isystem {headers}")):
                got = self.cargo_run(repo, CARGO_DIST_TARGET=f"{cpu}-unknown-linux-musl", **given)
                self.assertEqual(got[name], want)
            # The kernel's headers and nothing of glibc's.
            self.assertEqual({n: os.readlink(os.path.join(headers, n)) for n in os.listdir(headers)},
                             {"linux": f"{self.include}/linux",
                              "asm-generic": f"{self.include}/asm-generic",
                              "asm": f"{self.include}/{cpu}-linux-gnu/asm"})
        got = self.cargo_run(CARGO_DIST_TARGET="aarch64-apple-darwin")
        self.assertFalse([k for k in got if k.startswith("CFLAGS_")], got)

    def test_keeps_the_flags_of_the_cargo_config(self):
        # Cargo leaves a variable alone that is already set, so the kernel's
        # headers would take the place of what .cargo/config.toml says. On
        # arm64 jemalloc then finds no atomics and does not compile.
        repo = self.bare_checkout()
        os.mkdir(os.path.join(repo, ".cargo"))
        shutil.copy(os.path.join(ROOT, ".cargo", "config.toml"), os.path.join(repo, ".cargo"))
        for cpu, flags in (("aarch64", "-mno-outline-atomics "), ("x86_64", "")):
            target = f"{cpu}-unknown-linux-musl"
            headers = os.path.join(repo, "target", "kernel-headers", target)
            got = self.cargo_run(repo, CARGO_DIST_TARGET=target)
            self.assertEqual(got[f"CFLAGS_{cpu}_unknown_linux_musl"], f"{flags}-isystem {headers}")

    def test_refuses_a_musl_build_without_the_kernel_headers(self):
        os.remove(os.path.join(self.include, "linux", "random.h"))
        r = subprocess.run([BUILD], capture_output=True, text=True,
                           env=dict(self.env, CARGO_DIST_TARGET="x86_64-unknown-linux-musl"))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("linux/random.h not found", r.stderr)
        # Before the build: nothing was compiled.
        self.assertFalse(os.path.exists(self.log))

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

    def fake_checkout(self, target, binaries=None):
        """A copy of build.sh in a fake checkout, with a fake cargo that
        succeeds and fake tools/build-man.sh and tools/build-book.sh that
        record their arguments. Returns the package dir and the logs. With
        binaries, {"irsync": bytes, "fileset": bytes}, cargo leaves those
        files instead of scripts that run."""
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
        out = os.path.join(repo, "target", target, "dist")
        logs = {k: os.path.join(self.tmp, k + ".log") for k in ("man", "book")}
        write = lambda path, body: (open(path, "w").write(body), os.chmod(path, 0o755))
        if binaries:
            for name, data in binaries.items():
                with open(os.path.join(self.tmp, "built-" + name), "wb") as f:
                    f.write(data)
            make = "\n".join(f'cp "{self.tmp}/built-{n}" "{out}/{n}"' for n in ("irsync", "fileset"))
        else:
            make = f"""printf '#!/bin/sh\\necho "irsync {self.version} (fake)"\\n' > "{out}/irsync"
printf '#!/bin/sh\\n' > "{out}/fileset"
"""
        write(os.path.join(self.tmp, "bin", "cargo"), f"""#!/bin/sh
echo "$*" >> "{self.log}"
mkdir -p "{out}"
{make}
chmod +x "{out}/irsync" "{out}/fileset"
""")
        write(os.path.join(repo, "tools", "build-man.sh"), f"""#!/bin/sh
echo "$*" >> "{logs['man']}"
mkdir -p "$1/man1"; touch "$1/man1/irsync.1"
""")
        write(os.path.join(repo, "tools", "build-book.sh"), f"""#!/bin/sh
echo "$*" >> "{logs['book']}"
platform=$2; out=$3
mkdir -p "$out/book/man"; touch "$out/book/index.html" "$out/book/man/irsync.1.html"
printf '{{"version": "{self.version}", "platform": "%s", "commit": "%s"}}\\n' "$platform" {"0" * 40} > "$out/book.json"
""")
        return pkg, logs

    @property
    def version(self):
        with open(os.path.join(os.path.dirname(BUILD), "dist.toml")) as f:
            return re.search(r'^version = "(.*)"$', f.read(), re.M).group(1)

    def given_book(self, platform, version=None):
        """A book as tools/build-book.sh leaves it, for IRSYNC_BOOK_DIR."""
        d = os.path.join(self.tmp, "given-" + platform)
        os.makedirs(os.path.join(d, "book", "man"))
        for f in ("index.html", "man/irsync.1.html", "given"):
            open(os.path.join(d, "book", f), "w").close()
        with open(os.path.join(d, "book.json"), "w") as f:
            f.write(f'{{"version": "{version or self.version}", "platform": "{platform}", '
                    f'"commit": "{"0" * 40}"}}\n')
        return d

    def test_builds_man_pages_and_book_into_package_dir(self):
        target = "aarch64-apple-darwin"
        pkg, logs = self.fake_checkout(target)
        # A leftover from an earlier build must not survive.
        for d in ("man", "doc"):
            os.makedirs(os.path.join(pkg, d))
            open(os.path.join(pkg, d, "stale"), "w").close()
        env = dict(self.env, CARGO_DIST_TARGET=target)
        env.pop("IRSYNC_BOOK_DIR", None)
        r = subprocess.run([os.path.join(pkg, "build.sh")], capture_output=True, text=True, env=env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        with open(logs["man"]) as f:
            self.assertEqual(f.read().splitlines(), [os.path.join(pkg, "man")])
        with open(logs["book"]) as f:
            self.assertRegex(f.read(), r"^--platform unix \S+\n$")
        for d in ("man", "doc"):
            self.assertFalse(os.path.exists(os.path.join(pkg, d, "stale")))
        self.assertTrue(os.path.exists(os.path.join(pkg, "man", "man1", "irsync.1")))
        self.assertTrue(os.path.exists(os.path.join(pkg, "doc", "book", "index.html")))
        self.assertTrue(os.path.exists(os.path.join(pkg, "doc", "book", "man", "irsync.1.html")))
        self.assertEqual(sorted(os.listdir(os.path.join(pkg, "doc"))), ["book"])

    def test_takes_the_book_it_is_given(self):
        target = "aarch64-apple-darwin"
        pkg, logs = self.fake_checkout(target)
        given = self.given_book("unix")
        r = subprocess.run([os.path.join(pkg, "build.sh")], capture_output=True, text=True,
                           env=dict(self.env, CARGO_DIST_TARGET=target, IRSYNC_BOOK_DIR=given))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(os.path.exists(logs["book"]))
        self.assertTrue(os.path.exists(os.path.join(pkg, "doc", "book", "given")))

    def test_refuses_a_book_for_another_platform(self):
        given = self.given_book("unix")
        r = subprocess.run([BUILD], capture_output=True, text=True, env=dict(
            self.env, CARGO_DIST_TARGET="x86_64-pc-windows-msvc", IRSYNC_BOOK_DIR=given))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("book for unix", r.stderr)
        self.assertIn("windows", r.stderr)
        # Before the build: nothing was compiled.
        self.assertFalse(os.path.exists(self.log))

    def test_refuses_a_book_of_another_version(self):
        given = self.given_book("unix", version="0.0.1")
        r = subprocess.run([BUILD], capture_output=True, text=True, env=dict(
            self.env, CARGO_DIST_TARGET="x86_64-unknown-linux-musl", IRSYNC_BOOK_DIR=given))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("0.0.1", r.stderr)
        self.assertIn(self.version, r.stderr)
        self.assertFalse(os.path.exists(self.log))

    @staticmethod
    def elf(osabi, machine, rest=b""):
        """The start of a 64-bit little-endian ELF program, then rest."""
        return (b"\x7fELF" + bytes([2, 1, 1, osabi]) + bytes(8)
                + (2).to_bytes(2, "little") + machine.to_bytes(2, "little") + rest)

    def cross_build(self, target, irsync, fileset):
        # A fresh checkout and book on each call.
        for d in ("repo", "given-unix"):
            shutil.rmtree(os.path.join(self.tmp, d), ignore_errors=True)
        pkg, _ = self.fake_checkout(target, {"irsync": irsync, "fileset": fileset})
        return subprocess.run([os.path.join(pkg, "build.sh")], capture_output=True, text=True,
                              env=dict(self.env, CARGO_DIST_TARGET=target, IRSYNC_CROSS_BUILD="1",
                                       IRSYNC_BOOK_DIR=self.given_book("unix")))

    def test_a_cross_build_checks_the_binaries_instead_of_running_them(self):
        # tools/ci.sh freebsd-cross (#718): arm64 FreeBSD programs (EI_OSABI
        # 9, e_machine 183) that cannot run here. Neither file is a script,
        # so running one would fail.
        version = f" irsync {self.version} ".encode()
        r = self.cross_build("aarch64-unknown-freebsd", self.elf(9, 183, version), self.elf(9, 183))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(f"cross-built irsync {self.version} for aarch64-unknown-freebsd; it was not run",
                      r.stdout)

    def test_a_cross_build_refuses_a_binary_for_another_system(self):
        version = f" irsync {self.version} ".encode()
        # x86_64 Linux (EI_OSABI 0, e_machine 62), and arm64 Linux.
        for irsync in (self.elf(0, 62, version), self.elf(0, 183, version)):
            r = self.cross_build("aarch64-unknown-freebsd", irsync, self.elf(9, 183))
            self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
            self.assertIn("irsync is for OS ABI 0", r.stderr)
        r = self.cross_build("aarch64-unknown-freebsd", self.elf(9, 183, version), b"#!/bin/sh\n")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("fileset is not a 64-bit little-endian ELF file", r.stderr)

    def test_a_cross_build_refuses_a_binary_without_its_version(self):
        r = self.cross_build("aarch64-unknown-freebsd", self.elf(9, 183, b" irsync 0.0.1 "),
                             self.elf(9, 183))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(f"irsync does not contain its version {self.version}", r.stderr)

    def test_only_freebsd_arm64_is_cross_built(self):
        version = f" irsync {self.version} ".encode()
        r = self.cross_build("x86_64-unknown-linux-musl", self.elf(0, 62, version), self.elf(0, 62))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("x86_64-unknown-linux-musl is not a cross build target", r.stderr)
        # Before the build: nothing was compiled.
        self.assertFalse(os.path.exists(self.log))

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
