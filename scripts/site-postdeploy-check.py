#!/usr/bin/env python3
"""Read-only check of the live website against the reviewed build. Uses no credentials.

For every file in site/dist-manifest.json, GET it from the site (pages by their route,
e.g. docs/index.html as /docs/) with no cookies and no compression, without following
redirects, and require: status 200, the exact reviewed bytes (SHA-256), and no Set-Cookie.
A missing path must answer 404 with the reviewed 404 page. Anything the host adds to a page
(an analytics beacon, email obfuscation, Rocket Loader, any other script) changes the bytes
and fails; known injections are named. Each checked path (every manifest file, and the
missing path's custom 404) must also carry each header listed in the reviewed site/headers
with exactly its value (parsed with the deploy helper's own parse_site_headers). Headers not
listed there are not enforced; they are reported for manual review with the host settings.

Right after a deploy the edge can still serve a path's previous state for a short time (a
new file answering 404, a page its previous bytes). So a path whose status or bytes are not
the reviewed ones is fetched again, every few seconds, until it is right or a stated bound
has passed (180 s unless --stale-bound says otherwise, at most 600). The report names every
path that needed this and how long it took; a path still wrong at the bound fails as before.
Every other requirement (cookies, headers) is checked on each path's final response.

Usage: site-postdeploy-check.py [--stale-bound SECONDS] [ORIGIN [MANIFEST DIST [HEADERS]]]
(default https://agentinboxprotocol.com and the repository's site/dist-manifest.json and
site/dist; a loopback http origin and other files are accepted for tests)
Exit 0 the live site is the reviewed build, 1 findings, 2 the check could not run.
"""
import hashlib
import http.client
import importlib.machinery
import importlib.util
import json
import re
import ssl
import sys
import time
import urllib.parse
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ORIGIN = "https://agentinboxprotocol.com"
MISSING = "/aip-postdeploy-check-missing-path/"
INJECTION_MARKERS = {  # named only to explain a byte mismatch; the mismatch itself is the failure
    "cloudflareinsights": "Cloudflare Web Analytics beacon", "/cdn-cgi/scripts/": "a Cloudflare-injected script",
    "email-decode": "email address obfuscation", "rocket-loader": "Rocket Loader", "/cdn-cgi/zaraz/": "Zaraz",
    "data-cf-beacon": "Cloudflare Web Analytics beacon",
}
STALE_BOUND, STALE_BOUND_MAX = 180, 600  # seconds
REPORTED_HEADERS = ("content-type", "cache-control", "content-security-policy", "strict-transport-security",
                    "x-content-type-options", "referrer-policy", "permissions-policy", "server", "nel", "report-to")


def reviewed_headers(path):
    """The site's header rules, parsed exactly as the deploy helper parses them."""
    loader = importlib.machinery.SourceFileLoader("aip_site_deploy", str(REPO / "deploy" / "aip-site-deploy"))
    spec = importlib.util.spec_from_loader("aip_site_deploy", loader)
    helper = importlib.util.module_from_spec(spec)
    loader.exec_module(helper)
    return helper.parse_site_headers(path.read_bytes())[0]


PATH_RE = re.compile(r"[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*")


def manifest_problem(reviewed):
    """None if the manifest is a non-empty object of canonical relative paths to SHA-256 values
    that includes the home page and the 404 page; otherwise what is wrong."""
    if not isinstance(reviewed, dict) or not reviewed:
        return "empty or not an object"
    for rel, digest in reviewed.items():
        if not isinstance(rel, str) or not PATH_RE.fullmatch(rel) or any(p in (".", "..") for p in rel.split("/")):
            return "a path is not a canonical relative path"
        if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
            return f"{rel} has no SHA-256 value"
    for required in ("index.html", "404.html"):
        if required not in reviewed:
            return f"no {required}"
    return None


def route(rel):
    if rel == "index.html":
        return "/"
    if rel.endswith("/index.html"):
        return "/" + rel[: -len("index.html")]
    return "/" + rel


def fetch(origin, path):
    parts = urllib.parse.urlsplit(origin)
    if parts.scheme == "https":
        conn = http.client.HTTPSConnection(parts.netloc, timeout=60, context=ssl.create_default_context())
    else:
        conn = http.client.HTTPConnection(parts.netloc, timeout=60)
    try:
        conn.request("GET", path, headers={"Accept-Encoding": "identity", "User-Agent": "aip-postdeploy-check"})
        resp = conn.getresponse()
        return resp.status, [(k.lower(), v) for k, v in resp.getheaders()], resp.read()
    finally:
        conn.close()


def stale(rel, want, reviewed, response):
    """Status or bytes not yet the reviewed ones: what a path in its previous state shows."""
    status, _, body = response
    return status != want or hashlib.sha256(body).hexdigest() != reviewed[rel]


def findings(rel, path, want, reviewed, response, dist, expected_headers):
    """Every requirement on one path's response."""
    status, headers, body = response
    if status != want:
        where = dict(headers).get("location")
        return [f"{path}: HTTP {status}, expected {want}" + (f" (redirect to {where})" if where else "")]
    problems = []
    if any(k == "set-cookie" for k, _ in headers):
        problems.append(f"{path}: sets a cookie ({', '.join(v.split('=', 1)[0] for k, v in headers if k == 'set-cookie')})")
    if hashlib.sha256(body).hexdigest() != reviewed[rel]:
        text = body.decode("utf-8", "replace")
        named = sorted({name for marker, name in INJECTION_MARKERS.items() if marker in text
                        and marker not in (dist / rel).read_text("utf-8", "replace")}) if (dist / rel).exists() else []
        problems.append(f"{path}: bytes differ from the reviewed build" + (f" ({', '.join(named)})" if named else ""))
    for name, value in expected_headers:
        got = [v for k, v in headers if k == name.lower()]
        if got != [value]:
            problems.append(f"{path}: {name} is {got[0] if len(got) == 1 else got or 'absent'}, not the reviewed value")
    return problems


def main(argv):
    argv = list(argv)
    bound = STALE_BOUND
    if len(argv) > 2 and argv[1] == "--stale-bound":
        try:
            bound = float(argv[2])
        except ValueError:
            bound = -1
        if not 0 <= bound <= STALE_BOUND_MAX:
            print(f"site postdeploy check: --stale-bound must be 0 to {STALE_BOUND_MAX} seconds", file=sys.stderr)
            return 2
        del argv[1:3]
    interval = min(10.0, max(0.5, bound / 6))
    origin = argv[1] if len(argv) > 1 else ORIGIN
    if origin != ORIGIN and not re.fullmatch(r"http://127\.0\.0\.1:\d{1,5}", origin):
        print("site postdeploy check: the origin must be the live site (or a loopback server for tests)", file=sys.stderr)
        return 2
    manifest_path = Path(argv[2]) if len(argv) > 2 else REPO / "site" / "dist-manifest.json"
    dist = Path(argv[3]) if len(argv) > 3 else REPO / "site" / "dist"
    try:
        reviewed = json.loads(manifest_path.read_text())
    except (OSError, ValueError) as exc:
        print(f"site postdeploy check: no reviewed manifest ({exc.__class__.__name__})", file=sys.stderr)
        return 2
    invalid = manifest_problem(reviewed)
    if invalid:  # checked before any request: an empty or partial manifest cannot pass
        print(f"site postdeploy check: invalid reviewed manifest: {invalid}", file=sys.stderr)
        return 2
    try:
        expected_headers = reviewed_headers(Path(argv[4]) if len(argv) > 4 else REPO / "site" / "headers")
    except Exception as exc:  # noqa: BLE001 - a missing or invalid file means the check cannot run
        print(f"site postdeploy check: no valid reviewed site/headers ({exc.__class__.__name__})", file=sys.stderr)
        return 2
    checks = [(rel, route(rel), 200) for rel in sorted(reviewed) if rel != "404.html"]
    checks.append(("404.html", MISSING, 404))
    responses, settled = {}, {}
    try:
        start = time.monotonic()
        for rel, path, want in checks:
            responses[path] = fetch(origin, path)
        waiting = [c for c in checks if stale(c[0], c[2], reviewed, responses[c[1]])]
        first_stale = [c[1] for c in waiting]
        while waiting and time.monotonic() - start + interval <= bound:
            time.sleep(interval)
            for rel, path, want in waiting:
                responses[path] = fetch(origin, path)
                if not stale(rel, want, reviewed, responses[path]):
                    settled[path] = time.monotonic() - start
            waiting = [c for c in waiting if c[1] not in settled]
    except (OSError, http.client.HTTPException) as exc:
        print(f"site postdeploy check: could not reach {origin} ({exc.__class__.__name__})", file=sys.stderr)
        return 2
    problems, seen_headers = [], {}
    still = {c[1] for c in waiting}
    for rel, path, want in checks:
        found = findings(rel, path, want, reviewed, responses[path], dist, expected_headers)
        if path in still:
            found = [f"{f} (still, after {bound:g} s of retries)" for f in found]
        problems += found
        for k, v in responses[path][1]:
            if k in REPORTED_HEADERS:
                seen_headers.setdefault(k, set()).add(v)
    print("site postdeploy check: response headers seen:")
    for k in REPORTED_HEADERS:
        print(f"  {k}: {' | '.join(sorted(seen_headers[k])) if k in seen_headers else '(absent)'}")
    if first_stale:
        print(f"site postdeploy check: {len(first_stale)} path(s) not yet the reviewed state at first; retried every "
              f"{interval:g} s for up to {bound:g} s: " + ", ".join(
                  f"{p} right after {settled[p]:.0f} s" if p in settled else f"{p} still not right" for p in first_stale))
    else:
        print("site postdeploy check: every path was the reviewed state at the first request")
    if problems:
        print("site postdeploy check FAILED:\n- " + "\n- ".join(problems), file=sys.stderr)
        return 1
    print(f"site postdeploy check: {len(checks)} path(s) serve the reviewed bytes exactly "
          f"(manifest sha256 {hashlib.sha256(manifest_path.read_bytes()).hexdigest()}); "
          f"the missing path gives the reviewed 404 page; no cookie set; each checked path carries the "
          f"{len(expected_headers)} header(s) listed in site/headers exactly")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
