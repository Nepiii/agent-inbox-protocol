#!/usr/bin/env python3
"""Tests of scripts/install.sh (Decision 016) with synthetic releases: no network. Each case runs
a copy of the installer with its pins filled in (as a release fills them), with fake `curl`,
`gh` and `uname` first on PATH and a private TMPDIR. Fake curl serves files from a fixture
folder and logs its arguments; the fake program in the archive stands in for
`agent-inbox self-install` and records when it runs. Every refusal must leave the destination
absent, the home folder's start-up files untouched, no staging folder behind and (before the
program's own step) the program never run. Also tested: the pasted command itself, which must
run nothing when the installer's SHA-256 differs.
Run: python3 -I scripts/install-sh-test.py
"""
import hashlib
import io
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TAG = "v9.8.7"
COMMIT = "1234567890abcdef1234567890abcdef12345678"
PLATFORMS = {"macos-arm64": ("Darwin", "arm64"), "linux-x86_64": ("Linux", "x86_64"),
             "linux-aarch64": ("Linux", "aarch64"), "linux-x86_64-musl": ("Linux", "x86_64")}
PIN = {"macos-arm64": "SHA256_MACOS_ARM64", "linux-x86_64": "SHA256_LINUX_X86_64",
       "linux-aarch64": "SHA256_LINUX_AARCH64", "linux-x86_64-musl": "SHA256_LINUX_X86_64_MUSL"}
# The stand-in for the program: `self-install --to <dir>` makes <dir> from its own staging folder
# when FAKE_SELF is ok, and otherwise refuses the way the program does (one bracketed line).
PROGRAM = """#!/bin/sh
echo "run $*" >> "$RAN"
[ "$1" = self-install ] && [ "$2" = --to ] || exit 2
case "$FAKE_SELF" in
  ok) mkdir "$3" && cp "$(dirname "$0")/agent-inbox" "$(dirname "$0")/THIRD-PARTY-NOTICES" "$3/" ;;
  bracket) echo "agent-inbox: a folder above $3 can be written by others; nothing was installed [parent-unsafe]" >&2; exit 1 ;;
  *) echo "something went wrong" >&2; exit 1 ;;
esac
"""
CASES = []
# The only system tools the installer (and the pasted command) may use: the tests' PATH holds
# links to these and to the fakes, nothing else, so a call to git, python3 or the machine's own
# gh fails. shasum is optional (Linux may lack it; a Mac has it).
TOOLS = ("sh", "mktemp", "chmod", "cut", "tar", "sort", "ls", "mkdir", "rm", "tail", "sed", "sha256sum",
         "shasum", "cp", "dirname", "cat")


def tar_bytes(entries):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.PAX_FORMAT) as t:
        for name, data, kind in entries:
            info = tarfile.TarInfo(name)
            info.mode = 0o755
            if kind == "link":
                info.type, info.linkname = tarfile.SYMTYPE, "/etc/passwd"
                t.addfile(info)
            elif kind == "dir":
                info.type = tarfile.DIRTYPE
                t.addfile(info)
            else:
                info.size = len(data)
                t.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def good_tar():
    return tar_bytes([("agent-inbox", PROGRAM.encode(), "file"), ("THIRD-PARTY-NOTICES", b"notices\n", "file")])


def write_exec(path, text):
    path.write_text(text)
    path.chmod(0o755)


def filled(pins):
    """The installer as a release would publish it: the template's pin lines replaced."""
    text = (HERE / "install.sh").read_text()
    for key, value in pins.items():
        text, n = re.subn(rf"^{key}='[^']*'$", f"{key}='{value}'", text, flags=re.M)
        assert n == 1, key
    return text


class Case:
    def __init__(self, platform="linux-x86_64", archive=None, pins=None):
        self.root = Path(tempfile.mkdtemp(prefix="aip-install-sh-"))
        CASES.append(self.root)
        self.fix, self.bin, self.home, self.tmp = (self.root / n for n in ("fixtures", "bin", "home", "tmp"))
        for d in (self.fix, self.bin, self.home, self.tmp):
            d.mkdir(mode=0o700)
        (self.home / ".zprofile").write_text("# the person's own\n")
        self.profile = (self.home / ".zprofile").read_text()
        self.platform = platform
        self.name = f"agent-inbox-{TAG}-{platform}.tar"
        data = good_tar() if archive is None else archive
        (self.fix / self.name).write_bytes(data)
        sums = {k: "0" * 64 for k in PIN.values()}
        sums[PIN[platform]] = hashlib.sha256(data).hexdigest()
        all_pins = {"TAG": TAG, "COMMIT": COMMIT, **sums, **(pins or {})}
        self.installer = self.root / "install"
        self.installer.write_text(filled(all_pins))
        self.ran, self.log, self.ghlog = self.root / "ran", self.root / "curl.log", self.root / "gh.log"
        write_exec(self.bin / "curl", "#!/bin/sh\necho \"$*\" >> \"$CURL_LOG\"\nout=\"\"; url=\"\"\n"
                   "while [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift 2;; --proto|--proto-redir) shift 2;;"
                   " -*) shift;; *) url=$1; shift;; esac; done\n"
                   "f=\"$FIX/${url##*/}\"; [ -f \"$f\" ] || exit 22; cp \"$f\" \"$out\"\n")
        write_exec(self.bin / "gh", "#!/bin/sh\necho \"$*\" >> \"$GH_LOG\"\n"
                   "case \"$1 $2\" in 'auth status') exit $GH_AUTH;; 'attestation verify') exit $GH_ATTEST;; esac\nexit 9\n")
        self.sys = self.root / "sys"
        self.sys.mkdir(mode=0o700)
        for tool in TOOLS:
            real = shutil.which(tool)
            if real is None and tool != "shasum":
                raise AssertionError(f"this machine lacks {tool}")
            if real is not None:
                (self.sys / tool).symlink_to(real)
        system, machine = PLATFORMS[platform]
        write_exec(self.bin / "uname", f"#!/bin/sh\ncase \"$1\" in -s) echo {system};; -m) echo {machine};; esac\n")

    def run(self, *args, gh=None, self_install="ok", script=None):
        """gh: None (not installed), 'out' (installed, not signed in), 'ok' or 'fail' (signed in)."""
        if gh is None:
            (self.bin / "gh").unlink(missing_ok=True)
        env = {"PATH": f"{self.bin}:{self.sys}", "HOME": str(self.home), "TMPDIR": str(self.tmp),
               "FIX": str(self.fix), "RAN": str(self.ran), "CURL_LOG": str(self.log), "GH_LOG": str(self.ghlog),
               "GH_AUTH": "1" if gh == "out" else "0", "GH_ATTEST": "0" if gh == "ok" else "1",
               "FAKE_SELF": self_install, "LC_ALL": "C.UTF-8"}
        sh = str(self.sys / "sh")
        argv = [sh, str(self.installer), *args] if script is None else [sh, "-c", script]
        return subprocess.run(argv, env=env, capture_output=True, text=True, cwd=self.root, timeout=60)

    @property
    def dest(self):
        return self.home / "aip"

    def ran_program(self):
        return self.ran.exists()


def tearDownModule():
    for root in CASES:
        shutil.rmtree(root, ignore_errors=True)


class Installs(unittest.TestCase):
    def assert_clean(self, c):
        self.assertEqual(list(c.tmp.iterdir()), [], "the staging folder was left behind")
        self.assertEqual((c.home / ".zprofile").read_text(), c.profile)
        self.assertEqual(sorted(p.name for p in c.home.iterdir() if p.name != "aip"), [".zprofile"])

    def test_without_the_github_cli(self):
        c = Case()
        r = c.run()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines(), [
            "Agent Inbox 9.8.7 for Linux (x86_64)",
            "Downloaded. Checking it…",
            f"Matches the SHA-256 this installer pins for {TAG}. (Build provenance not checked: no signed-in GitHub CLI.)",
            "Installed.",
            "Next, in this window:  agent-inbox setup",
            "Another day, in a new window, this one line opens your inbox:",
            f"  {c.dest}/agent-inbox"])
        self.assertEqual(r.stderr, "")
        self.assertEqual(sorted(p.name for p in c.dest.iterdir()), ["THIRD-PARTY-NOTICES", "agent-inbox"])
        self.assertEqual(c.ran.read_text().split(), ["run", "self-install", "--to", str(c.dest)])
        self.assert_clean(c)

    def test_curl_is_https_only_and_reads_no_config(self):
        c = Case()
        c.run()
        args = c.log.read_text().split()
        self.assertEqual(args[0], "-q")
        for flag in ("--proto =https", "--proto-redir =https", "--tlsv1.2"):
            self.assertIn(flag, " ".join(args))
        self.assertEqual(args[-1], f"https://github.com/Nepiii/agent-inbox-protocol/releases/download/{TAG}/{c.name}")

    def test_with_the_github_cli_signed_in(self):
        c = Case()
        r = c.run(gh="ok")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"Built by the project's release workflow from commit {COMMIT}, and matches the SHA-256 "
                      "this installer pins.", r.stdout.splitlines())
        verify = [line for line in c.ghlog.read_text().splitlines() if line.startswith("attestation verify")]
        self.assertEqual(len(verify), 1)
        for part in ("--repo Nepiii/agent-inbox-protocol",
                     f"--cert-identity https://github.com/Nepiii/agent-inbox-protocol/.github/workflows/release.yml@refs/tags/{TAG}",
                     f"--source-ref refs/tags/{TAG}", f"--source-digest {COMMIT}", "--deny-self-hosted-runners"):
            self.assertIn(part, verify[0])

    def test_with_the_github_cli_not_signed_in(self):
        c = Case()
        r = c.run(gh="out")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Build provenance not checked", r.stdout)
        self.assertNotIn("attestation", c.ghlog.read_text())

    def test_every_platform(self):
        for platform, label in (("macos-arm64", "macOS (Apple silicon)"), ("linux-aarch64", "Linux (aarch64)")):
            c = Case(platform)
            r = c.run()
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.splitlines()[0], f"Agent Inbox 9.8.7 for {label}")
        c = Case("linux-x86_64-musl")
        r = c.run("--musl")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"/{TAG}/agent-inbox-{TAG}-linux-x86_64-musl.tar", c.log.read_text())

    def test_a_home_with_a_space_is_quoted_on_the_reopen_line(self):
        c = Case()
        spaced = c.root / "my home"
        c.home.rename(spaced)
        c.home = spaced
        r = c.run()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines()[-1], f"  '{spaced}/aip/agent-inbox'")


class Refuses(unittest.TestCase):
    def refused(self, c, check, *args, ran=False, downloaded=True, **kw):
        r = c.run(*args, **kw)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        lines = r.stderr.splitlines()
        self.assertEqual(len(lines), 1, r.stderr)
        self.assertTrue(lines[0].startswith("agent-inbox"), lines[0])
        self.assertTrue(lines[0].endswith(f" [{check}]"), lines[0])
        self.assertIn("othing was installed", lines[0])
        self.assertNotIn("Installed.", r.stdout)
        self.assertFalse(c.dest.exists(), "something was installed")
        self.assertEqual(c.ran_program(), ran)
        self.assertEqual(c.log.exists(), downloaded)
        self.assertEqual(list(c.tmp.iterdir()), [], "the staging folder was left behind")
        self.assertEqual((c.home / ".zprofile").read_text(), c.profile)
        return lines[0]

    def test_the_template_itself(self):
        c = Case(pins={"TAG": "v0.0.0"})
        self.refused(c, "not-a-release", downloaded=False)

    def test_an_unsupported_platform(self):
        c = Case()
        write_exec(c.bin / "uname", "#!/bin/sh\ncase \"$1\" in -s) echo FreeBSD;; -m) echo amd64;; esac\n")
        self.refused(c, "platform", downloaded=False)

    def test_musl_off_x86_64(self):
        self.refused(Case("linux-aarch64"), "platform", "--musl", downloaded=False)

    def test_other_arguments(self):
        self.refused(Case(), "usage", "--to", "/tmp/x", downloaded=False)

    def test_an_existing_destination_is_left_alone(self):
        c = Case()
        c.dest.mkdir()
        (c.dest / "mine").write_text("keep")
        r = c.run()
        self.assertEqual(r.returncode, 1)
        self.assertTrue(r.stderr.rstrip("\n").endswith(" [destination-exists]"), r.stderr)
        self.assertEqual((c.dest / "mine").read_text(), "keep")
        self.assertFalse(c.log.exists())
        self.assertFalse(c.ran_program())

    def test_a_link_as_destination(self):
        c = Case()
        (c.home / "aip").symlink_to(c.root / "elsewhere")
        r = c.run()
        self.assertTrue(r.stderr.rstrip("\n").endswith(" [destination-exists]"), r.stderr)
        self.assertFalse((c.root / "elsewhere").exists())

    def test_a_failed_download(self):
        c = Case()
        (c.fix / c.name).unlink()
        self.refused(c, "download")

    def test_a_wrong_archive_digest(self):
        c = Case(pins={"SHA256_LINUX_X86_64": "ab" * 32})
        self.refused(c, "checksum", gh="ok")
        self.assertFalse(c.ghlog.exists() and "attestation" in c.ghlog.read_text())

    def test_an_attestation_that_fails_stops_with_no_fallback(self):
        c = Case()
        line = self.refused(c, "attestation", gh="fail")
        self.assertIn(COMMIT, line)

    def test_archives_with_other_members(self):
        p = PROGRAM.encode()
        for entries in ([("agent-inbox", p, "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file"), ("extra", b"x", "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file"), ("agent-inbox", b"evil", "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"/etc/passwd", "link")],
                        [("agent-inbox", p, "file"), ("../THIRD-PARTY-NOTICES", b"n", "file")],
                        [("./agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file")],
                        [("agent-inbox", b"", "dir"), ("THIRD-PARTY-NOTICES", b"n", "file")]):
            with self.subTest(entries=[e[0] + ":" + e[2] for e in entries]):
                self.refused(Case(archive=tar_bytes(entries)), "archive")

    def test_the_programs_own_refusal_is_passed_on(self):
        c = Case()
        line = self.refused(c, "parent-unsafe", self_install="bracket", ran=True)
        self.assertIn("a folder above", line)

    def test_an_unexplained_program_failure(self):
        self.refused(Case(), "self-install", self_install="other", ran=True)


class ThePastedCommand(unittest.TestCase):
    """The one line from the release notes: it must run the installer only if its SHA-256 matches."""

    def command(self, c, digest, tool):
        return (f'd=$(mktemp -d) && curl -q --proto =https --proto-redir =https -fsSL '
                f'https://agentinboxprotocol.com/install-{TAG} -o "$d/i" && echo "{digest}  $d/i" | {tool} -c - '
                f'&& sh "$d/i" && export PATH="$HOME/aip:$PATH" && echo "PATH=$PATH"')

    def tools(self):
        found = [t for t in ("sha256sum", "shasum -a 256") if shutil.which(t.split()[0])]
        self.assertTrue(found)
        return found

    def test_a_matching_installer_runs(self):
        for tool in self.tools():
            with self.subTest(tool=tool):
                c = Case()
                shutil.copy(c.installer, c.fix / f"install-{TAG}")
                digest = hashlib.sha256(c.installer.read_bytes()).hexdigest()
                r = c.run(script=self.command(c, digest, tool))
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("Installed.", r.stdout)
                self.assertIn(f"PATH={c.home}/aip:", r.stdout)

    def test_a_different_installer_never_runs(self):
        for tool in self.tools():
            with self.subTest(tool=tool):
                c = Case()
                (c.fix / f"install-{TAG}").write_text("#!/bin/sh\necho ran > \"$RAN\"\n")
                digest = hashlib.sha256(c.installer.read_bytes()).hexdigest()
                r = c.run(script=self.command(c, digest, tool))
                self.assertNotEqual(r.returncode, 0)
                self.assertFalse(c.ran_program())
                self.assertFalse(c.dest.exists())
                self.assertNotIn("PATH=", r.stdout)


if __name__ == "__main__":
    unittest.main()
