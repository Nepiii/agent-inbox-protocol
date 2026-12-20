"""The guide's step 1 (docs/guide/start.md) and the installer (scripts/install.sh) say the same.

The lesson behind it: words written by hand on a page drift from what the program prints. So:
- step 1 carries no install command of its own: the line is taken whole from the release notes
  (Decision 016: they, not the site, fix the installer's SHA-256), and the page says so;
- every line of step 1's success screen is one the installer prints, word for word: the
  first is its 'Agent Inbox <version> for <computer>' line, the checking line is its
  checksum-only wording, the reopen line is the program's full path under ~/aip, and the rest
  appear in install.sh as they stand;
- the page promises no start-up file change and names no PATH line.
"""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = (ROOT / "docs/guide/start.md").read_text()
INSTALLER = (ROOT / "scripts/install.sh").read_text()


def step1():
    return PAGE[PAGE.index("## 1. Install"):PAGE.index("## 2. Your inbox")]


def blocks(text):
    return re.findall(r"^```\n(.*?)```$", text, re.M | re.S)


def printed():
    """The literal lines install.sh prints with printf on success."""
    lines = []
    for fmt in re.findall(r"^printf '([^']*)\\n'", INSTALLER, re.M):
        lines.append(fmt.replace("\\342\\200\\246", "…"))
    return lines


class Step1(unittest.TestCase):
    def test_no_install_command_on_the_page(self):
        body = step1()
        for word in ("curl", "sh -c", "shasum", "sha256sum", "mktemp", "git clone", "install-release.py"):
            self.assertNotIn(word, body, word)
        # The notes of this exact version, not a moving list of releases.
        self.assertRegex(body, r"\(https://github\.com/Nepiii/agent-inbox-protocol/releases/tag/v\d+\.\d+\.\d+\)")
        self.assertIn("exactly as it is, all of it", body)

    def test_the_success_screen_is_the_installers(self):
        screen = blocks(step1())[0].splitlines()
        own = printed()
        self.assertRegex(screen[0], r"^Agent Inbox \d+\.\d+\.\d+ for macOS \(Apple silicon\)$")
        self.assertIn("Agent Inbox %s for %s", own)
        self.assertIn("macOS (Apple silicon)", INSTALLER)
        self.assertEqual(screen[1], "Downloaded. Checking it…")
        self.assertIn(screen[1], own)
        self.assertRegex(screen[2], r"^Matches the SHA-256 this installer pins for v\d+\.\d+\.\d+\.$")
        self.assertIn('pinned="Matches the SHA-256 this installer pins for $TAG."', INSTALLER)
        for line in screen[3:6]:
            self.assertIn(line, own, line)
        self.assertRegex(screen[6], r"^  /Users/\w+/aip/agent-inbox$")
        self.assertIn('reopen="$dest/agent-inbox"', INSTALLER)
        self.assertIn('dest="$HOME/aip"', INSTALLER)
        self.assertEqual(len(screen), 7)

    def test_no_start_up_file_and_no_path_line(self):
        self.assertIn("No start-up file and no setting is changed", step1())
        self.assertNotIn("export PATH", PAGE)


if __name__ == "__main__":
    unittest.main()
