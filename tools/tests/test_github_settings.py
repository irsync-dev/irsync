"""Tests for tools/github_settings.py: the desired state and the diff. No network."""
import importlib.util
import os
import subprocess
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
spec = importlib.util.spec_from_file_location(
    "github_settings", os.path.join(ROOT, "tools", "github_settings.py"))
gs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gs)

REPO = "irsync-dev/irsync"


class DiffTests(unittest.TestCase):
    def test_diff_empty_when_equal(self):
        want = gs.desired(1)
        self.assertEqual(gs.diff(want, want), [])

    def test_diff_reports_missing_ruleset(self):
        want = {REPO: {"rulesets": {"main": gs.desired(1)[REPO]["rulesets"]["main"]}}}
        have = {REPO: {"rulesets": {}}}
        lines = gs.diff(want, have)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn(REPO, lines[0])
        self.assertIn("main", lines[0])

    def test_diff_reports_bypass_actor(self):
        tags = gs.desired(1)[REPO]["rulesets"]["Release tags"]
        want = {REPO: {"rulesets": {"Release tags": tags}}}
        have_tags = dict(tags, bypass_actors=[
            {"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}])
        have = {REPO: {"rulesets": {"Release tags": have_tags}}}
        lines = gs.diff(want, have)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("bypass_actors", lines[0])

    def test_diff_reports_extra_rule(self):
        tags = gs.desired(1)[REPO]["rulesets"]["Release tags"]
        want = {REPO: {"rulesets": {"Release tags": tags}}}
        have_tags = dict(tags, rules=dict(tags["rules"], creation={}))
        have = {REPO: {"rulesets": {"Release tags": have_tags}}}
        lines = gs.diff(want, have)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("rules", lines[0])
        self.assertIn("creation", lines[0])

    def test_diff_ignores_extra_keys(self):
        want = {REPO: {"actions": {"sha_pinning_required": True}}}
        have = {REPO: {"actions": {"sha_pinning_required": True, "enabled": True},
                       "immutable_releases": False}}
        self.assertEqual(gs.diff(want, have), [])

    def test_diff_reports_changed_value(self):
        want = {REPO: {"actions": {"sha_pinning_required": True}}}
        have = {REPO: {"actions": {"sha_pinning_required": False}}}
        self.assertEqual(gs.diff(want, have),
                         [f"{REPO}: actions.sha_pinning_required: want True, have False"])


class DesiredTests(unittest.TestCase):
    def test_desired_main_needs_ci_result(self):
        main = gs.desired(1)[REPO]["rulesets"]["main"]
        self.assertEqual(main["rules"]["required_status_checks"]["contexts"], ["CI result"])
        self.assertEqual(main["rules"]["pull_request"]["required_approving_review_count"], 0)
        self.assertEqual(main["bypass_actors"], [])

    def test_desired_dependency_graph_on(self):
        self.assertIs(gs.desired(1)[REPO]["dependency_graph"], True)

    def test_desired_no_repo_wide_secrets(self):
        # The release callers pass `secrets: inherit`, so a repo-wide secret
        # would reach the packages and Homebrew jobs.
        self.assertEqual(gs.desired(1)[REPO]["repo_wide_secrets"], [])

    def test_diff_reports_repo_wide_secret(self):
        want = {REPO: {"repo_wide_secrets": []}}
        have = {REPO: {"repo_wide_secrets": ["PACKAGES_GPG_PRIVATE_KEY"]}}
        lines = gs.diff(want, have)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("PACKAGES_GPG_PRIVATE_KEY", lines[0])

    def test_desired_private_vulnerability_reporting_main_only(self):
        want = gs.desired(1)
        self.assertIs(want[REPO]["private_vulnerability_reporting"], True)
        for repo, settings in want.items():
            if repo != REPO:
                self.assertNotIn("private_vulnerability_reporting", settings, repo)

    def test_diff_reports_private_vulnerability_reporting_off(self):
        want = {REPO: {"private_vulnerability_reporting": True}}
        have = {REPO: {"private_vulnerability_reporting": False}}
        self.assertEqual(gs.diff(want, have),
                         [f"{REPO}: private_vulnerability_reporting: want True, have False"])

    def test_fetch_reads_private_vulnerability_reporting(self):
        for answer, expected in [({"enabled": True}, True), ({"enabled": False}, False),
                                 (None, False)]:
            calls = []

            def fake_gh(*args, **kw):
                calls.append(args[0])
                if args[0].endswith("/private-vulnerability-reporting"):
                    return answer
                return {}

            with mock.patch.object(gs, "gh", fake_gh):
                state = gs.fetch(REPO)
            self.assertIs(state["private_vulnerability_reporting"], expected)
            self.assertIn(f"repos/{REPO}/private-vulnerability-reporting", calls)

    def test_apply_turns_on_private_vulnerability_reporting(self):
        calls = []
        with mock.patch.object(gs, "gh", lambda *a, **kw: calls.append(a)):
            gs.apply(REPO, {"private_vulnerability_reporting": True})
        self.assertIn((f"repos/{REPO}/private-vulnerability-reporting", "-X", "PUT"), calls)

    def test_apply_leaves_private_vulnerability_reporting_alone_when_unwanted(self):
        calls = []
        with mock.patch.object(gs, "gh", lambda *a, **kw: calls.append(a)):
            gs.apply(REPO, {})
        self.assertFalse([c for c in calls if "private-vulnerability" in c[0]])

    def test_desired_release_branches_like_main(self):
        rs = gs.desired(1)[REPO]["rulesets"]
        self.assertEqual(rs["Release branches"]["include"], ["refs/heads/release-*"])
        self.assertEqual(rs["Release branches"]["rules"], rs["main"]["rules"])

    def test_release_branches_bypass_only_deploy_keys(self):
        # release-prepare.yml rebases release-X.Y with the deploy key.
        rs = gs.desired(1)[REPO]["rulesets"]
        self.assertEqual(rs["Release branches"]["bypass_actors"],
                         [{"actor_id": None, "actor_type": "DeployKey", "bypass_mode": "always"}])
        for name in ("main", "Release tags"):
            self.assertEqual(rs[name]["bypass_actors"], [], name)

    def test_release_branch_env(self):
        env = gs.desired(42)[REPO]["environments"]["release-branch"]
        self.assertEqual(env, {"policies": [{"name": "main", "type": "branch"}],
                               "reviewers": [42], "prevent_self_review": False})

    def test_desired_one_deploy_key(self):
        # A DeployKey bypass covers every deploy key, so only this one may exist.
        self.assertEqual(gs.desired(1)[REPO]["deploy_keys"],
                         [{"title": "release-branch", "read_only": False}])
        for repo, settings in gs.desired(1).items():
            if repo != REPO:
                self.assertNotIn("deploy_keys", settings, repo)

    def test_extra_deploy_key_reported(self):
        want = {REPO: {"deploy_keys": gs.desired(1)[REPO]["deploy_keys"]}}
        have = {REPO: {"deploy_keys": [{"title": "other", "read_only": True},
                                       {"title": "release-branch", "read_only": False}]}}
        lines = gs.diff(want, have)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("deploy_keys", lines[0])

    def test_fetch_reads_deploy_keys(self):
        def fake_gh(*args, **kw):
            if args[0] == f"repos/{REPO}/keys":
                return [{"id": 1, "key": "ssh-ed25519 AAA", "title": "release-branch",
                         "read_only": False, "verified": True}]
            return {}

        with mock.patch.object(gs, "gh", fake_gh):
            state = gs.fetch(REPO)
        self.assertEqual(state["deploy_keys"], [{"title": "release-branch", "read_only": False}])

    def test_org_reports_deploy_keys_off(self):
        lines = gs.org_lines({"two_factor_requirement_enabled": True,
                              "deploy_keys_enabled_for_repositories": False})
        self.assertEqual(len(lines), 1)
        self.assertIn("deploy keys", lines[0])

    def test_org_lines_empty_when_ok(self):
        self.assertEqual(gs.org_lines({"two_factor_requirement_enabled": True,
                                       "deploy_keys_enabled_for_repositories": True}), [])

    def test_apply_org_turns_on_deploy_keys(self):
        calls = []

        def fake_gh(*args, **kw):
            calls.append((args, kw))
            return {"deploy_keys_enabled_for_repositories": False}

        with mock.patch.object(gs, "gh", fake_gh):
            gs.apply_org()
        self.assertIn(((f"orgs/{gs.ORG}", "-X", "PATCH"),
                       {"body": {"deploy_keys_enabled_for_repositories": True}}), calls)

    def test_apply_org_leaves_deploy_keys_on(self):
        calls = []

        def fake_gh(*args, **kw):
            calls.append(args)
            return {"deploy_keys_enabled_for_repositories": True}

        with mock.patch.object(gs, "gh", fake_gh):
            gs.apply_org()
        self.assertFalse([c for c in calls if "-X" in c])

    def test_apply_creates_no_keys(self):
        calls = []

        def fake_gh(*args, **kw):
            calls.append(args)
            return [] if args[0].endswith("/keys") else {}

        with mock.patch.object(gs, "gh", fake_gh), \
                mock.patch.object(gs, "required_check_has_passed", lambda repo: False), \
                mock.patch("builtins.print") as printed:
            gs.apply(REPO, gs.desired(1)[REPO])
        self.assertFalse([c for c in calls if "keys" in c[0] and "-X" in c])
        said = " ".join(str(c.args[0]) for c in printed.call_args_list)
        self.assertIn("release-branch", said)
        self.assertIn("deploy key", said)

    def test_stray_tags_reported(self):
        self.assertEqual(gs.stray_tag_lines("v1.0.1\n"),
                         ["irsync-dev/irsync: tag v1.0.1: has no GitHub Release (pushed by hand?)"])
        self.assertEqual(gs.stray_tag_lines(""), [])

    def test_stray_tag_script_failure_is_an_error(self):
        # Non-zero exit with empty stdout is a gh failure, not "clean".
        with mock.patch.object(gs.subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 1, stdout="", stderr="gh: boom")):
            lines = gs.stray_tags()
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("boom", lines[0])

    def test_stray_tag_script_finds_tags(self):
        with mock.patch.object(gs.subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 1, stdout="v1.0.1\nv1.0.2\n", stderr="::error::x")):
            self.assertEqual(len(gs.stray_tags()), 2)
        with mock.patch.object(gs.subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 0, stdout="", stderr="")):
            self.assertEqual(gs.stray_tags(), [])

    def test_desired_tags_allow_creation(self):
        tags = gs.desired(1)[REPO]["rulesets"]["Release tags"]
        self.assertNotIn("creation", tags["rules"])
        self.assertEqual(set(tags["rules"]), {"update", "deletion", "non_fast_forward"})
        self.assertEqual(tags["bypass_actors"], [])

    def test_desired_release_env_tag_only(self):
        env = gs.desired(42)[REPO]["environments"]["release"]
        self.assertEqual(env["policies"], [{"name": "v*", "type": "tag"}])
        self.assertEqual(env["reviewers"], [42])
        self.assertIs(env["prevent_self_review"], False)

    def test_desired_site_env_main_only(self):
        env = gs.desired(42)[REPO]["environments"]["site"]
        self.assertEqual(env["policies"], [{"name": "main", "type": "branch"}])
        self.assertEqual(env["reviewers"], [])

    def test_desired_macos_signing_env(self):
        # The Mac builds of a release-* or candidate-* branch sign with its
        # secrets (ADR-0048, ADR-0075); nightly runs must not wait for a
        # reviewer. So a ruleset must guard every branch it opens for.
        main = gs.desired(42)[REPO]
        env = main["environments"]["macos-signing"]
        # In the order fetch() sorts them, or check would always differ.
        self.assertEqual(env["policies"], [{"name": "candidate-*", "type": "branch"},
                                           {"name": "release-*", "type": "branch"}])
        self.assertEqual(env["reviewers"], [])
        guarded = [i for rs in main["rulesets"].values() for i in rs["include"]]
        for p in env["policies"]:
            self.assertIn(f"refs/heads/{p['name']}", guarded)

    def test_desired_candidate_branches_only_for_the_app(self):
        rs = gs.desired(42, 777)[REPO]["rulesets"]["Candidate branches"]
        self.assertEqual(rs["include"], ["refs/heads/candidate-*"])
        self.assertEqual(set(rs["rules"]), {"creation", "update", "deletion", "non_fast_forward"})
        self.assertEqual(rs["bypass_actors"], [
            {"actor_id": 777, "actor_type": "Integration", "bypass_mode": "always"}])
        # Until the App exists, nobody.
        self.assertEqual(gs.desired(42)[REPO]["rulesets"]["Candidate branches"]["bypass_actors"], [])

    def test_desired_candidate_branch_env_main_only(self):
        env = gs.desired(42)[REPO]["environments"]["candidate-branch"]
        self.assertEqual(env, {"policies": [{"name": "main", "type": "branch"}],
                               "reviewers": [], "prevent_self_review": False})

    def test_apply_guards_candidate_branches_before_signing_opens(self):
        calls = []

        def fake_gh(*args, body=None, **kw):
            calls.append((args[0], body))
            return [] if args[0].endswith(("/keys", "/rulesets")) else {}

        with mock.patch.object(gs, "gh", fake_gh), \
                mock.patch.object(gs, "required_check_has_passed", lambda repo: False), \
                mock.patch("builtins.print"):
            gs.apply(REPO, gs.desired(1)[REPO])
        ruleset = next(i for i, (_, b) in enumerate(calls)
                       if b and b.get("name") == "Candidate branches")
        opened = next(i for i, (_, b) in enumerate(calls)
                      if b == {"name": "candidate-*", "type": "branch"})
        self.assertLess(ruleset, opened)

    def test_candidate_app_is_found_by_name(self):
        app = {"app_id": 7, "app_slug": gs.CANDIDATE_APP}
        for found, want in [([{"app_id": 1, "app_slug": "other"}, app], app), ([], None)]:
            with mock.patch.object(gs, "gh", lambda *a, **kw: {"installations": found}):
                self.assertEqual(gs.candidate_app(), want)

    def test_candidate_app_lines(self):
        good = {"app_id": 7, "app_slug": gs.CANDIDATE_APP, "repository_selection": "selected",
                "permissions": {"contents": "write", "metadata": "read"}, "suspended_at": None}
        self.assertEqual(gs.candidate_app_lines(good), [])
        for app, word in [
                (None, "not installed"),
                (dict(good, suspended_at="2026-12-30T00:00:00Z"), "suspended"),
                (dict(good, repository_selection="all"), "every repository"),
                (dict(good, permissions=dict(good["permissions"], workflows="write")), "workflows")]:
            with self.subTest(word=word):
                lines = gs.candidate_app_lines(app)
                self.assertEqual(len(lines), 1, lines)
                self.assertIn(word, lines[0])

    def test_desired_other_repos(self):
        want = gs.desired(1)
        for repo in ["irsync-dev/iroh", "irsync-dev/noq-perf"]:
            self.assertIn(repo, want)
            pinned = want[repo]["rulesets"]["Pinned branches"]
            self.assertEqual(pinned["include"],
                             ["refs/heads/irsync-*", "refs/heads/v*-irsync"], repo)
            self.assertEqual(set(pinned["rules"]), {"deletion", "non_fast_forward"}, repo)
        for repo in ["irsync-dev/homebrew-tap", "irsync-dev/packages"]:
            rules = want[repo]["rulesets"]["Default branch"]["rules"]
            self.assertEqual(set(rules), {"deletion", "non_fast_forward"}, repo)


class RulesetPayloadTests(unittest.TestCase):
    def test_roundtrip(self):
        """A ruleset written by apply() reads back to the same state."""
        main = gs.desired(1)[REPO]["rulesets"]["main"]
        api = gs.ruleset_payload("main", main)
        self.assertEqual(api["enforcement"], "active")
        self.assertEqual(gs.normalize_ruleset(api), main)

    def test_roundtrip_of_candidate_branches(self):
        want = gs.desired(1, 777)[REPO]["rulesets"]["Candidate branches"]
        api = gs.ruleset_payload("Candidate branches", want)
        # GitHub adds this to the rule by itself.
        update = next(r for r in api["rules"] if r["type"] == "update")
        update["parameters"] = {"update_allows_fetch_and_merge": False}
        self.assertEqual(gs.normalize_ruleset(api), want)
        update["parameters"]["update_allows_fetch_and_merge"] = True
        self.assertNotEqual(gs.normalize_ruleset(api), want)

    def test_roundtrip_with_bypass(self):
        branches = gs.desired(1)[REPO]["rulesets"]["Release branches"]
        api = gs.ruleset_payload("Release branches", branches)
        self.assertEqual(api["bypass_actors"], branches["bypass_actors"])
        self.assertEqual(gs.normalize_ruleset(api), branches)


if __name__ == "__main__":
    unittest.main()
