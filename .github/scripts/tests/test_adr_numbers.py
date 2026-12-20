"""Each ADR in docs/adr has a number of its own, the same in its file name and
its title.

Two branches that each take the next free number merge without a conflict, as
their file names differ. The test is here and not in tools/tests because CI
runs these on every pull request, one that changes only Markdown included."""
import collections
import pathlib
import re
import unittest

ADRS = pathlib.Path(__file__).resolve().parents[3] / "docs" / "adr"


class AdrNumberTests(unittest.TestCase):
    def setUp(self):
        self.files = sorted(ADRS.glob("ADR-*.md"))
        self.assertTrue(self.files, f"no ADRs in {ADRS}")

    def test_no_number_is_used_twice(self):
        by_number = collections.defaultdict(list)
        for path in self.files:
            by_number[path.name.split("-")[1]].append(path.name)
        twice = [names for names in by_number.values() if len(names) > 1]
        self.assertEqual(twice, [], "give all but one of these the next free number")

    def test_the_title_has_the_number_of_the_file_name(self):
        for path in self.files:
            if path.name == "ADR-0000-template.md":
                continue
            with self.subTest(path.name), path.open(encoding="utf-8") as f:
                number = re.match(r"ADR-\d{4}-", path.name)
                self.assertIsNotNone(number, "name it ADR-NNNN-short-title.md")
                self.assertTrue(f.readline().startswith(f"# {number[0][:-1]}: "),
                                f"the title must start with '# {number[0][:-1]}: '")


if __name__ == "__main__":
    unittest.main()
