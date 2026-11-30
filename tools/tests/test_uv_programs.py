"""The programs that run under uv: each foo.py has its foo.sh and foo.cmd
stand-ins, all pin the same Python, and each answers --help (#389).

tools/dev-setup.py has a bootstrap instead: tools/dev-setup.sh gets uv and
then runs it. It has no .cmd, as dev-setup does not run on Windows."""
import os
import re
import shutil
import subprocess
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SHEBANG = "#!/usr/bin/env -S uv run --script\n"
# The programs started by a bootstrap of their own, not the stand-ins.
BOOTSTRAPS = {"tools/dev-setup.py": "tools/dev-setup.sh"}


def uv_programs():
    """The tracked .py files that start with the uv shebang, relative to ROOT."""
    files = subprocess.run(["git", "-C", ROOT, "ls-files", "*.py"], capture_output=True,
                           text=True, check=True).stdout.split()
    found = []
    for path in files:
        with open(os.path.join(ROOT, path), encoding="utf-8") as f:
            if f.readline() == SHEBANG:
                found.append(path)
    return found


def expected_sh(py):
    name = os.path.basename(py)[:-3]
    return ("#!/bin/sh\n"
            f"# Runs {py} under uv; the program and its usage are there.\n"
            f'command -v uv >/dev/null 2>&1 || {{ echo "{name}.sh: needs uv: '
            'https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }\n'
            f'exec uv run --quiet --script "$(dirname "$0")/{name}.py" "$@"\n')


def expected_cmd(py):
    name = os.path.basename(py)[:-3]
    lines = ["@echo off",
             f"rem Runs {py.replace('/', chr(92))} under uv; the program and its usage are there.",
             f"where uv >nul 2>nul || (echo {name}.cmd: needs uv: https://docs.astral.sh/uv/ "
             "1>&2 & exit /b 127)",
             f'uv run --quiet --script "%~dp0{name}.py" %*',
             "exit /b %ERRORLEVEL%", ""]
    return "\r\n".join(lines).encode()


def script_block(text):
    """The inline script metadata (PEP 723) of text, as its lines."""
    m = re.search(r"^# /// script\n((?:#.*\n)*?)# ///$", text, re.M)
    return [] if m is None else [line[2:] for line in m.group(1).splitlines()]


class UvProgramsTests(unittest.TestCase):
    def setUp(self):
        self.programs = uv_programs()

    def test_there_are_some(self):
        self.assertIn("tools/bench-link.py", self.programs)

    def test_each_has_its_stand_ins(self):
        for py in self.programs:
            if py in BOOTSTRAPS:
                continue
            sh = os.path.join(ROOT, py[:-3] + ".sh")
            cmd = os.path.join(ROOT, py[:-3] + ".cmd")
            with open(sh) as f:
                self.assertEqual(f.read(), expected_sh(py), sh)
            with open(cmd, "rb") as f:
                self.assertEqual(f.read(), expected_cmd(py), cmd)
            for path in (py, sh):
                self.assertTrue(os.access(os.path.join(ROOT, path), os.X_OK), path)

    def test_bootstraps_run_their_program_under_uv(self):
        for py, sh in BOOTSTRAPS.items():
            self.assertIn(py, self.programs)
            self.assertTrue(os.access(os.path.join(ROOT, sh), os.X_OK), sh)
            self.assertTrue(os.access(os.path.join(ROOT, py), os.X_OK), py)
            self.assertFalse(os.path.exists(os.path.join(ROOT, py[:-3] + ".cmd")), py)
            with open(os.path.join(ROOT, sh)) as f:
                self.assertRegex(f.read(), rf'(?m)^ *exec "\$uv" run --quiet --script "\$root/{re.escape(py)}"', sh)

    def test_all_pin_the_same_python(self):
        pins = {}
        for py in self.programs:
            with open(os.path.join(ROOT, py), encoding="utf-8") as f:
                block = script_block(f.read())
            pin = [line for line in block if line.startswith("requires-python")]
            self.assertEqual(len(pin), 1, f"{py}: no requires-python in its script block")
            self.assertRegex(pin[0], r'^requires-python = "==3\.\d+\.\*"$', py)
            pins[py] = pin[0]
        self.assertEqual(len(set(pins.values())), 1, pins)

    def test_the_freebsd_vm_installs_the_pinned_python(self):
        # uv cannot download a Python on FreeBSD, so the VM installs the
        # pinned one as a package: python3XX for ==3.XX.* (#410).
        with open(os.path.join(ROOT, self.programs[0]), encoding="utf-8") as f:
            pin = [line for line in script_block(f.read()) if line.startswith("requires-python")]
        minor = re.search(r'"==3\.(\d+)\.\*"', pin[0]).group(1)
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            pkg = [line.split() for line in f if line.strip().startswith("pkg install")]
        self.assertEqual(len(pkg), 1, pkg)
        self.assertIn(f"python3{minor}", pkg[0])
        self.assertIn("uv", pkg[0])
        self.assertEqual([p for p in pkg[0] if re.fullmatch(r"python3\d+", p)], [f"python3{minor}"])

    def test_cmd_files_keep_crlf(self):
        with open(os.path.join(ROOT, ".gitattributes")) as f:
            self.assertIn("*.cmd text eol=crlf\n", f.read())

    @unittest.skipUnless(shutil.which("uv") or os.environ.get("UV_TESTS_REQUIRED"), "needs uv")
    def test_each_answers_help(self):
        for py in self.programs:
            # A bootstrap answers --help itself; ask the program.
            run = (["uv", "run", "--quiet", "--script", os.path.join(ROOT, py)] if py in BOOTSTRAPS
                   else [os.path.join(ROOT, py[:-3] + ".sh")])
            r = subprocess.run([*run, "--help"],
                               capture_output=True, text=True, timeout=300)
            self.assertEqual(r.returncode, 0, f"{py}: {r.stderr}")
            self.assertIn("usage:", r.stdout, py)


if __name__ == "__main__":
    unittest.main()
