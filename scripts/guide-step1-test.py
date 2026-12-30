"""The guide's step 1 (docs/guide/start.md) says what the installer says, and the install page's
lines (docs/install.md) run only the installer they pin.

Step 1 is the one-command installer's (scripts/install.sh, Decision 016). Words written by hand
on a page drift from what the program prints, so:
- step 1 carries no install command of its own: the line is taken whole from the install
  page on GitHub (not from the site, which serves the installer), and the page says so;
- every line of its success screen is one the installer prints, or the program it installed and
  starts (first_start_lines, src/cli.rs), word for word; step 2's screen goes on where it stops;
- the page says when to go on (Installed., the path, and the inbox's beginning), and otherwise
  to run nothing: an interrupted install prints no error of its own;
- the page promises no start-up file change and names no PATH line.
The install page has a section for each version, "v<version>: install in one line":
- each line is the composer's (scripts/install-compose.py), for the installer this repository serves
  for that version (site/public/install-v<version>.txt), by that file's SHA-256, and says which
  version and computer it is for;
- run here on synthetic installers, a line runs only the installer it names;
- the page's upgrade steps are those of the release's notes;
- the pages name one current release.
What the installer itself does is tested in install-sh-test.py.
"""
import hashlib
import importlib.util
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = (ROOT / "docs/guide/start.md").read_text()
INSTALL = (ROOT / "docs/install.md").read_text()
INSTALLER = (ROOT / "scripts/install.sh").read_text()
CLI = (ROOT / "src/cli.rs").read_text()
CURRENT = re.search(r"\*\*The current release is \[(v\d+\.\d+\.\d+)\]\(\S+/releases/tag/\1\)\*\*", INSTALL).group(1)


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


def composer():
    spec = importlib.util.spec_from_file_location("install_compose", ROOT / "scripts/install-compose.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


COMPOSER = composer()
LABELS = {"Mac": "on a Mac with Apple silicon", "Linux": "on Linux (x86_64 or 64-bit Arm)"}


def versions():
    """Each version's section of the install page, by its tag."""
    parts = re.split(r"(?m)^## ", INSTALL)[1:]
    return {m.group(1): part for part in parts if (m := re.match(r"(v\d+\.\d+\.\d+): install in one line\n", part))
            and f"Do not install {m.group(1)}." not in part}


def retired():
    """The sections kept for their address only: nothing in them can be run."""
    parts = re.split(r"(?m)^## ", INSTALL)[1:]
    return {m.group(1): part for part in parts if (m := re.match(r"(v\d+\.\d+\.\d+): install in one line\n", part))
            and f"Do not install {m.group(1)}." in part}


def served(tag):
    return ROOT / f"site/public/install-{tag}.txt"


def first_start(ending):
    """The lines first_start_lines prints for one of its endings, with the page's own path."""
    body = CLI[CLI.index("pub fn first_start_lines("):]
    text = re.search(rf'FirstStart::{ending} => format!\(\s*"([^"]*)"', body[:body.index("\n}\n")]).group(1)
    return text.replace("\\n", "\n").replace("{program}", "/Users/sam/aip/agent-inbox").splitlines()


def step2():
    return PAGE[PAGE.index("## 2. Your inbox"):PAGE.index("### A second inbox")]


class Step1(unittest.TestCase):
    def test_no_install_command_on_the_page(self):
        body = step1()
        for word in ("curl", "sh -c", "shasum", "sha256sum", "mktemp", "git clone", "install-release.py"):
            self.assertNotIn(word, body, word)
        # Decision 016: the line's SHA-256 never comes from the site that serves the installer, so
        # the link is GitHub's in full; a relative one opens the site's copy.
        self.assertIn("(https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md)", body)
        self.assertNotIn("../install.md", body)
        # Which version, and when to wait, come before anything is copied or run.
        version = re.search(r"take only the line labelled v\d+\.\d+\.\d+\.", body)
        self.assertIsNotNone(version)
        self.assertLess(version.start(), body.index("Copy the line"))
        self.assertLess(body.index("do not use another version's line"), body.index("Copy the line"))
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
        # The rest is the program's: step 1 up to its empty line, step 2 from there.
        said = first_start("Setup")
        gap = said.index("")
        self.assertEqual(screen[3:], said[:gap])
        self.assertIn("  /Users/sam/aip/agent-inbox", screen)
        first = blocks(step2())[0].splitlines()
        self.assertEqual(first[:len(said) - gap - 1], said[gap + 1:])
        using = (ROOT / "src/share/using.rs").read_text()
        asked = re.search(r'pub const ASK_FIRST: &str =\s*"([^"]*)"', using).group(1).replace("\\n", "\n").splitlines()
        self.assertEqual(len(asked), 2)
        second = blocks(PAGE[PAGE.index("### A second inbox"):])[1].splitlines()
        for screen in (first[len(said) - gap - 1:], second):
            self.assertEqual(screen[:2], asked)
            self.assertTrue(screen[2].startswith("Where should your inbox keep its files?"))
        self.assertRegex(INSTALLER, r'(?m)^"\$dest/agent-inbox" first-start$')
        self.assertIn('dest="$HOME/aip"', INSTALLER)

    def test_the_two_other_endings_are_the_programs(self):
        body = step1()
        self.assertIn("`Installed. Nothing was started.`", body)
        self.assertEqual(first_start("AlreadyThere")[0], "Installed. Nothing was started.")
        self.assertIn("`Installed, but not started.`", body)
        self.assertIn("printf 'Installed, but not started.\\n", INSTALLER)

    def test_no_command_by_the_short_name(self):
        # The install starts the inbox itself and changes no PATH line: a command on the page
        # is the full path.
        for block in blocks(PAGE):
            for line in block.splitlines():
                self.assertNotRegex(line, r"^agent-inbox(?! stopped\.$)")

    def test_the_reader_goes_on_only_after_the_whole_success_screen(self):
        body = " ".join(step1().split())
        self.assertIn("Continue only if you see `Installed.`, the full path to your program and `Now let's make your "
                      "inbox.`, with no error above them.**", body)
        self.assertIn("**Anything else: stop, and run nothing from this attempt.**", body)
        self.assertNotIn("Nothing else to install", PAGE)

    def test_each_version_has_the_composers_lines_for_the_installer_served(self):
        self.assertIn(CURRENT, versions())
        files, lined = {f.name for f in (ROOT / "site/public").glob("install-*")}, {f"install-{tag}.txt" for tag in versions()}
        self.assertNotIn(CURRENT, retired())
        for tag, part in retired().items():
            self.assertNotRegex(part, r"```|curl|[0-9a-f]{64}", tag)
            self.assertIn("(#how-to-upgrade-from-01x)", part)
            self.assertFalse(served(tag).exists(), tag)
        self.assertEqual(lined - files, set(), "an install line whose installer is not served")
        # A release's installer is served and checked first, and gets its lines after that
        # (docs/release-procedure.md): one may wait for them, newer than the current release.
        number = lambda name: [int(n) for n in re.fullmatch(r"install-v(\d+)\.(\d+)\.(\d+)\.txt", name).groups()]
        waiting = sorted(files - lined)
        self.assertLessEqual(len(waiting), 1, waiting)
        for name in waiting:
            self.assertGreater(number(name), number(f"install-{CURRENT}.txt"))
        for tag, section in versions().items():
            with self.subTest(tag):
                sha = hashlib.sha256(served(tag).read_bytes()).hexdigest()
                lines = {n: COMPOSER.COMMAND.format(tag=tag, sha=sha, tool=tool) for n, tool in COMPOSER.TOOLS.items()}
                self.assertEqual(blocks(section), [line + "\n" for line in lines.values()])
                for n, line in lines.items():
                    self.assertIn(f"**{tag}, {LABELS[n]}:**\n\n```\n{line}\n```\n", section)
        self.assertEqual(len(re.findall(r"/install-v\d", INSTALL)), 2 * len(versions()), "an install line outside its version's section")

    def test_the_page_sends_the_reader_to_github_for_the_line(self):
        for tag, section in versions().items():
            anchor = f"{tag}: install in one line".replace(".", "").replace(":", "").replace(" ", "-")
            self.assertIn(f"/blob/main/docs/install.md#{anchor})**", section)
            self.assertIn("not to copy from", section)

    def run_line(self, line, installer, pinned):
        """The page's own line, in a synthetic home, with a curl that prints `installer`."""
        home = Path(tempfile.mkdtemp(prefix="aip-step1-"))
        self.addCleanup(shutil.rmtree, home)
        tools = home / "tools"
        tools.mkdir()
        (home / "installer").write_text(installer)
        (tools / "curl").write_text(f'#!/bin/sh\ncat "{home}/installer"\n')
        (tools / "shasum").write_text('#!/bin/sh\nshift 2\nexec sha256sum "$@"\n')
        for t in tools.iterdir():
            t.chmod(0o755)
        line, n = re.subn(r"= [0-9a-f]{64} \]", f"= {hashlib.sha256(pinned.encode()).hexdigest()} ]", line)
        self.assertEqual(n, 1)
        ran = subprocess.run(["bash"], input=line + 'echo "path: $PATH"\n', text=True, capture_output=True, cwd=home, timeout=30,
                             env={"HOME": str(home), "PATH": f"{tools}:/usr/bin:/bin"})
        return (home / "ran").exists(), f"path: {home}/aip:" in ran.stdout, ran.stderr

    def test_a_line_runs_only_the_installer_it_names(self):
        good, bad = 'touch "$HOME/ran"\n', 'touch "$HOME/ran" # changed\n'
        for tag, section in versions().items():
            for line in blocks(section):
                with self.subTest(tag=tag, line=line[-40:]):
                    self.assertEqual(self.run_line(line, good, good), (True, True, ""))
                    for wrong in (bad, ""):
                        ran, path, err = self.run_line(line, wrong, good)
                        self.assertEqual((ran, path), (False, False))
                        self.assertIn("Nothing was run. [installer]", err)
                    stops = good + "exit 1\n"
                    self.assertEqual(self.run_line(line, stops, stops)[:2], (True, False), "PATH changed after a stop")

    def test_the_upgrade_steps_are_the_notes(self):
        notes = (ROOT / f"docs/releases/{CURRENT}.md").read_text()
        def code(text, start, end):
            part = text[text.index(start):]
            return re.findall(r"(?ms)^   ```\n(.*?)^   ```$", part[:part.index(end)])
        own = code(INSTALL, "## How to upgrade from 0.1.x", "## 1. Download")
        self.assertEqual(own, code(notes, "**How to upgrade**", "**For relay operators.**"))
        self.assertTrue(own)
        said = notes[notes.index("**How to upgrade**"):notes.index("**For relay operators.**")].split("\n", 1)[1].strip()
        self.assertIn("**After opening your inbox**", said)
        self.assertEqual(INSTALL.count(said), 1, "the upgrade steps are not the notes', word for word")

    def test_the_stops_named_are_printed_and_the_serious_ones_stay_private(self):
        program = (ROOT / "src/selfinstall.rs").read_text()
        table = program[:program.index("pub const MEMBERS")]
        printed_words = set(re.findall(r"\bstop ([a-z-]+) ", INSTALLER)) | set(re.findall(r'^ +\(?"([a-z]+(?:-[a-z]+)+)",', table, re.M)) | {"installer"}
        serious = {"checksum", "attestation", "member-digest", "identity-changed"}
        self.assertLessEqual(serious, printed_words)
        for section in versions().values():
            self.assertLessEqual(set(re.findall(r"`\[([a-z-]+)\]`", section)), printed_words)
            items = [" ".join(x.split()) for x in re.findall(r"(?ms)^- (`\[.*?|Any other word.*?)(?=^- |\n\n)", section)]
            for word in serious:
                (item,) = [x for x in items if f"`[{word}]`" in x]
                self.assertIn("Tell us privately", item, word)
            (public,) = [x for x in items if "open an issue on GitHub" in x]
            self.assertEqual(set(re.findall(r"`\[([a-z-]+)\]`", public)), {"platform", "root", "home", "no-hash-tool", "parent-unsafe"})

    def test_one_current_release(self):
        for path in ("README.md", "SECURITY.md", "docs/guide/README.md", "docs/guide/limits.md"):
            self.assertIn(f"/releases/tag/{CURRENT})", (ROOT / path).read_text(), path)
        for path in ("site/src/lib/site.ts", "site/src/lib/docs-map.ts", "site/src/pages/index.astro"):
            self.assertEqual(set(re.findall(r"v\d+\.\d+\.\d+", (ROOT / path).read_text())), {CURRENT}, path)

    def test_no_page_says_that_nothing_is_released(self):
        pages = [ROOT / "README.md", ROOT / "SECURITY.md", ROOT / "docs/install.md", *(ROOT / "docs/guide").glob("*.md"),
                 *(ROOT / "site/src").rglob("*.ts"), *(ROOT / "site/src").rglob("*.astro")]
        self.assertGreater(len(pages), 20)
        for page in pages:
            text = " ".join(page.read_text().split())
            self.assertNotRegex(text, r"Not released yet|(?i:no release has been|nothing has been released)", page)

    def test_no_start_up_file_and_no_path_line(self):
        self.assertIn("No start-up file and no setting is changed", step1())
        self.assertNotIn("export PATH", PAGE)


if __name__ == "__main__":
    unittest.main()
