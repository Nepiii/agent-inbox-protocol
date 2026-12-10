#!/usr/bin/env python3
"""Tests of scripts/install-release.py with synthetic releases: no network. Each case runs the
installer from a throwaway git repository (a commit and a tag), with fake `curl` and `gh` first
on PATH, and the platform set through a runner that replaces os.uname (no environment switch in
the installer). Fake curl serves files from a fixture folder; the fake program records when it
is run. Every refusal must leave the destination absent, no staging folder behind, and (before
the smoke check) the program never run.
Run: python3 -I scripts/install-release-test.py
"""
import hashlib
import io
import os
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TAG = "v9.8.7"
PROGRAM = "#!/bin/sh\necho run >> \"$RAN\"\necho 'Usage: agent-inbox setup'\n"
CASES = []
RUNNER = """
import os, runpy, sys
real = os.uname()
fake = type(real)((sys.argv[1], real.nodename, real.release, real.version, sys.argv[2]))
os.uname = lambda: fake
script = sys.argv[3]
sys.argv = [script] + sys.argv[4:]
runpy.run_path(script, run_name="__main__")
"""


def tar_bytes(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as t:
        for name, data, mode, kind in files:
            info = tarfile.TarInfo(name)
            info.mode = mode
            if kind == "link":
                info.type, info.linkname = tarfile.SYMTYPE, "/etc/passwd"
                t.addfile(info)
            else:
                info.size = len(data)
                t.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def good_tar(program=PROGRAM):
    return tar_bytes([("agent-inbox", program.encode(), 0o755, "file"),
                      ("THIRD-PARTY-NOTICES", b"notices\n", 0o644, "file")])


def write_exec(path, text):
    path.write_text(text)
    path.chmod(0o755)


class Case:
    def __init__(self, platform=("Linux", "x86_64")):
        # A private base under the home folder: the installer refuses shared folders such as /tmp
        # (as connect does), and the tests do not widen that rule.
        self.root = Path(tempfile.mkdtemp(prefix=".aip-install-tests-", dir=os.path.realpath(os.path.expanduser("~"))))
        CASES.append(self.root)
        self.root.chmod(0o700)
        self.repo, self.fix, self.bin, self.home = (self.root / n for n in ("repo", "fixtures", "bin", "home"))
        for d in (self.repo / "scripts", self.fix, self.bin, self.home):
            d.mkdir(parents=True, mode=0o700)
        self.home.chmod(0o700)
        shutil.copy(HERE / "install-release.py", self.repo / "scripts" / "install-release.py")
        self.git(["init", "-q"])
        self.git(["add", "-A"])
        self.git(["commit", "-q", "-m", "x"])
        self.git(["tag", "-a", TAG, "-m", "t"])
        self.commit = self.git(["rev-parse", "HEAD"]).strip()
        self.uname = platform
        self.ran, self.log = self.root / "ran", self.root / "curl.log"
        write_exec(self.bin / "curl", "#!/bin/sh\nout=\"\"; url=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift 2;; --proto) shift 2;; -*) shift;; *) url=$1; shift;; esac; done\n"
                   "echo \"$url\" >> \"$CURL_LOG\"\nf=\"$FIX/$(basename \"$url\")\"\n[ -f \"$f\" ] || exit 22\ncp \"$f\" \"$out\"\n")
        write_exec(self.bin / "gh", "#!/bin/sh\ncase \"$1 $2\" in \"auth status\") exit \"${GH_AUTH:-1}\";; \"attestation verify\") echo \"$@\" > \"$GH_ARGS\"; exit \"${GH_ATTEST:-1}\";; esac\nexit 1\n")
        self.platform = {("Linux", "x86_64"): "linux-x86_64", ("Linux", "aarch64"): "linux-aarch64",
                         ("Darwin", "arm64"): "macos-arm64"}.get(platform, "none")

    def git(self, args):
        return subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                               *args], check=True, capture_output=True, text=True).stdout

    def release(self, archive=None, sums=None, name=None):
        name = name or f"agent-inbox-{TAG}-{self.platform}.tar"
        data = good_tar() if archive is None else archive
        (self.fix / name).write_bytes(data)
        digest = hashlib.sha256(data).hexdigest()
        (self.fix / "SHA256SUMS").write_text(sums if sums is not None else f"{digest}  {name}\n")
        return digest

    def run(self, *args, gh_auth=1, gh_attest=1, with_gh=True, dest=None):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.home), "FIX": str(self.fix),
               "CURL_LOG": str(self.log), "RAN": str(self.ran), "GH_AUTH": str(gh_auth),
               "GH_ATTEST": str(gh_attest), "GH_ARGS": str(self.root / "gh.args"), "LANG": "C"}
        if dest is not None:
            env["AIP_INSTALL_DIR"] = dest
        if not with_gh and (self.bin / "gh").exists():
            (self.bin / "gh").unlink()
        return subprocess.run([sys.executable, "-I", "-c", RUNNER, self.uname[0], self.uname[1],
                               str(self.repo / "scripts" / "install-release.py"), *args],
                              env=env, capture_output=True, text=True)

    @property
    def dest(self):
        return self.home / "aip"

    def downloads(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def stages(self, where=None):
        return list((where or self.home).glob(".aip-install-*"))


def tearDownModule():
    for root in CASES:
        for d in root.rglob("*"):
            if d.is_dir() and not d.is_symlink():
                d.chmod(0o700)
        shutil.rmtree(root, ignore_errors=True)


loader = __import__("importlib.machinery", fromlist=["SourceFileLoader"])
spec = __import__("importlib.util", fromlist=["spec_from_loader"])
_l = loader.SourceFileLoader("install_release", str(HERE / "install-release.py"))
_s = spec.spec_from_loader("install_release", _l)
ir = spec.module_from_spec(_s)
_l.exec_module(ir)


class Installs(unittest.TestCase):
    def test_with_the_attestation(self):
        c = Case()
        c.release()
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(sorted(p.name for p in c.dest.iterdir()), ["THIRD-PARTY-NOTICES", "agent-inbox"])
        self.assertEqual(stat.S_IMODE(c.dest.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((c.dest / "agent-inbox").stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((c.dest / "THIRD-PARTY-NOTICES").stat().st_mode), 0o600)
        self.assertTrue(c.ran.exists(), "the smoke check did not run the program")
        self.assertEqual(c.stages(), [], "a staging folder was left")
        args = (c.root / "gh.args").read_text()
        for part in (f"--source-digest {c.commit}", f"--source-ref refs/tags/{TAG}", "--deny-self-hosted-runners",
                     f"release.yml@refs/tags/{TAG}"):
            self.assertIn(part, args)
        self.assertIn(f"{shlex.quote(str(c.dest / 'agent-inbox'))} --help", r.stdout)

    def test_with_the_operators_digest_and_no_github_cli(self):
        c = Case()
        digest = c.release()
        r = c.run(TAG, c.commit, "--digest", digest, with_gh=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue((c.dest / "agent-inbox").exists())

    def test_the_static_build_on_x86_64(self):
        c = Case()
        c.release(name=f"agent-inbox-{TAG}-linux-x86_64-musl.tar")
        r = c.run(TAG, c.commit, "--musl", gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_a_mac(self):
        c = Case(platform=("Darwin", "arm64"))
        c.release()
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 0, r.stderr)


class Refusals(unittest.TestCase):
    """Each refusal: exit 1, nothing installed, no staging folder left."""

    def refused(self, c, args, words, downloaded=None, ran=False, **kw):
        r = c.run(*args, **kw)
        self.assertEqual(r.returncode, 1, (r.stdout, r.stderr))
        self.assertIn(words, r.stderr)
        self.assertFalse(c.dest.exists(), "something was installed")
        self.assertEqual(c.ran.exists(), ran, "the program was run" if not ran else "the smoke check did not run")
        self.assertEqual(c.stages(), [], "a staging folder was left")
        if downloaded is not None:
            self.assertEqual(len(c.downloads()), downloaded)
        return r

    def test_an_unsupported_platform_stops_before_any_download(self):
        c = Case(platform=("FreeBSD", "amd64"))
        self.refused(c, (TAG, c.commit), "no release build", downloaded=0)

    def test_musl_off_x86_64(self):
        c = Case(platform=("Linux", "aarch64"))
        self.refused(c, (TAG, c.commit, "--musl"), "Linux x86_64 only", downloaded=0)

    def test_an_existing_destination_is_kept(self):
        c = Case()
        c.release()
        c.dest.mkdir()
        (c.dest / "mine").write_text("keep me")
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists already", r.stderr)
        self.assertEqual(c.downloads(), [])
        self.assertEqual((c.dest / "mine").read_text(), "keep me")

    def test_a_link_as_destination(self):
        c = Case()
        c.dest.symlink_to(c.root)
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists already", r.stderr)

    def test_an_unsafe_ancestor(self):
        for label, mode in (("writable by others", 0o777), ("sticky and shared, as /tmp", 0o1777)):
            with self.subTest(label):
                c = Case()
                c.release()
                c.root.chmod(mode)
                try:
                    self.refused(c, (TAG, c.commit), "others can write", gh_auth=0, gh_attest=0, downloaded=0)
                finally:
                    c.root.chmod(0o700)

    @unittest.skipUnless(shutil.which("setfacl") and sys.platform.startswith("linux"), "setfacl is not installed")
    def test_a_private_mode_with_an_acl_that_lets_someone_write(self):
        c = Case()
        c.release()
        subprocess.run(["setfacl", "-m", "u:65534:rwx", str(c.root)], check=True)
        c.root.chmod(0o700)   # a private-looking mode; the entry still grants write
        self.refused(c, (TAG, c.commit), "access-control entry", gh_auth=0, gh_attest=0, downloaded=0)

    def test_an_ancestor_through_a_link(self):
        c = Case()
        c.release()
        (c.root / "linked").symlink_to(c.home)
        self.refused(c, (TAG, c.commit), "not a plain folder", gh_auth=0, gh_attest=0, downloaded=0,
                     dest=str(c.root / "linked" / "aip"))

    def test_a_relative_or_unnormalised_destination(self):
        c = Case()
        for dest in ("aip", f"{c.home}/../home/aip", f"{c.home}//aip", f"/{c.home}/aip", f"{c.home}/a\nb"):
            with self.subTest(dest):
                self.refused(c, (TAG, c.commit), "plain absolute path", downloaded=0, dest=dest)

    def test_a_failed_download(self):
        c = Case()
        self.refused(c, (TAG, c.commit), "could not download", gh_auth=0, gh_attest=0)

    def test_sums_without_one_well_formed_record(self):
        name = f"agent-inbox-{TAG}-linux-x86_64.tar"
        for label, sums in (("missing", "0" * 64 + "  other.tar\n"), ("twice", None),
                            ("malformed", f"abc  {name}\n"), ("a near name", f"{'0' * 64}  x{name}\n")):
            with self.subTest(label):
                c = Case()
                d = c.release()
                c.release(sums=sums if sums is not None else f"{d}  {name}\n" * 2)
                self.refused(c, (TAG, c.commit), "exactly one well-formed record", gh_auth=0, gh_attest=0)

    def test_a_stale_or_changed_archive(self):
        c = Case()
        c.release(sums=hashlib.sha256(b"an older build").hexdigest() + f"  agent-inbox-{TAG}-linux-x86_64.tar\n")
        self.refused(c, (TAG, c.commit), "does not match its SHA256SUMS record", gh_auth=0, gh_attest=0)

    def test_an_attestation_that_does_not_verify(self):
        c = Case()
        c.release()
        self.refused(c, (TAG, c.commit), "did not verify", gh_auth=0, gh_attest=1)

    def test_no_provenance_check_possible(self):
        c = Case()
        c.release()
        self.refused(c, (TAG, c.commit), "no provenance check is possible", gh_auth=1)

    def test_a_digest_that_differs(self):
        c = Case()
        c.release()
        self.refused(c, (TAG, c.commit, "--digest", "f" * 64), "does not match the digest", with_gh=False)

    def test_archives_with_other_members(self):
        for label, files in (
                ("an extra file", [("agent-inbox", PROGRAM.encode(), 0o755, "file"), ("THIRD-PARTY-NOTICES", b"n", 0o644, "file"),
                                   ("extra", b"x", 0o644, "file")]),
                ("a near name", [("./agent-inbox", PROGRAM.encode(), 0o755, "file"), ("THIRD-PARTY-NOTICES", b"n", 0o644, "file")]),
                ("a link member", [("agent-inbox", b"", 0o755, "link"), ("THIRD-PARTY-NOTICES", b"n", 0o644, "file")])):
            with self.subTest(label):
                c = Case()
                c.release(archive=tar_bytes(files))
                self.refused(c, (TAG, c.commit), "archive", gh_auth=0, gh_attest=0)

    def test_a_program_that_fails_its_smoke_check_is_not_installed(self):
        for label, program in (("exits 1", "#!/bin/sh\necho run >> \"$RAN\"\necho 'Usage: agent-inbox setup'\nexit 1\n"),
                               ("answers otherwise", "#!/bin/sh\necho run >> \"$RAN\"\necho nope\n")):
            with self.subTest(label):
                c = Case()
                c.release(archive=good_tar(program))
                self.refused(c, (TAG, c.commit), "did not answer as expected", gh_auth=0, gh_attest=0, ran=True)

    def test_a_destination_made_meanwhile_is_not_replaced(self):
        c = Case()
        # The staged program, run for its smoke check, makes the destination: the moment between
        # the first check and publication.
        program = "#!/bin/sh\necho run >> \"$RAN\"\nmkdir \"$HOME/aip\" && echo theirs > \"$HOME/aip/keep\"\necho 'Usage: agent-inbox setup'\n"
        c.release(archive=good_tar(program))
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("nothing was replaced", r.stderr)
        self.assertEqual(sorted(p.name for p in c.dest.iterdir()), ["keep"])
        self.assertEqual(c.stages(), [])

    def test_a_failed_publish_leaves_no_destination(self):
        c = Case()
        # The staged program, during its smoke check, makes the parent read-only: the rename fails.
        program = "#!/bin/sh\necho run >> \"$RAN\"\nchmod 500 \"$HOME\"\necho 'Usage: agent-inbox setup'\n"
        c.release(archive=good_tar(program))
        try:
            r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        finally:
            c.home.chmod(0o700)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("could not be placed", r.stderr)
        self.assertFalse(c.dest.exists(), "a final destination was left")

    def test_the_clone_at_another_commit_or_tag(self):
        c = Case()
        c.release()
        self.refused(c, (TAG, "a" * 40), "is not at", gh_auth=0, gh_attest=0, downloaded=0)
        c2 = Case()
        self.refused(c2, ("v1.2.3", c2.commit), "does not point at", gh_auth=0, gh_attest=0, downloaded=0)

    def test_a_changed_clone_or_script(self):
        c = Case()
        script = c.repo / "scripts" / "install-release.py"
        script.write_text(script.read_text() + "\n# changed\n")
        self.refused(c, (TAG, c.commit), "changed files", gh_auth=0, gh_attest=0, downloaded=0)

    def test_bad_arguments(self):
        c = Case()
        self.refused(c, ("main", c.commit), "not a release tag", downloaded=0)
        self.refused(c, (TAG, "abc"), "full 40-character", downloaded=0)
        self.refused(c, (TAG, c.commit, "--digest", "xyz"), "64 lowercase", downloaded=0)



class AclReading(unittest.TestCase):
    """The two readers, with synthetic data (both platforms' formats, on any host)."""

    def entry(self, tag, perm, ident):
        return tag.to_bytes(2, "little") + perm.to_bytes(2, "little") + ident.to_bytes(4, "little")

    def test_linux_attribute(self):
        v2 = (2).to_bytes(4, "little")
        owner = self.entry(0x01, 7, 0xFFFFFFFF)
        self.assertFalse(ir.posix_acl_lets_others_write(v2 + owner, 1000))
        self.assertTrue(ir.posix_acl_lets_others_write(v2 + owner + self.entry(0x02, 2, 1001), 1000))
        self.assertFalse(ir.posix_acl_lets_others_write(v2 + owner + self.entry(0x02, 4, 1001), 1000))
        self.assertTrue(ir.posix_acl_lets_others_write(v2 + self.entry(0x08, 2, 50), 1000))
        self.assertTrue(ir.posix_acl_lets_others_write(b"\x01\x00\x00\x00", 1000), "another version")
        self.assertTrue(ir.posix_acl_lets_others_write(v2 + b"\x00", 1000), "malformed")

    @unittest.skipUnless(sys.platform == "darwin", "macOS access-control lists")
    def test_mac_lists_read_through_the_descriptor(self):
        base = Path(tempfile.mkdtemp(prefix=".aip-acl-", dir=os.path.realpath(os.path.expanduser("~"))))
        CASES.append(base)
        self.assertTrue(ir.mac_only_denies(str(base)), "a folder without a list")
        subprocess.run(["/bin/chmod", "+a", "group:everyone deny delete", str(base)], check=True)
        self.assertTrue(ir.mac_only_denies(str(base)), "a deny-only list")
        subprocess.run(["/bin/chmod", "+a", "user:nobody allow add_file", str(base)], check=True)
        self.assertFalse(ir.mac_only_denies(str(base)), "an allow entry")
        self.assertFalse(ir.mac_only_denies(str(base / "missing")), "an unreadable folder")

    @unittest.skipUnless(sys.platform == "darwin", "macOS access-control lists")
    def test_mac_install_refuses_an_allow_entry_above_it(self):
        c = Case(platform=("Darwin", "arm64"))
        c.release()
        subprocess.run(["/bin/chmod", "+a", "user:nobody allow add_file", str(c.root)], check=True)
        Refusals.refused(self, c, (TAG, c.commit), "access-control entry", gh_auth=0, gh_attest=0, downloaded=0)


if __name__ == "__main__":
    unittest.main(verbosity=1)
