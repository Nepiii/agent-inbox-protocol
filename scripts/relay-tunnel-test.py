#!/usr/bin/env python3
"""Tests of scripts/relay-tunnel.py with synthetic hosts and keys: no connection is made. A fake
Tools stands in for ssh, ssh-keyscan, the listener listing and the relay; the configuration check
also runs once against the real `ssh -G` (when ssh is installed), on the file the script writes.
Run: python3 -I scripts/relay-tunnel-test.py
"""
import base64
import importlib.machinery
import importlib.util
import io
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stderr
from pathlib import Path

HERE = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader("relay_tunnel", str(HERE / "relay-tunnel.py"))
spec = importlib.util.spec_from_loader("relay_tunnel", loader)
rt = importlib.util.module_from_spec(spec)
loader.exec_module(rt)

# This run's own temp folder, for everything the tests and the script under test make. The
# script runs in this process (loaded above) and makes its folder with tempfile, and the tests
# count such folders before and after a refusal. In the machine's shared temp folder, another
# run of the tunnel or of these tests at the same moment would be counted as well.
SYSTEM_TMP = tempfile.gettempdir()
TMP = Path(tempfile.mkdtemp())
tempfile.tempdir = str(TMP)
KEY = TMP / "id_test"
KEY.write_text("synthetic, never used\n")
# A well-formed ED25519 public key whose key bytes are all zero: synthetic, built here.
HOST_KEY = base64.b64encode(b"\x00\x00\x00\x0bssh-ed25519\x00\x00\x00\x20" + bytes(32)).decode()
GOOD = "SHA256:" + "A" * 43
OTHER = "SHA256:" + "B" * 43


class Child:
    pid = 4242

    def __init__(self, ends=False):
        self.returncode = None
        self.ends = ends
        self.signals = []

    def poll(self):
        return self.returncode

    def wait(self, timeout=None):
        if self.ends and self.returncode is None:
            self.returncode = 255
        if self.returncode is None:
            raise KeyboardInterrupt  # the person presses Ctrl-C while the tunnel is up
        return self.returncode

    def send_signal(self, sig):
        self.signals.append(sig)
        self.returncode = -sig

    def kill(self):
        self.returncode = -9


class FakeTools:
    ssh, keyscan, keygen = "/usr/bin/ssh", "/usr/bin/ssh-keyscan", "/usr/bin/ssh-keygen"

    def __init__(self, keys=None, fingerprint=GOOD, before=(), after=None, answer=None, settings=None,
                 user_config=None, ends=False, status=200, vanish=False):
        self.keys = [f"192.0.2.10 ssh-ed25519 {HOST_KEY}"] if keys is None else keys
        self.fingerprint = fingerprint
        self.before = list(before)
        self.after = [(Child.pid, "127.0.0.1")] if after is None else after
        self.answer = json.dumps({"versions": ["v1.11"]}).encode() if answer is None else answer
        self.settings = settings  # None: the real ssh -G, or a fake mirroring the file
        self.user_config = user_config or ""
        self.ends = ends
        self.calls, self.child = [], None
        self.status, self.vanish, self.probed = status, vanish, False

    def run(self, argv, stdin=None, timeout=30):
        self.calls.append(argv)
        if argv[0] == self.keyscan:
            return 0, "\n".join(self.keys) + "\n", ""
        if argv[0] == self.keygen:
            return 0, f"256 {self.fingerprint} x (ED25519)\n", ""
        if argv[:2] == [self.ssh, "-G"] and "-F" not in argv:
            return 0, self.user_config, ""
        if argv[:3] == [self.ssh, "-G", "-F"]:
            if self.settings is not None:
                return 0, self.settings(argv[3]), ""
            return subprocess.run(["ssh", *argv[1:]], capture_output=True, text=True).returncode, \
                subprocess.run(["ssh", *argv[1:]], capture_output=True, text=True).stdout, ""
        raise AssertionError(f"unexpected run: {argv}")

    def start(self, argv):
        self.calls.append(argv)
        self.child = Child(self.ends)
        return self.child

    def listeners(self, port):
        if self.vanish and self.probed:
            return []
        return self.after if self.child else self.before

    def versions(self, port, end):
        assert port == 8008 and end > 0
        self.probed = True
        return self.status, self.answer


def mirrored(folder_config):
    """ssh -G's output for the written file, built from the file itself: for systems without ssh."""
    text = Path(folder_config).read_text()
    values = dict(line.strip().split(" ", 1) for line in text.splitlines()[1:])
    folder = str(Path(folder_config).parent)
    exp = rt.expected_settings(values["HostName"], values["User"], int(values["Port"]),
                               values["IdentityFile"].strip('"'), folder)
    return "".join(f"{k} {v}\n" for k, vs in exp.items() for v in vs)


HAVE_SSH = shutil.which("ssh") is not None


def run(args, tools, answer=GOOD):
    err, out = io.StringIO(), []
    with redirect_stderr(err):
        code = rt.main(args, tools=tools, ask=lambda prompt: answer, out=out.append)
    return code, out, err.getvalue()


ARGS = ["--host", "192.0.2.10", "--user", "agent", "--key", str(KEY)]


class Tunnel(unittest.TestCase):
    def test_the_tunnel_comes_up_and_ends_on_ctrl_c(self):
        tools = FakeTools(settings=None if HAVE_SSH else mirrored)
        code, out, err = run(ARGS, tools)
        self.assertEqual(code, 0, err)
        self.assertIn("tunnel: relay at http://127.0.0.1:8008 answers (via ssh to agent@192.0.2.10)", out)
        self.assertEqual(out[-1], "tunnel: ended")
        started = [c for c in tools.calls if "-N" in c]
        self.assertEqual(len(started), 1)
        self.assertEqual(started[0][:3], ["/usr/bin/ssh", "-N", "-F"])
        self.assertEqual(started[0][-1], "aip-pilot-relay")
        self.assertFalse(Path(started[0][3]).exists(), "the tunnel's folder was not removed")

    def test_the_configuration_it_writes(self):
        folder = Path(tempfile.mkdtemp())
        text = rt.config_text("192.0.2.10", "agent", 22, str(KEY), str(folder))
        for line in ("StrictHostKeyChecking yes", "ProxyCommand none", "ProxyJump none", "ForwardAgent no",
                     "ControlMaster no", "ForkAfterAuthentication no", "LocalForward 127.0.0.1:8008 127.0.0.1:8008",
                     "GlobalKnownHostsFile /dev/null", "ExitOnForwardFailure yes"):
            self.assertIn(f"    {line}\n", text)
        self.assertEqual(text.count("Forward 127"), 1)

    @unittest.skipUnless(HAVE_SSH, "ssh is not installed")
    def test_the_real_ssh_reads_it_as_expected(self):
        folder = tempfile.mkdtemp()
        config = os.path.join(folder, "ssh_config")
        rt.write_new(config, rt.config_text("192.0.2.10", "agent", 2222, str(KEY), folder))
        rt.check_settings(config, rt.expected_settings("192.0.2.10", "agent", 2222, str(KEY), folder), rt.Tools())


class Refusals(unittest.TestCase):
    """Each refusal happens before ssh is started, and leaves no folder behind."""

    def refused(self, args, tools, words, answer=GOOD):
        before = set(Path(tempfile.gettempdir()).glob("aip-tunnel-*"))
        code, out, err = run(args, tools, answer)
        self.assertEqual(code, 1, (out, err))
        self.assertIn(words, err)
        self.assertFalse(any("-N" in c for c in tools.calls), "ssh was started")
        self.assertEqual(set(Path(tempfile.gettempdir()).glob("aip-tunnel-*")), before, "a folder was left")

    def test_a_fingerprint_that_differs(self):
        self.refused(ARGS, FakeTools(fingerprint=OTHER), "do not connect")

    def test_a_malformed_fingerprint(self):
        self.refused(ARGS, FakeTools(), "a fingerprint looks like", answer="SHA256:short")

    def test_no_host_key_or_two(self):
        self.refused(ARGS, FakeTools(keys=[]), "exactly one ED25519 host key")
        two = [f"192.0.2.10 ssh-ed25519 {HOST_KEY}"] * 2
        self.refused(ARGS, FakeTools(keys=two), "exactly one ED25519 host key")

    def test_a_marked_or_other_key_line(self):
        self.refused(ARGS, FakeTools(keys=[f"@revoked 192.0.2.10 ssh-ed25519 {HOST_KEY}"]), "not one ED25519 key")
        self.refused(ARGS, FakeTools(keys=[f"192.0.2.10 ssh-rsa {HOST_KEY}"]), "not one ED25519 key")

    def test_the_port_is_taken(self):
        self.refused(ARGS, FakeTools(before=[(99, "127.0.0.1")]), "already listens")

    def test_settings_that_differ(self):
        def extra(config):
            return mirrored(config) + "remoteforward [127.0.0.1]:9 [127.0.0.1]:9\n"
        self.refused(ARGS, FakeTools(settings=extra), "remoteforward is set")

        def agent(config):
            return mirrored(config).replace("forwardagent no", "forwardagent yes")
        self.refused(ARGS, FakeTools(settings=agent), "forwardagent")

        def proxy(config):
            return mirrored(config) + "proxycommand nc %h %p\n"
        self.refused(ARGS, FakeTools(settings=proxy), "proxycommand is set")

    def test_another_runs_folder_is_not_counted(self):
        """What another run of the tunnel, or of these tests, makes in the machine's shared temp
        folder at the same moment is not this run's: a refusal here leaves no folder of its
        own, whatever appears there meanwhile."""
        made = []

        def meanwhile(config):
            # As another process's tunnel does, while this one is being refused.
            made.append(tempfile.mkdtemp(prefix="aip-tunnel-", dir=SYSTEM_TMP))
            return mirrored(config) + "remoteforward [127.0.0.1]:9 [127.0.0.1]:9\n"
        try:
            self.refused(ARGS, FakeTools(settings=meanwhile), "remoteforward is set")
            self.assertEqual(len(made), 1)
        finally:
            for folder in made:
                os.rmdir(folder)

    def test_values_ssh_would_expand_or_break_on(self):
        for bad in (["--host", "192.0.2.10\nProxyCommand x"], ["--host", "%h"], ["--host", "a b"],
                    ["--user", "Agent$"], ["--port", "0"], ["--port", "70000"]):
            args = list(ARGS)
            if bad[0] in args:
                args[args.index(bad[0]) + 1] = bad[1]
            else:
                args += bad
            with self.subTest(bad):
                self.refused(args, FakeTools(), "")
        self.refused(["--host", "192.0.2.10", "--user", "agent", "--key", str(TMP / "missing")], FakeTools(),
                     "does not exist")


class AfterStart(unittest.TestCase):
    def test_a_foreign_listener_or_another_address(self):
        for after in ([(Child.pid, "127.0.0.1"), (99, "127.0.0.1")], [(Child.pid, "::1")], [(None, "127.0.0.1")]):
            tools = FakeTools(settings=mirrored, after=after)
            with self.subTest(after):
                code, out, err = run(ARGS, tools)
                self.assertEqual(code, 1)
                self.assertIn("not only this ssh on 127.0.0.1", err)
                self.assertTrue(tools.child.signals, "the ssh it started was not stopped")

    def test_not_a_relay_through_the_tunnel(self):
        for answer in (b"<html>", json.dumps({"versions": []}).encode(), json.dumps({"versions": [1]}).encode(),
                       json.dumps(["v1"]).encode()):
            tools = FakeTools(settings=mirrored, answer=answer)
            with self.subTest(answer):
                rt.PROBE_SECONDS, saved = 2, rt.PROBE_SECONDS
                try:
                    code, out, err = run(ARGS, tools)
                finally:
                    rt.PROBE_SECONDS = saved
                self.assertEqual(code, 1)
                self.assertTrue(tools.child.signals)

    def test_an_answer_that_is_not_200(self):
        for status in (302, 404, 500):
            tools = FakeTools(settings=mirrored, status=status)
            with self.subTest(status):
                code, out, err = run(ARGS, tools)
                self.assertEqual(code, 1)
                self.assertIn(f"HTTP {status}", err)

    def test_the_listener_vanishes_during_the_check(self):
        tools = FakeTools(settings=mirrored, vanish=True)
        code, out, err = run(ARGS, tools)
        self.assertEqual(code, 1)
        self.assertIn("no longer only this ssh", err)
        self.assertFalse(any("answers" in line for line in out), "success was printed")

    def test_ssh_ends_on_its_own(self):
        tools = FakeTools(settings=mirrored, ends=True)
        code, out, err = run(ARGS, tools)
        self.assertEqual(code, 1)
        self.assertIn("the tunnel ended", err)


class FromSshConfig(unittest.TestCase):
    def config(self, extra=""):
        return f"hostname 192.0.2.10\nuser agent\nport 22\nidentityfile {KEY}\nidentityfile {TMP}/absent\n{extra}"

    def test_it_takes_the_four_values_and_nothing_else(self):
        tools = FakeTools(settings=mirrored, user_config=self.config("forwardagent yes\nremoteforward x\n"))
        code, out, err = run(["--from-ssh-config", "lume-main"], tools)
        self.assertEqual(code, 0, err)
        self.assertIn(f"tunnel: from your SSH configuration for lume-main: agent@192.0.2.10, port 22, key {KEY}", out)
        self.assertIn("Match exec", out[0], "the warning did not come first")
        self.assertIn("ssh to agent@192.0.2.10", out[-3])

    def test_a_route_through_a_proxy_is_refused(self):
        for extra in ("proxycommand gcloud compute start-iap-tunnel x 22\n", "proxyjump bastion\n"):
            tools = FakeTools(user_config=self.config(extra))
            with self.subTest(extra):
                code, out, err = run(["--from-ssh-config", "lume-main"], tools)
                self.assertEqual(code, 1)
                self.assertIn("proxy or a jump host", err)
                self.assertFalse(any(c[0] == tools.keyscan for c in tools.calls))

    def test_a_host_that_is_not_a_plain_name(self):
        code, out, err = run(["--from-ssh-config=-oProxyCommand=x"], FakeTools())
        self.assertEqual(code, 1)
        self.assertIn("not a plain SSH host name", err)


class Interactive(unittest.TestCase):
    def ask_in_turn(self, answers):
        prompts, queue = [], list(answers)

        def ask(prompt):
            prompts.append(prompt)
            return queue.pop(0)
        return ask, prompts

    def test_explicit_values_by_default_and_no_ssh_configuration_read(self):
        tools = FakeTools(settings=mirrored)
        ask, prompts = self.ask_in_turn(["192.0.2.10", "agent", "", str(KEY), GOOD])
        out = []
        with redirect_stderr(io.StringIO()):
            code = rt.main([], tools=tools, ask=ask, out=out.append)
        self.assertEqual(code, 0)
        self.assertEqual(len(prompts), 5)
        self.assertIn("address", prompts[0])
        self.assertIn("fingerprint", prompts[4])
        self.assertFalse(any(c[:2] == ["/usr/bin/ssh", "-G"] and "-F" not in c for c in tools.calls),
                         "the person's SSH configuration was read without --from-ssh-config")

    def test_partial_options_are_a_usage_error(self):
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as stop:
            rt.main(["--host", "192.0.2.10"], tools=FakeTools(), ask=lambda p: "", out=print)
        self.assertEqual(stop.exception.code, 2)


class Deadline(unittest.TestCase):
    """The real versions request, against a local server: a slow answer cannot hold the check past
    its total limit, and a real answer is read."""

    def server(self, handler):
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        listener.listen(4)
        stop = threading.Event()

        def serve():
            listener.settimeout(0.2)
            while not stop.is_set():
                try:
                    conn, _ = listener.accept()
                except socket.timeout:
                    continue
                threading.Thread(target=handler, args=(conn, stop), daemon=True).start()
        threading.Thread(target=serve, daemon=True).start()
        self.addCleanup(lambda: (stop.set(), listener.close()))
        return listener.getsockname()[1]

    class Real:
        versions = staticmethod(rt.Tools.versions)

    def with_port(self, port):
        saved = rt.PORT
        rt.PORT = port
        self.addCleanup(lambda: setattr(rt, "PORT", saved))

    def test_a_trickling_answer_is_cut_at_the_total_limit(self):
        def trickle(conn, stop):
            with conn:
                conn.recv(4096)
                conn.sendall(b"HTTP/1.0 200 OK\r\n")
                while not stop.is_set():
                    try:
                        conn.sendall(b"X")
                    except OSError:
                        return
                    time.sleep(0.3)
        self.with_port(self.server(trickle))
        start = time.monotonic()
        with self.assertRaises(rt.Refused):
            rt.probe(self.Real, 2)
        self.assertLess(time.monotonic() - start, 3.5)

    def test_a_real_answer_is_read(self):
        body = json.dumps({"versions": ["v1.11"]}).encode()

        def answer(conn, stop):
            with conn:
                conn.recv(4096)
                conn.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n" + body)
        self.with_port(self.server(answer))
        rt.probe(self.Real, 3)


if __name__ == "__main__":
    unittest.main(verbosity=1)
