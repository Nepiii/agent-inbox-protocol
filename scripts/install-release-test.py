#!/usr/bin/env python3
"""Tests of scripts/install-release.sh with synthetic releases: no network. Each case runs the
script from a throwaway git repository (a commit and a tag), with fake `curl`, `gh` and `uname`
first on PATH. Fake curl serves files from a fixture folder; the fake program records when it
is run. Every refusal must leave the destination absent and the program never run.
Run: python3 -I scripts/install-release-test.py
"""
import hashlib
import io
import os
import shutil
import stat
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TAG = "v9.8.7"
PROGRAM = "#!/bin/sh\necho run >> \"$RAN\"\necho 'Usage: agent-inbox setup'\n"


def tar_bytes(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as t:
        for name, data, mode in files:
            info = tarfile.TarInfo(name)
            info.size, info.mode = len(data), mode
            t.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def good_tar():
    return tar_bytes([("agent-inbox", PROGRAM.encode(), 0o755), ("THIRD-PARTY-NOTICES", b"notices\n", 0o644)])


def write_exec(path, text):
    path.write_text(text)
    path.chmod(0o755)


class Case:
    def __init__(self, platform=("Linux", "x86_64")):
        self.root = Path(tempfile.mkdtemp())
        self.repo, self.fix, self.bin, self.home = (self.root / n for n in ("repo", "fixtures", "bin", "home"))
        for d in (self.repo / "scripts", self.fix, self.bin, self.home):
            d.mkdir(parents=True)
        self.home.chmod(0o700)
        shutil.copy(HERE / "install-release.sh", self.repo / "scripts" / "install-release.sh")
        git = ["git", "-C", str(self.repo), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run(git[:3] + ["init", "-q"], check=True)
        subprocess.run(git + ["add", "-A"], check=True)
        subprocess.run(git + ["commit", "-q", "-m", "x"], check=True)
        subprocess.run(git + ["tag", "-a", TAG, "-m", "t"], check=True)
        self.commit = subprocess.run(git[:3] + ["rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
        self.ran, self.log = self.root / "ran", self.root / "curl.log"
        write_exec(self.bin / "curl", "#!/bin/sh\nout=\"\"; url=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift 2;; -*) shift;; *) url=$1; shift;; esac; done\n"
                   "echo \"$url\" >> \"$CURL_LOG\"\nf=\"$FIX/$(basename \"$url\")\"\n[ -f \"$f\" ] || exit 22\ncp \"$f\" \"$out\"\n")
        write_exec(self.bin / "gh", "#!/bin/sh\ncase \"$1 $2\" in \"auth status\") exit \"${GH_AUTH:-1}\";; \"attestation verify\") echo \"$@\" > \"$GH_ARGS\"; exit \"${GH_ATTEST:-1}\";; esac\nexit 1\n")
        write_exec(self.bin / "uname", f"#!/bin/sh\ncase \"$1\" in -s) echo {platform[0]};; -m) echo {platform[1]};; esac\n")
        self.platform = {"Linux x86_64": "linux-x86_64", "Linux aarch64": "linux-aarch64",
                         "Darwin arm64": "macos-arm64"}.get(" ".join(platform), "none")

    def release(self, archive=None, sums=None, name=None):
        name = name or f"agent-inbox-{TAG}-{self.platform}.tar"
        data = good_tar() if archive is None else archive
        (self.fix / name).write_bytes(data)
        digest = hashlib.sha256(data).hexdigest()
        (self.fix / "SHA256SUMS").write_text(sums if sums is not None else f"{digest}  {name}\n")
        return digest

    def run(self, *args, gh_auth=1, gh_attest=1, with_gh=True):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.home), "FIX": str(self.fix),
               "CURL_LOG": str(self.log), "RAN": str(self.ran), "GH_AUTH": str(gh_auth),
               "GH_ATTEST": str(gh_attest), "GH_ARGS": str(self.root / "gh.args"), "LANG": "C"}
        if not with_gh:
            (self.bin / "gh").unlink()
        return subprocess.run([str(self.repo / "scripts" / "install-release.sh"), *args], env=env,
                              capture_output=True, text=True)

    @property
    def dest(self):
        return self.home / "aip"

    def downloads(self):
        return self.log.read_text().splitlines() if self.log.exists() else []


class Installs(unittest.TestCase):
    def test_with_the_attestation(self):
        c = Case()
        c.release()
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(sorted(p.name for p in c.dest.iterdir()), ["THIRD-PARTY-NOTICES", "agent-inbox"])
        self.assertEqual(stat.S_IMODE(c.dest.stat().st_mode), 0o700)
        self.assertTrue(c.ran.exists(), "the smoke check did not run the installed program")
        args = (c.root / "gh.args").read_text()
        for part in (f"--source-digest {c.commit}", f"refs/tags/{TAG}", "--deny-self-hosted-runners",
                     f"release.yml@refs/tags/{TAG}"):
            self.assertIn(part, args)
        self.assertIn("export PATH=", r.stdout)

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


class Refusals(unittest.TestCase):
    """Each refusal: exit 1, nothing installed, the program never run."""

    def refused(self, c, args, words, downloaded=None, **kw):
        r = c.run(*args, **kw)
        self.assertEqual(r.returncode, 1, (r.stdout, r.stderr))
        self.assertIn(words, r.stderr)
        self.assertFalse(c.dest.exists(), "something was installed")
        self.assertFalse(c.ran.exists(), "the program was run")
        if downloaded is not None:
            self.assertEqual(len(c.downloads()), downloaded)
        return r

    def test_an_unsupported_platform_stops_before_any_download(self):
        c = Case(platform=("FreeBSD", "amd64"))
        self.refused(c, (TAG, c.commit), "no release build", downloaded=0)

    def test_musl_off_x86_64_stops_before_any_download(self):
        c = Case(platform=("Linux", "aarch64"))
        self.refused(c, (TAG, c.commit, "--musl"), "Linux x86_64 only", downloaded=0)

    def test_an_existing_destination_stops_before_any_download(self):
        c = Case()
        c.release()
        c.dest.mkdir()
        (c.dest / "mine").write_text("keep me")
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists already", r.stderr)
        self.assertEqual(c.downloads(), [])
        self.assertEqual((c.dest / "mine").read_text(), "keep me")
        self.assertFalse(c.ran.exists())

    def test_a_link_as_destination(self):
        c = Case()
        c.release()
        (c.home / "aip").symlink_to(c.root)
        r = c.run(TAG, c.commit, gh_auth=0, gh_attest=0)
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists already", r.stderr)

    def test_a_parent_others_can_write_to(self):
        c = Case()
        c.release()
        c.home.chmod(0o770)
        self.refused(c, (TAG, c.commit), "others can write", gh_auth=0, gh_attest=0, downloaded=0)

    def test_a_failed_download(self):
        c = Case()
        self.refused(c, (TAG, c.commit), "could not download", gh_auth=0, gh_attest=0)

    def test_sums_without_one_well_formed_record(self):
        for name, sums in (("missing", "0" * 64 + "  other.tar\n"),
                           ("twice", None),
                           ("malformed", "abc  agent-inbox-v9.8.7-linux-x86_64.tar\n")):
            with self.subTest(name):
                c = Case()
                d = c.release()
                if sums is None:
                    sums = f"{d}  agent-inbox-{TAG}-linux-x86_64.tar\n" * 2
                c.release(sums=sums)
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

    def test_an_archive_with_another_file(self):
        c = Case()
        c.release(archive=tar_bytes([("agent-inbox", PROGRAM.encode(), 0o755), ("THIRD-PARTY-NOTICES", b"n", 0o644),
                                     ("extra", b"x", 0o644)]))
        self.refused(c, (TAG, c.commit), "exactly two files", gh_auth=0, gh_attest=0)

    def test_the_clone_at_another_commit_or_tag(self):
        c = Case()
        c.release()
        self.refused(c, (TAG, "a" * 40), "is not at", gh_auth=0, gh_attest=0, downloaded=0)
        c2 = Case()
        c2.release()
        self.refused(c2, ("v1.2.3", c2.commit), "does not point at", gh_auth=0, gh_attest=0, downloaded=0)

    def test_bad_arguments(self):
        c = Case()
        self.refused(c, ("main", c.commit), "not a release tag", downloaded=0)
        self.refused(c, (TAG, "abc"), "full 40-character", downloaded=0)
        self.refused(c, (TAG, c.commit, "--digest", "xyz"), "64 lowercase", downloaded=0)


if __name__ == "__main__":
    unittest.main(verbosity=1)
