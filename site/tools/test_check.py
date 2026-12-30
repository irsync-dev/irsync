import subprocess
import tempfile
import unittest
from pathlib import Path

import contextlib
import io

from check import (check_doc_links, check_drafts, check_feed, check_flags, check_fonts, check_html_links, check_links,
                   check_moved, check_sitemap, cli_flags, documented_commands,
                   flag_sources, main, site_sources)


def write(root, rel, text):
    p = Path(root) / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)
    return p


def git_repo(root, files):
    """Commit `files` ({path: text}) into a fresh repository at `root`."""
    for rel, text in files.items():
        write(root, rel, text)
    for cmd in (
        ["init", "-q"],
        ["add", "."],
        ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"],
    ):
        subprocess.run(["git", "-C", str(root), *cmd], check=True)


class TmpCase(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.d = Path(self._tmp.name)


class SitemapTests(TmpCase):
    def sitemap(self, *refs):
        write(self.d, "sitemap.xml", "".join(f"<url><loc>{r}</loc></url>" for r in refs))
        return check_sitemap(self.d)

    def test_its_pages_are_there(self):
        write(self.d, "index.html", "x")
        write(self.d, "fileset/index.html", "x")
        self.assertEqual(self.sitemap("https://irsync.org/", "https://irsync.org/fileset/"), [])

    def test_problems(self):
        self.assertEqual(check_sitemap(self.d), ["sitemap.xml: no such file"])
        write(self.d, "index.html", "x")
        self.assertEqual(self.sitemap(), ["sitemap.xml: names no page"])
        self.assertEqual(len(self.sitemap("https://irsync.org/nope/")), 1)
        self.assertEqual(self.sitemap("https://dev.irsync.org/"),
                         ["sitemap.xml: https://dev.irsync.org/: not on https://irsync.org"])


class FeedTests(TmpCase):
    def feed(self, *refs):
        write(self.d, "blog/atom.xml", '<feed xmlns="http://www.w3.org/2005/Atom">'
              + "".join(f'<entry><link href="{r}"/></entry>' for r in refs) + "</feed>")
        return check_feed(self.d)

    def test_a_site_without_a_blog_needs_no_feed(self):
        self.assertEqual(check_feed(self.d), [])
        write(self.d, "blog/index.html", "x")
        self.assertEqual(check_feed(self.d), ["blog/atom.xml: no such file"])

    def test_its_addresses_are_pages_of_irsync_org(self):
        write(self.d, "blog/a/index.html", "x")
        self.assertEqual(self.feed("https://irsync.org/blog/a/"), [])
        self.assertEqual(len(self.feed("https://irsync.org/blog/b/")), 1)
        for ref in ("/blog/a/", "https://dev.irsync.org/blog/a/"):
            self.assertEqual(self.feed(ref), [f"blog/atom.xml: {ref}: not on https://irsync.org"])

    def test_broken_xml_is_reported(self):
        write(self.d, "blog/atom.xml", "<feed>")
        self.assertEqual(len(check_feed(self.d)), 1)


class DraftTests(TmpCase):
    def test_a_build_with_drafts_is_refused(self):
        self.assertEqual(check_drafts(self.d), [])
        write(self.d, "DRAFTS", "x")
        self.assertEqual(check_drafts(self.d), ["this build shows drafts: do not deploy it"])


class SourcesTests(TmpCase):
    def test_a_post_written_for_an_older_irsync_is_left_out(self):
        template = write(self.d, "site/theme/templates/index.html", "x")
        new = write(self.d, "site/irsync.org/content/blog/new.md", '+++\ntitle = "A"\n+++\n')
        write(self.d, "site/irsync.org/content/blog/old.md",
              '+++\n[extra]\nwritten_for = "0.1.0-beta.1"\n+++\n`irsync --gone a b:`\n')
        self.assertEqual(flag_sources(self.d), [template, new])


    def test_no_pages_stops_the_check(self):
        write(self.d, "site/theme/templates/index.html", "x")
        with self.assertRaisesRegex(SystemExit, "have they moved"):
            site_sources(self.d)
        page = write(self.d, "site/irsync.org/content/a/b.md", "x")
        self.assertIn(page, site_sources(self.d))


class LinkTests(TmpCase):
    def test_the_address_for_link_cards_is_checked(self):
        write(self.d, "index.html", '<meta property="og:url" content="https://irsync.org/nope/" />')
        self.assertEqual(len(check_links(self.d)), 1)

    def test_missing_file_is_reported(self):
        write(self.d, "a.html", '<a href="b.html">b</a>')
        self.assertEqual(len(check_links(self.d)), 1)

    def test_missing_anchor_is_reported(self):
        write(self.d, "a.html", '<a href="b.html#gone">b</a>')
        write(self.d, "b.html", '<h1 id="here">b</h1>')
        self.assertIn("#gone", check_links(self.d)[0])

    def test_present_anchor_and_external_pass(self):
        write(
            self.d,
            "a.html",
            '<a href="b.html#here">b</a><a href="https://x.org">x</a>'
            '<a href="mailto:a@b.c">m</a>',
        )
        write(self.d, "b.html", '<h1 id="here">b</h1>')
        self.assertEqual(check_links(self.d), [])

    def test_address_without_html_resolves_to_the_page(self):
        # The site links to x for x.html, as Cloudflare serves it.
        write(self.d, "a.html", '<a href="b#here">b</a><a href="sub/">s</a><a href="c">c</a>')
        write(self.d, "b.html", '<h1 id="here">b</h1>')
        write(self.d, "sub/index.html", "<p>s</p>")
        problems = check_links(self.d)
        self.assertEqual(problems, ["a.html: c: no such file"])

    def test_links_to_the_two_sites_are_checked_against_the_build(self):
        write(self.d, "index.html",
              '<a href="https://irsync.org/book/b#here">b</a>'
              '<a href="https://irsync.org/">home</a>'
              '<a href="https://dev.irsync.org/dev/c">c</a>'
              '<a href="https://irsync.org/book/gone">gone</a>'
              '<a href="https://dev.irsync.org/dev/c#gone">no id</a>')
        write(self.d, "book/b.html", '<h1 id="here">b</h1>')
        write(self.d, "dev/c.html", "<p>c</p>")
        problems = check_links(self.d)
        self.assertEqual(len(problems), 2, problems)
        self.assertIn("https://irsync.org/book/gone: no such file", problems[0])
        self.assertIn("no id #gone", problems[1])


class RedirectTests(TmpCase):
    """Addresses the site redirects with `_redirects`, such as /chat."""

    def setUp(self):
        super().setUp()
        write(self.d, "index.html", '<a href="https://irsync.org/chat">c</a>')

    def test_a_redirected_address_passes(self):
        write(self.d, "_redirects", "# the chat\n\n/chat https://discord.gg/x 302\n")
        self.assertEqual(check_links(self.d), [])

    def test_without_a_redirect_it_is_reported(self):
        self.assertEqual(check_links(self.d),
                         ["index.html: https://irsync.org/chat: no such file"])

    def test_only_the_exact_address_redirects(self):
        write(self.d, "_redirects", "/chat https://discord.gg/x 302\n")
        write(self.d, "index.html", '<a href="https://irsync.org/chatter">a</a>'
                                    '<a href="https://irsync.org/chat#x">b</a>')
        self.assertEqual(check_links(self.d),
                         ["index.html: https://irsync.org/chatter: no such file",
                          "index.html: https://irsync.org/chat#x: no such file"])

    def test_a_document_may_link_to_it(self):
        write(self.d, "_redirects", "/chat https://discord.gg/x 302\n")
        write(self.d, "repo/README.md", "[Chat on Discord](https://irsync.org/chat).")
        self.assertEqual(check_doc_links(self.d / "repo", self.d, ["README.md"]), [])


class DocLinkTests(TmpCase):
    """Links from README.md and SECURITY.md to the two sites (#334)."""

    def setUp(self):
        super().setUp()
        self.repo = self.d / "repo"
        self.site = self.d / "site"
        write(self.site, "index.html", "<p>home</p>")
        write(self.site, "book/how-to/verify.html", '<h1 id="keys">v</h1>')
        write(self.site, "dev/explanation/security.html", "<h1>s</h1>")

    def test_links_that_the_build_has_pass(self):
        write(self.repo, "SECURITY.md",
              "[Verify](https://irsync.org/book/how-to/verify#keys) and\n"
              "[Security](https://dev.irsync.org/dev/explanation/security)\n"
              "in the book, and <https://irsync.org/>.")
        self.assertEqual(check_doc_links(self.repo, self.site, ["SECURITY.md"]), [])

    def test_a_page_or_id_the_build_lacks_is_reported(self):
        write(self.repo, "SECURITY.md",
              "[Security](https://irsync.org/book/explanation/security).\n"
              "[Verify](https://irsync.org/book/how-to/verify#gone)\n"
              "[Old](https://irsync.org/dev/explanation/security)\n"
              "[Elsewhere](https://example.org/book/gone)")
        problems = check_doc_links(self.repo, self.site, ["SECURITY.md"])
        self.assertEqual(len(problems), 3, problems)
        self.assertEqual(problems[0], "SECURITY.md: https://irsync.org/book/explanation/security: "
                                      "no such file")
        self.assertIn("no id #gone", problems[1])
        self.assertIn("irsync.org has no /dev/", problems[2])

    def test_dev_book_is_only_on_dev_irsync_org(self):
        # The promote leaves dev/ out of irsync.org.
        write(self.d, "index.html",
              '<a href="https://irsync.org/dev/c">abs</a><a href="dev/c">rel</a>')
        write(self.d, "book/b.html", '<a href="../dev/c">rel</a>')
        write(self.d, "dev/c.html", '<a href="../dev/c">self</a><a href="../book/b">book</a>')
        problems = check_links(self.d)
        self.assertEqual(len(problems), 3, problems)
        self.assertIn("book/b.html: ../dev/c: dev/ is only on dev.irsync.org", problems[0])
        self.assertIn("index.html: https://irsync.org/dev/c: irsync.org has no /dev/", problems[1])
        self.assertIn("index.html: dev/c: dev/ is only on dev.irsync.org", problems[2])

    def test_html_addresses_are_reported(self):
        write(self.d, "a.html", '<a href="b.html">b</a><a href="b">b</a>'
                                '<a href="https://x.org/b.html">x</a>')
        write(self.d, "b.html", "<p>b</p>")
        self.assertEqual(check_html_links(self.d),
                         ["a.html: b.html: link to b instead; the site redirects .html addresses"])


class FontTests(TmpCase):
    def test_font_files_and_fonts_directory_are_reported(self):
        write(self.d, "book/fonts/fonts.css", "")
        write(self.d, "book/x/open-sans.woff2", "")
        problems = check_fonts(self.d)
        self.assertEqual(len(problems), 2, problems)

    def test_barlow_in_top_level_fonts_passes(self):
        write(self.d, "fonts/barlow-latin-400-normal.woff2", "")
        write(self.d, "fonts/barlow-latin-600-normal.woff2", "")
        write(self.d, "fonts/barlow-semi-condensed-latin-400-normal.woff2", "")
        write(self.d, "fonts/barlow-semi-condensed-latin-600-normal.woff2", "")
        write(self.d, "fonts/barlow-OFL.txt", "")
        self.assertEqual(check_fonts(self.d), [])

    def test_atkinson_and_jetbrains_mono_in_top_level_fonts_pass(self):
        for f in (
            "atkinson-hyperlegible-next-latin-400-normal.woff2",
            "atkinson-hyperlegible-next-latin-400-italic.woff2",
            "atkinson-hyperlegible-next-latin-600-normal.woff2",
            "jetbrains-mono-latin-400-normal.woff2",
            "jetbrains-mono-latin-400-italic.woff2",
            "jetbrains-mono-latin-600-normal.woff2",
            "atkinson-hyperlegible-next-OFL.txt",
            "jetbrains-mono-OFL.txt",
        ):
            write(self.d, f"fonts/{f}", "")
        self.assertEqual(check_fonts(self.d), [])

    def test_the_site_fonts_in_the_book_are_reported(self):
        write(self.d, "book/fonts/atkinson-hyperlegible-next-latin-400-normal.woff2", "")
        problems = check_fonts(self.d)
        # the book's fonts directory and the file in it
        self.assertEqual(len(problems), 2, problems)

    def test_inter_no_longer_ships(self):
        # Running text was in Inter until #816.
        write(self.d, "fonts/inter-latin-400-normal.woff2", "")
        self.assertEqual(len(check_fonts(self.d)), 1)

    def test_other_fonts_next_to_barlow_are_reported(self):
        write(self.d, "fonts/barlow-latin-400-normal.woff2", "")
        write(self.d, "fonts/open-sans.woff2", "")
        write(self.d, "book/fonts/barlow-latin-400-normal.woff2", "")
        problems = check_fonts(self.d)
        # the stray top-level font, and the book's fonts directory and file
        self.assertEqual(len(problems), 3, problems)

    def test_site_without_fonts_passes(self):
        write(self.d, "index.html", "<p>x</p>")
        write(self.d, "book/css/general.css", "body { font-family: sans-serif; }")
        self.assertEqual(check_fonts(self.d), [])


class MovedTests(TmpCase):
    def test_reference_to_moved_file_is_reported(self):
        git_repo(self.d, {"tools/a.sh": "# see docs/x.md\n"})
        self.assertEqual(len(check_moved(self.d, ["docs/x.md"])), 1)

    def test_reference_from_an_adr_is_ignored(self):
        git_repo(self.d, {"docs/adr/ADR-0001-x.md": "see docs/x.md\n"})
        self.assertEqual(check_moved(self.d, ["docs/x.md"]), [])

    def test_existing_moved_file_is_not_yet_enforced(self):
        git_repo(self.d, {"docs/x.md": "x\n", "tools/a.sh": "# see docs/x.md\n"})
        self.assertEqual(check_moved(self.d, ["docs/x.md"]), [])

    def test_bare_file_name_is_reported(self):
        git_repo(self.d, {"tools/a.sh": "# see x.md\n"})
        self.assertEqual(len(check_moved(self.d, ["docs/x.md"])), 1)

    def test_sibling_link_with_moved_name_is_not_reported(self):
        git_repo(
            self.d,
            {"book/src/a/x.md": "x\n", "book/src/a/b.md": "see [x](x.md)\n"},
        )
        self.assertEqual(check_moved(self.d, ["docs/x.md"]), [])

    def test_bare_name_without_existing_target_is_reported(self):
        git_repo(self.d, {"tools/a.sh": "# see x.md\n"})
        self.assertEqual(len(check_moved(self.d, ["docs/x.md"])), 1)

    def test_name_that_goes_on_is_not_a_match(self):
        # A config key such as daemon.mdns is not a reference to daemon.md.
        git_repo(self.d, {"tools/a.sh": "set x.mdns false\nsee docs/x.mdns\n"})
        self.assertEqual(check_moved(self.d, ["docs/x.md"]), [])

    def test_name_before_an_anchor_or_full_stop_is_reported(self):
        git_repo(self.d, {"tools/a.sh": "see x.md#top\nsee x.md.\nsee docs/x.md.\n"})
        self.assertEqual(len(check_moved(self.d, ["docs/x.md"])), 3)

    def test_longer_path_is_not_a_match(self):
        git_repo(self.d, {"notes.md": "see book/docs/x.md\n"})
        self.assertEqual(check_moved(self.d, ["docs/x.md"]), [])


class FlagTests(TmpCase):
    def test_unknown_flag_is_reported(self):
        p = write(self.d, "p.md", "Run `irsync --frobnicate a b:` now.\n")
        problems = check_flags([p], {"--archive"})
        self.assertEqual(len(problems), 1)
        self.assertIn("--frobnicate", problems[0])

    def test_flag_with_value_and_non_irsync_lines(self):
        p = write(self.d, "p.md", "`irsync --timeout=30`, `fileset --frob`\n")
        self.assertEqual(check_flags([p], {"--timeout"}), [])

    def test_code_block_line_with_prompt(self):
        p = write(self.d, "p.md", "```sh\n$ irsync --bogus x\nirsync --ok y\n```\n")
        problems = check_flags([p], {"--ok"})
        self.assertEqual(len(problems), 1)
        self.assertIn("--bogus", problems[0])

    def test_command_line_table_first_column(self):
        p = write(
            self.d,
            "book/src/reference/command-line.md",
            "| Flag | Meaning |\n|---|---|\n| `--known` | a |\n"
            "| `--nope`, `--known` | b |\n| `-x` | c --prose |\n",
        )
        problems = check_flags([p], {"--known"})
        self.assertEqual(len(problems), 1)
        self.assertIn("--nope", problems[0])


    def test_cli_flags_reads_repeatable_option(self):
        # clap marks a counted or repeatable flag with `...`: `-v, --verbose...`.
        help_text = (
            "Usage: x [OPTIONS]\n\nOptions:\n"
            "  -v, --verbose...    Log more\n"
            "      --exclude <PATTERN>  Exclude\n"
            "  -@, --modify-window <NUM>  Window, as rsync's -@\n"
            "  -h, --help          Print help\n"
        )
        binary = Path(self.d) / "fakebin"
        binary.write_text("#!/bin/sh\ncat <<'EOF'\n" + help_text + "EOF\n")
        binary.chmod(0o755)
        flags = cli_flags(binary)
        want = {"-v", "--verbose", "--exclude", "-@", "--modify-window", "-h", "--help"}
        self.assertTrue(want <= flags, flags)

    def fake_cli(self):
        """A CLI with a listed command `sync` and a hidden command `secret`.
        Any other first word is a positional: it gets the top-level help."""
        binary = Path(self.d) / "fakebin"
        binary.write_text(
            "#!/bin/sh\n"
            'case "$1" in\n'
            "sync) printf 'Usage: fakebin sync [OPTIONS]\\n\\nOptions:\\n      --archive  Keep\\n' ;;\n"
            "secret) printf 'Usage: fakebin secret [OPTIONS] <FILE>\\n\\nOptions:\\n      --deep <X>  Dig\\n' ;;\n"
            "*) printf 'Usage: fakebin [OPTIONS] [COMMAND]\\n\\nCommands:\\n  sync  Copy\\n\\nOptions:\\n  -q, --quiet  Hush\\n' ;;\n"
            "esac\n")
        binary.chmod(0o755)
        return binary

    def test_cli_flags_misses_a_hidden_command_unless_named(self):
        binary = self.fake_cli()
        self.assertEqual(cli_flags(binary), {"-q", "--quiet", "--archive"})
        self.assertEqual(cli_flags(binary, also=["secret"]), {"-q", "--quiet", "--archive", "--deep"})

    def test_cli_flags_ignores_a_named_word_that_is_no_command(self):
        # `fakebin photos --help` prints the top-level help: photos is an argument.
        binary = self.fake_cli()
        self.assertEqual(cli_flags(binary, also=["photos", "sync"]), {"-q", "--quiet", "--archive"})

    def test_cli_flags_reads_the_spellings_a_description_names(self):
        # irsync turns `--man` and `help --full` into `man` before it reads
        # its options, so only the description of `man` names them.
        binary = Path(self.d) / "fakebin"
        binary.write_text(
            "#!/bin/sh\n"
            'case "$1" in\n'
            "man) printf 'Show the manual. `--man` and `help --full` do the same,\\nnot --prose.\\n\\n"
            "Usage: fakebin man [OPTIONS]\\n\\nOptions:\\n      --html  Open `--inside` it\\n' ;;\n"
            "*) printf 'A tool, see `--top`\\n\\nUsage: fakebin [COMMAND]\\n\\nCommands:\\n  man  Show, as `--listed`\\n' ;;\n"
            "esac\n")
        binary.chmod(0o755)
        self.assertEqual(cli_flags(binary), {"--top", "--man", "--full", "--html"})

    def test_without_a_site_only_the_flags_are_checked(self):
        # A CLI with no flags at all: every flag the real pages show is
        # unknown, and nothing else is reported, with no site to look at.
        binary = Path(self.d) / "fakebin"
        binary.write_text("#!/bin/sh\nprintf 'Usage: fakebin\\n'\n")
        binary.chmod(0o755)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = main(["--irsync", str(binary)])
        lines = out.getvalue().splitlines()
        self.assertEqual(code, 1)
        self.assertTrue(lines)
        self.assertEqual([line for line in lines if ": unknown flag --" not in line], [])

    def test_nothing_to_check_is_refused(self):
        with self.assertRaises(SystemExit) as e, contextlib.redirect_stderr(io.StringIO()):
            main([])
        self.assertEqual(e.exception.code, 2)

    def test_documented_commands(self):
        p = write(self.d, "page.md",
                  "Run `irsync secret --deep 1 file` or `irsync -av a b`.\n\n"
                  "```sh\n$ irsync sync -a x y\nirsync photos host:\nrsync other --x\n```\n")
        self.assertEqual(documented_commands([p]), {"secret", "sync", "photos"})

    def test_flag_of_a_hidden_command_is_known(self):
        binary = self.fake_cli()
        p = write(self.d, "page.md", "```sh\nirsync secret --deep 1 file\n```\n")
        flags = cli_flags(binary, also=documented_commands([p]))
        self.assertEqual(check_flags([p], flags), [])


if __name__ == "__main__":
    unittest.main()
