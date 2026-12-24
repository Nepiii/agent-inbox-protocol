"""The guide's step 1 (docs/guide/start.md) says what the installer says, and the install page's
short way (docs/install.md) installs only what it pins.

Step 1 is the one-command installer's (scripts/install.sh, Decision 016). Words written by hand
on a page drift from what the program prints, so:
- step 1 carries no install command of its own: the line is taken whole from the install
  page on GitHub (not from the site, which serves the installer), and the page says so;
- every line of its success screen is one the installer prints, word for word;
- the page says when to go on (Installed. and the path), and otherwise to run nothing: an
  interrupted install prints no error of its own;
- the page promises no start-up file change and names no PATH line.
The short way is the install page's own, for the release the site names as current:
- each block pins its own file of that release by the SHA-256 written on the page (never one
  downloaded with the file), checks it before it unpacks, and prints the program's path last;
  run here on synthetic files, it installs only that file, and nothing at all when a step fails;
- the pages name one current release.
"""
import hashlib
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


def short_way():
    return INSTALL[INSTALL.index("## The short way, for the step-by-step guide"):INSTALL.index("## 1. Download")]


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
        for line in screen[3:6]:
            self.assertIn(line, own, line)
        self.assertRegex(screen[6], r"^  /Users/\w+/aip/agent-inbox$")
        self.assertIn('reopen="$dest/agent-inbox"', INSTALLER)
        self.assertIn('dest="$HOME/aip"', INSTALLER)
        self.assertEqual(len(screen), 7)

    def test_the_reader_goes_on_only_after_the_whole_success_screen(self):
        body = " ".join(step1().split())
        self.assertIn("Continue only if you see `Installed.` and, as the last line, the full path to your program, "
                      "with no error.** Otherwise stop, and run nothing from this attempt.", body)
        self.assertNotIn("Nothing else to install", PAGE)

    def test_each_block_pins_its_own_file_and_checks_it_before_it_unpacks(self):
        mac, linux = blocks(short_way())
        self.assertIn(f"NAME=agent-inbox-{CURRENT}-macos-arm64.tar &&\nSUM=", mac)
        self.assertIn(f'NAME="agent-inbox-{CURRENT}-linux-$(uname -m).tar" &&', linux)
        pins = re.findall(r"SUM=([0-9a-f]{64}) &&", mac) + re.findall(r"  (?:x86_64|aarch64)\) SUM=([0-9a-f]{64}) ;;", linux)
        self.assertEqual(len(pins), 3, "a platform without its pinned SHA-256")
        self.assertEqual(len(set(pins)), 3, "two platforms with one SHA-256")
        for block, check in ((mac, "shasum -a 256 --check"), (linux, "sha256sum --check")):
            order = [block.index(x) for x in ('[ ! -e "$HOME/aip" ]', "curl -q --proto '=https' --proto-redir '=https' -fsSL", check, "mkdir -m 700 aip", "tar -xf",
                                              "--help", 'mv -n aip "$HOME/"; [ ! -e aip ] ||', "export PATH=", "printf '%s\\n' \"$HOME/aip")]
            self.assertEqual(order, sorted(order))
        self.assertNotIn("SHA256SUMS", short_way())
        self.assertNotIn("--ignore-missing", short_way())
        self.assertIn("does **not** check the build\nprovenance attestation", short_way().replace("\n  ", "\n"))
        self.assertNotRegex(short_way(), r"rm -r (~|\"?\$HOME)", "the page never tells anyone to delete ~/aip")

    def run_block(self, block, system, machine, pin=None, serve=True, program="#!/bin/sh\nexit 0\n", before=None, during=":", mv=None):
        """The page's own block, in a synthetic home, with a synthetic release and a curl that
        serves it from a folder. Returns the lines printed, and the home."""
        home = Path(tempfile.mkdtemp(prefix="aip-step1-"))
        self.addCleanup(shutil.rmtree, home)
        tools, release = home / "tools", home / "release"
        for d in (tools, release):
            d.mkdir()
        name = f"agent-inbox-{CURRENT}-{'macos-arm64' if system == 'Darwin' else 'linux-' + machine}.tar"
        for f, text in (("agent-inbox", program), ("THIRD-PARTY-NOTICES", "synthetic\n")):
            (release / f).write_text(text)
            (release / f).chmod(0o755)
        subprocess.run(["tar", "-cf", name, "agent-inbox", "THIRD-PARTY-NOTICES"], cwd=release, check=True)
        digest = hashlib.sha256((release / name).read_bytes()).hexdigest()
        (tools / "uname").write_text(f"#!/bin/sh\necho {machine}\n")
        (tools / "curl").write_text(f'#!/bin/sh\ntouch "{home}/asked"\n{during}\n'
                                    'for a; do last=$a; done\nwhile [ "$1" != -o ]; do shift; done\n'
                                    f'[ -f "{release}/${{last##*/}}" ] || exit 22\ncp "{release}/${{last##*/}}" "$2"\n')
        (tools / "shasum").write_text('#!/bin/sh\nshift 2\nexec sha256sum "$@"\n')
        if mv:
            (tools / "mv").write_text(mv)
        for t in tools.iterdir():
            t.chmod(0o755)
        if not serve:
            (release / name).unlink()
        if before:
            before(home)
        # Each platform's own pin is replaced by the synthetic file's, never another's.
        want = pin or digest
        block = re.sub(r"(?m)^SUM=[0-9a-f]{64}", f"SUM={want}", block) if system == "Darwin" else re.sub(
            rf"(?m)^  {machine}\) SUM=[0-9a-f]{{64}}", f"  {machine}) SUM={want}", block)
        out = subprocess.run(["bash"], input=block, text=True, capture_output=True, cwd=home, timeout=30,
                             env={"HOME": str(home), "PATH": f"{tools}:/usr/bin:/bin"}).stdout
        return out.replace(str(home), "/Users/sam").splitlines(), home, name

    def no_leftovers(self, home):
        self.assertEqual([x.name for x in home.iterdir() if x.name.startswith(".aip-install")], [], "the temporary folder stayed")

    def test_a_folder_made_meanwhile_is_left_as_it_is(self):
        out, home, _ = self.run_block(blocks(short_way())[1], "Linux", "aarch64",
                                      during='mkdir "$HOME/aip" && echo mine > "$HOME/aip/mine"')
        self.assertEqual(out[-1], "Not put in place: /Users/sam/aip")
        self.assertEqual([x.name for x in (home / "aip").iterdir()], ["mine"])
        self.no_leftovers(home)

    def test_an_empty_folder_made_meanwhile_is_left_as_it_is(self):
        for system, machine, n in self.CASES:
            with self.subTest(machine):
                out, home, _ = self.run_block(blocks(short_way())[n], system, machine,
                                              during='mkdir -m 751 "$HOME/aip" && ls -di "$HOME/aip" > "$HOME/before"')
                self.assertEqual(out[-1], "Not put in place: /Users/sam/aip")
                self.assertEqual(int((home / "before").read_text().split()[0]), (home / "aip").stat().st_ino)
                self.assertEqual((home / "aip").stat().st_mode & 0o777, 0o751)
                self.assertEqual(list((home / "aip").iterdir()), [])
                self.no_leftovers(home)

    def test_a_link_to_nowhere_is_left_as_it_is(self):
        for label, how in {"before": {"before": lambda home: (home / "aip").symlink_to(home / "gone")},
                           "meanwhile": {"during": 'ln -s "$HOME/gone" "$HOME/aip"'}}.items():
            with self.subTest(label):
                out, home, _ = self.run_block(blocks(short_way())[1], "Linux", "aarch64", **how)
                self.assertEqual(out[-1], ("File exists" if label == "before" else "Not put in place") + ": /Users/sam/aip")
                self.assertTrue((home / "aip").is_symlink())
                self.assertFalse((home / "gone").exists())
                self.no_leftovers(home)

    CASES = (("Darwin", "arm64", 0), ("Linux", "x86_64", 1), ("Linux", "aarch64", 1))

    def test_the_blocks_install_the_file_they_pin(self):
        for system, machine, n in self.CASES:
            with self.subTest(machine):
                out, home, name = self.run_block(blocks(short_way())[n], system, machine)
                self.assertEqual(out, [f"{name}: OK", "/Users/sam/aip/agent-inbox"])
                self.assertEqual(sorted(x.name for x in (home / "aip").iterdir()), ["THIRD-PARTY-NOTICES", "agent-inbox"])
                self.assertEqual((home / "aip").stat().st_mode & 0o777, 0o700)
                self.no_leftovers(home)

    def test_nothing_is_installed_when_a_step_fails(self):
        for system, machine, n in self.CASES:
            for label, how in {"another file's SHA-256": {"pin": "0" * 64}, "no such file": {"serve": False},
                               "the program does not run": {"program": "#!/bin/sh\nexit 1\n"},
                               "the last step, putting it in place": {"mv": "#!/bin/sh\nexit 1\n"},
                               "the last step skipped, though it says it worked": {"mv": "#!/bin/sh\nexit 0\n"}}.items():
                with self.subTest(machine=machine, case=label):
                    out, home, _ = self.run_block(blocks(short_way())[n], system, machine, **how)
                    self.assertFalse((home / "aip").exists())
                    self.assertNotIn("/Users/sam/aip/agent-inbox", out)
                    self.no_leftovers(home)

    def test_the_page_s_own_pins_refuse_a_file_they_do_not_name(self):
        for system, machine, n in self.CASES:
            block = blocks(short_way())[n]
            own = re.search(r"SUM=([0-9a-f]{64})" if system == "Darwin" else rf"{machine}\) SUM=([0-9a-f]{{64}})", block).group(1)
            out, home, name = self.run_block(block, system, machine, pin=own)
            self.assertIn(f"{name}: FAILED", out)
            self.assertFalse((home / "aip").exists())

    def test_an_existing_folder_is_left_as_it_is(self):
        def keep(home):
            (home / "aip").mkdir()
            (home / "aip/mine").write_text("mine")
        out, home, _ = self.run_block(blocks(short_way())[1], "Linux", "aarch64", before=keep)
        self.assertEqual(out, ["File exists: /Users/sam/aip"])
        self.assertEqual([x.name for x in (home / "aip").iterdir()], ["mine"])
        self.assertFalse((home / "asked").exists(), "it downloaded before it looked")
        self.no_leftovers(home)

    def test_another_computer_gets_nothing(self):
        out, home, _ = self.run_block(blocks(short_way())[1], "Linux", "riscv64")
        self.assertFalse((home / "aip").exists())

    def test_one_current_release(self):
        for path in ("README.md", "SECURITY.md", "docs/guide/README.md", "docs/guide/limits.md"):
            self.assertIn(f"/releases/tag/{CURRENT})", (ROOT / path).read_text(), path)
        for path in ("site/src/lib/site.ts", "site/src/lib/docs-map.ts", "site/src/pages/index.astro"):
            self.assertEqual(set(re.findall(r"v\d+\.\d+\.\d+", (ROOT / path).read_text())), {CURRENT}, path)

    def test_no_start_up_file_and_no_path_line(self):
        self.assertIn("No start-up file and no setting is changed", step1())
        self.assertNotIn("export PATH", PAGE)


if __name__ == "__main__":
    unittest.main()
