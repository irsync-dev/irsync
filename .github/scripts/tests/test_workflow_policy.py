"""Supply chain rules for the GitHub workflows and repo config.

Each test reads the files in .github/ (and dist-workspace.toml) and fails
when a rule from docs/adr/ADR-0029-repository-governance-and-hardening.md
("One plan against three threats") is broken.
"""
import ast
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest

import tomllib

import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
WORKFLOWS = os.path.join(ROOT, ".github", "workflows")
# How CI runs these tests: under uv, with the PyYAML tests/uv.lock pins.
# The first step of CI: one of the script tests, alone. It needs neither the
# PyYAML nor the minisign of the others.
ADR_CHECK = "python3 .github/scripts/tests/test_adr_numbers.py"
SCRIPT_TESTS = ("uv run --locked --project .github/scripts/tests "
                "python tools/run-unittests.py -s .github/scripts/tests")

# A pinned third-party Action: owner/repo[/path]@<40 hex> # v<version>.
PIN = re.compile(r"^\s*(- )?uses: [\w.-]+/[\w./-]+@[0-9a-f]{40} # v\d+(\.\d+)*$")
USES = re.compile(r"^\s*(- )?uses:\s*(\S+)")

# release.yml is written by dist, which pins from [dist.github-action-commits]
# in dist-workspace.toml but cannot add the version comment. The version is
# kept next to the SHA there instead, or, for the steps of
# .github/build-setup.yml, in that file. dist quotes those.
DIST_PIN = re.compile(r'^\s*(- )?uses: ("?)[\w.-]+/[\w./-]+@[0-9a-f]{40}\2$')

# Actions dist 0.34.0 writes into release.yml that its config cannot pin.
# Empty unless dist turns out unable to pin one; then name the limitation.
DIST_UNPINNABLE = set()


def workflow_files():
    return sorted(f for f in os.listdir(WORKFLOWS) if f.endswith((".yml", ".yaml")))


def read(name):
    with open(os.path.join(WORKFLOWS, name)) as f:
        return f.read()


def load_workflows():
    """File name -> parsed workflow."""
    return {name: yaml.safe_load(read(name)) for name in workflow_files()}


def triggers(wf):
    # PyYAML reads the bare key `on` as the boolean True.
    on = wf.get("on", wf.get(True))
    if isinstance(on, str):
        return {on: None}
    if isinstance(on, list):
        return {k: None for k in on}
    return on or {}


def jobs(wf):
    return wf.get("jobs") or {}


def raw_uses_lines():
    """(file, line number, text) for every `uses:` line."""
    out = []
    for name in workflow_files():
        for i, line in enumerate(read(name).splitlines(), 1):
            if USES.match(line):
                out.append((name, i, line.rstrip()))
    return out


def declared_as_test_module(src, folder, stem):
    """Whether the parent module of folder/stem.rs declares `mod stem;`
    behind #[cfg(test)]. A file in src/ is a child of lib.rs or main.rs; one
    in src/foo/ of src/foo.rs (the repo has no mod.rs)."""
    if os.path.samefile(folder, src):
        parents = [os.path.join(src, "lib.rs"), os.path.join(src, "main.rs")]
    else:
        parents = [folder + ".rs"]
    decl = re.compile(r"^\s*(pub(\([^)]*\))?\s+)?mod\s+" + re.escape(stem) + r"\s*;")
    for parent in parents:
        if not os.path.exists(parent):
            continue
        with open(parent) as f:
            lines = f.read().splitlines()
        for i, line in enumerate(lines):
            if not decl.match(line):
                continue
            # The attributes and comments right above the declaration.
            j = i - 1
            while j >= 0 and lines[j].strip().startswith(("#[", "//")):
                if lines[j].strip() == "#[cfg(test)]":
                    return True
                j -= 1
    return False


def job_text(name, job_id):
    """The YAML text of one job: from its key under `jobs:` to the next job."""
    lines = read(name).splitlines()
    start = None
    for i, line in enumerate(lines):
        if start is None:
            if re.match(r"^  " + re.escape(job_id) + r":\s*$", line):
                start = i
        elif re.match(r"^  [\w-]+:\s*$", line) or re.match(r"^\S", line):
            return "\n".join(lines[start:i])
    if start is None:
        raise KeyError(f"{name}: no job {job_id}")
    return "\n".join(lines[start:])


class PinTests(unittest.TestCase):
    def test_top_level_permissions_read_only(self):
        for name, wf in load_workflows().items():
            perms = wf.get("permissions")
            self.assertIsInstance(perms, dict, f"{name}: no top-level permissions block")
            self.assertNotIn("write", perms.values(), name)

    def test_nothing_downloaded_is_piped_into_a_shell(self):
        # release-yml.sh installs dist from a checked archive in place of
        # dist's installer scripts, and drops its rustup step (OpenSSF
        # Scorecard, Pinned-Dependencies).
        for name in workflow_files():
            self.assertNotRegex(read(name), r"\| *(sh|bash|iex)\b", name)
        self.assertNotIn("matrix.install_dist", read("release.yml"))

    def test_no_unpinned_pip_install(self):
        for name in workflow_files():
            self.assertNotRegex(read(name), r"pip3? install(?!.*--require-hashes)", name)

    def test_third_party_actions_pinned(self):
        bad = []
        for name, i, line in raw_uses_lines():
            target = USES.match(line).group(2)
            if target.startswith("./"):
                continue
            if name == "release.yml" and target.split("@")[0] in DIST_UNPINNABLE:
                continue
            pattern = DIST_PIN if name == "release.yml" else PIN
            if not pattern.match(line):
                bad.append(f"{name}:{i}: {line.strip()}")
        self.assertEqual(bad, [], "Actions not pinned to a commit SHA with a version comment")

    def test_pin_format_accepts_dependabot_style(self):
        sha = "08eba0b27e820071cde6df949e0beb9ba4906955"
        self.assertTrue(PIN.match(f"      - uses: actions/checkout@{sha} # v6.0.1"))
        self.assertTrue(PIN.match(f"        uses: actions/checkout@{sha} # v6"))
        self.assertFalse(PIN.match("      - uses: actions/checkout@v6"))
        self.assertFalse(PIN.match(f"      - uses: actions/checkout@{sha[:39]} # v6"))
        self.assertFalse(PIN.match(f"      - uses: actions/checkout@{sha}"))

    def test_no_pull_request_target(self):
        for name, wf in load_workflows().items():
            self.assertNotIn("pull_request_target", triggers(wf), name)


class TimeoutTests(unittest.TestCase):
    """A job that hangs runs for GitHub's default 6 hours and holds its run
    open that long; a hung cache restore did (#644). Every job on a runner
    gets a limit a few times its usual length. A job that calls another
    workflow (`uses:`) may not set one; the called jobs have their own."""

    def test_every_job_on_a_runner_has_a_time_limit(self):
        missing = [f"{name}: {job_id}"
                   for name, wf in load_workflows().items()
                   for job_id, job in jobs(wf).items()
                   if "uses" not in job and "timeout-minutes" not in job]
        self.assertEqual(missing, [], "jobs without timeout-minutes")

    def test_time_limits_are_minutes_not_hours(self):
        def limits(job):
            """The job's limits: its own, or each of its matrix's
            `minutes` when it takes it from there."""
            if job["timeout-minutes"] == "${{ matrix.minutes }}":
                include = job["strategy"]["matrix"]["include"]
                if isinstance(include, str):
                    # fromJSON(COND && '[...]' || '[...]'): every list.
                    include = [e for g in re.findall(r"'(\[.*?\])'", include) for e in json.loads(g)]
                return [e.get("minutes") for e in include]
            return [job["timeout-minutes"]]

        bad = [f"{name}: {job_id}: {m!r}"
               for name, wf in load_workflows().items()
               for job_id, job in jobs(wf).items()
               if "timeout-minutes" in job
               for m in limits(job)
               if not (isinstance(m, int) and 10 <= m <= 120)]
        self.assertEqual(bad, [], "limits must be whole minutes from 10 to 120")


class DependabotTests(unittest.TestCase):
    def test_dependabot_config(self):
        path = os.path.join(ROOT, ".github", "dependabot.yml")
        self.assertTrue(os.path.exists(path), ".github/dependabot.yml is missing")
        with open(path) as f:
            cfg = yaml.safe_load(f)
        self.assertEqual(cfg["version"], 2)
        # Cargo twice: the workspace, and the fuzz targets with their own
        # Cargo.lock. uv for the PyYAML of these tests (#658). docker for the
        # base of the container image (ADR-0055).
        by_dir = {(u["package-ecosystem"], u["directory"]): u for u in cfg["updates"]}
        self.assertEqual(len(by_dir), len(cfg["updates"]), "an ecosystem and directory twice")
        self.assertEqual(set(by_dir), {("cargo", "/"), ("cargo", "/fuzz"), ("github-actions", "/"),
                                        ("uv", "/.github/scripts/tests"),
                                        ("docker", "/packaging/container")})
        for key, u in by_dir.items():
            self.assertEqual(u["schedule"]["interval"], "weekly", key)
            self.assertEqual(u["cooldown"]["default-days"], 7, key)
            groups = list(u["groups"].values())
            self.assertEqual(len(groups), 1, key)
            self.assertEqual(groups[0]["patterns"], ["*"], key)


class RustCacheTests(unittest.TestCase):
    def test_an_empty_rustup_home_before_the_cache(self):
        # rust-cache hashes every installed toolchain into its key, so each
        # job gives rustup a new, empty home before the cache step, and the
        # runner image's own Rust stays out of the key (#498).
        found = 0
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                steps = job.get("steps", [])
                for i, s in enumerate(steps):
                    if not step_uses(s, "Swatinem/rust-cache"):
                        continue
                    found += 1
                    before = "\n".join(p.get("run", "") for p in steps[:i])
                    # A job that may run on a dedicated runner, without
                    # rust-cache, takes the toolchains kept there (#1139).
                    kept = any("kept-rust.sh take" in p.get("run", "") for p in steps[:i])
                    home = "${KEPT_RUSTUP_HOME:-$RUNNER_TEMP/rustup}" if kept else "$RUNNER_TEMP/rustup"
                    with self.subTest(workflow=name, job=job_id):
                        self.assertIn(f'export RUSTUP_HOME="{home}"', before)
                        self.assertIn('echo "RUSTUP_HOME=$RUSTUP_HOME" >> "$GITHUB_ENV"', before)
        self.assertGreater(found, 0)


LEVEL = {"none": 0, "read": 1, "write": 2}


def permissions(p):
    """A permissions block as {scope: 0, 1 or 2}; read-all and write-all as
    every scope named elsewhere ("*")."""
    if isinstance(p, str):
        return {"*": LEVEL[p.split("-")[0]]}
    return {k: LEVEL[v] for k, v in (p or {}).items()}


class CallerPermissionTests(unittest.TestCase):
    def test_callers_grant_what_the_called_jobs_ask_for(self):
        # GitHub refuses to start a call whose caller grants less than any
        # job of the called workflow asks for, even a job that would not
        # run. The release gate calls ci.yml, and runs only before a release,
        # so nothing else would show it (#601).
        wfs = load_workflows()
        found = 0
        for name, wf in wfs.items():
            for job_id, job in jobs(wf).items():
                called = (job.get("uses") or "").removeprefix("./.github/workflows/")
                if called not in wfs:
                    continue
                found += 1
                grant = permissions(job.get("permissions", wf.get("permissions")))
                asks = [permissions(wfs[called].get("permissions"))]
                asks += [permissions(j.get("permissions")) for j in jobs(wfs[called]).values()]
                for ask in asks:
                    for scope, level in ask.items():
                        with self.subTest(caller=f"{name} {job_id}", called=called, scope=scope):
                            self.assertGreaterEqual(grant.get(scope, grant.get("*", 0)), level)
        self.assertGreater(found, 0)


class RustCacheSaveTests(unittest.TestCase):
    def test_caches_are_saved_on_main_only(self):
        # A pull request's cache helps that pull request only, and over the
        # repo's 10 GB limit it pushes out main's, which every pull request
        # restores (#502).
        found = 0
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                for s in job.get("steps", []):
                    if not step_uses(s, "Swatinem/rust-cache"):
                        continue
                    found += 1
                    with self.subTest(workflow=name, job=job_id):
                        self.assertEqual(s.get("with", {}).get("save-if"),
                                         "${{ github.ref == 'refs/heads/main' }}")
        self.assertGreater(found, 0)


class KeptRustTests(unittest.TestCase):
    """The jobs that build Rust on a dedicated runner keep their folders on
    its disk (kept-rust.py, #1139), not in GitHub's cache."""

    # Each job's name for its build folder, and that folder.
    JOBS = {("check.yml", "check"): '"check-$TARGET" target',
            ("ci.yml", "release-build"): '"release-build-${{ matrix.target }}" target',
            ("ci.yml", "windows"): '"windows-${{ matrix.target }}" "$CARGO_TARGET_DIR"',
            ("ci.yml", "typecheck"): "typecheck target",
            ("ci.yml", "fuzz-build"): "fuzz-build fuzz/target",
            ("ci.yml", "web-app"): "web-app web/target"}
    DEDICATED = {*JOBS, *(("ci.yml", name) for name in
                          ("workflows", "deny"))}

    def steps(self, key):
        return jobs(load_workflows()[key[0]])[key[1]]["steps"]

    def test_no_github_cache_on_a_dedicated_runner(self):
        cached = set()
        for key in self.DEDICATED:
            for s in self.steps(key):
                if step_uses(s, "Swatinem/rust-cache") or s.get("uses", "").startswith("actions/cache"):
                    cached.add(key)
                    with self.subTest(key):
                        self.assertEqual(s.get("if"), "runner.environment != 'self-hosted'")
        self.assertEqual(cached, set(self.JOBS))

    def test_the_build_folder_is_taken_before_the_build_and_kept_after_it(self):
        for key, args in self.JOBS.items():
            with self.subTest(key):
                steps = self.steps(key)
                runs = [s.get("run", "").strip() for s in steps]
                take = runs.index(f".github/scripts/kept-rust.sh take {args}")
                self.assertEqual(steps[take]["if"], "runner.environment == 'self-hosted'")
                # uv runs the script. It deletes what is too old or too
                # large, so it comes before anything is installed or built.
                uv = [i for i, s in enumerate(steps)
                      if step_uses(s, "taiki-e/install-action") and "uv@" in s["with"]["tool"]]
                self.assertLess(uv[0], take)
                self.assertLess(take, min(i for i, r in enumerate(runs) if "rustup toolchain" in r))
                self.assertLess(take, min(i for i, r in enumerate(runs) if "tools/ci.sh" in r))
                # Last, and also after a failure: a folder left in the
                # checkout is deleted by the next job's checkout.
                self.assertEqual(runs[-1], f".github/scripts/kept-rust.sh keep {args}")
                self.assertEqual(steps[-1]["if"], "always() && runner.environment == 'self-hosted'")

    def test_no_two_jobs_share_a_build_folder(self):
        self.assertEqual(len(set(self.JOBS.values())), len(self.JOBS))


class CiWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.ci = load_workflows()["ci.yml"]

    def test_a_newer_run_cancels_an_older_one_on_a_pull_request_only(self):
        # A pull request's runs share a group by its number, pushes to main
        # share one (#927), in which the running one finishes and only the
        # newest push waits behind it (#988), and every other run (a push to a release branch,
        # a prerelease run's call) has a group of its own and runs to the
        # end. A called workflow sees its caller's event, workflow_dispatch
        # for prerelease.yml, so a push to main never cancels a prerelease run.
        main = "(github.event_name == 'push' && github.ref == 'refs/heads/main')"
        self.assertEqual(self.ci["concurrency"], {
            "group": "ci-${{ github.event.pull_request.number || "
                     + main + " && 'main' || github.run_id }}",
            "cancel-in-progress": "${{ github.event_name == 'pull_request' }}",
        })

    def test_ci_result_needs_every_job(self):
        j = jobs(self.ci)
        self.assertIn("ci-result", j)
        res = j["ci-result"]
        self.assertEqual(res["name"], "CI result")
        # Runs when a job failed, but not in a cancelled run, where it would
        # hold up the run that replaces it.
        self.assertEqual(res["if"], "${{ !cancelled() }}")
        self.assertEqual(set(res["needs"]), set(j) - {"ci-result"})

    # Each target's tier (#683, docs/adr/ADR-0043-target-tiers.md) and its
    # runner, as ci.yml's check job and macos.yml list them.
    TIER1 = {"x86_64-unknown-linux-musl": "ubuntu-26.04", "aarch64-unknown-linux-musl": "ubuntu-26.04-arm",
             "aarch64-apple-darwin": "macos-26"}
    TIER2 = {"x86_64-unknown-linux-gnu": "ubuntu-26.04", "aarch64-unknown-linux-gnu": "ubuntu-26.04-arm"}

    def check_matrices(self):
        """The check job's two lists, (release run, every other run), each
        as {target: runner}."""
        include = jobs(self.ci)["check"]["strategy"]["matrix"]["include"]
        m = re.fullmatch(r"\$\{\{ fromJSON\(inputs\.plan && '(.*)' \|\| '(.*)'\) \}\}", include)
        self.assertIsNotNone(m, include)
        return [{e["target"]: e["runner"] for e in json.loads(g)} for g in m.groups()]

    def test_every_run_tests_tier_1_and_a_release_run_tier_2(self):
        release, other = self.check_matrices()
        # macos.yml has the Mac: test_the_mac_runs_in_a_workflow_of_its_own.
        self.assertEqual(other, {t: r for t, r in self.TIER1.items() if t != "aarch64-apple-darwin"})
        self.assertEqual(release, {**self.TIER1, **self.TIER2})

    def test_check_runs_check_yml(self):
        job = jobs(self.ci)["check"]
        self.assertEqual(job["uses"], "./.github/workflows/check.yml")
        self.assertEqual(job["with"], {"target": "${{ matrix.target }}", "runner": DedicatedRunnerTests.CHECK_RUNNER,
                                       "script-tests": "${{ needs.changes.outputs.scripts == 'true' }}"})
        self.assertIs(job["strategy"]["fail-fast"], False)
        # A failure blocks, in every tier this job runs.
        self.assertNotIn("allow-failure", job["with"])
        self.assertIn("check", jobs(self.ci)["ci-result"]["needs"])

    def test_the_mac_runs_in_a_workflow_of_its_own(self):
        # GitHub fails a whole run for a job it finds no runner for, so the
        # Mac is not in ci.yml (#1107). Everything else is as ci.yml has it.
        mac = load_workflows()["macos.yml"]
        self.assertEqual(triggers(mac)["push"], triggers(self.ci)["push"])
        self.assertEqual(triggers(mac)["pull_request"], triggers(self.ci)["pull_request"])
        self.assertEqual(mac["concurrency"]["group"].removeprefix("macos-"),
                         self.ci["concurrency"]["group"].removeprefix("ci-"))
        ours, theirs = jobs(mac)["changes"], jobs(self.ci)["changes"]
        self.assertEqual(ours["if"], theirs["if"])
        self.assertEqual(ours["permissions"], theirs["permissions"])
        decide, ci_decide = ([s for s in j["steps"] if s.get("id") == "changes"][0] for j in (ours, theirs))
        self.assertEqual(decide["env"], ci_decide["env"])
        for line in ("code-changed.sh", "already-tested.sh"):
            call, ci_call = (re.search(r"\S+" + line + ".*", s["run"])[0] for s in (decide, ci_decide))
            self.assertEqual(call, ci_call)
        self.assertEqual(ours["steps"][1]["run"], ADR_CHECK)
        job = jobs(mac)["check"]
        self.assertEqual((job["needs"], job["if"]), ("changes", "needs.changes.outputs.code == 'true'"))
        self.assertEqual(job["uses"], "./.github/workflows/check.yml")
        self.assertEqual(job["with"], {"target": "aarch64-apple-darwin", "runner": DedicatedRunnerTests.MAC_RUNNER,
                                       "script-tests": "${{ needs.changes.outputs.scripts == 'true' }}"})

    def test_ci_result_asks_how_the_mac_ended(self):
        # Only ci-result.sh stands between a failure on the Mac and a merge.
        mac = load_workflows()["macos.yml"]
        self.assertEqual(mac["run-name"], "macOS, ${{ github.event.pull_request.number && format('#{0}', "
                                          "github.event.pull_request.number) || github.ref_name }}")
        # It finds the job by these names.
        self.assertEqual(jobs(mac)["check"]["name"], "aarch64-apple-darwin")
        self.assertEqual(jobs(load_workflows()["check.yml"])["check"]["name"], "${{ inputs.target }}")
        res = jobs(self.ci)["ci-result"]
        self.assertEqual(res["permissions"], {"contents": "read", "actions": "read"})
        step = next(s for s in res["steps"] if s.get("id") == "result")
        # A prerelease run has the Mac itself and needs it: a release is made
        # from it.
        self.assertEqual(step["env"]["ASK_MAC"], "${{ !inputs.plan && '1' || '' }}")
        self.assertIn("ci-result.sh ${ASK_MAC:+--ask-mac}", step["run"])
        self.assertEqual(step["env"]["HEAD_SHA"], "${{ github.event.pull_request.head.sha || github.sha }}")
        self.assertEqual(step["env"]["PR"], "${{ github.event.pull_request.number }}")
        # Time for the Mac to start (30 looks, a minute apart) and to run.
        mac_limit = jobs(load_workflows()["check.yml"])["check"]["timeout-minutes"]
        self.assertGreaterEqual(res["timeout-minutes"], 30 + mac_limit)
        # A run without its Mac does not count as tested, so the push to main
        # tests again.
        tree = next(s for s in res["steps"] if s.get("id") == "tree")
        self.assertIn("steps.result.outputs.tested == 'true'", tree["if"])

    def test_check_yml_aims_cargo_at_musl_targets(self):
        check = load_workflows()["check.yml"]
        self.assertEqual(set(triggers(check)), {"workflow_call"})
        job = jobs(check)["check"]
        self.assertEqual(job["runs-on"], DedicatedRunnerTests.CHECK_YML_RUNS_ON)
        self.assertNotIn("continue-on-error", job)
        self.assertNotIn("allow-failure", triggers(check)["workflow_call"]["inputs"])
        musl = [s for s in job["steps"] if "CARGO_BUILD_TARGET" in s.get("run", "")]
        self.assertEqual(len(musl), 1)
        self.assertEqual(musl[0]["if"], "endsWith(inputs.target, '-musl')")
        runs = [s.get("run", "").strip() for s in job["steps"]]
        # One apt-get run for every Debian package the job needs (#1076).
        apt = [r for r in runs if "apt-get install" in r]
        self.assertEqual(len(apt), 1, apt)
        self.assertEqual(sum(r.count("apt-get update") for r in runs), 1)
        for p in ("musl-tools", "rsync", "mandoc", "dosfstools", "exfatprogs"):
            self.assertIn(p, apt[0])
        self.assertIn("tools/ci.sh check", runs)

    def test_typecheck_on_every_change(self):
        # Every target of every tier compiles on every change (ADR-0043).
        j = jobs(self.ci)
        job = j["typecheck"]
        self.assertEqual(job["needs"], "changes")
        self.assertEqual(job["if"], "needs.changes.outputs.code == 'true'")
        self.assertNotIn("continue-on-error", job)
        self.assertIn("typecheck", j["ci-result"]["needs"])
        runs = [s.get("run", "").strip() for s in job["steps"]]
        self.assertIn("tools/ci.sh typecheck", runs)
        self.assertTrue(any("tools/typecheck-targets" in r and "rustup target add" in r for r in runs))
        with open(os.path.join(ROOT, "tools", "typecheck-targets")) as f:
            listed = {l.split("#")[0].split()[0] for l in f if l.split("#")[0].split()}
        for target in [*self.TIER1, *self.TIER2, "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc",
                       "x86_64-apple-darwin", "x86_64-unknown-freebsd", "aarch64-unknown-freebsd"]:
            self.assertIn(target, listed)

    def test_windows_job(self):
        # The workspace on Windows, x86_64 and ARM64, on every pull request
        # that changes code; its tiers are in TIERS.
        j = jobs(self.ci)
        self.assertIn("windows", j)
        win = j["windows"]
        # Both are Tier 1 (ADR-0043): a failure blocks.
        self.assertEqual({e["target"]: e["os"] for e in win["strategy"]["matrix"]["include"]},
                         {"x86_64-pc-windows-msvc": "windows-2025",
                          "aarch64-pc-windows-msvc": "windows-11-arm"})
        self.assertNotIn("continue-on-error", win)
        self.assertIs(win["strategy"]["fail-fast"], False)
        # ARM64 on a dedicated runner for a core maintainer's run.
        self.assertEqual(win["runs-on"], DedicatedRunnerTests.WINDOWS_RUNS_ON)
        self.assertEqual(win["defaults"]["run"]["shell"], "bash")
        # A short target dir, on the checkout's drive, and cached (#498).
        self.assertEqual(win["env"]["CARGO_TARGET_DIR"], "D:\\t")
        cache = [s for s in win["steps"] if step_uses(s, "Swatinem/rust-cache")]
        self.assertEqual(len(cache), 1)
        self.assertEqual(cache[0]["with"]["workspaces"], ". -> ..\\..\\..\\t")
        self.assertEqual(win["needs"], "changes")
        # In a release run too: the release ships Windows builds (#369).
        self.assertEqual(win["if"], "needs.changes.outputs.code == 'true'")
        runs = [s.get("run", "").strip() for s in win["steps"]]
        self.assertIn("tools/ci.sh check", runs)
        nextest = [s for s in win["steps"] if step_uses(s, "taiki-e/install-action")]
        self.assertEqual(len(nextest), 1)
        self.assertEqual(nextest[0]["with"]["fallback"], "none")
        self.assertIn("windows", j["ci-result"]["needs"])

    def test_windows_script_tests_job(self):
        # The script tests on Windows have a job of their own next to the
        # others, as they took 6 to 7 minutes of the longest job (#988).
        # On x86_64 only: they are Python, the same on both processors.
        self.ci_script_runs("script-tests", repr(SCRIPT_TESTS.split()).replace("'", '"'))
        j = jobs(self.ci)
        job = j["windows-scripts"]
        self.assertEqual(job["runs-on"], "windows-2025")
        self.assertEqual(job["defaults"]["run"]["shell"], "bash")
        self.assertEqual(job["needs"], "changes")
        # Only when the change touches the scripts (#1068).
        self.assertEqual(job["if"], "needs.changes.outputs.code == 'true' && "
                                    "needs.changes.outputs.scripts == 'true'")
        self.assertNotIn("continue-on-error", job)
        self.assertIn("tools/ci.sh script-tests", [s.get("run", "").strip() for s in job["steps"]])
        self.assertIn("windows-scripts", j["ci-result"]["needs"])

    def test_macos_runs_the_script_tests_when_the_scripts_change(self):
        # check.yml runs them on macOS only when the change touches the
        # scripts; the workflows job runs them on Linux every time (#1068).
        j = jobs(self.ci)
        self.assertEqual(j["changes"]["outputs"]["scripts"], "${{ steps.changes.outputs.scripts }}")
        self.assertEqual(j["check"]["with"]["script-tests"],
                         "${{ needs.changes.outputs.scripts == 'true' }}")
        self.assertNotIn("if", j["workflows"])
        run = next(s for s in j["changes"]["steps"] if s.get("id") == "changes")["run"]
        self.assertIn("code=true\\nrelease=true\\nsite=false\\nscripts=true", run)
        check = load_workflows()["check.yml"]
        inp = triggers(check)["workflow_call"]["inputs"]["script-tests"]
        self.assertEqual((inp["type"], inp["default"]), ("boolean", True))
        self.assertEqual(jobs(check)["check"]["env"]["CI_SKIP_SCRIPT_TESTS"],
                         "${{ !inputs.script-tests && '1' || '' }}")

    def test_a_draft_runs_no_ci(self):
        # A draft skips `changes`, and so every job that needs it (all but
        # ci-result, see test_a_wrong_adr_number_stops_every_other_job).
        # ci-result then fails rather than pass on skipped jobs, so that
        # code-changed.sh and already-tested.sh never take it as tested.
        # Marking a draft ready starts a run, and so does turning it back to
        # draft, which cancels the one that runs.
        on = triggers(self.ci)
        self.assertEqual(set(on["pull_request"]["types"]),
                         {"opened", "synchronize", "reopened", "ready_for_review",
                          "converted_to_draft"})
        j = jobs(self.ci)
        self.assertEqual(j["changes"]["if"], "${{ !github.event.pull_request.draft }}")
        first = j["ci-result"]["steps"][0]
        self.assertEqual(first["if"], "github.event.pull_request.draft")
        self.assertIn("exit 1", first["run"])

    def test_every_pull_request_workflow_skips_drafts(self):
        # The other workflows a pull request starts skip a draft as well
        # (#1059): every job is skipped, itself or with the one it needs, a run
        # starts when the draft is marked ready, and turning it back to draft
        # cancels the one that runs. None of them is a required check, so
        # skipping fails nothing.
        draft = "${{ !github.event.pull_request.draft }}"
        for name, wf in load_workflows().items():
            on = triggers(wf)
            if name == "ci.yml" or "pull_request" not in on:
                continue
            with self.subTest(name):
                self.assertEqual(set(on["pull_request"]["types"]),
                                 {"opened", "synchronize", "reopened", "ready_for_review",
                                  "converted_to_draft"})
                self.assertEqual(wf["concurrency"]["cancel-in-progress"],
                                 "${{ github.event_name == 'pull_request' }}")
                self.assertIn("github.event.pull_request.number", wf["concurrency"]["group"])
                for job_name, job in jobs(wf).items():
                    if job.get("needs"):
                        self.assertNotRegex(job.get("if", ""), r"(always|cancelled|failure)\(\)")
                    else:
                        self.assertEqual(job.get("if"), draft, job_name)

    def test_pull_request_has_no_paths_ignore(self):
        on = triggers(self.ci)
        self.assertNotIn("paths-ignore", on["pull_request"] or {})
        self.assertIn("paths-ignore", on["push"])

    def test_a_wrong_adr_number_stops_every_other_job(self):
        # The check is the first step after the checkout of `changes`, which
        # every other job needs. A job whose `if` has always() or the like
        # would start all the same; only ci-result may.
        j = jobs(self.ci)
        step = j["changes"]["steps"][1]
        self.assertEqual(step["run"], ADR_CHECK)
        self.assertEqual(step["if"], j["changes"]["steps"][0]["if"])
        self.assertNotIn("needs", j["changes"])
        for name in set(j) - {"changes", "ci-result"}:
            with self.subTest(name):
                needs = j[name].get("needs", [])
                self.assertIn("changes", [needs] if isinstance(needs, str) else needs)
                self.assertNotRegex(j[name].get("if", ""), r"(always|cancelled|failure)\(\)")

    def test_the_release_notes_are_no_part_of_the_build(self):
        # They can be written after it (ADR-0075): CI doesn't ask for them,
        # and dist would put CHANGELOG.md into the archives by itself.
        self.assertNotIn("changelog-section", read("ci.yml"))
        with open(os.path.join(ROOT, "dist-workspace.toml"), "rb") as f:
            dist = tomllib.load(f)["dist"]
        self.assertIs(dist["auto-includes"], False)
        self.assertNotIn("CHANGELOG.md", dist["include"])
        for name in ("README.md", "LICENSE"):
            self.assertIn(name, dist["include"])

    def test_every_pull_request_checks_the_versions_to_install(self):
        # The README files and the book are Markdown too, and a release
        # can't take back what they say.
        steps = [s for s in jobs(self.ci)["changes"]["steps"]
                 if ".github/scripts/install-versions.sh check --current" in s.get("run", "")]
        self.assertEqual(len(steps), 1)
        self.assertEqual(steps[0]["if"], "github.event_name == 'pull_request'")

    def test_a_push_to_a_pull_request_is_judged_on_what_it_adds(self):
        # A docs-only push on top of a head CI passed on skips the builds
        # (#330): the changes job hands code-changed.sh the head before the
        # push and the pull request, and may read the runs.
        job = jobs(self.ci)["changes"]
        self.assertEqual(job["permissions"]["actions"], "read")
        step = [s for s in job["steps"] if s.get("id") == "changes"][0]
        self.assertEqual(step["env"]["BEFORE"], "${{ github.event.before }}")
        self.assertEqual(step["env"]["PR"], "${{ github.event.pull_request.number }}")
        self.assertIn('.github/scripts/code-changed.sh "$BASE" "$HEAD" "$BEFORE" "$PR"',
                      step["run"])

    def ci_script_runs(self, job, command):
        """ci.yml runs `tools/ci.sh JOB`, and that job runs `command`, the
        Python list of its words, and fails when it fails: job_JOB in
        tools/ci.py, the program tools/ci.sh runs, hands it to run()
        without check=False."""
        runs = [s.get("run", "").strip() for j in jobs(self.ci).values()
                for s in j.get("steps", [])]
        self.assertIn(f"tools/ci.sh {job}", runs)
        want = ast.dump(ast.parse(command, mode="eval").body)
        calls = ci_job_calls(job)
        self.assertIn(want, [ast.dump(c.args[0]) for c in calls], f"job_{job} in tools/ci.py")
        for c in calls:
            if ast.dump(c.args[0]) == want:
                self.assertFalse([k for k in c.keywords if k.arg == "check"], ast.unparse(c))

    def test_workflow_checks_in_ci(self):
        # The rules in this file and actionlint must run on every pull request
        # that touches a workflow, inside a job "CI result" needs. The
        # commands are in tools/ci.sh, which ci.yml runs.
        self.ci_script_runs("workflows", repr(SCRIPT_TESTS.split()).replace("'", '"'))
        self.ci_script_runs("workflows", '["actionlint", "-shellcheck=", "-pyflakes="]')
        self.ci_script_runs("release-build", '[".github/scripts/release-yml.sh", "check"]')
        # dist's side of our installer, which build-global-artifacts runs.
        self.ci_script_runs("release-build", '["dist", "build", "--artifacts=global"]')

    def test_zizmor_in_ci(self):
        # zizmor, a linter for the security of GitHub workflows, runs next
        # to actionlint, at a pinned version. tools/dev-setup.sh reads the
        # pin from here.
        self.ci_script_runs("workflows", '["zizmor", "--offline", ".github/workflows"]')
        steps = jobs(self.ci)["workflows"]["steps"]
        install = [s for s in steps if step_uses(s, "taiki-e/install-action")]
        self.assertEqual(len(install), 1)
        self.assertRegex(install[0]["with"]["tool"], r"^zizmor@\d+\.\d+\.\d+,uv@\d+\.\d+\.\d+$")
        # Never cargo-binstall, which install-action would hand the GitHub
        # token, nor a build from source.
        self.assertEqual(install[0]["with"]["fallback"], "none")

    def test_zizmor_ignores_have_reasons(self):
        # A finding is ignored only in .github/zizmor.yml, each with a
        # reason on its line.
        path = os.path.join(ROOT, ".github", "zizmor.yml")
        with open(path) as f:
            text = f.read()
        config = yaml.safe_load(text)
        entries = 0
        for rule, conf in config["rules"].items():
            self.assertEqual(set(conf), {"ignore"}, rule)
            entries += len(conf["ignore"])
        self.assertGreater(entries, 0)
        for line in text.splitlines():
            if re.match(r"^\s*- ", line):
                self.assertRegex(line, r"^\s*- \S+ +# \S", line)

    def test_shellcheck_in_ci_on_every_change(self):
        # site/install.sh is a shell script, and a site-only pull request
        # skips the jobs whose `if` asks `changes` for code; this one must not.
        # A step of the workflows job since #1070, which runs on every
        # change, also when the workflow rules fail.
        self.ci_script_runs("shell-scripts", '["shellcheck", *files]')
        self.assertNotIn("shellcheck", jobs(self.ci))
        job = jobs(self.ci)["workflows"]
        self.assertNotIn("if", job)
        (step,) = [s for s in job["steps"] if s.get("run") == "tools/ci.sh shell-scripts"]
        self.assertEqual(step["if"], "${{ !cancelled() }}")
        names = [s.get("name") for s in job["steps"]]
        self.assertLess(names.index("Install shellcheck"), names.index("shellcheck"))

    def test_jobs_running_the_script_tests_install_minisign(self):
        # The sign-release.sh tests with the real minisign fail without it
        # when CI is set, as on GitHub. Every job that runs
        # .github/scripts/tests must install it first, and so must the
        # check job, whose tools/ci.sh check runs them on macOS (#720), but
        # not ci.yml's windows job, whose check leaves them to
        # windows-scripts (#988): with
        # install-minisign.sh, or through install-packaging-tools.sh (its
        # program is the .py), which runs install-minisign.py. Not with apt:
        # the Ubuntu 26.04 runners can't find the package.
        with open(os.path.join(ROOT, ".github", "scripts", "install-packaging-tools.py")) as f:
            packaging_tools = f.read()
        self.assertIn('"install-minisign.py"', packaging_tools)
        self.assertNotRegex(packaging_tools, r'"apt-get", "install",[^)]*"minisign"')

        def installs(run):
            return "install-minisign.sh" in run or "install-packaging-tools.sh" in run

        found = []
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                # Without comment lines: a comment may name tools/ci.sh check.
                runs = ["\n".join(line for line in st.get("run", "").splitlines()
                                   if not line.lstrip().startswith("#"))
                        for st in job.get("steps") or []]
                for i, run in enumerate(runs):
                    if run.strip() == ADR_CHECK:
                        continue
                    if (name, job_id) == ("ci.yml", "windows"):
                        continue
                    if (".github/scripts/tests" in run or "tools/ci.sh workflows" in run
                            or "tools/ci.sh script-tests" in run or "tools/ci.sh check" in run):
                        found.append((name, job_id))
                        self.assertTrue(any(installs(r) for r in runs[:i]),
                                        f"{name} job {job_id} runs the script tests "
                                        "without installing minisign first")
        self.assertIn(("ci.yml", "workflows"), found)
        self.assertIn(("ci.yml", "windows-scripts"), found)
        self.assertIn(("check.yml", "check"), found)
        self.assertIn(("release-tooling.yml", "scripts"), found)

    def test_script_tests_use_the_locked_pyyaml(self):
        # PyYAML is the one package from PyPI these tests use. It comes
        # pinned by hash from tests/uv.lock, and --locked makes uv fail
        # rather than resolve it afresh when the lock is out of date
        # (#658). Dependabot updates it (DependabotTests).
        with open(os.path.join(HERE, "uv.lock"), "rb") as f:
            lock = tomllib.load(f)
        [pkg] = [p for p in lock["package"] if p["name"] == "pyyaml"]
        files = pkg["wheels"] + [pkg["sdist"]]
        self.assertTrue(all(re.fullmatch(r"sha256:[0-9a-f]{64}", w["hash"]) for w in files), pkg)
        found = []
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                for st in job.get("steps") or []:
                    run = st.get("run", "")
                    if ".github/scripts/tests" in run and run.strip() != ADR_CHECK:
                        found.append((name, job_id))
                        self.assertIn(SCRIPT_TESTS, run, name)
        self.assertIn(("release-tooling.yml", "scripts"), found)

    def test_deny_job_present(self):
        self.ci_script_runs(
            "deny",
            '["cargo", "deny", "--locked", "check", "-D", "advisory-not-detected", '
            '"-D", "unmatched-skip", "-D", "unnecessary-skip"]')

    def test_stale_advisory_exception_fails(self):
        self.assertIn("-D advisory-not-detected", ci_job_words("deny"))

    def test_duplicate_crate_versions_fail(self):
        # A second version of a crate fails unless deny.toml lists it under
        # skip, and a skip entry that no longer matches fails too.
        with open(os.path.join(ROOT, "deny.toml"), "rb") as f:
            bans = tomllib.load(f)["bans"]
        self.assertEqual(bans["multiple-versions"], "deny")
        for entry in bans.get("skip", []):
            self.assertTrue(entry.get("reason", "").strip(),
                            f"skip entry {entry.get('crate')} has no reason")
        words = ci_job_words("deny")
        self.assertIn("-D unmatched-skip", words)
        self.assertIn("-D unnecessary-skip", words)

    def test_deny_license_check_blocks_only_a_release(self):
        self.ci_script_runs(
            "deny-license-check",
            '["cargo", "deny", "--locked", "--config", "deny-license-check.toml", "check", "licenses"]')
        # A step of the deny job since #1070. A failed step with
        # continue-on-error leaves the job passed, and so "CI result"; a
        # release run (inputs.plan is set) turns that off, so the job fails.
        self.assertNotIn("deny-license-check", jobs(self.ci))
        steps = jobs(self.ci)["deny"]["steps"]
        (step,) = [s for s in steps if s.get("run") == "tools/ci.sh deny-license-check"]
        self.assertEqual(step["continue-on-error"], "${{ !inputs.plan }}")
        self.assertEqual(step["if"], "${{ !cancelled() }}")
        # On a pull request the failure would hide in a passed job; a warning
        # shows it on the run's summary.
        (warn,) = [s for s in steps if s.get("if") == f"steps.{step['id']}.outcome == 'failure'"]
        self.assertIn("::warning", warn["run"])

    def test_deny_configs_agree(self):
        def load(name):
            with open(os.path.join(ROOT, name), "rb") as f:
                return tomllib.load(f)
        narrow, wide = load("deny.toml"), load("deny-license-check.toml")
        # The same licenses are allowed whichever platforms are looked at.
        # Only deny.toml may skip the warning for an unused license: some
        # are used only on platforms it leaves out. The wide check keeps it.
        narrow_licenses = dict(narrow["licenses"])
        self.assertEqual(narrow_licenses.pop("unused-allowed-license", None), "allow")
        self.assertNotIn("unused-allowed-license", wide["licenses"])
        self.assertEqual(narrow_licenses, wide["licenses"])
        self.assertTrue(narrow["graph"]["all-features"])
        self.assertEqual(wide["graph"], {"all-features": True})
        # Every release target is one of the platforms deny.toml checks.
        released = set(dist_config()["dist"]["targets"])
        self.assertLessEqual(released, set(narrow["graph"]["targets"]))

    def test_uv_pins_agree(self):
        # Every job that installs uv takes the one in ci.yml, which
        # tools/dev-setup.sh reads. .github/build-setup.yml, dist's steps for
        # the release build, loses its version comment in release.yml, so its
        # install-action pin is checked against ci.yml's here.
        texts = [read(n) for n in workflow_files()]
        with open(os.path.join(ROOT, ".github", "build-setup.yml")) as f:
            setup = f.read()
        versions = [v for t in texts + [setup] for v in re.findall(r"\buv@([0-9.]+)", t)]
        self.assertEqual(len(set(versions)), 1, versions)
        for name in ("site.yml", "packages.yml", "release-tooling.yml", "release.yml"):
            self.assertRegex(read(name), r"\buv@[0-9.]+", name)
        pin = re.compile(r"taiki-e/install-action@([0-9a-f]{40}) # (v[0-9.]+)")
        self.assertEqual(set(pin.findall(setup)), set(pin.findall(read("ci.yml"))))

    def test_windows_jobs_have_unzip_for_install_action(self):
        # install-action unpacks uv's Windows .zip with unzip, which newer
        # Windows runner images lack; .github/unzip/unzip stands in (#572).
        # Every job that can run on Windows puts it on PATH first.
        def check(steps, where):
            names = [s.get("name") for s in steps]
            self.assertIn("Put an unzip on PATH", names, where)
            put = names.index("Put an unzip on PATH")
            self.assertIn(".github/unzip", steps[put]["run"], where)
            self.assertEqual(steps[put].get("shell", "bash"), "bash", where)
            uv = [i for i, s in enumerate(steps)
                  if step_uses(s, "taiki-e/install-action") and "uv@" in str(s.get("with"))]
            self.assertTrue(uv and put < uv[0], where)

        j = jobs(self.ci)
        check(j["windows"]["steps"], "ci.yml windows")
        check(j["windows-scripts"]["steps"], "ci.yml windows-scripts")
        check(j["release-build"]["steps"], "ci.yml release-build")
        with open(os.path.join(ROOT, ".github", "build-setup.yml")) as f:
            check(yaml.safe_load(f), ".github/build-setup.yml")
        self.assertTrue(os.access(os.path.join(ROOT, ".github", "unzip", "unzip"), os.X_OK))

    def test_release_build_runs_when_the_change_needs_it(self):
        # On a pull request only when it touches what the release build is
        # made from; on main after every push with code (#1019). The book
        # is built for it alone.
        j = jobs(self.ci)
        want = "${{ !inputs.plan && needs.changes.outputs.release == 'true' }}"
        self.assertEqual(j["release-build"]["if"], want)
        self.assertEqual(j["book"]["if"], want)
        self.assertEqual(j["changes"]["outputs"]["release"], "${{ steps.changes.outputs.release }}")
        run = next(s for s in j["changes"]["steps"] if s.get("id") == "changes")["run"]
        self.assertIn("code=true\\nrelease=true\\nsite=false", run)

    def test_release_build_quiets_defender_before_it_builds(self):
        # Windows PowerShell 5.1 starts about 22 s each time on windows-11-arm
        # unless this step runs early; the installer tests start it about 60
        # times (#988).
        steps = jobs(self.ci)["release-build"]["steps"]
        names = [s.get("name") for s in steps]
        quiet = names.index("Quiet Defender for the PowerShell tests")
        self.assertEqual(steps[quiet]["if"], "runner.os == 'Windows'")
        self.assertEqual(steps[quiet]["shell"], "pwsh")
        self.assertIn("Set-MpPreference -DisableRealtimeMonitoring $true", steps[quiet]["run"])
        self.assertLess(quiet, names.index("Build the release artifacts"))

    def test_jobs_install_uv_before_its_programs(self):
        # A stand-in foo.sh needs uv for its foo.py (#389). Every job that
        # runs one installs uv in an earlier step. release.yml is dist's;
        # test_uv_pins_agree and release-yml.sh cover it.
        shebang = "#!/usr/bin/env -S uv run --script\n"
        # Where a command runs it, not where a message names it.
        path = re.compile(r"(?:^|[;&|(]|\b(?:if|then|do|else|!)\s)\s*((?:[\w.-]+/)*[\w-]+\.sh)\b",
                          re.M)

        def uv_program(sh):
            py = os.path.join(ROOT, sh[:-3] + ".py")
            if not os.path.isfile(py):
                return False
            with open(py, encoding="utf-8") as f:
                return f.readline() == shebang

        def installs_uv(step):
            return step_uses(step, "taiki-e/install-action") and "uv@" in str(step.get("with"))

        checked = []
        for name, wf in load_workflows().items():
            if name == "release.yml":
                continue
            for job_id, job in jobs(wf).items():
                steps = job.get("steps") or []
                for i, step in enumerate(steps):
                    for sh in path.findall(str(step.get("run", ""))):
                        sh = sh.removeprefix("irsync/")
                        if uv_program(sh):
                            checked.append((name, job_id))
                            self.assertTrue(any(installs_uv(s) for s in steps[:i]),
                                            f"{name} job {job_id} runs {sh} before installing uv")
        self.assertIn(("release-gate.yml", "promote"), checked)
        self.assertIn(("ci.yml", "ci-result"), checked)

    def test_nextest_pins_agree(self):
        # ci.yml and check.yml pin cargo-nextest; tools/dev-setup.sh reads
        # only the first in ci.yml.
        versions = re.findall(r"cargo-nextest@([0-9.]+)", read("ci.yml") + read("check.yml"))
        self.assertGreaterEqual(len(versions), 2)
        self.assertEqual(len(set(versions)), 1, versions)

    def test_deny_covers_windows(self):
        # filegen and fileset are built for Windows, so their dependencies
        # there are checked like those of the other platforms.
        with open(os.path.join(ROOT, "deny.toml"), "rb") as f:
            targets = tomllib.load(f)["graph"]["targets"]
        self.assertIn("x86_64-pc-windows-msvc", targets)
        self.assertIn("aarch64-pc-windows-msvc", targets)

    def test_deny_accepts_chrono_for_windows_only(self):
        # chrono is unmaintained and comes in only on Windows, through
        # netwatch (iroh). It is the one advisory accepted, and the reason
        # points at the issue that tracks it.
        with open(os.path.join(ROOT, "deny.toml"), "rb") as f:
            ignore = tomllib.load(f)["advisories"]["ignore"]
        self.assertEqual([e["id"] for e in ignore], ["RUSTSEC-2026-0543"])
        self.assertIn("#174", ignore[0]["reason"])

    def test_fuzz_build_job(self):
        # Every fuzz target must build and pass its seeds on a pull request
        # that touches code. The nightly comes from fuzz/rust-toolchain.toml.
        self.ci_script_runs("fuzz-build", '["cargo", f"+{nightly}", "fuzz", "build", "--target", triple]')
        job = jobs(self.ci)["fuzz-build"]
        self.assertEqual(job["needs"], "changes")
        self.assertEqual(job["if"], "needs.changes.outputs.code == 'true'")
        self.assertEqual(job["permissions"], {"contents": "read"})
        text = job_text("ci.yml", "fuzz-build")
        self.assertIn("fuzz/rust-toolchain.toml", text)
        self.assertRegex(text, r"tool: cargo-fuzz@\d+\.\d+\.\d+\n")
        # Not cargo-binstall, which install-action would hand the GitHub token.
        self.assertIn("fallback: cargo-install", text)
        self.assertIn("workspaces: fuzz", text)

    def test_dependency_review_on_prs_only(self):
        found = False
        for j in jobs(self.ci).values():
            for s in j.get("steps", []):
                if s.get("uses", "").startswith("actions/dependency-review-action@"):
                    found = True
                    self.assertEqual(j.get("if"), "github.event_name == 'pull_request'")
                    self.assertEqual(s["with"]["fail-on-severity"], "low")
        self.assertTrue(found, "no dependency-review job")

    def test_advisories_daily(self):
        wf = load_workflows()["advisories.yml"]
        on = triggers(wf)
        self.assertTrue(on["schedule"][0]["cron"])
        self.assertIn("workflow_dispatch", on)
        self.assertEqual(wf["permissions"], {"contents": "read"})
        runs = [s.get("run", "") for j in jobs(wf).values() for s in j.get("steps", [])]
        self.assertIn(
            'cargo deny --manifest-path branch/Cargo.toml '
            '--metadata-path "$RUNNER_TEMP/metadata.json" '
            "--config branch/deny.toml check advisories -D advisory-not-detected",
            [r.strip() for r in runs],
        )

    def test_advisories_on_the_release_branches_too(self):
        # The nightly prerelease run leaves them out, so nothing else looks
        # at a release branch between releases (ADR-0075).
        j = jobs(load_workflows()["advisories.yml"])
        script = "\n".join(s.get("run", "") for s in j["branches"]["steps"])
        self.assertIn("branches=main\n", script)
        self.assertIn("release-[0-9]+", script)
        job = j["advisories"]
        self.assertEqual(job["needs"], "branches")
        self.assertIs(job["strategy"]["fail-fast"], False)
        self.assertEqual(job["strategy"]["matrix"]["branch"],
                         "${{ fromJSON(needs.branches.outputs.branches) }}")
        # Beside, not in, the folder the steps run in: cargo would start what
        # the branch's .cargo/config.toml names.
        checkout = job["steps"][0]["with"]
        self.assertEqual((checkout["ref"], checkout["path"]),
                         ("${{ matrix.branch }}", "branch"))
        for step in job["steps"]:
            self.assertNotIn("working-directory", step)
            self.assertNotRegex(step.get("run", ""), r"\bcd\b")

    def test_codeql(self):
        wf = load_workflows()["codeql.yml"]
        on = triggers(wf)
        self.assertIn("pull_request", on)
        # A Markdown-, book/- or site/-only pull request skips it, with the
        # same list as ci.yml's push trigger. That is safe only while
        # CodeQL is not a required check: one that never reports blocks
        # the merge.
        ci = load_workflows()["ci.yml"]
        self.assertEqual(on["pull_request"]["paths-ignore"],
                         triggers(ci)["push"]["paths-ignore"])
        self.assertNotIn("paths-ignore", on["push"])
        self.assertEqual(on["push"]["branches"], ["main"])
        self.assertTrue(on["schedule"][0]["cron"])
        self.assertEqual(wf["permissions"], {"contents": "read"})
        job = next(iter(jobs(wf).values()))
        self.assertEqual(job["permissions"], {"contents": "read", "security-events": "write"})
        self.assertEqual(sorted(job["strategy"]["matrix"]["language"]), ["actions", "rust"])
        # The integration tests and the unit tests in files of their own
        # are left out, and nothing else.
        init = next(s for s in job["steps"] if step_uses(s, "github/codeql-action/init"))
        config = yaml.safe_load(init["with"]["config"])
        self.assertEqual(
            config,
            {
                "paths-ignore": [
                    "crates/*/tests/**",
                    "crates/*/src/**/tests.rs",
                    "crates/*/src/**/*_tests.rs",
                ]
            },
        )

    def test_codeql_skips_only_tests(self):
        # codeql.yml skips every tests.rs and *_tests.rs under crates/*/src.
        # That hides nothing only while each such file is a test module:
        # declared `mod NAME;` in its parent module, behind #[cfg(test)].
        crates = os.path.join(ROOT, "crates")
        found = []
        for crate in sorted(os.listdir(crates)):
            src = os.path.join(crates, crate, "src")
            for d, _, files in os.walk(src):
                for name in sorted(files):
                    if name == "tests.rs" or name.endswith("_tests.rs"):
                        found.append(os.path.join(d, name))
                        with self.subTest(file=os.path.relpath(found[-1], ROOT)):
                            self.assertTrue(
                                declared_as_test_module(src, d, name[:-3]),
                                "CodeQL skips this file (codeql.yml), but its parent"
                                " module does not declare it behind #[cfg(test)]",
                            )
        self.assertTrue(found, "no test files found: has the layout changed?")

    def test_scorecard(self):
        wf = load_workflows()["scorecard.yml"]
        on = triggers(wf)
        self.assertEqual(on["push"]["branches"], ["main"])
        self.assertTrue(on["schedule"][0]["cron"])
        self.assertIn("branch_protection_rule", on)
        # Scorecard publishes only from a workflow with no top-level write.
        self.assertEqual(wf["permissions"], {})
        self.assertNotIn("env", wf)
        self.assertNotIn("defaults", wf)
        job = next(iter(jobs(wf).values()))
        self.assertEqual(job["permissions"], {"security-events": "write", "id-token": "write"})
        steps = job["steps"]
        card = next(s for s in steps if step_uses(s, "ossf/scorecard-action"))
        self.assertIs(card["with"]["publish_results"], True)
        self.assertTrue(any(step_uses(s, "github/codeql-action/upload-sarif") for s in steps))
        self.assertFalse(any("run" in s for s in steps), "Scorecard allows no run steps here")

    def test_nightly_fuzz(self):
        wf = load_workflows()["nightly.yml"]
        on = triggers(wf)
        self.assertTrue(on["schedule"][0]["cron"])
        self.assertIn("workflow_dispatch", on)
        self.assertEqual(wf["permissions"], {"contents": "read"})
        text = job_text("nightly.yml", "fuzz")
        self.assertIn("tools/ci.sh fuzz", text)
        self.assertIn("FUZZ_SECONDS: 600", text)
        self.assertIn("if: failure()", text)        # the crash upload
        self.assertIn("fuzz/artifacts", text)
        # The corpus carries over from night to night, also after a crash.
        steps = jobs(wf)["fuzz"]["steps"]
        restore = [s for s in steps if step_uses(s, "actions/cache/restore")]
        save = [s for s in steps if step_uses(s, "actions/cache/save")]
        self.assertEqual(len(restore), 1)
        self.assertEqual(len(save), 1)
        self.assertEqual(restore[0]["with"]["path"], "fuzz/corpus")
        self.assertEqual(save[0]["with"]["path"], "fuzz/corpus")
        self.assertEqual(save[0]["if"], "always()")
        self.assertIn("${{ github.run_id }}", restore[0]["with"]["key"])
        self.assertTrue(restore[0]["with"]["key"].startswith(restore[0]["with"]["restore-keys"].strip()))
        # The same cargo-fuzz as ci.yml, which tools/dev-setup.sh reads.
        pin = re.compile(r"cargo-fuzz@([0-9.]+)")
        self.assertEqual(pin.findall(text), pin.findall(job_text("ci.yml", "fuzz-build")))
        self.assertIn("fallback: cargo-install", text)

    def test_nightly_miri(self):
        # Miri runs nightly, in the same scheduled workflow as fuzzing.
        text = job_text("nightly.yml", "miri")
        self.assertIn("tools/ci.sh miri", text)
        self.assertIn("fuzz/rust-toolchain.toml", text)
        self.assertIn("--component miri", text)

    def test_nightly_coverage(self):
        # Coverage runs nightly and goes to Codecov with OIDC: no stored
        # token, and only this job may ask GitHub for one.
        job = jobs(load_workflows()["nightly.yml"])["coverage"]
        self.assertEqual(job["permissions"], {"contents": "read", "id-token": "write"})
        self.assertIn("tools/ci.sh coverage", job_text("nightly.yml", "coverage"))
        upload = [s for s in job["steps"] if step_uses(s, "codecov/codecov-action")]
        self.assertEqual(len(upload), 1)
        with_ = upload[0]["with"]
        self.assertIs(with_["use_oidc"], True)
        self.assertNotIn("token", with_)
        self.assertIs(with_["fail_ci_if_error"], False)
        self.assertRegex(with_["version"], r"^v[0-9]+\.[0-9]+\.[0-9]+$")
        self.assertEqual(with_["files"], "target/coverage/lcov.info")
        for name, wf in load_workflows().items():
            for job_name, other in jobs(wf).items():
                if (name, job_name) != ("nightly.yml", "coverage"):
                    self.assertFalse(any(step_uses(s, "codecov/codecov-action") for s in other.get("steps", [])),
                                     f"{name}: {job_name}")


def dedicated_runs_on(size, fallback, needs="changes"):
    """runs-on of a job that a core maintainer's run sends to the dedicated
    runners (ADR-0066-dedicated-runners), else to fallback, its own GitHub
    runner."""
    return (f"${{{{ needs.{needs}.outputs.dedicated == 'true' && "
            f"fromJSON(needs.{needs}.outputs.{size}) || '{fallback}' }}}}")


class DedicatedRunnerTests(unittest.TestCase):
    """Core maintainers' jobs on the dedicated runners
    (ADR-0066-dedicated-runners): ci.yml's changes job decides, and only
    these jobs follow it."""

    MOVED = {"fuzz-build": ("large", "ubuntu-latest"), "typecheck": ("large", "ubuntu-26.04"),
             "workflows": ("small", "ubuntu-latest"), "deny": ("small", "ubuntu-latest"),
             "web-app": ("small", "ubuntu-latest")}
    # The matrix jobs move their two musl Linux entries, x86_64 to a large
    # runner and arm64 to an arm64 one. Of Windows only the ARM64 tests move:
    # its release build and x86_64 stay on GitHub. So do a prerelease run's
    # other entries (gnu, the Mac), as dedicated is false there.
    CHECK_RUNNER = ("${{ needs.changes.outputs.dedicated == 'true' && ("
                    "matrix.target == 'x86_64-unknown-linux-musl' && needs.changes.outputs.large || "
                    "matrix.target == 'aarch64-unknown-linux-musl' && needs.changes.outputs.arm64"
                    ") || matrix.runner }}")
    RELEASE_BUILD_RUNS_ON = ("${{ needs.changes.outputs.dedicated == 'true' && ("
                             "matrix.target == 'x86_64-unknown-linux-musl' && "
                             "fromJSON(needs.changes.outputs.large) || "
                             "matrix.target == 'aarch64-unknown-linux-musl' && "
                             "fromJSON(needs.changes.outputs.arm64)"
                             ") || matrix.runner }}")
    WINDOWS_RUNS_ON = ("${{ needs.changes.outputs.dedicated == 'true' && "
                       "matrix.target == 'aarch64-pc-windows-msvc' && "
                       "fromJSON(needs.changes.outputs.windows_arm64) || matrix.os }}")
    # macos.yml's check: our Mac's labels, else GitHub's.
    MAC_RUNNER = "${{ needs.changes.outputs.dedicated == 'true' && needs.changes.outputs.macos || 'macos-26' }}"
    CHECK_YML_RUNS_ON = ("${{ startsWith(inputs.runner, '[') && fromJSON(inputs.runner) "
                         "|| inputs.runner }}")
    WORDS = re.compile(r"self-hosted|macosx-26|outputs\.(dedicated|large|small|freebsd|freebsd_arm64|arm64|macos|windows_arm64)\b")

    def setUp(self):
        self.ci = load_workflows()["ci.yml"]

    def test_changes_runs_the_rule(self):
        changes = jobs(self.ci)["changes"]
        (step,) = [s for s in changes["steps"] if s.get("id") == "runners"]
        self.assertEqual(step["run"].strip(),
                         '.github/scripts/dedicated-runners.sh >> "$GITHUB_OUTPUT"')
        self.assertEqual(step["env"], {
            "DEDICATED_RUNNERS": "${{ vars.DEDICATED_RUNNERS }}",
            "DEDICATED_RUNNER_USERS": "${{ vars.DEDICATED_RUNNER_USERS }}",
            "NOT_DEDICATED": "${{ inputs.plan && '1' || '' }}"})
        # The program is in the checkout, which only these events have.
        self.assertEqual(step["if"], "github.event_name == 'pull_request' || "
                                     "github.event_name == 'push'")
        ids = [s.get("id") for s in changes["steps"]]
        self.assertLess(ids.index("runners"), ids.index("changes"))
        for name in ("dedicated", "large", "small", "arm64", "windows_arm64"):
            self.assertEqual(changes["outputs"][name], f"${{{{ steps.runners.outputs.{name} }}}}")

    def test_macos_yml_runs_the_rule(self):
        # As ci.yml's changes job, but without NOT_DEDICATED: macos.yml is
        # never part of a prerelease run, which has its Mac in ci.yml.
        changes = jobs(load_workflows()["macos.yml"])["changes"]
        self.assertEqual(changes["runs-on"], "ubuntu-latest")
        (step,) = [s for s in changes["steps"] if s.get("id") == "runners"]
        self.assertEqual(step["run"].strip(),
                         '.github/scripts/dedicated-runners.sh >> "$GITHUB_OUTPUT"')
        self.assertEqual(step["env"], {
            "DEDICATED_RUNNERS": "${{ vars.DEDICATED_RUNNERS }}",
            "DEDICATED_RUNNER_USERS": "${{ vars.DEDICATED_RUNNER_USERS }}"})
        ids = [s.get("id") for s in changes["steps"]]
        self.assertLess(ids.index("runners"), ids.index("changes"))
        self.assertEqual(set(changes["outputs"]), {"code", "scripts", "dedicated", "macos"})
        for name in ("dedicated", "macos"):
            self.assertEqual(changes["outputs"][name], f"${{{{ steps.runners.outputs.{name} }}}}")
        self.assertEqual(jobs(load_workflows()["macos.yml"])["check"]["with"]["runner"], self.MAC_RUNNER)

    def test_prerelease_runs_stay_on_github(self):
        # Only ci.yml is part of a prerelease run, and there the rule is told.
        for name, wf in load_workflows().items():
            for job_name, job in jobs(wf).items():
                for s in job.get("steps", []):
                    if "dedicated-runners.sh" in s.get("run", "") and name == "ci.yml":
                        self.assertEqual(s["env"]["NOT_DEDICATED"], "${{ inputs.plan && '1' || '' }}")

    def test_changes_and_ci_result_stay_on_github(self):
        # They must run when the dedicated runners are down.
        for name in ("changes", "ci-result"):
            self.assertEqual(jobs(self.ci)[name]["runs-on"], "ubuntu-latest")

    def test_moved_jobs(self):
        for name, (size, fallback) in self.MOVED.items():
            with self.subTest(name):
                job = jobs(self.ci)[name]
                self.assertEqual(job["runs-on"], dedicated_runs_on(size, fallback))
                self.assertIn("changes", job["needs"] if isinstance(job["needs"], list)
                              else [job["needs"]])

    def test_matrix_jobs_move_musl_linux_and_the_arm64_windows_tests_only(self):
        self.assertEqual(jobs(self.ci)["check"]["with"]["runner"], self.CHECK_RUNNER)
        self.assertEqual(jobs(self.ci)["release-build"]["runs-on"], self.RELEASE_BUILD_RUNS_ON)
        self.assertEqual(jobs(self.ci)["windows"]["runs-on"], self.WINDOWS_RUNS_ON)

    def test_pandoc_installs_on_a_long_lived_windows(self):
        # Move-Item puts the new folder inside one that an earlier job left.
        steps = {s.get("name"): s for s in jobs(self.ci)["release-build"]["steps"]}
        run = steps["Install pandoc"]["run"]
        self.assertLess(run.index('rm -rf "$LOCALAPPDATA/Pandoc"'), run.index("Move-Item"))

    def test_check_yml_takes_a_list_or_a_name(self):
        # A JSON list from ci.yml, a plain name from macos.yml.
        job = jobs(load_workflows()["check.yml"])["check"]
        self.assertEqual(job["runs-on"], self.CHECK_YML_RUNS_ON)

    def test_volumes_are_unmounted_on_a_long_lived_runner(self):
        # A dedicated runner keeps its temp folder's mounts from job to job:
        # check.yml unmounts what an earlier job left, and its own at the end.
        steps = jobs(load_workflows()["check.yml"])["check"]["steps"]
        names = [s.get("name") for s in steps]
        make = steps[names.index("Make FAT32 and exFAT volumes for the tests on them")]
        linux = make["run"].split('if [ "$RUNNER_OS" = "macOS" ]')[1].split("else", 1)[1]
        self.assertLess(linux.index("unmount_volumes"), linux.index("mkdir irfat32 irexfat"))
        (done,) = [s for s in steps if s.get("name") == "Unmount the FAT32 and exFAT volumes"]
        # On GitHub's Macs, which are wiped, nothing changes.
        self.assertEqual(done["if"], "always() && (runner.os == 'Linux' || runner.environment == 'self-hosted')")
        self.assertGreater(steps.index(done), names.index("Format, clippy and tests"))
        for run in (make["run"], done["run"]):
            self.assertIn("sudo umount", run)

    def test_mac_volumes_are_detached_on_a_long_lived_mac(self):
        # A dedicated Mac is not wiped either: a volume a job that died left
        # attached would take /Volumes/IRFAT32, and the new one would get
        # "/Volumes/IRFAT32 1", so the tests would run on the old one.
        steps = jobs(load_workflows()["check.yml"])["check"]["steps"]
        names = [s.get("name") for s in steps]
        make = steps[names.index("Make FAT32 and exFAT volumes for the tests on them")]
        mac = make["run"].split('if [ "$RUNNER_OS" = "macOS" ]')[1].split("else", 1)[0]
        self.assertLess(mac.index("detach_volumes"), mac.index("hdiutil create"))
        self.assertIn('hdiutil detach -force "$v"', mac)
        self.assertLess(mac.index("rm -f irfat32.dmg irexfat.dmg"), mac.index("hdiutil create"))
        (done,) = [s for s in steps if s.get("name") == "Unmount the FAT32 and exFAT volumes"]
        self.assertIn('hdiutil detach -force "$v"', done["run"])

    def test_tool_installs_work_on_a_long_lived_mac(self):
        steps = {s.get("name"): s for s in jobs(load_workflows()["check.yml"])["check"]["steps"]}
        # Homebrew's rsync stays on a dedicated Mac: no reinstall, which
        # would update Homebrew and maybe rsync in the middle of a job.
        rsync = steps["Install rsync (reference implementation for the comparison test)"]["run"]
        self.assertIn("brew list --versions rsync > /dev/null || brew install rsync", rsync)
        # pandoc unpacks over a copy an earlier job left, without asking.
        pandoc = steps["Install pandoc and mandoc (to build the man pages)"]["run"]
        self.assertIn('unzip -oq "$RUNNER_TEMP/$f" -d "$RUNNER_TEMP"', pandoc)

    def test_no_other_job_uses_the_dedicated_runners(self):
        allowed = {("ci.yml", name) for name in (*self.MOVED, "changes", "check", "release-build", "windows")}
        allowed |= {("check.yml", "check"), ("freebsd.yml", "runners"), ("freebsd.yml", "freebsd"),
                    ("macos.yml", "changes"), ("macos.yml", "check")}
        for wf_name, wf in load_workflows().items():
            for name, job in jobs(wf).items():
                if (wf_name, name) in allowed:
                    continue
                with self.subTest(f"{wf_name} {name}"):
                    self.assertIsNone(self.WORDS.search(yaml.safe_dump(job)))


def dist_config():
    with open(os.path.join(ROOT, "dist-workspace.toml"), "rb") as f:
        return tomllib.load(f)


def ci_job_calls(job):
    """The calls of run() and run_quiet() with a list of words in job_JOB
    of tools/ci.py, the program tools/ci.sh runs. A list named by a
    top-level constant (SCRIPT_TESTS) counts as the list itself."""
    with open(os.path.join(ROOT, "tools", "ci.py")) as f:
        program = ast.parse(f.read())
    lists = {t.id: node.value for node in program.body if isinstance(node, ast.Assign)
             and isinstance(node.value, ast.List) for t in node.targets if isinstance(t, ast.Name)}
    fn = "job_" + job.replace("-", "_")
    for node in program.body:
        if isinstance(node, ast.FunctionDef) and node.name == fn:
            calls = [c for c in ast.walk(node) if isinstance(c, ast.Call)
                     and getattr(c.func, "id", None) in ("run", "run_quiet") and c.args]
            for c in calls:
                if isinstance(c.args[0], ast.Name) and c.args[0].id in lists:
                    c.args[0] = lists[c.args[0].id]
            return [c for c in calls if isinstance(c.args[0], ast.List)]
    raise AssertionError(f"no {fn} in tools/ci.py")


def ci_job_words(job):
    """The commands of job_JOB in tools/ci.py, each as one line of its
    literal words, for a check that two words follow each other."""
    return "\n".join(" ".join(e.value for e in c.args[0].elts
                              if isinstance(e, ast.Constant) and isinstance(e.value, str))
                     for c in ci_job_calls(job))


def step_uses(step, action):
    return step.get("uses", "").split("@")[0] == action


class AttestationTests(unittest.TestCase):
    ATTEST = "actions/attest"
    WRITE = {"id-token": "write", "attestations": "write"}

    def test_dist_attestations_on(self):
        self.assertIs(dist_config()["dist"].get("github-attestations"), True)

    def test_release_creates_a_draft(self):
        # A maintainer signs the files, then publishes the draft by hand.
        lines = [l for l in read("release.yml").splitlines() if "gh release create" in l]
        self.assertEqual(len(lines), 1)
        self.assertIn("--draft", lines[0])

    def test_release_yml_attests(self):
        wf = load_workflows()["release.yml"]
        attesting = [j for j in jobs(wf).values()
                     if any(step_uses(s, self.ATTEST) for s in j.get("steps", []))]
        self.assertTrue(attesting, "release.yml attests nothing")
        for j in attesting:
            perms = {**(wf.get("permissions") or {}), **(j.get("permissions") or {})}
            for k, v in self.WRITE.items():
                self.assertEqual(perms.get(k), v)

    def test_every_release_file_attested(self):
        # By default dist attests only the per-target archives; our installer,
        # the Homebrew formula and the checksum files go unattested. In the
        # host phase it attests everything it is about to publish.
        self.assertEqual(dist_config()["dist"].get("github-attestations-phase"), "host")
        host = jobs(load_workflows()["release.yml"])["host"]
        steps = [s for s in host["steps"] if step_uses(s, self.ATTEST)]
        self.assertEqual(len(steps), 1)
        self.assertEqual(steps[0]["with"]["subject-path"].strip(), "artifacts/*")

    def test_installer_is_ours(self):
        # Our installer (packaging/installer) replaces dist's shell installer,
        # so it can install the man pages too.
        dist = dist_config()["dist"]
        self.assertEqual(dist["installers"], ["homebrew"])
        # The PowerShell one is ours too, for Windows.
        extra = dist["extra-artifacts"]
        self.assertEqual([e["artifacts"] for e in extra],
                         [["irsync-installer.sh"], ["irsync-installer.ps1"]])
        for e in extra:
            self.assertEqual(e["build"], ["packaging/installer/build-installer.sh", "target/distrib",
                                          e["artifacts"][0]])

    def test_packages_attested_not_uploaded(self):
        self.assertNotIn("gh release upload", read("packages.yml"))
        job = jobs(load_workflows()["packages.yml"])["packages"]
        steps = [s for s in job["steps"] if step_uses(s, self.ATTEST)]
        self.assertEqual(len(steps), 1)
        self.assertIn("runner.temp }}/packages/", steps[0]["with"]["subject-path"])
        self.assertEqual(steps[0]["if"], "${{ !inputs.dry-run }}")
        for k, v in self.WRITE.items():
            self.assertEqual(job["permissions"].get(k), v)

    def test_packages_build_the_synology_packages(self):
        # ADR-0079-synology-packages: stable and beta releases get two .spk
        # files, added to the package sources after the apt and dnf repo;
        # an alpha gets none.
        job = jobs(load_workflows()["packages.yml"])["packages"]
        runs = [s.get("run", "") for s in job["steps"]]
        version = next(i for i, r in enumerate(runs) if "check-release-tag.sh" in r)
        self.assertIn("SYNOLOGY=", runs[version])
        build = next(i for i, r in enumerate(runs) if "build-packages.sh" in r)
        spk = next(i for i, r in enumerate(runs) if "build-spk.sh" in r)
        repo = next(i for i, r in enumerate(runs) if "update-repo.sh" in r)
        source = next(i for i, r in enumerate(runs) if "update-spk-source.sh" in r)
        copy = next(i for i, r in enumerate(runs) if "repo-version.sh copy" in r)
        self.assertLess(build, spk)
        self.assertLess(repo, source)
        self.assertLess(source, copy)
        for i in (spk, source):
            self.assertEqual(job["steps"][i]["if"],
                             "steps.repo.outputs.have != 'true' && env.SYNOLOGY == 'true'")

    def test_container_image_signed_and_attested(self):
        # ADR-0055: pushed by digest, checked, then tagged, signed and
        # attested; a dry run pushes, signs and attests nothing.
        job = jobs(load_workflows()["publish-container.yml"])["container"]
        self.assertEqual(env_name(job), "release")
        self.assertEqual(job["permissions"],
                         {"contents": "read", "packages": "write", **self.WRITE})
        steps = job["steps"]
        attest = [s for s in steps if step_uses(s, self.ATTEST)]
        self.assertEqual(len(attest), 1)
        for s in attest:
            self.assertEqual(s["if"], "${{ !inputs.dry-run }}")
            self.assertEqual(s["with"]["subject-digest"], "${{ steps.build.outputs.digest }}")
            self.assertEqual(s["with"]["push-to-registry"], True)
        runs = [s.get("run", "") for s in steps]
        build = next(i for i, r in enumerate(runs) if "--push" in r)
        self.assertIn("image.sh smoke", runs[build])
        tag = next(i for i, r in enumerate(runs) if "imagetools create" in r)
        sign = next(i for i, r in enumerate(runs) if "cosign sign" in r)
        self.assertLess(build, tag)
        self.assertLess(tag, sign)
        self.assertIn('"$IMAGE@$DIGEST"', runs[sign])
        self.assertNotIn("secrets.", read("publish-container.yml"))
        for i in (build, tag, sign):
            self.assertEqual(steps[i]["if"], "${{ !inputs.dry-run }}")

    def test_package_callers_grant_attest_permissions(self):
        perms = jobs(load_workflows()["release-distribute.yml"])["packages"]["permissions"]
        self.assertEqual(perms, {"contents": "read", **self.WRITE})


RELEASE_SECRET = re.compile(r"secrets\.(PACKAGES_\w+|HOMEBREW_TAP_TOKEN|WINGET_TOKEN)")


def env_name(job):
    e = job.get("environment")
    return e.get("name") if isinstance(e, dict) else e


class PrepareTests(unittest.TestCase):
    NAME = "release-prepare.yml"

    def wf(self):
        return load_workflows()[self.NAME]

    def test_starts_only_by_hand(self):
        on = triggers(self.wf())
        self.assertEqual(set(on), {"workflow_dispatch"})
        self.assertEqual(set(on["workflow_dispatch"]["inputs"]), 
                         {"candidate", "version", "fixed-branch"})

    def test_one_run_at_a_time(self):
        self.assertEqual(self.wf()["concurrency"],
                         {"group": "release-prepare", "cancel-in-progress": False})

    def test_check_job_has_no_secrets(self):
        job = jobs(self.wf())["check"]
        self.assertNotIn("secrets.", job_text(self.NAME, "check"))
        self.assertIsNone(env_name(job))
        self.assertIn("prepare-check.sh", job_text(self.NAME, "check"))

    def test_push_job_in_release_branch_env(self):
        job = jobs(self.wf())["push"]
        self.assertEqual(env_name(job), "release-branch")
        self.assertIn("check", job["needs"])
        checkout = [s for s in job["steps"] if s.get("uses", "").startswith("actions/checkout@")]
        self.assertEqual(len(checkout), 1)
        self.assertEqual(checkout[0]["with"]["ssh-key"], "${{ secrets.RELEASE_BRANCH_KEY }}")
        self.assertEqual(checkout[0]["with"]["fetch-depth"], 0)
        self.assertIn("prepare-branch.sh", job_text(self.NAME, "push"))

    def test_check_job_can_list_runs(self):
        # statuses: the result of a candidate.
        self.assertEqual(jobs(self.wf())["check"]["permissions"],
                         {"contents": "read", "actions": "read", "statuses": "read"})

    def test_push_job_checks_again_right_before_it_pushes(self):
        # The approval can take hours: a draft, a pin or a gate run may have
        # appeared, and main may have moved, since the check job.
        job = jobs(self.wf())["push"]
        # Drafts are visible only with write access; runs need actions: read.
        self.assertEqual(job["permissions"], {"contents": "write", "actions": "read"})
        runs = [s.get("run", "") for s in job["steps"]]
        busy = next(i for i, r in enumerate(runs) if "prepare-busy.sh" in r)
        push = next(i for i, r in enumerate(runs) if "prepare-branch.sh" in r)
        self.assertLess(busy, push)
        self.assertIn('"$MAIN_SHA"', runs[push])
        self.assertEqual(job["env"]["MAIN_SHA"], "${{ github.sha }}")
        # A candidate by the commit that was checked, never by its name.
        self.assertIn('--candidate "$LINE" "$CANDIDATE_SHA"', runs[push])
        self.assertEqual(job["env"]["CANDIDATE_SHA"], "${{ needs.check.outputs.candidate }}")
        self.assertNotIn("inputs.candidate", job_text(self.NAME, "push"))

    def test_inputs_only_through_env(self):
        for job_id, job in jobs(self.wf()).items():
            for step in job.get("steps", []):
                self.assertNotIn("${{", step.get("run", ""), f"{job_id}: {step.get('name')}")

    def test_points_to_the_gate(self):
        self.assertIn("release-gate.yml --ref", job_text(self.NAME, "push"))


class EnvironmentTests(unittest.TestCase):
    def test_branch_key_only_in_release_branch_env(self):
        found = False
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                if "secrets.RELEASE_BRANCH_KEY" in job_text(name, job_id):
                    found = True
                    self.assertEqual(env_name(job), "release-branch", f"{name}: {job_id}")
                    self.assertNotIn("uses", job, f"{name}: {job_id}")
        self.assertTrue(found)

    def test_candidate_key_only_in_candidate_branch_env(self):
        found = [(name, job_id, env_name(job)) for name, wf in load_workflows().items()
                 for job_id, job in jobs(wf).items()
                 if "secrets.CANDIDATE_APP_KEY" in job_text(name, job_id)]
        self.assertEqual(found, [("candidate.yml", "candidate", "candidate-branch")])

    def test_release_secrets_only_in_release_env(self):
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                if "uses" in job:
                    continue  # a call: checked by test_callers_pass_no_release_secrets
                if RELEASE_SECRET.search(job_text(name, job_id)):
                    self.assertEqual(env_name(job), "release", f"{name}: {job_id}")

    def test_callers_pass_no_release_secrets(self):
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                if job.get("uses", "").startswith("./"):
                    secrets = job.get("secrets")
                    if isinstance(secrets, dict):
                        self.assertFalse(
                            [k for k in secrets if RELEASE_SECRET.search(f"secrets.{k}")],
                            f"{name}: {job_id} passes release secrets")
        call = triggers(load_workflows()["packages.yml"])["workflow_call"]
        self.assertNotIn("secrets", call)

    def test_release_env_callers_inherit_secrets(self):
        # A called workflow's job sees its environment's secrets only when the
        # caller passes `secrets: inherit`: without it they arrive empty (seen
        # on the v0.1.0-beta.2 distribute dry run).
        for job_id, job in jobs(load_workflows()["release-distribute.yml"]).items():
            target = job.get("uses", "")
            if target in ("./.github/workflows/packages.yml",
                          "./.github/workflows/publish-homebrew.yml",
                          "./.github/workflows/publish-winget.yml"):
                self.assertEqual(job.get("secrets"), "inherit", job_id)
        # The same for the Mac build's macos-signing secrets, which
        # release.yml reads when prerelease.yml calls it (seen on the
        # v0.1.0-beta.11 prerelease run).
        build = jobs(load_workflows()["prerelease.yml"])["build"]
        self.assertEqual(build.get("uses"), "./.github/workflows/release.yml")
        self.assertEqual(build.get("secrets"), "inherit")

    def test_gate_has_no_release_env_jobs(self):
        # The gate hands packages and Homebrew to the distribute run it starts.
        for job_id, job in jobs(load_workflows()["release-gate.yml"]).items():
            self.assertNotIn(job.get("uses"), ("./.github/workflows/packages.yml",
                                               "./.github/workflows/publish-homebrew.yml",
                                               "./.github/workflows/publish-winget.yml"),
                             job_id)

    def test_cloudflare_pub_in_site_env(self):
        wf = load_workflows()["site.yml"]
        found = False
        for job_id, job in jobs(wf).items():
            if "secrets.CLOUDFLARE_API_TOKEN_PUB" in job_text("site.yml", job_id):
                found = True
                self.assertEqual(env_name(job), "site", job_id)
        self.assertTrue(found)

    def test_promote_checks_the_versions_before_it_deploys(self):
        # irsync.org must not show a version that is not published: the
        # promote job reads the build's VERSIONS before it deploys.
        steps = jobs(load_workflows()["site.yml"])["promote"]["steps"]
        runs = [str(s.get("run", "")) for s in steps]
        check = [i for i, r in enumerate(runs) if "versions.py promotable site-out/VERSIONS" in r]
        deploy = [i for i, s in enumerate(steps)
                  if "CLOUDFLARE_API_TOKEN_PUB" in str(s.get("env", ""))]
        self.assertEqual(len(check), 1, runs)
        self.assertEqual(len(deploy), 1)
        self.assertLess(check[0], deploy[0])
        # Only the explicit input skips it.
        self.assertEqual(steps[check[0]].get("if"), "${{ !inputs.allow-unpublished }}")
        inputs = triggers(load_workflows()["site.yml"])["workflow_dispatch"]["inputs"]
        self.assertEqual(inputs["allow-unpublished"]["default"], False)

    def test_promote_takes_the_newest_staging_run_whatever_its_state(self):
        # With --status success it would ship the run before a failed or
        # running one, without a word.
        steps = jobs(load_workflows()["site.yml"])["promote"]["steps"]
        download = [str(s.get("run", "")) for s in steps if "gh run download" in str(s.get("run", ""))]
        self.assertEqual(len(download), 1)
        self.assertNotIn("--status success", download[0])
        self.assertIn("conclusion", download[0])

    def test_site_deploys_try_again(self):
        # A passing Cloudflare API error failed staging once and marked main
        # as failing until the job was re-run (#673): each deploy tries
        # three times, 30 s apart, and fails the job if every try fails.
        deploys = []
        for job in jobs(load_workflows()["site.yml"]).values():
            for step in job.get("steps", []):
                run = str(step.get("run", ""))
                if "wrangler@" in run:
                    deploys.append(run)
        self.assertEqual(len(deploys), 2)
        for run in deploys:
            self.assertIn("for try in 1 2 3; do", run)
            self.assertIn("exit 0", run)
            self.assertIn("sleep 30", run)
            self.assertTrue(run.rstrip().endswith("exit 1"), run)

    def test_site_check_blocks_pull_requests_without_secrets(self):
        # A book- or site-only pull request skips CI's builds, so CI calls
        # site.yml to build and check it, and CI result waits for that
        # (#602, #612): on the same files as the push to main, in a job that
        # sees no secret. Only the push deploys.
        wf = load_workflows()["site.yml"]
        on = triggers(wf)
        self.assertNotIn("pull_request", on)
        self.assertIn("workflow_call", on)
        ci = jobs(load_workflows()["ci.yml"])
        caller = ci["site"]
        self.assertEqual(caller["uses"], "./.github/workflows/site.yml")
        self.assertNotIn("secrets", caller)
        self.assertEqual(caller["if"], "github.event_name == 'pull_request' && "
                                       "needs.changes.outputs.site == 'true'")
        self.assertIn("site", ci["ci-result"]["needs"])
        # code-changed.py decides when, from the push paths.
        with open(os.path.join(ROOT, ".github", "scripts", "code-changed.py")) as f:
            tree = ast.parse(f.read())
        site = [ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                and any(getattr(t, "id", None) == "SITE" for t in n.targets)]
        self.assertEqual(site, [[p.replace("/**", "/*") for p in on["push"]["paths"]]])
        # The repository docs whose links check.py checks are among them, so
        # a change to one alone still runs the check (#926).
        with open(os.path.join(ROOT, "site", "tools", "check.py")) as f:
            tree = ast.parse(f.read())
        docs = [ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                and any(getattr(t, "id", None) == "REPO_DOCS" for t in n.targets)]
        self.assertEqual(len(docs), 1)
        for doc in docs[0]:
            self.assertIn(doc, on["push"]["paths"])
        # GitHub refuses to start CI when a job of the called workflow, even
        # one that does not run, asks for more than the caller allows.
        allowed = caller.get("permissions") or {}
        for job_id, job in jobs(wf).items():
            asked = job.get("permissions") or wf.get("permissions") or {}
            for scope, level in asked.items():
                if level != "none":
                    self.assertIn(allowed.get(scope), (level, "write"), f"{job_id}: {scope}")
        build = jobs(wf)["build"]
        self.assertNotIn("secrets.", job_text("site.yml", "build"))
        self.assertIsNone(build.get("environment"))
        staging = jobs(wf)["staging"]
        self.assertEqual(staging["needs"], "build")
        self.assertEqual(staging["if"], "github.event_name == 'push'")
        self.assertEqual(env_name(staging), "site")
        for job_id in jobs(wf):
            if "secrets.CLOUDFLARE_API_TOKEN_DEV" in job_text("site.yml", job_id):
                self.assertEqual(job_id, "staging")

    def test_dist_homebrew_replaced(self):
        # dist 0.34.0 writes `uses: $/.github/...` for a local custom publish
        # job, so the release gate publishes the formula instead (see
        # publish-homebrew.yml). release.yml then needs no secrets at all.
        self.assertEqual(dist_config()["dist"]["publish-jobs"], [])
        self.assertNotIn("publish-homebrew-formula", jobs(load_workflows()["release.yml"]))
        self.assertIsNone(RELEASE_SECRET.search(read("release.yml")))

    def homebrew_caller(self):
        callers = [j for j in jobs(load_workflows()["release-distribute.yml"]).values()
                   if j.get("uses") == "./.github/workflows/publish-homebrew.yml"]
        self.assertEqual(len(callers), 1)
        return callers[0]

    def test_homebrew_job_skips_prereleases(self):
        distribute = self.homebrew_caller()
        self.assertEqual(distribute["if"], "needs.check.outputs.homebrew == 'true'")

    def test_homebrew_job_in_release_env(self):
        own = jobs(load_workflows()["publish-homebrew.yml"])["homebrew"]
        self.assertEqual(env_name(own), "release")

    def test_formula_script_runs_before_the_tap_token(self):
        # formula-man-pages.sh is repo code. It runs before the tap is checked
        # out with HOMEBREW_TAP_TOKEN, so the token is never on disk while it
        # runs, and the irsync checkout keeps no credentials either.
        steps = jobs(load_workflows()["publish-homebrew.yml"])["homebrew"]["steps"]
        script = [i for i, s in enumerate(steps)
                  if "formula-man-pages.sh" in s.get("run", "")]
        token = [i for i, s in enumerate(steps)
                 if step_uses(s, "actions/checkout")
                 and "secrets.HOMEBREW_TAP_TOKEN" in str((s.get("with") or {}).get("token", ""))]
        self.assertEqual(len(script), 1)
        self.assertEqual(len(token), 1)
        self.assertLess(script[0], token[0])
        irsync = [s for s in steps[:script[0]] if step_uses(s, "actions/checkout")
                  and (s.get("with") or {}).get("path") == "irsync"]
        self.assertEqual(len(irsync), 1)
        self.assertIs(irsync[0]["with"].get("persist-credentials"), False)

    def crates_caller(self):
        callers = [j for j in jobs(load_workflows()["release-distribute.yml"]).values()
                   if j.get("uses") == "./.github/workflows/publish-crates.yml"]
        self.assertEqual(len(callers), 1)
        return callers[0]

    def test_crates_job_runs_when_the_check_says(self):
        caller = self.crates_caller()
        self.assertEqual(caller["if"], "needs.check.outputs.crates == 'true'")
        # Trusted publishing: no secret goes to crates.io's job.
        self.assertNotIn("secrets", caller)

    def test_crates_job_in_release_env(self):
        # crates.io's trusted publisher names release-distribute.yml and the
        # environment `release`: changing either stops publishing.
        own = jobs(load_workflows()["publish-crates.yml"])["crates"]
        self.assertEqual(env_name(own), "release")
        self.assertEqual(own["permissions"], {"contents": "read", "id-token": "write"})

    def test_crates_publish_builds_nothing(self):
        # No build script may run while the job can get a crates.io token:
        # the release gate built the packed crates already, so cargo publish
        # skips that with --no-verify. The token is only in its step.
        job = jobs(load_workflows()["publish-crates.yml"])["crates"]
        self.assertNotIn("CARGO_REGISTRY_TOKEN", str(job.get("env")))
        steps = job["steps"]
        auth = [i for i, s in enumerate(steps) if step_uses(s, "rust-lang/crates-io-auth-action")]
        self.assertEqual(len(auth), 1)
        cargo = [i for i, s in enumerate(steps) if "cargo " in s.get("run", "")]
        for i in cargo:
            run = steps[i]["run"]
            if i < auth[0]:
                self.assertIn("cargo --version", run)
            else:
                self.assertIn("cargo publish", run)
                self.assertIn("--no-verify", run)
        token = [i for i, s in enumerate(steps)
                 if "CARGO_REGISTRY_TOKEN" in str(s.get("env", ""))]
        self.assertEqual(token, [i for i in cargo if i > auth[0]])
        self.assertEqual(len(token), 1)

    def winget_caller(self):
        callers = [j for j in jobs(load_workflows()["release-distribute.yml"]).values()
                   if j.get("uses") == "./.github/workflows/publish-winget.yml"]
        self.assertEqual(len(callers), 1)
        return callers[0]

    def test_winget_job_runs_when_the_check_says(self):
        self.assertEqual(self.winget_caller()["if"], "needs.check.outputs.winget == 'true'")

    def test_winget_job_in_release_env(self):
        own = jobs(load_workflows()["publish-winget.yml"])["winget"]
        self.assertEqual(env_name(own), "release")

    def test_winget_token_only_in_the_submit_step(self):
        # Repo code (winget-manifests.sh) runs before komac, and the token is
        # in the environment of the step that runs komac only, not the job's.
        job = jobs(load_workflows()["publish-winget.yml"])["winget"]
        self.assertNotIn("WINGET_TOKEN", str(job.get("env")))
        steps = job["steps"]
        token = [i for i, s in enumerate(steps) if "secrets.WINGET_TOKEN" in str(s)]
        self.assertEqual(len(token), 1)
        self.assertIn("komac", steps[token[0]]["run"])
        self.assertNotIn("irsync/", steps[token[0]]["run"])
        script = [i for i, s in enumerate(steps) if "winget-manifests.sh" in s.get("run", "")]
        self.assertEqual(len(script), 1)
        self.assertLess(script[0], token[0])
        irsync = [s for s in steps if step_uses(s, "actions/checkout")]
        self.assertEqual(len(irsync), 1)
        self.assertIs(irsync[0]["with"].get("persist-credentials"), False)

    def test_winget_fork_synced_before_submit(self):
        # A fork far behind winget-pkgs makes komac submit fail (#867).
        job = jobs(load_workflows()["publish-winget.yml"])["winget"]
        run = [s for s in job["steps"] if "secrets.WINGET_TOKEN" in str(s)][0]["run"]
        self.assertIn('komac="$RUNNER_TEMP/komac/komac"\n', run)
        self.assertLess(run.index('"$komac" sync'), run.index('"$komac" submit'))

    def test_komac_download_is_checked(self):
        job = jobs(load_workflows()["publish-winget.yml"])["winget"]
        self.assertRegex(job["env"]["KOMAC_SHA256"], r"^[0-9a-f]{64}$")
        install = [s for s in job["steps"] if "komac.tar.gz" in s.get("run", "")]
        self.assertEqual(len(install), 1)
        self.assertIn('sha256sum --check', install[0]["run"])

    def test_distribute_has_no_main_guard(self):
        text = read("release-distribute.yml")
        self.assertNotIn("MAIN_REF", text)
        self.assertNotIn("refs/heads/main", text)
        self.assertNotIn("default_branch", text)
        self.assertNotIn("refs/heads/", text)


# Stands in for gh in the winget step: `gh api` succeeds for the paths in
# FAKE_HAS, `gh pr list` prints FAKE_PRS as the step's --jq would, as
# GitHub's word search would find them, not yet narrowed to the ID.
FAKE_GH_SH = """#!/bin/sh
if [ "$1" = api ]; then
  printf '%s\\n' "$FAKE_HAS" | grep -qxF "${2#repos/microsoft/winget-pkgs/contents/}"
elif [ "$1 $2" = "pr list" ]; then
  printf '%s' "$FAKE_PRS"
else
  echo "fake gh: $*" >&2; exit 2
fi
"""


# Stands in for komac in the winget step: `sync` and `submit` print and
# exit as FAKE_SYNC and FAKE_SUBMIT say ("CODE TEXT"), and each call is
# written to the file `calls`.
FAKE_KOMAC_SH = """#!/bin/sh
echo "$1" >> calls
case "$1" in
  sync) said=$FAKE_SYNC ;;
  submit) said=$FAKE_SUBMIT ;;
  *) echo "fake komac: $*" >&2; exit 2 ;;
esac
echo "${said#* }" >&2
exit "${said%% *}"
"""

WORKFLOW_SCOPE = ("refusing to allow a Personal Access Token to create or update workflow "
                  "`.github/workflows/cla-pull-requests.yml` without `workflow` scope")


@unittest.skipIf(os.name == "nt" or not shutil.which("bash"),
                 "the step runs on Linux; Windows' bash may be WSL's")
class WingetSyncRefusedTests(unittest.TestCase):
    """publish-winget.yml's "Open the pull requests" step: when GitHub
    refuses the fork's sync for want of the `workflow` scope, the step goes
    on and says how to sync the fork by hand (#1339)."""

    def run_step(self, sync="0 synced", submit="0 submitted"):
        job = jobs(load_workflows()["publish-winget.yml"])["winget"]
        step = next(s for s in job["steps"] if s.get("name") == "Open the pull requests")
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(os.path.join(tmp, "runner", "komac"))
            komac = os.path.join(tmp, "runner", "komac", "komac")
            with open(komac, "w", newline="\n") as f:
                f.write(FAKE_KOMAC_SH)
            os.chmod(komac, 0o755)
            os.makedirs(os.path.join(tmp, "manifests", "irsync.irsync", "1.2.0"))
            with open(os.path.join(tmp, "manifests", "irsync.irsync", "1.2.0", "a.yaml"), "w"):
                pass
            env = dict(os.environ, RUNNER_TEMP=os.path.join(tmp, "runner"), TAG="v1.2.0",
                       FAKE_SYNC=sync, FAKE_SUBMIT=submit)
            out = subprocess.run(["bash", "-e", "-c", step["run"]], cwd=tmp, env=env,
                                 capture_output=True, text=True)
            with open(os.path.join(tmp, "calls")) as f:
                calls = f.read().split()
            return out.returncode, calls, out.stdout

    def test_synced_and_submitted(self):
        code, calls, out = self.run_step()
        self.assertEqual((code, calls), (0, ["sync", "submit"]))
        self.assertNotIn("::", out)

    def test_refused_sync_still_submits_and_warns(self):
        code, calls, out = self.run_step(sync="1 " + WORKFLOW_SCOPE)
        self.assertEqual((code, calls), (0, ["sync", "submit"]))
        # The log keeps what komac said.
        self.assertIn(WORKFLOW_SCOPE, out)
        self.assertRegex(out, r'::warning [^\n]*click "Sync fork"')
        self.assertNotIn("::error", out)

    def test_refused_sync_in_githubs_older_wording(self):
        # The v0.1.0-beta.12 run had no backticks around the scope.
        code, calls, _ = self.run_step(sync="1 " + WORKFLOW_SCOPE.replace("`", ""))
        self.assertEqual((code, calls), (0, ["sync", "submit"]))

    def test_refused_sync_and_failed_submit_says_what_to_do(self):
        code, calls, out = self.run_step(sync="1 " + WORKFLOW_SCOPE,
                                         submit="1 CreateRef: FORBIDDEN")
        self.assertEqual((code, calls), (1, ["sync", "submit"]))
        self.assertRegex(out, r'::error [^\n]*click "Sync fork"[^\n]*run this job again')

    def test_any_other_sync_failure_stops(self):
        code, calls, out = self.run_step(sync="1 Bad credentials")
        self.assertEqual((code, calls), (1, ["sync"]))
        self.assertNotIn("::warning", out)

    def test_failed_submit_after_a_good_sync_has_no_hint(self):
        code, _, out = self.run_step(submit="1 CreateRef: FORBIDDEN")
        self.assertEqual(code, 1)
        self.assertNotIn("::error", out)


@unittest.skipIf(os.name == "nt" or not shutil.which("bash"),
                 "the step runs on Linux; Windows' bash may be WSL's")
class WingetLeaveOutTests(unittest.TestCase):
    """publish-winget.yml's "Leave out what winget-pkgs already has" step:
    a package with an open pull request is left out at any version, so the
    pull request keeps its place in the queue (#1131)."""

    IDS = ("irsync.irsync", "irsync.irsync.beta", "irsync.irsync.alpha")

    def run_step(self, has="", prs=""):
        job = jobs(load_workflows()["publish-winget.yml"])["winget"]
        step = next(s for s in job["steps"]
                    if s.get("name") == "Leave out what winget-pkgs already has")
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = os.path.join(tmp, "bin")
            os.mkdir(bin_dir)
            gh = os.path.join(bin_dir, "gh")
            with open(gh, "w", newline="\n") as f:
                f.write(FAKE_GH_SH)
            os.chmod(gh, 0o755)
            for id_ in self.IDS:
                os.makedirs(os.path.join(tmp, "manifests", id_, "1.2.0"))
            env = dict(os.environ, PATH=bin_dir + os.pathsep + os.environ["PATH"],
                       FAKE_HAS=has, FAKE_PRS=prs)
            out = subprocess.run(["bash", "-e", "-c", step["run"]], cwd=tmp, env=env,
                                 capture_output=True, text=True)
            self.assertEqual(out.returncode, 0, out.stderr)
            # The step removes the version's folder; komac finds no manifests
            # in the package's empty one.
            left = sorted(i for i in self.IDS
                          if os.path.isdir(os.path.join(tmp, "manifests", i, "1.2.0")))
            return left, out.stdout

    def test_nothing_open_sends_everything(self):
        left, _ = self.run_step()
        self.assertEqual(left, sorted(self.IDS))

    def test_merged_version_left_out(self):
        left, out = self.run_step(has="manifests/i/irsync/irsync/beta/1.2.0")
        self.assertEqual(left, ["irsync.irsync", "irsync.irsync.alpha"])
        self.assertIn("already has irsync.irsync.beta 1.2.0", out)

    def test_open_pull_request_at_an_older_version_left_alone(self):
        left, out = self.run_step(
            prs="510181 New package: irsync.irsync.beta version 1.2.0-beta.11\n"
                "510182 New package: irsync.irsync.alpha version 1.2.0-beta.11\n")
        # The search finds the beta and alpha for irsync.irsync too; only
        # the ID itself counts.
        self.assertEqual(left, ["irsync.irsync"])
        self.assertIn("open pull request for irsync.irsync.beta: #510181 (1.2.0-beta.11)", out)

    def test_open_pull_request_at_a_newer_version_left_alone(self):
        # A repeated run of an old release never replaces a newer version.
        left, _ = self.run_step(prs="7 New version: irsync.irsync version 1.3.0\n")
        self.assertEqual(left, ["irsync.irsync.alpha", "irsync.irsync.beta"])

    def test_any_open_pull_request_for_the_package_counts(self):
        # Not only ours: one pull request per package at a time.
        left, _ = self.run_step(
            prs="8 Remove version: irsync.irsync.beta version 1.0.0 (Automated)\n")
        self.assertEqual(left, ["irsync.irsync", "irsync.irsync.alpha"])

    def test_another_package_does_not_count(self):
        left, _ = self.run_step(
            prs="9 New version: someone.irsync.irsync version 1.0\n"
                "10 Update irsync.irsync.beta docs\n")
        self.assertEqual(left, sorted(self.IDS))


class TrialTests(unittest.TestCase):
    """candidate-trial.yml tries what the publishing workflows do (ADR-0075),
    with the same scripts, no secrets and nothing published."""
    NAME = "candidate-trial.yml"
    # Publishing workflow and job -> the trial's job.
    PAIRS = {("release-gate.yml", "promote"): "release",
             ("packages.yml", "packages"): "packages",
             ("publish-container.yml", "container"): "container",
             ("publish-homebrew.yml", "homebrew"): "homebrew"}
    # What only publishing does, and why the trial leaves it out.
    ONLY_PUBLISHING = {
        ".github/scripts/promote-check.sh",      # picks the run; the trial is in it
        ".github/scripts/changelog-section.sh",  # the real notes, written later
        ".github/scripts/check-release-tag.sh",  # trial.sh version checks the same
        ".github/scripts/container-tags.sh",     # the tags in the registry
        "packaging/repo_page.sh",                # the page is main's, not the release's
    }
    SCRIPT = re.compile(r"(?:packaging|\.github/scripts)/[\w./-]+\.sh(?: (?:context|build|smoke|has|copy)\b)?")

    def scripts(self, name, job):
        return {s for step in jobs(load_workflows()[name])[job]["steps"]
                for s in self.SCRIPT.findall(step.get("run", ""))}

    def test_the_trial_runs_the_scripts_that_publish(self):
        # A script added to a publishing job goes into the trial, or into
        # ONLY_PUBLISHING with its reason.
        used = set()
        for (name, job), trial in self.PAIRS.items():
            with self.subTest(name):
                publishing = self.scripts(name, job)
                used |= publishing
                self.assertEqual(publishing - self.ONLY_PUBLISHING - self.scripts(self.NAME, trial),
                                 set())
        self.assertEqual(self.ONLY_PUBLISHING - used, set())

    def test_the_same_dist_makes_the_manifest(self):
        gate, trial = (jobs(load_workflows()[n])[j]["steps"]
                       for n, j in [("release-gate.yml", "promote"), (self.NAME, "release")])

        def run(steps, name):
            return next(s["run"] for s in steps if s.get("name") == name)
        self.assertEqual(run(gate, "Install dist"), run(trial, "Install dist"))
        host = next(l for l in run(gate, "Write the release manifest").splitlines() if "dist host" in l)
        self.assertIn(host, run(trial, "Write the release manifest"))
        # With the formula of the release's channel in the page's text (#1461).
        name = '.github/scripts/formula-channel.sh dist-manifest.json "$TAG"'
        for steps in (gate, trial):
            self.assertIn(name, run(steps, "Write the release manifest"))

    def test_the_same_builder_makes_the_image(self):
        def start(name):
            return next(s["run"] for s in jobs(load_workflows()[name])["container"]["steps"]
                        if s.get("name") == "Start a builder")
        self.assertEqual(start("publish-container.yml"), start(self.NAME))

    def test_the_trial_has_no_secrets_and_cannot_write(self):
        wf = load_workflows()[self.NAME]
        self.assertEqual(set(triggers(wf)), {"workflow_call"})
        self.assertEqual(wf["permissions"], {"contents": "read"})
        self.assertNotIn("secrets.", read(self.NAME))
        self.assertNotIn("github.token", read(self.NAME))
        for job_id, job in jobs(wf).items():
            self.assertNotIn("permissions", job, job_id)
            self.assertIsNone(env_name(job), job_id)
        for word in ["docker login", "--push", "git push", "gh release", "actions/attest"]:
            self.assertNotIn(word, read(self.NAME))

    def test_every_candidate_is_tried(self):
        trial = jobs(load_workflows()["prerelease.yml"])["trial"]
        self.assertEqual(trial["uses"], "./.github/workflows/candidate-trial.yml")
        self.assertEqual(trial["needs"], "build")
        self.assertEqual(trial["if"], "startsWith(github.ref, 'refs/heads/release-') || "
                                      "startsWith(github.ref, 'refs/heads/candidate-')")
        self.assertEqual(trial["permissions"], {"contents": "read"})
        self.assertNotIn("secrets", trial)


class PrereleaseTests(unittest.TestCase):
    """prerelease.yml, prerelease-extra.yml and the release candidates
    (#683, ADR-0043, ADR-0075)."""

    def test_prerelease_starts_by_hand_and_tests_as_a_release(self):
        wf = load_workflows()["prerelease.yml"]
        self.assertEqual(set(triggers(wf)), {"workflow_dispatch"})
        j = jobs(wf)
        self.assertEqual(j["test"]["uses"], "./.github/workflows/ci.yml")
        # plan set: Tier 2 runs and every check blocks; the gate releases this run.
        self.assertTrue(j["test"]["with"]["plan"])
        self.assertEqual(j["build"]["uses"], "./.github/workflows/release.yml")
        # A dry run builds every release file and publishes nothing.
        self.assertEqual(j["build"]["with"], {"tag": "dry-run"})

    def test_release_yml_can_only_be_called(self):
        on = triggers(load_workflows()["release.yml"])
        self.assertEqual(set(on), {"workflow_call"})
        self.assertEqual(set(on["workflow_call"]["inputs"]), {"tag"})
        # The host job, the only one that writes, runs only for a real tag.
        host = jobs(load_workflows()["release.yml"])["host"]
        self.assertIn("needs.plan.outputs.publishing == 'true'", host["if"])

    SIGNING_SECRETS = ["CODESIGN_CERTIFICATE", "CODESIGN_CERTIFICATE_PASSWORD",
                       "CODESIGN_IDENTITY", "NOTARY_KEY", "NOTARY_KEY_ID", "NOTARY_ISSUER"]

    def assertMacSigning(self, job, step, cond):
        """ADR-0048: the job takes the macos-signing environment, and the
        build step requires signing and gets the secrets, only when cond."""
        self.assertEqual(job["environment"], f"${{{{ {cond} && 'macos-signing' || '' }}}}")
        self.assertEqual(step["env"]["IRSYNC_MACOS_SIGNING"],
                         f"${{{{ {cond} && 'required' || '' }}}}")
        for name in self.SIGNING_SECRETS:
            self.assertEqual(step["env"][name], f"${{{{ secrets.{name} }}}}")

    def test_only_the_mac_builds_use_the_signing_secrets(self):
        local = jobs(load_workflows()["release.yml"])["build-local-artifacts"]
        build = next(s for s in local["steps"] if s.get("name") == "Build artifacts")
        self.assertMacSigning(local, build, "(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-')) && "
                              "contains(join(matrix.targets, ','), '-apple-darwin')")
        # Nowhere else: not in any other job, nor in any other workflow.
        for name in workflow_files():
            text = read(name)
            for secret in self.SIGNING_SECRETS:
                want = {"release.yml": 1, "prerelease-extra.yml": 1}.get(name, 0)
                self.assertEqual(text.count(f"secrets.{secret} "), want, (name, secret))
            want = {"release.yml": 1, "prerelease-extra.yml": 1}.get(name, 0)
            self.assertEqual(text.count("'macos-signing'"), want, name)

    def test_the_gate_and_release_extra_check_the_mac_signature(self):
        gate = jobs(load_workflows()["release-gate.yml"])["promote"]
        names = [s.get("name") for s in gate["steps"]]
        check = names.index("Check the Mac signature")
        # After the files are fetched, before they are attested and released.
        self.assertLess(names.index("Fetch the prerelease run's files for the release"), check)
        self.assertLess(check, names.index("Attest"))
        self.assertEqual(gate["steps"][check]["run"],
                         ".github/scripts/macos-signature.sh artifacts/irsync-*-apple-darwin.tar.xz")
        extra = jobs(load_workflows()["release-extra.yml"])["add"]
        names = [s.get("name") for s in extra["steps"]]
        check = names.index("Check the Mac signature")
        self.assertLess(names.index("Pick the tarballs to add"), check)
        self.assertLess(check, names.index("Attest"))

    def test_prerelease_extra_runs_tier_3_by_hand_only(self):
        wf = load_workflows()["prerelease-extra.yml"]
        self.assertEqual(set(triggers(wf)), {"workflow_dispatch"})
        j = jobs(wf)
        # Built, not tested (#696): the release build script, never blocking.
        mac = j["x86_64-apple-darwin"]
        self.assertEqual(mac["runs-on"], "macos-26-intel")
        self.assertIs(mac["continue-on-error"], True)
        build = next(s for s in mac["steps"] if s.get("name") == "Build")
        self.assertEqual(build["run"], "packaging/dist/build.sh")
        self.assertEqual(build["env"]["CARGO_DIST_TARGET"], "x86_64-apple-darwin")
        self.assertMacSigning(mac, build, "(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-'))")
        self.assertNotIn("ci.sh", yaml.safe_dump(mac))
        # arm64 FreeBSD, cross-built on Linux (#718): the one ci.sh job that
        # builds without testing, and nothing else of ci.sh.
        bsd = j["aarch64-unknown-freebsd"]
        self.assertEqual(bsd["runs-on"], "ubuntu-26.04")
        self.assertIs(bsd["continue-on-error"], True)
        runs = [s["run"].strip() for s in bsd["steps"] if "ci.sh" in s.get("run", "")]
        self.assertEqual(runs, ["tools/ci.sh freebsd-cross"])
        # Nothing starts or calls it; only a person does.
        for name in workflow_files():
            if name != "prerelease-extra.yml":
                self.assertNotIn("workflows/prerelease-extra.yml", read(name), name)
                self.assertNotIn("workflow run prerelease-extra", read(name), name)

    def test_candidate_is_made_on_main_by_the_app_alone(self):
        wf = load_workflows()["candidate.yml"]
        self.assertEqual(set(triggers(wf)), {"schedule", "workflow_dispatch"})
        self.assertEqual(wf["concurrency"], {"group": "candidate", "cancel-in-progress": False})
        job = jobs(wf)["candidate"]
        self.assertEqual(env_name(job), "candidate-branch")
        # The run's own token can't push; the App's can write contents only.
        self.assertEqual(job["permissions"],
                         {"contents": "read", "actions": "write", "statuses": "read"})
        names = [s.get("name") for s in job["steps"]]
        app = job["steps"][names.index("Get a token of the App")]
        self.assertEqual({k for k in app["with"] if k.startswith("permission-")},
                         {"permission-contents"})
        # cargo and the scripts that make the commit run before there is one.
        self.assertLess(names.index("Make the candidate's commit"),
                        names.index("Get a token of the App"))
        self.assertLess(names.index("Push the candidate"), names.index("Start the prerelease run"))
        for step in job["steps"]:
            self.assertNotIn("${{", step.get("run", ""), step.get("name"))
        # Tier 3 never starts on a schedule, and nothing but this starts a
        # prerelease run.
        for name in workflow_files():
            self.assertNotIn("run: gh workflow run prerelease", read(name), name)
        self.assertNotIn("prerelease-extra", read("candidate.yml"))

    def test_candidate_result_runs_mains_scripts(self):
        wf = load_workflows()["candidate-result.yml"]
        on = triggers(wf)
        # Not workflow_run: candidate.yml starts the run with its own token,
        # and GitHub starts nothing when such a run ends.
        self.assertEqual(set(on), {"schedule", "workflow_dispatch"})
        self.assertEqual(wf["concurrency"], {"group": "candidate-result", "cancel-in-progress": False})
        job = jobs(wf)["result"]
        self.assertEqual(job["permissions"],
                         {"contents": "read", "actions": "write", "statuses": "write"})
        self.assertNotIn("secrets.", read("candidate-result.yml"))
        # No ref: on a schedule that is main, never the candidate.
        checkout = next(s for s in job["steps"] if step_uses(s, "actions/checkout"))
        self.assertEqual(checkout["with"], {"persist-credentials": False})
        judge = next(s for s in job["steps"] if s.get("name") == "Judge the runs")
        self.assertEqual(judge["shell"], "bash")


class BookTests(unittest.TestCase):
    """The offline book (ADR-0051): book.yml builds it once, on Linux, and
    every release build takes it through IRSYNC_BOOK_DIR, as no build
    runner has mdbook or d2."""

    BOOK_DIR = ("${{ runner.temp }}/book/"
                "${{ runner.os == 'Windows' && 'windows' || 'unix' }}")

    @staticmethod
    def build_env(job, name):
        step = next(s for s in job["steps"] if s.get("name") == name)
        return step.get("env", {})

    def test_ci_release_build_takes_the_book(self):
        # Without it, CI's release build falls back to building the book
        # itself, and its runners have no mdbook.
        ci = jobs(load_workflows()["ci.yml"])
        self.assertEqual(ci["book"]["uses"], "./.github/workflows/book.yml")
        self.assertEqual(ci["book"]["if"], ci["release-build"]["if"])
        self.assertIn("book", ci["release-build"]["needs"])
        fetch = next(s for s in ci["release-build"]["steps"]
                     if s.get("name") == "Fetch the book")
        self.assertEqual(fetch["with"]["name"], ci["book"]["with"]["artifact"])
        self.assertEqual(self.build_env(ci["release-build"], "Build the release artifacts")
                         .get("IRSYNC_BOOK_DIR"), self.BOOK_DIR)
        self.assertIn("book", ci["ci-result"]["needs"])

    def test_release_build_takes_the_book(self):
        rel = jobs(load_workflows()["release.yml"])
        self.assertIn("book", rel["build-local-artifacts"]["needs"])
        self.assertEqual(self.build_env(rel["build-local-artifacts"], "Build artifacts")
                         .get("IRSYNC_BOOK_DIR"), self.BOOK_DIR)

    def test_book_runs_its_own_tests(self):
        # tools/tests/test_build_book.py skips without mdbook, d2,
        # vl-convert and pandoc; book.yml has them, so there it must run.
        steps = jobs(load_workflows()["book.yml"])["book"]["steps"]
        runs = " ".join(s.get("run", "") for s in steps)
        self.assertIn("BOOK_TESTS_REQUIRED=1", runs)
        self.assertIn("test_build_book.py", runs)

    def test_book_of_a_ref_without_it_is_skipped(self):
        # freebsd.yml may build a tag from before the book: its own check
        # then says so, which a failed book job would hide.
        steps = jobs(load_workflows()["book.yml"])["book"]["steps"]
        check = next(s for s in steps if s.get("id") == "has")
        self.assertIn("tools/build-book.sh", check["run"])
        after = steps[steps.index(check) + 1:]
        self.assertTrue(after)
        for s in after:
            self.assertEqual(s.get("if"), "steps.has.outputs.book == 'true'", s.get("name"))


class FreeBsdTests(unittest.TestCase):
    """freebsd.yml: the FreeBSD build, Tier 3 (ADR-0043): by hand, or from
    prerelease-extra.yml. Built, not tested (#696)."""

    def wf(self):
        return load_workflows()["freebsd.yml"]

    def steps(self):
        return jobs(self.wf())["freebsd"]["steps"]

    def step_using(self, action):
        (s,) = [s for s in self.steps() if s.get("uses", "").startswith(action + "@")]
        return s

    def test_starts_only_by_hand_or_called(self):
        on = triggers(self.wf())
        self.assertEqual(set(on), {"workflow_dispatch", "workflow_call"})
        self.assertEqual(set(on["workflow_dispatch"]["inputs"]), {"ref", "freebsd"})
        self.assertEqual(on["workflow_dispatch"]["inputs"]["freebsd"]["default"], "14")
        self.assertEqual(set(on["workflow_call"]["inputs"]), {"ref", "freebsd", "allow-failure"})

    def test_only_prerelease_extra_calls_it(self):
        # It must never become part of `CI result` or of a release.
        for name in workflow_files():
            if name not in ("freebsd.yml", "prerelease-extra.yml"):
                self.assertNotIn("freebsd.yml", read(name), name)
        caller = jobs(load_workflows()["prerelease-extra.yml"])["freebsd"]
        self.assertEqual(caller["uses"], "./.github/workflows/freebsd.yml")
        self.assertIs(caller["with"]["allow-failure"], True)

    def matrices(self):
        """The build's two lists, (on the dedicated runners, in GitHub's VM)."""
        include = jobs(load_workflows()["freebsd.yml"])["freebsd"]["strategy"]["matrix"]["include"]
        m = re.fullmatch(r"\$\{\{ fromJSON\(needs\.runners\.outputs\.dedicated == 'true' && "
                         r"'(.*)' \|\| '(.*)'\) \}\}", include)
        self.assertIsNotNone(m, include)
        return [json.loads(g) for g in m.groups()]

    def test_arm64_only_on_the_dedicated_runners(self):
        # In GitHub's VM x86_64 only: no GitHub runner runs an arm64 VM
        # without emulating it (#696, ADR-0043). So a call from
        # prerelease-extra.yml, which always takes the VM, builds what it
        # did; the released arm64 tarball stays cross-built there. Our arm64
        # FreeBSD runners build it natively, at full speed
        # (ADR-0069-dedicated-arm64-runners).
        dedicated, github = self.matrices()
        self.assertEqual({e["arch"]: e["target"] for e in github}, {"x86_64": "x86_64-unknown-freebsd"})
        self.assertEqual({e["arch"]: e["target"] for e in dedicated},
                         {"x86_64": "x86_64-unknown-freebsd", "aarch64": "aarch64-unknown-freebsd"})
        self.assertEqual(dedicated[0], github[0])
        job = jobs(self.wf())["freebsd"]
        self.assertEqual(job["runs-on"], (
            "${{ needs.runners.outputs.dedicated == 'true' && ("
            "matrix.arch == 'x86_64' && fromJSON(needs.runners.outputs.freebsd) || "
            "matrix.arch == 'aarch64' && fromJSON(needs.runners.outputs.freebsd_arm64)"
            ") || 'ubuntu-26.04' }}"))
        self.assertIs(job["strategy"]["fail-fast"], False)
        # Each arch has its own job name and artifacts.
        self.assertIn("${{ matrix.arch }}", job["name"])
        names = [s["with"]["name"] for s in job["steps"] if step_uses(s, "actions/upload-artifact")]
        self.assertTrue(names)
        for name in names:
            self.assertRegex(name, r"\$\{\{ matrix\.(arch|target) \}\}")
        self.assertEqual(job["continue-on-error"], "${{ inputs.allow-failure || false }}")

    def test_read_only_and_time_limited(self):
        self.assertEqual(self.wf()["permissions"], {"contents": "read"})
        job = jobs(self.wf())["freebsd"]
        self.assertNotIn("permissions", job)
        self.assertEqual(job["timeout-minutes"], "${{ matrix.minutes }}")
        for e in [e for m in self.matrices() for e in m]:
            self.assertIsInstance(e["minutes"], int)
            self.assertLessEqual(e["minutes"], 60)

    def test_ref_defaults_to_the_started_branch(self):
        with_ = self.step_using("actions/checkout")["with"]
        self.assertEqual(with_["ref"], "${{ inputs.ref || github.ref }}")
        self.assertIs(with_["persist-credentials"], False)

    def test_old_versions_stop_with_a_message(self):
        # A version from before this workflow has no script to run.
        steps = self.steps()
        vm = steps.index(self.step_using("vmactions/freebsd-vm"))
        guards = [i for i, s in enumerate(steps)
                  if "This version has no FreeBSD build" in s.get("run", "")]
        self.assertEqual(len(guards), 1)
        self.assertLess(guards[0], vm)

    # When a core maintainer starts it by hand, it builds on a dedicated
    # FreeBSD runner (ADR-0066-dedicated-runners); a call from
    # prerelease-extra.yml, which builds what is shipped, takes GitHub's VM.
    DEDICATED = "needs.runners.outputs.dedicated == 'true'"
    ON_THE_RUNNER = ".github/scripts/freebsd-vm.sh --here"

    def test_runners_job(self):
        job = jobs(self.wf())["runners"]
        self.assertEqual(job["runs-on"], "ubuntu-latest")
        # Only where its answer can be yes: by hand, without ref. A call has
        # the caller's workflow_ref and never waits on it (#1143).
        self.assertEqual(job["if"], "${{ contains(github.workflow_ref, '/freebsd.yml@') "
                                    "&& inputs.ref == '' }}")
        # Its failure falls back to GitHub's VM, not a failed run.
        self.assertIs(job["continue-on-error"], True)
        self.assertNotIn("permissions", job)  # the workflow's: contents: read
        self.assertLessEqual(job["timeout-minutes"], 10)
        self.assertEqual(set(job["outputs"]), {"dedicated", "freebsd", "freebsd_arm64"})
        for name in job["outputs"]:
            self.assertEqual(job["outputs"][name], f"${{{{ steps.runners.outputs.{name} }}}}")
        (checkout,) = [s for s in job["steps"] if step_uses(s, "actions/checkout")]
        # The rule of this workflow's own commit, not of the ref it builds.
        self.assertEqual(checkout["with"], {"persist-credentials": False})
        (rule,) = [s for s in job["steps"] if "dedicated-runners.sh" in s.get("run", "")]
        self.assertEqual(rule["run"].strip(), '.github/scripts/dedicated-runners.sh >> "$GITHUB_OUTPUT"')
        self.assertEqual(rule["env"], {
            "DEDICATED_RUNNERS": "${{ vars.DEDICATED_RUNNERS }}",
            "DEDICATED_RUNNER_USERS": "${{ vars.DEDICATED_RUNNER_USERS }}",
            # A call has the caller's workflow_ref.
            # A run on another ref builds code nobody vetted, maybe from a
            # fork, and the runner's user has sudo: GitHub's VM.
            "NOT_DEDICATED": "${{ (!contains(github.workflow_ref, '/freebsd.yml@') "
                             "|| inputs.ref != '') && '1' || '' }}"})
        build = jobs(self.wf())["freebsd"]
        self.assertEqual(set(build["needs"]), {"book", "runners"})
        # A skipped or failed runners job must not skip the build (#1143).
        self.assertEqual(build["if"], "${{ !cancelled() && needs.book.result == 'success' }}")

    def test_two_build_forms(self):
        vm = self.step_using("vmactions/freebsd-vm")
        self.assertEqual(vm["if"], f"!({self.DEDICATED})")
        (here,) = [s for s in self.steps() if s.get("if") == self.DEDICATED]
        self.assertEqual(here["run"].strip(), self.ON_THE_RUNNER)

    def test_no_root_on_the_dedicated_runner(self):
        # The runner is not wiped: the next job's checkout must be able to
        # delete what a run that died halfway left behind (#1137).
        for s in self.steps():
            self.assertNotRegex(s.get("run", ""), r"\b(sudo|chown|su)\b", s.get("name"))

    def run_here(self, installed, uid="1001", build="exit 0", machine="amd64",
                 target="x86_64-unknown-freebsd", newfs="exit 0"):
        """Runs `freebsd-vm.sh --here` in a small checkout, with stand-ins for
        FreeBSD's programs. Returns the result, the checkout and the calls."""
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d)
        checkout, bin_ = os.path.join(d, "checkout"), os.path.join(d, "bin")

        def program(path, body):
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write("#!/bin/sh\n" + body + "\n")
            os.chmod(path, 0o755)

        script = os.path.join(checkout, ".github", "scripts", "freebsd-vm.sh")
        os.makedirs(os.path.dirname(script))
        shutil.copy(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh"), script)
        shutil.copy(os.path.join(ROOT, "rust-toolchain.toml"), checkout)
        calls = os.path.join(d, "calls")
        program(os.path.join(bin_, "uname"), f"echo {machine}")
        program(os.path.join(bin_, "id"), f"echo {uid}")
        program(os.path.join(bin_, "pkg"), f'echo "pkg $*" >> "{calls}"\n'
                f'[ "$1 $2" = "info -e" ] || exit 9\ncase " {" ".join(installed)} " in *" $3 "*) ;; *) exit 1 ;; esac')
        for name in ("rustup-init", "rustup", "rustc", "uv"):
            program(os.path.join(bin_, name), "exit 0")
        for name in ("su", "chown", "pw", "kldload", "sysctl"):
            program(os.path.join(bin_, name), f'echo "{name} $*" >> "{calls}"; exit 9')
        # sudo runs the stand-ins below. One disk, md7, is left from a run
        # that died, until it is removed.
        program(os.path.join(bin_, "sudo"),
                f'echo "sudo $*" >> "{calls}"\n[ "$1" = -n ] || exit 9\nshift\nexec "$@"')
        disk = os.path.join(d, "disk")
        with open(disk, "w") as f:
            f.write("md7\n")
        program(os.path.join(bin_, "mdconfig"),
                f'case "$1" in -a) echo md8 | tee "{disk}" ;; -l) cat "{disk}" ;; -d) : > "{disk}" ;; *) exit 9 ;; esac')
        program(os.path.join(bin_, "truncate"), ': > "$3"')
        program(os.path.join(bin_, "newfs_msdos"), newfs)
        program(os.path.join(bin_, "mount_msdosfs"), "exit 0")
        # Unmounting the volume takes its files away.
        program(os.path.join(bin_, "umount"), 'rm -rf "$2/tests"')
        tarball = f"target/distrib/irsync-{target}.tar.xz"
        program(os.path.join(checkout, "tools", "ci.sh"),
                'mkdir -p target/distrib "$IRSYNC_CI_MONITOR_DIR"\n'
                f'echo tarball > {tarball}; echo sum > {tarball}.sha256\n'
                f'echo "$CI" > "$IRSYNC_CI_MONITOR_DIR/summary.md"\n'
                f'[ -d "$IRSYNC_TEST_FAT32" ] && echo "build with $IRSYNC_TEST_FAT32" >> "{calls}"\n{build}')
        r = subprocess.run([".github/scripts/freebsd-vm.sh", "--here"], cwd=checkout,
                           env={"PATH": bin_ + os.pathsep + os.environ["PATH"], "HOME": d},
                           capture_output=True, text=True, timeout=60)
        log = ""
        if os.path.exists(calls):
            with open(calls) as f:
                log = f.read()
        return r, checkout, log

    def packages(self):
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        (packages,) = re.findall(r'(?m)^packages="(.*)"$', script)
        # The VM installs the same list the dedicated runner is checked for.
        self.assertRegex(script, r"(?m)^    pkg install -y \$packages$")
        return packages.split()

    def assert_calls(self, checkout, calls):
        """Every package is looked for, and the only thing done as root is
        the FAT32 volume (#1344): the one a dead run left is removed, then
        this run's is made, and removed after the build."""
        fat = os.path.join(os.path.realpath(os.path.dirname(checkout)), "irfat32")
        self.assertEqual(calls.splitlines(), [
            *(f"pkg info -e {p}" for p in self.packages()),
            f"sudo -n umount -f {fat}",
            f"sudo -n mdconfig -l -f {fat}.img",
            "sudo -n mdconfig -d -u 7",
            f"sudo -n mdconfig -a -t vnode -f {fat}.img",
            "sudo -n newfs_msdos -F 32 -c 1 /dev/md8",
            f"sudo -n mount_msdosfs -u 1001 -g 1001 /dev/md8 {fat}",
            f"build with {fat}/tests",
            f"sudo -n umount -f {fat}",
            f"sudo -n mdconfig -l -f {fat}.img",
            "sudo -n mdconfig -d -u 8"])
        self.assertFalse(os.path.exists(fat + ".img"))

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_fails_without_the_fat32_volume(self):
        # Not a build with the tests quietly left out (#1344).
        r, checkout, calls = self.run_here(self.packages(), newfs="exit 3")
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("build with", calls)
        self.assertEqual(calls.splitlines()[-1], "sudo -n mdconfig -d -u 8")
        self.assertFalse(os.path.exists(os.path.join(checkout, "freebsd-out")))

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_builds_in_the_checkout(self):
        r, checkout, calls = self.run_here(self.packages())
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(sorted(os.listdir(os.path.join(checkout, "freebsd-out"))),
                         ["irsync-x86_64-unknown-freebsd.tar.xz",
                          "irsync-x86_64-unknown-freebsd.tar.xz.sha256"])
        for name, want in (("exit-code", "0\n"), ("summary.md", "true\n")):
            with open(os.path.join(checkout, "freebsd-monitor", name)) as f:
                self.assertEqual(f.read(), want)
        self.assert_calls(checkout, calls)

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_builds_arm64(self):
        # FreeBSD calls aarch64 arm64 (uname -m).
        r, checkout, calls = self.run_here(self.packages(), machine="arm64",
                                           target="aarch64-unknown-freebsd")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(sorted(os.listdir(os.path.join(checkout, "freebsd-out"))),
                         ["irsync-aarch64-unknown-freebsd.tar.xz",
                          "irsync-aarch64-unknown-freebsd.tar.xz.sha256"])
        self.assert_calls(checkout, calls)

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_hands_over_a_failed_build(self):
        r, checkout, calls = self.run_here(self.packages(), build="exit 7")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assert_calls(checkout, calls)
        with open(os.path.join(checkout, "freebsd-monitor", "exit-code")) as f:
            self.assertEqual(f.read(), "7\n")
        self.assertFalse(os.path.exists(os.path.join(checkout, "freebsd-out")))

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_names_the_missing_packages(self):
        installed = [p for p in self.packages() if p not in ("git", "uv")]
        r, checkout, _ = self.run_here(installed)
        self.assertEqual(r.returncode, 1)
        self.assertIn("::error::These FreeBSD packages are not installed on this runner: git uv.", r.stdout)
        self.assertFalse(os.path.exists(os.path.join(checkout, "target")))

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_here_refuses_root(self):
        r, checkout, _ = self.run_here(self.packages(), uid="0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("do not run it as root", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(checkout, "target")))

    def test_vm_runs_the_script(self):
        with_ = self.step_using("vmactions/freebsd-vm")["with"]
        self.assertEqual(with_["run"].strip(), ".github/scripts/freebsd-vm.sh")
        self.assertEqual(with_["release"], "${{ inputs.freebsd }}")
        self.assertEqual(with_["arch"], "${{ matrix.arch }}")

    def test_upload_only_after_success(self):
        steps = self.steps()
        up = steps[-1]
        self.assertTrue(step_uses(up, "actions/upload-artifact"))
        self.assertNotIn("if", up)
        # The VM action copies nothing back after a failure, so the script
        # ends well and leaves the build's exit code to the step before.
        self.assertEqual(steps[-2]["name"], "Check that the build passed")
        self.assertIn("freebsd-monitor/exit-code", steps[-2]["run"])
        self.assertNotIn("if", steps[-2])
        self.assertNotIn("continue-on-error", steps[-2])
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            self.assertIn('echo "$code" > "$start/freebsd-monitor/exit-code"', f.read())
        self.assertEqual(up["with"]["if-no-files-found"], "error")
        self.assertEqual(up["with"]["path"].rstrip("/"), "freebsd-out")

    def test_inputs_never_expand_in_scripts(self):
        # An input pasted into a script could run as shell.
        for s in self.steps():
            self.assertNotIn("${{", s.get("run", ""))

    def test_script_builds_only(self):
        # Tier 3 is built, not tested (#696): no `check`, no nextest.
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        self.assertRegex(script, r"(?m)^tools/ci\.sh freebsd-build$")
        self.assertNotRegex(script, r"ci\.sh check")
        self.assertNotIn("nextest", script)

    def test_script_makes_a_fat32_volume_in_the_vm(self):
        # For the tests FreeBSD gets (#1304): root makes and mounts the
        # volume for the user, who is told where it is. test_here_* run the
        # other half, on a dedicated runner.
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        root_half, su = script.split("    su -l", 1)
        root_half = root_half.split('if [ "$(id -u)" -eq 0 ]; then\n    start=', 1)[1]
        self.assertLess(root_half.index("pw useradd"),
                        root_half.index('make_fat_volume "$(id -u "$user")" "$(id -g "$user")"'))
        self.assertIn("IRSYNC_TEST_FAT32='$fat/tests'", su.split("\n", 1)[0])

    def test_script_allows_the_nullfs_mount(self):
        # For the tests, run in the VM by hand: with CI set, fileset's test
        # of a read-only mount fails when the mount is refused (#1083).
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            root_half = f.read().split("su -l", 1)[0]
        self.assertRegex(root_half, r"(?m)^    kldload -n nullfs$")
        self.assertRegex(root_half, r"(?m)^    sysctl vfs\.usermount=1$")

    def test_script_gives_the_user_a_temp_folder(self):
        # For the tests, run in the VM by hand: in /tmp a new file gets the
        # group wheel, and tests that set a group or setgid fail (#1109).
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        self.assertRegex(
            script,
            r'(?m)^mkdir -p "\$HOME/tmp"\nTMPDIR=\$HOME/tmp\nexport TMPDIR\n'
            r"(.*\n)*tools/ci\.sh freebsd-build$")

    def test_build_runs_as_in_ci_in_the_vm(self):
        # `su -l` drops the environment; the build sees CI as everywhere else.
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        self.assertRegex(
            script,
            r"su -l .*env CI=true RUST_BACKTRACE=1 CARGO_TERM_COLOR=always "
            r"\.github/scripts/freebsd-vm\.sh")

    def monitor_names(self):
        """What tools/ci-monitor.py reads of the run and the runner. Not the
        runner image: in the VM that would be the Linux host's."""
        with open(os.path.join(ROOT, "tools", "ci-monitor.py")) as f:
            listed = re.search(r'for k in \(([^)]*)\) if env\.get\(k\)', f.read()).group(1)
        names = re.findall(r'"(\w+)"', listed)
        self.assertIn("RUNNER_NAME", names)
        return [n for n in names if not n.startswith("Image")]

    def test_the_vm_gets_the_run_and_the_runner(self):
        # Without them a measurement cannot be tied to its job (#1357). The
        # action hands the VM only what envs names, and `su -l` drops even that.
        names = self.monitor_names()
        envs = self.step_using("vmactions/freebsd-vm")["with"]["envs"].split()
        self.assertEqual(envs, ["IRSYNC_CI_MONITOR", *names])
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        self.assertIn(f'monitor_names="{" ".join(names)}"\n', script)
        self.assertRegex(script, r"(?m)^    su -l .* export [^&]*\$\(run_and_runner\) && env CI=true ")

    @unittest.skipIf(os.name == "nt", "a POSIX shell script")
    def test_a_value_with_a_quote_stays_a_value(self):
        # A branch may have a quote in its name, and the words go into a
        # command line that root hands to the user's shell.
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            part = re.search(r'(?ms)^monitor_names=.*?^}\n', f.read()).group(0)
        marker = os.path.join(tempfile.mkdtemp(prefix="freebsd-vm-"), "ran")
        self.addCleanup(shutil.rmtree, os.path.dirname(marker), ignore_errors=True)
        ref = f"refs/heads/it's'; touch '{marker}"
        env = {"PATH": os.environ["PATH"], "GITHUB_REF": ref, "RUNNER_NAME": "GitHub Actions 12",
               "GITHUB_RUN_ID": "7", "GITHUB_JOB": ""}
        # As `su -l` does: the user's shell starts with none of them.
        show = part + 'env -i PATH="$PATH" sh -c "export A=\'1\'$(run_and_runner) && env"\n'
        r = subprocess.run(["sh", "-c", show], env=env, capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(os.path.exists(marker))
        seen = dict(line.split("=", 1) for line in r.stdout.splitlines() if "=" in line)
        self.assertEqual(seen["GITHUB_REF"], ref)
        self.assertEqual(seen["RUNNER_NAME"], "GitHub Actions 12")
        self.assertEqual(seen["GITHUB_RUN_ID"], "7")
        # One that is not set is not handed on as an empty one.
        self.assertNotIn("GITHUB_JOB", seen)
        self.assertNotIn("GITHUB_SHA", seen)

    def test_script_does_not_lean_on_rustup_extras(self):
        with open(os.path.join(ROOT, ".github", "scripts", "freebsd-vm.sh")) as f:
            script = f.read()
        # rustup may not write ~/.cargo/env when told to leave PATH alone.
        self.assertNotIn(".cargo/env", script)
        self.assertRegex(script, r'(?m)^PATH="\$HOME/\.cargo/bin:\$PATH"$')
        # `rustup toolchain install` with no name needs rustup 1.28, so the
        # script names the version from rust-toolchain.toml itself.
        self.assertNotRegex(script, r"(?m)^rustup toolchain install$")
        self.assertRegex(
            script,
            r'(?m)^rustup toolchain install "\$channel" --profile minimal$')


# A pipe into grep -q; the same as in test_release_scripts.py.
PIPE_INTO_GREP_Q = re.compile(r"(?<!\|)\|(?!\|)\s*(\\\n\s*)?grep\s+(-\w*\s+)*-\w*q")


def run_steps():
    """(file, job id, step, shell) for every step with a run: script."""
    out = []
    for name, wf in load_workflows().items():
        wf_shell = ((wf.get("defaults") or {}).get("run") or {}).get("shell")
        for job_id, job in jobs(wf).items():
            job_shell = ((job.get("defaults") or {}).get("run") or {}).get("shell")
            for step in job.get("steps") or []:
                if "run" in step:
                    out.append((name, job_id, step, step.get("shell", job_shell or wf_shell)))
    return out


class MonitorTests(unittest.TestCase):
    """What each job uses of its machine (tools/ci-monitor.py, #1103)."""
    OFF_ON_RELEASES = "${{ !(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-')) && '1' || '' }}"

    def test_every_ci_sh_job_uploads_what_it_measured(self):
        checked = 0
        for name, wf in load_workflows().items():
            for job_id, job in jobs(wf).items():
                steps = job.get("steps") or []
                for i, step in enumerate(steps):
                    if not step.get("run", "").startswith("tools/ci.sh "):
                        continue
                    checked += 1
                    where = f"{name} job {job_id}"
                    # Nothing third-party runs beside a build we ship.
                    self.assertEqual((wf.get("env") or {}).get("IRSYNC_CI_MONITOR"),
                                     self.OFF_ON_RELEASES, where)
                    up = steps[i + 1]
                    self.assertTrue(step_uses(up, "actions/upload-artifact"), where)
                    self.assertEqual(up["if"], "always()", where)
                    # Never fails a job.
                    self.assertIs(up["continue-on-error"], True, where)
                    self.assertEqual(up["with"]["if-no-files-found"], "ignore", where)
        self.assertGreater(checked, 10)

    def test_the_names_differ_and_no_release_takes_them(self):
        names = []
        for name, wf in load_workflows().items():
            for job in jobs(wf).values():
                for s in job.get("steps") or []:
                    if s.get("name") == "Upload the resource measurements":
                        names.append(s["with"]["name"])
                        # release-gate.yml takes artifacts-*, release-extra.yml irsync-*.
                        self.assertTrue(names[-1].startswith("ci-monitor-"), name)
                        self.assertTrue(names[-1].endswith("-${{ github.run_attempt }}"), name)
        self.assertEqual(len(names), len(set(names)), names)

    def test_the_background_monitor_never_runs_on_a_release_branch(self):
        found = 0
        for name, wf in load_workflows().items():
            for job in jobs(wf).values():
                for s in job.get("steps") or []:
                    if "ci-monitor.sh" in s.get("run", ""):
                        found += 1
                        self.assertIn("!(startsWith(github.ref, 'refs/heads/release-') || startsWith(github.ref, 'refs/heads/candidate-'))", s["if"], name)
                        self.assertIs(s["continue-on-error"], True, name)
                        self.assertNotIn("secrets.", str(s), name)
        self.assertEqual(found, 4)


class RunScriptTests(unittest.TestCase):
    def test_no_pipe_into_grep_q(self):
        # With pipefail, grep -q stops reading at the first match, the writer
        # fails (SIGPIPE) and the match reads as a miss, now and then. See
        # NoPipeIntoGrepQTests in test_release_scripts.py. shell: bash runs
        # with -o pipefail too.
        found = []
        for name, job_id, step, shell in run_steps():
            run = step["run"]
            if "pipefail" not in run and shell != "bash":
                continue
            for m in PIPE_INTO_GREP_Q.finditer(run):
                found.append(f"{name} {job_id} {step.get('name')!r}: {m.group(0)!r}")
        self.assertEqual(found, [])

    def test_run_steps_finds_the_steps(self):
        steps = run_steps()
        self.assertIn("Check the prerelease run",
                      [s.get("name") for n, _, s, _ in steps if n == "release-gate.yml"])


class GateTests(unittest.TestCase):
    def gate(self):
        return load_workflows()["release-gate.yml"]

    def test_gate_starts_only_by_hand_with_a_version(self):
        on = triggers(self.gate())
        self.assertEqual(set(on), {"workflow_dispatch"})
        self.assertEqual(set(on["workflow_dispatch"]["inputs"]), {"version", "run"})
        self.assertTrue(on["workflow_dispatch"]["inputs"]["version"]["required"])
        self.assertFalse(on["workflow_dispatch"]["inputs"]["run"]["required"])

    def test_no_workflow_runs_on_a_tag_push(self):
        for name, wf in load_workflows().items():
            push = triggers(wf).get("push") or {}
            self.assertNotIn("tags", push, name)

    def test_gate_builds_and_tests_nothing(self):
        # It releases a prerelease run's files (ADR-0045).
        self.assertEqual(set(jobs(self.gate())), {"check", "promote", "draft"})
        self.assertNotIn("uses: ./.github/workflows/", read("release-gate.yml"))
        self.assertNotIn("gh workflow run release.yml", read("release-gate.yml"))

    def test_gate_checks_the_run_before_it_downloads(self):
        # promote-check.sh's tests are PromoteTests in test_release_scripts.py.
        steps = jobs(self.gate())["promote"]["steps"]
        names = [s.get("name") for s in steps]
        check = steps[names.index("Check the prerelease run")]
        self.assertEqual(check["id"], "run")
        self.assertEqual(check["run"], '.github/scripts/promote-check.sh "$TAG" "$BRANCH" '
                                       '"$GITHUB_SHA" "$RUN" >> "$GITHUB_OUTPUT"')
        self.assertEqual(check["env"]["RUN"], "${{ inputs.run }}")
        self.assertEqual(check["env"]["BRANCH"], "${{ needs.check.outputs.branch }}")
        downloads = [i for i, s in enumerate(steps)
                     if s.get("uses", "").startswith("actions/download-artifact@")]
        self.assertEqual(len(downloads), 2)
        for i in downloads:
            self.assertLess(names.index("Check the prerelease run"), i)
            self.assertEqual(steps[i]["with"]["run-id"], "${{ steps.run.outputs.run }}")
            self.assertEqual(steps[i]["with"]["pattern"], "artifacts-*")

    def test_gate_takes_the_release_notes_from_main(self):
        # The commit it releases may lack them (ADR-0075).
        fetch = ('gh api -H "Accept: application/vnd.github.raw+json" '
                 '"repos/$GH_REPO/contents/CHANGELOG.md?ref=main" > CHANGELOG.md')
        for job, before in [("check", "Check the version, the branch and the tags"),
                            ("promote", "Write the release manifest")]:
            with self.subTest(job):
                steps = jobs(self.gate())[job]["steps"]
                names = [s.get("name") for s in steps]
                notes = names.index("Take the release notes from main")
                self.assertIn(fetch, steps[notes]["run"])
                self.assertLess(notes, names.index(before))
        # dist makes a release without notes when it finds none.
        self.assertIn('changelog-section.sh "${TAG#v}"', steps[notes]["run"])

    def test_gate_installs_the_dist_release_yml_does(self):
        # The same archive and pin as release.yml's Linux runners.
        gate = job_text("release-gate.yml", "promote")
        release = read("release.yml")
        version = re.search(r"cargo-dist/releases/download/v([0-9.]+)/", release).group(1)
        pin = re.search(r"Linux-X64\) t=x86_64-unknown-linux-musl ext=tar.xz sum=([0-9a-f]{64})",
                        release).group(1)
        self.assertIn(f"/download/v{version}/cargo-dist-x86_64-unknown-linux-musl.tar.xz", gate)
        self.assertIn(f'echo "{pin}  $RUNNER_TEMP/dist.tar.xz" | sha256sum --check -', gate)
        self.assertNotIn("cargo-dist-cache", gate)

    def test_gate_attests_then_creates_a_draft_at_its_commit(self):
        steps = jobs(self.gate())["promote"]["steps"]
        names = [s.get("name") for s in steps]
        attest = steps[names.index("Attest")]
        self.assertTrue(attest["uses"].startswith("actions/attest@"))
        self.assertEqual(attest["with"]["subject-path"].strip(), "artifacts/*")
        self.assertLess(names.index("Cleanup"), names.index("Attest"))
        self.assertLess(names.index("Attest"), names.index("Create the draft release"))
        create = steps[names.index("Create the draft release")]["run"]
        self.assertIn('gh release create "$TAG" --target "$GITHUB_SHA"', create)
        self.assertIn("--draft artifacts/*", create)
        perms = jobs(self.gate())["promote"]["permissions"]
        self.assertEqual(perms, {"actions": "read", "contents": "write",
                                 "attestations": "write", "id-token": "write"})

    def test_only_prerelease_runs_release_yml(self):
        # release.yml only builds; the gate makes the release (ADR-0045).
        self.assertEqual(set(triggers(load_workflows()["release.yml"])), {"workflow_call"})
        callers = [name for name, wf in load_workflows().items()
                   for job in jobs(wf).values()
                   if job.get("uses") == "./.github/workflows/release.yml"]
        self.assertEqual(callers, ["prerelease.yml"])
        for name in load_workflows():
            self.assertNotIn("workflow run release.yml", read(name), name)

    def test_distribute_makes_no_branch(self):
        self.assertNotIn("branch", jobs(load_workflows()["release-distribute.yml"]))
        self.assertNotIn("new-branch", read("release-distribute.yml"))

    def test_gate_check_outputs(self):
        self.assertEqual(set(jobs(self.gate())["check"]["outputs"]), {"tag", "branch"})

    def test_gate_header_names_the_new_flow(self):
        with open(os.path.join(WORKFLOWS, "release-gate.yml")) as f:
            text = f.read()
        header = text[:text.index("\nname:")]
        self.assertIn("--ref release-1.2 -f version=1.2.0", header)
        self.assertIn("release-prepare.yml", header)

    def test_gate_points_to_signing(self):
        self.assertIn("sign-release.sh", job_text("release-gate.yml", "draft"))

    def test_gate_draft_job_needs_check_and_promote(self):
        # check gives the tag; promote must have made the draft.
        self.assertEqual(set(jobs(self.gate())["draft"]["needs"]), {"check", "promote"})

    def test_gate_draft_job_can_see_drafts(self):
        # GitHub shows a draft release only to callers with push access.
        self.assertEqual(jobs(self.gate())["draft"]["permissions"]["contents"], "write")

    def test_gate_leftover_draft_step_fails_on_other_errors(self):
        text = job_text("release-gate.yml", "promote")
        self.assertIn("release not found", text)
        self.assertIn("Could not look up the release", text)

    def test_gate_has_no_branch_or_finish_job(self):
        for job_id in ("branch", "finish"):
            self.assertNotIn(job_id, jobs(self.gate()))

    def test_gate_deletes_only_a_leftover_draft(self):
        text = job_text("release-gate.yml", "promote")
        self.assertIn("isDraft", text)
        self.assertLess(text.index("isDraft"), text.index("gh release create"))

    def test_gate_and_distribute_share_concurrency(self):
        self.assertEqual(self.gate()["concurrency"]["group"], "release-v${{ inputs.version }}")
        self.assertEqual(load_workflows()["release-distribute.yml"]["concurrency"]["group"],
                         "release-${{ inputs.tag }}")

    def test_ci_runs_on_release_branches(self):
        push = triggers(load_workflows()["ci.yml"])["push"]
        self.assertEqual(push["branches"], ["main", "release-*"])


class ReleaseExtraTests(unittest.TestCase):
    """release-extra.yml and the Tier 3 tarballs it adds (ADR-0045)."""

    def wf(self):
        return load_workflows()["release-extra.yml"]

    def extra_targets(self):
        import importlib.util
        path = os.path.join(os.path.dirname(WORKFLOWS), "scripts", "releaselib.py")
        spec = importlib.util.spec_from_file_location("releaselib", path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return set(module.EXTRA_TARGETS)

    def test_starts_only_by_hand_with_a_version(self):
        on = triggers(self.wf())
        self.assertEqual(set(on), {"workflow_dispatch"})
        self.assertEqual(set(on["workflow_dispatch"]["inputs"]), {"version", "run"})

    def test_shares_the_release_concurrency_group(self):
        self.assertEqual(self.wf()["concurrency"]["group"], "release-v${{ inputs.version }}")

    def test_checks_then_attests_then_adds_without_replacing(self):
        steps = jobs(self.wf())["add"]["steps"]
        names = [s.get("name") for s in steps]
        check = steps[names.index("Check the draft and the prerelease-extra run")]
        self.assertEqual(check["run"], '.github/scripts/release-extra.sh check "$VERSION" '
                                       '"$GITHUB_REF_NAME" "$GITHUB_SHA" "$RUN" >> "$GITHUB_OUTPUT"')
        self.assertEqual(check["env"]["RUN"], "${{ inputs.run }}")
        fetch = steps[names.index("Fetch the run's tarballs")]
        self.assertEqual(fetch["with"]["run-id"], "${{ steps.run.outputs.run }}")
        order = ["Check the draft and the prerelease-extra run", "Fetch the run's tarballs",
                 "Pick the tarballs to add", "Attest", "Add them to the draft",
                 "Write the notes section"]
        self.assertEqual([n for n in names if n in order], order)
        self.assertIn("sha256sum --check", steps[names.index("Pick the tarballs to add")]["run"])
        add = steps[names.index("Add them to the draft")]["run"]
        self.assertIn('gh release upload "$TAG" upload/*', add)
        self.assertNotIn("--clobber", read("release-extra.yml"))
        self.assertEqual(jobs(self.wf())["add"]["permissions"],
                         {"actions": "read", "contents": "write",
                          "attestations": "write", "id-token": "write"})

    def test_prerelease_extra_builds_every_tier3_target(self):
        # Each Tier 3 target leaves irsync-TARGET on the run, which
        # release-extra.yml downloads.
        kept = set()
        mac = jobs(load_workflows()["prerelease-extra.yml"])["x86_64-apple-darwin"]
        names = [s.get("name") for s in mac["steps"]]
        self.assertLess(names.index("Build"), names.index("Pack the tarball"))
        self.assertLess(names.index("Pack the tarball"), names.index("Upload the tarball"))
        upload = mac["steps"][names.index("Upload the tarball")]
        self.assertNotIn("if", upload)
        kept.add(upload["with"]["name"].removeprefix("irsync-"))
        bsd = jobs(load_workflows()["prerelease-extra.yml"])["aarch64-unknown-freebsd"]
        names = [s.get("name") for s in bsd["steps"]]
        self.assertLess(names.index("Build"), names.index("Upload the tarball"))
        upload = bsd["steps"][names.index("Upload the tarball")]
        self.assertNotIn("if", upload)
        kept.add(upload["with"]["name"].removeprefix("irsync-"))
        # A call from here always takes GitHub's VM: x86_64 only.
        _, matrix = FreeBsdTests.matrices(self)
        kept |= {m["target"] for m in matrix}
        self.assertEqual(kept, self.extra_targets())


REPLACE_KEY = ("replace the test key with the real release key "
               "(book/src/contributing/release-signing-key.md)")


def key_lines(text):
    """The base64 key lines of a minisign public key file."""
    return [l.strip() for l in text.splitlines()
            if l.strip() and not l.startswith("untrusted comment:")]


class ReleaseKeyTests(unittest.TestCase):
    """Fails while packaging/signing/release-keys.pub holds the test key.

    This is meant to keep a pull request red until the maintainer puts in
    the real key. It fails in both workflows that run these tests: the
    `workflows` job of ci.yml (`tools/ci.sh workflows`) and the `scripts`
    job of release-tooling.yml. It is not part of `tools/ci.sh check`.
    """

    def read_root(self, *path):
        with open(os.path.join(ROOT, *path)) as f:
            return f.read()

    def readme_keys(self):
        """The lines of the ```text block under "## Verify a download"."""
        readme = self.read_root("README.md")
        section = readme.split("## Verify a download", 1)[1]
        m = re.search(r"```text\n(.*?)```", section, re.S)
        self.assertIsNotNone(m, f"no ```text block with the key in README.md; {REPLACE_KEY}")
        return [l.strip() for l in m[1].splitlines() if l.strip()]

    def test_replace_the_test_key_with_the_real_release_key(self):
        keys = self.read_root("packaging", "signing", "release-keys.pub")
        test_pub = self.read_root(".github", "scripts", "tests", "fixtures", "minisign",
                                  "test.pub")
        test_id = test_pub.splitlines()[0].split()[-1]
        for line in key_lines(test_pub):
            self.assertNotIn(line, keys, f"release-keys.pub holds the test key; {REPLACE_KEY}")
        self.assertNotIn(test_id, keys, f"release-keys.pub names the test key; {REPLACE_KEY}")
        self.assertTrue(key_lines(keys), f"release-keys.pub holds no key; {REPLACE_KEY}")
        for doc in ("README.md", os.path.join("book", "src", "how-to", "verify-a-download.md")):
            self.assertNotIn("REPLACE-WITH-RELEASE-KEY", self.read_root(doc),
                             f"{doc} has no real key yet; {REPLACE_KEY}")
        self.assertEqual(self.readme_keys(), key_lines(keys),
                         f"the key in README.md is not the one in release-keys.pub; {REPLACE_KEY}")

    def test_security_md_shows_every_release_key(self):
        security = self.read_root("SECURITY.md")
        for line in key_lines(self.read_root("packaging", "signing", "release-keys.pub")):
            self.assertIn(line, security,
                          f"SECURITY.md does not show the key {line}; {REPLACE_KEY}")


if __name__ == "__main__":
    unittest.main()
