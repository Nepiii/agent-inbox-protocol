#!/usr/bin/env python3
"""Tests for scripts/site-pending.py against synthetic repositories and a fake live site on
127.0.0.1. Run inside the loopback-only boundary in CI:
    scripts/loopback-only.sh python3 -I scripts/site-pending-test.py
"""
import hashlib
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "site-pending.py"
sys.dont_write_bytecode = True
ENV = {"PATH": os.environ["PATH"], "HOME": "/nonexistent", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null",
       **{f"GIT_{who}_{what}": value for who in ("AUTHOR", "COMMITTER")
          for what, value in (("NAME", "t"), ("EMAIL", "t@example.invalid"), ("DATE", "2026-01-01T00:00:00Z"))}}


def pages(word):
    return {"index.html": f"home {word}".encode(), "404.html": b"none", "docs/index.html": b"docs", "llms-full.txt": b"all"}


class Site(http.server.BaseHTTPRequestHandler):
    files = {}

    def do_GET(self):
        rel = self.path[1:] + ("index.html" if self.path.endswith("/") and "missing" not in self.path else "")
        body = self.files.get(rel)
        self.send_response(200 if body is not None else 404)
        body = self.files["404.html"] if body is None else body
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class Pending(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.origin = f"http://127.0.0.1:{cls.server.server_port}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="aip-site-pending-")
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.up, self.work = self.tmp / "up", self.tmp / "work"

    def git(self, *args, cwd=None):
        return subprocess.run(["git", *args], cwd=cwd or self.up, env=ENV, check=True, capture_output=True, text=True).stdout

    def commit(self, word):
        files = {rel: hashlib.sha256(body).hexdigest() for rel, body in pages(word).items()}
        (self.up / "site/dist-manifest.json").write_text(json.dumps(files))
        self.git("add", "site")
        self.git("commit", "-q", "--allow-empty", "-m", word)
        return self.git("rev-parse", "HEAD").strip()

    def repo(self, words):
        """One commit per word, oldest first; the same word gives the same site. Returns the IDs."""
        (self.up / "site").mkdir(parents=True)
        self.git("init", "-q", "-b", "main")
        ids = [self.commit(word) for word in words]
        self.git("clone", "-q", str(self.up), str(self.work), cwd=self.tmp)
        return ids

    def receipts(self, *events):
        path = self.tmp / "receipts"
        path.write_text("".join(f"2026-01-01T00:00:00Z {kind} {commit}\n" for kind, commit in events))
        return ("--receipts", str(path))

    def run_it(self, live, *args, cwd=None):
        Site.files = pages(live) if isinstance(live, str) else live
        done = subprocess.run([sys.executable, "-I", str(SCRIPT), "--origin", self.origin, *args], cwd=cwd or self.work,
                              env=ENV, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.stderr, "")
        return done.returncode, done.stdout

    def unknown(self, reason, live, *args, cwd=None):
        code, out = self.run_it(live, *args, cwd=cwd)
        self.assertEqual(code, 3, out)
        self.assertIn("UNKNOWN", out)
        self.assertIn(reason, out)
        self.assertNotIn("commit(s) wait", out)

    def confirmed(self, *commits):
        return self.receipts(*((kind, commit) for commit in commits for kind in ("attempt", "confirmed")))

    def estimate(self, live, *args):
        """Without receipts: never an exit status or a word that says a deploy is ready or done."""
        code, out = self.run_it(live, *args)
        self.assertEqual(code, 3, out)
        self.assertIn("ESTIMATE", out)
        for word in ("already live;", "nothing to publish", "run", "IMPOSSIBLE", "requests", "deploy now"):
            self.assertNotIn(word, out)
        return out

    def test_thresholds_and_costs(self):
        ids = self.repo([f"w{i}" for i in range(61)])   # the head is w60: live w(60-n) has n waiting
        for n, code, words in ((0, 0, ["already live"]), (14, 0, ["1 run, 31 of 60"]), (15, 1, ["1 run, 33 of 60", "deploy now"]),
                               (20, 1, ["1 run, 43 of 60", "hold merges"]), (25, 1, ["1 run, 53 of 60"]), (26, 2, ["at least 2 runs"]),
                               (39, 2, ["at least 2 runs", "at most 18"]), (56, 2, ["at least 6 runs", "at most 1"]),
                               (57, 2, ["IMPOSSIBLE"])):
            with self.subTest(waiting=n):
                got, out = self.run_it(f"w{60 - n}", *self.confirmed(ids[60 - n]))
                self.assertEqual(got, code, out)
                for word in [f": {n} commit(s) wait", *words]:
                    self.assertIn(word, out)
        # As on 2026-12-23: 39 waiting, 15 published first (57 requests), then the other 24 (51).
        self.assertIn("15 commit(s), 1 run, 57 of 60", self.run_it("w21", "--target", ids[36], *self.confirmed(ids[21]))[1])
        self.assertIn("24 commit(s), 1 run, 51 of 60", self.run_it("w36", *self.confirmed(ids[21], ids[36]))[1])
        self.assertIn("at most 57 commit(s) wait", self.estimate("w3"))

    def test_pages_that_repeat(self):
        ids = self.repo(["a", "b", "a", "a", "a"])
        self.assertIn("fit 4 commit(s): at most 4 commit(s) wait", self.estimate("a"))   # the oldest fit, never fewer
        # A deploy of unchanged pages is known only from its receipt, and resets the count.
        done = self.confirmed(ids[2], ids[3])
        self.assertIn(": 1 commit(s) wait", self.run_it("a", *done)[1])
        # An attempt that published nothing leaves the one before it live.
        nothing = self.receipts(("attempt", ids[2]), ("confirmed", ids[2]), ("attempt", ids[3]), ("nothing", ids[3]))
        self.assertIn(": 2 commit(s) wait", self.run_it("a", *nothing)[1])

    def test_a_target_among_repeated_pages(self):
        ids = self.repo(["a"] * 27)
        for target in (ids[0], ids[13], ids[26]):   # any of the 27 can be the live one
            self.assertIn(f"whether {target[:12]} is already live is unknown", self.estimate("a", "--target", target))
        self.commit("b")
        self.git("fetch", "-q", "origin", cwd=self.work)
        self.assertIn("is 27 commit(s)", self.estimate("a"))   # newer than every fit: conditional on the oldest

    def test_receipts_the_helper_cannot_have_produced(self):
        ids = self.repo(["a"] * 27)
        self.unknown("cannot have gone", "a", *self.confirmed(ids[0], ids[26]))    # 26 at once
        self.unknown("cannot have gone", "a", *self.confirmed(ids[5], ids[4]))     # backwards
        self.unknown("cannot have gone", "a", *self.confirmed(ids[0], ids[26], ids[26]))
        for good in ((ids[1], ids[26]), (ids[26], ids[26]), (ids[0], ids[10], ids[26])):
            code, out = self.run_it("a", *self.confirmed(*good))
            self.assertEqual(code, 0, out)
            self.assertIn(": 0 commit(s) wait", out)

    def test_unknown_live_files(self):
        self.repo(["a", "b"])
        self.unknown("match no commit", "elsewhere")
        self.unknown("match no commit", {**pages("a"), "docs/index.html": b"another state"})
        self.unknown("match no commit", {**pages("a"), "404.html": b"another 404"})
        Site.files = pages("a")
        done = subprocess.run([sys.executable, "-I", str(SCRIPT), "--origin", "http://127.0.0.1:1"], cwd=self.work, env=ENV,
                              capture_output=True, text=True, timeout=60)
        self.assertEqual((done.returncode, done.stderr), (3, ""))

    def test_receipts_that_do_not_hold(self):
        ids = self.repo(["a", "b", "c"])
        self.unknown("not those of the last confirmed", "c", *self.receipts(("attempt", ids[1]), ("confirmed", ids[1])))
        self.unknown("no recorded result", "a", *self.receipts(("attempt", ids[0]), ("confirmed", ids[0]), ("attempt", ids[1])))
        self.unknown("does not follow", "b", *self.receipts(("attempt", ids[0]), ("confirmed", ids[1])))
        self.unknown("does not follow", "b", *self.receipts(("attempt", ids[0]), ("attempt", ids[1])))
        self.unknown("does not follow", "a", *self.receipts(("confirmed", ids[0])))
        self.unknown("not on main", "a", *self.receipts(("attempt", "0" * 40), ("confirmed", "0" * 40)))
        self.unknown("no confirmed deploy", "a", *self.receipts())
        self.unknown("malformed", "a", *self.receipts(("done", ids[0])))
        self.unknown("could not be read", "a", "--receipts", str(self.tmp / "absent"))

    def test_stale_or_incomplete_history(self):
        self.repo(["a", "b", "c"])
        self.git("clone", "-q", "--depth", "2", f"file://{self.up}", str(self.tmp / "shallow"), cwd=self.tmp)
        self.unknown("shallow", "b", cwd=self.tmp / "shallow")
        self.commit("d")
        self.unknown("git fetch", "b")
        self.git("fetch", "-q", "origin", cwd=self.work)
        self.assertIn("at most 2 commit(s) wait", self.estimate("b"))

    def test_an_older_target(self):
        ids = self.repo(["a", "b", "c", "d"])
        live = self.confirmed(ids[1])
        code, out = self.run_it("b", "--target", ids[2], *live)
        self.assertEqual(code, 0)
        self.assertIn(f"publishing {ids[2][:12]}: 1 commit(s), 1 run, 6 of 60", out)   # 3 + 2 back + 1 published
        self.assertIn("already live", self.run_it("b", "--target", ids[1], *live)[1])
        self.unknown("older than the live", "b", "--target", ids[0], *live)
        self.unknown("not a full commit ID", "b", "--target", ids[2][:12], *live)


if __name__ == "__main__":
    unittest.main()
