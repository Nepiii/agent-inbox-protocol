#!/usr/bin/env python3
"""Tests of scripts/own-relay.py (Decision 008), with synthetic data only.

Unit tests always run. With AIP_TEST_TUWUNEL and AIP_TEST_CADDY naming the pinned binaries
(tuwunel 2.1.0 and caddy 2.11.9 for this machine), the relay's own configuration check, its
console, and the front's access rules are also run for real, on loopback and throwaway data.
What only a real server shows (the certificate, the firewall, reboots, systemd) is the
rehearsal's: Decision 008, "What must be shown before it is published".
"""
import base64
import contextlib
import http.client
import http.server
import importlib.util
import io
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
from types import SimpleNamespace
from unittest import mock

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
        self.assertIn('"errcode":"M_FORBIDDEN"', restricted)
        self.assertIn("header @outsider Content-Type application/json", restricted)
        self.assertLess(restricted.index("respond @outsider"), restricted.index("reverse_proxy @client"))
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
        entries = r.limited(r.inventory(text))
        self.assertEqual([e["token"] for e in entries], ["AbC123", "ZzZ999"])
        self.assertTrue(r.usable(entries[0]))
        self.assertFalse(r.usable(entries[1]), "used up")
        self.assertFalse(r.usable(dict(entries[0], expires="2000-01-01 00:00:00")), "expired")
        self.assertFalse(r.usable(entries[0], now=4102444800 + 10**9), "past its time, read as UTC")


class Identity(unittest.TestCase):
    """install refuses, before any change, relay data made under another name (017)."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.at("/"), ignore_errors=True)

    def lay(self, relay=None, front=None, access=None, data=True):
        if data:
            r.at(r.DATA).mkdir(parents=True)
            (r.at(r.DATA) / "000001.sst").write_bytes(b"synthetic relay data")
        r.at(r.ETC).mkdir(parents=True, exist_ok=True)
        if relay:
            r.at(f"{r.ETC}/relay.toml").write_text(r.render_relay_toml(relay, "synthetic-static", False))
        if front:
            r.at(f"{r.ETC}/Caddyfile").write_text(
                r.render_caddyfile(front, {"name": front, "mode": "restricted", "allow": ["192.0.2.7/32"]}))
        if access:
            r.at(r.STATE).mkdir(parents=True, exist_ok=True)
            r.at(r.ACCESS).write_text(json.dumps({"name": access, "mode": "restricted", "allow": []}))

    def snapshot(self):
        return {str(q): q.read_bytes() for q in sorted(r.at("/").rglob("*")) if q.is_file()}

    def test_a_first_install_has_nothing_to_compare(self):
        r.check_identity("relay.example.org")

    def test_an_existing_matching_setup_proceeds(self):
        self.lay("relay.example.org", "relay.example.org", "relay.example.org")
        r.check_identity("relay.example.org")
        self.assertEqual(r.installed_identity()["relay"], "relay.example.org")
        self.assertEqual(r.installed_identity()["front"], "relay.example.org")

    def test_a_mismatched_setup_is_refused_and_nothing_changes(self):
        for relay, front, access in (("old.example.org",) * 3,
                                     ("old.example.org", "relay.example.org", "relay.example.org"),
                                     ("relay.example.org", "old.example.org", "relay.example.org"),
                                     ("relay.example.org", "relay.example.org", "old.example.org")):
            with self.subTest(relay=relay, front=front, access=access):
                self.setUp()
                self.lay(relay, front, access)
                before = self.snapshot()
                with self.assertRaisesRegex(r.Stop, "another name.*old.example.org.*nothing was changed"):
                    r.check_identity("relay.example.org")
                self.assertEqual(self.snapshot(), before)

    def test_data_without_its_configuration_is_refused(self):
        self.lay(relay=None, front=None, access=None)
        before = self.snapshot()
        with self.assertRaisesRegex(r.Stop, "no .*relay.toml names it"):
            r.check_identity("relay.example.org")
        self.assertEqual(self.snapshot(), before)

    def test_a_relay_toml_not_as_install_writes_it_is_refused(self):
        self.lay("relay.example.org")
        conf = r.at(f"{r.ETC}/relay.toml")
        conf.write_text(conf.read_text().replace('server_name = "relay.example.org"', "server_name='relay.example.org'"))
        with self.assertRaisesRegex(r.Stop, "no single server_name line"):
            r.check_identity("relay.example.org")


class GuardWiring(unittest.TestCase):
    """The registration guard as own-relay installs it (Decision 017)."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.at("/"), ignore_errors=True)
        r.at(r.GUARD).mkdir(parents=True)
        r.at(r.ETC).mkdir(parents=True)
        self.addCleanup(setattr, r, "ACTIVATION_OWNER", r.ACTIVATION_OWNER)
        r.ACTIVATION_OWNER = os.getuid()  # root's role in production
        r.at(r.STATE).mkdir(parents=True, exist_ok=True)
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "paths": [], "units": [], "users": []}), 0o600)
        unit = r.at(r.UNITS["aip-relay-guard.service"])  # a server this version installed
        unit.parent.mkdir(parents=True, exist_ok=True)
        unit.write_text("synthetic\n")

    def test_registration_reaches_the_relay_only_through_the_guard(self):
        c = r.render_caddyfile("relay.example.org", {"name": "relay.example.org", "mode": "open", "allow": []})
        guard, backend = f"127.0.0.1:{r.GUARD_PORT}", f"127.0.0.1:{r.BACKEND_PORT}"
        self.assertIn("@register path /_matrix/client/r0/register /_matrix/client/v3/register\n", c)
        self.assertIn("@registerlike path_regexp registerlike (?i)^/_matrix/client/.*register\n", c)
        lines = [l.strip() for l in c.splitlines()]
        order = [l for l in lines if l.startswith("reverse_proxy")]
        self.assertEqual(order, [f"reverse_proxy @register {guard}", f"reverse_proxy @registerlike {guard}",
                                 f"reverse_proxy @confirm {guard}", f"reverse_proxy @delete {guard}",
                                 f"reverse_proxy @client {backend}"], "the guard's routes come first")
        self.assertNotIn("/_tuwunel", c)
        self.assertNotIn("/_synapse", c)

    def test_the_guard_unit(self):
        u = r.render_units("/usr/sbin/nft")["aip-relay-guard.service"]
        self.assertIn("User=aip-relay-guard\n", u)
        self.assertIn(f"--listen 127.0.0.1:{r.GUARD_PORT} --backend 127.0.0.1:{r.BACKEND_PORT} "
                      f"--state {r.GUARD} --unit aip-relay.service --activation {r.ACTIVATION} "
                      f"--cgroup {r.RELAY_CGROUP}\n", u)
        self.assertIn(f"ReadWritePaths={r.GUARD}\n", u)
        self.assertIn("NoNewPrivileges=yes", u)
        self.assertIn(f"ConditionPathExists=!{r.MARK_INCOMPLETE}", u)
        self.assertEqual(r.files_for("relay.example.org", {"name": "relay.example.org", "mode": "open", "allow": []},
                                     False, ["192.0.2.0/24"], "/usr/sbin/nft")[r.GUARD_SCRIPT][0],
                         (HERE / "relay-guard.py").read_text())

    def test_initialized_once_then_missing_is_closed(self):
        m = r.Manifest()
        r.init_guard_state(m)
        self.assertEqual(r.guard_state(), "not activated")
        self.assertTrue(m.data["guard_initialized"])
        r.at(f"{r.GUARD}/initialized").unlink()
        r.init_guard_state(r.Manifest())
        self.assertEqual(r.guard_state(), "not initialized", "missing expected state was recreated")

    def reopen(self, gone=(True, "stopped"), live=(True, "proven", "inv-2"), boundary_held=False,
               before=None, after=None):
        calls, seen = [], {}
        host = FakeHost({})
        host.systemctl = lambda *a, check=True: calls.append(a) or subprocess.CompletedProcess(a, 0, "", "")
        before = before or {"ActiveState": "active", "InvocationID": "inv-1", "MainPID": "10",
                            "ControlGroup": r.RELAY_CGROUP, "KillMode": "control-group"}
        after = after or (lambda: {"ActiveState": "active", "InvocationID": live[2], "MainPID": "20"})
        for name in ("relay_gone", "relay_live_identity", "GUARD_WAIT", "RELAY_PROOF_SECONDS", "unit_props"):
            self.addCleanup(setattr, r, name, getattr(r, name))
        r.relay_gone = lambda h, cg: seen.setdefault("cgroup", cg) and gone
        r.relay_live_identity = lambda h: live
        r.unit_props = lambda h, unit: before if ("stop", "aip-relay.service") not in calls else after()
        r.GUARD_WAIT = 0.5
        r.RELAY_PROOF_SECONDS = 1
        if boundary_held:
            import fcntl
            fd = os.open(r.at(f"{r.GUARD}/boundary.lock"), os.O_RDWR | os.O_CREAT, 0o600)
            fcntl.flock(fd, fcntl.LOCK_EX)
            self.addCleanup(os.close, fd)
        self.calls = calls
        r.cmd_registration_reopen(host)
        self.seen = seen
        return calls

    def activate(self):
        r.Manifest().own("paths", r.ACTIVATION)  # as registration-activate records it
        r.at(r.ACTIVATION).write_text("1\n")
        os.chmod(r.at(r.ACTIVATION), 0o644)

    @staticmethod
    def record(invocation="0000000000000000000000000000000a", cgroup=None):
        return {"invocation": invocation, "pid": 9, "cgroup": cgroup or r.RELAY_CGROUP, "since": 0}

    def quarantine(self, inflight="default"):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.activate()
        rec = self.record() if inflight == "default" else inflight
        r.at(f"{r.GUARD}/quarantine").write_text(json.dumps({"why": "synthetic", "inflight": rec}) + "\n")

    PROOFS = {"guard_live_identity": lambda h: (True, "synthetic"), "guard_refuses_a_token_elsewhere": lambda: True,
              "guard_refuses_registration": lambda: True, "before_the_guard": lambda: False, "stopped": lambda: True}

    @staticmethod
    def waits(seconds):
        """What happens while a check waits: nothing."""

    def guard_failures(self, starting, **changed):
        """What `status` says of the guard as a failure, with every other proof as in a working relay."""
        out = io.StringIO()
        with mock.patch.multiple(r, **{**self.PROOFS, **changed}), mock.patch.object(r.time, "sleep", self.waits), \
                contextlib.redirect_stdout(out):
            r.status(FakeHost(), quiet=True, **({"starting": True} if starting else {}))
        return [x for x in out.getvalue().splitlines() if "FAIL registration guard" in x]

    def test_a_quarantine_the_guard_is_shown_to_hold_does_not_keep_the_relay_down(self):
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        self.quarantine()
        before = r.at(f"{r.GUARD}/quarantine").read_bytes()
        self.assertEqual(self.guard_failures(True), [])
        self.assertEqual(len(self.guard_failures(False)), 1, "any other look, registration-activate's too, is strict")
        for name, broken in {"another program, or not running": {"guard_live_identity": lambda h: (False, "x")},
                             "it passes invitations on": {"guard_refuses_a_token_elsewhere": lambda: False},
                             "it does not refuse a registration": {"guard_refuses_registration": lambda: False}}.items():
            self.assertEqual(len(self.guard_failures(True, **broken)), 1, name)
        for rec in (None, self.record(cgroup="/x.slice/y"), {"invocation": "x"}):
            self.quarantine(rec)
            self.assertEqual(len(self.guard_failures(True)), 1, "a record that the guard would not write")
        self.quarantine()
        self.assertEqual(r.at(f"{r.GUARD}/quarantine").read_bytes(), before, "looking changes nothing")
        # Its own record is needed: no file is no evidence, whatever is reported, and an in-flight one is not enough.
        record, going = r.at(f"{r.GUARD}/quarantine"), r.at(f"{r.GUARD}/inflight")
        record.unlink()
        self.assertEqual(r.unsettled_records(), (set(), []))
        self.assertEqual(len(self.guard_failures(True, guard_state=lambda: "quarantine")), 1)
        going.write_text(json.dumps(self.record()) + "\n")
        self.assertEqual(len(self.guard_failures(True, guard_state=lambda: "quarantine")), 1)
        self.assertEqual(len(self.guard_failures(True)), 1, "still in flight after every try")
        # A sign-up was cut off by the stop: the guard that starts makes its record a quarantine, a moment later.
        tries = []

        def guard_starts(seconds):
            tries.append(seconds)
            if len(tries) == 2:
                self.quarantine(json.loads(going.read_text()))
                going.unlink()
        with mock.patch.object(self, "waits", guard_starts):
            self.assertEqual(self.guard_failures(True), [])
        self.assertEqual((len(tries), r.guard_state()), (2, "quarantine"))
        going.write_text("{")
        self.assertEqual(len(self.guard_failures(True)), 1, "a good record beside one that cannot be read")
        going.unlink()
        for state in ("not initialized", "unreadable"):
            self.assertEqual(len(self.guard_failures(True, guard_state=lambda: state)), 1, state)

    def test_only_a_start_makes_the_exception_and_it_still_stops_a_broken_relay(self):
        for fine in (True, False):
            asked, down = [], []
            with mock.patch.multiple(r, status=lambda h, **how: asked.append(how) or fine, backend_registration=lambda: "off",
                                     stop_stray_consoles=lambda h: None, stop_services=lambda h: down.append(1)):
                if fine:
                    r.commit_and_start(FakeHost())
                else:
                    with self.assertRaisesRegex(r.Stop, "stopped again"):
                        r.commit_and_start(FakeHost())
            self.assertEqual((asked[0], down, r.incomplete()), ({"quiet": True, "starting": True}, [] if fine else [1], not fine))
        source = Path(r.__file__).read_text()
        self.assertEqual(source.count("starting=True"), 1, "no other caller")

    def test_reopen_needs_the_old_relay_gone(self):
        self.quarantine()
        with self.assertRaisesRegex(r.Stop, "could not prove the relay stopped.*stays closed"):
            self.reopen(gone=(False, "processes remain"))
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_needs_the_new_relay_proven(self):
        self.quarantine()
        with self.assertRaisesRegex(r.Stop, "not proven.*stays closed"):
            self.reopen(live=(False, "not the pinned build", None))
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_waits_for_an_exchange_in_progress(self):
        self.quarantine()
        with self.assertRaisesRegex(r.Stop, "still in progress"):
            self.reopen(boundary_held=True)
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_clears_only_after_both_proofs(self):
        self.quarantine()
        r.at(f"{r.GUARD}/inflight").write_text(json.dumps(self.record()) + "\n")
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            calls = self.reopen()
        self.assertEqual(said.getvalue().splitlines()[-1], "own-relay: registration-reopen: done. The relay was restarted "
                         "and the registration guard reopened. Run status to check whether registration is enabled. "
                         "Check accounts for any made before the stop")
        self.assertEqual(r.guard_state(), "open")
        self.assertIn(("stop", "aip-relay.service"), calls)
        self.assertIn(("start", "aip-relay.service"), calls)
        self.assertLess(calls.index(("stop", "aip-relay.service")), calls.index(("start", "aip-relay.service")))

    def test_reopen_restores_missing_state_only_after_the_proofs(self):
        with self.assertRaisesRegex(r.Stop, "not proven"):
            self.reopen(live=(False, "no answer", None))
        self.assertEqual(r.guard_state(), "not initialized")
        self.reopen()
        self.assertEqual(r.guard_state(), "not activated", "initialized again, never activated")

    def test_reopen_leaves_a_fenced_quiet_guard_alone(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.assertEqual(self.reopen(), [], "no restart for a guard that is only fenced")

    def test_reopen_never_activates(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        r.at(f"{r.GUARD}/quarantine").write_text(json.dumps({"why": "x", "inflight": self.record()}) + "\n")
        self.assertEqual(r.guard_state(), "not activated", "the fence comes before the quarantine")
        self.reopen()
        self.assertFalse(r.at(r.ACTIVATION).exists())
        self.assertEqual(r.guard_state(), "not activated")

    def invite_attempt(self):
        """invite through the real AdminOp: the refusal must come before its first change."""
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "paths": [r.ACTIVATION], "units": [], "users": [],
                                             "guard_initialized": True}), 0o600)
        self.addCleanup(setattr, r, "Console", r.Console)
        r.Console = lambda *a, **k: (_ for _ in ()).throw(AssertionError("console reached"))
        self.addCleanup(setattr, r, "stop_services", r.stop_services)
        r.stop_services = lambda *a, **k: (_ for _ in ()).throw(AssertionError("services stopped"))
        stdout = sys.stdout
        self.addCleanup(setattr, sys, "stdout", stdout)
        sys.stdout = type("Tty", (), {"isatty": lambda self: True, "write": stdout.write, "flush": stdout.flush})()
        with self.assertRaises(r.Stop) as cm:
            r.cmd_invite(FakeHost({}), 7)
        self.assertFalse(r.at(r.MARK_INCOMPLETE).exists(), "the relay was marked before the refusal")
        return str(cm.exception)

    def test_invitations_are_blocked_while_fenced_before_any_change(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.assertRegex(self.invite_attempt(), "fenced.*nothing was issued")

    def test_an_installed_guard_with_its_state_missing_blocks_invitations(self):
        import shutil
        shutil.rmtree(r.at(r.GUARD))
        self.assertRegex(self.invite_attempt(), "state is missing.*nothing was issued")

    def test_a_quarantine_blocks_invitations_before_any_change(self):
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "paths": [], "guard_initialized": True}), 0o600)
        self.quarantine()
        self.assertRegex(r.invitations_blocked(), "quarantined .registration-reopen.*nothing was changed")

    def test_an_activation_file_nobody_recorded_is_refused_and_kept(self):
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "paths": [], "guard_initialized": True}), 0o600)
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        r.write_file(r.ACTIVATION, "someone's", 0o644)
        self.assertRegex(r.invitations_blocked(), "not made by registration-activate.*nothing was changed")
        with self.assertRaisesRegex(r.Stop, "not made by registration-activate.*Nothing was changed"):
            self.run_activation()
        with self.assertRaisesRegex(r.Stop, "registration-activated exists and is not this command's"):
            r.check_conflicts(FakeHost({("id", "-u"): (1, "")}), r.Manifest())
        self.assertEqual(r.at(r.ACTIVATION).read_text(), "someone's")

    def test_an_activation_the_guard_could_have_written_does_not_count(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.activate()
        os.chmod(r.at(r.ACTIVATION), 0o664)
        self.assertEqual(r.guard_state(), "not activated")
        self.assertRegex(self.invite_attempt(), "fenced")

    def test_reopen_refuses_another_kill_mode_or_group(self):
        self.quarantine()
        for before, why in (({"KillMode": "process"}, "KillMode"),
                            ({"ControlGroup": "/system.slice/other.service"}, "not its unit's own group")):
            with self.subTest(why):
                props = {"ActiveState": "active", "InvocationID": "inv-1", "MainPID": "10",
                         "ControlGroup": r.RELAY_CGROUP, "KillMode": "control-group", **before}
                with self.assertRaisesRegex(r.Stop, why):
                    self.reopen(before=props)
        self.quarantine(self.record(cgroup="/x.slice/y"))
        with self.assertRaisesRegex(r.Stop, "cannot be verified.*own group"):
            self.reopen()
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_says_fenced_when_not_activated(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        r.at(f"{r.GUARD}/quarantine").write_text(json.dumps({"why": "x", "inflight": self.record()}) + "\n")
        lines = []
        self.addCleanup(setattr, r, "say", r.say)
        r.say = lines.append
        self.reopen()
        self.assertEqual(lines[-1], "registration-reopen: recovered; the relay was restarted, and registration stays fenced: "
                         "protected registration is not activated. Check accounts for any made before the stop")

    def run_activation(self, proven=(True, []), status=True, refuses=True, answer="activate"):
        with mock.patch.multiple(r, live_identity=lambda h: proven, status=lambda h, quiet=False: status,
                                 guard_refuses_a_token_elsewhere=lambda: refuses, ACTIVATION_OWNER=os.getuid()):
            r.at(r.ETC).mkdir(parents=True, exist_ok=True)
            self.asked = []
            r.cmd_registration_activate(FakeHost({}), lambda q: self.asked.append(q) or answer)
            return r.guard_state()

    def test_activation_opens_registration_only_when_everything_is_proven(self):
        r.at(r.ACTIVATION).unlink(missing_ok=True)
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        for kw, why in (({"proven": (False, ["guard NOT proven: synthetic"])}, "guard NOT proven: synthetic"),
                        ({"status": False}, "status has a failed check"),
                        ({"refuses": False}, "does not refuse a registration token outside")):
            with self.subTest(why), self.assertRaisesRegex(r.Stop, why + ".*nothing was changed"):
                self.run_activation(**kw)
            self.assertFalse(r.at(r.ACTIVATION).exists())
        self.assertEqual(self.run_activation(), "open")
        self.assertEqual(r.at(r.ACTIVATION).stat().st_mode & 0o777, 0o644)
        self.assertEqual(self.run_activation(proven=(False, [])), "open", "a second run changes nothing")

    def test_activation_says_first_that_earlier_invitations_work_again(self):
        r.at(r.ACTIVATION).unlink(missing_ok=True)
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        r.write_file(r.INVITES, json.dumps({"at": "2026-12-26 10:00:00", "entries": [
            {"handle": "aa", "uses": 0, "max": 1, "expires": "2099-01-01 00:00:00"},
            {"handle": "bb", "uses": 1, "max": 1, "expires": "2099-01-01 00:00:00"}]}), 0o600)
        before = r.at(r.INVITES).read_text()
        said = io.StringIO()
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(said), \
                self.assertRaisesRegex(r.Stop, "not confirmed.*nothing was changed"):
            self.run_activation(answer="yes")
        for words in ("usable again", "1 such invitation", "2026-12-26 10:00:00", "uninvite", "same expiry"):
            self.assertIn(words, said.getvalue())
        self.assertFalse(r.at(r.ACTIVATION).exists())
        self.assertEqual(self.run_activation(), "open")
        self.assertEqual(len(self.asked), 1)
        self.assertEqual(r.at(r.INVITES).read_text(), before)
        self.assertIn(r.ACTIVATION, r.Manifest().data["paths"], "teardown knows the file")

    def test_activation_never_skips_an_unsettled_exchange(self):
        r.at(r.ACTIVATION).unlink(missing_ok=True)
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.quarantine()
        r.at(r.ACTIVATION).unlink()
        with self.assertRaisesRegex(r.Stop, "registration-reopen first"):
            self.run_activation()
        self.assertFalse(r.at(r.ACTIVATION).exists())

    def test_the_guard_and_the_front_cover_the_same_requests_of_the_pinned_relay(self):
        spec = importlib.util.spec_from_file_location("relay_guard", Path(r.__file__).with_name("relay-guard.py"))
        g = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(g)
        self.assertEqual(set(r.CONFIRM_POST), g.AUTH_POST)
        self.assertEqual(g.ROUTES_READ_FROM, r.RELAY_VERSION, "read the relay's source again for this version")

    def test_reopen_needs_the_old_control_group_known(self):
        self.quarantine()
        with self.assertRaisesRegex(r.Stop, "control group is unknown"):
            self.reopen(before={"ActiveState": "active", "InvocationID": "inv-1", "MainPID": "10", "ControlGroup": "",
                                "KillMode": "control-group"})
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_needs_a_new_invocation(self):
        self.quarantine()
        with self.assertRaisesRegex(r.Stop, "not a new one"):
            self.reopen(live=(True, "proven", "inv-1"))
        self.quarantine(self.record())
        with self.assertRaisesRegex(r.Stop, "not a new one"):
            self.reopen(live=(True, "proven", "0000000000000000000000000000000a"))
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_needs_the_relay_stable_across_the_check(self):
        self.quarantine()
        flips = iter([{"ActiveState": "active", "InvocationID": "inv-2", "MainPID": "20"},
                      {"ActiveState": "active", "InvocationID": "inv-3", "MainPID": "30"}] * 5)
        with self.assertRaisesRegex(r.Stop, "changed during the check"):
            self.reopen(after=lambda: next(flips))
        self.assertEqual(r.guard_state(), "quarantine")

    def test_reopen_checks_the_control_group_it_saw_before_the_stop(self):
        self.quarantine()
        self.reopen()
        self.assertEqual(self.seen["cgroup"], "/system.slice/aip-relay.service")

    def test_reopen_handles_a_standalone_in_flight_record(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.activate()
        r.at(f"{r.GUARD}/inflight").write_text(json.dumps(self.record()) + "\n")
        with self.assertRaisesRegex(r.Stop, "not a new one"):
            self.reopen(live=(True, "proven", "0000000000000000000000000000000a"))
        self.reopen()
        self.assertEqual(r.guard_state(), "open")

    def test_reopen_refuses_records_it_cannot_verify(self):
        for label, files in {
                "unreadable in-flight": {"inflight": "not json"},
                "in-flight without a group": {"inflight": json.dumps({"invocation": "inv-0", "pid": 9})},
                "quarantine without its in-flight part": {"quarantine": json.dumps({"why": "x", "inflight": None})},
                "unreadable quarantine": {"quarantine": "{"}}.items():
            with self.subTest(label):
                self.setUp()
                r.at(f"{r.GUARD}/initialized").write_text("1\n")
                self.activate()
                for name, text in files.items():
                    r.at(f"{r.GUARD}/{name}").write_text(text)
                with self.assertRaisesRegex(r.Stop, "cannot be verified"):
                    self.reopen()
                for name, text in files.items():
                    self.assertEqual(r.at(f"{r.GUARD}/{name}").read_text(), text, "a record was changed")

    def test_reopen_refuses_odd_or_empty_records_before_any_stop(self):
        import shutil
        for label, make in {
                "dangling link": lambda p: os.symlink("/nonexistent", p),
                "a folder": lambda p: p.mkdir(),
                "empty invocation": lambda p: p.write_text(json.dumps(self.record(invocation=""))),
                "not systemd's form": lambda p: p.write_text(json.dumps(self.record(invocation="inv-0")))}.items():
            with self.subTest(label):
                self.setUp()
                r.at(f"{r.GUARD}/initialized").write_text("1\n")
                self.activate()
                path = r.at(f"{r.GUARD}/inflight")
                make(path)
                with self.assertRaisesRegex(r.Stop, "cannot be verified"):
                    self.reopen()
                self.assertNotIn(("stop", "aip-relay.service"), self.calls, "the relay was stopped first")
                self.assertTrue(os.path.lexists(path), "the record was removed")
                self.assertNotEqual(r.guard_state(), "open")

    def test_invitations_need_positive_evidence_of_the_install(self):
        import shutil
        shutil.rmtree(r.at(r.GUARD))  # the guard's folder alone would be contradicting evidence
        def manifest(**data):
            r.write_file(r.MANIFEST, json.dumps({"committed": {}, "paths": [], "units": [], "users": [], **data}), 0o600)
        legacy = {"committed": {f"{r.ETC}/relay.toml": "x", f"{r.ETC}/Caddyfile": "y"},
                  "units": ["aip-relay.service", "aip-relay-front.service", "aip-relay-firewall.service"]}
        r.at(r.MANIFEST).unlink()
        self.assertRegex(r.invitations_blocked(), "no readable record of its install")
        r.write_file(r.MANIFEST, "not json", 0o600)
        self.assertRegex(r.invitations_blocked(), "no readable record")
        manifest()
        self.assertRegex(r.invitations_blocked(), "incomplete", "an empty record is not a legacy install")
        manifest(committed=legacy["committed"])
        self.assertRegex(r.invitations_blocked(), "incomplete", "no relay units recorded")
        manifest(**legacy, users=["aip-relay-guard"])
        self.assertRegex(r.invitations_blocked(), "disagree", "a guard user without the guard's flag")
        manifest(committed={**legacy["committed"], r.GUARD_SCRIPT: "z"}, units=legacy["units"])
        self.assertRegex(r.invitations_blocked(), "disagree", "a committed guard without its flag")
        manifest(**legacy)
        self.assertIsNone(r.invitations_blocked(), "a complete relay from before the guard is unchanged")
        r.at(r.GUARD).mkdir()
        self.assertRegex(r.invitations_blocked(), "disagree", "a guard folder on disk without the flag")

    def test_reopen_on_an_open_guard_changes_nothing(self):
        r.at(f"{r.GUARD}/initialized").write_text("1\n")
        self.activate()
        self.assertEqual(self.reopen(), [])


class RelayGone(unittest.TestCase):
    """relay_gone reads the kernel's own record of the control group (descendants included)."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.at("/"), ignore_errors=True)
        self.addCleanup(setattr, r, "unit_props", r.unit_props)
        r.unit_props = lambda h, u: {"ActiveState": "inactive"}
        self.cg = "/system.slice/aip-relay.service"

    def events(self, text):
        d = r.at(f"/sys/fs/cgroup{self.cg}")
        d.mkdir(parents=True, exist_ok=True)
        (d / "cgroup.events").write_text(text)

    def test_gone_or_empty_is_gone(self):
        self.assertTrue(r.relay_gone(None, self.cg)[0])
        self.events("populated 0\nfrozen 0\n")
        self.assertTrue(r.relay_gone(None, self.cg)[0])

    def test_anything_else_is_not(self):
        self.events("populated 1\nfrozen 0\n")
        self.assertFalse(r.relay_gone(None, self.cg)[0])
        self.assertFalse(r.relay_gone(None, "?")[0], "an unknown control group")
        self.assertFalse(r.relay_gone(None, "")[0])
        (r.at(f"/sys/fs/cgroup{self.cg}") / "cgroup.events").unlink()
        self.assertFalse(r.relay_gone(None, self.cg)[0], "unreadable")
        r.unit_props = lambda h, u: {"ActiveState": "deactivating"}
        self.assertFalse(r.relay_gone(None, "/x")[0])


class LiveIdentity(unittest.TestCase):
    """The front's identity is read from the live process and its TLS answer (017)."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.at("/"), ignore_errors=True)
        for d in (r.LIB, r.ETC, r.STATE, "/proc/4242"):
            r.at(d).mkdir(parents=True, exist_ok=True)
        r.at(f"{r.LIB}/caddy").write_bytes(b"synthetic front program")
        caddyfile = r.render_caddyfile("relay.example.org", {"name": "relay.example.org", "mode": "open", "allow": []})
        r.at(f"{r.ETC}/Caddyfile").write_text(caddyfile)
        r.write_file(r.MANIFEST, json.dumps({"committed": {f"{r.ETC}/Caddyfile": r.sha256_file(r.at(f"{r.ETC}/Caddyfile"))},
                                             "paths": [], "units": [], "users": []}), 0o600)
        os.symlink(str(r.at(f"{r.LIB}/caddy")), r.at("/proc/4242/exe"))
        ticks = os.sysconf("SC_CLK_TCK")
        boot = int(time.time()) - 1000
        r.at("/proc/stat").write_text(f"cpu  1 2 3\nbtime {boot}\n")
        started_ticks = int((time.time() + 5 - boot) * ticks)  # started after the files were written
        r.at("/proc/4242/stat").write_text("4242 (caddy) S " + " ".join(["0"] * 18) + f" {started_ticks} 0 0\n")
        r.at("/proc/4242/cmdline").write_bytes(
            b"\0".join(x.encode() for x in (f"{r.LIB}/caddy", "run", "--config", f"{r.ETC}/Caddyfile",
                                             "--adapter", "caddyfile")) + b"\0")
        arch = os.uname().machine
        pins = dict(r.CADDY_PINS)
        pins[arch] = (pins[arch][0], pins[arch][1], r.sha256_file(r.at(f"{r.LIB}/caddy")))
        for name, value in (("CADDY_PINS", pins), ("certificate", lambda n: ("valid", f"certificate for {n}: valid")),
                            ("unit_props", lambda h, u: {"ActiveState": "active", "MainPID": "4242"})):
            self.addCleanup(setattr, r, name, getattr(r, name))
            setattr(r, name, value)

    def test_the_pinned_front_as_committed_serving_the_name(self):
        ok, why = r.front_live_identity(None, "relay.example.org")
        self.assertTrue(ok, why)

    def test_each_doubt_is_a_no(self):
        cases = {
            "another name": lambda: None,
            "not the pinned build": lambda: r.at(f"{r.LIB}/caddy").write_bytes(b"something else"),
            "not started with the installed Caddyfile": lambda: r.at("/proc/4242/cmdline").write_bytes(b"caddy\0run\0"),
            "not as committed": lambda: r.at(f"{r.ETC}/Caddyfile").write_text("changed\n"),
            "not valid": lambda: setattr(r, "certificate", lambda n: ("invalid", f"certificate for {n}: not valid")),
            "unreadable": lambda: os.unlink(r.at("/proc/4242/exe")),
            "inactive": lambda: setattr(r, "unit_props", lambda h, u: {"ActiveState": "inactive"}),
            "changed after it started": lambda: r.at("/proc/4242/stat").write_text(
                "4242 (caddy) S " + " ".join(["0"] * 18) + " 1 0 0\n"),
            "start time unreadable": lambda: r.at("/proc/4242/stat").unlink(),
        }
        for label, spoil in cases.items():
            with self.subTest(label):
                self.setUp()
                spoil()
                ok, why = r.front_live_identity(None, "other.example.org" if label == "another name" else "relay.example.org")
                self.assertFalse(ok, f"{label}: {why}")


class GuardIdentity(unittest.TestCase):
    """The running guard is the committed program, started as its unit is written, after it last changed."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.at("/"), ignore_errors=True)
        for d in (r.LIB, r.STATE, "/proc/5151"):
            r.at(d).mkdir(parents=True, exist_ok=True)
        r.at(r.GUARD_SCRIPT).write_text("# synthetic guard program\n")
        r.write_file(r.MANIFEST, json.dumps({"committed": {r.GUARD_SCRIPT: r.sha256_file(r.at(r.GUARD_SCRIPT))},
                                             "paths": [], "units": [], "users": []}), 0o600)
        argv = ["/usr/bin/python3", "-I", r.GUARD_SCRIPT, "--listen", f"127.0.0.1:{r.GUARD_PORT}", "--backend",
                f"127.0.0.1:{r.BACKEND_PORT}", "--state", r.GUARD, "--unit", "aip-relay.service",
                "--activation", r.ACTIVATION, "--cgroup", r.RELAY_CGROUP]
        r.at("/proc/5151/cmdline").write_bytes(b"\0".join(a.encode() for a in argv) + b"\0")
        boot = int(time.time()) - 1000
        r.at("/proc/stat").write_text(f"btime {boot}\n")
        ticks = int((time.time() + 5 - boot) * os.sysconf("SC_CLK_TCK"))
        r.at("/proc/5151/stat").write_text("5151 (python3) S " + " ".join(["0"] * 18) + f" {ticks} 0\n")
        self.addCleanup(setattr, r, "unit_props", r.unit_props)
        r.unit_props = lambda h, unit: {"ActiveState": "active", "MainPID": "5151"}

    def test_the_committed_guard(self):
        ok, why = r.guard_live_identity(None)
        self.assertTrue(ok, why)

    def test_each_doubt_is_a_no(self):
        for label, spoil in {
                "another command line": lambda: r.at("/proc/5151/cmdline").write_bytes(b"python3\0x\0"),
                "changed after start": lambda: r.at("/proc/5151/stat").write_text("5151 (p) S " + "0 " * 18 + "1 0\n"),
                "not as committed": lambda: r.at(r.GUARD_SCRIPT).write_text("# another program\n")}.items():
            with self.subTest(label):
                self.setUp()
                spoil()
                self.assertFalse(r.guard_live_identity(None)[0], label)


class FakeHost:
    """Records every command; answers by the first matching rule (a tuple prefix -> result)."""

    def __init__(self, rules=None):
        self.calls, self.rules = [], dict(rules or {})

    def run(self, cmd, check=True, **kw):
        self.calls.append(tuple(cmd))
        for prefix, answer in self.rules.items():
            if tuple(cmd[:len(prefix)]) == prefix:
                code, out = answer() if callable(answer) else answer
                if check and code != 0:
                    raise r.Stop(f"{cmd[0]} failed")
                return subprocess.CompletedProcess(cmd, code, out, "")
        return subprocess.CompletedProcess(cmd, 0, "", "")

    def systemctl(self, *args, check=True):
        return self.run(["systemctl", *args], check=check)

    inventory = []  # sequence of process_inventory answers; [] when empty means "none left"

    def process_inventory(self):
        self.calls.append(("inventory",))
        return self.inventory.pop(0) if self.inventory else []

    def signal_managed(self, pid, sig):
        self.calls.append(("signal", pid, sig))

    def is_root(self):
        return True


class Faults(unittest.TestCase):
    """Fault paths, on a scratch root with a fake host: nothing here needs root or systemd."""

    def setUp(self):
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        r.ROOT.mkdir(parents=True)

    def test_a_stop_that_fails_or_is_not_proven_raises(self):
        for rules in ({("systemctl", "stop"): (1, ""), ("systemctl", "is-active"): (0, "deactivating\n")},
                      {("systemctl", "is-active", "aip-relay.service"): (0, "active\n")}):
            with self.subTest(rules), self.assertRaises(r.Stop):
                r.stop_services(FakeHost(rules))
        r.stop_services(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}))
        # A first install: the units are not loaded, so 'stop' fails, yet they are inactive.
        r.stop_services(FakeHost({("systemctl", "stop"): (5, ""), ("systemctl", "is-active"): (3, "inactive\n")}))

    def test_activation_never_swaps_after_a_failed_stop(self):
        host = FakeHost({("systemctl", "stop"): (1, ""), ("systemctl", "is-active"): (0, "active\n")})
        m = r.Manifest()
        target = f"{r.ETC}/relay.toml"
        with self.assertRaises(r.Stop):
            r.activate(host, m, {target: ("new", 0o640, None, None)}, r.ROOT, binaries=False)
        self.assertFalse(r.at(target).exists(), "nothing was written")
        self.assertTrue(r.incomplete(), "the mark stays: systemd starts nothing")

    def test_activation_refuses_a_path_it_does_not_own(self):
        foreign = f"{r.ETC}/relay.toml"
        r.at(foreign).parent.mkdir(parents=True)
        r.at(foreign).write_text("someone else's")
        with self.assertRaises(r.Stop):
            r.activate(FakeHost(), r.Manifest(), {foreign: ("new", 0o640, None, None)}, r.ROOT, binaries=False)
        self.assertEqual(r.at(foreign).read_text(), "someone else's")
        self.assertFalse(r.incomplete(), "refused before anything was marked")

    def test_conflicts_refuse_foreign_paths_users_and_tables(self):
        r.at(r.ETC).mkdir(parents=True)
        host = FakeHost({("id", "-u", "aip-relay"): (0, "999\n"),
                         ("nft", "-j", "list", "ruleset"): (0, json.dumps({"nftables": [
                             {"chain": {"family": "inet", "table": "filter", "name": "input", "hook": "input"}}]}))})
        with self.assertRaises(r.Stop) as cm:
            r.check_conflicts(host, r.Manifest())
        text = str(cm.exception)
        self.assertIn(f"{r.ETC} exists and is not this command's", text)
        self.assertIn("a user named aip-relay exists", text)
        self.assertIn("another firewall chain is attached to the network (inet filter input", text)
        r.at(r.STATE).mkdir(parents=True)
        with self.assertRaises(r.Stop) as cm:
            r.check_conflicts(FakeHost(), r.Manifest())
        self.assertIn("without this command's manifest", str(cm.exception))

    def test_a_missing_program_is_a_failed_command_not_a_crash(self):
        host = r.Host()
        out = host.run(["aip-no-such-program-xyz"], check=False)
        self.assertEqual(out.returncode, 127)
        with self.assertRaises(r.Stop):
            host.run(["aip-no-such-program-xyz"])

    def test_prerequisites_are_installed_by_the_operator(self):
        orig = r.shutil.which
        self.addCleanup(setattr, r.shutil, "which", orig)
        r.shutil.which = lambda name: None if name in ("nft", "zstd") else orig(name)
        with self.assertRaises(r.Stop) as cm:
            r.check_prerequisites()
        self.assertIn("sudo apt-get install nftables zstd", str(cm.exception))
        self.assertIn("nothing was changed", str(cm.exception))

    def test_the_firewall_read_is_authoritative_and_fails_closed(self):
        empty = json.dumps({"nftables": [{"metainfo": {"version": "1.0.6"}}]})
        self.assertEqual(r.firewall_problems(FakeHost({("nft",): (0, empty)})), [], "verified empty")
        cases = {
            "read failure": FakeHost({("nft",): (1, "")}),
            "missing nft": FakeHost({("nft",): (127, "")}),
            "malformed JSON": FakeHost({("nft",): (0, "{not json")}),
            "no list": FakeHost({("nft",): (0, json.dumps({"nftables": "x"}))}),
            "a restrictive policy with no rules": FakeHost({("nft",): (0, json.dumps({"nftables": [
                {"chain": {"family": "ip", "table": "filter", "name": "INPUT", "hook": "input", "policy": "drop"}}]}))}),
            "an output filter": FakeHost({("nft",): (0, json.dumps({"nftables": [
                {"chain": {"family": "inet", "table": "x", "name": "out", "hook": "output", "policy": "accept"}}]}))}),
        }
        for label, host in cases.items():
            with self.subTest(label):
                self.assertTrue(r.firewall_problems(host), label)
        ours = json.dumps({"nftables": [{"chain": {"family": "inet", "table": r.NFT_TABLE, "name": "input",
                                                   "hook": "input", "policy": "drop"}}]})
        self.assertEqual(r.firewall_problems(FakeHost({("nft",): (0, ours)})), [], "its own table is not a conflict")
        other = ours.replace('"inet"', '"ip"')
        self.assertTrue(r.firewall_problems(FakeHost({("nft",): (0, other)})), "the same name in another family is")

    def test_legacy_iptables_tables_in_the_kernel_are_refused(self):
        empty = json.dumps({"nftables": []})
        proc = r.at("/proc/net/ip_tables_names")
        proc.parent.mkdir(parents=True)
        proc.write_text("")
        self.assertEqual(r.firewall_problems(FakeHost({("nft",): (0, empty)})), [], "the module loaded, no table")
        proc.write_text("filter\n")
        problems = r.firewall_problems(FakeHost({("nft",): (0, empty)}))
        self.assertTrue(any("legacy iptables tables are loaded (filter" in p for p in problems), problems)
        proc.chmod(0o000)
        try:
            if os.geteuid() != 0:
                problems = r.firewall_problems(FakeHost({("nft",): (0, empty)}))
                self.assertTrue(any("could not be read" in p for p in problems), problems)
        finally:
            proc.chmod(0o644)

    def test_the_rollback_is_armed_and_proven_before_the_new_rules_load(self):
        host = FakeHost({("systemctl", "is-active"): (3, "inactive\n")})
        stage = r.ROOT / "stage"
        stage.mkdir()
        (stage / "firewall.nft").write_text("new rules")
        files = {f"{r.ETC}/firewall.nft": ("new rules", 0o600, None, None), "_ssh_from": ["192.0.2.0/24"]}
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("could not be armed", str(cm.exception))
        loads = [c for c in host.calls if c[1:2] == ("-f",) and c[-1].endswith("stage/firewall.nft")]
        self.assertEqual(loads, [], "the new rules were never loaded")

    def test_confirmation_needs_a_distinct_allowed_connection(self):
        r.write_file(f"{r.STATE}/firewall-pending", json.dumps({
            "nonce": "n1", "unit": "u", "session": "192.0.2.5 50000 10.0.0.2 22",
            "allowed": ["192.0.2.0/24"]}), 0o600)
        env = os.environ.copy()
        try:
            os.environ["SSH_CONNECTION"] = "192.0.2.5 50000 10.0.0.2 22"
            with self.assertRaises(r.Stop):
                r.confirm_firewall("n1")
            os.environ["SSH_CONNECTION"] = "198.51.100.7 50001 10.0.0.2 22"
            with self.assertRaises(r.Stop):
                r.confirm_firewall("n1")
            os.environ.pop("SSH_CONNECTION")
            with self.assertRaises(r.Stop):
                r.confirm_firewall("n1")
            os.environ["SSH_CONNECTION"] = "192.0.2.5 50001 10.0.0.2 22"
            with self.assertRaises(r.Stop):
                r.confirm_firewall("wrong")
            r.confirm_firewall("n1")
            self.assertEqual(r.at(f"{r.STATE}/firewall-confirm").read_text().strip(), "n1")
        finally:
            os.environ.clear()
            os.environ.update(env)

    def test_units_need_the_firewall(self):
        units = r.render_units("/usr/sbin/nft")
        for unit in ("aip-relay.service", "aip-relay-front.service"):
            self.assertIn("Requires=aip-relay-firewall.service", units[unit])

    def test_teardown_is_manifest_only_and_keeps_a_manifest_when_it_fails(self):
        m = r.Manifest()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "restricted", "allow": []}), 0o600)
        ours = f"{r.ETC}/Caddyfile"
        stuck = f"{r.LIB}/locked"
        r.write_file(ours, "x", 0o644)
        (r.at(stuck) / "f").parent.mkdir(parents=True)
        (r.at(stuck) / "f").write_text("x")
        for path in (ours, stuck, f"{stuck}/f"):  # a listed file that cannot be removed: a failure
            m.own("paths", path)
        foreign = r.at(f"{r.ETC}/not-ours")
        foreign.write_text("keep me")
        r.at(stuck).chmod(0o500)  # its file cannot be removed: a failed removal
        try:
            ok = r.teardown(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}),
                            confirm=lambda _: "relay.example.org")
        finally:
            r.at(stuck).chmod(0o700)
        self.assertFalse(ok)
        self.assertFalse(r.at(ours).exists(), "its own file went")
        self.assertEqual(foreign.read_text(), "keep me", "a path it did not make stays")
        left = json.loads(r.at(r.MANIFEST).read_text())
        self.assertIn(f"{stuck}/f", left["paths"], "the manifest keeps what is left, to run teardown again")
        self.assertTrue(r.at(r.ACCESS).exists(), "state is kept while teardown is partial")
        ok = r.teardown(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}),
                        confirm=lambda _: "relay.example.org")
        self.assertTrue(ok)
        self.assertFalse(r.at(stuck).exists())
        self.assertEqual(foreign.read_text(), "keep me")
        self.assertFalse(r.at(r.MANIFEST).exists())

    def test_teardown_after_an_install_cut_off_behind_the_firewall_takes_the_table(self):
        """Cut off before the firewall unit is recorded: teardown removes the table, or says it could not."""
        nothing = lambda *a, **k: None  # noqa: E731

        class CutOff(BaseException):
            pass

        def cut(host, files, stage):
            raise CutOff
        args = SimpleNamespace(name="relay.example.org", ssh_from=["192.0.2.0/24"], allow_from=["192.0.2.0/24"])
        for table_goes in (True, False):
            with self.subTest(table_goes=table_goes):
                with mock.patch.multiple(r, check_clone=lambda: "0" * 40, check_system=lambda h: "aarch64", check_conflicts=nothing,
                                         check_name_resolves=lambda n: ["192.0.2.1"], check_prerequisites=nothing,
                                         check_ssh_session=nothing, check_identity=nothing, ensure_users=nothing,
                                         validate_staged=nothing, firewall_problems=lambda h: [], stage_binaries=nothing,
                                         apply_firewall=cut), \
                        contextlib.redirect_stdout(io.StringIO()), self.assertRaises(CutOff):
                    r.install(FakeHost(), args)
                self.assertFalse(r.Manifest().owns("units", "aip-relay-firewall.service"))
                host, said = FakeHost({("systemctl", "is-active"): (3, "inactive\n")}), io.StringIO()
                with mock.patch.multiple(r, live_fingerprint=lambda h: None if table_goes else "still there"), \
                        contextlib.redirect_stdout(said):
                    self.assertEqual(r.teardown(host, confirm=lambda _: "?"), table_goes)
                self.assertIn(("nft", "delete", "table", "inet", r.NFT_TABLE), host.calls)
                self.assertEqual("not shown absent" in said.getvalue(), not table_goes)

    def install_up_to_the_firewall(self, host, loads=lambda *a: None):
        """The real install; `loads` stands where the firewall is applied, and ends it."""
        nothing = lambda *a, **k: None  # noqa: E731
        args = SimpleNamespace(name="relay.example.org", ssh_from=["192.0.2.0/24"], allow_from=["192.0.2.0/24"])
        with mock.patch.multiple(r, check_clone=lambda: "0" * 40, check_system=lambda h: "aarch64",
                                 check_name_resolves=lambda n: ["192.0.2.1"], check_prerequisites=nothing,
                                 check_ssh_session=nothing, check_identity=nothing, ensure_users=nothing,
                                 validate_staged=nothing, stage_binaries=nothing, apply_firewall=loads), \
                contextlib.redirect_stdout(io.StringIO()):
            r.install(host, args)

    def table_host(self, tables, ruleset='{"nftables": []}'):
        return FakeHost({("id", "-u"): (1, ""), ("nft", "-j"): (0, ruleset), ("nft", "list", "tables"): tables,
                         ("systemctl", "is-active"): (3, "inactive\n")})

    TABLE = (0, "table inet aip_relay\n")

    def test_a_table_of_this_name_without_a_record_is_somebody_elses(self):
        changed = lambda h: [c for c in h.calls if c[0] == "nft" and c[1:2] not in (("-j",), ("list",))]  # noqa: E731
        for tables in (self.TABLE, (1, "")):  # there, or not readable
            host = self.table_host(tables)
            with self.assertRaisesRegex(r.Stop, "refused, nothing changed"):
                self.install_up_to_the_firewall(host)
            self.assertFalse(r.at(r.STATE).exists())
            self.assertEqual(changed(host), [])
        # It appears after the first check: seen again under the lock, and never recorded.
        seen = iter([(0, ""), self.TABLE])
        host = self.table_host(lambda: next(seen))
        with self.assertRaisesRegex(r.Stop, "refused before the firewall change"):
            self.install_up_to_the_firewall(host)
        self.assertFalse(r.Manifest().owns("nft", True))
        self.assertEqual(changed(host), [])
        # Teardown of what that install did make leaves it, and says so.
        said = io.StringIO()
        host = self.table_host(self.TABLE)
        with contextlib.redirect_stdout(said):
            self.assertTrue(r.teardown(host, confirm=lambda _: "?"))
        self.assertIn("teardown: left as it is: an nftables table inet aip_relay is loaded", said.getvalue())
        self.assertEqual(changed(host), [])
        self.assertEqual(r.foreign_table(self.table_host((0, "table inet aip_relay_2\ntable ip aip_relay\n")), r.Manifest()), [])

    RULES_NEW, RULES_BEFORE = "a" * 16, "b" * 16

    def waiting(self, **kw):
        """A waiting change exactly as the real apply_firewall leaves it when it is cut off after the load."""
        class CutOff(BaseException):
            pass

        def loads(cmd, check=True, **_):
            host.calls.append(tuple(cmd))
            if "-f" in cmd and "systemd-run" not in cmd:
                raise CutOff
            out = "active" if "is-active" in cmd else ""
            return subprocess.CompletedProcess(cmd, 0, out, "")
        host = FakeHost()
        host.run = loads
        rules = f'table inet aip_relay {{\n\tcomment "aip-relay {self.RULES_NEW}"\n}}\n'
        with mock.patch.multiple(r, live_fingerprint=lambda h: None), contextlib.redirect_stdout(io.StringIO()), \
                self.assertRaises(CutOff):
            r.apply_firewall(host, {f"{r.ETC}/firewall.nft": (rules, 0o600, "root", "root"), "_ssh_from": ["192.0.2.0/24"]}, r.ROOT)
        path = r.at(f"{r.STATE}/firewall-pending")
        record = json.loads(path.read_text())
        self.assertEqual((record["new"], record["previous"]), (self.RULES_NEW, None))
        path.write_text(json.dumps({**record, **kw}))
        return record

    def table_with(self, fingerprint):
        host = self.table_host(self.TABLE)
        host.rules = {("nft", "list", "table", "inet"): (0, f'comment "aip-relay {fingerprint}"' if fingerprint else "comment"), **host.rules}
        return host

    def test_an_older_table_is_known_by_its_unit_or_a_whole_waiting_change(self):
        class Reached(BaseException):
            pass

        def reached(*a):
            raise Reached
        for known, live in (("unit", None), ("new rules", self.RULES_NEW), ("previous rules", self.RULES_BEFORE)):
            with self.subTest(known):
                m = r.Manifest()
                m.own("paths", r.STATE)
                if known == "unit":
                    m.own("units", "aip-relay-firewall.service")
                else:
                    self.waiting(previous=self.RULES_BEFORE if known == "previous rules" else None)
                with self.assertRaises(Reached):
                    self.install_up_to_the_firewall(self.table_with(live), reached)
                self.assertTrue(r.Manifest().owns("nft", True))
                r.at(f"{r.STATE}/firewall-pending").unlink(missing_ok=True)
                m = r.Manifest()
                m.data.update(nft=False, units=[])
                m.save()

    def damaged(self):
        whole = self.waiting()
        less = lambda k: {x: v for x, v in whole.items() if x != k}  # noqa: E731
        bad = {f"no {k}": less(k) for k in whole} | {
            "only a unit": {"unit": whole["unit"]}, "another unit": {**whole, "unit": "ssh"}, "another nonce": {**whole, "nonce": "f" * 16},
            "a short nonce": {**whole, "nonce": "f"}, "another file": {**whole, "rollback_file": "/etc/passwd"},
            "a file of another change": {**whole, "rollback_file": f"{r.STATE}/firewall-rollback-{'f' * 16}.nft"},
            "no fingerprint": {**whole, "new": "unknown"}, "no new rules": {**whole, "new": None}, "a bad previous one": {**whole, "previous": "unknown"},
            "no addresses": {**whole, "allowed": []}, "a bad address": {**whole, "allowed": ["192.0.2.0/24", "x"]}, "one text": {**whole, "allowed": "192.0.2.1"},
            "a list": [1], "empty": {}, "null": None, "a number": 5}
        return [(k, json.dumps(v)) for k, v in bad.items()] + [("not JSON", "{"), ("an empty file", "")]

    def test_a_damaged_record_stops_everything_before_any_part_of_it_is_used(self):
        """Also where the firewall's unit is recorded: no service stopped, no rollback fenced, no file removed."""
        cases = self.damaged()
        path, victim = r.at(f"{r.STATE}/firewall-pending"), r.at("/etc/passwd")
        victim.parent.mkdir(parents=True, exist_ok=True)
        victim.write_text("theirs")
        m = r.Manifest()
        m.own("paths", r.STATE)
        r.write_file(f"{r.DATA}/db", "data", 0o600)
        m.own("paths", r.DATA)
        for unit in (True, False):
            m.data["units"] = ["aip-relay-firewall.service"] if unit else []
            m.save()
            for name, text in cases:
                with self.subTest(name, unit=unit):
                    path.write_text(text)
                    before = sorted(str(p) for p in r.at(r.STATE).rglob("*"))
                    host = self.table_with(self.RULES_NEW)
                    self.assertFalse(r.loaded_by_waiting_change(host))
                    with self.assertRaisesRegex(r.Stop, "is damaged"):
                        r.teardown(host, confirm=lambda _: "?")
                    with self.assertRaisesRegex(r.Stop, "is damaged"):
                        r.reconcile_pending_firewall(host)
                    self.assertFalse([c for c in host.calls if c[0] != "nft" or c[1] not in ("-j", "list")], "nothing was done")
                    with self.assertRaisesRegex(r.Stop, "is damaged" if unit else "no record of making it"):
                        self.install_up_to_the_firewall(host)
                    self.assertFalse([c for c in host.calls if c[0] == "systemctl" and c[1] != "is-active"], "no service was touched")
                    self.assertFalse(r.Manifest().owns("nft", True))
                    self.assertEqual((path.read_text(), victim.read_text()), (text, "theirs"))
                    self.assertLessEqual(set(before), {str(p) for p in r.at(r.STATE).rglob("*")}, "nothing was removed")

    def test_a_whole_record_does_not_prove_other_rules_in_force(self):
        self.waiting()
        r.Manifest().own("paths", r.STATE)
        for live in ("c" * 16, None):
            host = self.table_with(live)
            with self.assertRaisesRegex(r.Stop, "no record of making it"):
                self.install_up_to_the_firewall(host)
            self.assertFalse(r.Manifest().owns("nft", True))
        said, host = io.StringIO(), self.table_with("c" * 16)
        with contextlib.redirect_stdout(said):
            self.assertTrue(r.teardown(host, confirm=lambda _: "?"))
        self.assertFalse([c for c in host.calls if c[:2] == ("nft", "delete")], "the table stays")
        self.assertIn("left as it is: an nftables table inet aip_relay", said.getvalue())

    def test_teardown_destroys_nothing_after_a_failed_stop(self):
        m = r.Manifest()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "restricted", "allow": []}), 0o600)
        data = f"{r.DATA}/db-file"
        r.write_file(data, "the relay's data", 0o600)
        m.own("paths", r.DATA)
        m.own("units", "aip-relay.service")
        m.own("nft", True)
        before = r.at(r.MANIFEST).read_text()
        host = FakeHost({("systemctl", "stop"): (1, ""), ("systemctl", "is-active"): (0, "active\n")})
        with self.assertRaises(r.Stop):
            r.teardown(host, confirm=lambda _: "relay.example.org")
        self.assertEqual(r.at(data).read_text(), "the relay's data")
        self.assertEqual(r.at(r.MANIFEST).read_text(), before, "the recovery state is unchanged")
        self.assertFalse([c for c in host.calls if c[:2] == ("systemctl", "disable")], "no disable")
        self.assertFalse([c for c in host.calls if c[:1] == ("nft",)], "the firewall is untouched")

    def fw_case(self, live_sequence, confirm):
        """apply_firewall with a fake live table whose fingerprint follows live_sequence."""
        r.CONFIRM_SECONDS = 6
        new = r.render_nft(["192.0.2.0/24"])
        previous = r.render_nft(["198.51.100.0/24"])
        r.write_file(f"{r.ETC}/firewall.nft", previous, 0o600)
        stage = r.ROOT / "stage"
        stage.mkdir()
        (stage / "firewall.nft").write_text(new)
        seq = iter(live_sequence)
        current = {"fp": next(seq)}

        def tables():
            return 0, "table inet aip_relay\n" if current["fp"] else ""

        def table():
            fp = current["fp"]
            try:
                current["fp"] = next(seq)
            except StopIteration:
                pass
            return 0, f'table inet aip_relay {{\n\tcomment "aip-relay {fp}"\n}}\n'
        host = FakeHost({("systemctl", "is-active"): lambda: (0, "active\n") if not self.timer_stopped else (3, "inactive\n"),
                         ("systemctl", "stop"): lambda: (setattr(self, "timer_stopped", True) or (0, "")),
                         ("nft", "list", "tables"): tables, ("nft", "list", "table"): table})
        self.timer_stopped = False
        files = {f"{r.ETC}/firewall.nft": (new, 0o600, None, None), "_ssh_from": ["192.0.2.0/24"]}
        if confirm:
            saved = os.environ.get("SSH_CONNECTION")
            self.addCleanup(lambda: os.environ.pop("SSH_CONNECTION", None) if saved is None
                            else os.environ.__setitem__("SSH_CONNECTION", saved))
            os.environ["SSH_CONNECTION"] = "192.0.2.9 40000 10.0.0.2 22"
            orig = r.time.sleep

            def sleep(n):
                pending = json.loads(r.at(f"{r.STATE}/firewall-pending").read_text())
                r.write_file(f"{r.STATE}/firewall-confirm", pending["nonce"] + "\n", 0o600)
                orig(0)
            r.time.sleep = sleep
            self.addCleanup(setattr, r.time, "sleep", orig)
        self.addCleanup(setattr, r, "CONFIRM_SECONDS", 120)
        return host, files, stage, r.nft_fingerprint(new), r.nft_fingerprint(previous)

    def test_a_confirmation_counts_only_with_the_new_rules_shown_in_force(self):
        new_fp, prev_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"])), r.nft_fingerprint(r.render_nft(["198.51.100.0/24"]))
        host, files, stage, _, _ = self.fw_case([prev_fp, prev_fp, prev_fp, prev_fp], confirm=True)
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("may have run first", str(cm.exception))
        self.assertTrue(r.at(f"{r.STATE}/firewall-pending").exists(), "recovery records kept")

    def test_an_unconfirmed_change_reports_only_what_it_can_show(self):
        new_fp, prev_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"])), r.nft_fingerprint(r.render_nft(["198.51.100.0/24"]))
        host, files, stage, _, _ = self.fw_case([prev_fp] + [new_fp] * 50, confirm=False)
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("NOT shown in force", str(cm.exception))
        self.assertTrue(r.at(f"{r.STATE}/firewall-pending").exists(), "recovery records kept")

    def test_an_unconfirmed_change_with_a_shown_rollback(self):
        import shutil
        new_fp, prev_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"])), r.nft_fingerprint(r.render_nft(["198.51.100.0/24"]))
        host, files, stage, _, _ = self.fw_case([prev_fp, new_fp, new_fp, prev_fp, prev_fp, prev_fp], confirm=False)
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("shown back in force", str(cm.exception))
        self.assertFalse(r.at(f"{r.STATE}/firewall-pending").exists())
        self.assertTrue(any(c[:2] == ("systemctl", "stop") and c[-1].endswith(".service") for c in host.calls),
                        "the rollback was fenced before the claim")

    EARLIER = "0" * 16

    def pending_rerun(self, rules):
        new = r.render_nft(["192.0.2.0/24"])
        prev = r.render_nft(["198.51.100.0/24"])
        r.write_file(f"{r.ETC}/firewall.nft", prev, 0o600)
        r.write_file(f"{r.STATE}/firewall-rollback-{self.EARLIER}.nft", prev, 0o600)
        r.write_file(f"{r.STATE}/firewall-pending", json.dumps({
            "nonce": self.EARLIER, "unit": f"aip-relay-fw-rollback-{self.EARLIER}", "session": "", "allowed": ["192.0.2.0/24"],
            "new": r.nft_fingerprint(new), "previous": r.nft_fingerprint(prev),
            "rollback_file": f"{r.STATE}/firewall-rollback-{self.EARLIER}.nft"}), 0o600)
        stage = r.ROOT / "stage"
        stage.mkdir()
        (stage / "firewall.nft").write_text(new)
        files = {f"{r.ETC}/firewall.nft": (new, 0o600, None, None), "_ssh_from": ["192.0.2.0/24"]}
        return FakeHost(rules), files, stage, r.nft_fingerprint(new), r.nft_fingerprint(prev)

    def test_an_interrupted_rerun_never_takes_a_matching_table_as_confirmed(self):
        new_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"]))
        live = lambda: (0, f'table inet aip_relay {{\n\tcomment "aip-relay {new_fp}"\n}}\n')
        host, files, stage, _, _ = self.pending_rerun({
            ("systemctl", "is-active"): (0, "active\n"),  # the old rollback cannot be fenced
            ("nft", "list", "tables"): (0, "table inet aip_relay\n"), ("nft", "list", "table"): live})
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("could not be fenced", str(cm.exception))
        self.assertTrue(r.at(f"{r.STATE}/firewall-pending").exists(), "recovery records kept")

    def test_an_interrupted_rerun_rolls_back_first_then_starts_again(self):
        new_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"]))
        prev_fp = r.nft_fingerprint(r.render_nft(["198.51.100.0/24"]))
        state = {"fp": new_fp}

        def load(*_):
            return 0, ""
        live = lambda: (0, f'table inet aip_relay {{\n\tcomment "aip-relay {state["fp"]}"\n}}\n')
        host, files, stage, _, _ = self.pending_rerun({
            ("systemctl", "is-active"): (3, "inactive\n"),
            ("nft", "list", "tables"): (0, "table inet aip_relay\n"), ("nft", "list", "table"): live,
            ("systemd-run",): (1, "")})  # stops the run right after the reconciliation
        orig = host.run

        def run(cmd, check=True, **kw):
            if cmd[1:2] == ["-f"] and cmd[-1].endswith(f"firewall-rollback-{self.EARLIER}.nft"):
                state["fp"] = prev_fp
            return orig(cmd, check, **kw)
        host.run = run
        with self.assertRaises(r.Stop):
            r.apply_firewall(host, files, stage)
        self.assertFalse(r.at(f"{r.STATE}/firewall-pending").exists(), "the old change was rolled back and forgotten")
        self.assertTrue(any(c[:1] == ("systemd-run",) for c in host.calls), "then a fresh, armed attempt")

    def test_a_rollback_service_still_running_blocks_the_confirmation(self):
        new_fp = r.nft_fingerprint(r.render_nft(["192.0.2.0/24"]))
        prev_fp = r.nft_fingerprint(r.render_nft(["198.51.100.0/24"]))
        host, files, stage, _, _ = self.fw_case([prev_fp] + [new_fp] * 20, confirm=True)

        def is_active():
            last = host.calls[-1]
            if last[-1].endswith(".service"):
                return 0, "active\n"  # the rollback's service is running
            return (3, "inactive\n") if self.timer_stopped else (0, "active\n")
        host.rules[("systemctl", "is-active")] = is_active
        with self.assertRaises(r.Stop) as cm:
            r.apply_firewall(host, files, stage)
        self.assertIn("may have run first", str(cm.exception))
        self.assertTrue(r.at(f"{r.STATE}/firewall-pending").exists())

    def test_a_kept_previous_file_is_whole_or_absent(self):
        import shutil
        r.write_file(f"{r.LIB}/tuwunel", "the good program", 0o755)
        m, good = r.Manifest(), r.at(f"{r.LIB}/tuwunel")

        def cut(src, dst, *a):
            dst.write(src.read(3))
            dst.flush()
            raise KeyboardInterrupt  # the command is killed while it copies
        with mock.patch.object(shutil, "copyfileobj", cut), self.assertRaises(KeyboardInterrupt):
            r.keep_previous(m, f"{r.LIB}/tuwunel")
        self.assertFalse(r.at(f"{r.LIB}/tuwunel.prev").exists(), "half a copy would be rolled back over the good one")
        self.assertEqual(good.read_text(), "the good program")
        r.keep_previous(m, f"{r.LIB}/tuwunel")
        self.assertEqual(r.at(f"{r.LIB}/tuwunel.prev").read_text(), "the good program")
        self.assertEqual(r.at(f"{r.LIB}/tuwunel.prev").stat().st_mode & 0o777, 0o755)

    def test_a_committed_install_leaves_no_older_file_for_a_later_rollback(self):
        r.write_file(f"{r.LIB}/tuwunel.prev", "two versions ago", 0o755)
        m = r.Manifest()
        m.own("paths", f"{r.LIB}/tuwunel.prev")
        r.marker(r.MARK_INCOMPLETE, True)
        r.drop_older_files(m)
        self.assertTrue(r.at(f"{r.LIB}/tuwunel.prev").exists(), "an unfinished change still needs its own")
        r.marker(r.MARK_INCOMPLETE, False)
        r.drop_older_files(m)
        self.assertFalse(r.at(f"{r.LIB}/tuwunel.prev").exists())

    def torn_down(self):
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            ok = r.teardown(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}), confirm=lambda _: "relay.example.org")
        return ok, said.getvalue()

    def own_folders(self):
        """A server this command installed, cut off while it copied, with registration activated."""
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        m = r.Manifest()
        r.ensure_state(m)
        with mock.patch.object(r.os, "geteuid", lambda: 1):
            r.ensure_dirs(m)
        for path in (f"{r.LIB}/tuwunel", f"{r.ETC}/relay.toml", r.ACTIVATION):
            m.own("paths", path)
            r.write_file(path, "synthetic", 0o600)
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        cut = [r.temp_folder(r.at(p)) / ".half.d95j3mhx" for p in (f"{r.LIB}/tuwunel", f"{r.ETC}/relay.toml", r.ACCESS)]
        for path in cut:
            path.write_text("half a copy")
        (r.staging_folder() / "tuwunel").write_text("staged")
        return m, cut

    def test_every_temporary_copy_is_made_in_a_recorded_folder(self):
        m, cut = self.own_folders()
        self.assertEqual([str(p.parent) for p in cut], [str(r.at(d)) for d in (r.TEMP_DIRS[1], r.TEMP_DIRS[2], r.TEMP_DIRS[0])])
        for folder in (*r.TEMP_DIRS, r.ROLLBACKS):
            self.assertIn(folder, r.Manifest().data["paths"])
        unit = r.at(r.UNITS["aip-relay.service"])
        unit.parent.mkdir(parents=True, exist_ok=True)
        self.assertEqual(r.temp_folder(unit), r.at(r.TEMP_DIRS[2]))

    def test_teardown_leaves_nothing_after_activation_or_an_install_cut_off(self):
        self.own_folders()
        ok, said = self.torn_down()
        self.assertTrue(ok)
        self.assertNotIn("kept", said)
        for path in (r.ETC, r.LIB, r.STATE):
            self.assertFalse(r.at(path).exists(), f"{path} is still there: the next install would be refused")

    def test_what_only_looks_like_ours_survives_install_and_teardown_and_is_named(self):
        m, cut = self.own_folders()
        theirs = [f"{r.LIB}/.tuwunel.abcdefgh", f"{r.ETC}/.relay.toml.abcdefgh", f"{r.STATE}/.owned.json.abcdefgh",
                  f"{r.STATE}/aip-relay-stage-abcdefgh/their file", f"{r.STATE}/firewall-rollback-0011223344556677.nft",
                  "/usr/local/lib/.aip-relay.abcdefgh", "/etc/.aip-relay.abcdefgh", "/var/lib/.aip-relay.abcdefgh"]
        for path in theirs:
            r.at(path).parent.mkdir(parents=True, exist_ok=True)
            r.at(path).write_text("theirs")
        r.empty_temp_folders(m)
        self.assertFalse(any(p.exists() for p in cut), "an install empties its own folders")
        self.assertEqual(set(r.unlisted(m)), {*theirs[:3], f"{r.STATE}/aip-relay-stage-abcdefgh", theirs[4]})
        ok, said = self.torn_down()
        self.assertTrue(ok)
        for path in theirs:
            self.assertEqual(r.at(path).read_text(), "theirs", f"{path} was changed")
        for name in (".tuwunel.abcdefgh", ".relay.toml.abcdefgh", ".owned.json.abcdefgh", "aip-relay-stage-abcdefgh", "firewall-rollback-0011223344556677.nft"):
            self.assertIn(name, said)
        self.assertFalse(r.at(f"{r.LIB}/tuwunel").exists())

    def test_a_folder_or_kept_file_nobody_recorded_is_refused_before_any_change(self):
        for path in (*r.TEMP_DIRS, r.ROLLBACKS, f"{r.LIB}/tuwunel.prev", f"{r.ETC}/relay.toml.prev"):
            with self.subTest(path):
                m, _ = self.own_folders()
                m.data["paths"] = [p for p in m.data["paths"] if p != path]
                m.save()
                r.at(path).mkdir(exist_ok=True)
                (r.at(path) / "theirs").write_text("theirs")
                with self.assertRaisesRegex(r.Stop, f"{path} exists and is not this command's"):
                    r.check_conflicts(FakeHost({("id", "-u"): (1, "")}), m)
                r.empty_temp_folders(m)
                self.assertTrue((r.at(path) / "theirs").exists())

    def test_teardown_holds_the_lock_while_it_reads_and_asks(self):
        r.Manifest().own("paths", f"{r.ETC}/x")
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        seen = {}

        def confirm(_):
            try:
                r.Lock().__enter__()
                seen["second"] = "acquired"
            except r.Stop:
                seen["second"] = "refused"
            return "relay.example.org"
        r.teardown(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}), confirm=confirm)
        self.assertEqual(seen["second"], "refused", "no other command can run between the inventory and the removal")
        self.assertTrue(r.at(r.LOCK).exists(), "the lock's file stays: one inode for every caller")
        self.assertFalse(str(r.at(r.LOCK)).startswith(str(r.at(r.STATE))))

    def test_teardown_fences_a_pending_rollback_first(self):
        m = r.Manifest()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        r.write_file(f"{r.DATA}/db", "data", 0o600)
        m.own("paths", r.DATA)
        m.own("nft", True)
        self.waiting()

        def is_active():
            return (0, "active\n") if host.calls[-1][-1].startswith("aip-relay-fw-rollback") else (3, "inactive\n")
        host = FakeHost({("systemctl", "is-active"): is_active})
        with self.assertRaises(r.Stop) as cm:
            r.teardown(host, confirm=lambda _: "relay.example.org")
        self.assertIn("could not be fenced", str(cm.exception))
        self.assertTrue(r.at(f"{r.DATA}/db").exists(), "nothing removed")
        self.assertTrue(r.at(f"{r.STATE}/firewall-pending").exists(), "records kept")
        self.assertFalse([c for c in host.calls if c[:1] == ("nft",)], "the firewall untouched")

    def test_teardown_claims_the_table_gone_only_when_shown(self):
        m = r.Manifest()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        m.own("nft", True)
        host = FakeHost({("systemctl", "is-active"): (3, "inactive\n"),
                         ("nft", "list", "tables"): (0, "table inet aip_relay\n"),
                         ("nft", "list", "table"): (0, 'table inet aip_relay {\n\tcomment "aip-relay x"\n}\n')})
        self.assertFalse(r.teardown(host, confirm=lambda _: "relay.example.org"))
        self.assertTrue(r.at(r.MANIFEST).exists(), "partial: the manifest is kept to run again")

    def test_a_record_whose_rollback_already_took_effect_is_retired_not_refused(self):
        host, files, stage, new_fp, prev_fp = self.pending_rerun({
            ("systemctl", "is-active"): (3, "inactive\n"),
            ("nft", "list", "tables"): (0, "table inet aip_relay\n"),
            ("systemd-run",): (1, "")})
        host.rules[("nft", "list", "table")] = (0, f'table inet aip_relay {{\n\tcomment "aip-relay {prev_fp}"\n}}\n')
        r.at(f"{r.STATE}/firewall-rollback-{self.EARLIER}.nft").unlink()  # interrupted after the payload went
        with self.assertRaises(r.Stop):
            r.apply_firewall(host, files, stage)  # stops at the fresh attempt's systemd-run
        self.assertFalse(r.at(f"{r.STATE}/firewall-pending").exists(), "retired, recovery restartable")

    def test_a_lock_file_that_is_not_private_is_refused(self):
        r.at(r.LOCK).parent.mkdir(parents=True, exist_ok=True)
        r.at(r.LOCK).write_text("")
        r.at(r.LOCK).chmod(0o644)
        with self.assertRaises(r.Stop):
            r.Lock().__enter__()
        r.at(r.LOCK).chmod(0o600)
        lock = r.Lock().__enter__()
        lock.__exit__(None, None, None)

    def fresh_install_fakes(self):
        patches = {"check_clone": lambda: "0" * 40, "check_system": lambda h: "aarch64",
                   "check_prerequisites": lambda: None, "check_name_resolves": lambda n: ["192.0.2.1"],
                   "check_ssh_session": lambda ssh_from: None}

        def staged(stage, arch):
            raise r.Stop("stop after the folders (the test)")
        patches["stage_binaries"] = staged
        for name, fn in patches.items():
            self.addCleanup(setattr, r, name, getattr(r, name))
            setattr(r, name, fn)
        users = set()

        def useradd(*a):
            return 0, ""
        host = FakeHost({("id", "-u", "aip-relay"): lambda: (0 if "aip-relay" in users else 1, ""),
                         ("id", "-u", "aip-relay-front"): lambda: (0 if "aip-relay-front" in users else 1, ""),
                         ("id", "-u", "aip-relay-guard"): lambda: (0 if "aip-relay-guard" in users else 1, ""),
                         ("nft",): (0, json.dumps({"nftables": []}))})
        orig = host.run

        def run(cmd, check=True, **kw):
            if cmd[0] == "useradd":
                users.add(cmd[-1])
            return orig(cmd, check, **kw)
        host.run = run
        return host

    def test_a_fresh_install_makes_its_state_folder_first_and_owns_it(self):
        """The rehearsal's second finding: saving the manifest made STATE, then ensure_dirs refused it."""
        host = self.fresh_install_fakes()
        args = type("A", (), {"name": "relay.example.org", "ssh_from": ["192.0.2.0/24"],
                              "allow_from": ["192.0.2.7/32"]})()
        with self.assertRaises(r.Stop) as cm:
            r.install(host, args)
        self.assertIn("stop after the folders", str(cm.exception), "it got past the folders")
        m = json.loads(r.at(r.MANIFEST).read_text())
        self.assertIn(r.STATE, m["paths"])
        self.assertEqual(sorted(m["users"]), ["aip-relay", "aip-relay-front", "aip-relay-guard"])
        # A rerun after that partial run is recovery, not a refusal.
        with self.assertRaises(r.Stop) as cm:
            r.install(host, args)
        self.assertIn("stop after the folders", str(cm.exception))

    def test_a_partial_state_from_before_the_fix_is_recovered(self):
        """As on the rehearsal server: owned.json with the two users, no STATE entry."""
        host = self.fresh_install_fakes()
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "nft": False, "packages": [], "paths": [],
                                             "units": [], "users": ["aip-relay", "aip-relay-front"]}), 0o600)
        args = type("A", (), {"name": "relay.example.org", "ssh_from": ["192.0.2.0/24"],
                              "allow_from": ["192.0.2.7/32"]})()
        with self.assertRaises(r.Stop) as cm:
            r.install(host, args)
        self.assertIn("stop after the folders", str(cm.exception))

    def test_a_state_folder_without_a_manifest_is_refused_before_any_change(self):
        r.at(r.STATE).mkdir(parents=True)
        with self.assertRaises(r.Stop):
            r.ensure_state(r.Manifest.__new__(r.Manifest))

    def test_a_binary_is_placed_through_a_fresh_private_temporary_file(self):
        lib = r.at(r.LIB)
        lib.mkdir(parents=True)
        src = r.ROOT / "staged-tuwunel"
        src.write_bytes(b"new program")
        victim = r.ROOT / "victim"
        victim.write_text("must stay")
        (lib / "tuwunel.new").symlink_to(victim)  # the old fixed name, planted: never written through
        (lib / "tuwunel").write_bytes(b"old program")
        r.install_binary(src, lib / "tuwunel")
        self.assertEqual((lib / "tuwunel").read_bytes(), b"new program")
        self.assertEqual((lib / "tuwunel").stat().st_mode & 0o777, 0o755)
        self.assertEqual(victim.read_text(), "must stay")
        self.assertEqual(sorted(x.name for x in lib.iterdir()), ["tuwunel", "tuwunel.new"], "no temporary left")

    def test_short_writes_still_place_the_whole_binary(self):
        lib = r.at(r.LIB)
        lib.mkdir(parents=True)
        src = r.ROOT / "staged"
        payload = bytes(range(256)) * 4099  # not a multiple of the chunk or of the short write
        src.write_bytes(payload)
        orig = r.os.write
        r.os.write = lambda fd, data: orig(fd, bytes(data[:3]))  # at most 3 bytes per call
        self.addCleanup(setattr, r.os, "write", orig)
        r.install_binary(src, lib / "tuwunel")
        r.os.write = orig
        self.assertEqual((lib / "tuwunel").read_bytes(), payload)
        (lib / "caddy").write_bytes(b"old program")
        r.os.write = lambda fd, data: 0  # no progress: an error, never a loop or a short file
        with self.assertRaises(OSError):
            r.install_binary(src, lib / "caddy")
        r.os.write = orig
        self.assertEqual((lib / "caddy").read_bytes(), b"old program")
        self.assertEqual(sorted(x.name for x in lib.iterdir()), ["caddy", "tuwunel"], "no temporary left")

    def test_a_failed_binary_copy_leaves_the_old_one_and_no_temporary(self):
        lib = r.at(r.LIB)
        lib.mkdir(parents=True)
        (lib / "caddy").write_bytes(b"old program")
        with self.assertRaises(OSError):
            r.install_binary(r.ROOT / "missing-staged-caddy", lib / "caddy")
        self.assertEqual((lib / "caddy").read_bytes(), b"old program")
        self.assertEqual([x.name for x in lib.iterdir()], ["caddy"])
        orig = r.os.fsync

        def failing(fd):
            raise OSError("disk full (the test)")
        r.os.fsync = failing
        self.addCleanup(setattr, r.os, "fsync", orig)
        src = r.ROOT / "staged-caddy"
        src.write_bytes(b"new program")
        with self.assertRaises(OSError):
            r.install_binary(src, lib / "caddy")
        self.assertEqual((lib / "caddy").read_bytes(), b"old program")
        self.assertEqual([x.name for x in lib.iterdir()], ["caddy"], "the temporary was removed")

    def test_the_inventory_matches_exact_argv_and_executable(self):
        own = tuple(r.console_argv())
        procs = {"101": (("/usr/sbin/runuser", "-u", "aip-relay", "--", *own), "/usr/sbin/runuser"),
                 "102": (own, str(r.at(f"{r.LIB}/tuwunel"))),
                 "103": ((*own, "--extra"), str(r.at(f"{r.LIB}/tuwunel"))),
                 "104": (own, "/usr/bin/python3"),               # same argv, another program
                 "105": (("vim", *own), "/usr/bin/vim")}
        host = r.Host()
        orig_list, orig_id = r.os.listdir, r.Host._identity
        self.addCleanup(setattr, r.os, "listdir", orig_list)
        self.addCleanup(setattr, r.Host, "_identity", orig_id)
        r.os.listdir = lambda p: list(procs) + ["self", "net"] if p == "/proc" else orig_list(p)
        r.Host._identity = staticmethod(lambda pid: procs.get(str(pid)))
        self.assertEqual(r.stray_consoles(host), [101, 102])
        r.os.listdir = lambda p: (_ for _ in ()).throw(PermissionError()) if p == "/proc" else orig_list(p)
        self.assertIsNone(r.stray_consoles(host), "an unreadable /proc is not 'none left'")

    def test_the_signal_checks_the_same_identity_through_the_pidfd(self):
        import signal as sigmod
        own = tuple(r.console_argv())
        exe = str(r.at(f"{r.LIB}/tuwunel"))
        sent, fds = [], []
        orig_open, orig_send, orig_id = r.os.pidfd_open, sigmod.pidfd_send_signal, r.Host._identity
        self.addCleanup(setattr, r.os, "pidfd_open", orig_open)
        self.addCleanup(setattr, sigmod, "pidfd_send_signal", orig_send)
        self.addCleanup(setattr, r.Host, "_identity", orig_id)

        def fake_open(pid):
            fd = os.open("/dev/null", os.O_RDONLY)
            fds.append(fd)
            return fd
        r.os.pidfd_open = fake_open
        sigmod.pidfd_send_signal = lambda fd, sig: sent.append((fd, sig))
        for label, ident in (("same argv, another executable", (own, "/usr/bin/python3")),
                             ("another argv", (("sleep", "600"), exe)),
                             ("gone", None)):
            with self.subTest(label):
                r.Host._identity = staticmethod(lambda pid, ident=ident: ident)
                r.Host().signal_managed(4242, "TERM")
                self.assertEqual(sent, [], "no signal")
                with self.assertRaises(OSError):
                    os.fstat(fds[-1])  # the descriptor was closed
        r.Host._identity = staticmethod(lambda pid: (own, exe))
        r.Host().signal_managed(4242, "TERM")
        self.assertEqual(len(sent), 1, "the real console is signalled")

    def test_a_non_utf8_argv_does_not_crash_the_inventory(self):
        proc = r.ROOT / "proc-like"
        proc.mkdir()
        orig = r.Path.read_bytes
        self.addCleanup(setattr, r.Path, "read_bytes", orig)
        r.Path.read_bytes = lambda self: b"\xff\xfe-weird\x00--arg\x00" if str(self).endswith("/cmdline") else orig(self)
        ident = r.Host._identity(os.getpid())
        self.assertEqual(ident[0], (os.fsdecode(b"\xff\xfe-weird"), "--arg"))
        self.assertFalse(r.is_managed_console(ident))

    def test_a_console_whose_binary_was_replaced_is_still_matched(self):
        """Rehearsal finding 10: after an upgrade a running console's exe reads '<path> (deleted)'."""
        own = tuple(r.console_argv())
        exe = str(r.at(f"{r.LIB}/tuwunel"))
        self.assertTrue(r.is_managed_console((own, exe + " (deleted)")))
        self.assertFalse(r.is_managed_console((own, "/usr/bin/other (deleted)")))
        self.assertFalse(r.is_managed_console((own, exe + "x (deleted)")))
        wrapped = ("/usr/sbin/runuser", "-u", "aip-relay", "--", *own)
        self.assertTrue(r.is_managed_console((wrapped, "/usr/sbin/runuser")))

    def test_activation_sweeps_consoles_before_it_replaces_anything(self):
        host = FakeHost({("systemctl", "is-active"): (3, "inactive\n")})
        orig = r.commit_and_start
        r.commit_and_start = lambda h: None
        self.addCleanup(setattr, r, "commit_and_start", orig)
        target = f"{r.ETC}/relay.toml"
        r.activate(host, r.Manifest(), {target: ("new", 0o640, None, None)}, r.ROOT, binaries=False)
        order = [c[0] if c[0] != "systemctl" else c[1] for c in host.calls]
        self.assertLess(order.index("inventory"), order.index("daemon-reload"),
                        "the sweep runs before files and binaries are swapped")

    def test_stray_consoles_are_stopped_and_shown_gone(self):
        host = FakeHost()
        host.inventory = [[101], []]
        r.stop_stray_consoles(host)
        self.assertIn(("signal", 101, "TERM"), host.calls)
        orig = r.time.sleep
        r.time.sleep = lambda n: None
        self.addCleanup(setattr, r.time, "sleep", orig)
        stubborn = FakeHost()
        stubborn.inventory = [[101]] * 50
        with self.assertRaises(r.Stop):
            r.stop_stray_consoles(stubborn)
        self.assertIn(("signal", 101, "KILL"), stubborn.calls)

    def test_a_failed_scan_never_counts_as_none_left(self):
        for seq, label in (([None], "before signalling"), ([[101], None], "after signalling")):
            host = FakeHost()
            host.inventory = list(seq)
            with self.subTest(label), self.assertRaises(r.Stop) as cm:
                r.stop_stray_consoles(host)
            self.assertIn("could not be read", str(cm.exception))

    def synthetic_console(self, body, marker):
        fake = r.ROOT / f"fake-console-{marker}"
        fake.write_text(f"#!/bin/sh\nsleep {marker} &\n{body}\n")
        fake.chmod(0o755)
        return str(fake)

    def assert_group_gone(self, marker, fake):
        for _ in range(20):
            out = subprocess.run(["ps", "-eo", "args="], capture_output=True, text=True).stdout
            if f"sleep {marker}" not in out and fake not in out:
                return
            time.sleep(0.2)
        self.fail(f"left running: {[l for l in out.splitlines() if str(marker) in l or fake in l]}")

    def test_a_command_timeout_ends_the_wrapper_and_its_child(self):
        fake = self.synthetic_console("printf 'uwu> '; read line; printf 'Found 0 local user account(s):\\r\\nuwu> '; read line; sleep 600", 6011)
        c = r.Console("/dev/null", as_user=None, binary=fake, startup=10)
        with self.assertRaises(r.Stop):
            c.command("token list", limit=2)
        c.kill()  # idempotent: a second call changes nothing
        self.assert_group_gone(6011, fake)

    def test_a_console_that_panics_before_it_is_ready_is_restarted(self):
        """The rehearsal's finding 9: the relay's console prompts before its admin module loads."""
        flag = r.ROOT / "started-once"
        panic = "printf 'uwu> '; read line; printf '\\r\\nthread panicked: Admin module is not loaded\\r\\n'; sleep 600"
        ok = "printf 'uwu> '; read line; printf 'Found 0 local user account(s):\\r\\nuwu> '; while read line; do printf 'done\\r\\nuwu> '; done"
        fake = self.synthetic_console(f"if [ ! -e {flag} ]; then : > {flag}; {panic}; else {ok}; fi", 6013)
        c = r.Console("/dev/null", as_user=None, binary=fake, startup=10)
        self.assertIn("done", c.command("token list"))
        c.kill()
        self.assert_group_gone(6013, fake)

    def test_a_console_that_answers_the_probe_wrongly_is_refused(self):
        for label, answer in (("unknown command", "unknown command"), ("empty", ""), ("other text", "Usage: admin")):
            with self.subTest(label):
                marker = 6020 + len(label)
                fake = self.synthetic_console(
                    f"printf 'uwu> '; read line; printf '{answer}\\r\\nuwu> '; while read line; do printf 'MUTATED\\r\\nuwu> '; done", marker)
                with self.assertRaises(r.Stop) as cm:
                    r.Console("/dev/null", as_user=None, binary=fake, startup=10)
                self.assertIn("before an admin command ran", str(cm.exception))
                self.assert_group_gone(marker, fake)

    def test_a_failure_during_the_probe_leaves_nothing(self):
        fake = self.synthetic_console("printf 'uwu> '; read line; sleep 600", 6030)
        orig_write = r.os.write
        fds = []

        def failing_write(fd, data):
            fds.append(fd)
            raise OSError(5, "injected write error")
        r.os.write = failing_write
        self.addCleanup(setattr, r.os, "write", orig_write)
        with self.assertRaises(OSError):
            r.Console("/dev/null", as_user=None, binary=fake, startup=10)
        r.os.write = orig_write
        with self.assertRaises(OSError):
            os.fstat(fds[0])  # the console's terminal was closed
        self.assert_group_gone(6030, fake)

    def test_an_interruption_during_the_wait_leaves_nothing(self):
        fake = self.synthetic_console("printf 'uwu> '; read line; sleep 600", 6031)
        orig = r.time.sleep
        r.time.sleep = lambda n: (_ for _ in ()).throw(KeyboardInterrupt())
        self.addCleanup(setattr, r.time, "sleep", orig)
        with self.assertRaises(KeyboardInterrupt):
            r.Console("/dev/null", as_user=None, binary=fake, startup=10)
        r.time.sleep = orig
        self.assert_group_gone(6031, fake)

    def test_a_failed_fork_reports_itself_and_touches_no_earlier_handles(self):
        signals, closes, waits = [], [], []
        first_fd = os.open("/dev/null", os.O_RDONLY)
        self.addCleanup(os.close, first_fd)  # registered first, so it runs last, with the real close
        calls = {"n": 0}

        def fork():
            calls["n"] += 1
            if calls["n"] == 1:
                return 4242, first_fd
            raise OSError(11, "fork failed (the test)")
        patches = {(r.pty, "fork"): fork,
                   (r.os, "killpg"): lambda pid, sig: signals.append(pid),
                   (r.os, "waitpid"): lambda pid, flags: waits.append(pid) or (pid, 0),
                   (r.os, "close"): lambda fd: closes.append(fd),
                   (r.time, "sleep"): lambda n: None,
                   (r.Console, "wait_prompt"): lambda self, limit: "",
                   (r.Console, "command"): lambda self, line, **kw: (_ for _ in ()).throw(r.NotReady())}
        for (obj, name), fn in patches.items():
            self.addCleanup(setattr, obj, name, getattr(obj, name))
            setattr(obj, name, fn)
        with self.assertRaises(OSError) as cm:
            r.Console("/dev/null", as_user=None, binary="/bin/true", startup=1)
        self.assertIn("fork failed (the test)", str(cm.exception), "the original error, not a masked one")
        self.assertEqual(signals, [4242], "the first attempt's group signalled once, the failed fork's never")
        self.assertEqual(closes, [first_fd], "the first attempt's terminal closed once")
        self.assertEqual(waits, [4242])

    def test_a_console_that_is_never_ready_refuses(self):
        panic = "printf 'uwu> '; read line; printf '\\r\\nthread panicked: Admin module is not loaded\\r\\n'; sleep 600"
        fake = self.synthetic_console(panic, 6014)
        with self.assertRaises(r.Stop) as cm:
            r.Console("/dev/null", as_user=None, binary=fake, startup=10, attempts=2)
        self.assertIn("never became ready", str(cm.exception))
        self.assert_group_gone(6014, fake)

    def test_a_shutdown_timeout_ends_the_wrapper_and_its_child(self):
        fake = self.synthetic_console("printf 'uwu> '; read line; printf 'Found 0 local user account(s):\\r\\nuwu> '; while read line; do :; done; sleep 600", 6012)
        c = r.Console("/dev/null", as_user=None, binary=fake, startup=10)
        with self.assertRaises(r.Stop):
            c.shutdown(limit=2)
        c.kill()
        self.assert_group_gone(6012, fake)

    def test_a_console_that_never_answers_is_killed_and_reaped(self):
        fake = r.ROOT / "fake-tuwunel"
        fake.write_text("#!/bin/sh\nexec sleep 600\n")
        fake.chmod(0o755)
        start = time.time()
        with self.assertRaises(r.Stop):
            r.Console("/dev/null", as_user=None, binary=str(fake), startup=1)
        self.assertLess(time.time() - start, 10)
        out = subprocess.run(["ps", "-eo", "args="], capture_output=True, text=True).stdout
        self.assertNotIn(f"{fake} -c /dev/null", out, "its process is gone")

    CFG, FRONT_CFG, RELAY, CADDY = f"{r.ETC}/relay.toml", f"{r.ETC}/Caddyfile", f"{r.LIB}/tuwunel", f"{r.LIB}/caddy"

    def unfinished_change(self, kept):
        """An unfinished change that kept `kept`, all recorded, as install leaves it when killed."""
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "restricted",
                                           "allow": ["192.0.2.7/32"]}), 0o600)
        m = r.Manifest()
        for path in (self.CFG, self.FRONT_CFG, self.RELAY, self.CADDY, *(p + ".prev" for p in kept)):
            m.own("paths", path)
            r.write_file(path, "old" if path.endswith(".prev") else "new", 0o600)
        m.data["committed"] = {self.CFG: "x", self.FRONT_CFG: "x"}
        m.save()
        r.marker(r.MARK_INCOMPLETE, True)
        r.write_file(r.UNITS["aip-relay-guard.service"], "synthetic\n", 0o644)  # installed by this version

    def roll_back(self, stop=lambda h: None):
        host = FakeHost({("systemctl", "is-active"): (3, "inactive\n")})
        nothing = lambda *a: None
        with mock.patch.multiple(r, validate_front=nothing, validate_relay=nothing, commit_and_start=nothing,
                                 stop_stray_consoles=nothing, stop_services=stop):
            r.cmd_rollback(host)

    def test_rollback_restores_each_file_with_its_own_mode(self):
        self.unfinished_change([self.CFG, self.RELAY])
        self.roll_back()
        self.assertEqual(r.at(self.CFG).read_text(), "old")
        self.assertEqual(r.at(self.CFG).stat().st_mode & 0o777, 0o640, "its mode re-applied")
        self.assertEqual(r.at(self.RELAY).read_text(), "old")
        self.assertEqual(r.at(self.CADDY).read_text(), "new", "nothing was kept for it")
        for path in (self.CFG, self.RELAY):
            self.assertFalse(r.Manifest().owns("paths", path + ".prev"), "gone: a later file there is not ours")

    def test_rollback_refuses_an_unrecorded_or_odd_kept_file_before_any_change(self):
        def tree():
            return {str(p): (p.lstat().st_mode, os.readlink(p) if p.is_symlink() else p.read_bytes() if p.is_file() else None)
                    for p in sorted(r.ROOT.rglob("*")) if p not in (r.at(r.LOCK), r.at(r.LOCK).parent)}

        def unrecorded(path):
            r.write_file(path, "theirs", 0o600)

        def link(path):
            r.Manifest().own("paths", path)
            r.at(path).unlink(missing_ok=True)
            r.at(path).symlink_to("nowhere")

        def folder(path):
            r.Manifest().own("paths", path)
            r.at(path).mkdir()

        def link_without_a_kept_file(path):
            r.at(path).unlink()
            r.at(path).symlink_to(r.at(self.CADDY))

        def target_not_ours(path):
            m = r.Manifest()
            m.data["paths"].remove(path)
            m.save()

        prev = ".prev"
        for name, kept, make, path, why in (
                ("configuration", [], unrecorded, self.CFG + prev, "not recorded"),
                ("binary", [], unrecorded, self.RELAY + prev, "not recorded"),
                ("binary after a good configuration", [self.CFG], unrecorded, self.RELAY + prev, "not recorded"),
                ("second binary after good ones", [self.CFG, self.RELAY], unrecorded, self.CADDY + prev, "not recorded"),
                ("dangling link", [self.CFG], link, self.RELAY + prev, "not a plain file"),
                ("folder", [self.CFG], folder, self.CADDY + prev, "not a plain file"),
                ("mode set again, nothing kept", [self.RELAY], target_not_ours, self.CFG, "not recorded"),
                ("mode set again through a link", [self.RELAY], link_without_a_kept_file, self.CFG, "not a plain file"),
                ("what it would replace", [self.CFG, self.RELAY], target_not_ours, self.RELAY, "not recorded")):
            with self.subTest(name):
                self.unfinished_change(kept)
                make(path)
                before = tree()

                def stopped_too_early(host):
                    raise AssertionError("services were stopped before the refusal")
                with self.assertRaisesRegex(r.Stop, f"nothing was changed:\n  {path} is {why}"):
                    self.roll_back(stopped_too_early)
                self.assertEqual(tree(), before)
                self.assertTrue(r.incomplete())

    def test_rollback_reads_its_record_under_the_lock(self):
        self.unfinished_change([self.RELAY])
        case, real = self, r.Lock

        class Late(real):
            def __enter__(self):
                got = super().__enter__()
                m = r.Manifest()  # what a command that held the lock until now recorded
                m.data["paths"].remove(case.RELAY + ".prev")
                m.save()
                return got
        with mock.patch.object(r, "Lock", Late), self.assertRaisesRegex(r.Stop, "nothing was changed"):
            self.roll_back()
        self.assertEqual(r.at(self.RELAY + ".prev").read_text(), "old")

    def test_install_clears_its_own_stale_staging_folder_only(self):
        host = self.fresh_install_fakes()
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "nft": False, "packages": [], "paths": [r.STATE, r.TEMP_DIRS[0]],
                                             "units": [], "users": []}), 0o600)
        stale, theirs = r.at(f"{r.TEMP_DIRS[0]}/aip-relay-stage-old1"), r.at(f"{r.STATE}/aip-relay-stage-old1")
        for folder in (stale, theirs):
            folder.mkdir(parents=True)
            (folder / "x").write_text("synthetic")
        args = type("A", (), {"name": "relay.example.org", "ssh_from": ["192.0.2.0/24"],
                              "allow_from": ["192.0.2.7/32"]})()
        with self.assertRaises(r.Stop):
            r.install(host, args)
        self.assertFalse(stale.exists())
        self.assertTrue((theirs / "x").exists(), "not recorded as ours: kept")

    def test_a_failed_reinstall_leaves_the_recorded_policy_unchanged(self):
        old = {"name": "relay.example.org", "mode": "restricted", "allow": ["192.0.2.0/24"]}
        r.write_file(r.ACCESS, json.dumps(old), 0o600)
        r.Manifest().own("paths", r.ACCESS)
        patches = {"check_clone": lambda: "0" * 40, "check_system": lambda h: "aarch64",
                   "check_conflicts": lambda h, m: None, "check_name_resolves": lambda n: ["192.0.2.1"],
                   "check_prerequisites": lambda: None, "ensure_users": lambda h, m: None,
                   "ensure_dirs": lambda m: None}

        def failing(stage, arch):
            raise r.Stop("a staged check failed (on purpose)")
        patches["stage_binaries"] = failing
        for name, fn in patches.items():
            self.addCleanup(setattr, r, name, getattr(r, name))
            setattr(r, name, fn)
        args = type("A", (), {"name": "relay.example.org", "ssh_from": ["192.0.2.0/24"],
                              "allow_from": ["192.0.2.7/32"]})()
        with self.assertRaises(r.Stop):
            r.install(FakeHost(), args)
        self.assertEqual(json.loads(r.at(r.ACCESS).read_text()), old, "the narrower allowlist was not recorded")

    def test_teardown_keeps_what_someone_else_put_in_its_folders(self):
        """Rehearsal finding 11: a foreign file inside /etc/aip-relay went with the folder."""
        m = r.Manifest()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        for d in (r.ETC, r.DATA):
            r.at(d).mkdir(parents=True, exist_ok=True)
            m.own("paths", d)
        r.write_file(f"{r.ETC}/Caddyfile", "x", 0o644)
        m.own("paths", f"{r.ETC}/Caddyfile")
        r.at(f"{r.ETC}/not-ours.txt").write_text("someone else's")
        sibling = r.at(f"{r.ETC}-not-ours.txt")
        sibling.write_text("someone else's, beside it")
        r.write_file(f"{r.DATA}/000001.sst", "relay data", 0o600)
        ok = r.teardown(FakeHost({("systemctl", "is-active"): (3, "inactive\n")}), confirm=lambda _: "relay.example.org")
        self.assertTrue(ok)
        self.assertEqual(r.at(f"{r.ETC}/not-ours.txt").read_text(), "someone else's", "kept, with its folder")
        self.assertEqual(sibling.read_text(), "someone else's, beside it", "a sibling is never touched")
        self.assertFalse(r.at(f"{r.ETC}/Caddyfile").exists(), "its own file went")
        self.assertFalse(r.at(r.DATA).exists(), "the service-written data folder went whole")

    class FakeConsole:
        """The relay's console with a list of its own. `wrong` maps the number of a `token list`
        (0 is the first) or of a `token issue` to what is answered in place of the truth."""

        def __init__(self, relay, lists=None, issues=None, lost=(), keeps=False, dies=None, names=None):
            self.relay, self.lists, self.issues = relay, lists or {}, issues or {}
            self.lost, self.keeps, self.dies, self.names = lost, keeps, dies, names or {}
            self.ran, self.listed, self.issued = [], 0, 0

        def command(self, line):
            self.ran.append(line)
            if self.dies and self.dies[0] == len(self.ran):
                raise self.dies[1]
            if line == "token list":
                self.listed += 1
                rows = [f"• {t} --- Token used 0 times. Expires after 1 uses or in 9.99 days ({e})."
                        for t, e in self.relay.items()]
                truth = "\n".join([f"Found {len(rows)} registration tokens:", *rows])
                wrong = self.lists.get(self.listed - 1)
                return wrong(truth) if wrong else truth
            if line.startswith("token issue"):
                n, self.issued = self.issued, self.issued + 1
                token, end = self.names.get(n, f"synthetic{n}"), f"2099-01-02 00:00:{59 - n:02}"
                if n in self.issues and self.issues[n].startswith("Command failed"):
                    return self.issues[n]
                if n not in self.lost:
                    self.relay[token] = end
                return self.issues.get(n) or (f"New registration token issued: {token} - Token used 0 "
                                              f"times. Expires after 1 uses or in 9.99 days ({end}).")
            if not self.keeps:
                self.relay.pop(line.split()[-1], None)
            return "Token revoked successfully."

        def shutdown(self):
            return 0

        def kill(self):
            pass

    REFUSED = "Command failed with error:\nM_UNKNOWN: synthetic"
    OLD = {"earlier": "2099-01-03 00:00:00"}

    def batch(self, count=3, answer="y", old=None, out=None, stopped=False, registration="on", status=lambda *a, **k: True, main=False,
              blocked=lambda: None, **console):
        """Runs `invite --batch` through the real operation, with only the console faked."""
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        relay, self.asked = dict(self.OLD if old is None else old), []
        fake, host = self.FakeConsole(relay, **console), FakeHost()
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        r.write_file(f"{r.ETC}/relay.toml", "as it was", 0o640)
        r.write_file(r.INVITES, "{}", 0o600)
        r.marker(r.MARK_STOPPED, stopped)

        class Terminal(io.StringIO):
            def isatty(self):
                return True
        out, err, end = out or Terminal(), io.StringIO(), None
        with mock.patch.multiple(r, Console=lambda *a: fake, stop_services=lambda *a: None, status=status, invitations_blocked=blocked,
                                 stop_stray_consoles=lambda h: None, backend_registration=registration if callable(registration) else lambda: registration), \
                mock.patch.object(sys, "stdin", Terminal(answer + "\n")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                if main:
                    with mock.patch.object(r, "Host", lambda: host):
                        end = SystemExit(r.main(["invite", "--batch", str(count)]))
                else:
                    r.cmd_invite_batch(host, count, 30, lambda question: self.asked.append(question) or answer)
            except (r.Stop, SystemExit, KeyboardInterrupt) as exc:
                end = exc
        return SimpleNamespace(
            shown=out.getvalue(), err=err.getvalue(), end=end, says=str(end or ""), relay=relay, ran=fake.ran,
            down=r.at(r.MARK_INCOMPLETE).exists(), started=("systemctl", "start", "aip-relay.service", "aip-relay-guard.service",
                                                          "aip-relay-front.service") in host.calls,
            conf=r.at(f"{r.ETC}/relay.toml").read_text(), kept=r.at(r.INVITES).read_text())

    def assert_no_block(self, b):
        self.assertNotIn("AIP1", b.shown + b.err)
        self.assertNotIn("synthetic", b.shown + b.err + b.says + b.kept, "no invitation is ever named")
        self.assertIn("earlier", b.relay, "an earlier invitation is never touched")
        self.assertNotIn("token revoke earlier", b.ran)

    def test_a_relay_from_before_the_guard_is_never_stopped_by_a_newer_command(self):
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        r.write_file(r.MANIFEST, json.dumps({"committed": {}, "units": ["aip-relay.service"]}), 0o600)
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        r.marker(r.MARK_STOPPED, True)
        for name, run in {"invites": r.cmd_invites, "uninvite": lambda h: r.cmd_uninvite(h, "handle"),
                          "disable": lambda h: r.cmd_disable(h, "@a:relay.example.org"), "accounts": r.cmd_accounts,
                          "restrict": lambda h: r.cmd_restrict(h, ["192.0.2.7"]), "start": r.cmd_start,
                          "reopen": r.cmd_registration_reopen, "activate": r.cmd_registration_activate,
                          "rollback": r.cmd_rollback}.items():
            with self.subTest(name):
                host = FakeHost()
                r.marker(r.MARK_STOPPED, name == "start")
                r.marker(r.MARK_INCOMPLETE, name == "rollback")
                with self.assertRaisesRegex(r.Stop, "before the registration guard.*run install.*nothing was changed"):
                    run(host)
                self.assertEqual([c for c in host.calls if c[0] == "systemctl"], [], "a service was touched")
                self.assertEqual(r.at(r.MARK_STOPPED).exists(), name == "start")
                self.assertEqual(r.at(r.MARK_INCOMPLETE).exists(), name == "rollback")

    def test_a_start_enables_and_starts_every_service_status_expects(self):
        host = FakeHost()
        r.marker(r.MARK_STOPPED, False)
        with mock.patch.multiple(r, status=lambda *a, **k: True, stop_stray_consoles=lambda h: None,
                                 backend_registration=lambda: "off"):
            r.commit_and_start(host)
        for verb in ("enable", "start"):
            named = [c[2:] for c in host.calls if c[:2] == ("systemctl", verb)]
            self.assertEqual(named, [("aip-relay.service", "aip-relay-guard.service", "aip-relay-front.service")])
            self.assertEqual(set(named[0]), set(r.SERVICES))

    def test_a_batch_says_which_inboxes_can_take_it_before_it_asks(self):
        b = self.batch(answer="")
        self.assertIn("The block needs Agent Inbox 0.3 or later. Version 0.2.x can't take it.\n", b.shown)
        self.assertEqual(len(self.asked), 1)
        self.assertLess(b.shown.index("0.2.x"), b.shown.index(r.NONE_MADE))
        self.assertEqual(b.ran, [], "nothing was made, the relay was not asked")

    def test_a_batch_is_refused_while_registration_is_fenced(self):
        b = self.batch(blocked=lambda: "registration is fenced: nothing was issued")
        self.assertIsInstance(b.end, r.Stop)
        self.assertIn("fenced", b.says)
        self.assertEqual((self.asked, b.ran, b.down, b.relay), ([], [], False, self.OLD), "not asked, nothing run, stopped or made")
        self.assert_no_block(b)
        answers = iter([None, "registration is fenced: nothing was issued"])  # fenced while the operator reads the question
        b = self.batch(blocked=lambda: next(answers))
        self.assertIsInstance(b.end, r.Stop)
        self.assertEqual((len(self.asked), b.ran, b.down, b.relay), (1, [], False, self.OLD), "checked again under the lock")

    def test_a_batch_is_one_block_with_the_first_end_the_relay_gave(self):
        b = self.batch()
        self.assertIsNone(b.end)
        lines = b.shown.splitlines()
        body = "".join(lines[lines.index("AIP1-INVITATIONS") + 1:lines.index("AIP1-END")])
        self.assertEqual(base64.urlsafe_b64decode(body + "=" * (-len(body) % 4)).decode(),
                         '{"v":1,"relay":"https://relay.example.org","until":"2099-01-02T00:00:57Z",'
                         '"invites":["synthetic0","synthetic1","synthetic2"]}')
        self.assertTrue(all(len(line) <= 80 for line in lines), "it fits a window of 80 columns")
        self.assertNotIn("synthetic", b.shown + b.kept, "no invitation outside the block; only handles kept")
        self.assertLess(b.shown.index("The relay is running again."), b.shown.index("AIP1-INVITATIONS"))
        self.assertNotRegex(b.shown, "stays down|nothing is started")
        self.assertEqual((len(b.relay), b.down, b.started, len(json.loads(b.kept)["entries"])), (4, False, True, 4))
        b = self.batch(stopped=True, registration="no answer")
        self.assertIn("AIP1-END", b.shown)
        self.assertNotIn("running again", b.shown, "it was stopped, and stays so")
        self.assertFalse(b.started)

    def test_nothing_is_issued_unless_the_first_list_is_understood(self):
        for name, wrong in {"unknown": lambda t: "synthetic trouble", "empty": lambda t: "",
                            "one line lost": lambda t: t.splitlines()[0],
                            "one line garbled": lambda t: t.replace("Token used", "Tok"),
                            "cut": lambda t: t[:-12], "more behind": lambda t: t + "\nsynthetic"}.items():
            with self.subTest(name):
                b = self.batch(lists={0: wrong})
                self.assertEqual(b.ran, ["token list"])
                self.assertIn(r.NONE_MADE, b.says)
                self.assert_no_block(b)
                self.assertEqual((b.conf, b.kept, b.down, b.started), ("as it was", "{}", False, True))
                self.assertNotRegex(b.shown, "stays down|nothing is started")

    def test_a_short_batch_is_cancelled_and_the_relay_runs(self):
        for name, says, console in [
                ("refused at once", r.NONE_MADE, {"issues": {0: self.REFUSED}}),
                ("refused on the way", "are cancelled", {"issues": {2: self.REFUSED}}),
                ("said but not listed", "are cancelled", {"lost": (1,)}),
                ("the list after is not understood", "are cancelled", {"lists": {1: lambda t: "synthetic trouble"}}),
                ("another end in the list", "are cancelled", {"lists": {1: lambda t: t.replace("00:00:58", "00:00:08")}}),
                ("an invitation no inbox takes", "are cancelled", {"names": {1: "synthetic/1"}}),
                ("the same one twice", "are cancelled", {"names": {1: "synthetic0"}})]:
            with self.subTest(name):
                b = self.batch(**console)
                self.assertIn(says, b.says)
                self.assert_no_block(b)
                self.assertEqual(b.relay, self.OLD)
                self.assertEqual((b.down, b.started), (False, True))
                self.assertNotRegex(b.shown, "stays down|nothing is started", "it runs: nothing says it does not")
                self.assertEqual(b.conf, r.render_relay_toml("relay.example.org", r.static_token(), True),
                                 "registration stays on for the earlier one")
        b = self.batch(old={}, issues={1: self.REFUSED})
        self.assertEqual((b.relay, json.loads(b.kept)["entries"]), ({}, []), "none is left, and that is confirmed")
        self.assertEqual(b.conf, r.render_relay_toml("relay.example.org", r.static_token(), False))

    def test_what_is_not_certain_is_said_and_decides_nothing(self):
        for name, console in {
                "the cleanup's list is not understood": {"issues": {1: self.REFUSED}, "lists": {2: lambda t: "synthetic"}},
                "the cleanup's list is short": {"issues": {1: self.REFUSED}, "lists": {2: lambda t: t.splitlines()[0]}},
                "a cancel that did nothing": {"issues": {1: self.REFUSED}, "keeps": True},
                "made, but not named": {"issues": {1: "synthetic trouble"}},
                "an earlier one is gone from the list": {"issues": {1: self.REFUSED}, "lists": {
                    2: lambda t: "Found 0 registration tokens:"}}}.items():
            with self.subTest(name):
                b = self.batch(**console)
                self.assertIn(r.MAYBE_MADE, b.says)
                self.assertIn(r.SEE, b.says)
                self.assert_no_block(b)
                self.assertEqual((b.conf, b.kept, b.down, b.started), ("as it was", "{}", False, True))
                self.assertNotRegex(b.shown, "stays down|nothing is started")

    def test_an_interrupted_batch_says_what_to_do_first(self):
        for stop in (r.Stop("the relay's console did not answer"), KeyboardInterrupt()):
            for at_command in (3, 5):  # after an issue, and at the list afterwards
                with self.subTest(stop=repr(stop), at=at_command):
                    b = self.batch(dies=(at_command, stop))
                    said = b.shown + b.says
                    self.assertIn(r.MAYBE_MADE, said)
                    said = said[said.index(r.MAYBE_MADE):]
                    self.assertLess(said.index(" install relay.example.org "), said.index(" rollback"))
                    self.assertLess(said.index(" rollback"), said.index(r.SEE))
                    self.assertIn("nothing is started until install", b.shown)
                    self.assert_no_block(b)
                    self.assertEqual((b.conf, b.down, b.started), ("as it was", True, False))
        b = self.batch(dies=(1, r.Stop("the relay's console did not answer")))
        self.assertNotIn(r.MAYBE_MADE, b.shown + b.says, "nothing was asked for yet")
        self.assertTrue(b.down)

        def interrupted(*a, **k):
            raise KeyboardInterrupt
        b = self.batch(status=interrupted)  # while it starts again: it is not said to be down
        self.assertIn("Check first that the relay is running", b.shown)
        self.assertIn(r.MAYBE_MADE, b.shown)
        self.assertNotIn("down", b.shown)
        self.assertEqual((b.down, b.started), (False, True))

    def test_main_adds_nothing_untrue_to_an_interruption(self):
        def interrupted(*a, **k):
            raise KeyboardInterrupt
        b = self.batch(main=True, status=interrupted)  # while it starts again
        self.assertEqual((b.end.code, b.down, b.started), (130, False, True))
        self.assertIn(r.MAYBE_MADE, b.shown)
        for untrue in ("down", "rollback", "install"):
            self.assertNotIn(untrue, b.shown + b.err)
        b = self.batch(main=True, dies=(3, KeyboardInterrupt()))  # with the relay down
        self.assertEqual((b.end.code, b.down), (130, True))
        self.assertNotIn("interrupted:", b.shown, "said once, with install first")
        b = self.batch(main=True, dies=(1, KeyboardInterrupt()))  # before anything was issued
        self.assertEqual((b.end.code, b.down), (130, True))
        self.assertIn("interrupted, with an unfinished change: nothing is started until", b.shown)
        b = self.batch(main=True)
        self.assertEqual(b.end.code, 0)
        self.assertIn("AIP1-END", b.shown)

        def another(host):
            raise KeyboardInterrupt
        r.marker(r.MARK_INCOMPLETE, False)
        with mock.patch.multiple(r, Host=FakeHost, cmd_accounts=another), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(r.main(["accounts"]), 130)
        self.assertNotIn("down", out.getvalue())

    def test_a_block_that_could_not_be_shown_whole_is_said(self):
        for stop, code in ((BrokenPipeError(), 1), (KeyboardInterrupt(), 130)):
            class Broken(io.StringIO):
                def isatty(self):
                    return True

                def write(self, text):
                    if "AIP1" in text:
                        super().write(text[:300])
                        raise stop
                    return super().write(text)
            with mock.patch.object(os, "dup2"):
                b = self.batch(out=Broken())
            self.assertEqual(b.end.code, code)
            self.assertIn("may not be shown whole", b.err)
            handles = [r.handle(f"synthetic{n}") for n in range(3)]
            self.assertEqual([line.split()[-1] for line in b.err.splitlines() if "uninvite" in line], handles,
                             "exactly the new ones, not the earlier one")
            self.assertNotIn("synthetic", b.err)
            self.assertEqual((b.down, b.started, len(b.relay)), (False, True, 4))
        answers = iter(["on"])

        def then_interrupted():
            for a in answers:
                return a
            raise KeyboardInterrupt
        b = self.batch(registration=then_interrupted)  # after the start, before the block
        self.assertEqual(b.end.code, 130)
        self.assertIn("may not be shown whole", b.err)
        self.assertNotIn("AIP1", b.shown)
        b = self.batch(registration="off")
        self.assertIn("were made, but registration did not turn on", b.says)
        self.assertEqual(b.says.count("uninvite"), 3)
        self.assertNotIn("AIP1", b.shown)

    def test_a_batch_makes_nothing_without_a_yes_or_a_terminal(self):
        for answer in ("", "n", "10"):
            b = self.batch(answer=answer)
            self.assertEqual((b.end, b.ran, b.started), (None, [], False))
            self.assertTrue(b.shown.endswith(r.NONE_MADE + "\n"))
        for count in (0, 1, r.MOST_IN_BATCH + 1):
            b = self.batch(count)
            self.assertEqual((b.says, b.ran), (f"--batch is 2 to {r.MOST_IN_BATCH}", []))
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(r.Stop):
            r.cmd_invite_batch(FakeHost(), 3, 30, lambda q: self.fail("asked without a terminal"))

    def listed(self, command, tokens, **console):
        """Runs `command` through main with a console that lists `tokens`."""
        import shutil
        shutil.rmtree(r.ROOT, ignore_errors=True)
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        r.write_file(f"{r.ETC}/relay.toml", "as it was", 0o640)
        fake, host = self.FakeConsole({t: "2099-01-03 00:00:00" for t in tokens}, **console), FakeHost()
        with mock.patch.multiple(r, Host=lambda: host, Console=lambda *a: fake, stop_services=lambda *a: None,
                                 status=lambda *a, **k: True, stop_stray_consoles=lambda h: None,
                                 backend_registration=lambda: "on"), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            code = r.main(command)
        self.assertFalse(r.at(r.MARK_INCOMPLETE).exists())
        self.assertIn(("systemctl", "start", "aip-relay.service", "aip-relay-guard.service", "aip-relay-front.service"), host.calls)
        for untrue in ("stays down", "nothing is started", "was starting again", "earlier", "other"):
            self.assertNotIn(untrue, out.getvalue())
        return code, out.getvalue(), r.at(f"{r.ETC}/relay.toml").read_text() != "as it was", fake

    def test_a_closed_guard_is_named_wherever_registration_is(self):
        wanted = r.handle("other")
        for state, why in (("not activated", "registration-activate opens it"), ("quarantine", "registration-reopen"),
                           ("not initialized", "registration-reopen"), ("inflight", "in progress"), ("unreadable", "cannot be read")):
            with self.subTest(state), mock.patch.multiple(r, guard_state=lambda: state, before_the_guard=lambda: False):
                for command in (["invites"], ["uninvite", wanted]):
                    code, out, decided, fake = self.listed(command, ["earlier", "other"])
                    self.assertEqual(code, 0, "listing and cancelling work while it is closed")
                    self.assertRegex(out, f"registration CLOSED by the guard, nobody can register .*{why}")
                    self.assertIn("own setting behind it is on", out)
                    self.assertNotIn("(usable)", out)
                    self.assertNotIn("registration on", out)
        with mock.patch.multiple(r, guard_state=lambda: "open", before_the_guard=lambda: False):
            code, out, _, _ = self.listed(["invites"], ["earlier"])
        self.assertIn("(usable)", out)
        self.assertIn("registration on", out)

    def test_invites_decides_nothing_from_a_list_it_does_not_understand(self):
        code, out, decided, _ = self.listed(["invites"], ["earlier"], lists={0: lambda t: "synthetic"})
        self.assertEqual((code, decided), (1, False))
        self.assertIn(r.NOT_READ, out)

    def test_uninvite_cancels_one_it_is_sure_of_and_checks_it(self):
        both, wanted = ["earlier", "other"], r.handle("other")
        command = ["uninvite", wanted]
        with mock.patch.multiple(r, guard_state=lambda: "open"):
            code, out, decided, fake = self.listed(command, both)
        self.assertEqual((code, decided, list(fake.relay)), (0, True, ["earlier"]))
        self.assertIn(f"{wanted} revoked; registration on", out)
        # A list that is short, though the wanted one is in it: nothing is cancelled.
        code, out, decided, fake = self.listed(command, both, lists={
            0: lambda t: "\n".join(x for x in t.splitlines() if "earlier" not in x)})
        self.assertEqual((code, decided, fake.ran), (1, False, ["token list"]))
        self.assertIn("nothing was cancelled", out)
        # An unknown handle: nothing is cancelled, and no change is said to have been made.
        code, out, decided, fake = self.listed(["uninvite", "0" * 8], both)
        self.assertEqual((code, decided, fake.ran), (1, False, ["token list"]))
        self.assertNotIn("change", out)
        # It said yes, and still lists it.
        code, out, decided, fake = self.listed(command, both, keeps=True)
        self.assertEqual(code, 1)
        self.assertIn("NOT cancelled", out)
        self.assertNotIn("revoked;", out)
        # It said yes, and the list that would show it can't be read.
        code, out, decided, _ = self.listed(command, both, lists={1: lambda t: t.splitlines()[0]})
        self.assertEqual((code, decided), (1, False))
        self.assertIn("said that it was cancelled, and that could not be checked", out)
        self.assertIn(r.SEE, out)

    LIVE, OVER = "2099-01-03 00:00:00", "2020-01-03 00:00:00"

    class Tty(io.StringIO):
        def isatty(self):
            return True

    class RunningHost(FakeHost):
        """The three services run until a stop that works. `stop` is what a stop does instead."""

        def __init__(self, stop=None):
            super().__init__()
            self.up, self.stop = True, stop

        def run(self, cmd, check=True, **kw):
            done = super().run(cmd, check, **kw)
            if list(cmd[:2]) == ["systemctl", "stop"]:
                if self.stop:
                    self.stop()
                else:
                    self.up = False
            elif list(cmd[:2]) == ["systemctl", "start"]:
                self.up = True
            elif list(cmd[:2]) == ["systemctl", "is-active"]:
                done.stdout = "active\n" if self.up else "inactive\n"
            return done

    def conf(self, on):
        return r.render_relay_toml("relay.example.org", r.static_token(), on)

    def all_off(self, tokens, typed="relay.example.org", registration=None, status=lambda *a, **k: True, keep=False, stray=lambda h: None,
                tty=True, args=("--all",), stop=None, **console):
        """Runs `uninvite --all` through main, with only the console and the services faked."""
        import shutil
        if not keep:
            shutil.rmtree(r.ROOT, ignore_errors=True)
            r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
            r.write_file(f"{r.ETC}/relay.toml", self.conf(True), 0o640)
        fake, host = self.FakeConsole(dict(tokens), **console), self.RunningHost(stop)
        live = registration or (lambda: "off" if r.at(f"{r.ETC}/relay.toml").read_text() == self.conf(False) else "on")
        out, err = self.Tty(), io.StringIO()
        with mock.patch.multiple(r, Host=lambda: host, Console=lambda *a: fake, status=status,
                                 stop_stray_consoles=stray, backend_registration=live), \
                mock.patch("builtins.input", typed if callable(typed) else lambda question: typed), \
                mock.patch.object(sys, "stdin", self.Tty() if tty else io.StringIO()), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = r.main(["uninvite", *args])
        *asked, last = out.getvalue().splitlines()
        self.assertEqual((len(asked), err.getvalue()), (2, ""), "the question, one line, and nothing else")
        for t in tokens:
            self.assertNotIn(t, out.getvalue())
            self.assertNotIn(r.handle(t), out.getvalue())
        return SimpleNamespace(code=code, last=last, relay=fake.relay, ran=fake.ran, host=host, held=r.closing(),
                               off=r.at(f"{r.ETC}/relay.toml").read_text() == self.conf(False), down=r.incomplete(), up=host.up)

    def assert_failed(self, b, code):
        self.assertEqual((b.code, b.last), (1, f"own-relay: {r.ALL_FAILED.format(code)}"))

    def reinstall(self):
        """The real `install`, as Decision 008 says after `relay-down`: only what needs a server is faked.
        Returns the relay's setting at each start of the services."""
        host, seen = FakeHost(), []
        run = host.run

        def watched(cmd, check=True, **kw):
            if list(cmd[:2]) == ["systemctl", "start"]:
                seen.append(r.at(f"{r.ETC}/relay.toml").read_text() == self.conf(True))
            return run(cmd, check, **kw)
        host.run = watched

        def staged(stage, arch):
            for b in ("tuwunel", "caddy"):
                (stage / b).write_text("synthetic program")
        nothing = lambda *a, **k: None  # noqa: E731
        live = lambda: "on" if r.at(f"{r.ETC}/relay.toml").read_text() == self.conf(True) else "off"  # noqa: E731
        for path in (r.STATE, r.ETC, f"{r.ETC}/relay.toml", r.ACCESS):  # the first install recorded them
            r.Manifest().own("paths", path)
        args = SimpleNamespace(name="relay.example.org", ssh_from=["192.0.2.0/24"], allow_from=[])
        with mock.patch.multiple(r, check_clone=lambda: "0" * 40, check_system=lambda h: "aarch64", check_conflicts=nothing,
                                 check_name_resolves=lambda n: ["192.0.2.1"], check_prerequisites=nothing, check_ssh_session=nothing,
                                 check_identity=nothing, ensure_users=nothing, validate_staged=nothing, firewall_problems=lambda h: [],
                                 apply_firewall=nothing, stage_binaries=staged, stop_services=nothing, stop_stray_consoles=nothing,
                                 status=lambda *a, **k: True, backend_registration=live), \
                contextlib.redirect_stdout(io.StringIO()):
            r.install(host, args)
            self.assertFalse(r.incomplete())
            r.cmd_stop(host)
            r.cmd_start(host)
        return seen

    def test_uninvite_all_cancels_what_could_be_used_and_proves_it(self):
        clean = f"own-relay: {r.ALL_CLEAN}"
        mixed = {"one": self.LIVE, "two": self.LIVE, "past": self.OVER}
        for state in ("open", "not activated", "quarantine"):  # those in which the relay starts again
            with self.subTest(state), mock.patch.multiple(r, guard_state=lambda: state):
                b = self.all_off(mixed)
                self.assertEqual((b.code, b.last, b.relay, b.off, b.down, b.held), (0, clean, {"past": self.OVER}, True, False, False))
                self.assertEqual(b.ran, ["token list", "token revoke one", "token revoke two", "token list"])
                self.assertFalse([c for c in b.host.calls if "activate" in " ".join(map(str, c))])
        for tokens in ({}, {"past": self.OVER}):  # nothing to cancel, and a repeat
            b = self.all_off(tokens)
            self.assertEqual((b.code, b.last, b.off), (0, clean, True))
            self.assertEqual(b.ran, ["token list", "token list"])
        # An invitation that is over may leave the list by itself; the token of the configuration may stand in it.
        b = self.all_off(mixed, lists={1: lambda t: "Found 0 registration tokens:"})
        self.assertEqual((b.code, b.last), (0, clean))
        conf = lambda t: t.replace("Found 0", "Found 1") + f"\n• {r.static_token()} --- Token defined in config file"  # noqa: E731
        b = self.all_off({}, lists={0: conf, 1: conf})
        self.assertEqual((b.code, b.last), (0, clean))

    def test_uninvite_all_never_says_clean_when_something_is_not_certain(self):
        both = {"one": self.LIVE, "two": self.LIVE}
        short = lambda t: "\n".join(x for x in t.splitlines() if "two" not in x)  # noqa: E731
        extra = "\n• new --- Token used 0 times. Expires after 1 uses or in 9.99 days (2099-01-03 00:00:00)."
        endless = "\n• odd --- Token used 0 times. Never expires."
        for name, code, console in [
                ("the first list is short", "list-not-understood", {"lists": {0: short}}),
                ("the first list is no list", "list-not-understood", {"lists": {0: lambda t: "synthetic"}}),
                ("the second list is short", "list-not-understood", {"lists": {1: lambda t: "Found 2 registration tokens:"}}),
                ("a cancel that did nothing", "not-cancelled", {"keeps": True}),
                ("one more than before", "list-changed", {"lists": {1: lambda t: "Found 1 registration tokens:" + extra}}),
                ("a token of another kind", "other-token", {"lists": {
                    0: lambda t: t.replace("Found 2", "Found 3") + endless, 1: lambda t: "Found 1 registration tokens:" + endless}})]:
            with self.subTest(name):
                b = self.all_off(both, **console)
                self.assert_failed(b, code)
                self.assertEqual((b.off, b.down, b.held), (True, False, True), "registration is off and held off, and the relay runs")
                # Both at once: that registration is not off is the worse, and is what is said.
                self.assert_failed(self.all_off(both, registration=lambda: "on", **console), "registration-not-off")
                self.assertNotIn("token revoke odd", b.ran)
        # One of two cancels is refused, though the token is gone.
        said = self.FakeConsole.command
        with mock.patch.object(self.FakeConsole, "command", lambda c, line: "Command failed with error:" if said(c, line)
                               and line == "token revoke one" else said(c, line)):
            self.assert_failed(self.all_off(both), "not-cancelled")
        # The file says off, and the running relay does not; or it can't be asked.
        self.assert_failed(self.all_off(both, registration=lambda: "on"), "registration-not-off")
        with mock.patch.object(r.time, "sleep", lambda s: None):
            self.assert_failed(self.all_off(both, registration=lambda: "no answer: OSError"), "registration-not-off")

    def test_uninvite_all_changes_nothing_without_the_name_or_the_running_relay(self):
        both, unchanged = {"one": self.LIVE, "two": self.LIVE}, lambda b: (b.ran, b.off, b.relay, b.held)

        def cut(question):
            raise EOFError
        for how in ({"typed": ""}, {"typed": "y"}, {"typed": "relay.example.com"}, {"typed": cut}, {"tty": False}):
            b = self.all_off(both, **how)
            self.assert_failed(b, "not-confirmed")
            self.assertEqual((unchanged(b), b.host.calls), (([], False, both, False), []))
        for mark in (r.MARK_STOPPED, r.MARK_INCOMPLETE):
            self.all_off({}, typed="")
            r.marker(mark, True)
            b = self.all_off(both, keep=True)
            self.assert_failed(b, "not-started")
            self.assertEqual(unchanged(b), ([], False, both, False))
        self.all_off({}, typed="")
        with r.Lock():
            self.assert_failed(self.all_off(both, keep=True), "not-started")

        # Another relay stands there by the time the name is typed: in either of the two records.
        def replaced(path, old, new):
            def answer(question):
                r.write_file(path, r.at(path).read_text().replace(old, new), 0o600)
                return "relay.example.org"
            return answer
        for path in (r.ACCESS, f"{r.ETC}/relay.toml"):
            b = self.all_off(both, typed=replaced(path, "relay.example.org", "other.example.org"))
            self.assert_failed(b, "not-started")
            self.assertEqual((b.ran, b.relay, b.held, b.down), ([], both, False, False))
        for args in (["--al"], ["--a"], [], ["--all", "0" * 8]):
            with self.subTest(args), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                r.main(["uninvite", *args])

    def test_uninvite_all_cut_off_keeps_registration_off_through_install_and_restart(self):
        both = {"one": self.LIVE, "two": self.LIVE}
        cached = json.dumps({"at": "x", "entries": [{"handle": "0" * 8, "uses": 0, "max": 1, "expires": self.LIVE}]})
        console = [(1, KeyboardInterrupt()), (2, KeyboardInterrupt()), (3, r.Stop("the console ended: one")),
                   (4, OSError("synthetic")), (4, RuntimeError("two"))]
        for name, how in [*((f"{n} {e!r}", {"dies": (n, e)}) for n, e in console),
                          ("while the relay is being stopped", {"stray": mock.Mock(side_effect=KeyboardInterrupt)}),
                          ("the relay does not start as it should", {"status": lambda *a, **k: False})]:
            with self.subTest(name):
                self.all_off(both, typed="")
                r.write_file(r.INVITES, cached, 0o600)
                b = self.all_off(both, keep=True, **how)
                self.assert_failed(b, "relay-down")
                self.assertEqual((b.down, b.held, b.up), (True, True, False))
                self.assert_failed(self.all_off(b.relay, keep=True), "not-started")
                r.write_file(r.INVITES, cached, 0o600)  # the worst case: one is still held to be usable
                self.assertEqual(self.reinstall(), [False, False], "off at the start after install, and after a stop and start")
                self.assertTrue(r.closing(), "still held")
                self.assertIn("not verified", r.invitations_blocked())
                again = self.all_off(b.relay, keep=True)
                self.assertEqual((again.code, again.relay, again.off, again.held), (0, {}, True, False))
        # The control: without the mark, the same install turns it on for the one that is held to be usable.
        self.all_off(both, typed="")
        r.write_file(r.INVITES, cached, 0o600)
        self.assertEqual(self.reinstall(), [True, True])

    def test_uninvite_all_cut_off_before_the_relay_is_down_claims_nothing(self):
        both, real = {"one": self.LIVE, "two": self.LIVE}, r.marker
        cached = json.dumps({"at": "x", "entries": [{"handle": "0" * 8, "uses": 0, "max": 1, "expires": self.LIVE}]})

        def cut_at(written):
            def marker(path, present):
                if path == r.MARK_CLOSING and present:
                    self.assertTrue(r.incomplete(), "nothing can start the relay by the time this mark is written")
                    if written:
                        real(path, present)
                    raise KeyboardInterrupt
                real(path, present)
            return marker
        for name, held, how in [
                ("before the second mark", False, {"marker": cut_at(False)}),
                ("after it, before the stop", True, {"marker": cut_at(True)}),
                ("in the stop", True, {"stop": mock.Mock(side_effect=KeyboardInterrupt)}),
                ("a stop that does nothing", True, {"stop": lambda: None})]:
            with self.subTest(name):
                self.all_off(both, typed="")
                r.write_file(r.INVITES, cached, 0o600)
                with mock.patch.object(r, "marker", how.pop("marker", real)):
                    b = self.all_off(both, keep=True, **how)
                self.assert_failed(b, "not-checked")
                self.assertEqual((b.up, b.off, b.down, b.held, b.ran), (True, False, True, held, []), "it runs on, with registration on")
                host = self.RunningHost()
                for start in (r.cmd_start, r.cmd_invites):
                    with self.assertRaisesRegex(r.Stop, "unfinished change"):
                        start(host)
                self.assertEqual(host.calls, [])
                shown = io.StringIO()
                with contextlib.redirect_stdout(shown):
                    self.assertFalse(r.status(host))
                for claim in ("held off", "stays down", "registration: off"):
                    self.assertNotIn(claim, shown.getvalue())
                self.assertIn("aip-relay.service: active (expected inactive)", shown.getvalue())
                pending = [x for x in shown.getvalue().splitlines() if "not verified" in x]
                self.assertEqual([("FAIL" in x, "cleanup pending" in x) for x in pending], [(True, True)] if held else [])
                if held:  # without the second mark nothing was changed and nothing is pending
                    self.assertEqual(self.reinstall(), [False, False])
                    self.assertEqual(self.all_off(both, keep=True).code, 0)

    def test_a_pending_cleanup_stops_no_start_but_every_other_look(self):
        self.all_off({}, typed="")
        r.marker(r.MARK_CLOSING, True)

        def named(**how):
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                r.status(self.RunningHost(), **how)
            return out.getvalue().count("FAIL cleanup pending")
        self.assertEqual([named(), named(quiet=True), named(quiet=True, starting=True)], [1, 1, 0])

    def test_no_start_with_registration_on_while_a_cleanup_is_pending(self):
        for held in (True, False):
            self.all_off({}, typed="")
            r.marker(r.MARK_CLOSING, held)
            host = self.RunningHost()
            with mock.patch.multiple(r, status=lambda *a, **k: True, backend_registration=lambda: "off", require_guard=lambda: None), \
                    contextlib.redirect_stdout(io.StringIO()):
                r.cmd_start(host)
            self.assertEqual(r.at(f"{r.ETC}/relay.toml").read_text(), self.conf(not held))
            self.assertTrue(host.up)

    def test_while_it_is_held_off_nothing_turns_registration_on(self):
        self.all_off({}, typed="")
        r.marker(r.MARK_CLOSING, True)
        self.assertFalse(r.set_registration(True))
        self.assertEqual(r.at(f"{r.ETC}/relay.toml").read_text(), self.conf(False))
        for old in (self.conf(True), self.conf(False), "# an older version\n" + self.conf(True)):
            text = r.registration_off(old)
            self.assertIn("[global.registration]\nenable = false\n", text)
            self.assertEqual(text, old.replace("[global.registration]\nenable = true", "[global.registration]\nenable = false"))
        with self.assertRaises(r.Stop):
            r.registration_off("enable = true")
        # `rollback` to an older file that has it on.
        self.unfinished_change([f"{r.ETC}/relay.toml"])
        r.write_file(f"{r.ETC}/relay.toml.prev", self.conf(True), 0o640)
        r.marker(r.MARK_CLOSING, True)
        self.roll_back()
        self.assertEqual(r.at(f"{r.ETC}/relay.toml").read_text(), self.conf(False))

    def test_every_form_of_token_the_relay_lists_is_understood(self):
        """The pinned relay's own words (Tuwunel 2.1.0), with synthetic tokens."""
        text = ("Found 5 registration tokens:\n• conf --- Token defined in config file\n"
                "• a --- Token used 0 times. Expires after 1 uses or in 2.99 days (2026-12-29 11:23:32).\n"
                "• b --- Token used 3 times. Expires in 1.99 days (2026-12-28 11:23:34).\n"
                "• c --- Token used 0 times. Expires after 2 uses.\n• d --- Token used 0 times. Never expires.")
        self.assertEqual(list(r.inventory(text)), ["conf", "a", "b", "c", "d"])
        self.assertEqual([e["token"] for e in r.limited(r.inventory(text))], ["a"])
        self.assertEqual(r.inventory("Found 0 registration tokens:"), {})
        for wrong in (text.replace("5", "4", 1), text.replace("• b", "• a"), text.replace("Never expires", "Soon")):
            self.assertIsNone(r.inventory(wrong))

    def test_teardown_needs_the_name(self):
        r.Manifest().own("paths", f"{r.ETC}/x")
        r.write_file(r.ACCESS, json.dumps({"name": "relay.example.org", "mode": "open", "allow": []}), 0o600)
        with self.assertRaises(r.Stop):
            r.teardown(FakeHost(), confirm=lambda _: "relay.example.com")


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
        listed = r.limited(r.inventory(c.command("token list")))
        self.assertEqual([e["token"] for e in listed], [token])
        self.assertTrue(r.usable(listed[0]))
        self.assertIn("revoked successfully", c.command(f"token revoke {token}"))
        self.assertEqual(r.limited(r.inventory(c.command("token list"))), [])
        self.assertEqual(c.shutdown(), 0)

    def test_the_relay_makes_a_whole_batch_in_one_stop(self):
        def session(run):
            c = r.Console(str(self.conf), as_user=None, binary=TUWUNEL)
            try:
                run(c.command)
                self.assertEqual(c.shutdown(), 0)
            finally:
                c.kill()
        begun = time.time()
        batch = r.BatchRun(r.MOST_IN_BATCH, 30)
        session(batch)
        print(f"{r.MOST_IN_BATCH} invitations: the relay is stopped for {time.time() - begun:.0f} s", file=sys.stderr)
        self.assertEqual(batch.result, "whole")
        new = batch.new
        self.assertEqual(len({e["token"] for e in new}), r.MOST_IN_BATCH)
        self.assertTrue(r.invitation_block("relay.example.org", new).startswith("AIP1-INVITATIONS\n"))

        # `uninvite --all` against the relay itself: the list, 20 cancels, and a fresh console's list.
        class Op:
            def talk(self, run):
                out = []
                session(lambda command: out.append(run(command)))
                return out[0]

            def console(self, commands):
                return self.talk(lambda command: [command(c) for c in commands])
        self.conf.write_text(r.registration_off(self.conf.read_text()))  # as the command does before it cancels
        with mock.patch.multiple(r, set_registration=lambda on: self.assertFalse(on), record_invites=lambda e: self.assertEqual(e, []),
                                 static_token=lambda: "b" * 64):
            begun = time.time()
            self.assertIsNone(r.cancel_every_invitation(Op()))
            print(f"{r.MOST_IN_BATCH} cancelled: the relay is stopped for {time.time() - begun:.0f} s", file=sys.stderr)
            self.assertIsNone(r.cancel_every_invitation(Op()), "again, with nothing left")
        self.conf.write_text(self.conf.read_text().replace("enable = false", "enable = true", 1))
        batch = r.BatchRun(2, 30)
        session(batch)

        # The relay refuses the second one of the next batch: the first is cancelled, for real,
        # and the whole first batch stays.
        def second_refused(command):
            asked = []

            def through(line):
                asked.append(line)
                return command("token issue --max-age nonsense" if asked[2:] == [line] else line)
            short(through)
        short = r.BatchRun(3, 1)
        session(second_refused)
        self.assertEqual((short.result, set(short.tokens)), ("cancelled", set(batch.tokens)))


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

    do_GET = do_POST = do_PUT = _answer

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
                for attempt in range(50):  # the local certificate is made after the port opens
                    sock = socket.create_connection(("127.0.0.1", port), timeout=10)
                    try:
                        self.sock = ctx.wrap_socket(sock, server_hostname="relay.test")
                        return
                    except (ssl.SSLError, ConnectionResetError) as e:  # the handshake only, never a request
                        sock.close()
                        last = e
                        time.sleep(0.2)
                raise last

        def get(path, data=None, headers=None, method=None):
            c = Conn("relay.test", port)
            c.request(method or ("POST" if data is not None else "GET"), path, body=data,
                      headers={"Host": "relay.test", **(headers or {})})
            resp = c.getresponse()
            out = resp.status, resp.read()
            c.close()
            return out
        return get

    def guard_listener(self):
        """A stand-in guard on the guard's port, recording the raw paths it is sent."""
        seen = []

        class G(_Echo):
            def _answer(self):
                seen.append(self.path)
                n = int(self.headers.get("Content-Length") or 0)
                if n:
                    self.rfile.read(n)
                body = b'{"guard": true}'
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            do_GET = do_POST = do_PUT = do_DELETE = _answer
        try:
            server = http.server.ThreadingHTTPServer(("127.0.0.1", r.GUARD_PORT), G)
        except OSError:
            self.skipTest(f"port {r.GUARD_PORT} is in use here")
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return server, seen

    def test_registration_reaches_the_relay_only_through_the_guard(self):
        guard, seen = self.guard_listener()
        get = self.run_front({"mode": "restricted", "allow": ["127.0.0.1/32"]})
        exact = ("/_matrix/client/v3/register", "/_matrix/client/r0/register",
                 "/_matrix/client/v3/register?kind=user")
        looks = ("/_matrix/client/v3/Register", "/_matrix/client/v3/register/", "/_matrix/client/unstable/register",
                 "/_matrix/client/v3/register/email/requestToken",
                 "/_matrix/client/v1/register/m.login.registration_token/validity?token=synthetic",
                 "/_matrix/client/v3/regist%65r", "/_matrix/client/v3/REGISTER")
        for path in exact + looks:
            with self.subTest(path):
                code, body = get(path, data=b"{}")
                if code == 200:
                    self.assertTrue(json.loads(body).get("guard"), f"{path} reached the relay, not the guard")
        for path in exact:
            self.assertIn(path, seen, "an exact registration route did not reach the guard")
        # Every other client path still goes straight to the relay.
        code, body = get("/_matrix/client/versions")
        self.assertEqual(json.loads(body)["path"], "/_matrix/client/versions")

    def test_every_request_that_takes_a_confirmation_goes_through_the_guard(self):
        guard, seen = self.guard_listener()
        get = self.run_front({"mode": "restricted", "allow": ["127.0.0.1/32"]})
        up = "/_matrix/client/v3/devices/"
        cases = [("POST", p) for p in r.CONFIRM_POST] + [("DELETE", up + d) for d in (
            "SYNTHETIC", "a%2Fb", "%2e%2e", "..%2F..%2Fv3%2Fsync", "%2e%2e%2f%2e%2e%2fversions", "a?x=1", "%F0%9F%99%82")]
        for method, path in cases:
            with self.subTest(path):
                code, body = get(path, data=b"{}", method=method)
                self.assertTrue(json.loads(body).get("guard"), f"{method} {path} did not go to the guard")
                self.assertEqual(seen[-1], path, "the guard sees the path as it was sent")
        for path in (up + "..%2F..%2F..%2F..%2Fx", up + "..%2F..%2Fv1%2Fmedia%2Fx"):  # cleaned, not the client API
            with self.subTest(path):
                code, body = get(path, data=b"{}", method="DELETE")
                self.assertNotIn(b'"path"', body, "it reached the relay")
        for method, path in (("GET", up + "SYNTHETIC"), ("PUT", up + "SYNTHETIC"), ("POST", "/_matrix/client/v3/keys/upload")):
            with self.subTest(method=method, path=path):
                self.assertNotIn("guard", json.loads(get(path, data=None if method == "GET" else b"{}", method=method)[1]))

    def test_with_the_guard_down_registration_fails_and_never_reaches_the_relay(self):
        get = self.run_front({"mode": "restricted", "allow": ["127.0.0.1/32"]})
        for path in ("/_matrix/client/v3/register", "/_matrix/client/r0/register"):
            with self.subTest(path):
                code, body = get(path, data=b"{}")
                self.assertNotEqual(code, 200)
                self.assertNotIn(b'"path"', body, "a registration reached the relay with the guard down")

    def test_other_servers_routes_stay_unreachable(self):
        guard, seen = self.guard_listener()
        get = self.run_front({"mode": "restricted", "allow": ["127.0.0.1/32"]})
        for path in ("/_tuwunel/oidc/native", "/_synapse/admin/v1/register", "/_synapse/mas/provision_user",
                     "/_tuwunel/sso/callback/x"):
            with self.subTest(path):
                code, body = get(path, data=b"{}")
                self.assertEqual(code, 404)
                self.assertNotIn(b'"path"', body)
        self.assertEqual(seen, [])

    def test_restricted_refuses_an_unlisted_peer_whatever_its_headers(self):
        get = self.run_front({"mode": "restricted", "allow": ["192.0.2.7/32"]})
        code, body = get("/_matrix/client/versions")
        self.assertEqual(code, 403)
        self.assertEqual(json.loads(body)["errcode"], "M_FORBIDDEN", "a Matrix-style refusal a client can read")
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
