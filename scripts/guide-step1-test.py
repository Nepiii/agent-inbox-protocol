"""The guide's step-1 block (docs/guide/start.md), run as pasted, against stand-ins.

The page has the block twice: in step 1, and inside the operator's message. Both copies must be
the same apart from the commit's placeholder. Each case pastes the block into an interactive
shell with a fresh home folder, where `git`, the toolchain, the build and the program are
stand-ins (nothing is downloaded or built), and checks how it ends:
- an unfilled or malformed commit stops before any `git` call, even with a stale COMMIT set
  in the shell beforehand;
- a commit the project does not have, or a checkout that lands elsewhere, stops before any
  project script runs;
- the program printing its usage line and then failing, or printing another line, is not
  success;
- only a built program that answers its usage line gives `step 1: done`.
Runs under bash, and zsh too where it is installed (a Mac's default shell).
"""
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = (ROOT / "docs/guide/start.md").read_text()
GOOD = "0123456789abcdef0123456789abcdef01234567"
UNKNOWN = "fedcba9876543210fedcba9876543210fedcba98"


def blocks():
    """(step 1's copy, the message's copy): each a block that opens with '(' and 'COMMIT='."""
    found = re.findall(r"^```\n(\(\nCOMMIT=.*?\n\)\n)```$", PAGE, re.M | re.S)
    assert len(found) == 2, f"expected the block twice on the page, found {len(found)}"
    return found[0], found[1]


def with_commit(block, value):
    return re.sub(r"^COMMIT=.*$", f"COMMIT='{value}'", block, count=1, flags=re.M)


# The stand-in git: clone makes the folder with stand-in scripts; checkout knows one commit.
FAKE_GIT = r"""#!/bin/sh
echo "git $*" >> "$HOME/git-calls"
case "$1" in -c) shift 2 ;; esac
case "$1" in
  clone)
    d="$3"; mkdir -p "$d/scripts" "$d/target/release"
    printf '#!/bin/sh\nexit 0\n' > "$d/scripts/dev-toolchain.sh"
    printf '#!/bin/sh\necho build >> "$HOME/build-calls"\nexit 0\n' > "$d/scripts/cargo.sh"
    cp "$HOME/program" "$d/target/release/agent-inbox"
    chmod +x "$d/scripts/dev-toolchain.sh" "$d/scripts/cargo.sh" "$d/target/release/agent-inbox"
    ;;
  checkout)
    [ "$3" = "__GOOD__" ] || { echo "fatal: reference is not a tree: $3" >&2; exit 128; }
    echo "$3" > .head ;;
  rev-parse) if [ -e "$HOME/lands-elsewhere" ]; then echo "__UNKNOWN__"; else cat .head; fi ;;
esac
"""
PROGRAMS = {
    "ok": '#!/bin/sh\necho "Usage: agent-inbox setup"\necho "       agent-inbox init"\nexit 0\n',
    "prints-then-fails": '#!/bin/sh\necho "Usage: agent-inbox setup"\nexit 1\n',
    "other-line": '#!/bin/sh\necho "something else"\nexit 0\n',
}


def shells():
    return [sh for sh in ("bash", "zsh") if shutil.which(sh)]


def paste(shell, block, program="ok", stale=GOOD, lands_elsewhere=False):
    """Paste the block into an interactive shell in a fresh home; (what it printed, its errors,
    git calls, builds). The shell echoes the pasted text to standard error, so the block's own
    outcome lines are matched on standard output only."""
    with tempfile.TemporaryDirectory() as home:
        h = Path(home)
        (h / "bin").mkdir()
        (h / "bin/git").write_text(FAKE_GIT.replace("__GOOD__", GOOD).replace("__UNKNOWN__", UNKNOWN))
        if lands_elsewhere:
            (h / "lands-elsewhere").write_text("")
        (h / "bin/git").chmod(0o755)
        (h / "program").write_text(PROGRAMS[program])
        env = {"HOME": home, "PATH": f"{home}/bin:/usr/bin:/bin", "TERM": "dumb", "COMMIT": stale}
        # A stale COMMIT in the shell itself, too, as from an earlier paste.
        script = f"COMMIT='{stale}'\n{block}echo \"after: $?\"\nexit\n"
        args = [shell, "-i"] if shell == "bash" else [shell, "-f", "-i"]
        r = subprocess.run(args, input=script, capture_output=True, text=True, env=env, cwd=home, timeout=60)
        calls = (h / "git-calls").read_text() if (h / "git-calls").exists() else ""
        builds = (h / "build-calls").read_text() if (h / "build-calls").exists() else ""
        return r.stdout, r.stderr, calls, builds


class Step1(unittest.TestCase):
    def test_both_copies_are_the_same_but_the_commit(self):
        page, message = blocks()
        self.assertEqual(with_commit(page, GOOD), with_commit(message, GOOD))
        self.assertIn("COMMIT='<the 40-character commit>'", message)

    def test_an_unfilled_or_malformed_commit_stops_before_git(self):
        page, message = blocks()
        for shell in shells():
            for block in (page, message, with_commit(page, GOOD[:39]), with_commit(page, GOOD.upper()),
                          with_commit(page, GOOD + "0"), with_commit(page, "")):
                with self.subTest(shell=shell, commit=block.splitlines()[1]):
                    out, err, calls, builds = paste(shell, block, stale=GOOD)
                    self.assertIn("step 1: stopped: COMMIT is not a 40-character commit", out)
                    self.assertNotIn("step 1: done", out)
                    self.assertEqual(calls, "", "git must not run")

    def test_a_commit_the_project_does_not_have_stops_before_its_scripts(self):
        page, _ = blocks()
        for shell in shells():
            with self.subTest(shell=shell):
                out, err, calls, builds = paste(shell, with_commit(page, UNKNOWN))
                self.assertIn("reference is not a tree", err)
                self.assertIn("step 1: stopped (the lines above say where)", out)
                self.assertEqual(builds, "", "no project script may run")

    def test_a_checkout_that_lands_on_another_commit_stops_before_its_scripts(self):
        page, _ = blocks()
        for shell in shells():
            with self.subTest(shell=shell):
                out, err, calls, builds = paste(shell, with_commit(page, GOOD), lands_elsewhere=True)
                self.assertIn("step 1: stopped (the lines above say where)", out)
                self.assertEqual(builds, "", "no project script may run")

    def test_success_needs_the_program_to_exit_0_with_its_usage_line(self):
        page, _ = blocks()
        for shell in shells():
            for program in ("prints-then-fails", "other-line"):
                with self.subTest(shell=shell, program=program):
                    out, err, _, builds = paste(shell, with_commit(page, GOOD), program=program)
                    self.assertEqual(builds, "build\n")
                    self.assertNotIn("step 1: done", out)
                    self.assertIn("step 1: stopped (the lines above say where)", out)

    def test_a_built_program_that_answers_is_done(self):
        page, message = blocks()
        for shell in shells():
            for block in (page, message):
                with self.subTest(shell=shell):
                    out, err, calls, builds = paste(shell, with_commit(block, GOOD))
                    self.assertIn("step 1: done", out)
                    self.assertNotIn("stopped", out)
                    self.assertIn("after: 0", out)
                    self.assertIn(f"checkout --detach {GOOD}", calls)


if __name__ == "__main__":
    unittest.main()
