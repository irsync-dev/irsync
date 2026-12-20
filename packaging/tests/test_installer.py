"""Tests for packaging/installer: the generator and the installer it writes.

Each test runs the installer against a fake release of three small tarballs,
with a fake uname and a PATH of only the tools the installer needs. No network.

INSTALLER_TEST_SHELL=dash runs the installer under dash instead of sh.
"""
import hashlib
import io
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BUILD = os.path.join(ROOT, "packaging", "installer", "build-installer.sh")
TEMPLATE = os.path.join(ROOT, "packaging", "installer", "irsync-installer.sh.in")
SHELL = shutil.which(os.environ.get("INSTALLER_TEST_SHELL", "sh"))

with open(os.path.join(ROOT, "packaging", "dist", "dist.toml")) as f:
    VERSION = re.search(r'^version = "([^"]+)"$', f.read(), re.M).group(1)
BASE_URL = f"https://github.com/irsync-dev/irsync/releases/download/v{VERSION}"

TARGETS = {  # target -> (uname -s, uname -m)
    "aarch64-apple-darwin": ("Darwin", "arm64"),
    "aarch64-unknown-linux-musl": ("Linux", "aarch64"),
    "x86_64-unknown-linux-musl": ("Linux", "x86_64"),
}

FILES = [".local/bin/irsync", ".local/bin/fileset",
         ".local/share/man/man1/irsync.1", ".local/share/man/man1/fileset.1",
         ".local/share/man/man5/irsync.toml.5"]
# The offline book, with the man pages as HTML inside it (ADR-0051).
BOOK = ["index.html", "man/irsync.1.html", "man/fileset.1.html", "man/irsync.toml.5.html",
        "theme/irsync.css"]
DOCS = [".local/share/doc/irsync/book/" + p for p in BOOK]
FILES += DOCS
# The shell files the installer writes for bash and zsh (ADR-0054).
SHELL_DIR = ".local/share/irsync/shell/"
SHELL_FILES = [SHELL_DIR + f for f in ("irsync.bash", "irsync.zsh", "zsh/_irsync", "zsh/_fileset")]
FILES += SHELL_FILES
# What the installer adds to a startup file, after a blank line.
NOTE = "# Added by the irsync installer; 'irsync-installer.sh --uninstall' removes it."
LINE = {sh: f"[ -f ~/.local/share/irsync/shell/irsync.{sh} ] && . ~/.local/share/irsync/shell/irsync.{sh}"
        for sh in ("bash", "zsh")}
# For fish, files of its own instead of a line.
FISH_CONF = ".config/fish/conf.d/irsync.fish"
FISH_COMPLETIONS = [".config/fish/completions/irsync.fish", ".config/fish/completions/fileset.fish"]
# Where releases before the book put the HTML man pages.
OLD_DOCS = [".local/share/doc/irsync/irsync.1.html", ".local/share/doc/irsync/fileset.1.html",
            ".local/share/doc/irsync/irsync.toml.5.html"]

# What the installer runs, besides uname, a downloader and a checksum tool.
# GNU tar runs xz to read .tar.xz; bsdtar reads it on its own.
TOOLS = ["sh", "mktemp", "rm", "rmdir", "mkdir", "cp", "mv", "chmod", "cat", "tar", "xz",
         "grep", "printf", "sleep", "tail"]

FAKE_UNAME = """#!/bin/sh
case $1 in
  -s) echo "$FAKE_UNAME_S" ;;
  -m) echo "$FAKE_UNAME_M" ;;
  *) exit 1 ;;
esac
"""

# A checksum tool that logs its name. Hashes stdin, or the file named last.
FAKE_SUM = f"""#!{sys.executable}
import hashlib, os, sys
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(os.path.basename(sys.argv[0]) + " " + " ".join(sys.argv[1:]) + "\\n")
args = [a for a in sys.argv[1:] if a not in ("-a", "256")]
data = open(args[-1], "rb").read() if args else sys.stdin.buffer.read()
print(hashlib.sha256(data).hexdigest() + "  " + (args[-1] if args else "-"))
"""

# A downloader that logs its arguments and prints the tarball named by the
# URL from FAKE_RELEASE. `--help` lists --https-only unless FAKE_NO_HTTPS_ONLY
# is set (BusyBox wget has no such flag). FAKE_FAIL makes every download fail.
FAKE_FETCHER = """#!/bin/sh
if [ "$1" = --help ]; then
  [ -n "${FAKE_NO_HTTPS_ONLY-}" ] || echo "  --https-only   only follow secure HTTPS links"
  exit 0
fi
printf '%s\\n' "$*" >> "$FAKE_LOG"
[ -z "${FAKE_FAIL-}" ] || exit 22
for a in "$@"; do
  case $a in
    https://*) exec cat "$FAKE_RELEASE/${a##*/}" ;;
  esac
done
exit 22
"""


# sysctl for the Rosetta check: prints FAKE_SYSCTL for
# `-n sysctl.proc_translated`, and fails when it is unset, as on an Intel Mac
# where the key does not exist.
FAKE_SYSCTL = """#!/bin/sh
[ "$*" = "-n sysctl.proc_translated" ] || exit 1
[ -n "${FAKE_SYSCTL-}" ] || { echo "sysctl: unknown oid" >&2; exit 1; }
echo "$FAKE_SYSCTL"
"""

# The release's irsync. With FAKE_IRSYNC_LOG set it logs where it runs from,
# whether its stdin is a terminal and its arguments; FAKE_IRSYNC_SETUP_FAIL
# makes `irsync setup` fail. `setup` says a line on stderr and prints a key
# line on stdout, as the real one does.
FAKE_IRSYNC = """#!/bin/sh
{completions}
if [ -n "${{FAKE_IRSYNC_LOG-}}" ]; then
  if [ -t 0 ]; then t=tty; else t=no-tty; fi
  printf '%s %s %s\\n' "$0" "$t" "$*" >> "$FAKE_IRSYNC_LOG"
fi
if [ "${{1-}}" = setup ] && [ -n "${{FAKE_IRSYNC_SETUP_FAIL-}}" ]; then
  echo "irsync: setup: it broke" >&2
  exit 1
fi
if [ "${{1-}}" = setup ]; then
  echo "irsync: setup: made the client identity" >&2
  echo "client FAKEID"
  exit 0
fi
echo irsync {target}
"""

# `PROG completions SHELL`, for the fake irsync and fileset: a script that
# defines and registers _PROG. FAKE_COMPLETIONS_FAIL makes it fail.
FAKE_COMPLETIONS = """if [ "${{1-}}" = completions ]; then
  [ -z "${{FAKE_COMPLETIONS_FAIL-}}" ] || exit 1
  case ${{2-}} in
    bash) printf '_{prog}() {{ :; }}\\ncomplete -F _{prog} {prog}\\n' ;;
    zsh) printf '#compdef {prog}\\n_{prog}() {{ :; }}\\n' ;;
    fish) printf 'complete -c {prog} -f\\n' ;;
    *) exit 2 ;;
  esac
  exit 0
fi"""

# Sends TERM to the shell that ran it, as a Ctrl-C or a kill would.
KILL_PARENT = """#!/bin/sh
kill -TERM $PPID
"""


def write_exe(path, body):
    with open(path, "w") as f:
        f.write(body)
    os.chmod(path, 0o755)


def make_tarball(path, target):
    """A release tarball whose irsync and fileset print their target."""
    top = f"irsync-{target}"
    members = {
        "irsync": FAKE_IRSYNC.format(
            target=target, completions=FAKE_COMPLETIONS.format(prog="irsync")),
        "fileset": "#!/bin/sh\n" + FAKE_COMPLETIONS.format(prog="fileset").replace("{{", "{").replace("}}", "}")
                   + f"\necho fileset {target}\n",
        "man/man1/irsync.1": f".TH IRSYNC 1\n.SH NAME\nirsync \\- {target}\n",
        "man/man1/fileset.1": ".TH FILESET 1\n.SH NAME\nfileset \\- test\n",
        "man/man5/irsync.toml.5": ".TH IRSYNC.TOML 5\n.SH NAME\nirsync.toml \\- test\n",
        "doc/book/index.html": f"<title>irsync {target}</title>\n",
        "doc/book/man/irsync.1.html": f"<title>irsync(1) {target}</title>\n",
        "doc/book/man/fileset.1.html": "<title>fileset(1)</title>\n",
        "doc/book/man/irsync.toml.5.html": "<title>irsync.toml(5)</title>\n",
        "doc/book/theme/irsync.css": "body {}\n",
        "README.md": "readme\n",
        "LICENSE": "license\n",
    }
    with tarfile.open(path, "w:xz") as tar:
        dirs = {top} | {f"{top}/{os.path.dirname(n)}" for n in members if "/" in n}
        dirs |= {f"{top}/man", f"{top}/doc"}
        for d in sorted(dirs):
            info = tarfile.TarInfo(d)
            info.type = tarfile.DIRTYPE
            info.mode = 0o755
            tar.addfile(info)
        for name, body in members.items():
            data = body.encode()
            info = tarfile.TarInfo(f"{top}/{name}")
            info.size = len(data)
            info.mode = 0o755 if name in ("irsync", "fileset") else 0o644
            tar.addfile(info, io.BytesIO(data))


def make_release(directory):
    """Tarballs and .sha256 files as dist writes them. Returns target -> sha."""
    shas = {}
    for target in TARGETS:
        name = f"irsync-{target}.tar.xz"
        make_tarball(os.path.join(directory, name), target)
        with open(os.path.join(directory, name), "rb") as f:
            shas[target] = hashlib.sha256(f.read()).hexdigest()
        with open(os.path.join(directory, name + ".sha256"), "w") as f:
            f.write(f"{shas[target]}  {name}\n")
    return shas


def build(distrib, out):
    return subprocess.run([BUILD, distrib, out], capture_output=True, text=True)


def read(path):
    with open(path, "rb") as f:
        return f.read()


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.root = tempfile.mkdtemp(prefix="installer-test-")
        cls.release = os.path.join(cls.root, "release")
        os.mkdir(cls.release)
        cls.shas = make_release(cls.release)
        cls.installer = os.path.join(cls.root, "irsync-installer.sh")
        r = build(cls.release, cls.installer)
        if r.returncode:
            shutil.rmtree(cls.root, ignore_errors=True)
            raise AssertionError(f"build-installer.sh failed:\n{r.stdout}{r.stderr}")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.root, ignore_errors=True)

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="installer-")
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.home = os.path.join(self.tmp, "home")
        os.mkdir(self.home)
        # Each test gets its own copy of the release, free to break.
        self.archives = os.path.join(self.tmp, "release")
        shutil.copytree(self.release, self.archives)
        self.log = os.path.join(self.tmp, "calls.log")
        self.irsync_log = os.path.join(self.tmp, "irsync.log")
        self.bindir = self.make_bindir("bin")

    def make_bindir(self, name, sums=("sha256sum", "shasum"), shell=SHELL, without=()):
        """A directory of the installer's tools; `sums` are the checksum tools in it,
        `without` are tools of TOOLS to leave out."""
        bindir = os.path.join(self.tmp, name)
        os.mkdir(bindir)
        for tool in TOOLS:
            if tool in without:
                continue
            found = shell if tool == "sh" else shutil.which(tool)
            if found:
                os.symlink(found, os.path.join(bindir, tool))
        write_exe(os.path.join(bindir, "uname"), FAKE_UNAME)
        for tool in sums:
            write_exe(os.path.join(bindir, tool), FAKE_SUM)
        return bindir

    def install(self, *args, home=None, uname=("Linux", "x86_64"), env=None,
                bindir=None, archives=True, popen=None):
        """Run the installer; `popen` holds extra arguments for subprocess.run."""
        bindir = bindir or self.bindir
        full_env = {
            "PATH": bindir,
            "HOME": home or self.home,
            # Not a real shell: bash as sh fills in a missing SHELL, and the
            # installer would run that shell to look for irsync.
            "SHELL": "/nonexistent/shell",
            "TMPDIR": self.tmp,
            "FAKE_UNAME_S": uname[0],
            "FAKE_UNAME_M": uname[1],
            "FAKE_LOG": self.log,
            "FAKE_RELEASE": self.archives,
            "FAKE_IRSYNC_LOG": self.irsync_log,
        }
        if archives:
            full_env["IRSYNC_INSTALLER_ARCHIVE_DIR"] = self.archives
        full_env.update(env or {})
        return subprocess.run([os.path.join(bindir, "sh"), self.installer, *args],
                              env=full_env, capture_output=True, text=True, **(popen or {}))

    def fake_shell(self, name, body):
        """An executable shells/NAME that logs its path and arguments, then runs BODY."""
        d = os.path.join(self.tmp, "shells")
        os.makedirs(d, exist_ok=True)
        path = os.path.join(d, name)
        write_exe(path, f'#!/bin/sh\necho "$0 $*" >> "{self.log}"\n{body}\n')
        return path

    def under_home(self, home=None):
        """Every file and symlink under HOME, relative to it."""
        home = home or self.home
        found = set()
        for d, _, names in os.walk(home):
            for n in names:
                found.add(os.path.relpath(os.path.join(d, n), home))
        return found

    def snapshot(self, home=None):
        home = home or self.home
        return {f: read(os.path.join(home, f)) for f in self.under_home(home)}

    def make_dir(self, names):
        """An unpacked release directory holding the named files. Returns its path."""
        d = os.path.join(self.tmp, "from")
        for n in names:
            path = os.path.join(d, n)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write(f"#!/bin/sh\necho {n}\n")
        return d

    def irsync_calls(self):
        """The runs of the installed irsync: "PATH TTY ARGS" each."""
        if not os.path.exists(self.irsync_log):
            return []
        with open(self.irsync_log) as f:
            return f.read().splitlines()

    def put(self, rel, body="old\n", home=None):
        path = os.path.join(home or self.home, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(body)
        return path


class GeneratorTests(Base):
    def test_fills_version_url_and_checksums(self):
        with open(self.installer) as f:
            text = f.read()
        self.assertNotRegex(text, r"@[A-Z0-9_]+@")
        self.assertIn(f"releases/download/v{VERSION}", text)
        for sha in self.shas.values():
            self.assertIn(sha, text)

    def test_template_has_every_placeholder(self):
        with open(TEMPLATE) as f:
            found = set(re.findall(r"@[A-Z0-9_]+@", f.read()))
        self.assertEqual(found, {"@VERSION@", "@BASE_URL@", "@SHA256_AARCH64_APPLE_DARWIN@",
                                 "@SHA256_AARCH64_UNKNOWN_LINUX_MUSL@",
                                 "@SHA256_X86_64_UNKNOWN_LINUX_MUSL@"})

    def test_missing_checksum_leaves_no_output(self):
        os.remove(os.path.join(self.archives, "irsync-aarch64-apple-darwin.tar.xz.sha256"))
        out = os.path.join(self.tmp, "irsync-installer.sh")
        r = build(self.archives, out)
        self.assertNotEqual(r.returncode, 0)
        self.assertFalse(os.path.exists(out))
        self.assertEqual(os.listdir(self.tmp).count("irsync-installer.sh"), 0)

    def test_malformed_checksum_leaves_no_output(self):
        for bad in ["", "not-hex  irsync-x86_64-unknown-linux-musl.tar.xz\n",
                    "abc123  irsync-x86_64-unknown-linux-musl.tar.xz\n"]:
            with open(os.path.join(self.archives,
                                   "irsync-x86_64-unknown-linux-musl.tar.xz.sha256"), "w") as f:
                f.write(bad)
            out = os.path.join(self.tmp, "irsync-installer.sh")
            r = build(self.archives, out)
            self.assertNotEqual(r.returncode, 0, repr(bad))
            self.assertFalse(os.path.exists(out), repr(bad))

    def test_failure_removes_a_stale_output(self):
        out = os.path.join(self.tmp, "irsync-installer.sh")
        self.assertEqual(build(self.archives, out).returncode, 0)
        self.assertTrue(os.path.exists(out))
        os.remove(os.path.join(self.archives, "irsync-x86_64-unknown-linux-musl.tar.xz.sha256"))
        r = build(self.archives, out)
        self.assertNotEqual(r.returncode, 0)
        self.assertFalse(os.path.exists(out))

    def test_generator_ignores_cdpath(self):
        # With CDPATH set, `cd packaging/installer` would go to the decoy and
        # print its path, and the script would read the wrong template.
        decoy = os.path.join(self.tmp, "decoy")
        os.makedirs(os.path.join(decoy, "packaging", "installer"))
        out = os.path.join(self.tmp, "irsync-installer.sh")
        r = subprocess.run(["packaging/installer/build-installer.sh", self.archives, out],
                           cwd=ROOT, env=dict(os.environ, CDPATH=decoy),
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(read(out), read(self.installer))

    def test_leaves_no_temporary_files(self):
        outdir = os.path.join(self.tmp, "out")
        os.mkdir(outdir)
        out = os.path.join(outdir, "irsync-installer.sh")
        self.assertEqual(build(self.archives, out).returncode, 0)
        os.remove(os.path.join(self.archives, "irsync-x86_64-unknown-linux-musl.tar.xz.sha256"))
        self.assertNotEqual(build(self.archives, out).returncode, 0)
        self.assertEqual(os.listdir(outdir), [])


class InstallTests(Base):
    def test_installs_five_files(self):
        r = self.install(home=self.home)
        self.assertEqual(r.returncode, 0, r.stderr)
        for f in FILES:
            self.assertTrue(os.path.isfile(os.path.join(self.home, f)), f)
        self.assertTrue(os.access(os.path.join(self.home, FILES[0]), os.X_OK))
        self.assertEqual(stat.S_IMODE(os.stat(os.path.join(self.home, FILES[0])).st_mode), 0o755)
        self.assertEqual(stat.S_IMODE(os.stat(os.path.join(self.home, FILES[1])).st_mode), 0o755)
        for f in FILES[2:]:
            self.assertEqual(stat.S_IMODE(os.stat(os.path.join(self.home, f)).st_mode), 0o644, f)
        self.assertEqual(self.under_home(), set(FILES))
        self.assertIn(f"installed irsync {VERSION}", r.stderr)
        self.assertIn("man irsync", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_each_platform_picks_its_tarball(self):
        for target, uname in TARGETS.items():
            with self.subTest(uname=uname):
                home = os.path.join(self.tmp, target)
                os.mkdir(home)
                r = self.install(home=home, uname=uname)
                self.assertEqual(r.returncode, 0, r.stderr)
                out = subprocess.run([os.path.join(home, ".local/bin/irsync")],
                                     capture_output=True, text=True).stdout
                self.assertEqual(out, f"irsync {target}\n")
        for uname in [("Linux", "arm64"), ("Linux", "amd64")]:
            with self.subTest(uname=uname):
                home = os.path.join(self.tmp, "-".join(uname))
                os.mkdir(home)
                r = self.install(home=home, uname=uname)
                self.assertEqual(r.returncode, 0, r.stderr)
                out = subprocess.run([os.path.join(home, ".local/bin/irsync")],
                                     capture_output=True, text=True).stdout
                arch = "aarch64" if uname[1] == "arm64" else "x86_64"
                self.assertEqual(out, f"irsync {arch}-unknown-linux-musl\n")

    def test_unsupported_platform(self):
        for uname in [("Linux", "riscv64"), ("Darwin", "x86_64"), ("FreeBSD", "amd64")]:
            with self.subTest(uname=uname):
                r = self.install(uname=uname)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("https://github.com/irsync-dev/irsync/releases", r.stderr)
                for target in TARGETS:
                    self.assertIn(target, r.stderr)
                self.assertEqual(self.under_home(), set())

    def test_tier3_platform_names_its_best_effort_build(self):
        for uname, target in [(("Darwin", "x86_64"), "x86_64-apple-darwin"),
                              (("FreeBSD", "amd64"), "x86_64-unknown-freebsd")]:
            with self.subTest(uname=uname):
                r = self.install(uname=uname)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn(f"irsync-{target}.tar.xz", r.stderr)
                self.assertIn('"Best-effort builds"', r.stderr)
                self.assertEqual(self.under_home(), set())
        for uname in [("Linux", "riscv64"), ("FreeBSD", "arm64")]:
            r = self.install(uname=uname)
            self.assertNotIn("Best-effort", r.stderr)

    def test_bad_checksum_changes_nothing(self):
        self.assertEqual(self.install().returncode, 0)
        before = self.snapshot()
        path = os.path.join(self.archives, "irsync-x86_64-unknown-linux-musl.tar.xz")
        make_tarball(path, "aarch64-unknown-linux-musl")  # a valid tarball, wrong bytes
        r = self.install()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("checksum", r.stderr)
        self.assertEqual(self.snapshot(), before)

    def test_missing_archive_changes_nothing(self):
        self.assertEqual(self.install().returncode, 0)
        before = self.snapshot()
        os.remove(os.path.join(self.archives, "irsync-x86_64-unknown-linux-musl.tar.xz"))
        r = self.install()
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.snapshot(), before)

    def test_fresh_home_untouched_on_failure(self):
        os.remove(os.path.join(self.archives, "irsync-x86_64-unknown-linux-musl.tar.xz"))
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(os.listdir(self.home), [])

    def test_home_with_a_space(self):
        home = os.path.join(self.tmp, "x y")
        os.mkdir(home)
        r = self.install(home=home)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(home), set(FILES))
        r = self.install("--uninstall", home=home)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(home), set())

    def test_upgrade_over_dist_install(self):
        self.put(".local/bin/irsync", "#!/bin/sh\necho old\n")
        self.put(".local/bin/fileset", "#!/bin/sh\necho old\n")
        before = self.snapshot()
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        after = self.snapshot()
        out = subprocess.run([os.path.join(self.home, ".local/bin/irsync")],
                             capture_output=True, text=True).stdout
        self.assertEqual(out, "irsync x86_64-unknown-linux-musl\n")
        self.assertNotEqual(after[".local/bin/fileset"], before[".local/bin/fileset"])
        self.assertEqual(set(after), set(FILES))

    def test_path_hint_only_when_needed(self):
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(".local/bin", r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

        home = os.path.join(self.tmp, "home2")
        os.mkdir(home)
        path = os.path.join(home, ".local", "bin") + os.pathsep + self.bindir
        r = self.install(home=home, env={"PATH": path})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn(".local/bin", r.stderr)
        self.assertEqual(self.under_home(home), set(FILES))

    def path_hint(self, name, **kwargs):
        """The advice for a startup file the installer was told not to edit."""
        home = os.path.join(self.tmp, name)
        os.mkdir(home)
        r = self.install("--no-modify-path", home=home, **kwargs)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stderr

    def test_path_hint_says_to_log_in_again_on_linux(self):
        # Most Linux systems add ~/.local/bin at login once it exists; macOS
        # does not.
        zsh = self.fake_shell("zsh", "exit 1")
        err = self.path_hint("linux", env={"SHELL": zsh})
        self.assertIn("Log out and in again first", err)
        self.assertIn("If it is still missing then, put this line in ~/.zshrc:", err)
        err = self.path_hint("mac", uname=("Darwin", "arm64"), env={"SHELL": zsh})
        self.assertNotIn("Log out", err)
        self.assertIn("is not on your PATH. To add it, put this line in ~/.zshrc:", err)

    def test_login_shell_finds_it_no_advice(self):
        sh = self.fake_shell("zsh", f'echo banner; echo "{self.home}/.local/bin/irsync"')
        r = self.install("--no-modify-path", env={"SHELL": sh})
        self.assertNotIn("not on your PATH", r.stderr)
        self.assertIn("-l -i -c command -v irsync", read(self.log).decode())

    def test_login_shell_misses_it_advice(self):
        for body in ("exit 1", "echo /usr/bin/irsync", "echo 'irsync: aliased to x'"):
            r = self.install("--no-modify-path", env={"SHELL": self.fake_shell("zsh", body)})
            self.assertIn("not on your PATH", r.stderr, body)
            self.assertIn("~/.zshrc", r.stderr, body)

    def test_own_path_is_enough(self):
        # The shell misses it, but the installer's PATH has ~/.local/bin.
        r = self.install("--no-modify-path", env={"SHELL": self.fake_shell("zsh", "exit 1"),
                              "PATH": f"{self.bindir}:{self.home}/.local/bin"})
        self.assertNotIn("not on your PATH", r.stderr)

    def test_slow_login_shell_is_cut_off(self):
        start = time.monotonic()
        r = self.install("--no-modify-path",
                         env={"SHELL": self.fake_shell("bash", "trap '' TERM; sleep 60")})
        self.assertLess(time.monotonic() - start, 20)
        self.assertEqual(r.returncode, 0)
        self.assertIn("not on your PATH", r.stderr)

    def test_nushell_probe_and_advice(self):
        sh = self.fake_shell("nu", "exit 1")
        r = self.install(env={"SHELL": sh})
        self.assertIn("-l -c which irsync | get path.0", read(self.log).decode())
        self.assertIn('$env.PATH = ($env.PATH | prepend ($env.HOME | path join ".local" "bin"))', r.stderr)
        self.assertIn("$nu.config-path", r.stderr)

    def test_csh_and_unknown_shells_are_not_run(self):
        for name in ("tcsh", "xonsh"):
            self.install(env={"SHELL": self.fake_shell(name, "exit 0")})
        self.assertNotIn("shells/", read(self.log).decode() if os.path.exists(self.log) else "")

    def test_missing_shell_binary_falls_back(self):
        r = self.install("--no-modify-path", env={"SHELL": "/nonexistent/zsh"})
        self.assertEqual(r.returncode, 0)
        self.assertIn("not on your PATH", r.stderr)

    def test_path_hint_names_the_shells_startup_file(self):
        export = '\n  export PATH="$HOME/.local/bin:$PATH"\n'
        # bash and zsh get the line that loads irsync's shell file, which
        # also turns on tab completion.
        bash = f"\n  {LINE['bash']}\n"
        # Fake shells that find nothing, so no real login shell runs.
        for name, uname, want in [
            ("zsh", "Linux", "put this line in ~/.zshrc:" + f"\n  {LINE['zsh']}\n"),
            ("bash", "Linux", "put this line in ~/.bashrc:" + bash),
            # A terminal on macOS starts a login shell.
            ("bash", "Darwin", "put this line in ~/.bash_profile:" + bash),
            ("sh", "Linux", "put this line in ~/.profile:" + export),
            ("dash", "Linux", "put this line in ~/.profile:" + export),
            ("ksh", "Linux", "put this line in ~/.profile:" + export),
            ("fish", "Linux", "run: fish_add_path ~/.local/bin\n"),
            ("tcsh", "Darwin", "put this line in ~/.cshrc:\n  set path = (~/.local/bin $path)\n"),
        ]:
            shell = self.fake_shell(name, "exit 1")
            with self.subTest(shell=name, uname=uname):
                arch = "arm64" if uname == "Darwin" else "x86_64"
                err = self.path_hint(f"{uname}-{name}",
                                     uname=(uname, arch), env={"SHELL": shell})
                self.assertIn(want, err)
                if name in ("fish", "tcsh"):
                    self.assertNotIn("export PATH", err)

    def test_path_hint_for_an_unknown_shell(self):
        err = self.path_hint("xonsh", env={"SHELL": "/usr/bin/xonsh"})
        self.assertIn("add it in your shell's startup file", err)
        self.assertIn("does not know your shell, xonsh)", err)
        self.assertIn('In sh, bash or zsh the line is:\n  export PATH="$HOME/.local/bin:$PATH"\n', err)
        # Empty, not unset: bash as sh sets a missing SHELL itself.
        err = self.path_hint("empty", env={"SHELL": ""})
        self.assertIn("SHELL is not set", err)
        self.assertIn("In sh, bash or zsh the line is:", err)

    def test_no_modify_path_is_accepted(self):
        r = self.install(env={"IRSYNC_NO_MODIFY_PATH": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_no_modify_path_flag_is_accepted(self):
        startup = [".profile", ".zshrc", ".bashrc"]
        for f in startup:
            self.put(f, f"# {f}\n")
        before = self.snapshot()
        r = self.install("--no-modify-path")
        self.assertEqual(r.returncode, 0, r.stderr)
        after = self.snapshot()
        self.assertEqual(set(after), set(FILES) | set(startup))
        for f in startup:
            self.assertEqual(after[f], before[f], f)

    def test_help_lists_no_modify_path(self):
        r = self.install("--help")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--no-modify-path", r.stdout)
        r = self.install("--no-modify-path", "--help")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--uninstall", r.stdout)
        self.assertEqual(self.under_home(), set())

    def test_rosetta_shell_gets_the_arm_build(self):
        write_exe(os.path.join(self.bindir, "sysctl"), FAKE_SYSCTL)
        r = self.install(uname=("Darwin", "x86_64"), env={"FAKE_SYSCTL": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Rosetta", r.stderr)
        out = subprocess.run([os.path.join(self.home, ".local/bin/irsync")],
                             capture_output=True, text=True).stdout
        self.assertEqual(out, "irsync aarch64-apple-darwin\n")

    def test_intel_mac_is_still_refused(self):
        write_exe(os.path.join(self.bindir, "sysctl"), FAKE_SYSCTL)
        for env in [{"FAKE_SYSCTL": "0"}, {}]:
            with self.subTest(env=env):
                r = self.install(uname=("Darwin", "x86_64"), env=env)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("https://github.com/irsync-dev/irsync/releases", r.stderr)
                self.assertNotIn("Rosetta", r.stderr)
                self.assertEqual(self.under_home(), set())

    def test_rosetta_check_only_on_darwin_x86_64(self):
        # A Linux x86_64 host with a sysctl that would say "translated".
        write_exe(os.path.join(self.bindir, "sysctl"), FAKE_SYSCTL)
        r = self.install(env={"FAKE_SYSCTL": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("Rosetta", r.stderr)
        out = subprocess.run([os.path.join(self.home, ".local/bin/irsync")],
                             capture_output=True, text=True).stdout
        self.assertEqual(out, "irsync x86_64-unknown-linux-musl\n")

    def test_man_line_mentions_path_when_hint_shown(self):
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        last = r.stderr.rstrip("\n").split("\n")[-1]
        self.assertIn("man irsync (also man fileset and man irsync.toml)", last)
        self.assertIn("PATH", last)

        home = os.path.join(self.tmp, "home2")
        os.mkdir(home)
        path = os.path.join(home, ".local", "bin") + os.pathsep + self.bindir
        r = self.install(home=home, env={"PATH": path})
        self.assertEqual(r.returncode, 0, r.stderr)
        last = r.stderr.rstrip("\n").split("\n")[-1]
        self.assertIn("man irsync (also man fileset and man irsync.toml)", last)
        self.assertNotIn("PATH", last)

    def test_home_with_trailing_slash_no_false_hint(self):
        path = os.path.join(self.home, ".local", "bin") + os.pathsep + self.bindir
        r = self.install(home=self.home + "/", env={"PATH": path})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("not on your PATH", r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_no_modify_path_edits_no_startup_file(self):
        startup = [".profile", ".zshrc", ".bashrc", ".bash_profile", ".zshenv"]
        for f in startup:
            self.put(f, f"# {f}\n")
        before = self.snapshot()
        # Fake shells: a real one, run as the login shell, may write to HOME.
        for name in ["sh", "zsh", "bash", "fish"]:
            for args, env in [(["--no-modify-path"], {}), ([], {"IRSYNC_NO_MODIFY_PATH": "1"})]:
                r = self.install(*args, env=dict(env, SHELL=self.fake_shell(name, "exit 1")))
                self.assertEqual(r.returncode, 0, r.stderr)
        after = self.snapshot()
        for f in startup:
            self.assertEqual(after[f], before[f], f)
        # fish's completions are not a startup file; its conf.d file is.
        self.assertEqual(set(after), set(FILES) | set(startup) | set(FISH_COMPLETIONS))

    def test_unknown_argument(self):
        for args in [("--frobnicate",), ("--uninstall", "--help"),
                     ("--no-modify-path", "--frobnicate"), ("--uninstall", "--uninstall")]:
            with self.subTest(args=args):
                r = self.install(*args)
                self.assertEqual(r.returncode, 2)
                self.assertIn("usage", r.stderr)
                self.assertEqual(self.under_home(), set())

    def test_help(self):
        r = self.install("--help")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--uninstall", r.stdout)
        self.assertEqual(self.under_home(), set())

    def test_checksum_with_sha256sum(self):
        bindir = self.make_bindir("bin-sha256sum", sums=["sha256sum"])
        r = self.install(bindir=bindir)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(read(self.log).startswith(b"sha256sum"))

    def test_checksum_with_shasum(self):
        bindir = self.make_bindir("bin-shasum", sums=["shasum"])
        r = self.install(bindir=bindir)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(read(self.log).startswith(b"shasum -a 256"))

    def test_no_checksum_tool(self):
        bindir = self.make_bindir("bin-nosum", sums=[])
        r = self.install(bindir=bindir)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("sha256sum", r.stderr)
        self.assertEqual(self.under_home(), set())

    def test_tar_without_xz(self):
        bindir = self.make_bindir("bin-oldtar")
        os.remove(os.path.join(bindir, "tar"))
        write_exe(os.path.join(bindir, "tar"),
                  "#!/bin/sh\necho 'tar: invalid option -- J' >&2\nexit 1\n")
        r = self.install(bindir=bindir)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("xz", r.stderr)
        self.assertEqual(self.under_home(), set())


@unittest.skipIf(os.geteuid() == 0, "root can write to a 0555 directory")
class UnwritableTests(Base):
    """A target directory the installer cannot write to."""

    def lock(self, rel):
        """Create HOME/rel and make it read-only for the rest of the test."""
        path = os.path.join(self.home, rel)
        os.makedirs(path, exist_ok=True)
        os.chmod(path, 0o555)
        # Cleanups run last first, so this runs before setUp's rmtree.
        self.addCleanup(os.chmod, path, 0o755)
        return path

    def test_unwritable_share_installs_the_programs_only(self):
        self.lock(".local/share")
        man1 = os.path.join(self.home, ".local/share/man/man1")
        on_path = os.path.join(self.home, ".local", "bin") + os.pathsep + self.bindir
        for env in [None, {"PATH": on_path}]:
            with self.subTest(env=env):
                r = self.install(env=env)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(self.under_home(), set(FILES[:2]))
                self.assertIn(man1, r.stderr)
                self.assertIn("manual pages were not installed", r.stderr)
                self.assertNotIn("man irsync", r.stderr)
                self.assertIn(f"installed irsync {VERSION}", r.stderr)

    def test_one_unwritable_man_dir_skips_every_page(self):
        man5 = self.lock(".local/share/man/man5")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES[:2] + DOCS + SHELL_FILES))
        self.assertIn(man5, r.stderr)
        self.assertIn("manual pages were not installed", r.stderr)
        self.assertNotIn("man irsync", r.stderr)

    def test_unwritable_doc_dir_skips_only_the_book(self):
        doc = self.lock(".local/share/doc/irsync")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES[:5] + SHELL_FILES))
        self.assertIn(doc, r.stderr)
        self.assertIn("the book was not installed", r.stderr)
        self.assertIn("man irsync", r.stderr)

    def test_unwritable_bin_changes_nothing(self):
        for f in FILES:
            self.put(f)
        bindir = self.lock(".local/bin")
        before = self.snapshot()
        r = self.install()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(bindir, r.stderr)
        self.assertNotIn("installed irsync", r.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual([n for n in os.listdir(self.tmp) if n.startswith("irsync-installer.")], [])

    def test_unwritable_bin_with_from_changes_nothing(self):
        for f in FILES:
            self.put(f)
        self.lock(".local/bin")
        d = os.path.join(self.tmp, "from")
        os.makedirs(d)
        with open(os.path.join(d, "irsync"), "w") as f:
            f.write("#!/bin/sh\n")
        before = self.snapshot()
        r = self.install("--from", d, archives=False)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(self.snapshot(), before)

    def test_unwritable_bin_in_a_fresh_home_installs_no_pages(self):
        self.lock(".local/bin")
        r = self.install()
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.under_home(), set())
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share")))


class FromDirTests(Base):
    """--from DIR: install from an unpacked release directory."""

    ALL = ["irsync", "fileset", "man/man1/irsync.1", "man/man1/fileset.1",
           "man/man5/irsync.toml.5"] + ["doc/book/" + p for p in BOOK]

    def test_from_installs_every_file(self):
        r = self.install("--from", self.make_dir(self.ALL), archives=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))
        self.assertTrue(os.access(os.path.join(self.home, ".local/bin/irsync"), os.X_OK))

    def test_from_irsync_only(self):
        r = self.install("--from", self.make_dir(["irsync"]), archives=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), {".local/bin/irsync"} | set(SHELL_FILES[:3]))
        self.assertIn("fileset", r.stderr)
        self.assertIn("manual pages", r.stderr)

    def test_from_some_pages_installs_no_pages(self):
        r = self.install("--from", self.make_dir(["irsync", "man/man1/irsync.1"]),
                         archives=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), {".local/bin/irsync"} | set(SHELL_FILES[:3]))

    def test_from_a_book_without_its_man_pages_installs_none(self):
        r = self.install("--from", self.make_dir(self.ALL[:6]), archives=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES[:5] + SHELL_FILES))
        self.assertIn("without the book", r.stderr)

    def test_from_without_the_book_still_removes_the_old_pages(self):
        # irsync pair sends no book; the pages of releases before it go anyway.
        for f in OLD_DOCS:
            self.put(f)
        r = self.install("--from", self.make_dir(self.ALL[:5]), archives=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES[:5] + SHELL_FILES))
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share/doc/irsync")))

    def test_from_without_irsync_changes_nothing(self):
        r = self.install("--from", self.make_dir(["fileset"]), archives=False)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(self.under_home(), set())

    def test_from_needs_no_tools_and_no_platform(self):
        # No tar, xz or checksum tool on PATH, and an unsupported platform.
        r = self.install("--from", self.make_dir(self.ALL), archives=False,
                         uname=("SunOS", "sparc"),
                         bindir=self.make_bindir("bare", sums=(), without=("tar", "xz")))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_from_empty_value_is_a_usage_error(self):
        r = self.install("--from", "", archives=False)
        self.assertEqual(r.returncode, 2)
        self.assertIn("usage:", r.stderr)
        self.assertEqual(self.under_home(), set())

    def test_from_usage_errors(self):
        d = self.make_dir(self.ALL)
        for args, code in [(["--from"], 2), (["--from", "/nonexistent"], 1),
                           (["--from", d, "--uninstall"], 2), (["--from", d, "--help"], 2)]:
            with self.subTest(args=args):
                self.assertEqual(self.install(*args, archives=False).returncode, code)
        self.assertEqual(self.under_home(), set())


class CompatibilityTests(Base):
    """What dist's installer took: its flags, and its install directory variables."""

    INSTALL_DIR_VARS = ["IRSYNC_INSTALL_DIR", "CARGO_DIST_FORCE_INSTALL_DIR",
                        "IRSYNC_UNMANAGED_INSTALL"]

    def test_quiet_and_verbose_are_accepted(self):
        for args in [("-q",), ("--quiet",), ("-v",), ("--verbose",), ("-qv",),
                     ("--quiet", "--no-modify-path", "-v")]:
            with self.subTest(args=args):
                home = os.path.join(self.tmp, "home-" + "".join(args))
                os.mkdir(home)
                r = self.install(*args, home=home)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(self.under_home(home), set(FILES))

    def test_short_help(self):
        for args in [("-h",), ("-qh",), ("--quiet", "-h")]:
            with self.subTest(args=args):
                r = self.install(*args)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("--uninstall", r.stdout)
                self.assertEqual(self.under_home(), set())

    def test_help_lists_the_ignored_flags(self):
        r = self.install("--help")
        self.assertEqual(r.returncode, 0, r.stderr)
        for flag in ["--quiet", "--verbose", "--no-modify-path", "-h"]:
            self.assertIn(flag, r.stdout)

    def test_bad_short_flags(self):
        for args in [("-x",), ("-qx",), ("-",), ("--quiet=1",), ("-h", "--uninstall"),
                     ("--help", "-h")]:
            with self.subTest(args=args):
                r = self.install(*args)
                self.assertEqual(r.returncode, 2)
                self.assertIn("usage", r.stderr)
                self.assertEqual(self.under_home(), set())

    def test_install_dir_variables_are_refused(self):
        write_exe(os.path.join(self.bindir, "curl"), FAKE_FETCHER)
        for var in self.INSTALL_DIR_VARS:
            with self.subTest(var=var):
                elsewhere = os.path.join(self.tmp, "elsewhere")
                r = self.install(archives=False, env={var: elsewhere})
                self.assertEqual(r.returncode, 1)
                self.assertIn(var, r.stderr)
                self.assertIn("~/.local", r.stderr)
                self.assertEqual(os.listdir(self.home), [])
                self.assertFalse(os.path.exists(elsewhere))
                self.assertFalse(os.path.exists(self.log), "nothing may be downloaded")

    def test_empty_install_dir_variables_are_fine(self):
        r = self.install(env={var: "" for var in self.INSTALL_DIR_VARS})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_install_dir_variables_do_not_block_help_or_uninstall(self):
        self.assertEqual(self.install().returncode, 0)
        for var in self.INSTALL_DIR_VARS:
            with self.subTest(var=var):
                r = self.install("--help", env={var: "/elsewhere"})
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("--uninstall", r.stdout)
        r = self.install("--uninstall", env={var: "/elsewhere" for var in self.INSTALL_DIR_VARS})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set())


class KillTests(Base):
    def shells(self):
        found = [("sh", shutil.which("sh"))]
        if shutil.which("dash"):
            found.append(("dash", shutil.which("dash")))
        return found

    def temp_dirs(self):
        return [n for n in os.listdir(self.tmp) if n.startswith("irsync-installer.")]

    def test_login_probe_under_each_shell(self):
        # The probe's cap must work even when the login shell ignores TERM, as
        # interactive shells do.
        for name, shell in self.shells():
            with self.subTest(shell=name):
                bindir = self.make_bindir(f"bin-probe-{name}", shell=shell)
                found = self.fake_shell("zsh", f'echo "{self.home}/.local/bin/irsync"')
                r = self.install("--no-modify-path", bindir=bindir, env={"SHELL": found})
                self.assertNotIn("not on your PATH", r.stderr)
                start = time.monotonic()
                slow = self.fake_shell("bash", "trap '' TERM; sleep 60")
                r = self.install("--no-modify-path", bindir=bindir, env={"SHELL": slow})
                self.assertLess(time.monotonic() - start, 20)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("not on your PATH", r.stderr)
                self.assertEqual(self.temp_dirs(), [])

    def test_killed_install_leaves_no_temp_files(self):
        for name, shell in self.shells():
            with self.subTest(shell=name):
                bindir = self.make_bindir(f"bin-kill-{name}", shell=shell)
                write_exe(os.path.join(bindir, "curl"), KILL_PARENT)
                r = self.install(bindir=bindir, archives=False)
                self.assertNotEqual(r.returncode, 0)
                self.assertEqual(self.temp_dirs(), [])
                self.assertEqual(os.listdir(self.home), [])

    def test_killed_while_placing_leaves_no_part_file(self):
        # A chmod that kills the shell: the first file has been copied to its
        # temporary name in ~/.local/bin but not yet renamed.
        for name, shell in self.shells():
            with self.subTest(shell=name):
                home = os.path.join(self.tmp, f"home-{name}")
                os.mkdir(home)
                bindir = self.make_bindir(f"bin-chmod-{name}", shell=shell)
                os.remove(os.path.join(bindir, "chmod"))
                write_exe(os.path.join(bindir, "chmod"),
                          KILL_PARENT + f'exec {shutil.which("chmod")} "$@"\n')
                r = self.install(bindir=bindir, home=home)
                self.assertNotEqual(r.returncode, 0)
                self.assertEqual(self.temp_dirs(), [])
                self.assertEqual(self.under_home(home), set())


    def test_killed_while_swapping_the_book_keeps_the_old_one(self):
        # An mv that kills the shell as the new book is about to take the
        # old one's place: the old book has been moved aside by then.
        book = ".local/share/doc/irsync/book/index.html"
        for name, shell in self.shells():
            with self.subTest(shell=name):
                home = os.path.join(self.tmp, f"home-swap-{name}")
                os.mkdir(home)
                self.put(book, "old book\n", home=home)
                bindir = self.make_bindir(f"bin-mv-{name}", shell=shell)
                os.remove(os.path.join(bindir, "mv"))
                write_exe(os.path.join(bindir, "mv"),
                          '#!/bin/sh\ncase "$2" in */.book.irsync-installer.*) kill -TERM $PPID; exit 1;; esac\n'
                          + f'exec {shutil.which("mv")} "$@"\n')
                r = self.install(bindir=bindir, home=home)
                self.assertNotEqual(r.returncode, 0)
                self.assertEqual(self.temp_dirs(), [])
                self.assertEqual(read(os.path.join(home, book)), b"old book\n")
                doc = os.path.join(home, ".local/share/doc/irsync")
                self.assertEqual(sorted(os.listdir(doc)), ["book"])


class TerminalTests(Base):
    """The login shell probe saves the terminal's settings with stty and puts
    them back, and never fails the install over it."""

    def in_terminal(self):
        """subprocess.run arguments that give the installer a new pseudo
        terminal as its controlling terminal. Returns them and the terminal's
        master side, which still reads its settings after macOS revokes the
        slave side when the installer exits."""
        import fcntl
        import pty
        import termios
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)

        def take_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        return {"stdin": slave, "preexec_fn": take_terminal}, master

    def test_no_terminal_and_a_failing_stty(self):
        write_exe(os.path.join(self.bindir, "stty"), "#!/bin/sh\nexit 1\n")
        sh = self.fake_shell("zsh", "exit 1")
        r = self.install("--no-modify-path", env={"SHELL": sh},
                         popen={"start_new_session": True, "stdin": subprocess.DEVNULL})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_terminal_and_a_failing_stty(self):
        write_exe(os.path.join(self.bindir, "stty"), "#!/bin/sh\nexit 1\n")
        popen, _ = self.in_terminal()
        r = self.install("--no-modify-path", env={"SHELL": self.fake_shell("zsh", "exit 1")},
                         popen=popen)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_echo_is_back_after_a_killed_login_shell(self):
        # A startup file that turns echo off to ask for a passphrase, then
        # hangs until the probe kills it.
        import termios
        stty = shutil.which("stty")
        os.symlink(stty, os.path.join(self.bindir, "stty"))
        popen, tty = self.in_terminal()
        sh = self.fake_shell("bash", f"trap '' TERM; {stty} -echo </dev/tty; sleep 60")
        r = self.install("--no-modify-path", env={"SHELL": sh}, popen=popen)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(termios.tcgetattr(tty)[3] & termios.ECHO, "echo is still off")

# No controlling terminal, stdin from /dev/null: CI, or ssh without a tty.
DETACHED = {"start_new_session": True, "stdin": subprocess.DEVNULL}


class SetupTests(Base):
    """The installer ends by running the newly placed `irsync setup`."""

    def home_irsync(self):
        return os.path.join(self.home, ".local/bin/irsync")

    def test_runs_setup_from_its_new_place(self):
        r = self.install(popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        # What setup says goes to stderr, like all the installer says; its
        # key lines are dropped.
        self.assertEqual(r.stdout, "")
        self.assertIn("irsync: setup: made the client identity", r.stderr)
        self.assertNotIn("FAKEID", r.stderr)
        self.assertEqual(self.irsync_calls(), [f"{self.home_irsync()} no-tty setup"])
        self.assertEqual(self.under_home(), set(FILES))

    def test_passes_the_setup_flags_through(self):
        r = self.install("--client=no", "--daemon=yes", "--yes", "--no-service",
                         popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(), [
            f"{self.home_irsync()} no-tty setup --client=no --daemon=yes --yes --no-service"])

    def test_takes_a_value_as_the_next_argument_too(self):
        r = self.install("--client", "yes", "--daemon", "no", popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(),
                         [f"{self.home_irsync()} no-tty setup --client=yes --daemon=no"])

    def test_a_bad_value_changes_nothing(self):
        for args in [("--client=maybe",), ("--daemon=",), ("--daemon",), ("--client", "1")]:
            with self.subTest(args=args):
                r = self.install(*args, popen=DETACHED)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertIn("usage:", r.stderr)
                self.assertEqual(self.under_home(), set())
                self.assertEqual(self.irsync_calls(), [])

    def test_setup_flags_only_go_with_an_install(self):
        for args in [("--uninstall", "--yes"), ("--daemon=no", "--uninstall"),
                     ("--help", "--no-service")]:
            with self.subTest(args=args):
                r = self.install(*args, popen=DETACHED)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertEqual(self.irsync_calls(), [])

    def test_help_lists_the_setup_flags(self):
        r = self.install("--help")
        self.assertEqual(r.returncode, 0, r.stderr)
        for flag in ["--client=yes|no", "--daemon=yes|no", "--yes", "--no-service"]:
            self.assertIn(flag, r.stdout)
        self.assertIn("irsync setup", r.stdout)

    def test_a_failed_setup_fails_the_install_and_keeps_the_files(self):
        r = self.install(popen=DETACHED, env={"FAKE_IRSYNC_SETUP_FAIL": "1"})
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))
        self.assertIn("setup: it broke", r.stderr)
        self.assertIn("~/.local/bin/irsync setup", r.stderr)
        self.assertNotIn("installed irsync", r.stderr)

    def test_from_runs_setup_with_its_flags(self):
        d = self.make_dir(FromDirTests.ALL)
        write_exe(os.path.join(d, "irsync"), FAKE_IRSYNC.format(
            target="from", completions=FAKE_COMPLETIONS.format(prog="irsync")))
        r = self.install("--from", d, "--client=no", "--daemon=yes", "--yes",
                         archives=False, popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(), [
            f"{self.home_irsync()} no-tty setup --client=no --daemon=yes --yes"])

    def test_curl_pipe_sh_asks_on_the_terminal(self):
        # stdin is the script, as under curl | sh, but there is a terminal:
        # setup gets it, so it can ask.
        import fcntl
        import pty
        import termios
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)

        def take_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        r = self.install(popen={"stdin": subprocess.DEVNULL, "preexec_fn": take_terminal})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(), [f"{self.home_irsync()} tty setup"])

    def test_uninstall_stops_the_daemon_first(self):
        self.assertEqual(self.install(popen=DETACHED).returncode, 0)
        os.remove(self.irsync_log)
        r = self.install("--uninstall", popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        # --client=no too, so a machine without a key gets none made.
        self.assertEqual(self.irsync_calls(),
                         [f"{self.home_irsync()} no-tty setup --client=no --daemon=no"])
        self.assertEqual(self.under_home(), set())

    def test_uninstall_asks_nothing_on_a_terminal(self):
        self.assertEqual(self.install(popen=DETACHED).returncode, 0)
        os.remove(self.irsync_log)
        popen, _ = TerminalTests.in_terminal(self)
        r = self.install("--uninstall", popen=popen)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(),
                         [f"{self.home_irsync()} no-tty setup --client=no --daemon=no"])

    def test_uninstall_goes_on_when_setup_fails(self):
        self.assertEqual(self.install(popen=DETACHED).returncode, 0)
        r = self.install("--uninstall", popen=DETACHED, env={"FAKE_IRSYNC_SETUP_FAIL": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("setup: it broke", r.stderr)
        self.assertIn("warning:", r.stderr)
        self.assertEqual(self.under_home(), set())

    def test_uninstall_without_irsync_runs_nothing(self):
        self.put(".local/share/man/man1/irsync.1")
        r = self.install("--uninstall", popen=DETACHED)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.irsync_calls(), [])
        self.assertEqual(self.under_home(), set())


class UninstallTests(Base):
    def test_upgrade_removes_the_old_html_pages(self):
        for f in OLD_DOCS:
            self.put(f)
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    LEFTOVERS = [".local/share/doc/irsync/.book.irsync-installer-old.99/index.html",
                 ".local/share/doc/irsync/.book.irsync-installer.99/index.html"]

    def test_install_removes_what_a_killed_upgrade_left(self):
        # A kill the installer cannot trap (SIGKILL, a power cut) leaves the
        # copies place_tree made beside the book.
        for f in self.LEFTOVERS:
            self.put(f)
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))

    def test_uninstall_removes_what_a_killed_upgrade_left(self):
        for f in FILES + self.LEFTOVERS:
            self.put(f)
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set())
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share/doc/irsync")))

    def test_install_replaces_the_whole_book(self):
        self.put(".local/share/doc/irsync/book/gone.html")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set(FILES))
        self.assertIn(".local/share/doc/irsync/book", r.stderr)

    def test_uninstall_removes_an_old_install_too(self):
        for f in FILES[:5] + OLD_DOCS:
            self.put(f)
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set())
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share/doc/irsync")))

    def test_removes_what_install_placed(self):
        self.assertEqual(self.install().returncode, 0)
        self.put(".config/irsync/irsync.toml", "# config\n")
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), {".config/irsync/irsync.toml"})
        # The site's short address, not the .html one it redirects.
        self.assertRegex(r.stderr, r"https://irsync\.org/book/how-to/clean-up(?!\.html)")
        self.assertIn("~/.config/irsync", r.stderr)
        self.assertIn("~/.local/state/irsync", r.stderr)
        # Directories stay, except irsync's own HTML folder once it is empty.
        self.assertTrue(os.path.isdir(os.path.join(self.home, ".local/share/man/man1")))
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share/doc/irsync")))

    def test_safe_to_run_twice_and_on_a_clean_home(self):
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(os.listdir(self.home), [])
        self.assertEqual(self.install().returncode, 0)
        for _ in range(2):
            r = self.install("--uninstall")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.under_home(), set())

    def test_leaves_other_files_alone(self):
        self.assertEqual(self.install().returncode, 0)
        self.put(".local/bin/other", "x\n")
        self.put(".local/share/man/man1/other.1", "x\n")
        self.assertEqual(self.install("--uninstall").returncode, 0)
        self.assertEqual(self.under_home(),
                         {".local/bin/other", ".local/share/man/man1/other.1"})

    def test_needs_no_archive_and_no_supported_platform(self):
        self.assertEqual(self.install().returncode, 0)
        os.remove(self.log)
        for fetcher in ["curl", "wget"]:
            write_exe(os.path.join(self.bindir, fetcher), FAKE_FETCHER)
        r = self.install("--uninstall", uname=("Linux", "riscv64"), archives=False,
                         env={"FAKE_FAIL": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), set())
        self.assertFalse(os.path.exists(self.log), "nothing may run a download or a checksum")

    def test_no_modify_path_with_uninstall(self):
        for args in [("--no-modify-path", "--uninstall"), ("--uninstall", "--no-modify-path")]:
            with self.subTest(args=args):
                self.assertEqual(self.install().returncode, 0)
                r = self.install(*args)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("removed", r.stderr)
                self.assertEqual(self.under_home(), set())


class StartupFileTests(Base):
    """The line the installer adds to the login shell's startup file, and the
    files it loads (ADR-0054)."""

    def as_shell(self, name, *args, uname=("Linux", "x86_64"), env=None):
        """Install with a fake login shell NAME that finds nothing."""
        return self.install(*args, uname=uname,
                            env=dict(env or {}, SHELL=self.fake_shell(name, "exit 1")))

    def added(self, sh):
        return f"\n{NOTE}\n{LINE[sh]}\n"

    def test_bash_line_goes_into_bashrc_on_linux(self):
        self.put(".bashrc", "# mine\n")
        r = self.as_shell("bash")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(read(os.path.join(self.home, ".bashrc")).decode(),
                         "# mine\n" + self.added("bash"))
        self.assertIn("~/.bashrc", r.stderr)
        self.assertIn("new terminal", r.stderr)
        self.assertNotIn("not on your PATH", r.stderr)
        # The probe of the login shell is not needed.
        self.assertNotIn("-l -i -c", read(self.log).decode() if os.path.exists(self.log) else "")

    def test_bash_line_goes_into_bash_profile_on_macos(self):
        r = self.as_shell("bash", uname=("Darwin", "arm64"))
        self.assertEqual(r.returncode, 0, r.stderr)
        # A missing file is made, holding only the two lines.
        self.assertEqual(read(os.path.join(self.home, ".bash_profile")).decode(),
                         f"{NOTE}\n{LINE['bash']}\n")
        self.assertFalse(os.path.exists(os.path.join(self.home, ".bashrc")))

    def test_zsh_line_goes_into_zshrc_or_zdotdir(self):
        r = self.as_shell("zsh")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(LINE["zsh"], read(os.path.join(self.home, ".zshrc")).decode())
        zdot = os.path.join(self.tmp, "zdot")
        os.mkdir(zdot)
        home = os.path.join(self.tmp, "home-zdot")
        os.mkdir(home)
        r = self.install(home=home, env={"SHELL": self.fake_shell("zsh", "exit 1"), "ZDOTDIR": zdot})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(LINE["zsh"], read(os.path.join(zdot, ".zshrc")).decode())
        self.assertFalse(os.path.exists(os.path.join(home, ".zshrc")))

    def test_installing_twice_adds_the_line_once(self):
        for _ in range(2):
            self.assertEqual(self.as_shell("zsh").returncode, 0)
        self.assertEqual(read(os.path.join(self.home, ".zshrc")).decode().count(LINE["zsh"]), 1)

    def test_file_without_a_last_newline(self):
        self.put(".bashrc", "alias ll='ls -l'")
        self.assertEqual(self.as_shell("bash").returncode, 0)
        self.assertEqual(read(os.path.join(self.home, ".bashrc")).decode(),
                         "alias ll='ls -l'\n" + self.added("bash"))

    def test_a_linked_startup_file_stays_a_link(self):
        target = self.put("dotfiles/bashrc", "# mine\n")
        os.symlink(target, os.path.join(self.home, ".bashrc"))
        self.assertEqual(self.as_shell("bash").returncode, 0)
        self.assertTrue(os.path.islink(os.path.join(self.home, ".bashrc")))
        self.assertEqual(read(target).decode(), "# mine\n" + self.added("bash"))
        self.assertEqual(self.install("--uninstall").returncode, 0)
        self.assertTrue(os.path.islink(os.path.join(self.home, ".bashrc")))
        self.assertEqual(read(target).decode(), "# mine\n")

    def test_unwritable_startup_file_warns_and_gives_the_line(self):
        path = self.put(".zshrc", "# mine\n")
        os.chmod(path, 0o444)
        if os.access(path, os.W_OK):
            self.skipTest("root can write to a 0444 file")
        r = self.as_shell("zsh")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(read(path), b"# mine\n")
        self.assertIn(LINE["zsh"], r.stderr)

    def test_other_shells_get_no_line(self):
        for name in ["sh", "dash", "ksh", "tcsh", "nu"]:
            self.assertEqual(self.as_shell(name).returncode, 0)
        self.assertEqual(self.under_home(), set(FILES))

    def test_shell_files_hold_the_completion_of_both_programs(self):
        self.assertEqual(self.as_shell("bash").returncode, 0)
        bash = read(os.path.join(self.home, SHELL_DIR, "irsync.bash")).decode()
        self.assertIn("complete -F _irsync irsync", bash)
        self.assertIn("complete -F _fileset fileset", bash)
        zsh = os.path.join(self.home, SHELL_DIR, "zsh")
        self.assertEqual(read(os.path.join(zsh, "_irsync")).decode(), "#compdef irsync\n_irsync() { :; }\n")
        self.assertTrue(read(os.path.join(zsh, "_fileset")).decode().startswith("#compdef fileset"))

    def test_failed_completions_still_give_path(self):
        r = self.as_shell("bash", env={"FAKE_COMPLETIONS_FAIL": "1"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("warning", r.stderr)
        bash = read(os.path.join(self.home, SHELL_DIR, "irsync.bash")).decode()
        self.assertIn(".local/bin", bash)
        self.assertNotIn("complete -F", bash)
        self.assertIn(LINE["bash"], read(os.path.join(self.home, ".bashrc")).decode())

    @unittest.skipUnless(shutil.which("bash"), "needs bash")
    def test_bash_finds_irsync_and_completes_it(self):
        self.assertEqual(self.as_shell("bash").returncode, 0)
        r = subprocess.run([shutil.which("bash"), "--norc", "--noprofile", "-c",
                            '. ~/.bashrc; command -v irsync; complete -p irsync fileset'],
                           env={"HOME": self.home, "PATH": "/usr/bin:/bin"},
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"{self.home}/.local/bin/irsync\n", r.stdout)
        self.assertIn("complete -F _irsync irsync", r.stdout)
        self.assertIn("complete -F _fileset fileset", r.stdout)

    @unittest.skipUnless(shutil.which("zsh"), "needs zsh")
    def test_zsh_finds_irsync_and_completes_it(self):
        self.assertEqual(self.as_shell("zsh").returncode, 0)
        zsh = shutil.which("zsh")
        env = {"HOME": self.home, "PATH": "/usr/bin:/bin"}
        # With compinit run before the line, as oh-my-zsh and most setups do.
        r = subprocess.run([zsh, "-f", "-c", "autoload -Uz compinit; compinit -u -D; "
                            ". ~/.zshrc; whence -p irsync; print $_comps[irsync] $_comps[fileset]"],
                           env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, f"{self.home}/.local/bin/irsync\n_irsync _fileset\n")
        # Without compinit: PATH works, and nothing fails.
        r = subprocess.run([zsh, "-f", "-c", ". ~/.zshrc; whence -p irsync"],
                           env=env, capture_output=True, text=True)
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        self.assertEqual(r.stdout, f"{self.home}/.local/bin/irsync\n")

    def test_fish_gets_files_of_its_own(self):
        self.put(".config/fish/config.fish", "# mine\n")
        before = read(os.path.join(self.home, ".config/fish/config.fish"))
        r = self.as_shell("fish")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(read(os.path.join(self.home, ".config/fish/config.fish")), before)
        conf = read(os.path.join(self.home, FISH_CONF)).decode()
        self.assertIn(".local/bin", conf)
        self.assertIn("complete -c irsync", read(os.path.join(self.home, FISH_COMPLETIONS[0])).decode())
        self.assertIn("complete -c fileset", read(os.path.join(self.home, FISH_COMPLETIONS[1])).decode())
        self.assertNotIn("not on your PATH", r.stderr)
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.under_home(), {".config/fish/config.fish"})

    def test_fish_files_of_the_users_own_stay(self):
        mine = [FISH_CONF] + FISH_COMPLETIONS
        for f in mine:
            self.put(f, "# mine\n")
        self.assertEqual(self.as_shell("fish").returncode, 0)
        self.assertEqual(self.install("--uninstall").returncode, 0)
        for f in mine:
            self.assertEqual(read(os.path.join(self.home, f)), b"# mine\n", f)

    def test_uninstall_restores_each_startup_file(self):
        bodies = {".bashrc": "# bash\n\nexport A=1\n", ".zshrc": "# zsh\n",
                  ".bash_profile": ". ~/.bashrc\n"}
        for f, body in bodies.items():
            self.put(f, body)
        self.assertEqual(self.as_shell("bash").returncode, 0)
        self.assertEqual(self.as_shell("zsh").returncode, 0)
        self.assertEqual(self.as_shell("bash", uname=("Darwin", "arm64")).returncode, 0)
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        for f, body in bodies.items():
            self.assertEqual(read(os.path.join(self.home, f)).decode(), body, f)
        self.assertEqual(self.under_home(), set(bodies))
        self.assertFalse(os.path.exists(os.path.join(self.home, ".local/share/irsync")))

    def test_uninstall_removes_a_startup_file_it_made(self):
        self.assertEqual(self.as_shell("zsh").returncode, 0)
        self.assertEqual(self.install("--uninstall").returncode, 0)
        self.assertEqual(self.under_home(), set())

    def test_uninstall_leaves_a_line_without_its_note(self):
        self.assertEqual(self.as_shell("bash").returncode, 0)
        path = os.path.join(self.home, ".bashrc")
        with open(path, "w") as f:
            f.write(f"# mine\n{LINE['bash']}\n")
        r = self.install("--uninstall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(read(path).decode(), f"# mine\n{LINE['bash']}\n")
        self.assertIn("~/.bashrc", r.stderr)


class ShellTests(Base):
    def test_truncated_script_does_nothing(self):
        with open(self.installer) as f:
            lines = f.read().rstrip("\n").split("\n")
        self.assertEqual(lines[-1], 'main "$@"')
        env = {
            "PATH": self.bindir,
            "SHELL": "/nonexistent/shell",
            "TMPDIR": self.tmp,
            "FAKE_UNAME_S": "Linux",
            "FAKE_UNAME_M": "x86_64",
            "FAKE_LOG": self.log,
            "IRSYNC_INSTALLER_ARCHIVE_DIR": self.archives,
        }
        sh = os.path.join(self.bindir, "sh")
        for n in range(1, len(lines) + 1):
            home = os.path.join(self.tmp, f"home-{n}")
            os.mkdir(home)
            part = "\n".join(lines[:n]) + "\n"
            r = subprocess.run([sh, "-s"], input=part, env=dict(env, HOME=home),
                               capture_output=True, text=True)
            if n < len(lines):
                # A syntax error on stderr is fine; installing anything is not.
                self.assertEqual(os.listdir(home), [], f"cut after line {n}")
                self.assertNotIn("installed", r.stderr, f"cut after line {n}")
            else:
                # The whole script does install, so the check above means something.
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(self.under_home(home), set(FILES))

    def test_posix_sh(self):
        for script in [self.installer, BUILD]:
            subprocess.run(["sh", "-n", script], check=True)
            dash = shutil.which("dash")
            if dash:
                subprocess.run([dash, "-n", script], check=True)

    def fetch_with(self, fetcher, extra_env=None):
        write_exe(os.path.join(self.bindir, fetcher), FAKE_FETCHER)
        return self.install(archives=False, env=extra_env)

    def test_downloads_are_https_only(self):
        url = f"{BASE_URL}/irsync-x86_64-unknown-linux-musl.tar.xz"
        r = self.fetch_with("curl")
        self.assertEqual(r.returncode, 0, r.stderr)
        calls = read(self.log).decode().splitlines()
        curl = [c for c in calls if url in c]
        self.assertEqual(len(curl), 1, calls)
        self.assertIn("--proto =https", curl[0])
        self.assertIn("--tlsv1.2", curl[0])
        self.assertEqual(self.under_home(), set(FILES))

    def test_wget_downloads_are_https_only(self):
        url = f"{BASE_URL}/irsync-x86_64-unknown-linux-musl.tar.xz"
        r = self.fetch_with("wget")
        self.assertEqual(r.returncode, 0, r.stderr)
        calls = [c for c in read(self.log).decode().splitlines() if url in c]
        self.assertEqual(len(calls), 1)
        self.assertIn("--https-only", calls[0])
        self.assertEqual(self.under_home(), set(FILES))

    def test_wget_without_https_only_refuses(self):
        r = self.fetch_with("wget", {"FAKE_NO_HTTPS_ONLY": "1"})
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("install curl", r.stderr)
        self.assertFalse(os.path.exists(self.log), "nothing may be downloaded")
        self.assertEqual(self.under_home(), set())

    def test_failed_download_changes_nothing(self):
        r = self.fetch_with("curl", {"FAKE_FAIL": "1"})
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("could not download", r.stderr)
        self.assertEqual(self.under_home(), set())


if __name__ == "__main__":
    unittest.main()
