#!/usr/bin/env python3
"""Deploy the reviewed website build to Cloudflare as a Worker with static assets.

Run by hand only, after the owner's recorded yes to go live; CI never runs it against
Cloudflare (scripts/site-deploy-test.py exercises it against a local fake). Python standard
library only, and only the documented direct-upload flow:
  https://developers.cloudflare.com/workers/static-assets/direct-upload/

  1. Refuse unless site/dist matches the reviewed site/dist-manifest.json byte for byte.
  2. Upload manifest:  POST /accounts/{account_id}/workers/scripts/{script_name}/assets-upload-session
     https://developers.cloudflare.com/api/resources/workers/subresources/scripts/subresources/assets/subresources/upload/methods/create/
  3. File upload:      POST /accounts/{account_id}/workers/assets/upload?base64=true  (bearer: upload JWT)
     https://developers.cloudflare.com/api/resources/workers/subresources/assets/subresources/upload/methods/create/
  4. Script + assets:  PUT  /accounts/{account_id}/workers/scripts/{script_name}  (multipart, metadata part)
     https://developers.cloudflare.com/api/resources/workers/subresources/scripts/methods/update/
  5. Custom domain:    PUT  /accounts/{account_id}/workers/domains
     https://developers.cloudflare.com/api/resources/workers/subresources/domains/methods/update/
All four accept a token with the account permission "Workers Scripts Write" alone.

Credentials come only from the environment, injected from Infisical for this one command:
CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID. Neither is accepted as an argument, and
neither the token, the account ID nor any upload token is printed. TLS is verified. Nothing
is retried: the first failure stops the deploy and names the step. Every step is safe to run
again from the start (the session skips files already uploaded; the script and domain calls
are PUTs that replace).

Usage: CLOUDFLARE_API_TOKEN=… CLOUDFLARE_ACCOUNT_ID=… site-deploy.py [--api-base URL]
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
import sys
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
API_BASE = "https://api.cloudflare.com/client/v4"
SCRIPT_NAME = "agentinboxprotocol"
HOSTNAME = "agentinboxprotocol.com"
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


class Refused(Exception):
    """A condition failed before any request was made."""


class RequestFailed(Exception):
    """A Cloudflare request failed; the deploy stopped at that step."""


def reviewed_files(dist, manifest_path):
    """dist must equal the reviewed manifest: same file set, same SHA-256. Returns {rel: bytes}."""
    try:
        reviewed = json.loads(manifest_path.read_text())
    except (OSError, ValueError) as exc:
        raise Refused(f"reviewed manifest {manifest_path} is unreadable ({exc.__class__.__name__})") from None
    if not isinstance(reviewed, dict) or not reviewed:
        raise Refused("reviewed manifest is empty or not an object")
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


class Client:
    def __init__(self, api_base, token, account_id):
        self.api_base, self._token, self._account = api_base, token, account_id
        self._secrets = {token, account_id}
        self._context = ssl.create_default_context()  # certificate and host name verification on

    def redact(self, text):
        for value in self._secrets:
            if value:
                text = text.replace(value, "[redacted]")
        return text

    def call(self, step, method, path, *, bearer=None, json_body=None, form=None, expect=(200,)):
        """One request, never retried. Returns the parsed `result` and the status."""
        bearer = bearer or self._token
        self._secrets.add(bearer)
        url = self.api_base + path.replace("{account_id}", self._account)
        headers = {"Authorization": f"Bearer {bearer}", "Accept": "application/json"}
        data = None
        if json_body is not None:
            headers["Content-Type"], data = "application/json", json.dumps(json_body).encode()
        elif form is not None:
            headers["Content-Type"], data = multipart(form)
        request = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(request, timeout=120, context=self._context if url.startswith("https:") else None) as resp:
                status, raw = resp.status, resp.read()
        except urllib.error.HTTPError as exc:
            status, raw = exc.code, exc.read()
        except (urllib.error.URLError, OSError) as exc:
            raise RequestFailed(f"{step}: request failed ({self.redact(str(exc))})") from None
        try:
            payload = json.loads(raw)
        except ValueError:
            raise RequestFailed(f"{step}: HTTP {status}, response is not JSON") from None
        if status not in expect or not isinstance(payload, dict) or payload.get("success") is not True:
            errors = payload.get("errors") if isinstance(payload, dict) else None
            detail = "; ".join(f"{e.get('code')}: {e.get('message')}" for e in errors or [] if isinstance(e, dict))
            raise RequestFailed(f"{step}: HTTP {status}, not successful ({self.redact(detail) or 'no error detail'})")
        result = payload.get("result")
        if result is not None and isinstance(result, dict):
            jwt = result.get("jwt")
            if isinstance(jwt, str):
                self._secrets.add(jwt)
        return result, status


def deploy(client, files):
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
        result, status = client.call(f"file upload {index}/{len(buckets)}", "POST",
                                     "/accounts/{account_id}/workers/assets/upload?base64=true",
                                     bearer=session["jwt"], form=form, expect=(200, 201))
        if status == 201:
            if index != len(buckets) or not isinstance(result, dict) or not isinstance(result.get("jwt"), str):
                raise RequestFailed(f"file upload {index}/{len(buckets)}: unexpected completion")
            completion = result["jwt"]
    if completion is None:
        raise RequestFailed("file upload: every bucket was sent but no completion token was returned")
    print(f"site deploy: {len(files)} file(s) in the asset set, {len(requested)} uploaded "
          f"(the rest were already stored)")

    metadata = {"main_module": WORKER_MODULE, "compatibility_date": COMPATIBILITY_DATE,
                "assets": {"jwt": completion, "config": ASSETS_CONFIG},
                "bindings": [{"name": "ASSETS", "type": "assets"}]}
    worker = (REPO / "scripts" / "site-worker.mjs").read_bytes()
    client.call("script and assets", "PUT", f"/accounts/{{account_id}}/workers/scripts/{SCRIPT_NAME}",
                form=[("metadata", None, "application/json", json.dumps(metadata).encode()),
                      (WORKER_MODULE, WORKER_MODULE, "application/javascript+module", worker)])
    print(f"site deploy: Worker {SCRIPT_NAME} updated with the reviewed asset set")

    client.call("custom domain", "PUT", "/accounts/{account_id}/workers/domains",
                json_body={"hostname": HOSTNAME, "service": SCRIPT_NAME, "zone_name": HOSTNAME, "enabled": True})
    print(f"site deploy: {HOSTNAME} routed to Worker {SCRIPT_NAME}; now run scripts/site-postdeploy-check.py")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--api-base", default=API_BASE, help=argparse.SUPPRESS)  # tests only: a loopback fake
    parser.add_argument("--dist", default=str(REPO / "site" / "dist"), help=argparse.SUPPRESS)
    parser.add_argument("--manifest", default=str(REPO / "site" / "dist-manifest.json"), help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    try:
        if args.api_base != API_BASE and not re.fullmatch(r"http://127\.0\.0\.1:\d{1,5}/client/v4", args.api_base):
            raise Refused("the API base must be Cloudflare's (a loopback fake is allowed for tests)")
        token, account = os.environ.get("CLOUDFLARE_API_TOKEN", ""), os.environ.get("CLOUDFLARE_ACCOUNT_ID", "")
        if not token or not re.fullmatch(r"[0-9a-f]{32}", account):
            raise Refused("CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID (32 hex characters) must be injected "
                          "from Infisical (comms / dev / /runtime)")
        files = reviewed_files(Path(args.dist), Path(args.manifest))
        print(f"site deploy: dist matches the reviewed manifest ({len(files)} file(s), "
              f"sha256 {hashlib.sha256(Path(args.manifest).read_bytes()).hexdigest()})")
        deploy(Client(args.api_base, token, account), files)
    except Refused as exc:
        print(f"site deploy REFUSED: {exc}", file=sys.stderr)
        return 1
    except RequestFailed as exc:
        print(f"site deploy FAILED at {exc}. Nothing was retried; running again from the start is safe.", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
