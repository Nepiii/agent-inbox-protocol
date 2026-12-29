#!/usr/bin/env python3
"""Tests of scripts/aip-gh-review.py with synthetic credentials only: a local stub of the three
GitHub routes (recording every request), a fake broker that prints a synthetic token, and the
module's test-only seams (config, broker, opener, trust), which nothing on the command line or in
the environment can reach. Run: python3 -I scripts/aip-gh-review-test.py
"""
import contextlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader("aip_gh_review", str(HERE / "aip-gh-review.py"))
spec = importlib.util.spec_from_loader("aip_gh_review", loader)
review = importlib.util.module_from_spec(spec)
loader.exec_module(review)

REPO = 1475856590
SHA = "a" * 40
OTHER = "b" * 40
TOKEN = "ghs_SYNTHETIC" + "x" * 40  # a synthetic token, never a real one
ROW = "qitem-20261206201412-356effbb"
TMP = Path(tempfile.mkdtemp())
BROKER_LOG = TMP / "broker.log"
BROKER = ["/bin/sh", "-c", f"echo ran >> {BROKER_LOG}; printf '%s\\n' {TOKEN}"]
BAD_BROKER = ["/bin/sh", "-c", "echo 'refused: secret detail' >&2; exit 3"]


class Stub(http.server.BaseHTTPRequestHandler):
    seen = []
    pr = {}
    mode = "ok"

    def log_message(self, *args):
        pass

    def reply(self, code, body, raw=None):
        data = raw if raw is not None else json.dumps(body).encode()
        self.send_response(code)
        if code in (301, 302):
            self.send_header("Location", "http://127.0.0.1:9/elsewhere")
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def record(self, body=None):
        Stub.seen.append({"method": self.command, "path": self.path, "auth": self.headers.get("Authorization"),
                          "body": body})

    def do_GET(self):
        self.record()
        if Stub.mode == "redirect":
            return self.reply(302, {})
        if Stub.mode == "500":
            return self.reply(500, {"message": "boom"})
        if Stub.mode == "huge":
            return self.reply(200, None, raw=b"[" + b"0," * (review.MAX_ANSWER // 2) + b"0]")
        base = f"/repositories/{REPO}"
        if self.path == f"{base}/pulls/147":
            return self.reply(200, Stub.pr)
        if self.path == f"{base}/commits/{SHA}/statuses?per_page=100":
            return self.reply(200, Stub.statuses)
        if self.path == f"{base}/commits/{SHA}/check-runs?per_page=100":
            runs = [{"name": "ci", "status": "completed", "conclusion": "success", "app": {"slug": "github-actions"}}]
            return self.reply(200, {"total_count": 2 if Stub.mode == "partial" else 1, "check_runs": runs})
        return self.reply(404, {"message": "Not Found"})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.record(body)
        creator = {"login": "agent-inbox-review[bot]", "id": review.REVIEW_BOT_ID}
        if Stub.mode == "other-creator":
            creator = {"login": "someone", "id": 42}
        if self.path == f"/repositories/{REPO}/statuses/{SHA}":
            return self.reply(201, {"state": body["state"], "context": body["context"], "creator": creator})
        return self.reply(404, {"message": "Not Found"})


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
threading.Thread(target=server.serve_forever, daemon=True).start()
API = f"http://127.0.0.1:{server.server_address[1]}"


def status(context, state, login="agent-inbox-review[bot]", ident=review.REVIEW_BOT_ID):
    return {"context": context, "state": state, "creator": {"login": login, "id": ident}}


# As GitHub gives them: newest first, the replaced ones included.
STATUSES = [status("independent-review", "success"), status("ci", "success", "github-actions[bot]", 41898282),
            status("independent-review", "failure", "someone", 42)]


def good_pr(**changes):
    pr = {"number": 147, "state": "open", "draft": False, "head": {"sha": SHA},
          "base": {"ref": "main", "repo": {"id": REPO}}, "user": {"login": "agent-inbox-agents[bot]", "id": 365564007}}
    for key, value in changes.items():
        if key == "head_sha":
            pr["head"]["sha"] = value
        elif key == "base_ref":
            pr["base"]["ref"] = value
        elif key == "base_repo":
            pr["base"]["repo"]["id"] = value
        else:
            pr[key] = value
    return pr


def go(*args, broker=BROKER, mode="ok", pr=None, statuses=None):
    """Runs the launcher on argv; returns (exit, stdout, stderr)."""
    Stub.seen.clear()
    Stub.mode = mode
    Stub.pr = pr or good_pr()
    Stub.statuses = STATUSES if statuses is None else statuses
    BROKER_LOG.unlink(missing_ok=True)
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = review.run(["aip-gh-review", *args], config=(API, REPO), broker=broker,
                          open_url=review.opener(), trust=False)
    return code, out.getvalue(), err.getvalue()


class Operations(unittest.TestCase):
    def test_pr(self):
        code, out, err = go("pr", "147")
        self.assertEqual(code, 0, err)
        got = json.loads(out)
        self.assertEqual(got["head_sha"], SHA)
        self.assertEqual(got["author_id"], 365564007)
        self.assertEqual([s["path"] for s in Stub.seen], [f"/repositories/{REPO}/pulls/147"])
        self.assertEqual(Stub.seen[0]["auth"], f"Bearer {TOKEN}")
        self.assertNotIn(TOKEN, out + err)

    def test_checks(self):
        code, out, err = go("checks", SHA)
        self.assertEqual(code, 0, err)
        got = json.loads(out)
        # One for each context, the newest, with who posted it: an App's status too.
        self.assertEqual(got["statuses"], [
            {"context": "independent-review", "state": "success", "creator_login": "agent-inbox-review[bot]",
             "creator_id": review.REVIEW_BOT_ID},
            {"context": "ci", "state": "success", "creator_login": "github-actions[bot]", "creator_id": 41898282}])
        self.assertEqual(got["check_runs"][0]["app_slug"], "github-actions")
        self.assertNotIn(TOKEN, out + err)
        # The statuses with the review token; the check runs with none (no checks permission).
        auth = {s["path"].split("/")[-1].split("?")[0]: s["auth"] for s in Stub.seen}
        self.assertEqual(auth["statuses"], f"Bearer {TOKEN}")
        self.assertIsNone(auth["check-runs"])

    def test_checks_gives_the_newest_whatever_the_case_of_its_context(self):
        """GitHub compares contexts without regard to case: an older success is never shown
        beside a newer failure. The newest one's own spelling and poster are given."""
        for new, old in (("independent-review", "Independent-Review"), ("INDEPENDENT-REVIEW", "independent-review")):
            with self.subTest(new=new):
                code, out, err = go("checks", SHA, statuses=[status(new, "failure"), status(old, "success", "someone", 42)])
                self.assertEqual(code, 0, err)
                self.assertEqual(json.loads(out)["statuses"], [{
                    "context": new, "state": "failure", "creator_login": "agent-inbox-review[bot]",
                    "creator_id": review.REVIEW_BOT_ID}])

    def test_checks_refuses_statuses_it_cannot_judge(self):
        nobody = [{"context": "independent-review", "state": "success"}]
        cases = {"no creator": (nobody, "no creator"), "not a list": ({"statuses": STATUSES}, "no statuses"),
                 "a full page": ([status(f"c{n}", "success") for n in range(100)], "one page")}
        for name, (statuses, words) in cases.items():
            with self.subTest(name):
                code, out, err = go("checks", SHA, statuses=statuses)
                self.assertEqual((code, out), (1, ""))
                self.assertIn(words, err)

    def test_post_for_the_maintenance_branch(self):
        """Only when it is named, and only while the pull request has that very base: the same
        head with the other allowed base is refused, both ways."""
        maintenance = ["post", "147", SHA, "success", ROW, "--base", "release/0.2"]
        code, out, err = go(*maintenance, pr=good_pr(base_ref="release/0.2"))
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["base_ref"], "release/0.2")
        self.assertEqual([s["method"] for s in Stub.seen], ["GET", "POST"])
        near = ["release", "release/0.2.3", "release/0.20", "release/0.3", "Release/0.2", "refs/heads/release/0.2",
                "x/release/0.2", "release/0.2 ", "release/0", ""]
        for argv, bases in ((maintenance, ["main", *near]), (maintenance[:5], ["release/0.2", *near, "Main", "refs/heads/main"])):
            for base in bases:
                with self.subTest(argv=argv[5:], base=base):
                    code, out, err = go(*argv, pr=good_pr(base_ref=base))
                    self.assertEqual((code, out), (1, ""))
                    self.assertIn("nothing was posted", err)
                    self.assertEqual([s["method"] for s in Stub.seen], ["GET"], "a status was posted")

    def test_post_for_the_maintenance_branch_keeps_every_other_check(self):
        cases = {"moved head": good_pr(base_ref="release/0.2", head_sha=OTHER),
                 "closed": good_pr(base_ref="release/0.2", state="closed"),
                 "draft": good_pr(base_ref="release/0.2", draft=True),
                 "other base repository": good_pr(base_ref="release/0.2", base_repo=42)}
        for name, pr in cases.items():
            with self.subTest(name):
                code, out, err = go("post", "147", SHA, "success", ROW, "--base", "release/0.2", pr=pr)
                self.assertEqual(code, 1)
                self.assertIn("nothing was posted", err)
                self.assertEqual([s["method"] for s in Stub.seen], ["GET"], "a status was posted")

    def test_post_on_the_live_head(self):
        code, out, err = go("post", "147", SHA, "success", ROW)
        self.assertEqual(code, 0, err)
        self.assertEqual([s["method"] for s in Stub.seen], ["GET", "POST"])
        post = Stub.seen[1]
        self.assertEqual(post["path"], f"/repositories/{REPO}/statuses/{SHA}")
        self.assertEqual(post["body"], {"state": "success", "context": "independent-review",
                                        "description": f"Independent review, row {ROW}"})
        self.assertEqual(json.loads(out)["creator_id"], review.REVIEW_BOT_ID)
        self.assertEqual(json.loads(out)["base_ref"], "main")
        self.assertNotIn(TOKEN, out + err)

    def test_post_refused_before_writing(self):
        cases = {"moved head": good_pr(head_sha=OTHER), "closed": good_pr(state="closed"),
                 "draft": good_pr(draft=True), "other base branch": good_pr(base_ref="release"),
                 "other base repository": good_pr(base_repo=42)}
        for name, pr in cases.items():
            with self.subTest(name):
                code, out, err = go("post", "147", SHA, "success", ROW, pr=pr)
                self.assertEqual(code, 1)
                self.assertIn("nothing was posted", err)
                self.assertEqual([s["method"] for s in Stub.seen], ["GET"], "a status was posted")

    def test_post_by_another_creator_is_refused(self):
        code, out, err = go("post", "147", SHA, "success", ROW, mode="other-creator")
        self.assertEqual(code, 1)
        self.assertIn("not the review App's bot", err)


class Refusals(unittest.TestCase):
    def test_usage_never_reaches_the_broker_or_github(self):
        bad = [[], ["pr"], ["pr", "0"], ["pr", "12a"], ["pr", "147", "x"], ["checks", SHA[:39]], ["checks", SHA.upper()],
               ["post", "147", SHA, "approved", ROW], ["post", "147", SHA, "success", "qitem-a b"],
               ["post", "147", SHA, "success", "https://x"], ["post", "147", SHA, "success", "row"],
               ["post", SHA, "success", ROW], ["post", "147", SHA, "success", ROW, "extra"], ["merge", "147"],
               *(["post", "147", SHA, "success", ROW, *more] for more in (
                   ["--base"], ["--base", "main"], ["--base", "release/0.3"], ["--base", "release/0.2 "],
                   ["--base", "refs/heads/release/0.2"], ["--base", "Release/0.2"], ["--base", ""],
                   ["--base=release/0.2"], ["release/0.2"], ["release/0.2", "--base"],
                   ["--base", "release/0.2", "x"], ["--base", "release/0.2", "--base", "release/0.2"])),
               ["pr", "147", "--base", "release/0.2"], ["checks", SHA, "--base", "release/0.2"],
               ["api", "repos/x"], ["credential", "get"]]
        for argv in bad:
            with self.subTest(argv=argv):
                code, out, err = go(*argv)
                self.assertEqual(code, 2)
                self.assertEqual(Stub.seen, [])
                self.assertFalse(BROKER_LOG.exists(), "the broker ran for a refused command line")

    def test_github_refusals(self):
        for mode, words in (("redirect", "redirect"), ("500", "HTTP 500"), ("huge", "larger than expected"),
                            ("partial", "check runs")):
            with self.subTest(mode=mode):
                code, out, err = go("checks" if mode == "partial" else "pr", SHA if mode == "partial" else "147", mode=mode)
                self.assertEqual(code, 1)
                self.assertIn(words, err)
                self.assertEqual(out, "")

    def test_broker_failure(self):
        code, out, err = go("pr", "147", broker=BAD_BROKER)
        self.assertEqual(code, 1)
        self.assertIn("gave no review token", err)
        self.assertNotIn("secret detail", err)
        self.assertEqual(Stub.seen, [])


class FakeStat:
    def __init__(self, uid, mode):
        self.st_uid, self.st_mode = uid, mode


def fake_fs(entries):
    """lstat and readlink over a map {path: (uid, mode, link target or None)}: deterministic,
    whatever uid the test's namespace shows for the real system directories."""
    def lstat(p):
        p = str(p)
        if p not in entries:
            raise FileNotFoundError(p)
        uid, mode, target = entries[p]
        return FakeStat(uid, 0o120777 if target else mode)

    def readlink(p):
        target = entries.get(str(p), (0, 0, None))[2]
        if not target:
            raise OSError("not a link")
        return target
    return {"lstat": lstat, "readlink": readlink}


D, F = 0o040755, 0o100755
TRUSTED = {"/": (0, D, None), "/usr": (0, D, None), "/usr/local": (0, D, None), "/usr/local/bin": (0, D, None),
           "/usr/local/bin/aip-gh-review": (0, F, None), "/usr/local/bin/aip-gh-token": (0, F, None),
           "/usr/bin": (0, D, None), "/usr/bin/python3": (0, 0, "python3.12"), "/usr/bin/python3.12": (0, F, None),
           "/usr/bin/sudo": (0, 0o104755, None), "/etc": (0, D, None), "/etc/aip-github": (0, D, None),
           "/etc/aip-github/config.json": (0, 0o100644, None), "/etc/alternatives": (0, D, None),
           "/opt": (0, D, None), "/opt/evil": (1000, D, None), "/opt/evil/python3": (1000, F, None),
           "/drop": (0, 0o041777, None)}


class LaunchChain(unittest.TestCase):
    def check(self, path, changes=None):
        return review.root_only(path, **fake_fs({**TRUSTED, **(changes or {})}))

    def test_root_only_follows_every_hop(self):
        self.assertEqual(str(self.check("/usr/local/bin/aip-gh-review")), "/usr/local/bin/aip-gh-review")
        self.assertEqual(str(self.check("/usr/bin/python3")), "/usr/bin/python3.12")  # a relative root link
        # Two root-owned hops, through a root directory: fine.
        two = {"/usr/bin/python3": (0, 0, "/etc/alternatives/python3"),
               "/etc/alternatives/python3": (0, 0, "/usr/bin/python3.12")}
        self.assertEqual(str(self.check("/usr/bin/python3", two)), "/usr/bin/python3.12")

    def test_root_only_refusals(self):
        cases = {
            "a group-writable directory on the given path": ("/usr/local/bin/aip-gh-review",
                                                             {"/usr/local": (0, 0o040775, None)}),
            "a file not owned by root": ("/usr/local/bin/aip-gh-review", {"/usr/local/bin/aip-gh-review": (1000, F, None)}),
            "a link to a target outside root control": ("/usr/bin/python3", {"/usr/bin/python3": (0, 0, "/opt/evil/python3")}),
            "an intermediate hop outside root control": ("/usr/bin/python3", {
                "/usr/bin/python3": (0, 0, "/etc/alternatives/python3"),
                "/etc/alternatives/python3": (0, 0, "/opt/evil/python3")}),
            "an intermediate link owned by another user": ("/usr/bin/python3", {
                "/usr/bin/python3": (0, 0, "/etc/alternatives/python3"),
                "/etc/alternatives/python3": (1000, 0, "/usr/bin/python3.12")}),
            "a link owned by another user": ("/usr/bin/python3", {"/usr/bin/python3": (1000, 0, "python3.12")}),
            "a link in a writable directory": ("/drop/aip-gh-review", {"/drop/aip-gh-review": (0, 0, "/usr/local/bin/aip-gh-review")}),
            "a link loop": ("/usr/bin/python3", {"/usr/bin/python3": (0, 0, "/usr/bin/python3")}),
            # '..' after a link means the parent of the link's target: collapsing it first would
            # check /usr/bin/python3.12 while the kernel opens /opt/evil/python3.12. Refused.
            "'..' across a link in a target": ("/usr/bin/python3", {
                "/usr/bin/python3": (0, 0, "sub/../python3.12"), "/usr/bin/sub": (0, 0, "/opt/evil/dir")}),
            "'.' in a target": ("/usr/bin/python3", {"/usr/bin/python3": (0, 0, "./python3.12")}),
            "'..' in the given path": ("/usr/local/../bin/python3.12", None),
            "a missing component": ("/usr/local/bin/missing", None),
        }
        for name, (path, changes) in cases.items():
            with self.subTest(name), self.assertRaises(review.Refused):
                self.check(path, changes)

    def test_entry_point(self):
        good_env = {"PATH": "/usr/bin:/bin"}
        review.trusted_launch(review.LAUNCHER, good_env, **fake_fs(TRUSTED))
        refusals = {
            "started from another path": ("/tmp/copy/aip-gh-review", TRUSTED, good_env),
            "started through a link": ("/drop/aip-gh-review", {**TRUSTED, "/drop/aip-gh-review": (0, 0, review.LAUNCHER)}, good_env),
            "the installed launcher is a link": (review.LAUNCHER, {**TRUSTED, review.LAUNCHER: (0, 0, "/opt/evil/python3")}, good_env),
            # Only the rule that the installed launcher is a regular file catches this one: a
            # root-owned link to a root-owned file passes every chain check.
            "the installed launcher is a root link to a root file": (review.LAUNCHER, {
                **TRUSTED, review.LAUNCHER: (0, 0, "/usr/local/bin/aip-gh-token")}, good_env),
            "the installed launcher is group-writable": (review.LAUNCHER, {**TRUSTED, review.LAUNCHER: (0, 0o100775, None)}, good_env),
            "an intermediate interpreter hop outside root control": (review.LAUNCHER, {
                **TRUSTED, "/usr/bin/python3": (0, 0, "/etc/alternatives/python3"),
                "/etc/alternatives/python3": (0, 0, "/opt/evil/python3")}, good_env),
            "a loader variable": (review.LAUNCHER, TRUSTED, {**good_env, "LD_PRELOAD": "/tmp/x.so"}),
            "started as a non-literal path ('.')": ("/usr/local/bin/./aip-gh-review", TRUSTED, good_env),
            "started as a non-literal path ('//')": ("/usr//local/bin/aip-gh-review", TRUSTED, good_env),
            "started as a non-literal path ('..')": ("/usr/local/bin/../bin/aip-gh-review", TRUSTED, good_env),
        }
        for name, (program, fs, env) in refusals.items():
            with self.subTest(name), self.assertRaises(review.Refused):
                review.trusted_launch(program, env, **fake_fs(fs))

    def test_launch_refuses_before_any_work(self):
        """The production entry point, run with the real file system: started as this checkout's
        file, not the installed launcher, it refuses before reading a configuration or running the
        broker."""
        Stub.seen.clear()
        BROKER_LOG.unlink(missing_ok=True)
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = review.launch(str(HERE / "aip-gh-review.py"), ["x", "pr", "147"], {"PATH": "/usr/bin"})
        self.assertEqual(code, 1)
        self.assertIn("must be started as /usr/local/bin/aip-gh-review", err.getvalue())
        self.assertEqual(Stub.seen, [])

    def test_loader_variables_refused(self):
        for name in ("LD_PRELOAD", "LD_LIBRARY_PATH", "PYTHONPATH", "PYTHONSTARTUP", "DYLD_INSERT_LIBRARIES"):
            with self.subTest(name), self.assertRaises(review.Refused):
                review.clean_environment({"PATH": "/usr/bin", name: "/tmp/x"})
        review.clean_environment({"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"})

    def test_production_paths_are_fixed(self):
        """Run as a program from this checkout, with a hostile environment, it refuses and makes no request."""
        Stub.seen.clear()
        env = {"PATH": "/usr/bin:/bin", "AIP_API": API, "GH_TOKEN": TOKEN, "HTTPS_PROXY": API}
        run = subprocess.run([sys.executable, "-I", str(HERE / "aip-gh-review.py"), "pr", "147"], env=env,
                             capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 1)
        self.assertIn("refused", run.stderr)
        self.assertEqual(Stub.seen, [])
        self.assertNotIn(TOKEN, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=1)
