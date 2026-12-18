import tempfile
import unittest
from pathlib import Path

from tidy_diagrams import tidy_diagrams

OUTER = ('<svg xmlns="http://www.w3.org/2000/svg" data-d2-version="v0.11.0" '
         'preserveaspectratio="xMinYMin meet" viewbox="0 0 392 1315">')
STYLE = ('<style>.d2-1 .text{font-family:d2-1-font-regular}'
         '@font-face{font-family:d2-1-font-regular;src:url(data:font/woff2;base64,d09GMgAB)}'
         '.d2-1 .text-bold{font-family:d2-1-font-bold}'
         '@font-face{font-family:d2-1-font-bold;src:url(data:font/woff2;base64,d09GMgAC)}'
         '.d2-1 .fill-N1{fill:#0A0F25}</style>')
TIDY_STYLE = ('<style>.d2-1 .text{font-family:d2-1-font-regular}'
              '.d2-1 .text-bold{font-family:d2-1-font-bold}'
              '.d2-1 .fill-N1{fill:#0A0F25}</style>')
INNER = '<svg class="d2-1 d2-svg" width="392" height="1315" viewbox="1 41 392 1315">{}</svg></svg>'


class TidyDiagramsTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.d = Path(self._tmp.name)

    def test_gives_each_diagram_its_viewbox_width_at_any_depth(self):
        page = self.d / "a" / "b.html"
        page.parent.mkdir()
        inner = INNER.format("")
        page.write_text(f"<pre>{OUTER}{inner}</pre>\n<pre>{OUTER}{inner}</pre>\n")
        self.assertEqual(tidy_diagrams(self.d), 1)
        sized = OUTER[:-1] + ' width="392">'
        self.assertEqual(page.read_text(), f"<pre>{sized}{inner}</pre>\n<pre>{sized}{inner}</pre>\n")

    def test_drops_the_fonts_and_keeps_the_rest_of_the_style(self):
        page = self.d / "x.html"
        page.write_text(OUTER + INNER.format(STYLE))
        tidy_diagrams(self.d)
        self.assertEqual(page.read_text(), OUTER[:-1] + ' width="392">' + INNER.format(TIDY_STYLE))

    def test_a_second_run_changes_nothing(self):
        page = self.d / "x.html"
        page.write_text(OUTER + INNER.format(STYLE))
        tidy_diagrams(self.d)
        self.assertEqual(tidy_diagrams(self.d), 0)

    def test_leaves_other_svgs_and_fonts_alone(self):
        page = self.d / "x.html"
        page.write_text('<svg xmlns="http://www.w3.org/2000/svg" viewbox="0 0 10 10"></svg>'
                        '<style>@font-face{font-family:Barlow;src:url(barlow.woff2)}</style>')
        self.assertEqual(tidy_diagrams(self.d), 0)


if __name__ == "__main__":
    unittest.main()
