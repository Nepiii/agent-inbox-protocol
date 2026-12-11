"""The operator's message in the guide (docs/guide/start.md) carries step 1's own blocks.

The message is copied by the operator and pasted by the person; the lesson behind it is that a
message written by hand drifts from the page. So:
- the message's first block is step 1's clone block, the same line for line apart from the
  commit's value line, and its second block is step 1's GitHub CLI install block, the same;
- the commit's placeholder is quoted, so a message sent unfilled is still valid shell: it stops
  at `git checkout` (no such commit) instead of failing to parse and leaving the next lines to
  run on their own; this is run, in bash and zsh where installed, against a stand-in git;
- the page's own `--digest` block, which the operator puts in place of the second block for a
  person without the GitHub CLI, differs from the CLI block only by its value line and the flag.
"""
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = (ROOT / "docs/guide/start.md").read_text()


def step1():
    body = PAGE[PAGE.index("## 1. The program"):PAGE.index("## 2. The tunnel to the relay")]
    return re.findall(r"^```\n(.*?)```$", body, re.M | re.S)


def cli_block(blocks):
    return next(b for b in blocks if "install-release.py" in b and "--digest" not in b)


def message():
    m = re.search(r"^````\n(.*?)^````$", PAGE, re.M | re.S)
    assert m, "the operator's message (a ```` block) is missing"
    return re.findall(r"^```\n(.*?)```$", m.group(1), re.M | re.S)


def without_value(block, name):
    return re.sub(rf"^{name}=.*$", f"{name}=…", block, count=1, flags=re.M)


FAKE_GIT = r"""#!/bin/sh
echo "git $*" >> "$HOME/git-calls"
case "$1" in
  clone) mkdir -p "$3" ;;
  checkout) echo "error: pathspec '$3' did not match any file(s) known to git" >&2; exit 1 ;;
esac
"""


class Message(unittest.TestCase):
    def test_its_blocks_are_step_1s(self):
        page = step1()
        clone = next(b for b in page if b.startswith("C="))
        blocks = message()
        self.assertEqual(len(blocks), 2)
        self.assertEqual(without_value(blocks[0], "C"), without_value(clone, "C"))
        self.assertEqual(blocks[1], cli_block(page))

    def test_the_digest_block_is_the_cli_block_with_its_value(self):
        page = step1()
        digest = next(b for b in page if b.startswith("D="))
        self.assertEqual(digest.split("\n", 1)[1], cli_block(page).replace('"$C"\n', '"$C" --digest "$D"\n'))

    def test_its_placeholder_is_quoted(self):
        self.assertTrue(message()[0].startswith("C='<the 40-character commit>'\n"))

    def test_an_unfilled_message_stops_at_checkout(self):
        first = message()[0]
        shells = [sh for sh in ("bash", "zsh") if shutil.which(sh)]
        self.assertIn("bash", shells)
        for shell in shells:
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as home:
                h = Path(home)
                (h / "bin").mkdir()
                (h / "bin/git").write_text(FAKE_GIT)
                (h / "bin/git").chmod(0o755)
                args = [shell, "-i"] if shell == "bash" else [shell, "-f", "-i"]
                r = subprocess.run(args, input=first + 'echo "after: $?"\nexit\n', capture_output=True,
                                   text=True, timeout=60, cwd=home,
                                   env={"HOME": home, "PATH": f"{home}/bin:/usr/bin:/bin", "TERM": "dumb"})
                calls = (h / "git-calls").read_text()
                self.assertIn("checkout --quiet <the 40-character commit>", calls)
                self.assertNotIn("rev-parse", calls, "nothing after the failed checkout runs")
                self.assertIn("after: 1", r.stdout)
                self.assertNotIn("syntax error", r.stderr)


if __name__ == "__main__":
    unittest.main()
