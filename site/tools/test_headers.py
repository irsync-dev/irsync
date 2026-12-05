import re
import unittest
from pathlib import Path

HEADERS = Path(__file__).resolve().parent.parent / "_headers"


def parse_headers(text):
    """Cloudflare `_headers`: {url pattern: {header name: value}}.

    A rule is an unindented URL pattern followed by indented `Name: value`
    lines; `#` starts a comment line.
    """
    rules = {}
    current = None
    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line[0].isspace():
            current = rules.setdefault(line.strip(), {})
            continue
        if current is None:
            raise ValueError(f"header outside a rule: {line!r}")
        name, sep, value = line.strip().partition(":")
        if not sep:
            raise ValueError(f"not a header: {line!r}")
        current[name.strip()] = value.strip()
    return rules


def pattern_matches(pattern, url):
    """Whether a `_headers` URL pattern matches an absolute URL.

    A pattern starting with `/` matches that path on every host; `*` is a
    splat and `:name` a placeholder for one host label or path segment.
    """
    if pattern.startswith("/"):
        pattern = "https://:host" + pattern
    regex = ""
    for token in re.split(r"(\*|:[A-Za-z]\w*)", pattern):
        if token == "*":
            regex += ".*"
        elif token.startswith(":") and len(token) > 1:
            regex += r"[^./]+"
        else:
            regex += re.escape(token)
    # Placeholders may stand for a whole host, dots and all.
    regex = regex.replace(r"https://[^./]+/", r"https://[^/]+/", 1)
    return re.fullmatch(regex, url) is not None


class PatternTest(unittest.TestCase):
    def test_pattern_matching(self):
        self.assertTrue(pattern_matches("/*", "https://irsync.org/"))
        self.assertTrue(pattern_matches("https://dev.irsync.org/*", "https://dev.irsync.org/book/"))
        self.assertFalse(pattern_matches("https://dev.irsync.org/*", "https://irsync.org/"))
        workers_dev = "https://:worker.:account.workers.dev/*"
        self.assertTrue(pattern_matches(workers_dev, "https://irsync-pub.example.workers.dev/"))
        self.assertTrue(pattern_matches(workers_dev, "https://0a1b2c3d-irsync-pub.example.workers.dev/book/"))
        self.assertFalse(pattern_matches(workers_dev, "https://irsync.org/"))


class HeadersTest(unittest.TestCase):
    def setUp(self):
        self.rules = parse_headers(HEADERS.read_text())

    def noindex(self, url):
        served = {}
        for pattern, headers in self.rules.items():
            if pattern_matches(pattern, url):
                served.update(headers)
        return served.get("X-Robots-Tag") == "noindex"

    def test_production_indexes_the_landing_page_and_the_main_book(self):
        for path in ["/", "/book/", "/book/introduction.html", "/install.sh", "/404.html"]:
            self.assertFalse(self.noindex("https://irsync.org" + path), path)

    def test_production_does_not_index_the_other_books(self):
        # /book/ is the one indexed copy; these are a copy of it, an old
        # channel or unreleased.
        for path in ["/stable/", "/stable/x.html", "/beta/", "/alpha/print.html",
                     "/dev/", "/dev/contributing/setup.html"]:
            self.assertTrue(self.noindex("https://irsync.org" + path), path)

    def test_staging_hosts_index_nothing(self):
        for host in ["https://dev.irsync.org", "https://irsync-pub.example.workers.dev",
                     "https://0a1b2c3d-irsync-dev.example.workers.dev"]:
            for path in ["/", "/book/", "/beta/", "/install.sh"]:
                self.assertTrue(self.noindex(host + path), host + path)

    def test_noindex_rules_are_only_these(self):
        noindex = {
            pattern
            for pattern, headers in self.rules.items()
            if headers.get("X-Robots-Tag") == "noindex"
        }
        self.assertEqual(
            noindex,
            {
                "/stable/*",
                "/beta/*",
                "/alpha/*",
                "/dev/*",
                "https://dev.irsync.org/*",
                "https://:worker.:account.workers.dev/*",
            },
        )

    def test_every_host_gets_the_safety_headers(self):
        everywhere = {}
        for pattern, headers in self.rules.items():
            if pattern_matches(pattern, "https://irsync.org/"):
                everywhere.update(headers)
        self.assertEqual(everywhere.get("X-Content-Type-Options"), "nosniff")
        self.assertEqual(everywhere.get("Referrer-Policy"), "strict-origin-when-cross-origin")

    def test_install_script_is_plain_text(self):
        for script in ("install.sh", "install.ps1"):
            served = {}
            for pattern, headers in self.rules.items():
                if pattern_matches(pattern, f"https://irsync.org/{script}"):
                    served.update(headers)
            self.assertEqual(served.get("Content-Type"), "text/plain; charset=utf-8", script)

    def test_fonts_are_cached(self):
        served = {}
        for pattern, headers in self.rules.items():
            if pattern_matches(pattern, "https://irsync.org/fonts/barlow-latin-400-normal.woff2"):
                served.update(headers)
        self.assertIn("max-age=", served.get("Cache-Control", ""))


if __name__ == "__main__":
    unittest.main()
