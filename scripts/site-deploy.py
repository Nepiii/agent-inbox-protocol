#!/usr/bin/env python3
"""Deploy the reviewed website build to Cloudflare as a Worker with static assets.

In production it runs only inside the root-installed helper deploy/aip-site-deploy, which
imports this file's verified bytes and calls deploy(); its command line is for tests and a
manual run. CI never runs it against Cloudflare (scripts/site-deploy-test.py exercises it
against a local fake). Python standard library only, and only the documented direct-upload
flow:
  https://developers.cloudflare.com/workers/static-assets/direct-upload/

  1. Refuse unless site/dist matches the reviewed site/dist-manifest.json byte for byte.
  2. Upload manifest:  POST /accounts/{account_id}/workers/scripts/{script_name}/assets-upload-session
     https://developers.cloudflare.com/api/resources/workers/subresources/scripts/subresources/assets/subresources/upload/methods/create/
  3. File upload:      POST /accounts/{account_id}/workers/assets/upload?base64=true  (bearer: upload JWT)
     https://developers.cloudflare.com/api/resources/workers/subresources/assets/subresources/upload/methods/create/
  4. Script + assets:  PUT  /accounts/{account_id}/workers/scripts/{script_name}  (multipart, metadata part)
     https://developers.cloudflare.com/api/resources/workers/subresources/scripts/methods/update/
The Worker must already exist, and the script never touches domains or routes. The token
needs only the Workers Editor role on that one Worker:
  https://developers.cloudflare.com/workers/authorization/workers/
The project owner creates the Worker and attaches the custom domain in the dashboard
(Custom Domains do not support per-Worker roles), the first time only after this
script's first update has succeeded.

Credentials come only from the environment, injected from Infisical for this one command:
CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID. The environment may hold nothing else
except a few ordinary, non-secret variables (ALLOWED_ENV). Neither credential is accepted
as an argument, and neither, nor any upload token, is printed: a failed step reports its
HTTP status and Cloudflare's numeric error codes only. Requests go only to the fixed API
origin: TLS is verified, proxy settings in the environment are ignored, and any redirect
fails the step without being followed, so a credential is never sent anywhere else. Nothing
is retried: the first failure stops the deploy and names the step.

Step 4 is the only step that changes what the Worker serves; a failure before it leaves the
Worker as it was. Running the whole deploy again from the start is safe (the session skips
stored files; step 4 is a PUT).

Live mode (the default) uses the tracked site/dist-manifest.json and site/dist only, and
refuses unless this script, the Worker module and the manifest are unmodified in the git
checkout; it prints the commit and their SHA-256 so they can be compared with the approved
revision before anything is sent. Test mode (--api-base on 127.0.0.1, synthetic credentials
only) is the only mode that accepts other --dist/--manifest inputs.

Usage: CLOUDFLARE_API_TOKEN=… CLOUDFLARE_ACCOUNT_ID=… site-deploy.py
Exit 0 deployed, 1 refused before any request, 2 a request failed.
"""
import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import ssl
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
API_BASE = "https://api.cloudflare.com/client/v4"
SCRIPT_NAME = "agentinboxprotocol"
COMPATIBILITY_DATE = "2026-11-01"
WORKER_MODULE = "worker.mjs"
# Content-Type attached to each file when it is served (direct-upload docs, "Upload Static Assets").
CONTENT_TYPES = {
    "html": "text/html; charset=utf-8", "css": "text/css; charset=utf-8",
    "js": "text/javascript; charset=utf-8", "mjs": "text/javascript; charset=utf-8",
    "svg": "image/svg+xml", "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg", "webp": "image/webp",
    "xml": "application/xml; charset=utf-8", "txt": "text/plain; charset=utf-8", "json": "application/json",
    "ico": "image/x-icon", "woff2": "font/woff2",
}
ASSETS_CONFIG = {"html_handling": "auto-trailing-slash", "not_found_handling": "404-page"}
CREDENTIALS = ("CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID")
ALLOWED_ENV = {"PATH", "HOME", "LANG", "LC_ALL", "TERM", "USER", "LOGNAME", "TZ", "PWD", "OLDPWD", "SHLVL", "_"}
SYNTHETIC_TOKEN_PREFIX = "aip-test-token-"  # test mode accepts only tokens that start with this
TEST_API_RE = re.compile(r"http://127\.0\.0\.1:\d{1,5}/client/v4")
REVIEWED_PATHS = ("scripts/site-deploy.py", "scripts/site-worker.mjs", "site/dist-manifest.json")
PATH_RE = re.compile(r"[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*")
SHA256_RE = re.compile(r"[0-9a-f]{64}")
BEARER_RE = re.compile(r"[A-Za-z0-9._-]{8,8192}")  # API tokens and upload JWTs: one plain word


class Refused(Exception):
    """A condition failed before any request was made."""


class RequestFailed(Exception):
    """A Cloudflare request failed; the deploy stopped at that step. `step` names it; `status` is
    the HTTP status Cloudflare answered with, or None when no answer was read (the outcome of that
    request is then unknown). `rejected` is True only when the request was certainly not acted on
    because it was never sent."""

    def __init__(self, message, step=None, status=None, rejected=False):
        super().__init__(message)
        self.step, self.status, self.rejected = step, status, rejected


def check_manifest(reviewed):
    """A non-empty object of canonical relative paths to SHA-256 values, with the home and 404 pages."""
    if not isinstance(reviewed, dict) or not reviewed:
        raise Refused("reviewed manifest is empty or not an object")
    for rel, digest in reviewed.items():
        if not isinstance(rel, str) or not PATH_RE.fullmatch(rel) or any(p in (".", "..") for p in rel.split("/")):
            raise Refused("reviewed manifest has a path that is not a canonical relative path")
        if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            raise Refused(f"reviewed manifest: {rel} has no SHA-256 value")
    for required in ("index.html", "404.html"):
        if required not in reviewed:
            raise Refused(f"reviewed manifest has no {required}")


def reviewed_files(dist, manifest_path):
    """dist must equal the reviewed manifest: same file set, same SHA-256. Returns {rel: bytes}."""
    try:
        reviewed = json.loads(manifest_path.read_text())
    except (OSError, ValueError) as exc:
        raise Refused(f"reviewed manifest {manifest_path} is unreadable ({exc.__class__.__name__})") from None
    check_manifest(reviewed)
    built = {p.relative_to(dist).as_posix(): p for p in sorted(dist.rglob("*")) if p.is_file()}
    extra, missing = sorted(set(built) - set(reviewed)), sorted(set(reviewed) - set(built))
    if extra or missing:
        raise Refused(f"dist does not match the reviewed manifest: extra {extra[:5]}, missing {missing[:5]}")
    files = {}
    for rel, path in built.items():
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != reviewed[rel]:
            raise Refused(f"dist does not match the reviewed manifest: {rel} differs")
        ext = rel.rsplit(".", 1)[-1].lower() if "." in rel.rsplit("/", 1)[-1] else ""
        if ext not in CONTENT_TYPES:
            raise Refused(f"{rel}: no content type for extension {ext!r}")
        files[rel] = data
    return files


def asset_hash(data, rel):
    """The documented example's hash: SHA-256 of the base64 content plus the extension, 32 hex chars."""
    ext = rel.rsplit(".", 1)[-1] if "." in rel.rsplit("/", 1)[-1] else ""
    return hashlib.sha256((base64.b64encode(data).decode() + ext).encode()).hexdigest()[:32]


def multipart(parts):
    """parts: list of (name, filename or None, content type, bytes). Returns (content type, body)."""
    boundary = "aip-" + secrets.token_hex(16)
    body = bytearray()
    for name, filename, ctype, data in parts:
        disposition = f'form-data; name="{name}"' + (f'; filename="{filename}"' if filename else "")
        body += (f"--{boundary}\r\nContent-Disposition: {disposition}\r\nContent-Type: {ctype}\r\n\r\n").encode()
        body += data + b"\r\n"
    body += f"--{boundary}--\r\n".encode()
    return f"multipart/form-data; boundary={boundary}", bytes(body)


class _Redirected(Exception):
    pass


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Every 3xx fails: a redirect is never followed, so headers are never sent to another URL."""
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise _Redirected(code)


class Client:
    timeout = 120  # seconds per request

    def __init__(self, api_base, token, account_id):
        self.api_base, self._token, self._account = api_base, token, account_id
        context = ssl.create_default_context()  # certificate and host name verification on
        # A direct client: no proxy from the environment, no redirects, TLS verified.
        self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect(),
                                                   urllib.request.HTTPSHandler(context=context))

    def call(self, step, method, path, *, bearer=None, json_body=None, form=None, exact_200=False):
        """One request, never retried. Returns the parsed `result` and the status. For staging
        calls, success is a 2xx answer whose JSON says "success": true, as Cloudflare's own client
        judges it (workers-sdk, cfetch fetchResultBase): the API answers 200, 201 or 202 there.
        `exact_200` (the publishing request): only HTTP 200 with success true counts; any other
        2xx, such as 202 Accepted, does not prove the new version was applied, so it is a failure
        and the helper holds the attempt. Redirects are never followed; every other answer fails."""
        bearer = bearer or self._token
        if not isinstance(bearer, str) or not BEARER_RE.fullmatch(bearer):
            # checked before any header is formed, so a malformed value never reaches an error message
            raise RequestFailed(f"{step}: the credential or upload token is malformed", step, None, rejected=True)  # nothing sent
        url = self.api_base + path.replace("{account_id}", self._account)
        headers = {"Authorization": f"Bearer {bearer}", "Accept": "application/json"}
        data = None
        if json_body is not None:
            headers["Content-Type"], data = "application/json", json.dumps(json_body).encode()
        elif form is not None:
            headers["Content-Type"], data = multipart(form)
        request = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with self._opener.open(request, timeout=self.timeout) as resp:
                status, raw = resp.status, resp.read()
        except _Redirected as exc:
            raise RequestFailed(f"{step}: HTTP {exc.args[0]} redirect refused (not followed)", step, exc.args[0]) from None
        except urllib.error.HTTPError as exc:
            status, raw = exc.code, exc.read()
        except (urllib.error.URLError, OSError) as exc:
            raise RequestFailed(f"{step}: request failed ({exc.__class__.__name__})", step, None) from None
        try:
            payload = json.loads(raw)
        except ValueError:
            raise RequestFailed(f"{step}: HTTP {status}, response is not JSON", step, status) from None
        ok_status = status == 200 if exact_200 else 200 <= status < 300
        if not ok_status or not isinstance(payload, dict) or payload.get("success") is not True:
            errors = payload.get("errors") if isinstance(payload, dict) else None
            codes = [e["code"] for e in errors or [] if isinstance(e, dict) and type(e.get("code")) is int][:5]
            # Any answer to a request that was sent leaves rejected False: Cloudflare documents no
            # status or error code for this endpoint that proves the request cannot take effect.
            raise RequestFailed(f"{step}: HTTP {status}, not successful"
                                + (f" (Cloudflare error codes {', '.join(map(str, codes))})" if codes else ""),
                                step, status)
        return payload.get("result"), status


def deploy(client, files, worker=None, message=None, before_publish=None, headers=None):
    """`worker`: the Worker module's bytes, already verified by the caller; read from the checkout if None.
    `headers`: the response-header rules for the assets, already validated by the caller (the
    helper's parse_site_headers), sent as assets.config._headers ("The contents of a _headers
    file", script upload API). None sends no custom headers.
    `message`: recorded as the new version's message (a documented upload annotation), so the
    dashboard and the deployments API show which commit and attempt a version came from.
    `before_publish`: called right before the publishing request is sent; if it raises, that
    request is not sent. Every earlier step only stages assets and changes nothing live."""
    manifest = {f"/{rel}": {"hash": asset_hash(data, rel), "size": len(data)} for rel, data in files.items()}
    by_hash = {entry["hash"]: rel for rel, entry in zip(files, manifest.values())}
    if len(by_hash) != len(files):
        raise Refused("two files share an asset hash")

    session, _ = client.call("upload manifest", "POST",
                             f"/accounts/{{account_id}}/workers/scripts/{SCRIPT_NAME}/assets-upload-session",
                             json_body={"manifest": manifest})
    if not isinstance(session, dict) or not isinstance(session.get("jwt"), str) or not isinstance(session.get("buckets"), list):
        raise RequestFailed("upload manifest: the response has no upload token and buckets")
    buckets = session["buckets"]
    requested = [h for bucket in buckets for h in bucket] if all(isinstance(b, list) for b in buckets) else None
    if requested is None or any(h not in by_hash for h in requested) or len(set(requested)) != len(requested):
        raise RequestFailed("upload manifest: buckets name a hash that is not in the reviewed build")

    completion = session["jwt"] if not buckets else None
    for index, bucket in enumerate(buckets, 1):
        form = []
        for h in bucket:
            rel = by_hash[h]
            ext = rel.rsplit(".", 1)[-1].lower()
            form.append((h, h, CONTENT_TYPES[ext], base64.b64encode(files[rel])))
        result, _ = client.call(f"file upload {index}/{len(buckets)}", "POST",
                                "/accounts/{account_id}/workers/assets/upload?base64=true",
                                bearer=session["jwt"], form=form)
        # The completion token comes only with the last bucket's answer (direct-upload docs:
        # "Once every file in the manifest has been uploaded ... the jwt field present"); an
        # intermediate answer carries none, whatever its 2xx status.
        token = result.get("jwt") if isinstance(result, dict) else None
        if (result is not None and not isinstance(result, dict)) or (token is not None and not isinstance(token, str)):
            raise RequestFailed(f"file upload {index}/{len(buckets)}: unexpected response")
        if token and index != len(buckets):
            raise RequestFailed(f"file upload {index}/{len(buckets)}: a completion token before the last bucket")
        if index == len(buckets):
            if not token:
                raise RequestFailed("file upload: every bucket was sent but no completion token was returned")
            completion = token
    if completion is None:
        raise RequestFailed("file upload: every bucket was sent but no completion token was returned")
    print(f"site deploy: {len(files)} file(s) in the asset set, {len(requested)} uploaded "
          f"(the rest were already stored)")

    metadata = {"main_module": WORKER_MODULE, "compatibility_date": COMPATIBILITY_DATE,
                "assets": {"jwt": completion,
                           "config": ASSETS_CONFIG if headers is None else {**ASSETS_CONFIG, "_headers": headers}},
                "bindings": [{"name": "ASSETS", "type": "assets"}]}
    if message is not None:
        metadata["annotations"] = {"workers/message": message}
    if worker is None:
        worker = (REPO / "scripts" / "site-worker.mjs").read_bytes()
    if before_publish is not None:
        before_publish()
    client.call("script and assets", "PUT", f"/accounts/{{account_id}}/workers/scripts/{SCRIPT_NAME}",
                form=[("metadata", None, "application/json", json.dumps(metadata).encode()),
                      (WORKER_MODULE, WORKER_MODULE, "application/javascript+module", worker)], exact_200=True)
    print(f"site deploy: Worker {SCRIPT_NAME} updated with the reviewed asset set; domains and routes "
          f"were not touched. Next: the read-only scripts/site-postdeploy-check.py on the live domain")


def preflight_live():
    """Live mode: the reviewed files must be unmodified in this checkout. Prints what is deployed."""
    env = {"PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1"}  # no credentials reach git
    try:
        dirty = subprocess.run(["git", "-C", str(REPO), "status", "--porcelain", "--", *REVIEWED_PATHS],
                               env=env, capture_output=True, text=True, timeout=60, check=True).stdout
        head = subprocess.run(["git", "-C", str(REPO), "rev-parse", "HEAD"],
                              env=env, capture_output=True, text=True, timeout=60, check=True).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        raise Refused("cannot read the git checkout to confirm the reviewed revision") from None
    if dirty:
        raise Refused("a reviewed file differs from the checked-out commit: " + ", ".join(REVIEWED_PATHS))
    print(f"site deploy: commit {head}")
    for rel in REVIEWED_PATHS:
        print(f"site deploy: {rel} sha256 {hashlib.sha256((REPO / rel).read_bytes()).hexdigest()}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--api-base", default=API_BASE, help=argparse.SUPPRESS)  # test mode only: a loopback fake
    parser.add_argument("--dist", help=argparse.SUPPRESS)                        # test mode only
    parser.add_argument("--manifest", help=argparse.SUPPRESS)                    # test mode only
    args = parser.parse_args(argv)
    try:
        token, account = os.environ.get("CLOUDFLARE_API_TOKEN", ""), os.environ.get("CLOUDFLARE_ACCOUNT_ID", "")
        if not token or not re.fullmatch(r"[0-9a-f]{32}", account):
            raise Refused("CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID (32 hex characters) must be injected "
                          "with /home/comms/bin/comms-inject (docs/website-deploy.md)")
        others = sorted(k for k in os.environ if k not in ALLOWED_ENV and k not in CREDENTIALS and not k.startswith("LC_"))
        if others:
            raise Refused("the environment must hold only the two credentials and ordinary variables; "
                          "also present: " + ", ".join(others[:10]))
        live = args.api_base == API_BASE
        if live:
            if args.dist or args.manifest:
                raise Refused("--dist and --manifest are test-mode inputs; live deploys use the tracked manifest and site/dist")
            if token.startswith(SYNTHETIC_TOKEN_PREFIX):
                raise Refused("a synthetic test token cannot be used against Cloudflare")
            preflight_live()
        elif not TEST_API_RE.fullmatch(args.api_base) or not token.startswith(SYNTHETIC_TOKEN_PREFIX):
            raise Refused("the API base must be Cloudflare's; a loopback fake is allowed only with a synthetic test token")
        dist = Path(args.dist) if args.dist else REPO / "site" / "dist"
        manifest = Path(args.manifest) if args.manifest else REPO / "site" / "dist-manifest.json"
        files = reviewed_files(dist, manifest)
        print(f"site deploy: dist matches the reviewed manifest ({len(files)} file(s), "
              f"sha256 {hashlib.sha256(manifest.read_bytes()).hexdigest()})")
        deploy(Client(args.api_base, token, account), files)
    except Refused as exc:
        print(f"site deploy REFUSED: {exc}", file=sys.stderr)
        return 1
    except RequestFailed as exc:
        print(f"site deploy FAILED at {exc}. Nothing was retried. Running the whole deploy again is safe.",
              file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
