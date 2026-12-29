"""Tests of posts.py, which holds the blog's posts to their settings."""

import shutil
import tempfile
import unittest
from pathlib import Path

import posts
from posts import PostError

ROOT = Path(__file__).resolve().parents[2]
GOOD = {"title": '"A"', "date": "2027-01-15", "description": '"B"', "authors": '["Ada Example"]'}


class PostTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="site-posts-"))
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        (self.root / posts.BLOG).mkdir(parents=True)
        (self.root / "site/theme").mkdir(parents=True)
        self.blog(shown=True)

    def blog(self, shown, link=None):
        link = shown if link is None else link
        (self.root / posts.BLOG / "_index.md").write_text(
            f'+++\ntitle = "Blog"\ndraft = {str(not shown).lower()}\n+++\n', encoding="utf-8")
        (self.root / "site/theme/theme.toml").write_text(
            f'name = "irsync"\n[extra]\nblog = {str(link).lower()}\n', encoding="utf-8")

    def post(self, name="a.md", extra="", **settings):
        given = {k: v for k, v in {**GOOD, **settings}.items() if v is not None}
        path = self.root / posts.BLOG / name
        path.parent.mkdir(exist_ok=True)
        path.write_text("+++\n" + "".join(f"{k} = {v}\n" for k, v in given.items()) + extra + "+++\nText.\n",
                        encoding="utf-8")
        return path

    def refused(self, why, **kw):
        with self.assertRaisesRegex(PostError, why):
            posts.check(self.root, **kw)

    def test_the_repository_is_in_order(self):
        posts.check(ROOT)
        posts.check(ROOT, drafts=True)

    def test_a_good_post_passes(self):
        self.post(authors='["Ada Example", "Bob Example"]')
        self.post("with-pictures/index.md")
        posts.check(self.root)

    def test_each_missing_setting_is_named_with_the_file(self):
        for name in GOOD:
            with self.subTest(name):
                self.post(**{name: None})
                self.refused(rf"blog/a\.md: it needs (a |an )?{name}")

    def test_wrong_settings(self):
        for settings in ({"authors": "[]"}, {"authors": '"Ada Example"'}, {"authors": '[" "]'},
                         {"date": '"2027-01-15"'}, {"title": '" "'}):
            with self.subTest(settings):
                self.post(**settings)
                self.refused(f"it needs (a )?{next(iter(settings))}")

    def test_broken_settings(self):
        path = self.post()
        path.write_text("Text.\n", encoding="utf-8")
        self.refused(r"\+\+\+")
        path.write_text("+++\ntitle = A\n+++\n", encoding="utf-8")
        self.refused("not valid TOML")

    def test_a_draft_may_be_unfinished_until_it_is_shown(self):
        self.post(description=None, draft="true")
        posts.check(self.root)
        self.refused("it needs a description", drafts=True)

    def test_the_blog_and_its_link_go_together(self):
        self.blog(shown=True, link=False)
        self.refused("turn both on, or neither")
        self.blog(shown=False, link=True)
        self.refused("turn both on, or neither")

    def test_a_finished_post_in_a_hidden_blog_is_refused(self):
        self.blog(shown=False)
        self.post()
        self.refused("the blog is still hidden")
        posts.check(self.root, drafts=True)

    def test_written_for(self):
        path = self.post(extra='[extra]\nwritten_for = "0.1.0-beta.11"\n')
        posts.check(self.root)
        self.assertEqual(posts.written_for(path), "0.1.0-beta.11")
        self.assertIsNone(posts.written_for(self.post()))
        self.post(extra='[extra]\nwritten_for = "beta"\n')
        self.refused("not a version of irsync")


if __name__ == "__main__":
    unittest.main()
