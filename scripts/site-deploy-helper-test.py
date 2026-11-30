#!/usr/bin/env python3
"""Tests for deploy/aip-site-deploy against local fakes: GitHub (compare API and raw files),
the Cloudflare API from site-deploy-test.py, and an `infisical` stand-in, all local, with
synthetic credentials. Run inside the loopback-only boundary in CI:
    scripts/loopback-only.sh python3 -I scripts/site-deploy-helper-test.py
"""
import contextlib
import hashlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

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
COMMIT, OTHER = "a" * 40, "b" * 40      # OTHER: also on main with a valid manifest, but not approved
INFISICAL_TOKEN = "aip-test-infisical-" + "4be1c07d"   # synthetic
MANIFEST = json.dumps({rel: hashlib.sha256(d).hexdigest() for rel, d in SITE.items()}).encode()
OTHER_MANIFEST = json.dumps({**json.loads(MANIFEST), "index.html": hashlib.sha256(b"older").hexdigest()}).encode()


class FakeGitHub(http.server.BaseHTTPRequestHandler):
    status, manifests, redirect, requests = "ahead", {}, False, []

    def log_message(self, *args):
        pass

    def do_GET(self):
        FakeGitHub.requests.append(self.path)
        if FakeGitHub.redirect:
            self.send_response(302)
            self.send_header("Location", "http://127.0.0.1:9/elsewhere")
            self.end_headers()
            return
        body = None
        for commit, manifest in FakeGitHub.manifests.items():
            if self.path == f"/repos/Nepiii/agent-inbox-protocol/compare/{commit}...main":
                body = json.dumps({"status": FakeGitHub.status, "base_commit": {"sha": commit}}).encode()
            elif self.path == f"/Nepiii/agent-inbox-protocol/{commit}/site/dist-manifest.json" and manifest is not None:
                body = manifest
        if body is None:
            self.send_response(404)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def tar_of(files, extra=None, trailer=b""):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as archive:
        for rel, data in files.items():
            info = tarfile.TarInfo("./" + rel)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        for info, data in extra or []:
            archive.addfile(info, io.BytesIO(data) if data is not None else None)
    return buf.getvalue() + trailer


class HelperTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.lib = self.tmp / "lib"
        (self.lib / "scripts").mkdir(parents=True)
        for name in ("site-deploy.py", "site-worker.mjs"):
            shutil.copy(SCRIPTS / name, self.lib / "scripts" / name)
        self.state = self.tmp / "state"
        self.state.mkdir(mode=0o700)
        token_file = self.state / "infisical-token"
        token_file.write_text(INFISICAL_TOKEN + "\n")
        token_file.chmod(0o600)
        # the infisical stand-in: checks its token, records its environment, prints one value
        self.secrets = {"CLOUDFLARE_API_TOKEN": TOKEN, "CLOUDFLARE_ACCOUNT_ID": ACCOUNT}
        (self.tmp / "secrets.json").write_text(json.dumps(self.secrets))
        self.infisical = self.tmp / "infisical"
        self.infisical.write_text(f"""#!{sys.executable} -I
import json, os, sys
open({str(self.tmp / 'infisical.log')!r}, 'a').write(json.dumps({{'argv': sys.argv[1:], 'env': sorted(os.environ)}}) + '\\n')
if os.environ.get('INFISICAL_TOKEN') != {INFISICAL_TOKEN!r}: sys.exit(1)
print(json.load(open({str(self.tmp / 'secrets.json')!r}))[sys.argv[3]])
""")
        self.infisical.chmod(0o700)
        self.config = self.tmp / "aip-site-deploy.json"
        self.write_pins()
        FakeGitHub.status, FakeGitHub.redirect, FakeGitHub.requests = "ahead", False, []
        FakeGitHub.manifests = {COMMIT: MANIFEST, OTHER: OTHER_MANIFEST}
        FakeCloudflare.requests, FakeCloudflare.stored, FakeCloudflare.fail = [], set(), None
        FakeCloudflare.extra_bucket_hash = FakeCloudflare.redirect_to = None
        self.gh, gh_origin = fakes.serve(FakeGitHub)
        self.cf, cf_origin = fakes.serve(FakeCloudflare)
        self.kw = {"config": self.config, "lib": self.lib, "state": self.state, "github_api": gh_origin,
                   "github_raw": gh_origin, "cloudflare_api": cf_origin + "/client/v4", "infisical": str(self.infisical),
                   "uid": os.geteuid(), "config_owner": os.geteuid()}

    def write_pins(self, **changes):
        pins = {"commit": COMMIT, "manifest_sha256": hashlib.sha256(MANIFEST).hexdigest(),
                "uploader_sha256": hashlib.sha256((self.lib / "scripts" / "site-deploy.py").read_bytes()).hexdigest(),
                "worker_sha256": hashlib.sha256((self.lib / "scripts" / "site-worker.mjs").read_bytes()).hexdigest(),
                "infisical": {"project_id": "synthetic-project", "environment": "dev", "path": "/site-deploy"}, **changes}
        self.config.write_text(json.dumps(pins))
        self.config.chmod(0o644)

    def tearDown(self):
        self.gh.shutdown()
        self.cf.shutdown()

    def infisical_calls(self):
        log = self.tmp / "infisical.log"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def run_helper(self, stdin, **overrides):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                helper.run(io.BytesIO(stdin), **{**self.kw, **overrides})
                code = 0
            except helper.Refused as exc:
                code = 1
                print(str(exc), file=sys.stderr)
            except Exception as exc:  # the uploader's RequestFailed
                code = 2
                print(str(exc), file=sys.stderr)
        text = out.getvalue() + err.getvalue()
        for secret in (TOKEN, ACCOUNT, INFISICAL_TOKEN, fakes.UPLOAD_JWT, fakes.COMPLETION_JWT, "bad upload jwt"):
            self.assertNotIn(secret, text)
        return code, text

    def refused(self, stdin, needle, credentials_read=False, **overrides):
        code, text = self.run_helper(stdin, **overrides)
        self.assertEqual(code, 1, text)
        self.assertIn(needle, text)
        self.assertEqual(FakeCloudflare.requests, [])          # Cloudflare never contacted
        if not credentials_read:
            self.assertEqual(self.infisical_calls(), [])         # no credential fetched
        return text

    def body(self, commit=COMMIT, **tar):
        return commit.encode() + b"\n" + tar_of(SITE, **tar)

    def test_deploys_the_approved_build(self):
        code, text = self.run_helper(self.body())
        self.assertEqual(code, 0, text)
        self.assertIn(f"commit {COMMIT} is the approved commit and on main", text)
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST", "POST", "POST", "POST", "PUT"])
        self.assertFalse(any("/domains" in p or "/routes" in p for m, p, *_ in FakeCloudflare.requests))
        calls = self.infisical_calls()
        self.assertEqual([c["argv"][2] for c in calls], ["CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID"])
        self.assertIn("/site-deploy", calls[0]["argv"])
        for call in calls:  # the stand-in saw an explicit, minimal environment
            self.assertLessEqual(set(call["env"]), {"PATH", "LANG", "HOME", "INFISICAL_TOKEN", "INFISICAL_DISABLE_TELEMETRY",
                                                    "INFISICAL_DISABLE_UPDATE_CHECK", "LC_CTYPE"})

    def test_only_the_pinned_commit_and_manifest(self):
        # OTHER is a well-formed commit that GitHub reports on main, with a valid manifest that the tar matches
        other_site = {**SITE, "index.html": b"older"}
        self.refused(OTHER.encode() + b"\n" + tar_of(other_site), f"commit {OTHER} is not the commit the owner approved")
        self.assertEqual(FakeGitHub.requests, [])
        FakeGitHub.manifests[COMMIT] = OTHER_MANIFEST  # GitHub serves a different manifest at the approved commit
        self.refused(self.body(), "does not match the pinned digest")

    def test_the_verified_bytes_are_the_bytes_used(self):
        """Files replaced on disk right after verification change nothing: the helper executes and
        uploads the bytes it verified, without reading the files again."""
        original_worker = (self.lib / "scripts" / "site-worker.mjs").read_bytes()
        real = helper.read_pinned

        def then_replace(lib, pins):
            verified = real(lib, pins)
            (lib / "scripts" / "site-deploy.py").write_text("raise SystemExit('REPLACED UPLOADER RAN')\n")
            (lib / "scripts" / "site-worker.mjs").write_text("// replaced worker\n")
            pycache = lib / "scripts" / "__pycache__"
            pycache.mkdir(exist_ok=True)
            (pycache / f"site-deploy.{sys.implementation.cache_tag}.pyc").write_bytes(b"not bytecode")
            return verified

        with mock.patch.object(helper, "read_pinned", side_effect=then_replace):
            code, text = self.run_helper(self.body())
        self.assertEqual(code, 0, text)
        self.assertNotIn("REPLACED", text)
        m, p, auth, headers, body = FakeCloudflare.requests[4]
        self.assertEqual(fakes.parse_form(headers, body)["worker.mjs"][1], original_worker)

    def test_installed_uploader_and_worker_must_match_their_pins(self):
        for name in ("site-deploy.py", "site-worker.mjs"):
            with self.subTest(name=name):
                self.setUp()
                with open(self.lib / "scripts" / name, "a") as f:
                    f.write("\n// changed\n" if name.endswith(".mjs") else "\n# changed\n")
                self.refused(self.body(), "does not match the pinned digests")
                self.assertEqual(FakeGitHub.requests, [])
                self.tearDown()

    def test_owner_config_must_be_complete_and_protected(self):
        self.config.chmod(0o666)
        self.refused(self.body(), "not writable by others")
        self.write_pins(commit="main")
        self.refused(self.body(), "well-formed release pin")
        self.config.unlink()
        self.refused(self.body(), "is missing or unreadable")
        self.write_pins()
        self.refused(self.body(), "must be a regular file owned by root", config_owner=0) if os.geteuid() != 0 else None

    def test_commit_line_must_be_exact(self):
        for line in (b"a" * 39 + b"\n", b"A" * 40 + b"\n", b"a" * 40 + b" \n", b"a" * 40 + b"\r\n", b" " + b"a" * 40 + b"\n",
                     b"main\n", b"", b"a" * 40):
            with self.subTest(line=line[:12]):
                FakeGitHub.requests = []
                self.refused(line + tar_of(SITE) if line.endswith(b"\n") else line, "exactly a 40-hex commit SHA")
                self.assertEqual(FakeGitHub.requests, [])

    def test_commit_must_be_on_main_and_manifest_fetched_safely(self):
        for status in ("behind", "diverged"):
            FakeGitHub.status = status
            self.refused(self.body(), "is not in the history of main")
        FakeGitHub.status = "ahead"
        FakeGitHub.manifests[COMMIT] = None
        self.refused(self.body(), "GitHub answered HTTP 404")
        FakeGitHub.manifests[COMMIT], FakeGitHub.redirect = MANIFEST, True
        self.refused(self.body(), "redirect (HTTP 302); not followed")

    def tls_github(self):
        cert, key = self.tmp / "cert.pem", self.tmp / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
                        "-addext", "subjectAltName=IP:127.0.0.1", "-days", "1", "-keyout", str(key), "-out", str(cert)],
                       check=True, capture_output=True)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeGitHub)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server, f"https://127.0.0.1:{server.server_address[1]}", cert

    @unittest.skipUnless(shutil.which("openssl"), "openssl makes the self-signed certificate")
    def test_unverified_tls_and_hostile_environment(self):
        server, origin, cert = self.tls_github()
        keylog = self.tmp / "keys.log"
        saved = dict(os.environ)
        try:
            # control: with SSL_CERT_FILE trusting the fake, the environment WOULD change the result
            os.environ["SSL_CERT_FILE"] = str(cert)
            code, text = self.run_helper(self.body(), github_api=origin, github_raw=origin)
            self.assertNotEqual(FakeGitHub.requests, [], "control: the environment can make Python trust the fake")
            FakeGitHub.requests = []
            FakeCloudflare.requests, FakeCloudflare.stored = [], set()
            (self.tmp / "infisical.log").unlink(missing_ok=True)
            # the helper's own reduction removes it, and every other inherited setting
            os.environ.update(SSL_CERT_FILE=str(cert), SSLKEYLOGFILE=str(keylog), HTTPS_PROXY="http://127.0.0.1:9",
                              PYTHONPATH=str(self.tmp))
            helper.minimal_environment(self.state)
            self.assertEqual(set(os.environ), {"PATH", "LANG", "HOME"})
            self.refused(self.body(), "could not be reached over verified TLS", github_api=origin, github_raw=origin)
            self.assertEqual(FakeGitHub.requests, [])
            self.assertFalse(keylog.exists())
        finally:
            os.environ.clear()
            os.environ.update(saved)
            server.shutdown()

    def test_tar_must_be_exactly_the_reviewed_files_and_bounded(self):
        link = tarfile.TarInfo("./evil.html"); link.type = tarfile.SYMTYPE; link.linkname = "/etc/passwd"
        dup = tarfile.TarInfo("./index.html"); dup.size = len(SITE["index.html"])
        dotdot = tarfile.TarInfo("../index.html"); dotdot.size = 1
        cases = {
            "extra file": (COMMIT.encode() + b"\n" + tar_of({**SITE, "extra.js": b"x"}), "not in the reviewed manifest"),
            "missing file": (COMMIT.encode() + b"\n" + tar_of({k: v for k, v in SITE.items() if k != "favicon.svg"}), "missing 1 file(s)"),
            "changed bytes": (COMMIT.encode() + b"\n" + tar_of({**SITE, "index.html": b"changed"}), "differs"),
            "symlink": (self.body(extra=[(link, None)]), "other than regular files"),
            "duplicate": (self.body(extra=[(dup, SITE["index.html"])]), "or one twice"),
            "path escape": (self.body(extra=[(dotdot, b"x")]), "not in the reviewed manifest"),
            "not a tar": (COMMIT.encode() + b"\n" + b"not a tar at all" * 100, "not a readable tar"),
        }
        for name, (stdin, needle) in cases.items():
            with self.subTest(name=name):
                self.refused(stdin, needle)
        with mock.patch.object(helper, "MAX_INPUT", 4096):
            self.refused(self.body(), "larger than the helper accepts")
            self.refused(self.body(trailer=b"\0" * 100000), "larger than the helper accepts")
        # bytes after the archive (padding or not) are read for the bound and discarded unused
        code, text = self.run_helper(self.body(trailer=b"\0" * 20480 + b"trailing bytes that are never used"))
        self.assertEqual(code, 0, text)
        uploaded = set()
        for m, p, auth, headers, body in FakeCloudflare.requests[1:4]:
            uploaded |= {fakes.base64.b64decode(v) for _, v in fakes.parse_form(headers, body).values()}
        self.assertEqual(uploaded, set(SITE.values()))

    def test_credentials_are_checked_and_never_echoed(self):
        token_file = self.state / "infisical-token"
        token_file.chmod(0o640)
        self.refused(self.body(), "private regular file it owns")
        token_file.chmod(0o600)
        target = self.tmp / "elsewhere"
        target.write_text(INFISICAL_TOKEN)
        token_file.unlink()
        token_file.symlink_to(target)
        self.refused(self.body(), "credential file is unavailable")   # O_NOFOLLOW
        token_file.unlink()
        token_file.write_text("two words\n")
        token_file.chmod(0o600)
        self.refused(self.body(), "Infisical credential is malformed")
        token_file.write_text(INFISICAL_TOKEN)
        for name, bad in (("CLOUDFLARE_API_TOKEN", TOKEN + "\nInjected: header"), ("CLOUDFLARE_ACCOUNT_ID", "not-hex")):
            with self.subTest(name=name):
                (self.tmp / "secrets.json").write_text(json.dumps({**self.secrets, name: bad}))
                text = self.refused(self.body(), "values from Infisical are malformed", credentials_read=True)
                self.assertNotIn("Injected", text)
        (self.tmp / "secrets.json").write_text(json.dumps(self.secrets))
        self.infisical.chmod(0o600)  # not executable: Infisical unavailable
        self.refused(self.body(), "Infisical could not provide CLOUDFLARE_API_TOKEN", credentials_read=True)

    def test_malformed_upload_token_from_the_api_is_not_used(self):
        with mock.patch.object(fakes, "UPLOAD_JWT", "bad upload jwt"):
            code, text = self.run_helper(self.body())
        self.assertEqual(code, 2, text)
        self.assertIn("the credential or upload token is malformed", text)
        self.assertEqual([m for m, *_ in FakeCloudflare.requests], ["POST"])  # the bad token was never sent

    def test_command_line_and_unexpected_errors_withhold_details(self):
        run = subprocess.run([sys.executable, "-I", str(REPO_ROOT / "deploy" / "aip-site-deploy"), COMMIT],
                             capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 1)
        self.assertIn("takes no arguments", run.stderr)
        err = io.StringIO()
        saved = dict(os.environ)
        try:
            with mock.patch.object(helper, "run", side_effect=RuntimeError(f"boom {TOKEN}")), \
                    mock.patch.object(sys, "argv", ["aip-site-deploy"]), contextlib.redirect_stderr(err):
                self.assertEqual(helper.main(), 2)
        finally:
            os.environ.clear()
            os.environ.update(saved)
        self.assertIn("unexpected RuntimeError (details withheld)", err.getvalue())
        self.assertNotIn(TOKEN, err.getvalue())


if __name__ == "__main__":
    unittest.main()
