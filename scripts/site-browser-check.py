#!/usr/bin/env python3
"""Load every built page of the website in headless Chrome and fail on any request the
page makes to another origin, or any cookie it is sent.

The built site (site/dist) is served from 127.0.0.1. Chrome resolves every other host
name to "not found", so nothing leaves the machine during the check, and its network log
records each request with the origin that initiated it. Requests initiated by the page
(its HTML, scripts, styles, images, fetches, including code loaded late, such as the
home page's ink field) must all go to the local server. Chrome's own background traffic
is initiated by no origin and is not the page's. Each page gets a virtual time budget so
idle callbacks and timers run.

Before checking the site, the same instrument runs on a synthetic control page that
makes an image request and a delayed fetch to other origins; if it does not catch both,
the check fails, so a broken instrument cannot pass the site.

Usage: site-browser-check.py DIST_DIR   (CHROME overrides the browser binary)
Exit 0 clean, 1 findings, 2 the instrument could not run or failed its control.
"""
import functools
import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

CHROME_FLAGS = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader", "--no-first-run", "--no-default-browser-check",
    "--disable-background-networking", "--disable-component-update", "--disable-sync",
    "--disable-default-apps", "--disable-extensions",
    "--disable-features=Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,"
    "AutofillServerCommunication,CertificateTransparencyComponentUpdater",
    "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
    "--virtual-time-budget=15000",
]


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def serve(directory):
    handler = functools.partial(Quiet, directory=str(directory))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


def chrome_binary():
    for candidate in (os.environ.get("CHROME"), "google-chrome", "google-chrome-stable", "chromium", "chromium-browser"):
        if candidate and shutil.which(candidate):
            return shutil.which(candidate)
    return None


def load(chrome, url, work):
    """Load one page; return (requests the page initiated, cookie headers seen)."""
    log = work / "net.json"
    profile = work / "profile"
    shutil.rmtree(profile, ignore_errors=True)
    log.unlink(missing_ok=True)
    subprocess.run([chrome, *CHROME_FLAGS, f"--user-data-dir={profile}", f"--log-net-log={log}",
                    "--dump-dom", url], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120, check=False)
    text = log.read_text()
    if not text.rstrip().endswith("}"):  # a log cut short at exit
        text = text.rstrip().rstrip(",") + "]}"
    data = json.loads(text)
    start_job = data["constants"]["logEventTypes"]["URL_REQUEST_START_JOB"]
    requests, cookies = [], []
    for event in data.get("events", []):
        params = event.get("params") or {}
        if event.get("type") == start_job and isinstance(params.get("url"), str):
            initiator = params.get("initiator")
            if initiator and initiator != "not an origin":
                requests.append((params["url"], initiator))
        for header in params.get("headers", []) if isinstance(params.get("headers"), list) else []:
            if isinstance(header, str) and header.lower().startswith(("set-cookie:", "cookie:")):
                cookies.append(header.split(":", 1)[0])
    return requests, cookies


def foreign(requests, origin):
    return sorted({url for url, _ in requests if not url.startswith(origin + "/") and url != origin})


def main():
    if len(sys.argv) != 2:
        print("usage: site-browser-check.py DIST_DIR", file=sys.stderr)
        return 2
    dist = Path(sys.argv[1]).resolve()
    chrome = chrome_binary()
    if not chrome:
        print("site browser check FAILED: no Chrome or Chromium found (set CHROME)", file=sys.stderr)
        return 2
    pages = sorted(p.relative_to(dist).as_posix() for p in dist.rglob("*.html"))
    if not pages:
        print("site browser check FAILED: no pages in " + str(dist), file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        # Control: the instrument must see a page's requests to other origins.
        control = work / "control"
        control.mkdir()
        (control / "index.html").write_text(
            '<!doctype html><html><body><img src="https://example.com/control.png">'
            "<script>setTimeout(() => fetch('https://example.org/control').catch(() => {}), 800)</script>"
            "</body></html>")
        server, origin = serve(control)
        try:
            requests, _ = load(chrome, origin + "/index.html", work)
        finally:
            server.shutdown()
        seen = foreign(requests, origin)
        if not ({"https://example.com/control.png", "https://example.org/control"} <= set(seen)):
            print(f"site browser check FAILED: the control page's outside requests were not observed ({seen})", file=sys.stderr)
            return 2
        print("site browser check: control page's two outside requests observed")

        server, origin = serve(dist)
        problems, total, deferred_ok = [], 0, False
        try:
            for page in pages:
                url = f"{origin}/{page}"
                requests, cookies = load(chrome, url, work)
                total += len(requests)
                for outside in foreign(requests, origin):
                    problems.append(f"{page}: requested {outside}")
                if cookies:
                    problems.append(f"{page}: cookie header(s) seen: {', '.join(sorted(set(cookies)))}")
                if page == "index.html":
                    deferred_ok = any("/_astro/ink-field" in u for u, _ in requests)
        finally:
            server.shutdown()
        if not deferred_ok:
            problems.append("index.html: the deferred ink-field code was not loaded, so late requests were not observed")
    if problems:
        print("site browser check FAILED:\n- " + "\n- ".join(problems), file=sys.stderr)
        return 1
    print(f"site browser check: {len(pages)} page(s), {total} request(s) initiated by pages, all to the local "
          f"server; deferred home page code loaded; no cookies")
    return 0


if __name__ == "__main__":
    sys.exit(main())
