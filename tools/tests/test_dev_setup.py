"""Tests for tools/dev-setup.sh --check, against fake tools on a bare PATH.

tools/dev-setup.sh is stage 1: it gets uv and runs tools/dev-setup.py, the
core, with it. The fake uv here answers --version itself and passes the
rest on to the real uv, with the cache and the Python it fetched through
UV_ENV, as HOME is the test's own. A test without uv checks stage 1 alone."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "tools", "dev-setup.sh")
# The core, which keeps the pins and hashes of every tool but uv.
CORE = os.path.join(ROOT, "tools", "dev-setup.py")

REAL_UV = shutil.which("uv")
UV_ENV = {}
if REAL_UV:
    for var, cmd in (("UV_CACHE_DIR", ["cache", "dir"]), ("UV_PYTHON_INSTALL_DIR", ["python", "dir"])):
        UV_ENV[var] = os.environ.get(var) or subprocess.run(
            [REAL_UV, *cmd], capture_output=True, text=True, check=True).stdout.strip()
    # The Python the programs pin, by its path, so uv never searches the
    # tests' PATH of fakes for it. That matters where uv has no Python to
    # download (FreeBSD: pkg's python315), and finds it on PATH otherwise.
    _py = subprocess.run([REAL_UV, "python", "find", "==3.15.*"], capture_output=True, text=True)
    if _py.returncode == 0 and not os.environ.get("UV_PYTHON"):
        UV_ENV["UV_PYTHON"] = _py.stdout.strip()


def fake_uv(line):
    """A uv that prints line for --version and runs the real uv otherwise."""
    return f"""case "$1" in
  --version) echo '{line}' ;;
  *) exec "{REAL_UV}" "$@" ;;
esac"""

# Real programs the script itself runs; everything else on PATH is a fake.
UTILS = ["bash", "env", "sh", "dirname", "uname", "sed", "grep", "awk", "head",
         "tr", "cat", "cut", "mktemp", "rm", "tar"]
# Real programs that are linked in only where they exist: GNU tar runs xz as
# a program, macOS's tar has it built in and ships no xz.
OPTIONAL_UTILS = ["xz"]


def typecheck_targets():
    """The Rust targets tools/typecheck-targets lists, in order."""
    with open(os.path.join(ROOT, "tools", "typecheck-targets")) as f:
        return [l.split("#")[0].split()[0] for l in f if l.split("#")[0].strip()]


# rustup target list: the musl targets and those tools/ci.sh typecheck needs.
TARGETS = "\\n".join(dict.fromkeys(["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl",
                                     *typecheck_targets()]))

def uv_pin():
    """The uv version CI installs, which tools/dev-setup.sh holds to."""
    with open(os.path.join(ROOT, ".github", "workflows", "ci.yml")) as f:
        return re.search(r"[ ,:]uv@([0-9.]+)", f.read()).group(1)


GOOD = {
    "cc": "echo cc",
    "uv": fake_uv(f"uv {uv_pin()} (0000000 2026-11-12)"),
    # The Python the programs pin, which stage 1 asks pkg for on FreeBSD.
    "python3.15": "echo 'Python 3.15.0'",
    "git": 'if [ "$1" = -C ]; then echo .githooks; else echo "git version 2.50.0"; fi',
    "rsync": "echo 'rsync  version 3.4.1  protocol version 32'",
    "python3": "echo 'Python 3.12.3'",
    "pandoc": "echo pandoc 3.1.3",
    "mandoc": "echo mandoc",
    # The pinned toolchain, whatever its version, with rustfmt, clippy,
    # llvm-tools, both musl targets and the typecheck targets.
    "rustup": f"""case "$1 $2" in
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\nllvm-tools-x\\n' ;;
  "target list") printf '{TARGETS}\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""",
}

# Fake `uname`s, so a test of one OS's branch runs on every OS.
LINUX = 'case "$1" in -m) echo x86_64 ;; *) echo Linux ;; esac'
FREEBSD = 'case "$1" in -m) echo amd64 ;; *) echo FreeBSD ;; esac'
MAC = 'case "$1" in -m) echo arm64 ;; *) echo Darwin ;; esac'
# A CPU no tool has a release binary for.
RISCV = 'case "$1" in -m) echo riscv64 ;; *) echo Linux ;; esac'
# Git Bash on Windows.
WINDOWS = 'case "$1" in -m) echo x86_64 ;; *) echo MINGW64_NT-10.0-26100 ;; esac'
# Git Bash's uname says x86_64 on arm64 Windows too; reg query names the
# machine.
ARM64_REG = 'echo "    PROCESSOR_ARCHITECTURE    REG_SZ    ARM64"'

# The part of its download URL that tells a tool apart.
URL_KEY = {"cargo-nextest": "nextest-rs", "cargo-deny": "cargo-deny",
           "cargo-dist": "cargo-dist", "mdbook": "mdBook", "cargo-fuzz": "rust-fuzz",
           "cargo-llvm-cov": "taiki-e/cargo-llvm-cov",
           "zizmor": "zizmorcore", "mdbook-d2": "danieleades/mdbook-d2"}


class DevSetupCheckTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="dev-setup-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.bin = os.path.join(self.tmp, "bin")
        os.mkdir(self.bin)
        for u in UTILS:
            os.symlink(shutil.which(u), os.path.join(self.bin, u))
        for u in OPTIONAL_UTILS:
            if shutil.which(u):
                os.symlink(shutil.which(u), os.path.join(self.bin, u))
        # Must never run in --check mode: it would install rustup.
        self.fake("curl", 'echo "curl called" >&2; exit 99')
        # More environment for the script, on top of PATH and HOME.
        self.env = {}

    def fake(self, name, body):
        path = os.path.join(self.bin, name)
        # Never write through a symlink to the real program.
        if os.path.lexists(path):
            os.remove(path)
        with open(path, "w") as f:
            f.write(f"#!/bin/sh\n{body}\n")
        os.chmod(path, 0o755)

    def needs_uv(self, tools):
        """Skips the test where it would run the core without a uv to run it."""
        if tools.get("uv", GOOD["uv"]) is not None and not REAL_UV and not os.environ.get("UV_TESTS_REQUIRED"):
            self.skipTest("needs uv")

    def check(self, **tools):
        self.needs_uv(tools)
        for name, body in {**GOOD, **tools}.items():
            if body is None:
                p = os.path.join(self.bin, name)
                if os.path.exists(p):
                    os.remove(p)
            else:
                self.fake(name, body)
        env = {"PATH": self.bin, "HOME": self.tmp, **UV_ENV, **self.env}
        r = subprocess.run([SCRIPT, "--check"], env=env, capture_output=True, text=True)
        self.assertNotIn("curl called", r.stderr)
        return r, r.stdout + r.stderr

    def test_help_prints_the_whole_header(self):
        r = subprocess.run([SCRIPT, "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertTrue(r.stdout.startswith("Sets up a development machine"), r.stdout)
        self.assertTrue(r.stdout.rstrip().endswith("only warn."), r.stdout)
        for tool in ["zizmor", "shellcheck", "actionlint"]:
            self.assertIn(tool, r.stdout)

    def test_good_system_tools_pass(self):
        r, out = self.check()
        for tool in ["C compiler", "git", "GNU rsync", "Python", "curl", "tar with xz"]:
            self.assertRegex(out, rf"ok +{tool}", out)

    def test_tar_without_xz_names_the_package(self):
        r, out = self.check(tar="exit 2")
        self.assertNotEqual(r.returncode, 0)
        self.assertRegex(out, r"missing +xz, so tar can write and read \.tar\.xz.*\(required\)")
        self.assertRegex(out, r"xz-utils|brew install xz|pkg install xz")

    def test_missing_tar_and_curl_are_required(self):
        os.remove(os.path.join(self.bin, "curl"))
        r, out = self.check(tar=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertRegex(out, r"missing +tar.*\(required\)")
        self.assertRegex(out, r"missing +curl.*\(required\)")

    def test_old_and_bsd_rsync_are_refused(self):
        for line in ["rsync  version 2.6.9  protocol version 29",
                     "openrsync: protocol version 29"]:
            r, out = self.check(rsync=f"echo '{line}'")
            self.assertNotEqual(r.returncode, 0, line)
            self.assertIn("rsync 3.1 or newer", out, line)

    def test_long_version_output_is_read_to_the_end(self):
        # Real rsync --version prints a page. A reader that stops after the
        # first line kills rsync with SIGPIPE, which pipefail made fatal.
        r, out = self.check(rsync="echo 'rsync  version 3.4.1  protocol version 32'\n"
                                  "i=0; while [ $i -lt 5000 ]; do echo filler line $i; i=$((i+1)); done")
        self.assertRegex(out, r"ok +GNU rsync 3\.4\.1", out)
        self.assertIn("Ready.", out)

    def test_man_page_tools_are_required_and_named(self):
        # tools/ci.sh check stops without either, so neither is optional.
        r, out = self.check()
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"ok +pandoc\n")
        self.assertRegex(out, r"ok +mandoc\n")
        for tool, install in [
            ("pandoc", "brew install pandoc|apt install pandoc|pkg install hs-pandoc"),
            ("mandoc", "brew install mandoc|apt install mandoc|pkg install mandoc"),
        ]:
            r, out = self.check(**{tool: None})
            self.assertNotEqual(r.returncode, 0, tool)
            self.assertRegex(out, rf"missing +{tool}, for the man pages \(required\)")
            self.assertRegex(out, install)
            self.assertNotIn("Ready.", out)

    def test_old_python_is_refused(self):
        r, out = self.check(python3="echo 'Python 3.10.12'")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Python 3.11 or newer", out)

    def test_missing_compiler_names_the_package(self):
        r, out = self.check(cc=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("C compiler", out)
        self.assertRegex(out, r"build-essential|xcode-select|pkg install llvm")

    def test_missing_rustup_is_reported_not_installed(self):
        r, out = self.check(rustup=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("rustup", out)

    def test_rustup_that_path_does_not_lead_to_is_reported(self):
        # rustup is in ~/.cargo/bin and PATH does not lead there. The script
        # finds it for its own run; the shell that started it will not.
        cargo_bin = os.path.join(self.tmp, ".cargo", "bin")
        os.makedirs(cargo_bin)
        with open(os.path.join(cargo_bin, "rustup"), "w") as f:
            f.write(f"#!/bin/sh\n{GOOD['rustup']}\n")
        os.chmod(os.path.join(cargo_bin, "rustup"), 0o755)
        r, out = self.check(rustup=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertNotRegex(out, r"ok +rustup")
        self.assertRegex(out, r"missing +rustup on PATH; it is in \S+/\.cargo/bin.*\(required\)\n"
                              r" +add \S+/\.cargo/bin to PATH\n")
        # The rest is still checked, with the rustup that was found.
        self.assertRegex(out, r"ok +Rust ")

    def test_optional_tools_do_not_fail_the_check(self):
        # No node, cargo tools or packaging tools here; only required ones
        # decide the exit status.
        r, out = self.check()
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing +node and npx.*\(optional\)")
        self.assertRegex(out, r"missing +mdbook.*\(optional\)")
        self.assertIn("Ready.", out)

    def test_the_book_tools_are_named_for_release_builds(self):
        # Every release build makes the offline book (ADR-0051), so someone
        # working on packaging needs these too, not only on the site (#880).
        r, out = self.check()
        self.assertEqual(r.returncode, 0, out)
        for tool, why in [("mdbook", "to build the book, the site and release builds"),
                          ("mdbook-d2", "to draw the book's diagrams, also for release builds"),
                          ("d2", "to draw the book's diagrams, also for release builds"),
                          ("zola", "to build the site"),
                          ("vl-convert", "to draw the book's charts, also for release builds")]:
            self.assertRegex(out, rf"missing  {tool} \S+, {why} \(optional\)\n")

    def test_minisign_is_optional_and_named(self):
        r, out = self.check()
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing  minisign 2 or newer, to sign releases \(optional\)\n"
                              r" {15}(sudo apt install minisign|brew install minisign|sudo pkg install minisign)\n")

    def test_the_shells_of_the_tab_tests_are_optional(self):
        r, out = self.check(zsh=None, fish=None)
        self.assertEqual(r.returncode, 0, out)
        for shell in ["zsh", "fish"]:
            self.assertRegex(out, rf"missing  {shell}, for the tab completion tests \(optional\)\n"
                                  rf" {{15}}(sudo apt install|brew install|sudo pkg install) {shell}\n")
        r, out = self.check(zsh="exit 0", fish="exit 0")
        self.assertRegex(out, r"ok +zsh\n")
        self.assertRegex(out, r"ok +fish\n")

    def test_old_minisign_is_reported(self):
        # 0.x can't make the post-quantum signatures.
        r, out = self.check(minisign="echo minisign 0.12")
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing  minisign 2 or newer, have 0\.12, to sign releases \(optional\)")

    def test_minisign_found(self):
        for line, version in [("minisign 2.0", "2.0"), ("minisign 2.0.1", "2.0.1")]:
            r, out = self.check(minisign=f'[ "$1" = -v ] && echo {line}')
            self.assertRegex(out, rf"ok +minisign {re.escape(version)}\n", line)

    def shellcheck_pin(self):
        with open(CORE) as f:
            return re.search(r'^SHELLCHECK_PIN = "(\S+)"$', f.read(), re.M).group(1)

    def fake_shellcheck(self, version):
        # It prints its version on the second line.
        return f'printf "ShellCheck - shell script analysis tool\\nversion: {version}\\n"'

    def test_shellcheck_is_optional_and_named(self):
        pin = re.escape(self.shellcheck_pin())
        r, out = self.check(uname=LINUX)
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, rf"missing  shellcheck {pin}, for tools/ci.sh shell-scripts \(optional\)\n"
                              r" {15}tools/dev-setup\.sh\n")
        # No release binary for FreeBSD: the package instead.
        r, out = self.check(uname=FREEBSD)
        self.assertRegex(out, rf"missing  shellcheck {pin}, for tools/ci.sh shell-scripts \(optional\)\n"
                              r" {15}sudo pkg install hs-ShellCheck\n")

    def test_shellcheck_found(self):
        r, out = self.check(shellcheck=self.fake_shellcheck(self.shellcheck_pin()))
        self.assertRegex(out, rf"ok +shellcheck {re.escape(self.shellcheck_pin())}\n")

    def test_another_shellcheck_version_is_reported(self):
        r, out = self.check(uname=LINUX, shellcheck=self.fake_shellcheck("0.9.0"))
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing +shellcheck \S+, have 0\.9\.0, .*\(optional\)\n +tools/dev-setup\.sh\n")

    def test_shellcheck_pin_matches_ci(self):
        with open(CORE) as f:
            script = f.read()
        x86_64 = re.search(r'"linux\.x86_64": "([0-9a-f]{64})",', script).group(1)
        with open(os.path.join(ROOT, ".github", "workflows", "ci.yml")) as f:
            text = f.read()
        self.assertIn(f"SHELLCHECK_VERSION: {self.shellcheck_pin()}\n", text)
        self.assertIn(f"SHELLCHECK_SHA256: {x86_64}\n", text)
        self.assertIn("shellcheck-v${SHELLCHECK_VERSION}.linux.x86_64.tar.gz", text)

    def test_ci_tools_are_optional_and_named(self):
        # What tools/ci.sh needs beyond the build: none of it is here.
        r, out = self.check()
        self.assertEqual(r.returncode, 0, out)
        for tool in ["cargo-nextest", "cargo-deny", "cargo-fuzz", "cargo-llvm-cov", "cargo-dist",
                     "actionlint", "zizmor"]:
            self.assertRegex(out, rf"missing +{tool}.*tools/ci\.sh.*\(optional\)")

    def test_clang_and_lld_are_optional_on_linux(self):
        # For tools/ci.sh freebsd-cross; clang prints the bare name when it
        # finds no ld.lld.
        for clang in (None, 'echo ld.lld'):
            r, out = self.check(uname=LINUX, clang=clang)
            self.assertEqual(r.returncode, 0, out)
            self.assertRegex(out, r"missing  clang and lld, for tools/ci.sh freebsd-cross \(optional\)\n"
                                  r" {15}sudo apt install clang lld\n")
        r, out = self.check(uname=LINUX, clang="echo /usr/lib/llvm-21/bin/ld.lld")
        self.assertRegex(out, r"ok +clang and lld\n")
        # Not asked for elsewhere.
        r, out = self.check(uname=FREEBSD, clang=None)
        self.assertNotIn("clang and lld", out)

    def test_ci_tools_found(self):
        r, out = self.check(actionlint=f"echo {self.actionlint_pin()}; echo 'installed by building from source'",
                            cargo='[ "$1" = deny ] && echo "cargo-deny 0.1.0"',
                            mdbook="echo mdbook v0.0.1")
        self.assertRegex(out, rf"ok +actionlint {re.escape(self.actionlint_pin())}")
        # Another version than CI's is reported, with the one CI uses.
        self.assertRegex(out, r"missing +cargo-deny \d+\.\d+\.\d+, have 0\.1\.0.*\(optional\)")
        # mdbook is held to CI's version too.
        self.assertRegex(out, r"missing +mdbook \d+\.\d+\.\d+, have 0\.0\.1.*\(optional\)")

    def test_another_actionlint_version_is_reported(self):
        r, out = self.check(actionlint="echo 0.0.1")
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing +actionlint \S+, have 0\.0\.1.*\(optional\)")

    def actionlint_pin(self):
        with open(CORE) as f:
            return re.search(r'^ACTIONLINT_PIN = "(\S+)"$', f.read(), re.M).group(1)

    def test_actionlint_pin_matches_the_workflows(self):
        with open(CORE) as f:
            script = f.read()
        amd64 = re.search(r'"linux_amd64": "([0-9a-f]{64})",', script).group(1)
        for wf in ["ci.yml", "release-tooling.yml"]:
            with open(os.path.join(ROOT, ".github", "workflows", wf)) as f:
                text = f.read()
            self.assertIn(f"ACTIONLINT_VERSION: {self.actionlint_pin()}\n", text, wf)
            self.assertIn(f"ACTIONLINT_SHA256: {amd64}\n", text, wf)

    def setup(self, script=SCRIPT, path_has_cargo_bin=True, **tools):
        """Runs the script without --check, with a cargo that records its calls.

        Like cargo, the fake runs cargo-NAME for the subcommand NAME when
        that is on PATH. ~/.cargo/bin is on PATH, ahead of the fakes.
        """
        self.needs_uv(tools)
        log = os.path.join(self.tmp, "cargo.log")
        for name, body in {**GOOD, **tools}.items():
            self.fake(name, body)
        self.fake("cargo", f'echo "$*" >> {log}\n' + tools.get("cargo", "") + """
if command -v "cargo-$1" >/dev/null 2>&1; then exec "cargo-$1" "$@"; fi
exit 0""")
        for u in ["sha256sum", "shasum", "sha256", "mkdir", "mv", "chmod", "gzip"]:
            # A test's own fake stays.
            if shutil.which(u) and not os.path.lexists(os.path.join(self.bin, u)):
                os.symlink(shutil.which(u), os.path.join(self.bin, u))
        path = self.bin
        if path_has_cargo_bin:
            path = os.path.join(self.tmp, ".cargo", "bin") + ":" + path
        self.scratch = os.path.join(self.tmp, "scratch")
        os.makedirs(self.scratch, exist_ok=True)
        r = subprocess.run([script], env={"PATH": path, "HOME": self.tmp, "TMPDIR": self.scratch, **UV_ENV,
                                          **self.env},
                           capture_output=True, text=True)
        calls = ""
        if os.path.exists(log):
            with open(log) as f:
                calls = f.read()
        return r.stdout + r.stderr, calls

    def setup_in_copy(self, nextest, **tools):
        """Runs a copy of the script in a tree whose ci.yml pins another nextest."""
        repo = os.path.join(self.tmp, "repo")
        files = ["tools/dev-setup.sh", "tools/dev-setup.py", "tools/typecheck-targets", "rust-toolchain.toml", "fuzz/rust-toolchain.toml",
                 "Cargo.toml", "dist-workspace.toml",
                 ".github/workflows/site.yml", ".github/workflows/ci.yml",
                 ".github/scripts/install-packaging-tools.py"]
        for f in files:
            os.makedirs(os.path.dirname(os.path.join(repo, f)), exist_ok=True)
            shutil.copy(os.path.join(ROOT, f), os.path.join(repo, f))
        ci = os.path.join(repo, ".github", "workflows", "ci.yml")
        with open(ci) as f:
            text = f.read()
        with open(ci, "w") as f:
            f.write(re.sub(r"cargo-nextest@[0-9.]+", f"cargo-nextest@{nextest}", text))
        return self.setup(script=os.path.join(repo, "tools", "dev-setup.sh"), **tools)

    def pins(self):
        """Crate name to the version the core's hashes are for."""
        with open(CORE) as f:
            body = re.search(r"^TOOL_HASHES_FOR = \{\n(.*?)^\}", f.read(), re.M | re.S)
        self.assertIsNotNone(body, "TOOL_HASHES_FOR not found")
        return dict(re.findall(r'^ +"(\S+)": "(\S+)",$', body.group(1), re.M))

    def good_downloads(self):
        """A curl that "downloads" each tool as a script printing the pinned
        version, packed the way the real archive is, and a sha256sum that
        prints the hash the core expects for it."""
        with open(CORE) as f:
            script = f.read()
        arms = []
        for key, sha in re.findall(r'^ +"(\S+:\S+)": "([0-9a-f]{64})",$', script, re.M):
            crate, target = key.split(":")
            if crate == "cargo-nextest" and target.endswith("apple-darwin"):
                target = "universal-apple-darwin"
            # zizmor has glibc builds only; they run on any Linux with it.
            if crate == "zizmor":
                target = target.replace("-linux-musl", "-linux-gnu")
            arms.append(f'*{URL_KEY[crate]}*{target}*) name={crate}; pin={self.pins()[crate]}; sha={sha} ;;')
        for plat, sha in re.findall(r'^ +"(\w+_\w+)": "([0-9a-f]{64})",$', script, re.M):
            arms.append(f'*actionlint*{plat}*) name=actionlint; pin={self.actionlint_pin()}; sha={sha} ;;')
        for plat, sha in re.findall(r'^ +"(\w+\.\w+)": "([0-9a-f]{64})",$', script, re.M):
            arms.append(f'*shellcheck*{plat}*) name=shellcheck; pin={self.shellcheck_pin()}; sha={sha} ;;')
        for plat, sha in self.pandoc_hashes().items():
            arms.append(f'*jgm/pandoc*{plat}*) name=pandoc; pin={self.pandoc_pin()}; sha={sha} ;;')
        for plat, sha in self.d2_hashes().items():
            arms.append(f'*terrastruct/d2*{plat}*) name=d2; pin={self.d2_pin()}; sha={sha} ;;')
        for plat, sha in self.zola_hashes().items():
            arms.append(f'*getzola/zola*{plat}*) name=zola; pin={self.zola_pin()}; sha={sha} ;;')
        for plat, sha in self.vl_convert_hashes().items():
            arms.append(f'*vega/vl-convert*_{plat}.zip) name=vl-convert; pin={self.vl_convert_pin()}; sha={sha} ;;')
        for plat, sha in self.dx_hashes().items():
            # A Mac's dx comes from irsync's build, Linux's from Dioxus.
            if plat.endswith("-apple-darwin"):
                release = f"irsync-dev/dioxus/releases/download/{self.dx_macos_release()}/"
            else:
                release = f"DioxusLabs/dioxus/releases/download/v{self.dx_pin()}/"
            arms.append(f'*/{release}dx-{plat}.tar.gz) name=dx; pin={self.dx_pin()}; sha={sha} ;;')
        curl = """out=; url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
case $url in
%s
*) exit 22 ;;
esac
file=${url##*/}
case $name in
  cargo-deny) member=${file%%.tar.gz}/cargo-deny ;;
  cargo-dist) member=${file%%.tar.xz}/dist ;;
  shellcheck) member=shellcheck-v$pin/shellcheck ;;
  d2) member=d2-v$pin/bin/d2 ;;
  vl-convert) member=bin/vl-convert ;;
  pandoc) case $file in
      *-macOS.zip) cpu=${file#pandoc-$pin-}; member=pandoc-$pin-${cpu%%-macOS.zip}/bin/pandoc ;;
      *) member=pandoc-$pin/bin/pandoc ;;
    esac ;;
  *) member=$name ;;
esac
d=$(mktemp -d)
mkdir -p "$(dirname "$d/$member")"
if [ "$name" = shellcheck ]; then
  printf '#!/bin/sh\\necho ShellCheck\\necho "version: %%s"\\n' "$pin" > "$d/$member"
elif [ "$name" = d2 ]; then
  printf '#!/bin/sh\\necho "v%%s"\\n' "$pin" > "$d/$member"
else
  printf '#!/bin/sh\\necho "%%s %%s"\\n' "$name" "$pin" > "$d/$member"
fi
chmod +x "$d/$member"
echo other > "$d/README.md"
case $url in
  *.tar.xz) tar -cJf "$out" -C "$d" "$member" README.md ;;
  *) tar -czf "$out" -C "$d" "$member" README.md ;;
esac
rm -rf "$d"
echo "$sha" > "$HOME/expected-hash"
""" % "\n".join(arms)
        return {"curl": curl, "sha256sum": 'echo "$(cat "$HOME/expected-hash")  $1"'}

    def test_tool_hash_versions_match_the_pins(self):
        # A version bump must bring its hashes along.
        def first(pattern, *path):
            with open(os.path.join(ROOT, *path)) as f:
                return re.search(pattern, f.read(), re.M).group(1)
        wf = (".github", "workflows")
        self.assertEqual(self.pins(), {
            "cargo-nextest": first(r"cargo-nextest@([0-9.]+)", *wf, "ci.yml"),
            "cargo-deny": first(r"cargo-deny@([0-9.]+)", *wf, "ci.yml"),
            "cargo-fuzz": first(r"cargo-fuzz@([0-9.]+)", *wf, "ci.yml"),
            "cargo-llvm-cov": first(r"cargo-llvm-cov@([0-9.]+)", *wf, "nightly.yml"),
            "zizmor": first(r"zizmor@([0-9.]+)", *wf, "ci.yml"),
            "cargo-dist": first(r'^cargo-dist-version *= *"(.*)"', "dist-workspace.toml"),
            "mdbook": first(r"^ *MDBOOK_VERSION: *([0-9.]+)", *wf, "site.yml"),
            "mdbook-d2": first(r"^ *MDBOOK_D2_VERSION: *([0-9.]+)", *wf, "site.yml"),
        })

    def test_setup_downloads_the_tools_and_does_not_compile(self):
        out, calls = self.setup(uname=LINUX, mdbook="echo mdbook v0.0.1", **self.good_downloads())
        for crate, pin in self.pins().items():
            self.assertRegex(out, rf"running +download {crate} {re.escape(pin)} \(x86_64-unknown-linux-musl\)")
            self.assertRegex(out, rf"ok +{crate} {re.escape(pin)}\n")
        self.assertNotIn("install", calls)
        for b in ["cargo-nextest", "cargo-deny", "cargo-fuzz", "cargo-llvm-cov", "zizmor", "dist", "mdbook", "mdbook-d2",
                  "actionlint", "shellcheck", "d2", "zola", "vl-convert", "pandoc", "dx"]:
            self.assertTrue(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", b)), b)
        # Only the binary, not the archive's other files.
        self.assertEqual(len(os.listdir(os.path.join(self.tmp, ".cargo", "bin"))), 15)

    # The pandoc the text man pages are held to (#585): downloaded and
    # checked like the tools above, next to a system pandoc of any version.

    def pandoc_pin(self):
        with open(os.path.join(ROOT, "crates", "irsync-man", "pages", "pandoc-version")) as f:
            return f.read().strip()

    def d2_pin(self):
        with open(CORE) as f:
            return re.search(r'^D2_PIN = "(.*)"$', f.read(), re.M).group(1)

    def d2_hashes(self):
        with open(CORE) as f:
            body = re.search(r"^D2_SHA256 = \{\n(.*?)^\}", f.read(), re.M | re.S).group(1)
        return dict(re.findall(r'^ +"(\S+)": "([0-9a-f]{64})",$', body, re.M))

    def test_site_workflow_installs_the_same_diagram_tools(self):
        # The site build is held to the same d2 and mdbook-d2 as a
        # developer's machine, checked against the same hashes.
        with open(os.path.join(ROOT, ".github", "workflows", "site.yml")) as f:
            text = f.read()
        self.assertIn(f"D2_VERSION: {self.d2_pin()}\n", text)
        self.assertIn(f"D2_SHA256: {self.d2_hashes()['linux-amd64']}\n", text)
        with open(CORE) as f:
            want = re.search(r'"mdbook-d2:x86_64-unknown-linux-musl": "([0-9a-f]{64})",', f.read()).group(1)
        self.assertIn(f"MDBOOK_D2_SHA256: {want}\n", text)

    def zola_pin(self):
        with open(CORE) as f:
            return re.search(r'^ZOLA_PIN = "(.*)"$', f.read(), re.M).group(1)

    def zola_hashes(self):
        with open(CORE) as f:
            body = re.search(r"^ZOLA_SHA256 = \{\n(.*?)^\}", f.read(), re.M | re.S).group(1)
        return dict(re.findall(r'^ +"(\S+)": "([0-9a-f]{64})",$', body, re.M))

    def vl_convert_pin(self):
        with open(CORE) as f:
            return re.search(r'^VL_CONVERT_PIN = "(.*)"$', f.read(), re.M).group(1)

    def vl_convert_hashes(self):
        with open(CORE) as f:
            body = re.search(r"^VL_CONVERT_SHA256 = \{\n(.*?)^\}", f.read(), re.M | re.S).group(1)
        return dict(re.findall(r'^ +"(\S+)": "([0-9a-f]{64})",$', body, re.M))

    def test_site_workflow_installs_the_same_vl_convert(self):
        with open(os.path.join(ROOT, ".github", "workflows", "site.yml")) as f:
            text = f.read()
        self.assertIn(f"VL_CONVERT_VERSION: {self.vl_convert_pin()}\n", text)
        self.assertIn(f"VL_CONVERT_SHA256: {self.vl_convert_hashes()['linux-64']}\n", text)

    def test_the_workflows_install_the_same_zola(self):
        # site.yml builds the site, packages.yml the page of dist.irsync.org.
        for name in ("site.yml", "packages.yml"):
            with self.subTest(name), open(os.path.join(ROOT, ".github", "workflows", name)) as f:
                text = f.read()
                self.assertIn(f"ZOLA_VERSION: {self.zola_pin()}\n", text)
                self.assertIn(f"ZOLA_SHA256: {self.zola_hashes()['x86_64-unknown-linux-musl']}\n", text)

    def test_where_zola_has_no_download_it_says_so(self):
        for uname in (FREEBSD, RISCV):
            r, out = self.check(uname=uname)
            self.assertEqual(r.returncode, 0, out)
            self.assertRegex(out, r"missing +zola \S+, to build the site \(optional\)\n"
                                  r" +Zola has no download for this system")
            self.assertRegex(out, r"missing +vl-convert .*\(optional\)\n"
                                  r" +vl-convert has no download for this system.*IRSYNC_BOOK_DIR")

    def dx_pin(self):
        with open(CORE) as f:
            return re.search(r'^DX_PIN = "(.*)"$', f.read(), re.M).group(1)

    def dx_macos_release(self):
        with open(CORE) as f:
            tag = re.search(r'^DX_MACOS_RELEASE = f"(.*)"$', f.read(), re.M).group(1)
        return tag.replace("{DX_PIN}", self.dx_pin())

    def dx_hashes(self):
        with open(CORE) as f:
            body = re.search(r"^DX_SHA256 = \{\n(.*?)^\}", f.read(), re.M | re.S).group(1)
        return dict(re.findall(r'^ +"(\S+)": "([0-9a-f]{64})",$', body, re.M))

    def test_ci_installs_the_same_dx(self):
        # ci.yml's web-app job compares the page's build, so it must use the
        # dx a developer's machine gets, checked against the same hash.
        with open(os.path.join(ROOT, ".github", "workflows", "ci.yml")) as f:
            wf = f.read()
        self.assertIn(f"DX_VERSION: {self.dx_pin()}\n", wf)
        self.assertIn(f"DX_SHA256: {self.dx_hashes()['x86_64-unknown-linux-musl']}\n", wf)

    def test_mdbook_d2_already_there_is_taken_as_it_is(self):
        # It prints no version, so any copy on PATH counts, and is not
        # downloaded again.
        out, calls = self.setup(uname=LINUX, **{"mdbook-d2": "exit 2"}, **self.good_downloads())
        self.assertRegex(out, rf"ok +mdbook-d2, which prints no version; CI uses {re.escape(self.pins()['mdbook-d2'])}\n")
        self.assertNotRegex(out, r"download mdbook-d2")

    def pandoc_hashes(self):
        with open(CORE) as f:
            body = re.search(r"^PANDOC_SHA256 = \{\n(.*?)^\}", f.read(), re.M | re.S).group(1)
        return dict(re.findall(r'^ +"(\S+)": "([0-9a-f]{64})",$', body, re.M))

    def test_pandoc_hashes_are_for_the_pin_and_match_ci(self):
        with open(CORE) as f:
            self.assertIn(f'PANDOC_HASHES_FOR = "{self.pandoc_pin()}"\n', f.read())
        # check.yml installs it for ci.yml's check job (#683).
        with open(os.path.join(ROOT, ".github", "workflows", "check.yml")) as f:
            text = f.read()
        hashes = self.pandoc_hashes()
        self.assertIn(f"PANDOC_SHA256_AMD64: {hashes['linux-amd64']}\n", text)
        self.assertIn(f"PANDOC_SHA256_ARM64: {hashes['linux-arm64']}\n", text)
        self.assertIn(f"PANDOC_SHA256_MACOS_ARM64: {hashes['arm64-macOS']}\n", text)
        self.assertIn(f"PANDOC_SHA256_MACOS_X86_64: {hashes['x86_64-macOS']}\n", text)

    def test_pinned_pandoc_is_optional_and_named(self):
        pin = re.escape(self.pandoc_pin())
        r, out = self.check(uname=LINUX)
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, rf"missing  pandoc {pin}, for the text man pages \(crates/irsync-man/pages\) "
                              r"\(optional\)\n {15}tools/dev-setup\.sh\n")
        # No release binary for FreeBSD: nothing to offer.
        r, out = self.check(uname=FREEBSD)
        self.assertNotRegex(out, rf"pandoc {pin}")

    def test_pinned_pandoc_found(self):
        pin = self.pandoc_pin()
        r, out = self.check(uname=LINUX, pandoc=f"echo pandoc {pin}")
        self.assertRegex(out, rf"ok +pandoc {re.escape(pin)}, for the text man pages\n")

    def test_setup_downloads_the_pinned_pandoc_next_to_the_systems(self):
        pin = self.pandoc_pin()
        for uname, plat in ((LINUX, "linux-amd64"), (MAC, "arm64-macOS")):
            out, _ = self.setup(uname=uname, **self.good_downloads())
            self.assertRegex(out, rf"running +download pandoc {re.escape(pin)} \({plat}\)", uname)
            self.assertRegex(out, rf"ok +pandoc {re.escape(pin)}, for the text man pages\n", uname)
            self.assertTrue(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "pandoc")), uname)
            shutil.rmtree(os.path.join(self.tmp, ".cargo"))

    def test_setup_does_not_download_the_pinned_pandoc_again(self):
        out, _ = self.setup(uname=LINUX, **self.good_downloads())
        self.assertRegex(out, r"running +download pandoc ")
        # PATH leads to the system's pandoc; the copy in ~/.cargo/bin counts.
        out, _ = self.setup(uname=LINUX, path_has_cargo_bin=False, **self.good_downloads())
        self.assertNotRegex(out, r"running +download pandoc ")
        self.assertRegex(out, rf"ok +pandoc {re.escape(self.pandoc_pin())}, for the text man pages\n")

    def test_setup_refuses_a_tampered_pandoc(self):
        downloads = self.good_downloads()
        downloads["sha256sum"] = 'echo "0000000000000000000000000000000000000000000000000000000000000000  $1"'
        out, _ = self.setup(uname=LINUX, **downloads)
        self.assertRegex(out, r"refused +pandoc download: SHA-256 is")
        self.assertRegex(out, r"missing +pandoc \S+, for the text man pages")
        self.assertFalse(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "pandoc")))

    # uv (#389): required, any version at CI's or newer, downloaded and
    # checked like the tools above, never compiled.

    def uv_hashes(self):
        with open(SCRIPT) as f:
            script = f.read()
        body = re.search(r"^uv_sha256\(\) \{\n(.*?)^\}", script, re.M | re.S).group(1)
        return (re.search(r"^uv_hashes_for=(\S+)$", script, re.M).group(1),
                dict(re.findall(r"^ +(\S+)\) echo ([0-9a-f]{64}) ;;$", body, re.M)))

    def test_uv_hashes_are_for_the_pin(self):
        version, hashes = self.uv_hashes()
        self.assertEqual(version, uv_pin())
        self.assertEqual(sorted(hashes), ["aarch64-apple-darwin", "aarch64-pc-windows-msvc",
                                          "aarch64-unknown-linux-musl", "x86_64-apple-darwin",
                                          "x86_64-pc-windows-msvc", "x86_64-unknown-linux-musl"])

    def test_missing_uv_is_required(self):
        r, out = self.check(uv=None, uname=LINUX)
        self.assertEqual(r.returncode, 1, out)
        self.assertRegex(out, rf"missing +uv {re.escape(uv_pin())} or newer, for the Python programs.*"
                              r"\(required\)\n +tools/dev-setup\.sh\n")

    def test_old_uv_is_required_and_named(self):
        r, out = self.check(uv="echo 'uv 0.1.0'", uname=LINUX)
        self.assertEqual(r.returncode, 1, out)
        self.assertRegex(out, r"missing +uv \S+ or newer, have 0\.1\.0.*\(required\)\n +uv self update")

    def test_newer_uv_will_do(self):
        r, out = self.check(uv=fake_uv("uv 99.0.0 (abc 2030-01-01)"))
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"ok +uv 99\.0\.0\n")

    def test_uv_on_freebsd_names_the_package(self):
        r, out = self.check(uv=None, uname=FREEBSD)
        self.assertRegex(out, r"missing +uv .*\(required\)\n +sudo pkg install uv\n")

    def uv_download(self, sha=None):
        """A curl that "downloads" uv as the real archive is packed, and a
        sha256sum that prints sha, or the hash the script expects."""
        version, hashes = self.uv_hashes()
        sha = sha or hashes["x86_64-unknown-linux-musl"]
        # It runs the core, so it passes that on to the real uv.
        uv_script = fake_uv(f"uv {version} (fake)")
        curl = f"""out=; url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
case $url in
  *astral-sh/uv/releases/download/{version}/uv-x86_64-unknown-linux-musl.tar.gz) ;;
  *) exit 22 ;;
esac
d=$(mktemp -d)
mkdir "$d/uv-x86_64-unknown-linux-musl"
cat > "$d/uv-x86_64-unknown-linux-musl/uv" <<'EOF'
#!/bin/sh
{uv_script}
EOF
chmod +x "$d/uv-x86_64-unknown-linux-musl/uv"
tar -czf "$out" -C "$d" uv-x86_64-unknown-linux-musl
rm -rf "$d"
"""
        return {"curl": curl, "sha256sum": f'echo "{sha}  $1"'}

    def test_setup_downloads_uv(self):
        out, calls = self.setup(uname=LINUX, uv=None, **self.uv_download())
        self.assertRegex(out, rf"running +download uv {re.escape(uv_pin())} \(x86_64-unknown-linux-musl\)")
        self.assertRegex(out, rf"ok +uv {re.escape(uv_pin())}\n")
        self.assertTrue(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "uv")))
        self.assertNotIn("install --locked uv", calls)

    def test_setup_refuses_a_tampered_uv(self):
        out, calls = self.setup(uname=LINUX, uv=None, **self.uv_download(sha="0" * 64))
        self.assertRegex(out, r"refused +uv download: SHA-256 is 0{64}, expected")
        self.assertRegex(out, r"missing +uv .*\(required\)")
        self.assertFalse(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "uv")))
        self.assertNotIn("install --locked uv", calls)

    def test_setup_on_a_mac_takes_the_universal_nextest(self):
        out, calls = self.setup(uname=MAC, **self.good_downloads())
        self.assertRegex(out, r"download cargo-nextest \S+ \(aarch64-apple-darwin\)")
        self.assertRegex(out, r"ok +cargo-nextest")
        # dx from irsync's build: the fake curl knows no other URL for it.
        self.assertRegex(out, rf"ok +dx {re.escape(self.dx_pin())}\n")
        # cargo-fuzz has no release binary for an arm64 Mac; cargo builds it.
        self.assertEqual(re.findall(r"install --locked (\S+)", calls), ["cargo-fuzz"])

    def test_setup_refuses_a_tampered_tool_and_does_not_compile(self):
        out, calls = self.setup(
            uname=LINUX,
            curl='while [ "$1" != -o ]; do shift; done; echo tampered > "$2"')
        for crate in self.pins():
            self.assertRegex(out, rf"refused +{crate} download: SHA-256 is")
            self.assertRegex(out, rf"missing +{crate} .*\n +tools/dev-setup\.sh\n")
        self.assertNotIn("install", calls)

    def test_setup_does_not_install_a_real_archive_with_another_hash(self):
        # A tampered release is a working archive; only the hash tells.
        out, calls = self.setup(uname=LINUX, curl=self.good_downloads()["curl"])
        for tool in [*self.pins(), "actionlint", "shellcheck", "d2", "zola", "vl-convert"]:
            self.assertRegex(out, rf"refused +{tool} download: SHA-256 is [0-9a-f]{{64}}, expected")
        cargo_bin = os.path.join(self.tmp, ".cargo", "bin")
        self.assertEqual(os.listdir(cargo_bin) if os.path.exists(cargo_bin) else [], [])
        self.assertNotIn("install", calls)

    def test_setup_offline_reports_and_does_not_compile(self):
        out, calls = self.setup(uname=LINUX, curl="exit 6")
        for crate in self.pins():
            self.assertRegex(out, rf"missing +{crate} .*\n +tools/dev-setup\.sh\n")
        self.assertNotIn("install", calls)

    def test_setup_on_freebsd_downloads_nextest_and_compiles_the_rest(self):
        out, calls = self.setup(uname=FREEBSD, **self.good_downloads())
        self.assertRegex(out, r"download cargo-nextest \S+ \(x86_64-unknown-freebsd\)")
        self.assertNotIn("cargo-nextest", calls.replace("nextest --version", ""))
        for crate in ["cargo-deny", "cargo-dist", "mdbook"]:
            self.assertRegex(calls, rf"install --locked {crate} --version \d+\.\d+\.\d+ --force\n")

    def test_setup_compiles_on_a_cpu_without_binaries(self):
        out, calls = self.setup(uname=RISCV, curl="exit 99")
        for crate in self.pins():
            self.assertRegex(calls, rf"install --locked {crate} --version \d+\.\d+\.\d+ --force\n")

    def test_setup_leaves_right_versions_alone(self):
        p = self.pins()
        out, calls = self.setup(
            uname=LINUX, curl='echo "curl called" >&2; exit 99',
            cargo=f'case "$1" in nextest) echo "cargo-nextest {p["cargo-nextest"]}" ;; '
                  f'deny) echo "cargo-deny {p["cargo-deny"]}" ;; '
                  f'fuzz) echo "cargo-fuzz {p["cargo-fuzz"]}" ;; '
                  f'llvm-cov) echo "cargo-llvm-cov {p["cargo-llvm-cov"]}" ;; esac',
            dist=f'echo "dist {p["cargo-dist"]}"', mdbook=f'echo "mdbook v{p["mdbook"]}"',
            zizmor=f'echo "zizmor {p["zizmor"]}"',
            actionlint=f"echo {self.actionlint_pin()}",
            shellcheck=self.fake_shellcheck(self.shellcheck_pin()),
            pandoc=f"echo pandoc {self.pandoc_pin()}",
            d2=f"echo v{self.d2_pin()}", zola=f"echo zola {self.zola_pin()}", dx=f"echo 'dioxus {self.dx_pin()} (a616002)'",
            **{"mdbook-d2": "exit 2", "vl-convert": f"echo vl-convert {self.vl_convert_pin()}"})
        self.assertNotIn("curl called", out)
        self.assertNotIn("install", calls)
        self.assertNotRegex(out, r"missing +(cargo-|mdbook|actionlint|shellcheck|zizmor)")

    def test_setup_names_the_directory_missing_from_path(self):
        out, calls = self.setup(uname=LINUX, path_has_cargo_bin=False, **self.good_downloads())
        for tool in [*self.pins(), "actionlint", "shellcheck", "d2", "zola", "vl-convert"]:
            self.assertRegex(out, rf"missing +{tool} .*it is in \S+/\.cargo/bin.*\n +add \S+/\.cargo/bin to PATH\n")
        self.assertNotIn("install", calls)

    def test_setup_does_not_download_again_what_path_hides(self):
        # Another mdbook comes first on PATH, and ~/.cargo/bin is not on it.
        hidden = dict(uname=LINUX, path_has_cargo_bin=False, mdbook="echo mdbook v0.0.1")
        self.setup(**hidden, **self.good_downloads())
        out, calls = self.setup(**hidden, curl='echo "curl called" >&2; exit 99')
        self.assertNotIn("curl called", out)
        self.assertNotIn("download", out)
        self.assertRegex(out, r"missing +mdbook \S+, have 0\.0\.1, .*\n +put \S+/\.cargo/bin first in PATH\n")
        self.assertRegex(out, r"missing +actionlint .*\n +add \S+/\.cargo/bin to PATH\n")
        self.assertRegex(out, r"missing +shellcheck .*\n +add \S+/\.cargo/bin to PATH\n")
        self.assertNotIn("install", calls)

    def test_setup_says_why_a_download_failed(self):
        out, calls = self.setup(uname=LINUX, curl="exit 6")
        self.assertRegex(out, r"failed +mdbook download: could not fetch https://github\.com/rust-lang/mdBook/\S+\n")
        self.assertRegex(out, r"failed +actionlint download: could not fetch https://")
        self.assertRegex(out, r"failed +shellcheck download: could not fetch https://")

    def test_setup_says_when_it_cannot_unpack(self):
        # The right hash, but no archive behind it.
        g = self.good_downloads()
        out, calls = self.setup(uname=LINUX, sha256sum=g["sha256sum"],
                                curl=g["curl"] + '\necho "not an archive" > "$out"')
        for tool in [*self.pins(), "actionlint", "shellcheck", "d2", "zola", "vl-convert"]:
            self.assertRegex(out, rf"failed +{tool} download: could not unpack")
        self.assertNotIn("install", calls)

    def test_setup_says_when_nothing_can_check_the_hash(self):
        # setup() links the real hash programs in; keep them out.
        real_which = shutil.which
        self.addCleanup(setattr, shutil, "which", real_which)
        shutil.which = lambda u, *a, **k: None if u in ("sha256sum", "shasum", "sha256") else real_which(u, *a, **k)
        out, calls = self.setup(uname=LINUX, curl=self.good_downloads()["curl"])
        self.assertRegex(out, r"failed +mdbook download: there is no sha256sum, shasum or sha256")
        self.assertNotIn("refused", out)
        self.assertNotIn("install", calls)

    def test_setup_leaves_no_temporary_directory_when_stopped(self):
        out, calls = self.setup(uname=LINUX, curl="kill -TERM $PPID; exit 1")
        self.assertNotIn("download cargo-deny", out)  # it stopped at the first download
        # uv, which runs the core, leaves a lock file of its own there.
        self.assertEqual([f for f in os.listdir(self.scratch) if not re.fullmatch(r"uv-[0-9a-f]+\.lock", f)], [])

    def test_setup_goes_on_when_cargo_cannot_build_a_tool(self):
        out, calls = self.setup(uname=RISCV, curl="exit 99", cargo='[ "$1" = install ] && exit 1')
        for crate in self.pins():
            self.assertRegex(out, rf"missing +{crate} \S+, .*\n +cargo install --locked {crate} ")
        self.assertIn("This checkout", out)

    def test_setup_does_not_say_compiling_when_rust_is_not_ready(self):
        old_rust = """case "$1 $2" in
  "run "*) echo "rustc 1.80.0 (abc 2024-07-21)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac"""
        out, calls = self.setup_in_copy(nextest="9.9.9", uname=LINUX, rustup=old_rust, **self.good_downloads())
        self.assertRegex(out, r"note +cargo-nextest: the hashes are for \S+, CI uses 9\.9\.9; "
                              r"cargo has to build it, and Rust is not ready\n")
        self.assertNotIn("; compiling", out)
        self.assertNotIn("install", calls)

    def test_setup_says_when_another_copy_comes_first_on_path(self):
        out, calls = self.setup(uname=LINUX, path_has_cargo_bin=False,
                                mdbook="echo mdbook v0.0.1", **self.good_downloads())
        self.assertRegex(out, r"missing +mdbook \S+, have 0\.0\.1, .*\n +put \S+/\.cargo/bin first in PATH\n")

    def test_site_workflow_checks_mdbook_against_the_same_hash(self):
        with open(CORE) as f:
            want = re.search(r'"mdbook:x86_64-unknown-linux-musl": "([0-9a-f]{64})",', f.read()).group(1)
        with open(os.path.join(ROOT, ".github", "workflows", "site.yml")) as f:
            text = f.read()
        self.assertIn(f"MDBOOK_SHA256: {want}\n", text)
        self.assertIn("x86_64-unknown-linux-musl.tar.gz", text)
        self.assertIn("sha256sum --check", text)

    def test_setup_compiles_when_the_hashes_are_for_another_version(self):
        out, calls = self.setup_in_copy(nextest="9.9.9", uname=LINUX, **self.good_downloads())
        self.assertRegex(out, r"note +cargo-nextest: the hashes are for \S+, CI uses 9\.9\.9; compiling")
        self.assertNotIn("download cargo-nextest", out)
        self.assertIn("install --locked cargo-nextest --version 9.9.9 --force\n", calls)

    # ------------------------------------------------------------ Windows

    def windows_downloads(self):
        """A curl that "downloads" each Windows release archive, built here
        the way the real one is packed (.zip or .tar.gz, the binary named
        .exe), and a sha256sum that prints the hash the core expects."""
        import io
        import tarfile
        import zipfile
        with open(CORE) as f:
            core = f.read()
        pins = self.pins()

        def sha(key):
            return re.search(rf'^ +"{re.escape(key)}": "([0-9a-f]{{64}})",$', core, re.M).group(1)

        t = "x86_64-pc-windows-msvc"
        n, d, al, sc = pins["cargo-nextest"], pins["cargo-deny"], self.actionlint_pin(), self.shellcheck_pin()
        archives = [
            (f"cargo-nextest-{n}-{t}.tar.gz", "cargo-nextest.exe", "cargo-nextest", n, sha(f"cargo-nextest:{t}")),
            (f"cargo-deny-{d}-{t}.tar.gz", f"cargo-deny-{d}-{t}/cargo-deny.exe", "cargo-deny", d,
             sha(f"cargo-deny:{t}")),
            (f"zizmor-{t}.zip", "zizmor.exe", "zizmor", pins["zizmor"], sha(f"zizmor:{t}")),
            (f"cargo-dist-{t}.zip", "dist.exe", "cargo-dist", pins["cargo-dist"], sha(f"cargo-dist:{t}")),
            (f"mdbook-v{pins['mdbook']}-{t}.zip", "mdbook.exe", "mdbook", pins["mdbook"], sha(f"mdbook:{t}")),
            (f"actionlint_{al}_windows_amd64.zip", "actionlint.exe", "actionlint", al, sha("windows_amd64")),
            (f"shellcheck-v{sc}.zip", "shellcheck.exe", "shellcheck", sc, sha("windows.x86_64")),
            (f"mdbook-d2-{t}.zip", "mdbook-d2.exe", "mdbook-d2", pins["mdbook-d2"], sha(f"mdbook-d2:{t}")),
            (f"d2-v{self.d2_pin()}-windows-amd64.tar.gz", f"d2-v{self.d2_pin()}/bin/d2.exe", "d2",
             self.d2_pin(), self.d2_hashes()["windows-amd64"]),
            (f"zola-v{self.zola_pin()}-{t}.zip", "zola.exe", "zola", self.zola_pin(), self.zola_hashes()[t]),
            ("vl-convert_win-64.zip", "bin/vl-convert.exe", "vl-convert", self.vl_convert_pin(),
             self.vl_convert_hashes()["win-64"]),
        ]
        dl = os.path.join(self.tmp, "dl")
        os.makedirs(dl, exist_ok=True)
        for file, member, name, pin, digest in archives:
            body = (f'#!/bin/sh\necho ShellCheck\necho "version: {pin}"\n' if name == "shellcheck"
                    else f'#!/bin/sh\necho "v{pin}"\n' if name == "d2"
                    else f'#!/bin/sh\necho "{name} {pin}"\n').encode()
            path = os.path.join(dl, file)
            if file.endswith(".zip"):
                with zipfile.ZipFile(path, "w") as z:
                    z.writestr(member, body)
                    z.writestr("README.md", "other\n")
            else:
                with tarfile.open(path, "w:gz") as tf:
                    for m, data in ((member, body), ("README.md", b"other\n")):
                        info = tarfile.TarInfo(m)
                        info.size, info.mode = len(data), 0o755
                        tf.addfile(info, io.BytesIO(data))
            with open(path + ".sha", "w") as f:
                f.write(digest + "\n")
        curl = """out=; url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
file=${url##*/}
[ -f "$HOME/dl/$file" ] || exit 22
cat "$HOME/dl/$file" > "$out"
cat "$HOME/dl/$file.sha" > "$HOME/expected-hash"
"""
        return {"curl": curl, "sha256sum": 'echo "$(cat "$HOME/expected-hash")  $1"'}, archives

    def test_windows_checks_only_what_the_windows_jobs_need(self):
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        r, out = self.check(uname=WINDOWS, cl="exit 0", cc=None, rsync=None, pandoc=None, mandoc=None,
                            python3=None)
        self.assertEqual(r.returncode, 0, out)
        for what in ["MSVC build tools", "git", "curl", "uv", r"symlinks \(Developer Mode\)",
                     r"short target directory \(C:/t\)", "targets for tools/ci.sh typecheck"]:
            self.assertRegex(out, rf"ok +{what}", out)
        for unix_only in ["C compiler", "rsync", "pandoc", "mandoc", "PyYAML", "musl", "minisign", "nfpm",
                          "cargo-fuzz", "fuzz/rust-toolchain.toml"]:
            self.assertNotIn(unix_only, out)

    def test_windows_without_msvc_names_the_build_tools(self):
        r, out = self.check(uname=WINDOWS)
        self.assertEqual(r.returncode, 1, out)
        self.assertRegex(out, r"missing +Visual Studio Build Tools .*\(required\)\n"
                              r" +winget install Microsoft\.VisualStudio\.2022\.BuildTools ")

    def test_windows_finds_msvc_with_vswhere(self):
        r, out = self.check(uname=WINDOWS, vswhere='echo "C:\\BuildTools"')
        self.assertRegex(out, r"ok +MSVC build tools")

    def test_windows_without_the_cpp_tools_is_not_ready(self):
        # Visual Studio is there, but without the C++ workload.
        r, out = self.check(uname=WINDOWS, vswhere="exit 0")
        self.assertRegex(out, r"missing +Visual Studio Build Tools .*\(required\)")

    def test_windows_long_target_directory_is_named(self):
        self.env = {"CARGO_TARGET_DIR": "C:/Users/someone/source/repos/irsync/target"}
        r, out = self.check(uname=WINDOWS, cl="exit 0")
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing +a short target directory, have C:/Users/\S+; .*\(optional\)\n"
                              r" +export CARGO_TARGET_DIR=C:/t\n")

    def test_windows_missing_uv_names_winget(self):
        r, out = self.check(uv=None, uname=WINDOWS)
        self.assertEqual(r.returncode, 1, out)
        self.assertRegex(out, r"missing +uv .*\(required\)\n +winget install astral-sh\.uv\n")

    def test_windows_setup_downloads_the_exe_tools_and_does_not_compile(self):
        downloads, archives = self.windows_downloads()
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        out, calls = self.setup(uname=WINDOWS, cl="exit 0", **downloads)
        bin_dir = os.path.join(self.tmp, ".cargo", "bin")
        for file, member, name, pin, _ in archives:
            self.assertRegex(out, rf"running +download {name} {re.escape(pin)} ", out)
            self.assertTrue(os.path.exists(os.path.join(bin_dir, os.path.basename(member))), member)
        self.assertNotIn("refused", out)
        self.assertNotIn("failed", out)
        self.assertNotIn("cargo-fuzz", out)
        self.assertNotIn("install", calls)
        # Only the binaries land there, not the rest of the archives.
        self.assertNotIn("README.md", os.listdir(bin_dir))

    def test_windows_sha256sum_escaping_the_path_is_no_mismatch(self):
        # On Windows, sha256sum puts a \ before the hash when the path has
        # a \ in it, as the temporary directory's does.
        downloads, archives = self.windows_downloads()
        downloads["sha256sum"] = "printf '\\\\%s  %s\\n' \"$(cat \"$HOME/expected-hash\")\" \"$1\""
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        out, calls = self.setup(uname=WINDOWS, cl="exit 0", **downloads)
        self.assertNotIn("refused", out)
        bin_dir = os.path.join(self.tmp, ".cargo", "bin")
        for file, member, name, pin, _ in archives:
            self.assertTrue(os.path.exists(os.path.join(bin_dir, os.path.basename(member))), member)

    def test_windows_on_arm_takes_the_arm64_downloads(self):
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        out, calls = self.setup(uname=WINDOWS, reg=ARM64_REG, cl="exit 0", curl="exit 22")
        self.assertRegex(out, r"running +download cargo-nextest \S+ \(aarch64-pc-windows-msvc\)")
        self.assertRegex(out, r"running +download actionlint \S+ \(windows_arm64\)")
        self.assertNotIn("x86_64-pc-windows-msvc", out)

    def test_windows_on_arm_takes_the_x86_64_shellcheck(self):
        # ShellCheck has no arm64 build for Windows; the x86_64 one runs
        # there under emulation (#725).
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        out, calls = self.setup(uname=WINDOWS, reg=ARM64_REG, cl="exit 0", curl="exit 22")
        self.assertRegex(out, r"running +download shellcheck \S+ \(windows\.x86_64\)")
        r, out = self.check(uname=WINDOWS, reg=ARM64_REG)
        self.assertRegex(out, r"missing +shellcheck \S+, for tools/ci.sh shell-scripts \(optional\)\n"
                              r" +tools/dev-setup\.sh\n")

    def test_windows_on_arm_downloads_the_arm64_uv(self):
        self.env = {"CARGO_TARGET_DIR": "C:/t"}
        out, calls = self.setup(uname=WINDOWS, reg=ARM64_REG, uv=None, unzip="exit 0", cl="exit 0",
                                curl="exit 22")
        self.assertRegex(out, r"running +download uv \S+ \(aarch64-pc-windows-msvc\)")

    @unittest.skipUnless(shutil.which("unzip"), "needs unzip, as Git Bash has")
    def test_windows_setup_downloads_uv_as_a_zip(self):
        import zipfile
        version, hashes = self.uv_hashes()
        t = "x86_64-pc-windows-msvc"
        dl = os.path.join(self.tmp, "dl")
        os.makedirs(dl)
        with zipfile.ZipFile(os.path.join(dl, f"uv-{t}.zip"), "w") as z:
            info = zipfile.ZipInfo("uv.exe")
            info.create_system, info.external_attr = 3, 0o100755 << 16
            z.writestr(info, f"#!/bin/sh\n{fake_uv(f'uv {version} (fake)')}\n")
            z.writestr("uvx.exe", "other\n")
        os.symlink(shutil.which("unzip"), os.path.join(self.bin, "unzip"))
        curl = f"""out=; url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
case $url in
  *astral-sh/uv/releases/download/{version}/uv-{t}.zip) cat "$HOME/dl/uv-{t}.zip" > "$out" ;;
  *) exit 22 ;;
esac
"""
        # With the \ that sha256sum puts before the hash for a path with a \.
        out, calls = self.setup(uname=WINDOWS, uv=None, cl="exit 0", curl=curl,
                                sha256sum=f"printf '\\\\%s  %s\\n' {hashes[t]} \"$1\"")
        self.assertRegex(out, rf"running +download uv {re.escape(version)} \({t}\)")
        bin_dir = os.path.join(self.tmp, ".cargo", "bin")
        self.assertTrue(os.path.exists(os.path.join(bin_dir, "uv.exe")))
        self.assertFalse(os.path.exists(os.path.join(bin_dir, "uvx.exe")))
        # The core ran with the uv it fetched.
        self.assertIn("System tools (Windows)", out)

    def test_windows_without_unzip_unpacks_uv_with_powershell(self):
        # Git for Windows no longer ships unzip (#572); Expand-Archive takes
        # its place. The fake pwsh "unpacks" a uv.exe where it is told to,
        # once it finds the archive under a name that ends in .zip.
        version, hashes = self.uv_hashes()
        t = "x86_64-pc-windows-msvc"
        with open(os.path.join(self.tmp, "uv.exe"), "w") as f:
            f.write(f"#!/bin/sh\n{fake_uv(f'uv {version} (fake)')}\n")
        pwsh = """printf '%s\\n' "$*" > "$HOME/pwsh-args"
zip=$(printf '%s' "$*" | sed -n "s/.*-LiteralPath '\\([^']*\\)'.*/\\1/p")
dest=$(printf '%s' "$*" | sed -n "s/.*-DestinationPath '\\([^']*\\)'.*/\\1/p")
case $zip in *.zip) ;; *) exit 9 ;; esac
[ -f "$zip" ] || exit 9
cat "$HOME/uv.exe" > "$dest/uv.exe" && chmod +x "$dest/uv.exe"
"""
        curl = f"""out=; url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
case $url in
  *astral-sh/uv/releases/download/{version}/uv-{t}.zip) echo zip > "$out" ;;
  *) exit 22 ;;
esac
"""
        out, calls = self.setup(uname=WINDOWS, uv=None, cl="exit 0", curl=curl, pwsh=pwsh,
                                sha256sum=f'echo "{hashes[t]}  $1"')
        self.assertRegex(out, rf"running +download uv {re.escape(version)} \({t}\)")
        self.assertNotIn("failed   uv", out)
        self.assertTrue(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "uv.exe")), out)
        with open(os.path.join(self.tmp, "pwsh-args")) as f:
            self.assertIn("Expand-Archive -LiteralPath '", f.read())

    @unittest.skipUnless(os.environ.get("DEV_SETUP_NETWORK") == "1"
                         and os.uname().sysname == "Linux" and os.uname().machine == "x86_64",
                         "set DEV_SETUP_NETWORK=1 on Linux x86_64: downloads the real tools")
    def test_the_real_downloads_install_and_run(self):
        os.symlink(shutil.which("curl"), os.path.join(self.bin, "curl.real"))
        out, calls = self.setup(curl='exec curl.real "$@"')
        for crate, pin in self.pins().items():
            self.assertRegex(out, rf"ok +{crate} {re.escape(pin)}\n")
        self.assertRegex(out, r"ok +actionlint")
        self.assertNotIn("install", calls)

    def refuses_a_tampered_actionlint(self, uname, plat):
        out, calls = self.setup(
            uname=uname,
            curl='while [ "$1" != -o ]; do shift; done; echo tampered > "$2"')
        self.assertRegex(out, rf"running +download actionlint \S+ \({plat}\)")
        self.assertRegex(out, r"refused +actionlint download: SHA-256 is")
        self.assertRegex(out, r"missing +actionlint")
        self.assertFalse(os.path.exists(os.path.join(self.tmp, ".cargo", "bin", "actionlint")))

    def test_setup_refuses_an_actionlint_download_with_the_wrong_hash(self):
        self.refuses_a_tampered_actionlint(LINUX, "linux_amd64")

    def test_setup_refuses_a_tampered_actionlint_on_freebsd(self):
        self.refuses_a_tampered_actionlint(FREEBSD, "freebsd_amd64")

    def test_freebsd_needs_the_pinned_python_from_pkg(self):
        # uv cannot fetch Python for FreeBSD, so stage 1 stops without it.
        r, out = self.check(uname=FREEBSD, **{"python3.15": None})
        self.assertEqual(r.returncode, 1)
        self.assertIn("missing  Python 3.15, which uv runs tools/dev-setup.py with (required)\n"
                      "               sudo pkg install python315\n", out)
        self.assertNotIn("Ready.", out)

    def test_freebsd_names_pkg_packages(self):
        r, out = self.check(
            uname=FREEBSD, rsync=None, cc=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("sudo pkg install rsync", out)
        self.assertIn("sudo pkg install llvm", out)
        self.assertIn("sudo pkg install node npm", out)
        self.assertNotIn("apt install", out)
        self.assertNotIn("brew install", out)
        # Linux-only tools are not asked for.
        self.assertNotIn("musl", out)
        self.assertNotIn("nfpm", out)

    def test_root_only_hints_use_sudo(self):
        # apt and pkg need root; brew refuses it, and cargo, go and pip
        # install for the user.
        missing = dict(rsync=None, cc=None, pandoc=None,
                       python3='case "$1" in -c) exit 1 ;; *) echo "Python 3.12.3" ;; esac')
        for uname, manager in [(LINUX, "apt"), (FREEBSD, "pkg")]:
            r, out = self.check(uname=uname, **missing)
            hints = [l.strip() for l in out.splitlines() if f"{manager} install" in l]
            self.assertTrue(hints, out)
            for h in hints:
                self.assertTrue(h.startswith(f"sudo {manager} install "), h)
            self.assertNotRegex(out, r"sudo (cargo|go|brew|rustup|python3)")
        r, out = self.check(uname=MAC, **missing)
        self.assertIn("brew install rsync", out)
        self.assertNotIn("sudo", out)

    def test_install_commands_get_their_own_line(self):
        r, out = self.check(cc=None)
        lines = out.splitlines()
        i = next(n for n, l in enumerate(lines) if "C compiler" in l)
        self.assertRegex(lines[i], r"^  missing  C compiler \(cc\) \(required\)$")
        self.assertRegex(lines[i + 1], r"^ {15}(sudo apt install build-essential|xcode-select --install|sudo pkg install llvm)$")
        # Where a tool has a release binary, the script is what installs it.
        r, out = self.check(uname=LINUX)
        self.assertRegex(out, r"missing  cargo-deny \S+, for tools/ci\.sh deny \(optional\)\n"
                              r" {15}tools/dev-setup\.sh\n")
        self.assertRegex(out, r"missing  mdbook \S+, .*\n {15}tools/dev-setup\.sh\n")
        # Where it has none, cargo builds it.
        r, out = self.check(uname=RISCV)
        self.assertRegex(out, r"missing  cargo-deny \S+, for tools/ci\.sh deny \(optional\)\n"
                              r" {15}cargo install --locked cargo-deny --version \S+ --force\n")
        self.assertRegex(out, r"missing  mdbook \S+, .*\n {15}cargo install --locked mdbook --version \S+ --force\n")

    @unittest.skipUnless(os.uname().sysname == "Linux", "the packaging tools are checked on Linux only")
    def test_nfpm_is_held_to_the_ci_version(self):
        with open(os.path.join(ROOT, ".github", "scripts", "install-packaging-tools.py")) as f:
            pin = re.search(r'^NFPM_VERSION = "(\S+)"$', f.read(), re.M).group(1)
        install = rf" {{15}}go install github\.com/goreleaser/nfpm/v2/cmd/nfpm@v{re.escape(pin)}\n"
        r, out = self.check()
        self.assertRegex(out, rf"missing  nfpm {re.escape(pin)}, for the packaging tests \(optional\)\n" + install)
        r, out = self.check(nfpm="echo 0.0.1")
        self.assertRegex(out, rf"missing  nfpm {re.escape(pin)}, have 0\.0\.1, .*\n" + install)
        r, out = self.check(nfpm=f"echo {pin}")
        self.assertRegex(out, rf"ok +nfpm {re.escape(pin)}\n")

    def fuzz_nightly(self):
        with open(os.path.join(ROOT, "fuzz", "rust-toolchain.toml")) as f:
            return re.search(r'^channel = "(.*)"$', f.read(), re.M).group(1)

    def test_fuzz_nightly_is_optional_and_named(self):
        nightly = self.fuzz_nightly()
        r, out = self.check(rustup=f"""case "$1 $2" in
  "run {nightly}") exit 1 ;;
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, rf"missing  Rust {re.escape(nightly)}, for tools/ci\.sh fuzz-build \(optional\)\n"
                              rf" {{15}}rustup toolchain install {re.escape(nightly)} --profile minimal "
                              r"--component rust-src --component miri --component llvm-tools-preview\n")

    def test_fuzz_nightly_found(self):
        r, out = self.check()
        self.assertRegex(out, rf"ok +Rust {re.escape(self.fuzz_nightly())} \(fuzz/rust-toolchain\.toml\)\n")

    def test_setup_installs_the_fuzz_nightly(self):
        nightly = self.fuzz_nightly()
        log = os.path.join(self.tmp, "rustup.log")
        out, calls = self.setup(uname=LINUX, curl="exit 6", rustup=f"""echo "$*" >> {log}
case "$1 $2" in
  "run {nightly}") [ -e {log}.done ] || exit 1; echo "rustc 1.0.0-nightly" ;;
  "toolchain install") [ "$3" = {nightly} ] && : > {log}.done ;;
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  "target list") printf 'x86_64-unknown-linux-musl\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        with open(log) as f:
            self.assertIn(f"toolchain install {nightly} --profile minimal --component rust-src "
                          "--component miri --component llvm-tools-preview\n", f.read())
        self.assertRegex(out, rf"ok +Rust {re.escape(nightly)} ")

    # llvm-tools, which tools/ci.sh coverage needs on the pinned toolchain.

    def test_llvm_tools_are_optional_and_named(self):
        r, out = self.check(rustup="""case "$1 $2" in
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        self.assertEqual(r.returncode, 0, out)
        self.assertRegex(out, r"missing  llvm-tools, for tools/ci\.sh coverage \(optional\)\n"
                              r" {15}rustup component add --toolchain \S+ llvm-tools-preview\n")

    def test_llvm_tools_found(self):
        r, out = self.check()
        self.assertRegex(out, r"ok +llvm-tools, for tools/ci\.sh coverage\n")

    def test_setup_installs_llvm_tools(self):
        log = os.path.join(self.tmp, "rustup.log")
        out, calls = self.setup(uname=LINUX, curl="exit 6", rustup=f"""echo "$*" >> {log}
case "$1 $2" in
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component add") : > {log}.done ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n'; [ ! -e {log}.done ] || echo llvm-tools-x ;;
  "target list") printf 'x86_64-unknown-linux-musl\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        with open(log) as f:
            self.assertRegex(f.read(), r"(?m)^component add --toolchain \S+ llvm-tools-preview$")
        self.assertRegex(out, r"ok +llvm-tools, for tools/ci\.sh coverage\n")

    def test_old_rust_is_refused(self):
        r, out = self.check(rustup="""case "$1 $2" in
  "run "*) echo "rustc 1.80.0 (abc 2024-07-21)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("have 1.80.0", out)

    def test_typecheck_targets_are_optional_and_named(self):
        r, out = self.check(rustup="""case "$1 $2" in
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  "target list") printf 'x86_64-apple-darwin\\n' ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        self.assertEqual(r.returncode, 0, out)
        want = " ".join(t for t in typecheck_targets() if t != "x86_64-apple-darwin")
        self.assertRegex(out, rf"missing  targets {re.escape(want)}, for tools/ci\.sh typecheck \(optional\)\n"
                              rf" {{15}}rustup target add --toolchain \S+ {re.escape(want)}\n")

    def test_typecheck_targets_found(self):
        r, out = self.check()
        self.assertRegex(out, r"ok +targets for tools/ci\.sh typecheck\n")

    def test_setup_installs_the_typecheck_targets(self):
        log = os.path.join(self.tmp, "rustup.log")
        out, calls = self.setup(uname=LINUX, curl="exit 6", rustup=f"""echo "$*" >> {log}
case "$1 $2" in
  "run "*) echo "rustc 1.97.0 (abc 2026-10-30)" ;;
  "component list") printf 'rustfmt-x\\nclippy-x\\n' ;;
  "target list") [ -e {log}.done ] && printf '{TARGETS}\\n' || printf 'x86_64-unknown-linux-musl\\n' ;;
  "target add") case "$*" in *aarch64-pc-windows-msvc*) : > {log}.done ;; esac ;;
  *) echo "rustup 1.29.3" ;;
esac""")
        want = " ".join(t for t in typecheck_targets() if t != "x86_64-unknown-linux-musl")
        with open(log) as f:
            self.assertRegex(f.read(), rf"(?m)^target add --toolchain \S+ {re.escape(want)}$")
        self.assertRegex(out, r"ok +targets for tools/ci\.sh typecheck\n")


if __name__ == "__main__":
    unittest.main()
