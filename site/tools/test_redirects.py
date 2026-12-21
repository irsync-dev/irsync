import re
import unittest
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent


class RedirectsTest(unittest.TestCase):
    """site/_redirects, the addresses Cloudflare sends elsewhere (ADR-0049)."""

    def test_chat_goes_to_the_discord_invite_and_nothing_else_redirects(self):
        lines = (SITE / "_redirects").read_text(encoding="utf-8").splitlines()
        rules = [line.split() for line in lines if line.strip() and not line.startswith("#")]
        self.assertEqual(len(rules), 1, rules)
        source, target, status = rules[0]
        self.assertEqual(source, "/chat")
        self.assertRegex(target, r"\Ahttps://discord\.gg/\w+\Z")
        # Temporary: browsers remember a 301, and the invite may be replaced.
        self.assertEqual(status, "302")

    def test_the_build_ships_it(self):
        build = (SITE / "build.py").read_text(encoding="utf-8")
        copied = re.search(r'for name in \(("robots\.txt".*?)\):', build, re.S).group(1)
        self.assertIn('"_redirects"', copied)


if __name__ == "__main__":
    unittest.main()
