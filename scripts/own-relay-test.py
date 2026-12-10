#!/usr/bin/env python3
"""Tests of scripts/own-relay.py (Decision 008), with synthetic data only.

Unit tests always run. With AIP_TEST_TUWUNEL and AIP_TEST_CADDY naming the pinned binaries
(tuwunel 2.1.0 and caddy 2.11.9 for this machine), the relay's own configuration check, its
console, and the front's access rules are also run for real, on loopback and throwaway data.
What only a real server shows (the certificate, the firewall, reboots, systemd) is the
rehearsal's: Decision 008, "What must be shown before it is published".
"""
import http.client
import http.server
import importlib.util
import json
import os
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = Path(tempfile.mkdtemp(prefix="aip-own-relay-test-"))
os.environ["AIP_RELAY_TEST_ROOT"] = str(SCRATCH / "root")
spec = importlib.util.spec_from_file_location("own_relay", HERE / "own-relay.py")
r = importlib.util.module_from_spec(spec)
spec.loader.exec_module(r)

TUWUNEL = os.environ.get("AIP_TEST_TUWUNEL")
CADDY = os.environ.get("AIP_TEST_CADDY")


def tearDownModule():
    import shutil
    shutil.rmtree(SCRATCH, ignore_errors=True)


class Rendering(unittest.TestCase):
    def test_relay_configuration_holds_every_setting_of_the_card(self):
        t = r.render_relay_toml("relay.example.org", "a" * 64, False)
        for line in ('server_name = "relay.example.org"', 'ip_source = "rightmost_x_forwarded_for"',
                     'address = ["127.0.0.1"]', "enable = false",
                     "yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = false",
                     "grant_admin_to_first_user = false", "federate_by_default = false",
                     "save_unredacted_events = false", "allow_local = false", "allow_incoming = false",
                     "allow_outgoing = false", "domain_contains_allowlist = []",
                     "domain_explicit_allowlist = []", "url_contains_allowlist = []", 'filter = "warn"'):
            self.assertIn(line, t)
        self.assertIn("[global.registration.guests]\nenable = false", t)
        self.assertIn("[global.federation]\nenable = false", t)
        self.assertIn("[global.registration]\nenable = true", r.render_relay_toml("relay.example.org", "a" * 64, True))
        with self.assertRaises(r.Stop):
            r.render_relay_toml('evil"name', "a", True)

    def test_front_restricted_and_open(self):
        restricted = r.render_caddyfile("relay.example.org", {"mode": "restricted", "allow": ["192.0.2.7/32"]})
        self.assertIn("@outsider not remote_ip 192.0.2.7/32", restricted)
        self.assertIn("respond @outsider 403", restricted)
        self.assertLess(restricted.index("respond @outsider 403"), restricted.index("reverse_proxy @client"))
        self.assertIn("route {", restricted)
        self.assertNotIn("client_ip", restricted)
        self.assertNotIn("trusted_proxies", restricted)
        self.assertIn("disable_http_challenge", restricted)
        self.assertIn("auto_https disable_redirects", restricted)
        self.assertIn("admin off", restricted)
        self.assertIn("@media path /_matrix/media/* /_matrix/client/v1/media/*", restricted)
        self.assertNotIn("\tlog", restricted)
        opened = r.render_caddyfile("relay.example.org", {"mode": "open", "allow": []})
        self.assertNotIn("remote_ip", opened)

    def test_firewall(self):
        t = r.render_nft(["192.0.2.0/24", "2001:db8::/32"])
        self.assertIn("policy drop;", t)
        self.assertIn("tcp dport 22 ip saddr { 192.0.2.0/24 } accept", t)
        self.assertIn("tcp dport 22 ip6 saddr { 2001:db8::/32 } accept", t)
        self.assertIn("tcp dport 443 accept", t)
        self.assertIn("udp sport 67 udp dport 68 accept", t)
        self.assertNotIn("dport 80", t)
        self.assertTrue(t.splitlines()[2].startswith("delete table"), "the load replaces the table")

    def test_units_hold_the_interlock(self):
        units = r.render_units("/usr/sbin/nft")
        for unit in ("aip-relay.service", "aip-relay-front.service"):
            self.assertIn(f"ConditionPathExists=!{r.MARK_STOPPED}", units[unit])
            self.assertIn(f"ConditionPathExists=!{r.MARK_INCOMPLETE}", units[unit])
            self.assertIn("LogNamespace=aip-relay", units[unit])
            self.assertIn("NoNewPrivileges=yes", units[unit])
        self.assertIn("CapabilityBoundingSet=CAP_NET_BIND_SERVICE", units["aip-relay-front.service"])
        self.assertIn("CapabilityBoundingSet=\n", units["aip-relay.service"])
        self.assertIn("MaxRetentionSec=7day", r.render_journal_conf())
        self.assertIn("SystemMaxUse=200M", r.render_journal_conf())


class Checks(unittest.TestCase):
    def test_addresses(self):
        self.assertEqual(r.parse_addresses(["192.0.2.7", "192.0.2.7/32"], "x"), ["192.0.2.7/32"])
        for bad in (["0.0.0.0/0"], ["::/0"], ["10.0.0.0/7"], ["192.0.2.1/24"], ["nope"], []):
            with self.subTest(bad), self.assertRaises(r.Stop):
                r.parse_addresses(bad, "x")

    def test_names(self):
        self.assertEqual(r.check_name("relay.example.org"), "relay.example.org")
        for bad in ("Relay.example.org", "relay", "relay.example.org.", "xn--x.example.org", "a_b.example.org", "a.b/c"):
            with self.subTest(bad), self.assertRaises(r.Stop):
                r.check_name(bad)

    def test_handles(self):
        tokens = ["tok-one", "tok-two"]
        self.assertEqual(r.resolve_handle(tokens, r.handle("tok-two")), "tok-two")
        with self.assertRaises(r.Stop):
            r.resolve_handle(tokens, "deadbeef")
        with self.assertRaises(r.Stop):
            r.resolve_handle(tokens, "xyz")
        # Two tokens sharing an 8-digit handle (found by the birthday bound): refused; a
        # longer handle resolves.
        import hashlib
        seen, i = {}, 0
        while True:
            t = f"tok{i}"
            h = hashlib.sha256(t.encode()).hexdigest()[:8]
            if h in seen:
                a, b = seen[h], t
                break
            seen[h] = t
            i += 1
        with self.assertRaises(r.Stop) as cm:
            r.resolve_handle([a, b], h)
        self.assertIn("share the handle", str(cm.exception))
        self.assertEqual(r.resolve_handle([a, b], hashlib.sha256(a.encode()).hexdigest()[:16]), a)

    def test_token_parsing_and_expiry(self):
        text = ("Found 2 registration tokens:\n• AbC123 --- Token used 0 times. Expires after 1 uses or in 6.99 days \n"
                "  (2099-12-17 09:44:51).\n• ZzZ999 --- Token used 1 times. Expires after 1 uses or in 2 days (2099-01-01 00:00:00).")
        entries = r.parse_tokens(text)
        self.assertEqual([e["token"] for e in entries], ["AbC123", "ZzZ999"])
        self.assertTrue(r.usable(entries[0]))
        self.assertFalse(r.usable(entries[1]), "used up")
        self.assertFalse(r.usable(dict(entries[0], expires="2000-01-01 00:00:00")), "expired")
        self.assertFalse(r.usable(entries[0], now=4102444800 + 10**9), "past its time, read as UTC")


@unittest.skipUnless(TUWUNEL, "AIP_TEST_TUWUNEL not set")
class RealRelay(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(dir=SCRATCH))
        (self.dir / "db").mkdir()
        conf = r.render_relay_toml("relay.example.org", "b" * 64, True).replace(
            f'database_path = "{r.DATA}"', f'database_path = "{self.dir / "db"}"')
        self.conf = self.dir / "relay.toml"
        self.conf.write_text(conf)

    def test_the_relay_accepts_its_configuration(self):
        out = subprocess.run([TUWUNEL, "-c", str(self.conf), "--maintenance", "--execute", "server shutdown"],
                             capture_output=True, text=True, timeout=180)
        self.assertEqual(out.returncode, 0, out.stdout[-2000:] + out.stderr[-2000:])

    def test_console_issues_lists_and_revokes_without_a_token_in_argv(self):
        c = r.Console(str(self.conf), as_user=None, binary=TUWUNEL)
        issued = c.command("token issue --once --max-age 1d")
        m = r.ISSUED_RE.search(issued.replace("\n", " "))
        self.assertTrue(m, issued)
        token = m.group(1)
        argv = Path(f"/proc/{c.pid}/cmdline").read_bytes()
        self.assertNotIn(token.encode(), argv)
        listed = r.parse_tokens(c.command("token list"))
        self.assertEqual([e["token"] for e in listed], [token])
        self.assertTrue(r.usable(listed[0]))
        self.assertIn("revoked successfully", c.command(f"token revoke {token}"))
        self.assertEqual(r.parse_tokens(c.command("token list")), [])
        self.assertEqual(c.shutdown(), 0)


class _Echo(http.server.BaseHTTPRequestHandler):
    def _answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        body = json.dumps({"path": self.path, "xff": self.headers.get_all("X-Forwarded-For")}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = _answer

    def log_message(self, *a):
        pass


@unittest.skipUnless(CADDY, "AIP_TEST_CADDY not set")
class RealFront(unittest.TestCase):
    def free_port(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            return s.getsockname()[1]

    def config(self, access, port):
        text = r.render_caddyfile("relay.test", access, internal_tls=True).replace(
            "relay.test:443", f"relay.test:{port}").replace(r.FRONT, str(self.dir / "front"))
        path = self.dir / f"Caddyfile-{access['mode']}"
        path.write_text(text)
        return path

    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(dir=SCRATCH))
        (self.dir / "front").mkdir()

    def test_both_modes_validate(self):
        for access in ({"mode": "restricted", "allow": ["192.0.2.7/32", "2001:db8::/32"]}, {"mode": "open", "allow": []}):
            path = self.config(access, 18443)
            out = subprocess.run([CADDY, "validate", "--config", str(path), "--adapter", "caddyfile"],
                                 capture_output=True, text=True, env={**os.environ, "HOME": str(self.dir)})
            self.assertEqual(out.returncode, 0, out.stderr[-1500:])

    def run_front(self, access):
        try:
            backend = http.server.ThreadingHTTPServer(("127.0.0.1", r.BACKEND_PORT), _Echo)
        except OSError:
            self.skipTest(f"port {r.BACKEND_PORT} is in use here")
        threading.Thread(target=backend.serve_forever, daemon=True).start()
        self.addCleanup(backend.server_close)
        self.addCleanup(backend.shutdown)
        port = self.free_port()
        path = self.config(access, port)
        proc = subprocess.Popen([CADDY, "run", "--config", str(path), "--adapter", "caddyfile"],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                env={**os.environ, "HOME": str(self.dir), "XDG_DATA_HOME": str(self.dir)})
        self.addCleanup(proc.wait)
        self.addCleanup(proc.terminate)
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                break
            except OSError:
                time.sleep(0.1)
        ctx = ssl.create_default_context()
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE  # tls internal: a local CA; the real one is the rehearsal's

        class Conn(http.client.HTTPSConnection):
            def connect(self):
                sock = socket.create_connection(("127.0.0.1", port), timeout=10)
                self.sock = ctx.wrap_socket(sock, server_hostname="relay.test")

        def get(path, data=None, headers=None):
            for attempt in range(50):  # the local certificate is made after the port opens
                try:
                    return once(path, data, headers)
                except ssl.SSLError:
                    time.sleep(0.2)
            return once(path, data, headers)

        def once(path, data=None, headers=None):
            c = Conn("relay.test", port)
            c.request("POST" if data is not None else "GET", path, body=data,
                      headers={"Host": "relay.test", **(headers or {})})
            resp = c.getresponse()
            out = resp.status, resp.read()
            c.close()
            return out
        return get

    def test_restricted_refuses_an_unlisted_peer_whatever_its_headers(self):
        get = self.run_front({"mode": "restricted", "allow": ["192.0.2.7/32"]})
        self.assertEqual(get("/_matrix/client/versions")[0], 403)
        code, _ = get("/_matrix/client/versions", headers={"X-Forwarded-For": "192.0.2.7"})
        self.assertEqual(code, 403, "a client's own X-Forwarded-For does not widen access")

    def test_open_front_forwards_only_the_client_api_and_replaces_forwarded_headers(self):
        get = self.run_front({"mode": "restricted", "allow": ["127.0.0.1/32"]})
        code, body = get("/_matrix/client/versions", headers={"X-Forwarded-For": "198.51.100.9"})
        self.assertEqual(code, 200)
        seen = json.loads(body)
        self.assertEqual(seen["path"], "/_matrix/client/versions")
        self.assertEqual(seen["xff"], ["127.0.0.1"], "the relay sees the direct peer, never the client's claim")
        for path in ("/_matrix/media/v3/download/x/y", "/_matrix/client/v1/media/download/x/y",
                     "/_matrix/federation/v1/version", "/_matrix/key/v2/server", "/_synapse/admin/v1/users",
                     "/_tuwunel/admin", "/"):
            with self.subTest(path):
                self.assertEqual(get(path)[0], 404)
        code, _ = get("/_matrix/client/v3/register", data=b"x" * (1024 * 1024 + 1))
        self.assertEqual(code, 413, "over the front's 1 MB limit")


if __name__ == "__main__":
    unittest.main(verbosity=1)
