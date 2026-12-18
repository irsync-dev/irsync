"""Tests for repo_page.py, the page of dist.irsync.org. They need no tools, so
they run everywhere; test_packaging.py checks that update-repo.py writes it."""
import html
import os
import re
import sys
import tempfile
import unittest

PKG = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ROOT = os.path.dirname(PKG)
sys.path.insert(0, PKG)
import repo_page  # noqa: E402


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def commands(page):
    """The text of the terminal strips, as a reader sees it."""
    return [html.unescape(re.sub(r"<[^>]+>", "", pre))
            for pre in re.findall(r"<pre>(.*?)</pre>", page, re.S)]


class RepoPageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = tmp.name

    def page(self, channel):
        repo_page.write_page(self.out, channel)
        return read(self.out, "index.html")

    def test_the_commands_are_for_the_channel(self):
        for channel, repo in (("stable", "irsync.repo"), ("beta", "irsync-beta.repo"),
                              ("alpha", "irsync-alpha.repo")):
            with self.subTest(channel):
                apt, dnf = commands(self.page(channel))
                self.assertEqual(apt, f"""\
$ sudo install -d /etc/apt/keyrings
$ sudo curl -fsSL https://dist.irsync.org/irsync.gpg -o /etc/apt/keyrings/irsync.gpg
$ echo "deb [signed-by=/etc/apt/keyrings/irsync.gpg] https://dist.irsync.org/apt {channel} main" \\
  | sudo tee /etc/apt/sources.list.d/irsync.list
$ sudo apt update
$ sudo apt install irsync""")
                self.assertEqual(dnf, f"""\
$ sudo curl -fsSL https://dist.irsync.org/{repo} -o /etc/yum.repos.d/{repo}
$ sudo dnf install irsync""")

    def test_the_beta_note_goes_away_with_the_first_stable_release(self):
        for channel in ("beta", "alpha"):
            page = self.page(channel)
            self.assertIn(f'<span class="badge">{channel}</span>', page)
            self.assertIn("There is no stable release yet", page)
        page = self.page("stable")
        self.assertNotIn('class="badge"', page)
        self.assertNotIn("no stable release", page)
        self.assertNotIn("keep a\n        backup", page)

    def test_every_file_the_page_loads_is_there(self):
        page = self.page("beta")
        # update-repo.py writes these next to the page.
        given = {"irsync.asc", "irsync.repo", "irsync-beta.repo", "irsync-alpha.repo"}
        refs = {r for r in re.findall(r'(?:href|src)="([^"]+)"', page)
                if not re.match(r"[a-z]+:", r)}
        refs |= set(re.findall(r'url\("([^"]+)"\)', read(self.out, "style.css")))
        for ref in refs - given:
            self.assertTrue(os.path.isfile(os.path.join(self.out, ref)), ref)
        fonts = {"fonts/" + n for n in os.listdir(os.path.join(self.out, "fonts"))
                 if n.endswith(".woff2")}
        self.assertEqual(fonts, {r for r in refs if r.startswith("fonts/")})

    def test_the_styles_come_from_the_tokens(self):
        self.page("beta")
        css = re.sub(r"/\*.*?\*/", "", read(self.out, "style.css"), flags=re.S)
        defined = set(re.findall(r"(--ir-[\w-]+):", read(self.out, "tokens.css")))
        self.assertLessEqual(set(re.findall(r"var\((--ir-[\w-]+)\)", css)), defined)
        # No colour, text size or font stack of its own.
        self.assertNotRegex(css, r"#[0-9a-fA-F]{3,8}\b|\b(?:rgb|hsl|oklch)a?\(")
        self.assertNotRegex(css, r"font-size:(?! var\()")
        self.assertNotRegex(re.sub(r"@font-face \{.*?\}", "", css, flags=re.S),
                            r"font-family:(?! var\()")

    def test_links_into_the_book_have_their_page_and_heading(self):
        links = re.findall(r'"https://irsync\.org/book/([^"#]*)(?:#([^"]*))?"', self.page("beta"))
        self.assertTrue(links)
        for path, anchor in links:
            if not path:
                continue
            text = read(ROOT, "book", "src", path + ".md")
            ids = {re.sub(r"[^\w-]", "", h.lower().replace(" ", "-"))
                   for h in re.findall(r"^#+ (.+)$", text, re.M)}
            if anchor:
                self.assertIn(anchor, ids, path)

    def test_a_marker_without_its_partner_fails(self):
        with self.assertRaises(ValueError):
            repo_page.render("<!-- page:channel -->beta", "beta")


if __name__ == "__main__":
    unittest.main()
