#!/usr/bin/env python3
"""Tests of scripts/aip-gh-review-service.py: the service loop on a real Unix socket in a temporary
directory, the reviewed launcher (scripts/aip-gh-review.py) for its two reads, and a local stub of
GitHub recording every request and its Authorization header. There is no broker and no token: the
reads must succeed without either, and posting is never supported. The seams (config, opener,
deadline, client bound) are arguments of serve(), not reachable from a request.
Run: python3 -I scripts/aip-gh-review-service-test.py
"""
import contextlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import select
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
ROW = "qitem-20261207065900-abcdef01"
TMP = Path(tempfile.mkdtemp())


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
        GitHub.seen.append(("GET", self.path, self.headers.get("Authorization")))
        base = f"/repositories/{REPO}"
        if self.path == f"{base}/pulls/147":
            return self.reply(200, {"number": 147, "state": "open", "draft": False, "head": {"sha": SHA},
                                    "base": {"ref": "main", "repo": {"id": REPO}},
                                    "user": {"login": "agent-inbox-agents[bot]", "id": 365564007}})
        if self.path == f"{base}/commits/{SHA}/statuses?per_page=100":
            return self.reply(200, [])
        if self.path == f"{base}/commits/{SHA}/check-runs?per_page=100":
            return self.reply(200, {"total_count": 0, "check_runs": []})
        return self.reply(404, {"message": "Not Found"})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        GitHub.seen.append(("POST", self.path, self.headers.get("Authorization")))
        return self.reply(201, {"state": body["state"], "context": body["context"],
                                "creator": {"login": "agent-inbox-review[bot]", "id": launcher.REVIEW_BOT_ID}})


github = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GitHub)
threading.Thread(target=github.serve_forever, daemon=True).start()
API = f"http://127.0.0.1:{github.server_address[1]}"


def closed_by_the_service(c, within=5.0):
    """Waits until the service has closed its end of `c`; what it sent can still be read."""
    hung_up = select.POLLHUP | getattr(select, "POLLRDHUP", 0)
    poller = select.poll()
    poller.register(c, select.POLLIN | hung_up)
    end = time.monotonic() + within
    while time.monotonic() < end:
        if any(events & hung_up for _, events in poller.poll(100)):
            return True
    return False


class Service:
    """The service loop on a fresh socket."""

    def __init__(self, max_clients=2, deadline=1.0):
        self.path = str(TMP / f"s{time.monotonic_ns()}.sock")
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(self.path)
        self.listener.listen(8)
        self.stop = threading.Event()
        self.err = io.StringIO()
        seams = {"config": (API, REPO), "open_url": launcher.opener(), "max_clients": max_clients, "deadline": deadline}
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

    def ask(self, raw, read=True, late=False):
        """One connection: sends `raw`, if any, and reads the answer. With `late`, the request
        is sent only once the service has answered and closed: the order a loaded machine can
        give the client of a connection that the service refuses without reading it."""
        c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        c.settimeout(10)
        c.connect(self.path)
        if late and not closed_by_the_service(c):
            raise AssertionError("the service did not close the connection")
        if raw is not None:
            try:
                c.sendall(raw)
            except (BrokenPipeError, ConnectionResetError):
                # The service had answered and closed already: a connection over its bound is
                # refused without being read. That is not the failure; the answer is read.
                pass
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

    def test_pr_and_checks_without_a_token(self):
        with Service() as s:
            pr = s.ask(req("pr", "147"))
            checks = s.ask(req("checks", SHA))
        self.assertEqual(pr["head_sha"], SHA)
        self.assertEqual(checks["sha"], SHA)
        self.assertTrue(GitHub.seen)
        self.assertTrue(all(auth is None for _, _, auth in GitHub.seen), "a request carried an Authorization header")
        audit = [json.loads(l.split(": ", 1)[1]) for l in s.err.getvalue().splitlines() if l.startswith("aip-gh-review-service:")]
        self.assertEqual([a["op"] for a in audit], ["pr", "checks"])
        self.assertTrue(all(a["uid"] == os.getuid() and a["outcome"] == "done" for a in audit))

    def test_no_broker_in_the_service(self):
        source = (HERE / "aip-gh-review-service.py").read_text()
        for word in ("mint(", "aip-gh-token", "/usr/bin/sudo"):
            self.assertNotIn(word, source)


class Writes(unittest.TestCase):
    def test_post_is_never_supported(self):
        """End to end: a well-formed post, from the caller's own UID (as any seat would be), is
        refused, and nothing is written to GitHub."""
        for more in ([], ["--base", "release/0.2"]):
            GitHub.seen.clear()
            with self.subTest(more=more), Service() as s:
                got = s.ask(req("post", "147", SHA, "success", ROW, *more))
                self.assertIn("not supported", got.get("refused", ""))
                self.assertEqual(GitHub.seen, [])


class Framing(unittest.TestCase):
    def setUp(self):
        GitHub.seen.clear()

    def test_bad_requests_reach_no_github(self):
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
            try:
                time.sleep(0.3)
                start = time.monotonic()
                got = s.ask(req("pr", "147"))
                self.assertLess(time.monotonic() - start, 1)
                self.assertIn("busy", got["refused"])
            finally:
                # Also when this test fails: connections left open are refused later, into
                # whatever test runs then.
                for c in idle:
                    c.close()

    def test_a_refusal_is_read_when_the_request_is_sent_after_it(self):
        """A connection over the bound is refused at once, without being read, and closed. A
        client that sends its request only then finds the connection closed; the refusal is
        still there to read. A loaded machine gives this order by itself (it is what failed
        test_connections_are_bounded with BrokenPipeError)."""
        with Service(max_clients=2, deadline=2.0) as s:
            idle = [s.ask(None, read=False) for _ in range(2)]
            try:
                got = s.ask(req("pr", "147"), late=True)
                self.assertIn("busy", got["refused"])
            finally:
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

    def test_main_refuses_without_its_socket(self):
        code = service.main()
        self.assertEqual(code, 1)


if __name__ == "__main__":
    unittest.main(verbosity=1)
