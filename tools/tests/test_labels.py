"""Tests for tools/labels.py: the label file, the diff and the issue rules. No network."""
import importlib.util
import os
import tempfile
import unittest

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


if __name__ == "__main__":
    unittest.main()
