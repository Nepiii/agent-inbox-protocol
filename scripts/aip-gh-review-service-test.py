#!/usr/bin/env python3
"""Tests of scripts/aip-gh-review-service.py with synthetic credentials only: the service loop on a
real Unix socket in a temporary directory, the reviewed launcher (scripts/aip-gh-review.py) for its
operations, a local stub of GitHub recording every request, and a fake broker. The seams (config,
broker, opener, reviewer UID, deadline, client bound) are arguments of serve(), not reachable from a
request. Run: python3 -I scripts/aip-gh-review-service-test.py
"""
import contextlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name, file):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / file))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


service = load("aip_gh_review_service", "aip-gh-review-service.py")
launcher = load("aip_gh_review", "aip-gh-review.py")

REPO = 1475856590
SHA = "a" * 40
TOKEN = "ghs_SYNTHETIC" + "y" * 40  # synthetic
ROW = "qitem-20261207065900-abcdef01"
TMP = Path(tempfile.mkdtemp())
BROKER_LOG = TMP / "broker.log"
BROKER = ["/bin/sh", "-c", f"echo ran >> {BROKER_LOG}; printf '%s\\n' {TOKEN}"]


class GitHub(http.server.BaseHTTPRequestHandler):
    seen = []

    def log_message(self, *args):
        pass

    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        GitHub.seen.append(("GET", self.path))
        base = f"/repositories/{REPO}"
        if self.path == f"{base}/pulls/147":
            return self.reply(200, {"number": 147, "state": "open", "draft": False, "head": {"sha": SHA},
                                    "base": {"ref": "main", "repo": {"id": REPO}},
                                    "user": {"login": "agent-inbox-agents[bot]", "id": 365564007}})
        if self.path == f"{base}/commits/{SHA}/status":
            return self.reply(200, {"statuses": []})
        if self.path == f"{base}/commits/{SHA}/check-runs?per_page=100":
            return self.reply(200, {"total_count": 0, "check_runs": []})
        return self.reply(404, {"message": "Not Found"})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        GitHub.seen.append(("POST", self.path))
        return self.reply(201, {"state": body["state"], "context": body["context"],
                                "creator": {"login": "agent-inbox-review[bot]", "id": launcher.REVIEW_BOT_ID}})


github = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GitHub)
threading.Thread(target=github.serve_forever, daemon=True).start()
API = f"http://127.0.0.1:{github.server_address[1]}"


class Service:
    """The service loop on a fresh socket, with the given reviewer UID (None: post disabled)."""

    def __init__(self, reviewer=None, max_clients=2, deadline=1.0):
        self.path = str(TMP / f"s{time.monotonic_ns()}.sock")
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(self.path)
        self.listener.listen(8)
        self.stop = threading.Event()
        self.err = io.StringIO()
        seams = {"config": (API, REPO), "broker": BROKER, "open_url": launcher.opener(),
                 "reviewer_uid": lambda: reviewer, "max_clients": max_clients, "deadline": deadline}
        self.thread = threading.Thread(target=service.serve, args=(self.listener, launcher, seams, self.stop), daemon=True)

    def __enter__(self):
        self.saved, sys.stderr = sys.stderr, self.err
        self.thread.start()
        return self

    def __exit__(self, *exc):
        self.stop.set()
        self.thread.join(5)
        self.listener.close()
        time.sleep(0.2)
        sys.stderr = self.saved

    def ask(self, raw, read=True):
        c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        c.settimeout(10)
        c.connect(self.path)
        if raw is not None:
            c.sendall(raw)
        if not read:
            return c
        with c:
            data = b""
            while not data.endswith(b"\n"):
                chunk = c.recv(65536)
                if not chunk:
                    break
                data += chunk
        return json.loads(data)


def req(*argv):
    return (json.dumps({"argv": list(argv)}) + "\n").encode()


class Reads(unittest.TestCase):
    def setUp(self):
        GitHub.seen.clear()
        BROKER_LOG.unlink(missing_ok=True)

    def test_pr_and_checks(self):
        with Service() as s:
            pr = s.ask(req("pr", "147"))
            checks = s.ask(req("checks", SHA))
        self.assertEqual(pr["head_sha"], SHA)
        self.assertEqual(checks["sha"], SHA)
        self.assertNotIn(TOKEN, json.dumps(pr) + json.dumps(checks) + s.err.getvalue())
        audit = [json.loads(l.split(": ", 1)[1]) for l in s.err.getvalue().splitlines() if l.startswith("aip-gh-review-service:")]
        self.assertEqual([a["op"] for a in audit], ["pr", "checks"])
        self.assertTrue(all(a["uid"] == os.getuid() and a["outcome"] == "done" for a in audit))


class Writes(unittest.TestCase):
    def setUp(self):
        GitHub.seen.clear()

    def test_a_builder_cannot_post(self):
        """End to end: with no reviewer account configured, or with another one, the post is refused
        and nothing is written to GitHub."""
        for reviewer, words in ((None, "not enabled"), (os.getuid() + 1, "only to the reviewer's account")):
            with self.subTest(reviewer=reviewer):
                GitHub.seen.clear()
                with Service(reviewer=reviewer) as s:
                    got = s.ask(req("post", "147", SHA, "success", ROW))
                self.assertIn(words, got.get("refused", ""))
                self.assertNotIn("POST", [m for m, _ in GitHub.seen])

    def test_the_reviewer_account_can_post(self):
        """With the caller's UID configured as the reviewer's (standing in for a distinct account)."""
        with Service(reviewer=os.getuid()) as s:
            got = s.ask(req("post", "147", SHA, "success", ROW))
        self.assertEqual(got["creator_id"], launcher.REVIEW_BOT_ID)
        self.assertEqual([m for m, _ in GitHub.seen], ["GET", "POST"])


class Framing(unittest.TestCase):
    def setUp(self):
        GitHub.seen.clear()
        BROKER_LOG.unlink(missing_ok=True)

    def test_bad_requests_reach_neither_broker_nor_github(self):
        bad = {"not JSON": b"pr 147\n", "an extra key": b'{"argv": ["pr", "147"], "x": 1}\n',
               "argv not a list": b'{"argv": "pr 147"}\n', "a number in argv": b'{"argv": ["pr", 147]}\n',
               "an unknown operation": req("merge", "147"), "a bad SHA": req("checks", "abc"),
               "two requests": req("pr", "147") + req("pr", "147"), "too large": b'{"argv": ["' + b"x" * 5000 + b'"]}\n',
               "a closed connection before the end of line": b'{"argv": ["pr"'}
        for name, raw in bad.items():
            with self.subTest(name), Service() as s:
                if name.startswith("a closed"):
                    c = s.ask(raw, read=False)
                    c.shutdown(socket.SHUT_WR)
                    got = json.loads(c.recv(65536))
                    c.close()
                else:
                    got = s.ask(raw)
                self.assertIn("refused", got)
                self.assertEqual(GitHub.seen, [])
                self.assertFalse(BROKER_LOG.exists())

    def test_a_partial_request_is_cut_at_the_deadline(self):
        with Service(deadline=1.0) as s:
            c = s.ask(b'{"argv": ["pr"', read=False)
            start = time.monotonic()
            got = json.loads(c.recv(65536))
            took = time.monotonic() - start
            c.close()
        self.assertIn("in time", got["refused"])
        self.assertLess(took, 3)

    def test_connections_are_bounded(self):
        with Service(max_clients=2, deadline=2.0) as s:
            idle = [s.ask(None, read=False) for _ in range(2)]
            time.sleep(0.3)
            start = time.monotonic()
            got = s.ask(req("pr", "147"))
            self.assertLess(time.monotonic() - start, 1)
            self.assertIn("busy", got["refused"])
            for c in idle:
                c.close()


class Files(unittest.TestCase):
    class St:
        def __init__(self, uid, mode):
            self.st_uid, self.st_mode = uid, mode

    def fs(self, entries):
        def lstat(p):
            if p not in entries:
                raise FileNotFoundError(p)
            return self.St(*entries[p])
        return lstat

    TREE = {"/": (0, 0o040755), "/usr": (0, 0o040755), "/usr/local": (0, 0o040755), "/usr/local/bin": (0, 0o040755),
            "/usr/local/bin/aip-gh-review": (0, 0o100755), "/etc": (0, 0o040755), "/etc/aip-github": (0, 0o040755)}

    def test_root_file(self):
        service.root_file("/usr/local/bin/aip-gh-review", self.fs(self.TREE))
        for name, change in (("a link", {"/usr/local/bin/aip-gh-review": (0, 0o120777)}),
                             ("not root's", {"/usr/local/bin/aip-gh-review": (1000, 0o100755)}),
                             ("group-writable directory", {"/usr/local": (0, 0o040775)}),
                             ("a directory link", {"/usr/local/bin": (0, 0o120777)})):
            with self.subTest(name), self.assertRaises(service.Refused):
                service.root_file("/usr/local/bin/aip-gh-review", self.fs({**self.TREE, **change}))
        with self.assertRaises(service.Refused):
            service.root_file("/usr/local/bin/../bin/aip-gh-review", self.fs(self.TREE))

    def test_reviewer_config(self):
        self.assertIsNone(service.reviewer_uid(str(TMP / "absent.json")))
        for text in ('{"reviewer_uid": 0}', '{"reviewer_uid": "1100"}', '{"reviewer_uid": 1100, "x": 1}', "nope"):
            path = TMP / "cfg.json"
            path.write_text(text)
            with self.subTest(text), self.assertRaises(service.Refused):
                service.reviewer_uid(str(path), lstat=lambda p, t=TMP: Files.St(0, 0o100644 if str(p) == str(path)
                                                                                 else 0o040755))

    def test_main_refuses_without_its_socket(self):
        code = service.main()
        self.assertEqual(code, 1)


if __name__ == "__main__":
    unittest.main(verbosity=1)
