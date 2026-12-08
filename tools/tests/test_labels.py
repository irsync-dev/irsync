"""Tests for tools/labels.py: the label file, the diff and the issue rules. No network."""
import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
spec = importlib.util.spec_from_file_location("labels", os.path.join(ROOT, "tools", "labels.py"))
labels = importlib.util.module_from_spec(spec)
spec.loader.exec_module(labels)

TYPES = {"type:bug", "type:flaky", "type:feature", "type:docs", "type:chore", "type:research"}
AREAS = {"area:protocol", "area:daemon", "area:client", "area:fileset", "area:book", "area:site",
         "area:ci", "area:packaging", "area:perf", "area:tests", "area:network", "area:security",
         "area:platform", "area:telemetry", "area:foundational"}
KEPT = {"good first issue", "help wanted", "accessibility", "dependencies", "github_actions", "rust"}


def label(name, color="ededed", description=""):
    return {"name": name, "color": color, "description": description}


def issue(number, *names):
    return {"number": number, "title": f"issue {number}", "labels": [{"name": n} for n in names]}


class FileTests(unittest.TestCase):
    def setUp(self):
        self.names = [l["name"] for l in labels.load(labels.LABELS)]

    def test_file_loads(self):
        self.assertEqual(len(self.names), 35)
        self.assertEqual(len(set(self.names)), len(self.names))

    def test_file_keeps_dependabot_and_github_labels(self):
        self.assertLessEqual(KEPT, set(self.names))

    def test_file_has_each_dimension(self):
        self.assertEqual({n for n in self.names if n.startswith("type:")}, TYPES)
        self.assertEqual({n for n in self.names if n.startswith("area:")}, AREAS)


class LoadTests(unittest.TestCase):
    def load_text(self, text):
        with tempfile.NamedTemporaryFile("w", suffix=".toml", delete=False, encoding="utf-8") as f:
            f.write(text)
        self.addCleanup(os.unlink, f.name)
        return labels.load(f.name)

    def one(self, name="x:y", color="abcdef", description="d"):
        return f'[[label]]\nname = "{name}"\ncolor = "{color}"\ndescription = "{description}"\n'

    def test_load_reads_a_label(self):
        self.assertEqual(self.load_text(self.one()), [label("x:y", "abcdef", "d")])

    def test_load_rejects_hash_in_colour(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text(self.one(color="#abcdef"))

    def test_load_rejects_upper_case_colour(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text(self.one(color="ABCDEF"))

    def test_load_rejects_long_description(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text(self.one(description="a" * 101))

    def test_load_accepts_100_character_description(self):
        self.assertEqual(len(self.load_text(self.one(description="a" * 100))), 1)

    def test_load_rejects_duplicate_name(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text(self.one() + self.one())

    def test_load_rejects_missing_field(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text('[[label]]\nname = "x:y"\ncolor = "abcdef"\n')


class ChangesTests(unittest.TestCase):
    def test_changes_none_when_equal(self):
        want = [label("a", "abcdef", ""), label("b", "000000", "d")]
        have = [{"name": "a", "color": "abcdef", "description": None}, label("b", "000000", "d")]
        self.assertEqual(labels.label_changes(want, have, prune=True), [])

    def test_changes_create_update(self):
        want = [label("a", "111111", "x"), label("b", "222222", "y")]
        have = [label("b", "333333", "y")]
        self.assertEqual(labels.label_changes(want, have, prune=False),
                         [("create", "a", want[0]), ("update", "b", want[1])])

    def test_changes_update_on_description(self):
        want = [label("b", "222222", "new")]
        have = [label("b", "222222", "old")]
        self.assertEqual(labels.label_changes(want, have, prune=False), [("update", "b", want[0])])

    def test_changes_delete_only_with_prune(self):
        want = [label("a")]
        have = [label("a"), label("bug")]
        self.assertEqual(labels.label_changes(want, have, prune=False), [])
        self.assertEqual(labels.label_changes(want, have, prune=True), [("delete", "bug", {})])


class IssueTests(unittest.TestCase):
    KNOWN = TYPES | AREAS | {"os:windows"}

    def problems(self, *issues):
        return labels.issue_problems(list(issues), self.KNOWN)

    def test_good_issue(self):
        self.assertEqual(self.problems(issue(5, "type:bug", "area:daemon", "os:windows")), [])

    def test_issue_without_type(self):
        lines = self.problems(issue(5, "area:daemon"))
        self.assertEqual(len(lines), 1, lines)
        self.assertTrue(lines[0].startswith("#5 "), lines)
        self.assertIn("no type: label", lines[0])

    def test_issue_with_two_types(self):
        lines = self.problems(issue(5, "type:bug", "type:flaky", "area:tests"))
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("2 type: labels", lines[0])

    def test_issue_without_area(self):
        lines = self.problems(issue(5, "type:bug"))
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("no area: label", lines[0])

    def test_issue_with_unknown_label(self):
        lines = self.problems(issue(5, "type:bug", "area:ci", "x"))
        self.assertEqual(len(lines), 1, lines)
        self.assertTrue(lines[0].startswith("#5 "), lines)
        self.assertIn('unknown label "x"', lines[0])

    def test_unlabelled_issue_names_both(self):
        lines = self.problems(issue(7))
        self.assertEqual(len(lines), 2, lines)

    def test_foundational_needs_no_type(self):
        self.assertEqual(self.problems(issue(24, "area:foundational")), [])


class GitHubTests(unittest.TestCase):
    """check and apply, with gh replaced: it answers from GH and records calls."""
    WANT = [label("type:bug", "d73a4a", "wrong"), label("area:ci", "1d76db", "ci")]

    def run_with(self, have, issues, fn):
        calls = []

        def fake_gh(*args):
            calls.append(args)
            if args[:2] == ("label", "list"):
                return json.dumps(have)
            if args[:2] == ("issue", "list"):
                return json.dumps(issues)
            return ""
        with mock.patch.object(labels, "gh", fake_gh), \
             mock.patch.object(labels, "load", lambda path: self.WANT), \
             contextlib.redirect_stdout(io.StringIO()):
            result = fn()
        return result, calls

    def test_check_reports_label_and_issue_problems(self):
        have = [label("area:ci", "1d76db", "ci"), label("bug", "d73a4a", "")]
        lines, _ = self.run_with(have, [issue(9, "area:ci")], lambda: labels.check("o/r"))
        self.assertIn('missing label "type:bug"', lines)
        self.assertIn('extra label "bug"', lines)
        self.assertIn("#9 issue 9: no type: label", lines)
        self.assertEqual(len(lines), 3, lines)

    def test_check_reports_a_differing_label(self):
        have = [label("type:bug", "000000", "wrong"), label("area:ci", "1d76db", "ci")]
        lines, _ = self.run_with(have, [], lambda: labels.check("o/r"))
        self.assertEqual(lines, ['label "type:bug" differs from the file'])

    def test_check_asks_for_open_issues_of_the_repo(self):
        _, calls = self.run_with(self.WANT, [], lambda: labels.check("o/r"))
        issue_calls = [c for c in calls if c[:2] == ("issue", "list")]
        self.assertEqual(len(issue_calls), 1)
        self.assertIn("--repo", issue_calls[0])
        self.assertIn("o/r", issue_calls[0])
        self.assertIn("open", issue_calls[0])

    def test_apply_creates_and_updates_with_force(self):
        have = [label("area:ci", "ffffff", "ci")]
        _, calls = self.run_with(have, [], lambda: labels.apply("o/r", prune=False))
        self.assertIn(("label", "create", "type:bug", "--repo", "o/r", "--color", "d73a4a",
                       "--description", "wrong", "--force"), calls)
        self.assertIn(("label", "edit", "area:ci", "--repo", "o/r", "--name", "area:ci",
                       "--color", "1d76db", "--description", "ci"), calls)

    def test_apply_deletes_only_with_prune(self):
        have = self.WANT + [label("bug")]
        delete = ("label", "delete", "bug", "--repo", "o/r", "--yes")
        _, calls = self.run_with(have, [], lambda: labels.apply("o/r", prune=False))
        self.assertNotIn(delete, calls)
        _, calls = self.run_with(have, [], lambda: labels.apply("o/r", prune=True))
        self.assertIn(delete, calls)

    def test_apply_never_edits_an_issue(self):
        _, calls = self.run_with([], [issue(9)], lambda: labels.apply("o/r", prune=True))
        self.assertFalse([c for c in calls if c[0] == "issue" and c[1] != "list"], calls)

    def test_main_exit_codes(self):
        def main_printing():
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                return labels.main(["check"]), out.getvalue()
        (code, _), _ = self.run_with(self.WANT, [issue(9)], main_printing)
        self.assertEqual(code, 1)
        (code, printed), _ = self.run_with(self.WANT, [issue(9, "type:bug", "area:ci")], main_printing)
        self.assertEqual(code, 0)
        self.assertIn("All labels and issues match.", printed)


class FixTests(unittest.TestCase):
    """From the final review."""
    def load_text(self, text):
        with tempfile.NamedTemporaryFile("w", suffix=".toml", delete=False, encoding="utf-8") as f:
            f.write(text)
        self.addCleanup(os.unlink, f.name)
        return labels.load(f.name)

    def test_load_rejects_a_file_without_labels(self):
        with self.assertRaisesRegex(ValueError, "no labels"):
            self.load_text("# nothing here\n")

    def test_load_rejects_an_unknown_top_level_key(self):
        with self.assertRaisesRegex(ValueError, "labels"):
            self.load_text('[[label]]\nname = "a"\ncolor = "abcdef"\ndescription = "d"\n'
                           '[[labels]]\nname = "b"\ncolor = "abcdef"\ndescription = "d"\n')

    def test_load_rejects_an_unknown_field(self):
        with self.assertRaisesRegex(ValueError, "x:y"):
            self.load_text('[[label]]\nname = "x:y"\ncolor = "abcdef"\ndescription = "d"\ncolour = "x"\n')

    def test_load_rejects_names_that_differ_only_in_case(self):
        with self.assertRaisesRegex(ValueError, "Bug"):
            self.load_text('[[label]]\nname = "bug"\ncolor = "abcdef"\ndescription = "d"\n'
                           '[[label]]\nname = "Bug"\ncolor = "abcdef"\ndescription = "d"\n')

    def test_changes_match_names_regardless_of_case(self):
        want = [label("Bug", "abcdef", "d")]
        have = [label("bug", "abcdef", "d")]
        self.assertEqual(labels.label_changes(want, have, prune=True), [("update", "Bug", want[0])])

    def test_foundational_only_on_24(self):
        known = {"area:foundational", "type:bug", "area:ci"}
        lines = labels.issue_problems([issue(30, "type:bug", "area:ci", "area:foundational")], known)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("area:foundational is for #24 only", lines[0])

    def test_24_has_only_foundational(self):
        known = {"area:foundational", "type:bug", "area:ci"}
        lines = labels.issue_problems([issue(24, "area:foundational", "area:ci")], known)
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("#24 has only area:foundational", lines[0])


if __name__ == "__main__":
    unittest.main()
