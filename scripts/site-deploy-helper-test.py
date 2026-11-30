#!/usr/bin/env python3
"""Tests for deploy/aip-site-deploy against local fakes: GitHub (repository, main, Git commits
and trees, commit pull requests, raw files), the Cloudflare API from site-deploy-test.py, and an
`infisical` stand-in, all local, with synthetic credentials. Run inside the loopback-only
boundary in CI:
    scripts/loopback-only.sh python3 -I scripts/site-deploy-helper-test.py
"""
import contextlib
import hashlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS.parent


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


helper = load("aip_site_deploy", REPO_ROOT / "deploy" / "aip-site-deploy")
fakes = load("site_deploy_test", SCRIPTS / "site-deploy-test.py")
FakeCloudflare, TOKEN, ACCOUNT, SITE = fakes.FakeCloudflare, fakes.TOKEN, fakes.ACCOUNT, fakes.SITE
REPO, REPO_ID, TEAM_ID, OUTSIDER_ID, FORK_ID = "Nepiii/agent-inbox-protocol", 1475856590, 117275089, 4242, 999
INFISICAL_TOKEN = "aip-test-infisical-" + "4be1c07d"   # synthetic
MANIFEST = json.dumps({rel: hashlib.sha256(d).hexdigest() for rel, d in SITE.items()}).encode()
WORKER = (SCRIPTS / "site-worker.mjs").read_bytes()


def sha(label):
    return hashlib.sha1(label.encode()).hexdigest()


BASE, C1, C2, C3 = sha("baseline"), sha("c1"), sha("c2"), sha("c3")   # main: BASE <- C1 <- C2 (head)


def blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


class FakeGitHub(http.server.BaseHTTPRequestHandler):
    """A repository whose main is a chain of commits, each with a tree holding the manifest and the
    Worker module, and each the squash merge of a team pull request unless a test changes it."""
    requests, redirect, rate_limited = [], False, False
    repo, commits, head, pulls, trees, raw = {}, {}, None, {}, {}, {}

    @classmethod
    def reset(cls):
        cls.requests, cls.redirect, cls.rate_limited = [], False, False
        cls.repo = {"id": REPO_ID, "full_name": REPO}
        cls.commits, cls.pulls, cls.trees, cls.raw = {}, {}, {}, {}
        parent = None
        for number, commit in enumerate((BASE, C1, C2), 50):
            cls.add_commit(commit, [parent] if parent else [], number)
            parent = commit
        cls.head = C2

    @classmethod
    def add_commit(cls, commit, parents, number, manifest=MANIFEST, worker=WORKER):
        tree = sha("tree " + commit)
        cls.commits[commit] = {"sha": commit, "parents": [{"sha": p} for p in parents], "tree": {"sha": tree}}
        cls.trees[tree] = {"sha": tree, "truncated": False, "tree": [
            {"path": "site", "type": "tree", "mode": "040000", "sha": sha("site " + commit)},
            {"path": helper.MANIFEST_PATH, "type": "blob", "mode": "100644", "sha": blob_id(manifest)},
            {"path": helper.WORKER_PATH, "type": "blob", "mode": "100644", "sha": blob_id(worker)}]}
        cls.raw[(commit, helper.MANIFEST_PATH)] = manifest
        cls.raw[(commit, helper.WORKER_PATH)] = worker
        cls.pulls[commit] = [pr(number, commit)]

    def log_message(self, *args):
        pass

    def send(self, status, body=b"", headers=()):
        self.send_response(status)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        cls = FakeGitHub
        cls.requests.append(self.path)
        if cls.redirect:
            return self.send(302, headers=[("Location", "http://127.0.0.1:9/elsewhere")])
        if cls.rate_limited:
            return self.send(403, b'{"message": "API rate limit exceeded"}',
                             [("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1796025600")])
        api = f"/repos/{REPO}"
        body = None
        if self.path == api:
            body = cls.repo
        elif self.path == f"{api}/git/ref/heads/main":
            body = {"ref": "refs/heads/main", "object": {"type": "commit", "sha": cls.head}}
        elif self.path.startswith(f"{api}/git/commits/"):
            body = cls.commits.get(self.path.rsplit("/", 1)[1])
        elif self.path.startswith(f"{api}/git/trees/") and self.path.endswith("?recursive=1"):
            body = cls.trees.get(self.path.rsplit("/", 1)[1].split("?")[0])
        elif self.path.startswith(f"{api}/commits/") and self.path.endswith("/pulls?per_page=100"):
            body = cls.pulls.get(self.path.split("/")[5])
        elif self.path.startswith(f"/{REPO}/"):
            commit, _, path = self.path[len(REPO) + 2:].partition("/")
            data = cls.raw.get((commit, path))
            if data is not None:
                return self.send(200, data)
        if body is None:
            return self.send(404, b'{"message": "Not Found"}')
        self.send(200, json.dumps(body).encode())


def pr(number, merge_commit, user_id=TEAM_ID, head_repo=REPO_ID, base_ref="main", base_repo=REPO_ID, merged=True):
    return {"number": number, "merged_at": "2026-11-30T08:00:00Z" if merged else None, "merge_commit_sha": merge_commit,
            "user": {"login": "Nepiii" if user_id == TEAM_ID else "outsider", "id": user_id},
            "base": {"ref": base_ref, "repo": {"id": base_repo}},
            "head": {"ref": "topic", "repo": {"id": head_repo} if head_repo else None}}


def tar_of(files, extra=None, trailer=b""):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as archive:
        for rel, data in files.items():
            info = tarfile.TarInfo("./" + rel)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        for info, data in extra or []:
            archive.addfile(info, io.BytesIO(data) if data is not None else None)
    return buf.getvalue() + trailer


class HelperTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.lib = self.tmp / "lib"
        (self.lib / "scripts").mkdir(parents=True)
        shutil.copy(SCRIPTS / "site-deploy.py", self.lib / "scripts" / "site-deploy.py")
        self.state = self.tmp / "state"
        self.state.mkdir(mode=0o700)
        token_file = self.state / "infisical-token"
        token_file.write_text(INFISICAL_TOKEN + "\n")
        token_file.chmod(0o600)
        self.set_state(None, None)
        # the infisical stand-in: checks its token, records its environment, prints one value
        self.secrets = {"CLOUDFLARE_API_TOKEN": TOKEN, "CLOUDFLARE_ACCOUNT_ID": ACCOUNT}
        (self.tmp / "secrets.json").write_text(json.dumps(self.secrets))
        self.infisical = self.tmp / "infisical"
        self.infisical.write_text(f"""#!{sys.executable} -I
import json, os, sys
open({str(self.tmp / 'infisical.log')!r}, 'a').write(json.dumps({{'argv': sys.argv[1:], 'env': sorted(os.environ)}}) + '\\n')
if os.environ.get('INFISICAL_TOKEN') != {INFISICAL_TOKEN!r}: sys.exit(1)
print(json.load(open({str(self.tmp / 'secrets.json')!r}))[sys.argv[3]])
""")
        self.infisical.chmod(0o700)
        self.config = self.tmp / "aip-site-deploy.json"
        self.write_config()
        FakeGitHub.reset()
        FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.fail = [], set(), None
        FakeCloudflare.extra_bucket_hash = FakeCloudflare.redirect_to = None
        self.gh, gh_origin = fakes.serve(FakeGitHub)
        self.cf, cf_origin = fakes.serve(FakeCloudflare)
        self.kw = {"config": self.config, "lib": self.lib, "state": self.state, "github_api": gh_origin,
                   "github_raw": gh_origin, "cloudflare_api": cf_origin + "/client/v4", "infisical": str(self.infisical),
                   "uid": os.geteuid(), "config_owner": os.geteuid()}

    def tearDown(self):
        self.gh.shutdown()
        self.cf.shutdown()

    def write_config(self, **changes):
        config = {"repo": REPO, "repo_id": REPO_ID, "team_user_ids": [TEAM_ID], "baseline_commit": BASE,
                  "uploader_sha256": hashlib.sha256((self.lib / "scripts" / "site-deploy.py").read_bytes()).hexdigest(),
                  "infisical": {"project_id": "synthetic-project", "environment": "dev", "path": "/site-deploy"}, **changes}
        self.config.write_text(json.dumps(config))
        self.config.chmod(0o644)

    def set_state(self, confirmed, pending):
        helper.write_state(self.state, confirmed, pending)

    def get_state(self):
        return json.loads((self.state / "state.json").read_text())

    def infisical_calls(self):
        log = self.tmp / "infisical.log"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def run_helper(self, stdin, **overrides):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                helper.run(io.BytesIO(stdin), **{**self.kw, **overrides})
                code = 0
            except helper.Refused as exc:
                code = 1
                print(str(exc), file=sys.stderr)
            except helper.Failed as exc:
                code = 2
                print(str(exc), file=sys.stderr)
            except helper.Held as exc:
                code = 3
                print(str(exc), file=sys.stderr)
        text = out.getvalue() + err.getvalue()
        for secret in (TOKEN, ACCOUNT, INFISICAL_TOKEN, fakes.UPLOAD_JWT, fakes.COMPLETION_JWT, "bad upload jwt"):
            self.assertNotIn(secret, text)
        return code, text

    def refused(self, stdin, needle, credentials_read=False, **overrides):
        before = self.get_state()
        code, text = self.run_helper(stdin, **overrides)
        self.assertEqual(code, 1, text)
        self.assertIn(needle, text)
        self.assertEqual(FakeCloudflare.requests, [])            # Cloudflare never contacted
        if not credentials_read:
            self.assertEqual(self.infisical_calls(), [])         # no credential fetched
        self.assertEqual(self.get_state(), before)               # state unchanged
        return text

    def body(self, commit=C2, **tar):
        return commit.encode() + b"\n" + tar_of(SITE, **tar)

    def published_message(self):
        m, p, auth, headers, body = next(r for r in FakeCloudflare.requests if r[0] == "PUT")
        form = fakes.parse_form(headers, body)
        return json.loads(form["metadata"][1]), form["worker.mjs"][1]

    # ------------------------------------------------------------ the normal path

    def test_first_publication_of_the_baseline(self):
        code, text = self.run_helper(self.body(BASE))
        self.assertEqual(code, 0, text)
        self.assertEqual(self.get_state(), {"version": 1, "confirmed": BASE, "pending": None})
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST", "POST", "POST", "POST", "PUT"])
        self.assertFalse(any("/domains" in p or "/routes" in p for m, p, *_ in FakeCloudflare.requests))
        metadata, worker = self.published_message()
        self.assertEqual(metadata["annotations"], {"workers/message": f"aip-site-deploy {BASE}"})
        self.assertEqual(worker, WORKER)    # the Worker module fetched at the target, blob-verified
        calls = self.infisical_calls()
        self.assertEqual([c["argv"][2] for c in calls], ["CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID"])
        self.assertIn("/site-deploy", calls[0]["argv"])
        for call in calls:  # the stand-in saw an explicit, minimal environment
            self.assertLessEqual(set(call["env"]), {"PATH", "LANG", "HOME", "INFISICAL_TOKEN", "INFISICAL_DISABLE_TELEMETRY",
                                                    "INFISICAL_DISABLE_UPDATE_CHECK", "LC_CTYPE"})

    def test_a_newer_commit_after_checking_every_commit_since(self):
        self.set_state(BASE, None)
        code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 0, text)
        self.assertIn("pull request #51, opened by team member Nepiii", text)
        self.assertIn("pull request #52, opened by team member Nepiii", text)
        self.assertEqual(self.get_state()["confirmed"], C2)
        self.assertIn(f"/repos/{REPO}/commits/{C1}/pulls?per_page=100", FakeGitHub.requests)
        # a commit before the head can be the target; commits after it are walked, not required
        self.set_state(BASE, None)
        FakeCloudflare.requests = []
        code, text = self.run_helper(self.body(C1))
        self.assertEqual(code, 0, text)
        self.assertEqual(self.get_state()["confirmed"], C1)

    def test_the_deployed_commit_again_is_a_no_op(self):
        self.set_state(C2, None)
        code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 0, text)
        self.assertIn("already the deployed commit", text)
        self.assertEqual((FakeGitHub.requests, FakeCloudflare.requests, self.infisical_calls()), ([], [], []))

    # ------------------------------------------------------------ no rollback

    def test_nothing_older_than_the_deployed_commit(self):
        self.set_state(C2, None)
        self.refused(self.body(C1), "is not on main's first-parent history after the deployed commit")
        self.refused(self.body(BASE), "is not on main's first-parent history after the deployed commit")
        self.refused(self.body(sha("not on main")), "is not on main's first-parent history after the deployed commit")

    def test_deployed_commit_off_main_or_too_far_back(self):
        self.set_state(sha("a commit main never had"), None)
        self.refused(self.body(C2), "does not contain the deployed commit")
        self.set_state(BASE, None)
        with mock.patch.object(helper, "MAX_WALK", 1):
            self.refused(self.body(C2), "an owner rebaseline is needed")
        with mock.patch.object(helper, "MAX_RANGE", 1):
            self.refused(self.body(C2), "at most 1 are checked in one run")

    # ------------------------------------------------------------ provenance

    def test_every_commit_since_must_be_a_team_squash_merge(self):
        self.set_state(BASE, None)
        cases = {
            "outsider": ([pr(51, C1, user_id=OUTSIDER_ID)], "was opened outside the team"),
            "fork": ([pr(51, C1, head_repo=FORK_ID)], "came from a fork"),
            "deleted fork": ([pr(51, C1, head_repo=None)], "came from a fork"),
            "other base": ([pr(51, C1, base_ref="release")], "was not merged into main of this repository"),
            "other repo": ([pr(51, C1, base_repo=FORK_ID)], "was not merged into main of this repository"),
            "direct push": ([], "did not come in through exactly one merged pull request"),
            "only unrelated": ([pr(77, sha("elsewhere"))], "did not come in through exactly one merged pull request"),
            "not merged": ([pr(51, C1, merged=False)], "did not come in through exactly one merged pull request"),
            "two claim it": ([pr(51, C1), pr(53, C1)], "did not come in through exactly one merged pull request"),
            "incomplete page": ([pr(51, C1)] + [pr(100 + i, sha(f"x{i}")) for i in range(99)], "could not be read completely"),
        }
        for name, (pulls, needle) in cases.items():
            with self.subTest(name=name):
                FakeGitHub.pulls[C1] = pulls
                self.refused(self.body(C2), needle)
        # an unrelated association next to the real one is ignored: provenance is the merge commit's own pull request
        FakeGitHub.pulls[C1] = [pr(77, sha("elsewhere"), user_id=OUTSIDER_ID), pr(51, C1)]
        code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 0, text)

    def test_an_outside_pull_request_blocks_every_later_release(self):
        self.set_state(BASE, None)
        FakeGitHub.pulls[C1] = [pr(51, C1, user_id=OUTSIDER_ID)]
        FakeGitHub.add_commit(C3, [C2], 53)     # a later team port or revert does not clear it
        FakeGitHub.head = C3
        self.refused(self.body(C3), f"commit {C1}: pull request #51 was opened outside the team")

    def test_merge_commits_are_refused(self):
        self.set_state(BASE, None)
        FakeGitHub.commits[C2]["parents"].append({"sha": sha("side branch")})
        self.refused(self.body(C2), "has 2 parents; only squash-merged commits are deployed")

    def test_wrong_repository_and_malformed_records(self):
        FakeGitHub.repo = {"id": FORK_ID, "full_name": REPO}
        self.refused(self.body(C2), "configured repository under its configured ID")
        FakeGitHub.reset()
        FakeGitHub.commits[C2]["sha"] = C1
        self.refused(self.body(C2), f"GitHub's record of commit {C2} is malformed")

    # ------------------------------------------------------------ data from the target

    def test_manifest_and_worker_must_match_the_target_tree(self):
        self.set_state(BASE, None)
        FakeGitHub.raw[(C2, helper.WORKER_PATH)] = b"// swapped worker\n"
        self.refused(self.body(C2), "scripts/site-worker.mjs fetched at the target does not match the target's Git tree")
        FakeGitHub.reset()
        FakeGitHub.trees[sha("tree " + C2)]["truncated"] = True
        self.refused(self.body(C2), "could not be read completely")
        FakeGitHub.reset()
        FakeGitHub.trees[sha("tree " + C2)]["tree"][1]["mode"] = "120000"   # a symlink, not a file
        self.refused(self.body(C2), "has no regular file site/dist-manifest.json")
        FakeGitHub.reset()
        bad = b'{"index.html": "not a digest"}'
        FakeGitHub.add_commit(C2, [C1], 52, manifest=bad)
        self.refused(self.body(C2), "not a valid reviewed manifest")

    def test_github_failures_refuse_before_anything_else(self):
        FakeGitHub.rate_limited = True
        self.refused(self.body(C2), "GitHub rate limit reached; retry after 2026-11-30")
        FakeGitHub.rate_limited, FakeGitHub.redirect = False, True
        self.refused(self.body(C2), "redirect (HTTP 302); not followed")
        FakeGitHub.redirect = False
        with mock.patch.object(helper, "MAX_REQUESTS", 3):
            self.refused(self.body(C2), "more than 3 GitHub requests")
        self.refused(self.body(C2), "could not be reached over verified TLS",
                     github_api="http://127.0.0.1:9", github_raw="http://127.0.0.1:9")

    # ------------------------------------------------------------ state, lock and held attempts

    def test_state_must_exist_and_be_well_formed(self):
        (self.state / "state.json").unlink()
        code, text = self.run_helper(self.body(BASE))
        self.assertEqual(code, 1, text)
        self.assertIn("created only by the installer", text)
        self.assertEqual((FakeGitHub.requests, FakeCloudflare.requests), ([], []))
        (self.state / "state.json").write_text('{"version": 1, "confirmed": "main", "pending": null}')
        (self.state / "state.json").chmod(0o600)
        self.assertEqual(self.run_helper(self.body(BASE))[0], 1)
        self.set_state(None, None)
        (self.state / "state.json").chmod(0o644)
        code, text = self.run_helper(self.body(BASE))
        self.assertIn("private regular file", text)

    def test_one_run_at_a_time(self):
        import fcntl
        fd = os.open(self.state / "lock", os.O_RDWR | os.O_CREAT, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            self.refused(self.body(C2), "another deploy is running")
            self.assertEqual(FakeGitHub.requests, [])
        finally:
            os.close(fd)
        self.assertEqual(self.run_helper(self.body(BASE))[0], 0)

    def test_unknown_outcome_holds_until_resolved(self):
        self.set_state(BASE, None)
        for fail in ("script", "script-drop"):        # a 5xx, or no answer after the request was sent
            with self.subTest(fail=fail):
                self.set_state(BASE, None)
                FakeCloudflare.requests, FakeCloudflare.fail = [], fail
                code, text = self.run_helper(self.body(C2))
                self.assertEqual(code, 3, text)
                self.assertIn("is unknown, so the attempt stays pending", text)
                self.assertEqual(self.get_state(), {"version": 1, "confirmed": BASE, "pending": C2})
        FakeCloudflare.fail, FakeCloudflare.requests, FakeGitHub.requests = None, [], []
        (self.tmp / "infisical.log").unlink()
        # while held: every deploy refuses, even of a newer or the same commit
        self.refused(self.body(C2), f"an earlier attempt for {C2} is held")
        # RESOLVE only for the held commit, and it only raises the confirmed commit
        self.refused(b"RESOLVE " + C1.encode() + b"\n", f"there is no held attempt for commit {C1}")
        self.refused(b"RESOLVE " + C2.encode() + b"\nextra", "RESOLVE takes nothing after its line")
        code, text = self.run_helper(b"RESOLVE " + C2.encode() + b"\n")
        self.assertEqual(code, 0, text)
        self.assertEqual(self.get_state(), {"version": 1, "confirmed": C2, "pending": None})
        self.assertEqual((self.infisical_calls(), FakeCloudflare.requests, FakeGitHub.requests), ([], [], []))
        self.refused(b"RESOLVE " + C2.encode() + b"\n", f"there is no held attempt for commit {C2}")

    def test_resolve_cannot_raise_the_floor_to_an_unchecked_commit(self):
        """The pending record is written only after every provenance, data, tar and credential
        check passed, so a refused target is never pending and RESOLVE refuses it."""
        self.set_state(BASE, None)
        refusals = {
            "outsider": (lambda: FakeGitHub.pulls.__setitem__(C1, [pr(51, C1, user_id=OUTSIDER_ID)]), self.body(C2)),
            "swapped worker": (lambda: FakeGitHub.raw.__setitem__((C2, helper.WORKER_PATH), b"// swapped\n"), self.body(C2)),
            "tar mismatch": (lambda: None, C2.encode() + b"\n" + tar_of({**SITE, "index.html": b"changed"})),
            "credentials": (lambda: (self.state / "infisical-token").chmod(0o640), self.body(C2)),
        }
        for name, (break_it, stdin) in refusals.items():
            with self.subTest(name=name):
                FakeGitHub.reset()
                (self.state / "infisical-token").chmod(0o600)
                break_it()
                code, text = self.run_helper(stdin)
                self.assertEqual(code, 1, text)
                self.assertEqual(self.get_state(), {"version": 1, "confirmed": BASE, "pending": None})
                self.assertEqual(self.run_helper(b"RESOLVE " + C2.encode() + b"\n")[0], 1)
                self.assertEqual(self.get_state()["confirmed"], BASE)
        self.assertEqual(FakeCloudflare.requests, [])

    def test_definite_refusals_leave_nothing_pending(self):
        self.set_state(BASE, None)
        FakeCloudflare.fail = "script-400"
        code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 2, text)
        self.assertIn("nothing was published and the deployment state is unchanged", text)
        self.assertEqual(self.get_state(), {"version": 1, "confirmed": BASE, "pending": None})
        FakeCloudflare.fail, FakeCloudflare.requests, FakeCloudflare.stored = None, [], set()
        with mock.patch.object(fakes, "UPLOAD_JWT", "bad upload jwt"):     # fails before the publishing step
            code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 2, text)
        self.assertIn("the credential or upload token is malformed", text)
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST"])  # the bad token was never sent
        self.assertEqual(self.get_state()["pending"], None)

    def test_state_write_failures(self):
        self.set_state(BASE, None)
        real = helper.write_state
        # the pending record cannot be written: Cloudflare is never contacted
        with mock.patch.object(helper, "write_state", side_effect=OSError("disk full")):
            self.refused(self.body(C2), "could not be recorded; Cloudflare was not contacted", credentials_read=True)
        # published, but the confirmation cannot be written: held, pending stays
        calls = []

        def second_fails(*args):
            calls.append(args)
            if len(calls) == 2:
                raise OSError("disk full")
            return real(*args)

        with mock.patch.object(helper, "write_state", side_effect=second_fails):
            code, text = self.run_helper(self.body(C2))
        self.assertEqual(code, 3, text)
        self.assertIn("could not be recorded; the attempt stays pending", text)
        self.assertEqual(self.get_state(), {"version": 1, "confirmed": BASE, "pending": C2})

    # ------------------------------------------------------------ owner configuration and code

    def test_installed_uploader_must_match_its_pin(self):
        with open(self.lib / "scripts" / "site-deploy.py", "a") as f:
            f.write("\n# changed\n")
        self.refused(self.body(C2), "does not match the pinned digest")
        self.assertEqual(FakeGitHub.requests, [])

    def test_the_verified_bytes_are_the_bytes_used(self):
        """The uploader replaced on disk right after verification changes nothing."""
        real = helper.read_pinned

        def then_replace(lib, config):
            verified = real(lib, config)
            (lib / "scripts" / "site-deploy.py").write_text("raise SystemExit('REPLACED UPLOADER RAN')\n")
            pycache = lib / "scripts" / "__pycache__"
            pycache.mkdir(exist_ok=True)
            (pycache / f"site-deploy.{sys.implementation.cache_tag}.pyc").write_bytes(b"not bytecode")
            return verified

        with mock.patch.object(helper, "read_pinned", side_effect=then_replace):
            code, text = self.run_helper(self.body(BASE))
        self.assertEqual(code, 0, text)
        self.assertNotIn("REPLACED", text)

    def test_owner_config_must_be_complete_and_protected(self):
        self.config.chmod(0o666)
        self.refused(self.body(C2), "not writable by others")
        for change in ({"baseline_commit": "main"}, {"repo_id": "1475856590"}, {"team_user_ids": []},
                       {"team_user_ids": ["Nepiii"]}, {"commit": C2}):
            with self.subTest(change=change):
                self.write_config(**change)
                self.refused(self.body(C2), "complete, well-formed configuration")
        self.config.unlink()
        self.refused(self.body(C2), "is missing or unreadable")
        self.write_config()
        if os.geteuid() != 0:
            self.refused(self.body(C2), "must be a regular file owned by root", config_owner=0)

    # ------------------------------------------------------------ standard input

    def test_first_line_must_be_exact(self):
        for line in (b"a" * 39 + b"\n", b"A" * 40 + b"\n", b"a" * 40 + b" \n", b"a" * 40 + b"\r\n", b" " + b"a" * 40 + b"\n",
                     b"main\n", b"", b"a" * 40, b"resolve " + b"a" * 40 + b"\n", b"RESOLVE  " + b"a" * 40 + b"\n"):
            with self.subTest(line=line[:12]):
                FakeGitHub.requests = []
                self.refused(line + tar_of(SITE) if line.endswith(b"\n") else line, "exactly a 40-hex commit SHA")
                self.assertEqual(FakeGitHub.requests, [])

    def test_tar_must_be_exactly_the_reviewed_files_and_bounded(self):
        link = tarfile.TarInfo("./evil.html"); link.type = tarfile.SYMTYPE; link.linkname = "/etc/passwd"
        dup = tarfile.TarInfo("./index.html"); dup.size = len(SITE["index.html"])
        dotdot = tarfile.TarInfo("../index.html"); dotdot.size = 1
        head = BASE.encode() + b"\n"
        cases = {
            "extra file": (head + tar_of({**SITE, "extra.js": b"x"}), "not in the reviewed manifest"),
            "missing file": (head + tar_of({k: v for k, v in SITE.items() if k != "favicon.svg"}), "missing 1 file(s)"),
            "changed bytes": (head + tar_of({**SITE, "index.html": b"changed"}), "differs"),
            "symlink": (self.body(BASE, extra=[(link, None)]), "other than regular files"),
            "duplicate": (self.body(BASE, extra=[(dup, SITE["index.html"])]), "or one twice"),
            "path escape": (self.body(BASE, extra=[(dotdot, b"x")]), "not in the reviewed manifest"),
            "not a tar": (head + b"not a tar at all" * 100, "not a readable tar"),
        }
        for name, (stdin, needle) in cases.items():
            with self.subTest(name=name):
                self.refused(stdin, needle)
        with mock.patch.object(helper, "MAX_INPUT", 4096):
            self.refused(self.body(BASE), "larger than the helper accepts")
            self.refused(self.body(BASE, trailer=b"\0" * 100000), "larger than the helper accepts")
        # bytes after the archive are read for the bound and discarded unused
        code, text = self.run_helper(self.body(BASE, trailer=b"\0" * 20480 + b"trailing bytes that are never used"))
        self.assertEqual(code, 0, text)
        uploaded = set()
        for m, p, auth, headers, body in FakeCloudflare.requests[1:4]:
            uploaded |= {fakes.base64.b64decode(v) for _, v in fakes.parse_form(headers, body).values()}
        self.assertEqual(uploaded, set(SITE.values()))

    # ------------------------------------------------------------ credentials and environment

    def test_credentials_are_checked_and_never_echoed(self):
        token_file = self.state / "infisical-token"
        token_file.chmod(0o640)
        self.refused(self.body(BASE), "private regular file it owns")
        token_file.chmod(0o600)
        target = self.tmp / "elsewhere"
        target.write_text(INFISICAL_TOKEN)
        token_file.unlink()
        token_file.symlink_to(target)
        self.refused(self.body(BASE), "credential file is unavailable")   # O_NOFOLLOW
        token_file.unlink()
        token_file.write_text("two words\n")
        token_file.chmod(0o600)
        self.refused(self.body(BASE), "Infisical credential is malformed")
        token_file.write_text(INFISICAL_TOKEN)
        for name, bad in (("CLOUDFLARE_API_TOKEN", TOKEN + "\nInjected: header"), ("CLOUDFLARE_ACCOUNT_ID", "not-hex")):
            with self.subTest(name=name):
                (self.tmp / "secrets.json").write_text(json.dumps({**self.secrets, name: bad}))
                text = self.refused(self.body(BASE), "values from Infisical are malformed", credentials_read=True)
                self.assertNotIn("Injected", text)
        (self.tmp / "secrets.json").write_text(json.dumps(self.secrets))
        self.infisical.chmod(0o600)  # not executable: Infisical unavailable
        self.refused(self.body(BASE), "Infisical could not provide CLOUDFLARE_API_TOKEN", credentials_read=True)

    def tls_github(self):
        cert, key = self.tmp / "cert.pem", self.tmp / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
                        "-addext", "subjectAltName=IP:127.0.0.1", "-days", "1", "-keyout", str(key), "-out", str(cert)],
                       check=True, capture_output=True)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeGitHub)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server, f"https://127.0.0.1:{server.server_address[1]}", cert

    @unittest.skipUnless(shutil.which("openssl"), "openssl makes the self-signed certificate")
    def test_unverified_tls_and_hostile_environment(self):
        server, origin, cert = self.tls_github()
        keylog = self.tmp / "keys.log"
        saved = dict(os.environ)
        try:
            # control: with SSL_CERT_FILE trusting the fake, the environment WOULD change the result
            os.environ["SSL_CERT_FILE"] = str(cert)
            self.run_helper(self.body(BASE), github_api=origin, github_raw=origin)
            self.assertNotEqual(FakeGitHub.requests, [], "control: the environment can make Python trust the fake")
            FakeGitHub.reset()
            FakeCloudflare.requests, FakeCloudflare.stored = [], set()
            (self.tmp / "infisical.log").unlink(missing_ok=True)
            self.set_state(None, None)
            # the helper's own reduction removes it, and every other inherited setting
            os.environ.update(SSL_CERT_FILE=str(cert), SSLKEYLOGFILE=str(keylog), HTTPS_PROXY="http://127.0.0.1:9",
                              PYTHONPATH=str(self.tmp))
            helper.minimal_environment(self.state)
            self.assertEqual(set(os.environ), {"PATH", "LANG", "HOME"})
            self.refused(self.body(BASE), "could not be reached over verified TLS", github_api=origin, github_raw=origin)
            self.assertEqual(FakeGitHub.requests, [])
            self.assertFalse(keylog.exists())
        finally:
            os.environ.clear()
            os.environ.update(saved)
            server.shutdown()

    def test_command_line_and_unexpected_errors_withhold_details(self):
        run = subprocess.run([sys.executable, "-I", str(REPO_ROOT / "deploy" / "aip-site-deploy"), C2],
                             capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 1)
        self.assertIn("takes no arguments", run.stderr)
        err = io.StringIO()
        saved = dict(os.environ)
        try:
            with mock.patch.object(helper, "run", side_effect=RuntimeError(f"boom {TOKEN}")), \
                    mock.patch.object(sys, "argv", ["aip-site-deploy"]), contextlib.redirect_stderr(err):
                self.assertEqual(helper.main(), 3)
        finally:
            os.environ.clear()
            os.environ.update(saved)
        self.assertIn("unexpected RuntimeError (details withheld)", err.getvalue())
        self.assertNotIn(TOKEN, err.getvalue())


if __name__ == "__main__":
    unittest.main()
