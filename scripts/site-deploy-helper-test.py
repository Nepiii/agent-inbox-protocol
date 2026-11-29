#!/usr/bin/env python3
"""Tests for deploy/aip-site-deploy against local fakes: GitHub (compare API and raw files) and
the Cloudflare API from site-deploy-test.py, all on 127.0.0.1, with synthetic credentials.
Run inside the loopback-only boundary in CI:
    scripts/loopback-only.sh python3 -I scripts/site-deploy-helper-test.py
"""
import contextlib
import hashlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS.parent


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


helper = load("aip_site_deploy", REPO_ROOT / "deploy" / "aip-site-deploy")
fakes = load("site_deploy_test", SCRIPTS / "site-deploy-test.py")
FakeCloudflare, TOKEN, ACCOUNT, SITE = fakes.FakeCloudflare, fakes.TOKEN, fakes.ACCOUNT, fakes.SITE
COMMIT = "a" * 40
MANIFEST = json.dumps({rel: hashlib.sha256(d).hexdigest() for rel, d in SITE.items()}).encode()


class FakeGitHub(http.server.BaseHTTPRequestHandler):
    status, manifest, redirect, requests = "ahead", MANIFEST, False, []

    def log_message(self, *args):
        pass

    def do_GET(self):
        FakeGitHub.requests.append(self.path)
        if FakeGitHub.redirect:
            self.send_response(302)
            self.send_header("Location", "http://127.0.0.1:9/elsewhere")
            self.end_headers()
            return
        if self.path == f"/repos/Nepiii/agent-inbox-protocol/compare/{COMMIT}...main":
            body = json.dumps({"status": FakeGitHub.status, "base_commit": {"sha": COMMIT}}).encode()
        elif self.path == f"/Nepiii/agent-inbox-protocol/{COMMIT}/site/dist-manifest.json" and FakeGitHub.manifest is not None:
            body = FakeGitHub.manifest
        else:
            self.send_response(404)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def tar_of(files, extra=None):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as archive:
        for rel, data in files.items():
            info = tarfile.TarInfo("./" + rel)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        for info, data in extra or []:
            archive.addfile(info, io.BytesIO(data) if data is not None else None)
    return buf.getvalue()


class HelperTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.lib = self.tmp / "lib"
        (self.lib / "scripts").mkdir(parents=True)
        for name in ("site-deploy.py", "site-worker.mjs"):
            shutil.copy(SCRIPTS / name, self.lib / "scripts" / name)
        self.credentials = self.tmp / "cloudflare"
        self.credentials.write_text(f"CLOUDFLARE_API_TOKEN={TOKEN}\nCLOUDFLARE_ACCOUNT_ID={ACCOUNT}\n")
        FakeGitHub.status, FakeGitHub.manifest, FakeGitHub.redirect, FakeGitHub.requests = "ahead", MANIFEST, False, []
        FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.fail = [], set(), None
        FakeCloudflare.extra_bucket_hash = FakeCloudflare.redirect_to = None
        self.gh, gh_origin = fakes.serve(FakeGitHub)
        self.cf, cf_origin = fakes.serve(FakeCloudflare)
        self.kw = {"lib": self.lib, "credentials": self.credentials, "github_api": gh_origin,
                   "github_raw": gh_origin, "cloudflare_api": cf_origin + "/client/v4"}

    def tearDown(self):
        self.gh.shutdown()
        self.cf.shutdown()

    def run_helper(self, stdin, **overrides):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                helper.run(io.BytesIO(stdin), **{**self.kw, **overrides})
                code = 0
            except helper.Refused as exc:
                code, message = 1, str(exc)
                print(message, file=sys.stderr)
        text = out.getvalue() + err.getvalue()
        for secret in (TOKEN, ACCOUNT, fakes.UPLOAD_JWT, fakes.COMPLETION_JWT):
            self.assertNotIn(secret, text)
        return code, text

    def test_deploys_a_build_matching_the_manifest_on_main(self):
        code, text = self.run_helper(COMMIT.encode() + b"\n" + tar_of(SITE))
        self.assertEqual(code, 0, text)
        self.assertIn(f"commit {COMMIT} is on main", text)
        self.assertIn("5 file(s) match it", text)
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST", "POST", "POST", "POST", "PUT", "PUT"])
        self.assertEqual(FakeGitHub.requests, [f"/repos/Nepiii/agent-inbox-protocol/compare/{COMMIT}...main",
                                               f"/Nepiii/agent-inbox-protocol/{COMMIT}/site/dist-manifest.json"])

    def refused(self, stdin, needle, **overrides):
        code, text = self.run_helper(stdin, **overrides)
        self.assertEqual(code, 1, text)
        self.assertIn(needle, text)
        self.assertEqual(FakeCloudflare.requests, [])  # Cloudflare never contacted

    def test_commit_line_must_be_exactly_40_hex(self):
        for line in (b"a" * 39, b"A" * 40, b"a" * 41, b"a" * 40 + b" x", b"main", b"", b"a" * 40):  # last: no newline
            with self.subTest(line=line[:12]):
                body = line + (b"\n" if line != b"a" * 40 else b"") + (tar_of(SITE) if line != b"a" * 40 else b"")
                self.refused(body, "40-hex commit SHA")
                self.assertEqual(FakeGitHub.requests, [])
                FakeGitHub.requests = []

    def test_commit_not_on_main(self):
        for status in ("behind", "diverged"):
            FakeGitHub.status = status
            self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "is not in the history of main")

    def test_manifest_must_be_fetched_and_valid(self):
        FakeGitHub.manifest = None
        self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "GitHub answered HTTP 404")
        FakeGitHub.manifest = b"{}"
        self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "is not valid")
        FakeGitHub.manifest, FakeGitHub.redirect = MANIFEST, True
        self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "redirect (HTTP 302); not followed")

    def test_manifest_over_unverified_tls_is_refused(self):
        if not shutil.which("openssl"):
            self.skipTest("openssl not available to make a self-signed certificate")
        cert, key = self.tmp / "cert.pem", self.tmp / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
                        "-days", "1", "-keyout", str(key), "-out", str(cert)], check=True, capture_output=True)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeGitHub)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        origin = f"https://127.0.0.1:{server.server_address[1]}"
        try:
            self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "GitHub could not be reached",
                         github_api=origin, github_raw=origin)
            self.assertEqual(FakeGitHub.requests, [])  # the handshake failed before any request
        finally:
            server.shutdown()

    def test_tar_must_be_exactly_the_reviewed_files(self):
        link = tarfile.TarInfo("./evil.html"); link.type = tarfile.SYMTYPE; link.linkname = "/etc/passwd"
        dup = tarfile.TarInfo("./index.html"); dup.size = len(SITE["index.html"])
        dotdot = tarfile.TarInfo("../index.html"); dotdot.size = 1
        cases = {
            "extra file": (tar_of({**SITE, "extra.js": b"x"}), "not in the reviewed manifest"),
            "missing file": (tar_of({k: v for k, v in SITE.items() if k != "favicon.svg"}), "missing 1 file(s)"),
            "changed bytes": (tar_of({**SITE, "index.html": b"changed"}), "differs"),
            "symlink": (tar_of(SITE, [(link, None)]), "other than regular files"),
            "duplicate": (tar_of(SITE, [(dup, SITE["index.html"])]), "or one twice"),
            "path escape": (tar_of(SITE, [(dotdot, b"x")]), "not in the reviewed manifest"),
            "not a tar": (b"not a tar at all" * 100, "not a readable tar"),
        }
        for name, (tar, needle) in cases.items():
            with self.subTest(name=name):
                self.refused(COMMIT.encode() + b"\n" + tar, needle)
        self.assertFalse((Path("/etc") / "passwd").is_symlink())

    def test_missing_credentials_refused_before_cloudflare(self):
        self.credentials.unlink()
        self.refused(COMMIT.encode() + b"\n" + tar_of(SITE), "credentials file is unavailable")

    def test_command_line_takes_no_arguments(self):
        run = subprocess.run([sys.executable, "-I", str(REPO_ROOT / "deploy" / "aip-site-deploy"), COMMIT],
                             capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 1)
        self.assertIn("takes no arguments", run.stderr)


if __name__ == "__main__":
    unittest.main()
