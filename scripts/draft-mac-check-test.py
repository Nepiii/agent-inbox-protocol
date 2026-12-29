"""Tests of the check of a draft's Mac program (docs/release-procedure.md, step 7):

- the plan job's check of a tag, in a small repository of its own;
- the release job's read-back, taken from .github/workflows/release.yml itself, and its refusal
  to make a second draft, against a stand-in for `gh` that serves synthetic records;
- scripts/draft-mac-check.py, with synthetic archives, as if on a Mac;
- that the automatic retry (macos-no-runner.yml) looks for neither the new job nor this case.

Nothing here reaches GitHub or needs a Mac. That the real program starts on a hosted Mac, and
that GitHub serves a draft as the stand-in does, only a real draft shows.

Run: python3 -I scripts/draft-mac-check-test.py
"""
import copy
import hashlib
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORKFLOW = (ROOT / ".github/workflows/release.yml").read_text()
RETRY = (ROOT / ".github/workflows/macos-no-runner.yml").read_text()
spec = importlib.util.spec_from_file_location("draft_mac_check", ROOT / "scripts/draft-mac-check.py")
mac = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mac)

REPO, TAG, COMMIT, TAG_OBJECT = "example-owner/example-repo", "v1.2.3", "c" * 40, "d" * 40
MAC = f"agent-inbox-{TAG}-macos-arm64.tar"
URL = f"https://example.invalid/{REPO}/releases/tag/untagged-0123"
CARGO = '[package]\nname = "agent-inbox"\nversion = "1.2.3"\nedition = "2021"\n\n[dependencies]\nversion = "9"\n'
PROGRAM = struct.pack("<4I", 0xFEEDFACF, 0x0100000C, 0, 2) + b"synthetic program"
A_MAC = ("Darwin", "arm64", False, "15.7")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def archive(entries=None, **changes):
    """The archive's bytes; `entries` are (name, mode, data), and changes go on the last one."""
    out = io.BytesIO()
    entries = entries or [("THIRD-PARTY-NOTICES", 0o644, b"notices\n"), ("agent-inbox", 0o755, PROGRAM)]
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for n, (name, mode, data) in enumerate(entries):
            info = tarfile.TarInfo(name)
            info.mode, info.size = mode, len(data)
            if n == len(entries) - 1:
                for key, value in changes.items():
                    setattr(info, key, value)
            tar.addfile(info, io.BytesIO(data if info.isreg() else b""))
    return out.getvalue()


def step(name):
    """The shell text of the release job's step with this name."""
    at = WORKFLOW.index(f"      - name: {name}\n")
    at = WORKFLOW.index("        run: |\n", at) + len("        run: |\n")
    lines = []
    for line in WORKFLOW[at:].split("\n"):
        if line and not line.startswith(" " * 10):
            break
        lines.append(line)
    return textwrap.dedent("\n".join(lines))


# The stand-in: answers from state.json by path; "then" replaces an answer from its second
# reading on. It writes down what it was asked, and refuses anything it does not know.
GH = """#!{python} -I
import json, os, pathlib, sys
here = pathlib.Path(os.environ["FAKE"])
state = json.loads((here / "state.json").read_text())
words = sys.argv[1:]
with open(here / "asked", "a") as out:
    out.write(json.dumps(words) + "\\n")
if words[:2] == ["release", "create"]:
    print(state["url"]); sys.exit(0)
path = [w for w in words if w.startswith("repos/")][0]
seen = [json.loads(l) for l in open(here / "asked")]
times = sum(path in w for w in seen)
answers = state["then"] if times > 1 and path in state["then"] else state["answers"]
if words[0] != "api" or path not in answers:
    sys.exit("HTTP 404")
if "/assets/" in path:
    if "Accept: application/octet-stream" not in words: sys.exit("not asked for the bytes")
    sys.stdout.buffer.write(bytes.fromhex(answers[path])); sys.exit(0)
if "--jq" in words:
    print("\\n".join(r["tag_name"] for r in answers[path][0])); sys.exit(0)
print(json.dumps(answers[path]))
"""


class ReadBack(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.at = pathlib.Path(self.folder.name)
        (self.at / "bin").mkdir()
        (self.at / "dist").mkdir()
        (self.at / "bin/gh").write_text(GH.replace("{python}", sys.executable))
        (self.at / "bin/gh").chmod(0o755)
        self.tar = archive()
        names = [f"agent-inbox-{TAG}-{p}.tar" for p in ("linux-aarch64", "linux-x86_64-musl", "linux-x86_64")] + [MAC]
        self.sums = "".join(f"{sha(self.tar) if n == MAC else 'a' * 64}  {n}\n" for n in names).encode()
        (self.at / "dist/SHA256SUMS").write_bytes(self.sums)
        assets = [{"id": 50 + i, "name": n, "state": "uploaded", "size": 5, "updated_at": "t"} for i, n in enumerate(names + ["SHA256SUMS"])]
        assets[3]["size"], assets[4]["size"] = len(self.tar), len(self.sums)
        self.draft = {"id": 77, "tag_name": TAG, "draft": True, "prerelease": False, "published_at": None, "html_url": URL, "assets": assets}
        self.answers = {
            "releases?per_page=100": [[{"id": 5, "tag_name": "v1.2.2"}, self.draft]],
            "releases/77": self.draft,
            f"git/ref/tags/{TAG}": {"ref": f"refs/tags/{TAG}", "object": {"type": "tag", "sha": TAG_OBJECT}},
            f"git/tags/{TAG_OBJECT}": {"object": {"type": "commit", "sha": COMMIT}},
            "releases/assets/53": self.tar.hex(),
            "releases/assets/54": self.sums.hex(),
        }
        self.then = {}

    def do(self, name, **env):
        full = lambda answers: {f"repos/{REPO}/{k}": v for k, v in answers.items()}
        (self.at / "state.json").write_text(json.dumps({"answers": full(self.answers), "then": full(self.then), "url": URL}))
        (self.at / "output").write_text("")
        (self.at / "asked").write_text("")
        return subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step(name)], cwd=self.at, capture_output=True, text=True, timeout=60, env={
            "PATH": f"{self.at}/bin:/usr/bin:/bin", "FAKE": str(self.at), "GITHUB_OUTPUT": str(self.at / "output"), "GH_TOKEN": "none",
            "REPO": REPO, "GH_REPO": REPO, "TAG": TAG, "COMMIT": COMMIT, "MACOS": sha(self.tar), "DRAFT_URL": URL, **env})

    def back(self, **env):
        shutil.rmtree(self.at / "back", ignore_errors=True)  # each run has a fresh machine
        return self.do("Read the draft back", **env)

    def refused(self, why, **env):
        done = self.back(**env)
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertIn(why, done.stderr)
        self.assertEqual((self.at / "output").read_text(), "")

    def test_the_drafts_own_bytes_are_handed_on(self):
        done = self.back()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((self.at / "output").read_text(), "draft=77\nasset=53\n")
        self.assertEqual((self.at / "back" / MAC).read_bytes(), self.tar)
        self.assertEqual((self.at / "back/SHA256SUMS").read_bytes(), self.sums)
        asked = (self.at / "asked").read_text()
        for word in ("POST", "PATCH", "DELETE", "PUT", "create", "latest", "--method", "-X"):
            self.assertNotIn(f'"{word}"', asked)

    def test_a_missing_or_added_file(self):
        gone = self.draft["assets"].pop(3)
        self.refused("not the five expected")
        self.draft["assets"] += [gone, {**gone, "id": 99}]
        self.refused("not the five expected")

    def test_a_file_changed_in_the_draft(self):
        other = archive([("THIRD-PARTY-NOTICES", 0o644, b"noticeS\n"), ("agent-inbox", 0o755, PROGRAM)])
        self.assertEqual(len(other), len(self.tar))
        self.answers["releases/assets/53"] = other.hex()
        self.refused("not what its build job made")
        self.answers["releases/assets/53"] = self.tar[:-1].hex()
        self.refused("another size")

    def test_other_sums_in_the_draft(self):
        self.answers["releases/assets/54"] = self.sums.replace(b"a" * 64, b"b" * 64).hex()
        self.refused("not the file this job wrote")

    def test_a_draft_that_changes_while_it_is_read(self):
        self.then["releases/77"] = copy.deepcopy(self.draft)
        self.then["releases/77"]["assets"][3]["id"] = 98
        self.refused("changed while it was read")

    def test_another_release(self):
        for key, value, why in (("draft", False, "not a draft"), ("tag_name", "v1.2.4", "another tag"), ("html_url", URL + "4", "not the one this job made")):
            kept, self.draft[key] = self.draft[key], value
            self.answers["releases?per_page=100"] = [[{"id": 77, "tag_name": TAG}]]
            self.refused(why)
            self.draft[key] = kept
        self.answers["releases?per_page=100"] = [[self.draft], [{"id": 78, "tag_name": TAG}]]
        self.refused("2 releases for the tag")
        self.answers["releases?per_page=100"] = [[]]
        self.refused("0 releases for the tag")

    def test_a_candidate_is_a_pre_release_and_nothing_else_is(self):
        make = "Draft release (not public until published by hand)"
        for tag, said in ((TAG, "false"), (TAG + "-rc.4", "true")):
            done = self.do(make, TAG=tag)
            self.assertEqual(done.returncode, 0, done.stderr)
            [asked] = [json.loads(line) for line in (self.at / "asked").read_text().splitlines()]
            self.assertEqual(asked[:3], ["release", "create", tag])
            self.assertEqual([w for w in asked if "prerelease" in w], [f"--prerelease={said}"])
            self.assertIn("--draft", asked)
        why = "a candidate must be marked"
        for value in (True, None, "false"):
            self.draft["prerelease"] = value
            self.refused(why)
        # The same draft for a candidate's tag: refused until it is marked, then handed on.
        tag = TAG + "-rc.4"
        self.draft["tag_name"] = tag
        for asset in self.draft["assets"]:
            asset["name"] = asset["name"].replace(TAG, tag)
        sums = self.sums.replace(TAG.encode(), tag.encode())
        (self.at / "dist/SHA256SUMS").write_bytes(sums)
        self.draft["assets"][4]["size"] = len(sums)
        self.answers["releases/assets/54"] = sums.hex()
        self.answers[f"git/ref/tags/{tag}"] = {"ref": f"refs/tags/{tag}", "object": {"type": "tag", "sha": TAG_OBJECT}}
        self.draft["prerelease"] = False
        self.refused(why, TAG=tag)
        self.draft["prerelease"] = True
        done = self.back(TAG=tag)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((self.at / "output").read_text(), "draft=77\nasset=53\n")

    def test_a_file_not_fully_uploaded(self):
        self.draft["assets"][3]["state"] = "starter"
        self.refused("not fully uploaded")

    def test_a_moved_or_plain_tag(self):
        self.answers[f"git/tags/{TAG_OBJECT}"]["object"]["sha"] = "e" * 40
        self.refused("not on the built commit")
        self.answers[f"git/ref/tags/{TAG}"]["object"]["type"] = "commit"
        self.refused("not an annotated tag")

    def test_another_build_digest_or_no_answer(self):
        self.refused("not what its build job made", MACOS="0" * 64)
        del self.answers["releases/assets/53"]
        self.refused("could not be read")

    def test_one_draft_and_never_a_second(self):
        guard, make = "No release or draft for this tag yet", "Draft release (not public until published by hand)"
        self.answers["releases?per_page=100"] = [[{"id": 5, "tag_name": "v1.2.2"}, {"id": 6, "tag_name": TAG + "-rc.1"}]]
        done = self.do(guard)
        self.assertEqual(done.returncode, 0, done.stderr)
        done = self.do(make)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((self.at / "output").read_text(), f"url={URL}\n")
        self.answers["releases?per_page=100"][0].append({"id": 77, "tag_name": TAG})
        done = self.do(guard)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("already", done.stderr)
        del self.answers["releases?per_page=100"]
        done = self.do(guard)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("could not be read", done.stderr)
        # It is the job's first step: before anything is attested or drafted.
        job = WORKFLOW[WORKFLOW.index("\n  release:\n"):]
        self.assertEqual(re.search(r"^      - name: (.*)$", job, re.M)[1], guard)


class ThePlan(unittest.TestCase):
    """The plan job's own step, in a small repository with the check in it."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.at = pathlib.Path(folder.name)
        (self.at / "scripts").mkdir()
        (self.at / "docs/releases").mkdir(parents=True)
        shutil.copy(ROOT / "scripts/draft-mac-check.py", self.at / "scripts")
        (self.at / "Cargo.toml").write_text(CARGO)
        # Notes for every tag of these tests: a refusal is never for missing notes.
        self.tags = ("v1.2.3", "v1.2.3-rc.4", "v1.2.4", "v1.2.4-rc.1", "v1.2.3-beta", "v1.2.3-rc", "v1.2.3-rc.1.2", "v1.2", "v1.2.3.4")
        for tag in self.tags:
            (self.at / f"docs/releases/{tag}.md").write_text("Synthetic notes.\n")
        self.git("init", "-q")
        self.git("add", ".")
        self.git("commit", "-q", "-m", "synthetic")
        self.commit = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", self.commit)
        for tag in self.tags:
            self.git("tag", "-a", tag, "-m", "synthetic")

    def git(self, *words):
        return subprocess.run(["git", "-c", "user.name=synthetic", "-c", "user.email=synthetic@example.invalid", *words], cwd=self.at,
                              check=True, capture_output=True, text=True, env=self.env()).stdout.strip()

    def env(self):
        return {"PATH": "/usr/bin:/bin", "HOME": str(self.at), "GIT_CONFIG_NOSYSTEM": "1"}

    def plan(self, tag):
        out = self.at / ".git/output"
        out.write_text("")
        done = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step("Plan")], cwd=self.at, capture_output=True, text=True, timeout=60,
                              env={**self.env(), "EVENT": "push", "REF_TYPE": "tag", "REF_NAME": tag, "COMMIT": self.commit, "GITHUB_OUTPUT": str(out)})
        return done, out.read_text()

    def test_a_tag_the_drafts_check_would_refuse_is_refused_before_anything_is_built(self):
        for tag in self.tags:
            done, out = self.plan(tag)
            if tag in ("v1.2.3", "v1.2.3-rc.4"):
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual(out, f"commit={self.commit}\ntag={tag}\nrelease=true\n")
                self.assertEqual(mac.version_for(tag, CARGO), "1.2.3")
                continue
            self.assertNotEqual(done.returncode, 0, tag)
            self.assertIn("refusing", done.stderr)
            self.assertEqual(out, "")
            with self.assertRaises(mac.Wrong):
                mac.version_for(tag, CARGO)


class OnTheMac(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.at = pathlib.Path(folder.name)
        self.said = {"program": "agent-inbox", "platform": "macos", "version": "1.2.3", "commands": []}
        self.ran = []

    def check(self, tar=None, sums=None, built=None, tag=TAG, cargo=CARGO, machine=A_MAC, help_json=None):
        tar = archive() if tar is None else tar
        name = f"agent-inbox-{tag}-macos-arm64.tar"
        (self.at / name).write_bytes(tar)
        (self.at / "SHA256SUMS").write_text(f"{sha(tar)}  {name}\n" if sums is None else sums)

        def start(program, words, home):
            self.assertEqual(oct(program.stat().st_mode & 0o777), "0o755")
            self.assertEqual(oct(home.parent.stat().st_mode & 0o777), "0o700")
            self.assertEqual(list(home.iterdir()), [])
            self.ran.append(words)
            return (help_json or json.dumps(self.said).encode()) if "--json" in words else b"Usage: agent-inbox setup\n"
        return mac.check(self.at, tag, built or sha(tar), cargo, machine, start)

    def refused(self, why, ran=0, **how):
        self.ran = []
        with self.assertRaisesRegex(mac.Wrong, why):
            self.check(**how)
        self.assertEqual(len(self.ran), ran)

    def test_the_right_program(self):
        lines = self.check()
        self.assertEqual(self.ran, [["--help"], ["--help", "--json"]])
        self.assertIn("on hosted macOS 15.7 arm64: the program from the draft starts and says version 1.2.3", lines)
        self.check(tag="v1.2.3-rc.4")

    def test_a_wrong_hash_before_anything_is_unpacked(self):
        self.refused("not what its build job made", built="0" * 64)
        self.refused("not what its build job made", built="0" * 64, tar=b"not an archive")
        self.refused("SHA-256 is not one", built="0" * 63)
        self.refused("another SHA-256", sums=f"{'0' * 64}  {MAC}\n")
        line = f"{sha(archive())}  {MAC}\n"
        self.refused("2 lines", sums=line * 2)
        self.refused("0 lines", sums=line.replace("macos", "linux"))
        self.refused("another form", sums=line + "note\n")
        self.refused("line end", sums=line.strip())

    def test_a_wrong_version(self):
        self.said["version"] = "1.2.2"
        self.refused("version '1.2.2'", ran=2)
        self.refused("Cargo.toml's version", tag="v1.2.4")
        self.refused("Cargo.toml's version", cargo=CARGO.replace("[package]", "[other]"))
        self.refused("the tag is not", tag="v1.2.3-beta")

    def test_another_program_or_no_strict_json(self):
        good = json.dumps(self.said)
        for said in ("", "[]", good + "{}", good[:-1] + ', "version": "1.2.3"}', good.replace("[]", "NaN"), '"agent-inbox"'):
            self.refused("not strict JSON|not one object", ran=2, help_json=said.encode() or b" ")
        self.said["platform"] = "linux"
        self.refused("platform 'linux'", ran=2)

    def test_a_file_replaced_after_it_was_hashed_changes_nothing(self):
        other = archive([("THIRD-PARTY-NOTICES", 0o644, b"other\n"), ("agent-inbox", 0o755, PROGRAM + b"other")])
        path, started, listed = self.at / MAC, [], mac.listed

        def start(program, words, home):
            started.append(program.read_bytes())
            return json.dumps(self.said).encode() if "--json" in words else b"agent-inbox"

        def in_place():
            path.write_bytes(other)

        def by_name():
            (self.at / "other").write_bytes(other)
            os.replace(self.at / "other", path)
        self.addCleanup(setattr, mac, "listed", listed)
        for replace in (in_place, by_name):
            path.write_bytes(archive())
            (self.at / "SHA256SUMS").write_text(f"{sha(archive())}  {MAC}\n")
            # The sums are looked at after the archive was hashed and before it is unpacked.
            mac.listed = lambda *words: (replace(), listed(*words))[1]
            mac.check(self.at, TAG, sha(archive()), CARGO, A_MAC, start)
            self.assertEqual(path.read_bytes(), other)
        self.assertEqual(started, [PROGRAM] * 4)

    def test_a_missing_file(self):
        self.check()
        (self.at / MAC).unlink()
        with self.assertRaisesRegex(mac.Wrong, "missing"):
            mac.check(self.at, TAG, "0" * 64, CARGO, A_MAC)
        (self.at / MAC).symlink_to(self.at / "SHA256SUMS")
        with self.assertRaisesRegex(mac.Wrong, "not a plain file"):
            mac.check(self.at, TAG, "0" * 64, CARGO, A_MAC)

    def test_an_archive_of_another_shape(self):
        notices, program = ("THIRD-PARTY-NOTICES", 0o644, b"n"), ("agent-inbox", 0o755, PROGRAM)
        for entries in ([program, notices], [notices, ("../agent-inbox", 0o755, PROGRAM)], [notices, ("agent-inbox", 0o4755, PROGRAM)]):
            self.refused("the archive's entry", tar=archive(entries))
        self.refused("one|entries, not two", tar=archive([notices]))
        self.refused("more than two", tar=archive([notices, program, ("x", 0o644, b"")]))
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.DIRTYPE):
            self.refused("the archive's entry 2", tar=archive(type=kind, linkname="THIRD-PARTY-NOTICES", size=0))
        self.refused("cannot be read", tar=b"not an archive" * 100)

    def test_a_program_for_another_machine(self):
        for start in (b"\x7fELF" + b"\0" * 20, struct.pack(">4I", 0xCAFEBABE, 2, 0, 0), struct.pack("<4I", 0xFEEDFACF, 0x01000007, 3, 2), b""):
            self.refused("arm64 only|too short", tar=archive([("THIRD-PARTY-NOTICES", 0o644, b"n"), ("agent-inbox", 0o755, start)]))

    def test_another_machine(self):
        for machine in (("Linux", "aarch64", False, ""), ("Darwin", "x86_64", False, "15"), ("Darwin", "arm64", True, "15")):
            self.refused("not a Mac", machine=machine)

    def test_how_it_is_started(self):
        def program(text):
            path = self.at / "program"
            path.write_text("#!/bin/sh\n" + text)
            path.chmod(0o755)
            return path
        os.environ["SECRET_OF_THE_JOB"] = "synthetic"
        said = mac.run(program('env; pwd; echo "$@"; cat'), ["--help", "--json"], self.at).decode()
        self.assertNotIn("SECRET_OF_THE_JOB", said)
        self.assertIn(f"HOME={self.at}\n", said)
        self.assertIn("\n--help --json\n", said)
        with self.assertRaisesRegex(mac.Wrong, "ended with 3"):
            mac.run(program("exit 3"), ["--help"], self.at)
        kept, mac.SECONDS = mac.SECONDS, 0.2
        try:
            with self.assertRaisesRegex(mac.Wrong, "did not end"):
                mac.run(program("exec sleep 5"), ["--help"], self.at)
        finally:
            mac.SECONDS = kept


class TheWorkflow(unittest.TestCase):
    def test_the_job_on_the_mac_may_only_read_and_the_retry_leaves_it(self):
        job = WORKFLOW[WORKFLOW.index("  draft-on-mac:\n"):]
        self.assertIn("    permissions:\n      contents: read\n    steps:\n", job)
        for word in ("write", "secrets.", "github.token", "GH_TOKEN"):
            self.assertNotIn(word, job)
        self.assertIn("    if: needs.plan.outputs.release == 'true'\n", job)
        names = re.findall(r"^    name: (.*)$", WORKFLOW, re.M)
        for prefix in ("macos arm64 (", "release ("):
            self.assertIn(f'"{prefix}"', RETRY)
            self.assertEqual(sum(n.startswith(prefix) for n in names), 1)


if __name__ == "__main__":
    unittest.main()
