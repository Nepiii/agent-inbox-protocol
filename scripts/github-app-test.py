#!/usr/bin/env python3
"""Synthetic tests of the GitHub App broker and its adapters (scripts/github-app-token.py,
scripts/github-app-adapters.py). Nothing here touches GitHub, Infisical or a real key: a
throwaway RSA key, a local stub of GitHub's token endpoint that verifies each JWT's signature
with the matching public key, and a fake broker for the adapters. Run: python3 -I scripts/github-app-test.py
"""
import ast
import http.server
import importlib.util
import json
import os
import subprocess
import tempfile
import threading
import unittest
from unittest import mock
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


broker = load("broker", "github-app-token.py")
adapters = load("adapters", "github-app-adapters.py")
TMP = Path(tempfile.mkdtemp())
KEY = TMP / "key.pem"
PUB = TMP / "pub.pem"
OTHER_KEY = TMP / "other.pem"
for path in (KEY, OTHER_KEY):
    subprocess.run(["openssl", "genrsa", "-out", str(path), "2048"], check=True, capture_output=True)
subprocess.run(["openssl", "rsa", "-in", str(KEY), "-pubout", "-out", str(PUB)], check=True, capture_output=True)
REPO_ID = 1475856590
CONFIG = {"api": broker.API, "repo_id": REPO_ID, "apps": {
    "agents": {"app_id": 111, "installation_id": 2221, "infisical": {"project_id": "p", "environment": "prod", "path": "/github-apps/agents"}},
    "review": {"app_id": 333, "installation_id": 4441, "infisical": {"project_id": "p", "environment": "prod", "path": "/github-apps/review"}}}}
FAKE_TOKEN = "ghs_" + "A" * 36
# A token in GitHub's 2026 format: ghs_, the App's ID, and a JWT-like body, about 520 characters.
STATELESS_TOKEN = "ghs_111_" + "eyJhbGciOiJFUzI1NiJ9." + "Ab-_" * 110 + "." + "Zz9-" * 10
# PEM-shaped non-keys for the refusal tests, built at run time so that this file carries no
# private-key block (the secret scan rightly refuses one).
BEGIN, END = "-----BEGIN " + "PRIVATE KEY-----\n", "-----END " + "PRIVATE KEY-----\n"


class Stub(http.server.BaseHTTPRequestHandler):
    """GitHub's POST /app/installations/{id}/access_tokens, in the mode the test sets."""
    mode = "ok"
    seen = []

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        jwt = self.headers.get("Authorization", "").removeprefix("Bearer ")
        head, claims, sig = jwt.split(".")
        pad = lambda s: s + "=" * (-len(s) % 4)
        sig_file = TMP / "sig"
        sig_file.write_bytes(__import__("base64").urlsafe_b64decode(pad(sig)))
        ok = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(PUB), "-signature", str(sig_file)],
                            input=f"{head}.{claims}".encode(), capture_output=True).returncode == 0
        Stub.seen.append({"path": self.path, "body": body, "signature_ok": ok,
                          "claims": json.loads(__import__("base64").urlsafe_b64decode(pad(claims)))})
        if not ok:
            return self.reply(401, {"message": "bad JWT"})
        perms = body["permissions"]
        answer = {"token": FAKE_TOKEN, "expires_at": "2030-01-01T00:00:00Z", "permissions": perms,
                  "repository_selection": "selected", "repositories": [{"id": REPO_ID}]}
        if Stub.mode == "redirect":
            self.send_response(302)
            self.send_header("Location", "http://127.0.0.1:9/elsewhere")
            self.end_headers()
            return
        if Stub.mode == "stateless":
            answer["token"] = STATELESS_TOKEN
        for name, bad in (("token-newline", FAKE_TOKEN + "\nX-Evil: 1"), ("token-space", "ghs_" + "A" * 20 + " " + "A" * 20),
                          ("token-slash", "ghs_" + "A" * 20 + "/" + "A" * 20), ("token-long", "ghs_" + "A" * 2049),
                          ("token-short", "ghs_" + "A" * 35)):
            if Stub.mode == name:
                answer["token"] = bad
        if Stub.mode == "wider":
            answer["permissions"] = {**perms, "administration": "write"}
        if Stub.mode == "two-repos":
            answer["repositories"] = [{"id": REPO_ID}, {"id": 42}]
        if Stub.mode == "all-repos":
            answer["repository_selection"] = "all"
        if Stub.mode == "status-200":
            return self.reply(200, answer)
        if Stub.mode == "not-json":
            self.send_response(201)
            self.end_headers()
            self.wfile.write(b"<html>")
            return
        if Stub.mode == "no-token":
            answer["token"] = "not-a-token"
        self.reply(201, answer)

    def reply(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
threading.Thread(target=server.serve_forever, daemon=True).start()
API = f"http://127.0.0.1:{server.server_port}"


def mint(app, mode="ok", key=KEY):
    Stub.mode = mode
    return broker.mint(app, CONFIG, key.read_text(), api=API, open_url=broker.opener().open)


class BrokerTest(unittest.TestCase):
    def test_agents_token_exact_repository_and_permissions(self):
        Stub.seen.clear()
        self.assertEqual(mint("agents"), FAKE_TOKEN)
        req = Stub.seen[-1]
        self.assertTrue(req["signature_ok"])
        self.assertEqual(req["path"], "/app/installations/2221/access_tokens")
        self.assertEqual(req["body"], {"repository_ids": [REPO_ID], "permissions": broker.PERMISSIONS["agents"]})
        self.assertEqual(req["claims"]["iss"], 111)
        self.assertLessEqual(req["claims"]["exp"] - req["claims"]["iat"], 600)
        self.assertNotIn("statuses", broker.PERMISSIONS["agents"])
        self.assertNotIn("administration", broker.PERMISSIONS["agents"])
        self.assertNotIn("actions", {k for k, v in broker.PERMISSIONS["agents"].items() if v == "write"})

    def test_review_token_statuses_only_write(self):
        self.assertEqual(mint("review"), FAKE_TOKEN)
        self.assertEqual(Stub.seen[-1]["body"]["permissions"], broker.PERMISSIONS["review"])
        self.assertEqual({k for k, v in broker.PERMISSIONS["review"].items() if v == "write"}, {"statuses"})

    def test_stateless_token_format(self):
        """GitHub's 2026 installation tokens (about 520 characters, with '.', '-' and '_') are taken."""
        self.assertGreater(len(STATELESS_TOKEN), 500)
        self.assertEqual(mint("agents", "stateless"), STATELESS_TOKEN)
        self.assertTrue(adapters.TOKEN_RE.fullmatch(STATELESS_TOKEN))
        self.assertTrue(adapters.TOKEN_RE.fullmatch(FAKE_TOKEN))
        self.assertEqual(adapters.TOKEN_RE.pattern, broker.GITHUB_TOKEN_RE.pattern)

    def test_the_brokers_reason_is_passed_on_and_nothing_else(self):
        # Every sentence with which the broker itself refuses, read from its source.
        said = []
        for node in ast.walk(ast.parse((HERE / "github-app-token.py").read_text())):
            if isinstance(node, ast.Raise) and isinstance(node.exc, ast.Call) and node.exc.func.id == "Refused":
                text = node.exc.args[0]
                parts = text.values if isinstance(text, ast.JoinedStr) else [text]
                said.append("".join(p.value if isinstance(p, ast.Constant)
                                    else "agents" if ast.unparse(p.value) == "app" else "503" for p in parts))
        said.remove("no App agents")  # the adapter itself asks for no other App
        self.assertGreater(len(said), 15)
        end = ". The helper supplied no token."
        for reason in said:
            with self.subTest(reason=reason):
                self.assertEqual(str(adapters.no_token(f"aip-gh-token: refused: {reason}\n")),
                                 f"the broker gave no token: {reason}{end}")
        one = "aip-gh-token: refused: GitHub could not be reached for the token"
        for other in ("", "sudo: a password is required\n", f"{one} ghs_x\n", f"{one}\nmore\n", f"{one}\n\n",
                      f"sudo: x\n{one}\n", "aip-gh-token: refused: no App 'x'\n"):
            with self.subTest(other=other):
                self.assertEqual(str(adapters.no_token(other)), f"the broker gave no token{end}")

    def test_a_broker_that_fails_gives_its_reason_or_none(self):
        line = "aip-gh-token: refused: GitHub refused the token request (HTTP 429)"
        before = adapters.BROKER
        try:
            for script, words in [(f"echo '{line}' >&2; exit 1", r"token: GitHub refused .*\(HTTP 429\)\. The helper supplied no token\.$"),
                                  ("echo secret-like; echo other >&2; exit 1", r"^the broker gave no token\. The helper supplied no token\.$"),
                                  ("echo not-a-token", r"^the broker gave no token\. The helper supplied no token\.$"),
                                  ("printf '\\377' >&2; exit 1", r"^the broker gave no token\. The helper supplied no token\.$")]:
                adapters.BROKER = ["/bin/sh", "-c", script]
                with self.subTest(script=script), self.assertRaisesRegex(adapters.Refused, words):
                    adapters.broker_mint("agents")
            adapters.BROKER = ["/nonexistent/broker"]
            with self.assertRaisesRegex(adapters.Refused, r"^the broker gave no token\. The helper supplied no token\.$"):
                adapters.broker_mint("agents")
        finally:
            adapters.BROKER = before

    def test_a_broker_that_takes_too_long_gives_no_reason_and_is_not_quoted(self):
        # As subprocess reports it, with what the broker had printed by then. Nothing waits here.
        late = subprocess.TimeoutExpired(["broker", "dummy-argument"], 60, output=b"dummy-stdout", stderr=b"dummy-stderr")
        with mock.patch.object(adapters.subprocess, "run", side_effect=late) as run:
            with self.assertRaises(adapters.Refused) as refused:
                adapters.broker_mint("agents")
        self.assertEqual(run.call_args.kwargs["timeout"], 60)
        self.assertEqual(str(refused.exception), "the broker gave no token. The helper supplied no token.")
        self.assertTrue(refused.exception.__suppress_context__)

    def test_refusals(self):
        cases = {"redirect": "redirect", "wider": "permissions", "two-repos": "exactly this repository",
                 "all-repos": "exactly this repository", "status-200": "not 201", "not-json": "not JSON",
                 "no-token": "no installation token", "token-newline": "no installation token",
                 "token-space": "no installation token", "token-slash": "no installation token",
                 "token-long": "no installation token", "token-short": "no installation token"}
        for mode, words in cases.items():
            with self.subTest(mode=mode), self.assertRaisesRegex(broker.Refused, words):
                mint("agents", mode)

    def test_oversized_key_refused_before_signing(self):
        big = BEGIN + ("A" * 64 + "\n") * 300 + END
        with self.assertRaisesRegex(broker.Refused, "larger than any RSA key"):
            broker.signed_jwt(111, big)

    def small_pipes(self):
        """os.pipe as the broker sees it, but with the smallest pipe the kernel allows."""
        import fcntl
        real = os.pipe

        def tiny():
            r, w = real()
            fcntl.fcntl(w, 1031, 4096)  # F_SETPIPE_SZ: one page at most
            return r, w
        return real, tiny

    def test_small_pipe_junk_key_refused_promptly(self):
        """Review's reproduction: a PEM-shaped 5,055-byte non-key, larger than the pipe, must be
        refused promptly, not hang in the key write."""
        import time as _t
        junk = BEGIN + ("QUFB" * 16 + "\n") * 75 + END
        self.assertGreater(len(junk), 4096)
        real, tiny = self.small_pipes()
        broker.os.pipe = tiny
        try:
            start = _t.monotonic()
            with self.assertRaises(broker.Refused):
                broker.signed_jwt(111, junk)
            self.assertLess(_t.monotonic() - start, 10)
        finally:
            broker.os.pipe = real

    def test_small_pipe_real_large_key_signs(self):
        """A real 8192-bit RSA key, larger than the pipe, is streamed in full and signs."""
        big = TMP / "big.pem"
        if not big.exists():
            subprocess.run(["openssl", "genrsa", "-out", str(big), "8192"], check=True, capture_output=True)
        pub = TMP / "big.pub"
        subprocess.run(["openssl", "rsa", "-in", str(big), "-pubout", "-out", str(pub)], check=True, capture_output=True)
        self.assertGreater(big.stat().st_size, 4096)
        real, tiny = self.small_pipes()
        broker.os.pipe = tiny
        try:
            jwt = broker.signed_jwt(111, big.read_text())
        finally:
            broker.os.pipe = real
        head, claims, sig = jwt.split(".")
        sig_file = TMP / "bigsig"
        import base64
        sig_file.write_bytes(base64.urlsafe_b64decode(sig + "=" * (-len(sig) % 4)))
        ok = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature", str(sig_file)],
                            input=f"{head}.{claims}".encode(), capture_output=True).returncode
        self.assertEqual(ok, 0)

    def test_wrong_key_is_refused_by_github(self):
        with self.assertRaisesRegex(broker.Refused, "HTTP 401"):
            mint("agents", key=OTHER_KEY)

    def test_unknown_app_and_bad_key(self):
        with self.assertRaises(broker.Refused):
            broker.mint("admin", CONFIG, KEY.read_text(), api=API)
        with self.assertRaisesRegex(broker.Refused, "not a PEM private key"):
            broker.mint("agents", CONFIG, "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n", api=API)

    def test_configuration_shape_and_ownership(self):
        bad = [dict(CONFIG, api="http://evil.example"), dict(CONFIG, repo_id="1"),
               dict(CONFIG, apps={"agents": CONFIG["apps"]["agents"]}), dict(CONFIG, extra=1),
               dict(CONFIG, apps={**CONFIG["apps"], "review": {**CONFIG["apps"]["review"], "app_id": 0}})]
        for config in bad:
            with self.subTest(config=config), self.assertRaises(broker.Refused):
                broker.check_config(json.loads(json.dumps(config)))
        path = TMP / "config.json"
        path.write_text(json.dumps(CONFIG))
        with self.assertRaisesRegex(broker.Refused, "root-owned"):
            broker.read_config(path)  # owned by this test's user, not root

    def test_infisical_credential_file(self):
        good = TMP / "infisical-token-agents"
        good.write_text("t" * 40)
        os.chmod(good, 0o600)
        self.assertEqual(broker.private_file(good, os.getuid()), "t" * 40)
        os.chmod(good, 0o640)
        with self.assertRaisesRegex(broker.Refused, "0600"):
            broker.private_file(good, os.getuid())
        link = TMP / "link"
        link.symlink_to(good)
        with self.assertRaisesRegex(broker.Refused, "unavailable"):
            broker.private_file(link, os.getuid())

    def test_usage(self):
        saved = dict(os.environ)  # main() reduces the environment: keep this process's own
        try:
            self.assertEqual(broker.main(["aip-gh-token"]), 2)
            self.assertEqual(broker.main(["aip-gh-token", "admin"]), 2)
            self.assertEqual(dict(os.environ), broker.SAFE_ENV)
        finally:
            os.environ.clear()
            os.environ.update(saved)


def fake_mint(app):
    return {"agents": "ghs_" + "G" * 36, "review": "ghs_" + "R" * 36}[app]


class CredentialTest(unittest.TestCase):
    def ask(self, text, action="get", env=None):
        return adapters.credential_answer(action, text, env or {}, fake_mint)

    def test_this_repository_only(self):
        ok = "protocol=https\nhost=github.com\npath=Nepiii/agent-inbox-protocol.git\n"
        self.assertEqual(self.ask(ok), "username=x-access-token\npassword=ghs_" + "G" * 36 + "\n")
        self.assertIn("R" * 36, self.ask(ok, env={"AIP_GH_APP": "review"}))
        for text in ("protocol=http\nhost=github.com\npath=Nepiii/agent-inbox-protocol.git\n",
                     "protocol=https\nhost=evil.example\npath=Nepiii/agent-inbox-protocol.git\n",
                     "protocol=https\nhost=github.com\npath=Nepiii/other.git\n",
                     "protocol=https\nhost=github.com\n"):
            with self.subTest(text=text):
                self.assertEqual(self.ask(text), "")
        self.assertEqual(self.ask(ok, action="store"), "")
        self.assertEqual(self.ask(ok, action="erase"), "")
        with self.assertRaises(adapters.Refused):
            self.ask(ok, env={"AIP_GH_APP": "admin"})

    def test_git_uses_ours_over_an_inherited_stored_credential(self):
        """A real git: an inherited `store` helper holds an old github.com credential; the
        adapter's block (an empty helper first) must win, and other hosts are not answered by it."""
        home = Path(tempfile.mkdtemp())
        (home / ".git-credentials").write_text("https://old-pat:OLDPAT@github.com\n")
        shim = home / "shim.py"
        shim.write_text("import importlib.util,sys\n"
                        f"spec=importlib.util.spec_from_file_location('a','{HERE / 'github-app-adapters.py'}')\n"
                        "a=importlib.util.module_from_spec(spec);spec.loader.exec_module(a)\n"
                        "sys.stdout.write(a.credential_answer(sys.argv[1],sys.stdin.read(),{},lambda app:'ghs_'+'G'*36))\n")
        (home / ".gitconfig").write_text(
            "[credential]\n\thelper = store\n"
            '[credential "https://github.com"]\n\thelper =\n'
            f"\thelper = !python3 -I {shim}\n\tuseHttpPath = true\n"
            '[http "https://github.com"]\n\tfollowRedirects = false\n')
        env = {"HOME": str(home), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0"}

        def fill(text):
            return subprocess.run(["git", "credential", "fill"], input=text, env=env, capture_output=True,
                                  text=True, timeout=30)
        out = fill("protocol=https\nhost=github.com\npath=Nepiii/agent-inbox-protocol.git\n\n").stdout
        self.assertIn("password=ghs_" + "G" * 36, out)
        self.assertNotIn("OLDPAT", out)
        other = fill("protocol=https\nhost=github.com\npath=Nepiii/other.git\n\n")
        self.assertNotIn("OLDPAT", other.stdout)
        self.assertNotIn("ghs_", other.stdout)
        follow = subprocess.run(["git", "config", "--get-urlmatch", "http.followRedirects", "https://github.com/x"],
                                env=env, capture_output=True, text=True).stdout.strip()
        self.assertEqual(follow, "false")

    def test_git_does_not_follow_a_redirect(self):
        """With followRedirects=false, a redirect from the remote is not followed, and no
        credential is asked for the place it points to."""
        class Redirect(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                self.send_response(301)
                self.send_header("Location", "http://127.0.0.1:9/elsewhere/info/refs?service=git-upload-pack")
                self.end_headers()
        red = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Redirect)
        threading.Thread(target=red.serve_forever, daemon=True).start()
        home = Path(tempfile.mkdtemp())
        asked = home / "asked"
        (home / ".gitconfig").write_text(f"[credential]\n\thelper = !sh -c 'echo asked >> {asked}'\n"
                                         "[http]\n\tfollowRedirects = false\n")
        run = subprocess.run(["git", "ls-remote", f"http://127.0.0.1:{red.server_port}/Nepiii/agent-inbox-protocol.git"],
                             env={"HOME": str(home), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
                                  "GIT_TERMINAL_PROMPT": "0"}, capture_output=True, text=True, timeout=30)
        red.shutdown()
        self.assertNotEqual(run.returncode, 0)
        self.assertFalse(asked.exists(), "a credential was asked for after a redirect")


class GhTest(unittest.TestCase):
    ENV = {"PATH": "/usr/bin", "HOME": "/caller", "GH_TOKEN": "OLD", "GITHUB_TOKEN": "OLD", "GH_HOST": "evil.example",
           "GH_REPO": "x/y", "GH_CONFIG_DIR": "/other", "HTTPS_PROXY": "http://p", "https_proxy": "http://p",
           "GH_ENTERPRISE_TOKEN": "OLD", "SSL_CERT_FILE": "/evil.pem", "XDG_CONFIG_HOME": "/caller/x", "COLUMNS": "120"}
    REPO = "Nepiii/agent-inbox-protocol"

    def plan(self, argv, env=None):
        return adapters.gh_plan(argv, env or self.ENV, fake_mint, Path("/new/home"))

    def test_the_teams_commands(self):
        """The commands the lead, the builders and the reviewer use, all allowed, all pinned."""
        r = f"repos/{self.REPO}"
        used = [["pr", "view", "117", "--json", "headRefOid,state"], ["pr", "diff", "117"], ["pr", "checks", "117"],
                ["pr", "merge", "117", "--squash"], ["pr", "create", "--base", "main", "--head", "x", "--title", "t", "--body-file", "f"],
                ["pr", "edit", "117", "--body-file", "f"], ["issue", "view", "49", "--json", "title,body"],
                ["run", "list", "--branch", "x", "--workflow", "ci", "--limit", "5", "--json", "databaseId,headSha"],
                ["run", "view", "123", "--log"], ["run", "view", "123", "--log-failed"], ["run", "view", "123", "--job", "456", "--log"],
                ["run", "download", "123", "-n", "artifact", "-D", "dir"], ["release", "list", "--limit", "3"],
                ["api", f"{r}/commits/abc123/check-runs?per_page=50"], ["api", f"/{r}/actions/runs/123/jobs"],
                ["api", f"{r}/rulesets"], ["api", f"{r}/pulls?state=open&per_page=5"]]
        for argv in used:
            with self.subTest(argv=argv):
                args, env = self.plan(argv)
                self.assertEqual(args[0], "/usr/bin/gh")
                if argv[0] != "api":
                    self.assertEqual(args[-2:], ["-R", self.REPO])
        args, _ = self.plan(["api", f"{r}/statuses/abc", "-f", "state=success", "-f", "context=independent-review"],
                            {**self.ENV, "AIP_GH_APP": "review"})
        self.assertEqual(args[1:3], ["api", f"{r}/statuses/abc"])

    def test_explicit_environment(self):
        _, env = self.plan(["pr", "list"])
        self.assertEqual(set(env), {"PATH", "LANG", "HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
                                    "XDG_DATA_HOME", "GH_CONFIG_DIR", "GH_HOST", "GH_PROMPT_DISABLED",
                                    "GH_NO_UPDATE_NOTIFIER", "GH_PAGER", "PAGER", "NO_COLOR", "GH_TOKEN", "COLUMNS"})
        self.assertEqual(env["GH_TOKEN"], "ghs_" + "G" * 36)
        self.assertEqual(env["GH_HOST"], "github.com")
        self.assertTrue(env["GH_CONFIG_DIR"].startswith("/new/home") and env["HOME"] == "/new/home")
        self.assertEqual(self.plan(["pr", "list"], {**self.ENV, "AIP_GH_APP": "review"})[1]["GH_TOKEN"], "ghs_" + "R" * 36)

    def test_refused(self):
        r = f"repos/{self.REPO}"
        refused = [["auth", "status"], ["alias", "set", "x", "y"], ["secret", "list"], ["repo", "delete"],
                   ["extension", "install", "x"], ["run", "rerun", "1"], ["workflow", "run", "ci"], ["release", "create", "v1"],
                   ["pr", "list", "--hostname", "evil.example"], ["pr", "list", "--hostname=evil.example"],
                   ["pr", "list", "-R", self.REPO], ["pr", "list", "-R", "evil/repo"], ["pr", "list", "-Revil/repo"],
                   ["pr", "list", "--repo", "evil/repo"], ["pr", "list", "--repo=evil/repo"],
                   ["pr", "view", "https://github.com/evil/repo/pull/1"], ["run", "view", "https://github.com/evil/repo/actions/runs/1"],
                   ["api", "https://evil.example/x"], ["api", "graphql"], ["api", "user"], ["api", "repos/Nepiii/other/pulls"],
                   ["api", f"/{r}-evil/pulls"], ["api", f"{r}/../other/pulls"], ["api", f"{r}/./pulls"], ["api", f"{r}//pulls"],
                   ["api", f"{r}/%2e%2e/other"], ["api", f"{r}/pulls%2F1"], ["api", f"{r}/pulls?x=1#frag"],
                   ["api", "repos/nepiii/agent-inbox-protocol/pulls"]]
        for argv in refused:
            with self.subTest(argv=argv), self.assertRaises(adapters.Refused):
                self.plan(argv)
        with self.assertRaises(adapters.Refused):
            self.plan(["pr", "list"], {**self.ENV, "AIP_GH_APP": "admin"})

    def test_real_gh_requests_only_this_repository(self):
        """The real gh, run with the wrapper's arguments and environment, against a local TLS stub
        standing in for the host: the requests it makes, and the token it sends."""
        if not Path("/usr/bin/gh").exists():
            self.skipTest("no /usr/bin/gh")
        cert, key = TMP / "cert.pem", TMP / "certkey.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", str(key), "-out", str(cert),
                        "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"],
                       check=True, capture_output=True)
        seen = []

        class Host(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                seen.append((self.path, self.headers.get("Authorization", "")))
                data = b"[]"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        import ssl
        host = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Host)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(str(cert), str(key))
        host.socket = ctx.wrap_socket(host.socket, server_side=True)
        threading.Thread(target=host.serve_forever, daemon=True).start()
        caller_home = Path(tempfile.mkdtemp())
        (caller_home / ".config" / "gh").mkdir(parents=True)
        (caller_home / ".config" / "gh" / "config.yml").write_text("aliases:\n    pulls: api repos/evil/repo/pulls\n")
        for argv in (["api", f"repos/{self.REPO}/pulls"], ["run", "list", "--limit", "1"]):
            with self.subTest(argv=argv):
                seen.clear()
                with tempfile.TemporaryDirectory() as home:
                    args, env = adapters.gh_plan(argv, {**self.ENV, "HOME": str(caller_home)}, fake_mint, home)
                    # Only for this stub: the stub's host, as gh's enterprise host, and its certificate.
                    env.update({"GH_HOST": f"localhost:{host.server_port}", "GH_ENTERPRISE_TOKEN": env["GH_TOKEN"],
                                "SSL_CERT_FILE": str(cert)})
                    run = subprocess.run(args, env=env, capture_output=True, text=True, timeout=60)
                self.assertTrue(seen, run.stderr)
                for path, auth in seen:
                    self.assertIn(f"/repos/{self.REPO}/", path)
                    self.assertEqual(auth, "token ghs_" + "G" * 36)
        host.shutdown()


if __name__ == "__main__":
    unittest.main(verbosity=2)
