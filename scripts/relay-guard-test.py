#!/usr/bin/env python3
"""Tests of scripts/relay-guard.py with a fake relay on loopback: synthetic data only, nothing
of a real relay. Each case is one of the guard's promises: the route contract, one exchange at
a time, the durable in-flight record, quarantine on every unknown outcome, closed on missing
state, bounded admission, and logs without the request's content."""
import fcntl
import http.client
import http.server
import importlib.util
import json
import os
import shutil
import socket
import tempfile
import threading
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("relay_guard", HERE / "relay-guard.py")
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)

MARKER = "synthetic-invitation-marker"


class FakeRelay:
    """A relay stand-in: answers register with 200 after `delay` seconds, records how many
    exchanges overlapped, can hang, answer too much, or have its 'invocation' changed."""

    def __init__(self):
        self.delay, self.hang, self.oversize = 0.2, False, False
        self.active = self.peak = self.count = 0
        self.mutex = threading.Lock()
        self.invocation = ("inv-1", 100)
        self.on_request = None
        relay = self

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_POST(self):
                n = int(self.headers.get("Content-Length", "0"))
                self.rfile.read(n)
                with relay.mutex:
                    relay.active += 1
                    relay.count += 1
                    relay.peak = max(relay.peak, relay.active)
                try:
                    if relay.on_request:
                        relay.on_request()
                    if relay.hang:
                        time.sleep(3)
                    time.sleep(relay.delay)
                    body = b"x" * (g.MAX_RESPONSE + 1) if relay.oversize else b'{"user_id":"@a:relay.test"}'
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                finally:
                    with relay.mutex:
                        relay.active -= 1

            def do_GET(self):
                with relay.mutex:
                    relay.count += 1
                body = b'{"available":true}'
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.server.daemon_threads = True
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.port = self.server.server_address[1]

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class GuardCase(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="aip-guard-test-")
        self.state = os.path.join(self.dir, "state")
        os.mkdir(self.state, 0o700)
        Path(self.state, "initialized").write_text("1\n")
        self.relay = FakeRelay()
        self.lines = []
        self.start_guard()

    def start_guard(self, **kw):
        self.guard = g.Guard(("127.0.0.1", self.relay.port), self.state, lambda: self.relay.invocation,
                             log=self.lines.append, **kw)
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), g.make_handler(self.guard))
        self.server.daemon_threads = True
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.port = self.server.server_address[1]

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.relay.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def call(self, method="POST", target="/_matrix/client/v3/register", body=None):
        if body is None and method == "POST":
            body = json.dumps({"auth": {"type": "m.login.registration_token", "token": MARKER}}).encode()
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            c.request(method, target, body=body, headers={"Content-Type": "application/json"})
            r = c.getresponse()
            return r.status, r.read()
        finally:
            c.close()

    def state_files(self):
        return sorted(p for p in os.listdir(self.state) if p != "boundary.lock")


class Routes(GuardCase):
    def test_only_the_exact_routes_are_forwarded(self):
        for target in ("/_matrix/client/v3/register", "/_matrix/client/r0/register",
                       "/_matrix/client/v3/register?kind=user"):
            with self.subTest(target):
                self.assertEqual(self.call(target=target)[0], 200)
        for target in ("/_matrix/client/v1/register/m.login.registration_token/validity?token=x",
                       "/_matrix/client/v3/register/available?username=a"):
            with self.subTest(target):
                self.assertEqual(self.call("GET", target)[0], 200)
        forwarded = self.relay.count
        for method, target in (
                ("POST", "/_matrix/client/v3/register/"), ("POST", "/_matrix/client/v3/Register"),
                ("POST", "/_matrix/client/v3/regist%65r"), ("POST", "/_matrix/client//v3/register"),
                ("POST", "/_matrix/client/v3/../v3/register"), ("POST", "/_matrix/client/unstable/register"),
                ("POST", "/_matrix/client/v3/register?kind=guest"), ("POST", "/_matrix/client/v3/register?kind=user&x=1"),
                ("POST", "/_matrix/client/v3/register?kind"), ("POST", "/_matrix/client/v3/register/email/requestToken"),
                ("POST", "/_matrix/client/v3/register/msisdn/requestToken"), ("PUT", "/_matrix/client/v3/register"),
                ("GET", "/_matrix/client/v3/register"), ("POST", "/_matrix/client/v3/register/available"),
                ("POST", "http://127.0.0.1/_matrix/client/v3/register")):
            with self.subTest(method=method, target=target):
                self.assertEqual(self.call(method, target, body=b"{}" if method != "GET" else None)[0], 403)
        self.assertEqual(self.relay.count, forwarded, "a refused request reached the relay")

    def test_a_chunked_or_unbounded_body_is_refused(self):
        s = socket.create_connection(("127.0.0.1", self.port))
        s.sendall(b"POST /_matrix/client/v3/register HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
        self.assertIn(b" 403 ", s.recv(200))
        s.close()
        self.assertEqual(self.relay.count, 0)


class Boundary(GuardCase):
    def test_concurrent_registrations_reach_the_relay_one_at_a_time(self):
        results = []
        threads = [threading.Thread(target=lambda: results.append(self.call()[0])) for _ in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertEqual(self.relay.peak, 1)
        self.assertEqual(results.count(200), 6)
        self.assertEqual(self.state_files(), ["initialized"])

    def test_a_caller_that_leaves_does_not_end_the_exchange(self):
        self.relay.delay = 1.0
        s = socket.create_connection(("127.0.0.1", self.port))
        body = b'{"auth":{}}'
        s.sendall(b"POST /_matrix/client/v3/register HTTP/1.1\r\nHost: x\r\nContent-Length: %d\r\n\r\n%s" % (len(body), body))
        time.sleep(0.3)
        s.close()  # gone while the relay works
        started = time.monotonic()
        self.assertEqual(self.call()[0], 200)
        self.assertGreater(time.monotonic() - started, 0.5, "the second exchange did not wait for the first")
        self.assertEqual(self.relay.peak, 1)
        self.assertEqual(self.state_files(), ["initialized"])

    def test_admission_is_bounded(self):
        self.server.shutdown()
        self.server.server_close()
        self.start_guard(max_waiting=1, wait_seconds=0.5)
        self.relay.delay = 1.0
        first = threading.Thread(target=self.call)
        first.start()
        time.sleep(0.2)
        self.assertEqual(self.call()[0], 429)
        first.join()

    def test_recovery_holding_the_boundary_keeps_registration_out(self):
        self.server.shutdown()
        self.server.server_close()
        self.start_guard(wait_seconds=0.5)
        fd = os.open(os.path.join(self.state, "boundary.lock"), os.O_RDWR | os.O_CREAT, 0o600)
        fcntl.flock(fd, fcntl.LOCK_EX)
        try:
            self.assertEqual(self.call()[0], 429)
        finally:
            os.close(fd)
        self.assertEqual(self.relay.count, 0)
        self.assertEqual(self.call()[0], 200)

    def test_the_in_flight_record_is_on_disk_before_the_relay_is_asked(self):
        seen = []
        self.relay.on_request = lambda: seen.append(json.loads(Path(self.state, "inflight").read_text()))
        self.assertEqual(self.call()[0], 200)
        self.assertEqual(seen[0]["invocation"], "inv-1")
        self.assertEqual(seen[0]["pid"], 100)
        self.assertFalse(Path(self.state, "inflight").exists())


class Quarantine(GuardCase):
    def assert_quarantined(self, why):
        q = json.loads(Path(self.state, "quarantine").read_text())
        self.assertIn(why, q["why"])
        self.assertFalse(Path(self.state, "inflight").exists())
        count = self.relay.count
        self.relay.hang = self.relay.oversize = False
        self.assertEqual(self.call()[0], 503)
        self.assertEqual(self.relay.count, count, "a quarantined guard forwarded a registration")
        self.assertEqual(self.call("GET", "/_matrix/client/v3/register/available")[0], 200)

    def test_no_answer_within_the_bound(self):
        self.server.shutdown()
        self.server.server_close()
        self.start_guard(exchange_seconds=0.5)
        self.relay.hang = True
        self.assertEqual(self.call()[0], 503)
        self.assert_quarantined("no complete answer")

    def test_an_oversized_answer(self):
        self.relay.oversize = True
        self.assertEqual(self.call()[0], 503)
        self.assert_quarantined("no complete answer")

    def test_the_relay_restarted_during_the_exchange(self):
        self.relay.on_request = lambda: setattr(self.relay, "invocation", ("inv-2", 200))
        self.assertEqual(self.call()[0], 503)
        self.assert_quarantined("invocation changed")

    def test_the_relay_is_gone(self):
        self.relay.close()
        self.relay.close = lambda: None  # already closed
        self.assertEqual(self.call()[0], 503)
        self.assertTrue(Path(self.state, "quarantine").exists())

    def test_a_record_left_by_a_stopped_guard(self):
        Path(self.state, "inflight").write_text('{"invocation":"inv-0","pid":9,"since":0}\n')
        self.server.shutdown()
        self.server.server_close()
        self.start_guard()
        q = json.loads(Path(self.state, "quarantine").read_text())
        self.assertEqual(q["inflight"]["invocation"], "inv-0")
        self.assertEqual(self.call()[0], 503)
        self.assertEqual(self.relay.count, 0)

    def test_a_corrupt_record_is_still_a_quarantine(self):
        Path(self.state, "inflight").write_text("not json")
        self.server.shutdown()
        self.server.server_close()
        self.start_guard()
        self.assertTrue(Path(self.state, "quarantine").exists())
        self.assertEqual(self.call()[0], 503)


class Closed(GuardCase):
    def test_missing_state_is_closed_not_fresh(self):
        os.unlink(os.path.join(self.state, "initialized"))
        self.assertEqual(self.call()[0], 503)
        self.assertEqual(self.call("GET", "/_matrix/client/v3/register/available")[0], 503)
        self.assertEqual(self.relay.count, 0)

    def test_an_unknown_relay_invocation_is_closed(self):
        self.relay.invocation = None
        self.assertEqual(self.call()[0], 503)
        self.assertEqual(self.relay.count, 0)
        self.assertEqual(self.state_files(), ["initialized"])

    def test_an_unwritable_state_keeps_registration_closed(self):
        if os.geteuid() == 0:
            self.skipTest("root ignores folder modes")
        os.chmod(self.state, 0o500)
        try:
            self.assertEqual(self.call()[0], 503)
            self.assertEqual(self.relay.count, 0)
        finally:
            os.chmod(self.state, 0o700)


class Logs(GuardCase):
    def test_a_log_line_holds_no_content_of_the_request(self):
        self.call(target="/_matrix/client/v3/register?kind=user")
        self.call("GET", f"/_matrix/client/v1/register/m.login.registration_token/validity?token={MARKER}")
        self.call(target=f"/_matrix/client/v3/register?token={MARKER}")
        text = "\n".join(self.lines)
        self.assertNotIn(MARKER, text)
        self.assertNotIn("kind", text)
        self.assertNotIn("application/json", text)
        self.assertEqual(len(self.lines), 3)


if __name__ == "__main__":
    unittest.main()
