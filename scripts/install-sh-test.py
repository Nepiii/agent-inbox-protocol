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
# when FAKE_SELF is ok, and otherwise refuses the way the program does (one bracketed line);
# with `noexec`, what it installs cannot be run. `first-start` says by which path it was run and
# whether a staging folder is still there, and ends with FAKE_FIRST.
PROGRAM = """#!/bin/sh
echo "run $*" >> "$RAN"
if [ "$1" = first-start ]; then
  [ $# -eq 1 ] || exit 2
  for left in "$HOME"/.aip-install.*; do [ ! -e "$left" ] || echo "STAGING LEFT: $left"; done
  echo "first-start by $0"
  exit "${FAKE_FIRST:-0}"
fi
[ "$1" = self-install ] && [ "$2" = --to ] || exit 2
case "$FAKE_SELF" in
  ok) mkdir "$3" && cp "$(dirname "$0")/agent-inbox" "$(dirname "$0")/THIRD-PARTY-NOTICES" "$3/" ;;
  noexec) mkdir "$3" && cp "$(dirname "$0")/agent-inbox" "$3/" && chmod 600 "$3/agent-inbox" ;;
  bracket) echo "agent-inbox: a folder above $3 can be written by others; nothing was installed [parent-unsafe]" >&2; exit 1 ;;
  *) echo "something went wrong" >&2; exit 1 ;;
esac
"""
CASES = []
# The only system tools the installer (and the pasted command) may use: the tests' PATH holds
# links to these and to the fakes, nothing else, so a call to git, python3 or the machine's own
# gh fails. shasum is optional (Linux may lack it; a Mac has it).
TOOLS = ("sh", "id", "tr", "mktemp", "chmod", "cut", "tar", "sort", "ls", "mkdir", "rm", "tail", "sed", "sha256sum",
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
            elif kind == "hardlink":
                info.type, info.linkname = tarfile.LNKTYPE, "agent-inbox"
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


PROGRAM_SHA = hashlib.sha256(PROGRAM.encode()).hexdigest()
NOTICES_SHA = hashlib.sha256(b"notices\n").hexdigest()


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
        sums = {k + suffix: "0" * 64 for k in PIN.values() for suffix in ("", "_PROGRAM", "_NOTICES")}
        sums[PIN[platform]] = hashlib.sha256(data).hexdigest()
        sums[PIN[platform] + "_PROGRAM"] = PROGRAM_SHA
        sums[PIN[platform] + "_NOTICES"] = NOTICES_SHA
        all_pins = {"TAG": TAG, "COMMIT": COMMIT, **sums, **(pins or {})}
        self.installer = self.root / "install"
        self.installer.write_text(filled(all_pins))
        self.ran, self.log, self.ghlog = self.root / "ran", self.root / "curl.log", self.root / "gh.log"
        write_exec(self.bin / "curl", "#!/bin/sh\necho \"$*\" >> \"$CURL_LOG\"\nout=\"\"; url=\"\"\n"
                   "while [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift 2;; --proto|--proto-redir) shift 2;;"
                   " -*) shift;; *) url=$1; shift;; esac; done\n"
                   "f=\"$FIX/${url##*/}\"; [ -f \"$f\" ] || exit 22\n"
                   "if [ -n \"$out\" ]; then cp \"$f\" \"$out\"; else cat \"$f\"; fi\n")
        # A github.com credential only when GH_COM is 1 (other hosts' credentials do not count).
        write_exec(self.bin / "gh", "#!/bin/sh\necho \"$*\" >> \"$GH_LOG\"\n"
                   "case \"$*\" in --version) echo \"gh version $GH_VER (2026-01-01)\"; exit 0;;"
                   " 'auth token --hostname github.com') [ \"${GH_PROBE:-$GH_COM}\" = 1 ] || exit 1; echo SYNTHETIC-TOKEN; exit 0;;"
                   " 'auth status --hostname github.com') [ \"$GH_COM\" = 1 ] || exit 1; exit 0;;"
                   " 'attestation verify '*) exit $GH_ATTEST;; esac\nexit 9\n")
        self.sys = self.root / "sys"
        self.sys.mkdir(mode=0o700)
        for tool in TOOLS:
            real = shutil.which(tool)
            if real is None and tool != "shasum":
                raise AssertionError(f"this machine lacks {tool}")
            if real is not None:
                (self.sys / tool).symlink_to(real)
        # chmod -N exists only on macOS: the fake accepts it (and logs it), the rest is the real chmod.
        write_exec(self.bin / "chmod", "#!/bin/sh\nif [ \"$1\" = -N ]; then echo \"$2\" >> \"%s\"; exit 0; fi\n"
                   "exec %s \"$@\"\n" % (self.root / "acl.log", shutil.which("chmod")))
        system, machine = PLATFORMS[platform]
        write_exec(self.bin / "uname", f"#!/bin/sh\ncase \"$1\" in -s) echo {system};; -m) echo {machine};; esac\n")

    def run(self, *args, gh=None, self_install="ok", script=None, env_extra=None, gh_version="2.60.0"):
        """gh: None (not installed), 'other' (signed in to another host only), or, signed in to
        github.com, 'ok' (the attestation verifies) or 'fail' (it does not, or cannot complete)."""
        if gh is None:
            (self.bin / "gh").unlink(missing_ok=True)
        env = {"PATH": f"{self.bin}:{self.sys}", "HOME": str(self.home), "TMPDIR": str(self.tmp),
               "FIX": str(self.fix), "RAN": str(self.ran), "CURL_LOG": str(self.log), "GH_LOG": str(self.ghlog),
               "GH_COM": "1" if gh in ("ok", "fail") else "0", "GH_VER": gh_version, "GH_ATTEST": "0" if gh == "ok" else "1",
               "FAKE_SELF": self_install, "LC_ALL": "C.UTF-8", **(env_extra or {})}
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
        self.assertEqual(list(c.tmp.iterdir()), [], "something was put in TMPDIR")
        self.assertEqual((c.home / ".zprofile").read_text(), c.profile)
        self.assertEqual(sorted(p.name for p in c.home.iterdir() if p.name != "aip"), [".zprofile"],
                         "the staging folder was left behind")

    def test_without_the_github_cli(self):
        c = Case()
        r = c.run()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines(), [
            "Agent Inbox 9.8.7 for Linux (x86_64)",
            "Downloaded. Checking it…",
            f"Matches the SHA-256 this installer pins for {TAG}.",
            f"first-start by {c.dest}/agent-inbox"])
        self.assertEqual(r.stderr, "")
        self.assertEqual(sorted(p.name for p in c.dest.iterdir()), ["THIRD-PARTY-NOTICES", "agent-inbox"])
        self.assertEqual(c.ran.read_text().split(), ["run", "self-install", "--to", str(c.dest),
                                                     "--program-sha256", PROGRAM_SHA, "--notices-sha256", NOTICES_SHA,
                                                     "run", "first-start"])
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
        calls = c.ghlog.read_text().splitlines()
        self.assertEqual(calls[:2], ["--version", "auth token --hostname github.com"])
        verify = [line for line in calls if line.startswith("attestation verify")]
        self.assertEqual(len(verify), 1)
        self.assertNotIn("SYNTHETIC-TOKEN", r.stdout + r.stderr)
        for part in ("--hostname github.com", "--repo Nepiii/agent-inbox-protocol",
                     f"--cert-identity https://github.com/Nepiii/agent-inbox-protocol/.github/workflows/release.yml@refs/tags/{TAG}",
                     f"--source-ref refs/tags/{TAG}", f"--source-digest {COMMIT}", "--deny-self-hosted-runners"):
            self.assertIn(part, verify[0])

    def test_with_the_github_cli_signed_in_to_another_host_only(self):
        c = Case()
        r = c.run(gh="other")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"Matches the SHA-256 this installer pins for {TAG}.", r.stdout.splitlines())
        self.assertNotIn("Built by", r.stdout)
        self.assertEqual(c.ghlog.read_text().splitlines(), ["--version", "auth token --hostname github.com"])

    def test_an_older_github_cli_without_a_github_com_sign_in(self):
        for version, why in (("2.48.9", "is older than 2.49"), ("1.14.0", "is older than 2.49"),
                             ("dev", "could not be confirmed as 2.49 or later")):
            with self.subTest(version=version):
                c = Case()
                r = c.run(gh="other", gh_version=version)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn(f"(Build provenance not checked: this GitHub CLI's version {why}, which the check "
                              "needs.)", r.stdout)
                self.assertNotIn("attestation", c.ghlog.read_text())

    def test_tars_ambient_options_are_ignored(self):
        c = Case()
        r = c.run(env_extra={"TAR_OPTIONS": "--exclude=agent-inbox", "TAPE": "/nonexistent"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("first-start by", r.stdout)

    def test_every_platform(self):
        for platform, label in (("macos-arm64", "macOS (Apple silicon)"), ("linux-aarch64", "Linux (aarch64)")):
            c = Case(platform)
            r = c.run()
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.splitlines()[0], f"Agent Inbox 9.8.7 for {label}")
            self.assertEqual((c.root / "acl.log").exists(), platform == "macos-arm64")
        c = Case("linux-x86_64-musl")
        r = c.run("--musl")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"/{TAG}/agent-inbox-{TAG}-linux-x86_64-musl.tar", c.log.read_text())

    def test_the_programs_end_is_the_installers(self):
        """Setup may stop, or the person may: the installer ends as the program did."""
        for code in ("0", "1", "4"):
            c = Case()
            r = c.run(env_extra={"FAKE_FIRST": code})
            self.assertEqual((r.returncode, r.stderr), (int(code), ""))
            self.assertNotIn("Installed, but not started.", r.stdout)
            self.assert_clean(c)

    def test_a_staging_folder_not_surely_gone_starts_nothing(self):
        """It stays; or nothing is to be seen of it, but its removal reported an error; or it stays
        although no error was reported."""
        real = shutil.which("rm")
        for how in ("exit 1", f'{real} "$@"; exit 1', "exit 0"):
            with self.subTest(how):
                c = Case()
                write_exec(c.bin / "rm", f"#!/bin/sh\n{how}\n")
                r = c.run()
                self.assertEqual(r.returncode, 1)
                self.assertEqual(r.stdout.splitlines()[-3:], [
                    "Installed, but not started.", "To start it, paste this line:", f"  {c.dest}/agent-inbox"])
                self.assertNotIn("first-start", c.ran.read_text())

    def test_a_home_with_a_space_is_quoted_on_the_reopen_line(self):
        c = Case()
        spaced = c.root / "my home"
        c.home.rename(spaced)
        c.home = spaced
        r = c.run(self_install="noexec")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout.splitlines()[-3:], ["Installed, but not started.", "To start it, paste this line:",
                                                      f"  '{spaced}/aip/agent-inbox'"])
        self.assert_clean(c)


def unread(path):
    """All that lstat says of it but when it was last read, which looking at it may change; and
    where a link points."""
    s = path.lstat()
    kept = {n: getattr(s, n) for n in ("st_mode", "st_ino", "st_dev", "st_nlink", "st_uid", "st_gid",
                                       "st_size", "st_mtime_ns", "st_ctime_ns")}
    return kept, os.readlink(path) if path.is_symlink() else None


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
        self.assertEqual(list(c.tmp.iterdir()), [], "something was put in TMPDIR")
        self.assertEqual(sorted(p.name for p in c.home.iterdir() if p.name != "aip"), [".zprofile"],
                         "the staging folder was left behind")
        self.assertEqual((c.home / ".zprofile").read_text(), c.profile)
        return lines[0]

    def test_root(self):
        c = Case()
        write_exec(c.bin / "id", "#!/bin/sh\n[ \"$1\" = -u ] && echo 0\n")
        self.refused(c, "root", downloaded=False)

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
        first, *way_on = r.stderr.splitlines()
        self.assertTrue(first.endswith(" Nothing was installed. [destination-exists]"), r.stderr)
        self.assertEqual(way_on, [f"If you know this is the {TAG} you installed here,",
                                  "open it with the line printed at the end of that install.",
                                  'For an older version, first follow "How to upgrade" on the install page.',
                                  "If unsure, stop and run nothing."])
        self.assertLessEqual(max(map(len, way_on)), 80)
        self.assertEqual((c.dest / "mine").read_text(), "keep")
        self.assertFalse(c.log.exists())
        self.assertFalse(c.ran_program())

    def test_a_link_or_a_file_as_destination(self):
        """Refused like a folder, but no install makes these: nothing is said about opening one."""
        for what in ("link to nothing", "link to a folder", "link to a file", "file", "pipe"):
            with self.subTest(what):
                c = Case()
                there = c.root / "elsewhere"
                if what == "link to a folder":
                    there.mkdir()
                elif what == "link to a file":
                    there.write_text("keep")
                if what.startswith("link"):
                    c.dest.symlink_to(there)
                elif what == "file":
                    c.dest.write_text("keep")
                else:
                    os.mkfifo(c.dest)
                # Read long ago: if this file system keeps access times, looking at it moves that one.
                os.utime(c.dest, (1, c.dest.lstat().st_mtime), follow_symlinks=False)
                before = (unread(c.dest), there.exists())
                r = c.run()
                self.assertEqual(r.returncode, 1)
                self.assertEqual(r.stderr, f"agent-inbox install: {c.dest} already exists. Nothing in it was changed. "
                                           "Nothing was installed. [destination-exists]\n")
                self.assertEqual((unread(c.dest), there.exists()), before)
                self.assertFalse(c.log.exists(), "something was downloaded")
                self.assertFalse(c.ran_program())

    def test_a_failed_download(self):
        c = Case()
        (c.fix / c.name).unlink()
        self.refused(c, "download")

    def test_a_wrong_archive_digest(self):
        c = Case(pins={"SHA256_LINUX_X86_64": "ab" * 32})
        self.refused(c, "checksum", gh="ok")
        self.assertFalse(c.ghlog.exists() and "attestation" in c.ghlog.read_text())

    def test_an_attestation_that_fails_stops_with_no_fallback(self):
        """Signed in to github.com: a check that does not verify, or cannot complete (an invalid
        or expired credential, no network), stops; it never falls back to the checksum alone."""
        c = Case()
        line = self.refused(c, "attestation", gh="fail")
        self.assertIn(COMMIT, line)
        self.assertIn("signed in to github.com", line)

    def test_archives_with_other_members(self):
        p = PROGRAM.encode()
        for entries in ([("agent-inbox", p, "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file"), ("extra", b"x", "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file"), ("agent-inbox", b"evil", "file")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"/etc/passwd", "link")],
                        [("agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"", "hardlink")],
                        [("agent-inbox", p, "file"), ("../THIRD-PARTY-NOTICES", b"n", "file")],
                        [("./agent-inbox", p, "file"), ("THIRD-PARTY-NOTICES", b"n", "file")],
                        [("agent-inbox", b"", "dir"), ("THIRD-PARTY-NOTICES", b"n", "file")]):
            with self.subTest(entries=[e[0] + ":" + e[2] for e in entries]):
                self.refused(Case(archive=tar_bytes(entries)), "archive")

    def test_an_older_github_cli_holding_a_github_com_sign_in(self):
        """A credential the installer can see is never downgraded to the checksum alone."""
        self.refused(Case(), "github-cli-too-old", gh="ok", gh_version="2.40.1")
        self.refused(Case(), "github-cli-too-old", gh="other", gh_version="2.40.1",
                     env_extra={"GH_TOKEN": "synthetic"})
        # A stored credential the client shows locally, while its network status check fails.
        line = self.refused(Case(), "github-cli-too-old", gh="other", gh_version="dev", env_extra={"GH_PROBE": "1"})
        self.assertIn("could not be confirmed as 2.49 or later", line)

    def test_a_wrong_member_pin_never_runs_the_program(self):
        for pin in ("SHA256_LINUX_X86_64_PROGRAM", "SHA256_LINUX_X86_64_NOTICES"):
            with self.subTest(pin=pin):
                self.refused(Case(pins={pin: "ab" * 32}), "member-digest", ran=False)

    def test_a_home_under_a_folder_others_can_write_to(self):
        """A private home folder inside a folder anyone may write to (not sticky): another account
        could rename the home itself, so nothing is downloaded and nothing runs."""
        c = Case()
        open_dir = c.root / "open"
        open_dir.mkdir()
        open_dir.chmod(0o777)
        moved = open_dir / "sam"
        c.home.rename(moved)
        c.home = moved
        r = c.run()
        self.assertEqual(r.returncode, 1)
        self.assertTrue(r.stderr.rstrip().endswith("[staging]"), r.stderr)
        self.assertIn("a folder above it", r.stderr)
        self.assertFalse(c.ran_program())
        self.assertFalse(c.log.exists())
        self.assertEqual(sorted(p.name for p in c.home.iterdir()), [".zprofile"])

    def acl(self, kind):
        """A macOS run whose home folder ls reports with an access-control list (a fake ls: real
        ACLs cannot be made here); kind picks what 'ls -lde' then shows."""
        c = Case("macos-arm64")
        real = os.path.realpath(shutil.which("ls"))
        write_exec(c.bin / "ls", "#!/bin/sh\n"
                   "if [ \"$2\" = \"$FAKE_ACL_PATH\" ]; then case \"$1\" in\n"
                   " -ldn) %s -ldn \"$2\" | sed 's/^\\([^ ]*\\)/\\1+/'; exit 0;;\n"
                   " -lde) case \"$FAKE_ACL\" in fail) exit 1;; esac\n"
                   "  %s -ld \"$2\" | sed 's/^\\([^ ]*\\)/\\1+/'\n"
                   "  case \"$FAKE_ACL\" in deny) echo ' 0: group:everyone deny delete';;\n"
                   "   allow) echo ' 0: group:staff allow add_file,delete_child';;\n"
                   "   mixed) echo ' 0: group:everyone deny delete'; echo ' 1: user:other allow write';;\n"
                   "   malformed) echo 'something else';; esac; exit 0;;\n"
                   " esac; fi\nexec %s \"$@\"\n" % (real, real, real))
        r = c.run(env_extra={"FAKE_ACL_PATH": os.path.realpath(c.home), "FAKE_ACL": kind})
        return c, r

    def test_a_deny_only_acl_on_an_ancestor_is_fine(self):
        c, r = self.acl("deny")
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_acls_that_grant_or_cannot_be_read_refuse(self):
        for kind in ("allow", "mixed", "malformed", "empty", "fail"):
            with self.subTest(kind=kind):
                c, r = self.acl(kind)
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertTrue(r.stderr.rstrip().endswith("[staging]"), r.stderr)
                self.assertFalse(c.ran_program())
                self.assertFalse(c.log.exists())

    def test_an_unsafe_tmpdir_is_not_used(self):
        """TMPDIR set to a private folder under a folder anyone may write to: the installer never
        uses TMPDIR, so it installs from its own folder in the home folder, and leaves TMPDIR empty."""
        c = Case()
        open_dir = c.root / "open-tmp"
        open_dir.mkdir()
        open_dir.chmod(0o777)
        private = open_dir / "mine"
        private.mkdir(mode=0o700)
        r = c.run(env_extra={"TMPDIR": str(private)})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(list(private.iterdir()), [])

    def test_the_programs_own_refusal_is_passed_on(self):
        c = Case()
        line = self.refused(c, "parent-unsafe", self_install="bracket", ran=True)
        self.assertIn("a folder above", line)

    def test_an_unexplained_program_failure(self):
        self.refused(Case(), "self-install", self_install="other", ran=True)


def header(name, size=0, kind=b"0", linkname=b"", prefix=b"", magic=b"ustar\0", version=b"00", badsum=False):
    """One raw 512-byte tar header, written by hand so the tests choose every field."""
    h = bytearray(512)
    h[0:len(name)] = name
    h[100:108] = b"0000644\0"
    h[108:116] = h[116:124] = b"0000000\0"
    h[124:136] = b"%011o\0" % size
    h[136:148] = b"00000000000\0"
    h[156:157] = kind
    h[157:157 + len(linkname)] = linkname
    h[257:263], h[263:265] = magic, version
    h[345:345 + len(prefix)] = prefix
    h[148:156] = b" " * 8
    h[148:156] = b"%06o\0 " % (sum(h) + (1 if badsum else 0))
    return bytes(h)


def raw_tar(members, tail=b""):
    out = b""
    for name, data, fields in members:
        out += header(name, len(data), **fields) + data + b"\0" * (-len(data) % 512)
    return out + b"\0" * 1024 + tail


GOOD = [(b"THIRD-PARTY-NOTICES", b"notices\n", {}), (b"agent-inbox", PROGRAM.encode(), {})]


class Composes(unittest.TestCase):
    """scripts/install-compose.py: the release fills the pins only from strictly read archives."""

    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="aip-install-compose-"))
        CASES.append(self.root)
        self.arch = self.root / "archives"
        self.arch.mkdir()

    def archives(self, odd=None, platform="linux-aarch64"):
        for p in PIN:
            data = odd if (odd is not None and p == platform) else good_tar()
            (self.arch / f"agent-inbox-{TAG}-{p}.tar").write_bytes(data)

    def receipts(self, tag=TAG):
        path = self.root / "receipts"
        path.write_text("".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n"
                                for f in sorted(self.arch.iterdir())))
        return path

    def compose(self, tag=TAG, commit=COMMIT, out=None, receipts=None):
        out = out or self.root / f"install-{TAG}"
        receipts = receipts or self.receipts(tag)
        return subprocess.run(["python3", "-I", str(HERE / "install-compose.py"), tag, commit, str(receipts),
                               str(self.arch), str(out)], capture_output=True, text=True, timeout=60), out

    def test_a_release(self):
        self.archives()
        r, out = self.compose()
        self.assertEqual(r.returncode, 0, r.stderr)
        text = out.read_text()
        self.assertIn(f"TAG='{TAG}'", text)
        self.assertIn(f"COMMIT='{COMMIT}'", text)
        digest = hashlib.sha256(good_tar()).hexdigest()
        for key in PIN.values():
            self.assertIn(f"{key}='{digest}'", text)
            self.assertIn(f"{key}_PROGRAM='{PROGRAM_SHA}'", text)
            self.assertIn(f"{key}_NOTICES='{NOTICES_SHA}'", text)
        installer = hashlib.sha256(out.read_bytes()).hexdigest()
        lines = r.stdout.splitlines()
        self.assertIn(f"installer install-{TAG} sha256 {installer}", lines)
        self.assertEqual(len([line for line in lines if line.startswith("archive ")]), 4)
        mac = [line for line in lines if line.startswith("command Mac: ")]
        self.assertEqual(len(mac), 1)
        self.assertIn(f"| shasum -a 256 | cut -c 1-64)\" = {installer} ]", mac[0])
        linux = [line for line in lines if line.startswith("command Linux: ")][0]
        self.assertIn(f"| sha256sum | cut -c 1-64)\" = {installer} ]", linux)
        for command in (mac[0], linux):
            self.assertNotIn("mktemp", command)
            # zsh replaces a word that starts with an unquoted '=' and a name (equals
            # expansion: =https would become the path of a command named https).
            self.assertNotRegex(command, r"(^|\s)=\S")
            self.assertIn("--proto '=https' --proto-redir '=https'", command)
            self.assertIn(f"https://agentinboxprotocol.com/install-{TAG})", command)

    def test_wellformed_raw_archives_pass(self):
        self.archives(raw_tar(GOOD))
        r, _ = self.compose()
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_refused_archives(self):
        p = PROGRAM.encode()
        notices = (b"THIRD-PARTY-NOTICES", b"n\n", {})
        cases = {
            "a pax extension record": raw_tar([(b"PaxHeader", b"30 path=THIRD-PARTY-NOTICES\n", {"kind": b"x"}),
                                               notices, (b"agent-inbox", p, {})]),
            "a global extension record": raw_tar([(b"pax_global", b"", {"kind": b"g"}), notices, (b"agent-inbox", p, {})]),
            "a GNU long name": raw_tar([(b"././@LongLink", b"agent-inbox\0", {"kind": b"L"}), notices,
                                        (b"agent-inbox", p, {})]),
            "a hard link": raw_tar([(b"agent-inbox", p, {}), (b"THIRD-PARTY-NOTICES", b"", {"kind": b"1",
                                                                                         "linkname": b"agent-inbox"})]),
            "a symbolic link": raw_tar([(b"agent-inbox", p, {}), (b"THIRD-PARTY-NOTICES", b"",
                                                                  {"kind": b"2", "linkname": b"/etc/passwd"})]),
            "a folder": raw_tar([notices, (b"agent-inbox", b"", {"kind": b"5"})]),
            "an old-style regular file": raw_tar([notices, (b"agent-inbox", p, {"kind": b"\0"})]),
            "a name prefix": raw_tar([notices, (b"agent-inbox", p, {"prefix": b"x"})]),
            "a link name on a file": raw_tar([notices, (b"agent-inbox", p, {"linkname": b"y"})]),
            "an extra member": raw_tar(GOOD + [(b"extra", b"x", {})]),
            "a duplicate": raw_tar(GOOD + [(b"agent-inbox", b"evil", {})]),
            "a missing member": raw_tar(GOOD[:1]),
            "a dot-slash name": raw_tar([notices, (b"./agent-inbox", p, {})]),
            "an old GNU magic": raw_tar([notices, (b"agent-inbox", p, {"magic": b"ustar ", "version": b" \0"})]),
            "a bad checksum": raw_tar([notices, (b"agent-inbox", p, {"badsum": True})]),
            "data after the end": raw_tar(GOOD, tail=b"\0" * 100 + b"x" + b"\0" * 411),
            "no end blocks": raw_tar(GOOD)[:-1024],
            "a truncated member": raw_tar(GOOD)[:600],
        }
        for what, data in cases.items():
            with self.subTest(what):
                for f in self.arch.iterdir():
                    f.unlink()
                self.archives(data)
                out = self.root / "out"
                r, _ = self.compose(out=out)
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn("install-compose: stopped:", r.stderr)
                self.assertFalse(out.exists())

    def test_a_release_candidate(self):
        rc = "v9.8.7-rc.2"
        for f in self.arch.iterdir():
            f.unlink()
        for p in PIN:
            (self.arch / f"agent-inbox-{rc}-{p}.tar").write_bytes(good_tar())
        r, out = self.compose(tag=rc, receipts=self.receipts(rc))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"TAG='{rc}'", out.read_text())
        self.assertIn(f"https://agentinboxprotocol.com/install-{rc})", r.stdout)
        for bad in ("v9.8.7-rc.0", "v9.8.7-beta.1", "v9.8.7-rc1", "v9.8.7-rc.1.2"):
            with self.subTest(tag=bad):
                r, o = self.compose(tag=bad, out=self.root / "out-bad", receipts=self.receipts(rc))
                self.assertEqual(r.returncode, 1)
                self.assertFalse(o.exists())

    def test_refused_inputs(self):
        self.archives()
        for tag, commit in (("9.8.7", COMMIT), ("v0.0.0", COMMIT), (TAG, COMMIT.upper()), (TAG, "0" * 40), (TAG, "abc")):
            with self.subTest(tag=tag, commit=commit):
                r, out = self.compose(tag, commit, self.root / "out")
                self.assertEqual(r.returncode, 1)
                self.assertFalse(out.exists())
        (self.arch / f"agent-inbox-{TAG}-macos-arm64.tar").unlink()
        r, _ = self.compose(out=self.root / "out")
        self.assertEqual(r.returncode, 1)
        (self.arch / f"agent-inbox-{TAG}-macos-arm64.tar").symlink_to(self.arch / f"agent-inbox-{TAG}-linux-aarch64.tar")
        r, _ = self.compose(out=self.root / "out")
        self.assertEqual(r.returncode, 1)
        self.assertIn("plain file", r.stderr)

    def test_receipts_that_do_not_match_or_are_not_four_records(self):
        self.archives()
        good = self.receipts().read_text().splitlines()
        other = hashlib.sha256(b"another build").hexdigest()
        for what, lines in {"a different digest": [other + good[0][64:]] + good[1:],
                            "a missing record": good[1:],
                            "a duplicate record": good + good[:1],
                            "an extra line": good + ["# a note"],
                            "a record for another tag": good[1:] + [good[0].replace(TAG, "v9.8.8")],
                            "one space": [good[0].replace("  ", " ")] + good[1:]}.items():
            with self.subTest(what):
                path = self.root / "receipts-odd"
                path.write_text("\n".join(lines) + "\n")
                out = self.root / "out"
                r, _ = self.compose(out=out, receipts=path)
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertFalse(out.exists())

    def test_an_unaligned_or_oversized_archive(self):
        self.archives(good_tar() + b"\0" * 10)
        r, _ = self.compose(out=self.root / "out")
        self.assertEqual(r.returncode, 1)
        self.assertIn("512-byte blocks", r.stderr)
        import importlib.util
        spec = importlib.util.spec_from_file_location("compose", HERE / "install-compose.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        mod.MAX_ARCHIVE = 1024
        for f in self.arch.iterdir():
            f.unlink()
        self.archives()
        with self.assertRaisesRegex(mod.Stop, "larger than 1024 bytes"):
            mod.compose(TAG, COMMIT, str(self.receipts()), str(self.arch), str(self.root / "out2"))
        self.assertFalse((self.root / "out2").exists())

    def test_an_existing_output_is_kept(self):
        self.archives()
        out = self.root / "out"
        out.write_text("keep")
        r, _ = self.compose(out=out)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(out.read_text(), "keep")


class ThePastedCommand(unittest.TestCase):
    """The command install-compose.py prints for the release notes: it keeps the installer in
    memory, runs exactly the bytes it checked and only if their SHA-256 matches, makes no folder,
    and sets PATH only after success. An unsafe TMPDIR changes nothing."""

    def unsafe_tmpdir(self, c):
        open_dir = c.root / "open-tmp"
        open_dir.mkdir()
        open_dir.chmod(0o777)
        private = open_dir / "mine"
        private.mkdir(mode=0o700)
        return private

    def nothing_left(self, c, tmp):
        self.assertEqual(list(c.tmp.iterdir()), [], "something was left in TMPDIR")
        self.assertEqual(list(tmp.iterdir()), [], "something was left in the unsafe TMPDIR")
        self.assertEqual(sorted(p.name for p in c.home.iterdir() if p.name != "aip"), [".zprofile"])

    def setUp(self):
        self.c = Case()
        arch = self.c.root / "archives"
        arch.mkdir()
        for p in PIN:
            (arch / f"agent-inbox-{TAG}-{p}.tar").write_bytes(good_tar())
        composed = self.c.root / "composed"
        receipts = self.c.root / "receipts"
        receipts.write_text("".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n"
                                    for f in sorted(arch.iterdir())))
        r = subprocess.run(["python3", "-I", str(HERE / "install-compose.py"), TAG, COMMIT, str(receipts), str(arch),
                            str(composed)], capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.composed = composed
        self.commands = {line.split(": ", 1)[0][len("command "):]: line.split(": ", 1)[1]
                         for line in r.stdout.splitlines() if line.startswith("command ")}
        self.assertEqual(sorted(self.commands), ["Linux", "Mac"])

    def systems(self):
        return [s for s, tool in (("Linux", "sha256sum"), ("Mac", "shasum")) if shutil.which(tool)]

    def test_a_matching_installer_runs(self):
        for system in self.systems():
            with self.subTest(system=system):
                self.setUp()
                c = self.c
                shutil.copy(self.composed, c.fix / f"install-{TAG}")
                tmp = self.unsafe_tmpdir(c)
                r = c.run(script=self.commands[system] + ' && echo "PATH=$PATH"; echo "left: ${s-none}"',
                          env_extra={"TMPDIR": str(tmp)})
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("left: none", r.stdout)
                self.assertIn(f"first-start by {c.home}/aip/agent-inbox", r.stdout)
                self.assertIn(f"PATH={c.home}/aip:", r.stdout)
                self.nothing_left(c, tmp)

    def test_a_different_installer_never_runs(self):
        for system in self.systems():
            with self.subTest(system=system):
                self.setUp()
                c = self.c
                (c.fix / f"install-{TAG}").write_text("#!/bin/sh\necho ran > \"$RAN\"\n")
                tmp = self.unsafe_tmpdir(c)
                r = c.run(script=self.commands[system] + ' && echo "PATH=$PATH"', env_extra={"TMPDIR": str(tmp)})
                self.assertNotEqual(r.returncode, 0)
                self.assertEqual(r.stderr.strip().splitlines()[-1], "agent-inbox install: the installer did not download, "
                                 "or does not match its SHA-256. Nothing was run. [installer]")
                self.assertFalse(c.ran_program())
                self.assertFalse(c.dest.exists())
                self.assertNotIn("PATH=", r.stdout)
                self.nothing_left(c, tmp)

    def test_a_refusing_installer_sets_no_path(self):
        c = self.c
        shutil.copy(self.composed, c.fix / f"install-{TAG}")
        c.dest.mkdir()
        r = c.run(script=self.commands["Linux"] + ' && echo "PATH=$PATH"')
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("PATH=", r.stdout)
        self.assertEqual(list(c.tmp.iterdir()), [], "something was left in TMPDIR")

    def test_a_failed_download_runs_nothing(self):
        c = self.c
        r = c.run(script=self.commands["Linux"] + ' && echo "PATH=$PATH"')
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("[installer]", r.stderr)
        self.assertNotIn("PATH=", r.stdout)


if __name__ == "__main__":
    unittest.main()
