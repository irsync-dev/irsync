import tempfile
import unittest
from pathlib import Path

from size_diagrams import size_diagrams

OUTER = ('<svg xmlns="http://www.w3.org/2000/svg" data-d2-version="v0.11.0" '
         'preserveaspectratio="xMinYMin meet" viewbox="0 0 392 1315">')
INNER = '<svg class="d2-1 d2-svg" width="392" height="1315" viewbox="1 41 392 1315"></svg></svg>'


class SizeDiagramsTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.d = Path(self._tmp.name)

    def test_gives_each_diagram_its_viewbox_width_at_any_depth(self):
        page = self.d / "a" / "b.html"
        page.parent.mkdir()
        page.write_text(f"<pre>{OUTER}{INNER}</pre>\n<pre>{OUTER}{INNER}</pre>\n")
        self.assertEqual(size_diagrams(self.d), 1)
        sized = OUTER[:-1] + ' width="392">'
        self.assertEqual(page.read_text(), f"<pre>{sized}{INNER}</pre>\n<pre>{sized}{INNER}</pre>\n")

    def test_a_second_run_changes_nothing(self):
        page = self.d / "x.html"
        page.write_text(OUTER + INNER)
        size_diagrams(self.d)
        self.assertEqual(size_diagrams(self.d), 0)

    def test_leaves_other_svgs_alone(self):
        page = self.d / "x.html"
        page.write_text('<svg xmlns="http://www.w3.org/2000/svg" viewbox="0 0 10 10"></svg>')
        self.assertEqual(size_diagrams(self.d), 0)


if __name__ == "__main__":
    unittest.main()
