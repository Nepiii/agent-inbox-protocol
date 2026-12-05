#!/usr/bin/env python3
"""Synthetic tests of the GitHub App broker and its adapters (scripts/github-app-token.py,
scripts/github-app-adapters.py). Nothing here touches GitHub, Infisical or a real key: a
throwaway RSA key, a local stub of GitHub's token endpoint that verifies each JWT's signature
with the matching public key, and a fake broker for the adapters. Run: python3 -I scripts/github-app-test.py
"""
import http.server
import importlib.util
import json
import os
import subprocess
import tempfile
import threading
import unittest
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

    def test_refusals(self):
        cases = {"redirect": "redirect", "wider": "permissions", "two-repos": "exactly this repository",
                 "all-repos": "exactly this repository", "status-200": "not 201", "not-json": "not JSON",
                 "no-token": "no installation token"}
        for mode, words in cases.items():
            with self.subTest(mode=mode), self.assertRaisesRegex(broker.Refused, words):
                mint("agents", mode)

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
    ENV = {"PATH": "/usr/bin", "HOME": "/h", "GH_TOKEN": "OLD", "GITHUB_TOKEN": "OLD", "GH_HOST": "evil.example",
           "GH_REPO": "x/y", "GH_CONFIG_DIR": "/other", "HTTPS_PROXY": "http://p", "https_proxy": "http://p",
           "GH_ENTERPRISE_TOKEN": "OLD"}

    def plan(self, argv, env=None):
        return adapters.gh_plan(argv, env or self.ENV, fake_mint, Path("/fixed/gh-config"))

    def test_allowed_and_pinned(self):
        args, env = self.plan(["pr", "list"])
        self.assertEqual(args, ["/usr/bin/gh", "pr", "list", "-R", "Nepiii/agent-inbox-protocol"])
        self.assertEqual(env["GH_TOKEN"], "ghs_" + "G" * 36)
        self.assertEqual(env["GH_HOST"], "github.com")
        self.assertEqual(env["GH_CONFIG_DIR"], "/fixed/gh-config")
        for gone in ("GITHUB_TOKEN", "GH_REPO", "HTTPS_PROXY", "https_proxy", "GH_ENTERPRISE_TOKEN"):
            self.assertNotIn(gone, env)
        args, env = self.plan(["pr", "view", "12", "--repo=Nepiii/agent-inbox-protocol"])
        self.assertEqual(args[-1], "--repo=Nepiii/agent-inbox-protocol")
        args, _ = self.plan(["api", "repos/Nepiii/agent-inbox-protocol/statuses/abc", "-f", "state=success"],
                            {**self.ENV, "AIP_GH_APP": "review"})
        self.assertEqual(args[1:3], ["api", "repos/Nepiii/agent-inbox-protocol/statuses/abc"])

    def test_refused(self):
        refused = [["auth", "status"], ["alias", "set", "x", "y"], ["secret", "list"], ["repo", "delete"],
                   ["pr", "list", "--hostname", "evil.example"], ["pr", "list", "-R", "evil/repo"],
                   ["pr", "list", "--repo=evil/repo"], ["api", "https://evil.example/x"], ["api", "graphql"],
                   ["api", "repos/Nepiii/other/pulls"], ["api", "user"], ["api", "/repos/Nepiii/agent-inbox-protocol-evil"],
                   ["run", "rerun", "1"], ["workflow", "run", "ci"], ["release", "create", "v1"], ["extension", "install", "x"]]
        for argv in refused:
            with self.subTest(argv=argv), self.assertRaises(adapters.Refused):
                self.plan(argv)
        with self.assertRaises(adapters.Refused):
            self.plan(["pr", "list"], {**self.ENV, "AIP_GH_APP": "admin"})


if __name__ == "__main__":
    unittest.main(verbosity=2)
