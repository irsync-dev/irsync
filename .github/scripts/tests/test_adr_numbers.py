"""Each ADR in docs/adr has a number of its own, the same in its file name and
its title, and NEXT-ADR-NUM names the next one.

Two branches that each take the next free number would merge without a
conflict, as their file names differ. So an ADR is a DRAFT-*.md until right
before its merge, and taking a number changes the one line of NEXT-ADR-NUM,
where git does see the conflict. The `changes` job of ci.yml runs this file
before everything else, with the runner's own Python: standard library only."""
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

    def test_no_draft_is_left(self):
        drafts = sorted(path.name for path in ADRS.glob("DRAFT-*"))
        self.assertEqual(drafts, [], "number these right before the merge: see "
                         "book/src/contributing/design-records.md")

    def test_next_adr_num_follows_the_highest_adr(self):
        last = self.files[-1].stem
        number = int(last.split("-")[1]) + 1
        self.assertEqual((ADRS / "NEXT-ADR-NUM").read_text(encoding="utf-8"),
                         f"{number:04} after {last}\n")


if __name__ == "__main__":
    unittest.main()
