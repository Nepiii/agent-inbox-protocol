#!/usr/bin/env python3
"""Tests for scripts/site-deploy.py and scripts/site-postdeploy-check.py against local fakes:
a fake Cloudflare API and a fake live site, both on 127.0.0.1. No Cloudflare call and no real
token. Run inside the loopback-only boundary in CI:
    scripts/loopback-only.sh python3 -I scripts/site-deploy-test.py
"""
import base64
import email.parser
import email.policy
import hashlib
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
DEPLOY, CHECK = SCRIPTS / "site-deploy.py", SCRIPTS / "site-postdeploy-check.py"
TOKEN = "aip-test-token-" + "5f0e2c9a71"          # synthetic
ACCOUNT = "0123456789abcdef0123456789abcdef"      # synthetic
UPLOAD_JWT, COMPLETION_JWT = "aip-upload-jwt-7d1e", "aip-completion-jwt-93c4"
SITE = {"index.html": b"<!doctype html><title>Home</title><h1>Home</h1>",
        "docs/index.html": b"<!doctype html><title>Docs</title><h1>Docs</h1>",
        "404.html": b"<!doctype html><title>Not found</title><h1>Not found</h1>",
        "_astro/app.js": b"export const x = 1;\n", "favicon.svg": b"<svg xmlns='http://www.w3.org/2000/svg'/>"}


def _site_headers():
    """The reviewed site/headers, parsed by the deploy helper, as the live site serves them."""
    import importlib.machinery
    import importlib.util
    loader = importlib.machinery.SourceFileLoader("aip_site_deploy", str(SCRIPTS.parent / "deploy" / "aip-site-deploy"))
    spec = importlib.util.spec_from_loader("aip_site_deploy", loader)
    helper = importlib.util.module_from_spec(spec)
    loader.exec_module(helper)
    return helper.parse_site_headers((SCRIPTS.parent / "site" / "headers").read_bytes())[0]


SITE_HEADERS = _site_headers()


def parse_form(headers, body):
    msg = email.parser.BytesParser(policy=email.policy.HTTP).parsebytes(
        b"Content-Type: " + headers["Content-Type"].encode() + b"\r\n\r\n" + body)
    return {part.get_param("name", header="content-disposition"): (part.get_content_type(), part.get_payload(decode=True))
            for part in msg.iter_parts()}


class FakeCloudflare(http.server.BaseHTTPRequestHandler):
    """The documented endpoints, recording every request. `fail` names a step to fail."""
    requests, stored, fail, extra_bucket_hash, redirect_to, delay_put, active = [], set(), None, None, None, None, []
    # the status of each kind of successful answer; `bucket_mode` "early-jwt" puts a completion token
    # on an intermediate bucket's answer, "no-final-jwt" leaves it off the last one
    statuses, bucket_mode = {"session": 200, "bucket": 200, "final": 201, "script": 200}, None

    def log_message(self, *args):
        pass

    def reply(self, status, result, success=True):
        body = json.dumps({"success": success, "errors": [] if success else [{"code": 10000, "message": f"failed; token {TOKEN}"}],
                           "messages": [], "result": result}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def handle_any(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        cls = FakeCloudflare
        cls.requests.append((self.command, self.path, self.headers.get("Authorization"), dict(self.headers), body))
        acct = f"/client/v4/accounts/{ACCOUNT}"
        if cls.redirect_to:  # every request redirected to the second listener
            code, target = cls.redirect_to
            self.send_response(code)
            self.send_header("Location", target + self.path)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.command == "POST" and self.path == f"{acct}/workers/scripts/agentinboxprotocol/assets-upload-session":
            if self.headers.get("Authorization") != f"Bearer {TOKEN}":
                return self.reply(403, None, success=False)
            manifest = json.loads(body)["manifest"]
            missing = [e["hash"] for e in manifest.values() if e["hash"] not in cls.stored]
            buckets = [missing[i:i + 2] for i in range(0, len(missing), 2)]
            if cls.extra_bucket_hash:
                buckets.append([cls.extra_bucket_hash])
            return self.reply(cls.statuses["session"], {"jwt": UPLOAD_JWT if buckets else COMPLETION_JWT, "buckets": buckets})
        if self.command == "POST" and self.path == f"{acct}/workers/assets/upload?base64=true":
            if self.headers.get("Authorization") != f"Bearer {UPLOAD_JWT}":
                return self.reply(403, None, success=False)
            form = parse_form(self.headers, body)
            cls.stored |= set(form)
            done = sum(1 for m, p, *_ in cls.requests if p.endswith("/assets/upload?base64=true"))
            session = json.loads(next(b for m, p, a, h, b in cls.requests if p.endswith("/assets-upload-session")))
            if len(cls.stored & {e["hash"] for e in session["manifest"].values()}) == len(session["manifest"]):
                return self.reply(cls.statuses["final"], {} if cls.bucket_mode == "no-final-jwt" else {"jwt": COMPLETION_JWT})
            return self.reply(cls.statuses["bucket"], {"jwt": COMPLETION_JWT} if cls.bucket_mode == "early-jwt" else {})
        if self.command == "PUT" and self.path == f"{acct}/workers/scripts/agentinboxprotocol":
            if cls.fail == "script":
                return self.reply(500, None, success=False)
            if cls.fail == "script-400":
                return self.reply(400, None, success=False)
            if cls.fail == "script-408":    # Cloudflare-shaped JSON, but a timeout status: not proof
                return self.reply(408, None, success=False)
            if cls.fail == "script-403-html":   # a proxy's page, not Cloudflare's JSON: not proof
                page = b"<html>forbidden</html>"
                self.send_response(403)
                self.send_header("Content-Length", str(len(page)))
                self.end_headers()
                self.wfile.write(page)
                return None
            if cls.fail == "script-drop":   # the request arrives, then the connection closes with no answer
                self.close_connection = True
                return None
            if cls.delay_put is not None:   # the request completes only when the test releases it
                cls.delay_put.wait(30)
            if cls.statuses["script"] == 200:
                cls.active.append(body)     # applied: this version is now the one served
            # any other success status (e.g. 202 Accepted) is accepted but not yet applied here
            return self.reply(cls.statuses["script"], {"id": "agentinboxprotocol"})
        self.reply(404, None, success=False)  # anything else, such as a domains or routes call, is not served

    do_GET = do_POST = do_PUT = handle_any


class FakeSite(http.server.BaseHTTPRequestHandler):
    """Serves a dist as Cloudflare's assets would (auto-trailing-slash, 404 page); `tamper` alters it."""
    dist, tamper, fresh_at, seen, lock, delay = None, None, 0.0, {}, threading.Lock(), 0.0

    def log_message(self, *args):
        pass

    def do_GET(self):
        path = self.path
        rel = "index.html" if path == "/" else path.lstrip("/") + ("index.html" if path.endswith("/") else "")
        with FakeSite.lock:
            FakeSite.seen[rel] = n = FakeSite.seen.get(rel, 0) + 1  # this path's request number
        file = FakeSite.dist / rel
        status, body = (200, file.read_bytes()) if file.is_file() else (404, (FakeSite.dist / "404.html").read_bytes())
        headers = {"Content-Type": "text/html", **dict(SITE_HEADERS)}
        if FakeSite.tamper == "no-csp":
            del headers["Content-Security-Policy"]
        if FakeSite.tamper == "weak-csp" and rel == "docs/index.html":
            headers["Content-Security-Policy"] = "default-src *"
        if FakeSite.tamper == "beacon" and rel == "index.html":
            body = body + b'<script defer src="https://static.cloudflareinsights.com/beacon.min.js" data-cf-beacon="{}"></script>'
        if FakeSite.tamper == "cookie" and rel == "docs/index.html":
            headers["Set-Cookie"] = "__cf_bm=x; path=/"
        if FakeSite.tamper == "no404" and status == 404:
            status, body = 200, (FakeSite.dist / "index.html").read_bytes()
        if FakeSite.tamper == "missing" and rel == "_astro/app.js":
            status, body = 404, (FakeSite.dist / "404.html").read_bytes()
        # An edge still serving the previous state for a while: a new file answering 404, a
        # page its previous bytes, until fresh_at.
        if FakeSite.tamper == "stale" and time.monotonic() < FakeSite.fresh_at:
            if rel == "_astro/app.js":
                status, body = 404, (FakeSite.dist / "404.html").read_bytes()
            if rel == "docs/index.html":
                body = b"<!doctype html><title>previous docs</title>"
        # The first response for / shows the host's own changes (an injected beacon, a cookie,
        # no CSP) on old bytes; every later one is clean.
        if FakeSite.tamper in ("dirty-then-clean", "dirty-and-stale") and rel == "index.html" and n == 1:
            body = b"<!doctype html><title>old</title>"
            body += b'<script src="https://static.cloudflareinsights.com/beacon.min.js" data-cf-beacon="{}"></script>'
            headers["Set-Cookie"] = "__cf_bm=x; path=/"
            del headers["Content-Security-Policy"]
        if FakeSite.tamper == "dirty-and-stale" and rel == "_astro/app.js" and n == 1:
            status, body = 404, (FakeSite.dist / "404.html").read_bytes()
        # Old bytes first; every later response for the path is right but slow to arrive.
        if FakeSite.tamper in ("slow-late", "slow-many") and rel in (("index.html",) if FakeSite.tamper == "slow-late"
                                                                    else ("index.html", "docs/index.html")):
            if n == 1:
                body = b"<!doctype html><title>old</title>"
            else:
                time.sleep(FakeSite.delay)
        # A retry that keeps making progress, slowly: one header line, or one body byte, every
        # 0.22 s. Each piece arrives well within any socket timeout.
        if FakeSite.tamper in ("trickle-body", "trickle-headers") and rel == "index.html":
            if n == 1:
                body = b"<!doctype html><title>old</title>"
            else:
                lines = [f"HTTP/1.1 {status} OK\r\n".encode()]
                lines += [f"{k}: {v}\r\n".encode() for k, v in headers.items()]
                lines += [f"Content-Length: {len(body)}\r\n\r\n".encode()]
                try:
                    if FakeSite.tamper == "trickle-headers":
                        for line in lines:
                            self.wfile.write(line)
                            self.wfile.flush()
                            time.sleep(0.22)
                        self.wfile.write(body)
                    else:
                        self.wfile.write(b"".join(lines))
                        for i in range(len(body)):
                            self.wfile.write(body[i:i + 1])
                            self.wfile.flush()
                            time.sleep(0.22)
                except OSError:
                    pass  # the check stopped listening
                return
        self.send_response(status)
        for k, v in headers.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def serve(handler):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


class DeployTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.dist = self.tmp / "dist"
        for rel, data in SITE.items():
            (self.dist / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.dist / rel).write_bytes(data)
        self.manifest = self.tmp / "dist-manifest.json"
        self.manifest.write_text(json.dumps({rel: hashlib.sha256(d).hexdigest() for rel, d in SITE.items()}))
        FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.fail = [], set(), None
        FakeCloudflare.extra_bucket_hash = FakeCloudflare.redirect_to = FakeCloudflare.bucket_mode = None
        FakeCloudflare.statuses = {"session": 200, "bucket": 200, "final": 201, "script": 200}
        self.server, origin = serve(FakeCloudflare)
        self.api = origin + "/client/v4"

    def tearDown(self):
        self.server.shutdown()

    def deploy(self, env_extra=None, api=None, args=None):
        env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "CLOUDFLARE_API_TOKEN": TOKEN,
               "CLOUDFLARE_ACCOUNT_ID": ACCOUNT, **(env_extra or {})}
        env = {k: v for k, v in env.items() if v is not None}
        cmd = [sys.executable, "-I", str(DEPLOY), *(args if args is not None else
               ["--api-base", api or self.api, "--dist", str(self.dist), "--manifest", str(self.manifest)])]
        self.assertFalse(any(TOKEN in c or ACCOUNT in c for c in cmd))  # credentials never in argv
        run = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=120)
        for secret in (TOKEN, ACCOUNT, UPLOAD_JWT, COMPLETION_JWT):
            self.assertNotIn(secret, run.stdout + run.stderr)
        return run

    def test_documented_flow_uploads_exactly_the_reviewed_files(self):
        run = self.deploy()
        self.assertEqual(run.returncode, 0, run.stderr)
        steps = [(m, p.split("/client/v4")[1].replace(ACCOUNT, "{a}")) for m, p, *_ in FakeCloudflare.requests]
        self.assertEqual(steps, [("POST", "/accounts/{a}/workers/scripts/agentinboxprotocol/assets-upload-session"),
                                 ("POST", "/accounts/{a}/workers/assets/upload?base64=true"),
                                 ("POST", "/accounts/{a}/workers/assets/upload?base64=true"),
                                 ("POST", "/accounts/{a}/workers/assets/upload?base64=true"),
                                 ("PUT", "/accounts/{a}/workers/scripts/agentinboxprotocol")])
        self.assertFalse(any("/domains" in p or "/routes" in p for m, p, *_ in FakeCloudflare.requests))
        self.assertIn("domains and routes were not touched", run.stdout)
        manifest = json.loads(FakeCloudflare.requests[0][4])["manifest"]
        self.assertEqual(set(manifest), {"/" + rel for rel in SITE})
        for rel, data in SITE.items():  # the documented example's hash
            ext = rel.rsplit(".", 1)[1]
            self.assertEqual(manifest["/" + rel], {"hash": hashlib.sha256((base64.b64encode(data).decode() + ext).encode()).hexdigest()[:32],
                                                   "size": len(data)})
        uploaded = {}
        for m, p, auth, headers, body in FakeCloudflare.requests[1:4]:
            self.assertEqual(auth, f"Bearer {UPLOAD_JWT}")
            uploaded.update(parse_form(headers, body))
        by_hash = {e["hash"]: rel for rel, e in manifest.items()}
        for h, (ctype, payload) in uploaded.items():
            self.assertEqual(base64.b64decode(payload), SITE[by_hash[h].lstrip("/")])
        self.assertEqual(uploaded[manifest["/index.html"]["hash"]][0], "text/html")
        m, p, auth, headers, body = FakeCloudflare.requests[4]
        form = parse_form(headers, body)
        metadata = json.loads(form["metadata"][1])
        self.assertEqual(metadata["assets"]["jwt"], COMPLETION_JWT)
        self.assertEqual(metadata["main_module"], "worker.mjs")
        self.assertEqual(form["worker.mjs"][1], (SCRIPTS / "site-worker.mjs").read_bytes())

    def test_staging_accepts_any_successful_2xx(self):
        """The live API answered an intermediate bucket with 202 (2026-12-03). For staging calls,
        success is a 2xx with "success": true, as in Cloudflare's own client; the completion token
        is the last bucket's, whatever its status. The publishing request stays at exactly 200."""
        for statuses in ({"session": 200, "bucket": 202, "final": 201, "script": 200},   # as observed
                         {"session": 201, "bucket": 202, "final": 200, "script": 200},
                         {"session": 202, "bucket": 200, "final": 202, "script": 200}):
            with self.subTest(statuses=statuses):
                FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.statuses = [], set(), statuses
                FakeCloudflare.active = []
                run = self.deploy()
                self.assertEqual(run.returncode, 0, run.stderr)
                m, p, auth, headers, body = FakeCloudflare.requests[-1]
                self.assertEqual(json.loads(parse_form(headers, body)["metadata"][1])["assets"]["jwt"], COMPLETION_JWT)
                self.assertEqual(len(FakeCloudflare.active), 1)

    def test_the_publishing_request_needs_exactly_200(self):
        """202 Accepted (or any other 2xx) to the script upload does not prove the version was
        applied: it is a failure at the publishing step, never treated as definite."""
        for script in (201, 202, 204):
            with self.subTest(script=script):
                FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.active = [], set(), []
                FakeCloudflare.statuses = {"session": 200, "bucket": 202, "final": 201, "script": script}
                run = self.deploy()
                self.assertEqual(run.returncode, 2, run.stdout)
                self.assertIn(f"FAILED at script and assets: HTTP {script}", run.stderr)

    def test_the_completion_token_comes_only_with_the_last_bucket(self):
        for mode, needle in (("early-jwt", "file upload 1/3: a completion token before the last bucket"),
                             ("no-final-jwt", "every bucket was sent but no completion token was returned")):
            with self.subTest(mode=mode):
                FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.bucket_mode = [], set(), mode
                FakeCloudflare.statuses = {"session": 200, "bucket": 202, "final": 201, "script": 200}
                run = self.deploy()
                self.assertEqual(run.returncode, 2, run.stdout)
                self.assertIn(needle, run.stderr)
                self.assertNotIn("PUT", [m for m, *_ in FakeCloudflare.requests])   # never published

    def test_a_success_status_without_success_true_still_fails(self):
        """A 2xx is not enough on its own: the answer must also say "success": true."""
        FakeCloudflare.statuses = {"session": 200, "bucket": 202, "final": 201, "script": 200}
        real = FakeCloudflare.reply

        def unsuccessful_202(handler, status, result, success=True):
            return real(handler, status, result, success=False if status == 202 else success)

        with mock.patch.object(FakeCloudflare, "reply", unsuccessful_202):
            run = self.deploy()
        self.assertEqual(run.returncode, 2, run.stdout)
        self.assertIn("file upload 1/3: HTTP 202, not successful", run.stderr)
        self.assertNotIn("PUT", [m for m, *_ in FakeCloudflare.requests])

    def test_second_run_uploads_nothing_new(self):
        self.assertEqual(self.deploy().returncode, 0)
        FakeCloudflare.requests = []
        run = self.deploy()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST", "PUT"])
        self.assertIn("0 uploaded", run.stdout)

    def test_refuses_before_any_request(self):
        cases = {
            "differs": lambda: (self.dist / "index.html").write_bytes(b"changed"),
            "extra": lambda: (self.dist / "extra.js").write_bytes(b"x"),
            "missing": lambda: (self.dist / "favicon.svg").unlink(),
        }
        for name, mutate in cases.items():
            with self.subTest(name=name):
                self.setUp()
                mutate()
                run = self.deploy()
                self.assertEqual(run.returncode, 1, run.stderr)
                self.assertIn("does not match the reviewed manifest", run.stderr)
                self.assertEqual(FakeCloudflare.requests, [])
                self.tearDown()
        refusals = [
            ({"env_extra": {"CLOUDFLARE_API_TOKEN": ""}}, "must be injected"),
            ({"env_extra": {"CLOUDFLARE_ACCOUNT_ID": "acct"}}, "must be injected"),
            ({"env_extra": {"GEMINI_API_KEY": "x"}}, "also present: GEMINI_API_KEY"),        # only the two values
            ({"env_extra": {"HTTPS_PROXY": "http://127.0.0.1:9"}}, "also present: HTTPS_PROXY"),
            ({"api": "http://example.com/client/v4"}, "API base must be Cloudflare's"),
            ({"env_extra": {"CLOUDFLARE_API_TOKEN": "real-looking-token"}}, "only with a synthetic test token"),
            # live mode (Cloudflare's API base): fixture inputs and synthetic tokens are refused
            ({"args": ["--dist", "x"]}, "test-mode inputs"),
            ({"args": []}, "a synthetic test token cannot be used against Cloudflare"),
        ]
        for kwargs, needle in refusals:
            with self.subTest(needle=needle):
                run = self.deploy(**kwargs)
                self.assertEqual(run.returncode, 1, run.stderr)
                self.assertIn(needle, run.stderr)
        self.assertEqual(FakeCloudflare.requests, [])

    def test_a_failure_stops_without_retry_and_leaks_nothing(self):
        FakeCloudflare.fail = "script"
        run = self.deploy()
        self.assertEqual(run.returncode, 2)
        # status and numeric codes only: the fake's error message, which echoes the token, is not reflected
        self.assertIn("FAILED at script and assets: HTTP 500, not successful (Cloudflare error codes 10000)", run.stderr)
        self.assertNotIn("failed; token", run.stderr)
        self.assertIn("Nothing was retried", run.stderr)
        self.assertEqual(sum(1 for m, p, *_ in FakeCloudflare.requests if m == "PUT"), 1)  # not retried

    def test_redirects_are_never_followed(self):
        class Second(http.server.BaseHTTPRequestHandler):
            seen = []
            def log_message(self, *a): pass
            def handle_one_request(self):
                Second.seen.append(self.client_address)
                super().handle_one_request()
            def do_POST(self):
                self.send_response(200); self.end_headers()
            do_PUT = do_GET = do_POST
        second, second_origin = serve(Second)
        try:
            for code in (301, 302, 303, 307, 308):
                with self.subTest(code=code):
                    FakeCloudflare.requests, Second.seen = [], []
                    FakeCloudflare.redirect_to = (code, second_origin)
                    run = self.deploy()
                    self.assertEqual(run.returncode, 2, run.stderr)
                    self.assertIn(f"FAILED at upload manifest: HTTP {code} redirect refused (not followed)", run.stderr)
                    self.assertEqual(Second.seen, [])                     # the second listener saw nothing
                    self.assertEqual(len(FakeCloudflare.requests), 1)     # one request, no retry
                    self.assertNotIn(second_origin.split(":")[-1], run.stderr)  # no destination in the output
        finally:
            second.shutdown()

    def test_a_bucket_outside_the_reviewed_build_is_refused(self):
        FakeCloudflare.extra_bucket_hash = "f" * 32
        run = self.deploy()
        self.assertEqual(run.returncode, 2)
        self.assertIn("not in the reviewed build", run.stderr)
        self.assertEqual(len(FakeCloudflare.requests), 1)


class PostDeployCheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        dist = self.tmp / "dist"
        for rel, data in SITE.items():
            (dist / rel).parent.mkdir(parents=True, exist_ok=True)
            (dist / rel).write_bytes(data)
        self.manifest = self.tmp / "dist-manifest.json"
        self.manifest.write_text(json.dumps({rel: hashlib.sha256(d).hexdigest() for rel, d in SITE.items()}))
        FakeSite.dist, FakeSite.tamper, FakeSite.seen, FakeSite.delay = dist, None, {}, 0.0
        self.server, self.origin = serve(FakeSite)

    def tearDown(self):
        self.server.shutdown()

    def check(self, origin=None, bound="1"):
        return subprocess.run([sys.executable, "-I", str(CHECK), "--stale-bound", bound, origin or self.origin,
                               str(self.manifest), str(FakeSite.dist)], capture_output=True, text=True, timeout=120)

    def test_clean_site_passes_and_reports_headers(self):
        run = self.check()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("5 path(s) serve the reviewed bytes exactly", run.stdout)
        self.assertIn("content-type: text/html", run.stdout)

    def test_a_release_installer_must_also_come_without_its_extension(self):
        data, manifest = b"#!/bin/sh\n", json.loads(self.manifest.read_text())
        (FakeSite.dist / "install-v1.2.3.txt").write_bytes(data)
        self.manifest.write_text(json.dumps({**manifest, "install-v1.2.3.txt": hashlib.sha256(data).hexdigest()}))
        run = self.check(bound="0")                                     # only the file itself is served
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn("/install-v1.2.3: HTTP 404, expected 200", run.stderr)
        self.assertNotIn("/install-v1.2.3.txt:", run.stderr)
        (FakeSite.dist / "install-v1.2.3").write_bytes(data)            # what the Worker answers with
        run = self.check()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("7 path(s) serve the reviewed bytes exactly", run.stdout)

    def test_each_host_change_fails(self):
        for tamper, needle in (("beacon", "/: bytes differ from the reviewed build (Cloudflare Web Analytics beacon)"),
                               ("cookie", "/docs/: sets a cookie (__cf_bm)"),
                               ("missing", "/_astro/app.js: HTTP 404, expected 200"),
                               ("no-csp", "/: Content-Security-Policy is absent, not the reviewed value"),
                               ("weak-csp", "/docs/: Content-Security-Policy is default-src *, not the reviewed value")):
            with self.subTest(tamper=tamper):
                FakeSite.tamper = tamper
                run = self.check()
                self.assertEqual(run.returncode, 1, run.stdout)
                self.assertIn(needle, run.stderr)

    def test_invalid_manifest_fails_before_any_request(self):
        good = json.loads(self.manifest.read_text())
        bad = {"empty": {}, "no 404": {k: v for k, v in good.items() if k != "404.html"},
               "no index": {k: v for k, v in good.items() if k != "index.html"},
               "bad digest": {**good, "index.html": "abc"}, "absolute path": {**good, "/x.html": "0" * 64},
               "dot-dot": {**good, "../x.html": "0" * 64}, "not an object": []}
        for name, manifest in bad.items():
            with self.subTest(name=name):
                self.manifest.write_text(json.dumps(manifest))
                run = self.check("http://127.0.0.1:1")  # nothing listens: any request would fail as unreachable
                self.assertEqual(run.returncode, 2, run.stdout)
                self.assertIn("invalid reviewed manifest", run.stderr)
                self.assertNotIn("serve the reviewed bytes", run.stdout)

    def test_the_404_check_is_required(self):
        FakeSite.tamper = "no404"
        run = self.check()
        self.assertEqual(run.returncode, 1)
        self.assertIn(f"/aip-postdeploy-check-missing-path/: HTTP 200, expected 404", run.stderr)

    def test_a_path_that_becomes_right_within_the_bound_passes_and_is_reported(self):
        FakeSite.tamper, FakeSite.fresh_at = "stale", time.monotonic() + 2
        started = time.monotonic()
        run = self.check(bound="12")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("2 path(s) not yet the reviewed state at first; retried every 2 s, bound 12 s from the end of the first pass", run.stdout)
        self.assertRegex(run.stdout, r"/_astro/app\.js right after [0-9.]+ s")
        self.assertRegex(run.stdout, r"/docs/ right after [0-9.]+ s")
        self.assertLess(time.monotonic() - started, 12)

    def test_a_path_still_stale_at_the_bound_fails(self):
        FakeSite.tamper, FakeSite.fresh_at = "stale", time.monotonic() + 3600
        started = time.monotonic()
        run = self.check(bound="3")
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertRegex(run.stderr, r"/_astro/app\.js: HTTP 404, expected 200 \(still, after waiting [23]\.\d s of a 3 s bound\)")
        self.assertRegex(run.stderr, r"/docs/: bytes differ from the reviewed build \(still, after waiting [23]\.\d s of a 3 s bound\)")
        self.assertIn("/_astro/app.js still not right", run.stdout)
        self.assertLess(time.monotonic() - started, 3 + 10)

    def test_what_a_response_shows_about_the_host_is_kept_after_a_clean_retry(self):
        FakeSite.tamper = "dirty-then-clean"
        run = self.check(bound="5")
        self.assertEqual(run.returncode, 1, run.stdout)
        for needle in ("/: sets a cookie (__cf_bm) (on the first request)",
                       "/: the host injected Cloudflare Web Analytics beacon (on the first request)",
                       "/: Content-Security-Policy is absent, not the reviewed value (on the first request)"):
            self.assertIn(needle, run.stderr)
        self.assertRegex(run.stdout, r"/ right after [0-9.]+ s")  # the bytes did settle; the findings stay

    def test_a_host_finding_on_one_path_and_harmless_staleness_on_another(self):
        FakeSite.tamper = "dirty-and-stale"
        run = self.check(bound="5")
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn("/: sets a cookie (__cf_bm) (on the first request)", run.stderr)
        self.assertNotIn("/_astro/app.js", run.stderr)  # its old 404 alone is staleness, and it settled
        self.assertRegex(run.stdout, r"/_astro/app\.js right after [0-9.]+ s")

    def test_a_retry_that_ends_after_the_bound_is_not_accepted(self):
        FakeSite.tamper, FakeSite.delay = "slow-late", 1.5
        started = time.monotonic()
        run = self.check(bound="1")
        took = time.monotonic() - started
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertRegex(run.stderr, r"/: bytes differ from the reviewed build \(still, after waiting (0\.\d|1\.[0-2]) s of a 1 s bound\)")
        self.assertIn("/ still not right", run.stdout)
        self.assertLess(took, 5)

    def test_several_slow_paths_stop_at_the_bound(self):
        FakeSite.tamper, FakeSite.delay = "slow-many", 0.8
        run = self.check(bound="1")
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertRegex(run.stdout, r"bound 1 s from the end of the first pass, (0\.\d|1\.[0-2]) s waited")
        self.assertIn("/docs/ still not right", run.stdout)

    def test_a_retry_that_keeps_trickling_is_cut_off_at_the_bound(self):
        for tamper in ("trickle-body", "trickle-headers"):
            with self.subTest(tamper=tamper):
                FakeSite.tamper, FakeSite.seen = tamper, {}
                started = time.monotonic()
                run = self.check(bound="1")
                took = time.monotonic() - started
                self.assertEqual(run.returncode, 1, run.stdout)
                self.assertRegex(run.stdout, r"bound 1 s from the end of the first pass, (0\.\d|1\.[01]) s waited")
                self.assertIn("/ still not right", run.stdout)
                self.assertLess(took, 2.5)  # the first pass, then at most the 1 s bound and the report

    def test_slow_paths_that_arrive_within_the_bound_pass(self):
        FakeSite.tamper, FakeSite.delay = "slow-many", 0.3
        run = self.check(bound="6")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertRegex(run.stdout, r"/ right after [0-9.]+ s")
        self.assertRegex(run.stdout, r"/docs/ right after [0-9.]+ s")

    def test_a_clean_site_is_not_retried(self):
        run = self.check(bound="600")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("every path was the reviewed state at the first request", run.stdout)

    def test_the_bound_is_limited(self):
        for bad in ("601", "-1", "x"):
            with self.subTest(bound=bad):
                run = self.check(bound=bad)
                self.assertEqual(run.returncode, 2)
                self.assertIn("--stale-bound must be 0 to 600 seconds", run.stderr)

    def test_only_the_live_site_or_loopback(self):
        run = self.check("https://example.com")
        self.assertEqual(run.returncode, 2)


if __name__ == "__main__":
    unittest.main()
