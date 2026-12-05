#!/usr/bin/env python3
"""Load every built page of the website in headless Chrome, inside a network namespace that
has only loopback, and fail on any request a page makes to another origin or any cookie.

Run it through scripts/loopback-only.sh. It first checks the boundary itself: the only
network interface is loopback and a connection to an outside address fails as unreachable,
so a request to another host is attempted at most, never sent. Chrome's network log
records each attempted request with the origin that initiated it. Requests initiated by a
page (its scripts, styles, images, fetches, including code loaded late, such as the home
page's sky scene) must all go to the local server. Chrome's own background traffic is
initiated by no origin and is not the page's. Each page gets a virtual time budget so idle
callbacks and timers run.

Each page load must positively succeed: Chrome exits 0 with a complete network log, the
local server answered the page itself with 200 and every request the page made with 200,
and the rendered DOM carries the page's own <title> and the result of a probe. The probe is
a same-origin script (/__aip_probe.js) that the test server inserts first in each page's
<head>; it records every Content-Security-Policy violation the browser reports, and near
the end of the load writes those, document.cookie and the page address into the DOM.

Response headers: the server sends the site's own header rules (site/headers, parsed by the
deploy helper's parse_site_headers, as on Cloudflare) with every response, and any policy
violation on any page is a finding. A CSP control page, served with the same headers and
holding an inline script, must produce a violation, so a probe that cannot see violations
fails the check.

Cookies, three ways: no Cookie or Set-Cookie header in the network log; an empty
document.cookie at the end of the load (cookies set by script, session cookies included);
and no row in the profile's cookie database after Chrome exits (persistent cookies).
Other browser storage (localStorage, IndexedDB) is not checked.

Layout: no page is wider than the window (no horizontal scroll). The home page is also loaded
in a 390 px phone viewport (set through Chrome's DevTools protocol, because headless Chrome
makes no window narrower than 500 px; the page must report 390 as its own width), with
reduced motion, and with WebGL disabled. Its scene must draw in full motion at 390 px and as
its one still frame with reduced motion. Without WebGL the story must not switch to the scene, and
all three story cards must stay visible. Each time its sky scene must have
drawn (WebGL in software), in full motion or, with reduced motion, as its one still frame.

Before the site, the same instrument runs on a synthetic control page that requests an
image by host name, an image by IP address, makes a delayed fetch, and sets a session and a
persistent cookie; if the check does not catch all of them, it fails as an instrument
failure, so a broken instrument cannot pass the site.

Usage: loopback-only.sh site-browser-check.py [--no-site-headers] DIST_DIR   (CHROME overrides the browser)
--no-site-headers serves without the site's headers; only the instrument's own negative controls
(site-browser-check-test.py) use it, so a blocked request still shows as the request it was.
Exit 0 clean, 1 findings, 2 the instrument could not run or failed its control.
"""
import errno
import fcntl
import functools
import html
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import select
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

CHROME_FLAGS = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader", "--no-first-run", "--no-default-browser-check",
    "--disable-background-networking", "--disable-component-update", "--disable-sync",
    "--disable-default-apps", "--disable-extensions",
    "--disable-features=Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,"
    "AutofillServerCommunication,CertificateTransparencyComponentUpdater",
    "--virtual-time-budget=15000",
]
PROBE_TAG = b'<script src="/__aip_probe.js"></script>'
# The probe also stands in for the clipboard (so nothing reaches the real one) and, near the end,
# clicks the first code-copy button, recording the code it should copy and what was written.
PROBE_JS = (b"(function(){var v=[],c={expected:null,copied:null};"
            b"document.addEventListener('securitypolicyviolation',function(e){"
            b"v.push(e.effectiveDirective+' '+(e.blockedURI||'inline'))});"
            b"try{Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:function(t){"
            b"c.copied=t;return Promise.resolve()}}})}catch(e){}"
            b"setTimeout(function(){var b=document.querySelector('pre .copy');if(b){var k=b.parentNode.querySelector('code');"
            b"c.expected=k?k.textContent:null;b.click()}},11000);"
            # The home page: choose the second example as soon as the page is there, before its
            # scene has loaded, as a quick visitor would; the choice must survive the mounting.
            b"document.addEventListener('DOMContentLoaded',function(){"
            b"var e=document.querySelector('.ether [data-pick=\"1\"]');if(e)e.click()});"
            b"setTimeout(function(){document.documentElement.setAttribute('data-aip-probe',JSON.stringify({"
            b"cookie:document.cookie,href:location.href,csp:v,copy:c,"
            b"sw:document.documentElement.scrollWidth,iw:window.innerWidth,"
            b"hero:(function(){var h=document.querySelector('.ether');"
            b"return h?{ready:h.dataset.ready||null,motion:h.dataset.motion||null,step:h.dataset.phase||null,"
            b"live:h.classList.contains('live'),caps:[].filter.call(h.querySelectorAll('.story .card'),function(p){"
            b"var r=p.getBoundingClientRect();return r.width>2&&r.height>2}).length,"
            b"text:[].map.call(h.querySelectorAll('.story .card'),function(p){return p.innerText}).join(' | ')}:null})()"
            b"}))},12000)})();")
HOME_SCENE = "/_astro/ether-scene"
PHONE_WIDTH = 390
REDUCED = ["--force-prefers-reduced-motion"]
NO_WEBGL = ["--disable-webgl", "--disable-3d-apis"]
STEPS = 3  # the story cards
STILL_STEP = "reply"  # the reduced-motion still frame: the answer on its way back
REPO = Path(__file__).resolve().parent.parent
PROBE_RE = re.compile(r'data-aip-probe="([^"]*)"')
TITLE_RE = re.compile(r"<title>(.*?)</title>", re.S)


class InstrumentFailure(Exception):
    pass


def check_boundary():
    """The process must be in a network namespace with loopback only."""
    names = sorted(name for _, name in socket.if_nameindex())
    if names != ["lo"]:
        raise InstrumentFailure(f"not in a loopback-only network namespace (interfaces: {', '.join(names)}); "
                                "run through scripts/loopback-only.sh")
    probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    probe.settimeout(3)
    try:
        probe.connect(("192.0.2.10", 80))  # TEST-NET-1: never a real host
        raise InstrumentFailure("an outside address is reachable from the check")
    except OSError as exc:
        if exc.errno != errno.ENETUNREACH:
            raise InstrumentFailure(f"outside connection failed other than as unreachable ({exc})") from None
    finally:
        probe.close()


def site_headers():
    """The site's header rules, parsed exactly as the deploy helper parses them."""
    loader = importlib.machinery.SourceFileLoader("aip_site_deploy", str(REPO / "deploy" / "aip-site-deploy"))
    spec = importlib.util.spec_from_loader("aip_site_deploy", loader)
    helper = importlib.util.module_from_spec(spec)
    loader.exec_module(helper)
    try:
        headers, _ = helper.parse_site_headers((REPO / "site" / "headers").read_bytes())
    except (OSError, helper.Refused) as exc:
        raise InstrumentFailure(f"site/headers could not be used ({exc})") from None
    return headers


class Handler(http.server.SimpleHTTPRequestHandler):
    """Static files from the served directory, every answer with `extra_headers`; HTML gets the probe
    first in its <head>; every answer is recorded."""
    served, extra_headers = [], []

    def end_headers(self):
        for name, value in self.extra_headers:
            self.send_header(name, value)
        super().end_headers()

    def log_message(self, *args):
        pass

    def log_request(self, code="-", size="-"):
        Handler.served.append((self.path.split("?", 1)[0], int(code) if str(code).isdigit() else 0))

    def send_head(self):
        if self.path.split("?", 1)[0] == "/__aip_probe.js":
            self.send_response(200)
            self.send_header("Content-Type", "text/javascript; charset=utf-8")
            self.send_header("Content-Length", str(len(PROBE_JS)))
            self.end_headers()
            return io.BytesIO(PROBE_JS)
        path = Path(self.translate_path(self.path))
        if path.is_dir():
            path = path / "index.html"
        if path.suffix != ".html" or not path.is_file():
            return super().send_head()
        body = path.read_bytes()
        if b"<head>" not in body:
            raise InstrumentFailure(f"{self.path}: no <head> to put the probe in")
        body = body.replace(b"<head>", b"<head>" + PROBE_TAG, 1)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        return io.BytesIO(body)


def serve(directory, headers=()):
    handler = type("ServingHandler", (Handler,), {"extra_headers": list(headers)})
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(handler, directory=str(directory)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


def chrome_binary():
    for candidate in (os.environ.get("CHROME"), "google-chrome", "google-chrome-stable", "chromium", "chromium-browser"):
        if candidate and shutil.which(candidate):
            return shutil.which(candidate)
    return None


def load(chrome, url, work, extra=()):
    """Load one page. Returns a dict: page-initiated requests, cookie headers, probe, title, cookie rows, served."""
    log, profile = work / "net.json", work / "profile"
    shutil.rmtree(profile, ignore_errors=True)
    log.unlink(missing_ok=True)
    Handler.served = []
    run = subprocess.run([chrome, *CHROME_FLAGS, *extra, f"--user-data-dir={profile}", f"--log-net-log={log}",
                          "--dump-dom", url], capture_output=True, text=True, timeout=120, check=False)
    if run.returncode != 0:
        raise InstrumentFailure(f"{url}: Chrome exited with status {run.returncode}")
    return collect(url, run.stdout, log, profile)


class Pipe:
    """Chrome's DevTools protocol over --remote-debugging-pipe: commands on fd 3, replies on fd 4,
    each a JSON message ended by a NUL byte. Every wait is bounded: a browser that stays alive but
    never answers makes a call fail at its deadline, and closing ends the process within a bound."""

    def __init__(self, chrome, flags):
        cmd_r, self.write = os.pipe()
        self.read, res_w = os.pipe()
        # The child's ends move to descriptors 10 and up before the launch, so the redirections
        # below never read from or close 3 or 4, whatever numbers os.pipe() returned.
        cmd_r, res_w = (Pipe._high(fd) for fd in (cmd_r, res_w))
        os.set_blocking(self.write, False)
        os.set_blocking(self.read, False)
        self.buffer, self.next_id = b"", 0
        # The child's fds 3 and 4 are set by explicit redirections in bash (multi-digit fds) that then execs the
        # browser: no Python code runs in the forked child (no preexec_fn).
        shell = f"exec 3<&{cmd_r} 4>&{res_w} {cmd_r}<&- {res_w}>&- \"$@\""
        self.proc = subprocess.Popen(["/bin/bash", "-c", shell, "bash", chrome, *flags, "--remote-debugging-pipe",
                                      "about:blank"], pass_fds=(cmd_r, res_w),
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.close(cmd_r)
        os.close(res_w)

    @staticmethod
    def _high(fd):
        high = fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 10)
        os.close(fd)
        return high

    def call(self, method, params=None, session=None, timeout=30):
        deadline = time.monotonic() + timeout
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        pending = json.dumps(message).encode() + b"\0"
        while pending:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([], [self.write], [], left)[1]:
                raise InstrumentFailure(f"DevTools {method}: the browser did not take the command in {timeout} s")
            try:
                pending = pending[os.write(self.write, pending):]
            except BlockingIOError:
                continue
            except BrokenPipeError:
                raise InstrumentFailure(f"DevTools {method}: the browser closed its end") from None
        while True:
            while b"\0" in self.buffer:
                raw, self.buffer = self.buffer.split(b"\0", 1)
                reply = json.loads(raw)
                if reply.get("id") == self.next_id:
                    if "error" in reply:
                        raise InstrumentFailure(f"DevTools {method}: {reply['error'].get('message')}")
                    return reply.get("result", {})
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([self.read], [], [], left)[0]:
                raise InstrumentFailure(f"DevTools {method}: no reply in {timeout} s")
            try:
                chunk = os.read(self.read, 65536)
            except BlockingIOError:
                continue
            if not chunk:
                raise InstrumentFailure(f"DevTools {method}: the browser closed its end")
            self.buffer += chunk

    def close(self, grace=10):
        """Ask the browser to close; whatever happens, the process is gone within about 2 * grace s."""
        try:
            self.call("Browser.close", timeout=grace)
        except (InstrumentFailure, OSError):
            pass
        try:
            self.proc.wait(timeout=grace)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=grace)
        finally:
            os.close(self.write)
            os.close(self.read)


def load_viewport(chrome, url, work, width, height=844):
    """Load one page in a phone viewport of `width` CSS pixels (DevTools device emulation), with the
    same network log, probe and cookie database as `load`."""
    log, profile = work / "net.json", work / "profile"
    shutil.rmtree(profile, ignore_errors=True)
    log.unlink(missing_ok=True)
    Handler.served = []
    flags = [f for f in CHROME_FLAGS if not f.startswith("--virtual-time-budget")]
    pipe = Pipe(chrome, [*flags, f"--user-data-dir={profile}", f"--log-net-log={log}"])
    try:
        target = pipe.call("Target.createTarget", {"url": "about:blank"})["targetId"]
        session = pipe.call("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
        pipe.call("Emulation.setDeviceMetricsOverride",
                  {"width": width, "height": height, "deviceScaleFactor": 2, "mobile": True}, session)
        pipe.call("Page.navigate", {"url": url}, session)
        dom, deadline = "", time.monotonic() + 40
        while time.monotonic() < deadline:
            time.sleep(0.5)
            done = pipe.call("Runtime.evaluate", {"expression": "document.documentElement.hasAttribute('data-aip-probe')",
                                                  "returnByValue": True}, session)
            if done.get("result", {}).get("value") is True:
                dom = pipe.call("Runtime.evaluate", {"expression": "document.documentElement.outerHTML",
                                                     "returnByValue": True}, session)["result"]["value"]
                break
    finally:
        pipe.close()
    return collect(url, dom, log, profile)


def collect(url, dom, log, profile):
    """Everything a load produced: the network log, the rendered DOM and the cookie database."""
    try:
        data = json.loads(log.read_text())
        start_job = data["constants"]["logEventTypes"]["URL_REQUEST_START_JOB"]
    except (OSError, ValueError, KeyError) as exc:
        raise InstrumentFailure(f"{url}: Chrome's network log is missing or incomplete ({exc.__class__.__name__})") from None
    requests, cookie_headers = [], []
    for event in data.get("events", []):
        params = event.get("params") or {}
        if event.get("type") == start_job and isinstance(params.get("url"), str):
            initiator = params.get("initiator")
            if initiator and initiator != "not an origin":
                requests.append(params["url"])
        for header in params.get("headers", []) if isinstance(params.get("headers"), list) else []:
            if isinstance(header, str) and header.lower().startswith(("set-cookie:", "cookie:")):
                cookie_headers.append(header.split(":", 1)[0])
    probe = PROBE_RE.search(dom)
    title = TITLE_RE.search(dom)
    rows = []
    db = profile / "Default" / "Cookies"
    if db.exists():
        with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as con:
            rows = [name for (name,) in con.execute("SELECT name FROM cookies")]
    return {"requests": requests, "cookie_headers": cookie_headers,
            "probe": json.loads(html.unescape(probe.group(1))) if probe else None,
            "title": html.unescape(title.group(1)).strip() if title else None,
            "cookie_rows": rows, "served": list(Handler.served), "dom": dom}


def page_problems(label, path, url, got, origin, expected_title):
    """Every assertion an ordinary page load must pass."""
    problems = []
    if (path, 200) not in got["served"]:
        problems.append(f"{label}: the page itself was not served with 200")
    if not expected_title or got["title"] != html.unescape(expected_title.group(1)).strip():
        problems.append(f"{label}: the rendered page does not carry its own title")
    if not got["probe"] or got["probe"].get("href") != url:
        problems.append(f"{label}: the probe did not run on this page, so the load is not proven")
    else:
        if got["probe"]["cookie"]:
            problems.append(f"{label}: document.cookie is not empty")
        for violation in got["probe"].get("csp", []):
            problems.append(f"{label}: Content-Security-Policy violation: {violation}")
        sw, iw = got["probe"].get("sw"), got["probe"].get("iw")
        if not isinstance(sw, int) or not isinstance(iw, int) or sw > iw:
            problems.append(f"{label}: the page is wider than the window ({sw} > {iw}): it scrolls sideways")
    for outside in foreign(got["requests"], origin):
        problems.append(f"{label}: requested {outside}")
    for served, code in got["served"]:
        if code != 200 and served != "/favicon.ico":
            problems.append(f"{label}: {served} answered {code}")
    if got["cookie_headers"]:
        problems.append(f"{label}: cookie header(s) seen: {', '.join(sorted(set(got['cookie_headers'])))}")
    if got["cookie_rows"]:
        problems.append(f"{label}: {len(got['cookie_rows'])} cookie(s) in the browser's cookie database")
    return problems


def check_docs_search(chrome, origin, work, dist):
    """Where a page carries the docs search, a seeded search (/docs/#q=relay: the words stay in the
    fragment, never in a request) must pass every ordinary page assertion, fetch the same-origin
    index and render results linking into the docs."""
    if not (dist / "docs" / "index.html").is_file() or b"data-docs-search" not in (dist / "docs" / "index.html").read_bytes():
        return []
    if not (dist / "docs" / "search.json").is_file():
        return ["docs search: the page has a search box but the build has no /docs/search.json"]
    url = origin + "/docs/#q=relay"
    got = load(chrome, url, work)
    problems = page_problems("docs search", "/docs/", url, got, origin,
                             TITLE_RE.search((dist / "docs" / "index.html").read_text()))
    if any("q=relay" in s for s, _ in got["served"]) or any("q=relay" in u for u in got["requests"]):
        problems.append("docs search: the search words were sent in a request")
    if ("/docs/search.json", 200) not in got["served"]:
        problems.append("docs search: the same-origin index /docs/search.json was not fetched")
    if not re.search(r'<ol class="results[^"]*"[^>]*>\s*<li><a href="/docs/', got["dom"]):
        problems.append("docs search: /docs/#q=relay rendered no results")
    return problems


def scene_problems(label, got, motion, step=None):
    """The home page's sky scene drew, in the expected motion mode (and at the expected phase)."""
    hero = (got["probe"] or {}).get("hero")
    if not hero:
        return [f"{label}: no sky scene on the home page"]
    problems = []
    if hero.get("ready") != "true":
        problems.append(f"{label}: the sky scene did not draw")
    if hero.get("motion") != motion:
        problems.append(f"{label}: the sky scene ran with motion {hero.get('motion')!r}, expected {motion!r}")
    if step and hero.get("step") != step:
        problems.append(f"{label}: the still frame shows phase {hero.get('step')!r}, expected {step!r}")
    if hero.get("live") is not True:
        problems.append(f"{label}: the story did not switch to the scene after it drew")
    return problems


def chosen_example_problems(label, got):
    """With the scene still (reduced motion) or absent (no WebGL), the second example, chosen
    with its button before the scene loaded, must be on screen in words once the page has
    settled: all three steps, the answer included."""
    hero = (got["probe"] or {}).get("hero") or {}
    text = hero.get("text") or ""
    if "invoice amount" not in text or "120 euros" not in text or "approves" not in text:
        return [f"{label}: the second example, chosen with its button, is not readable on screen ({text[:120]!r})"]
    return []


def static_steps_problems(label, got):
    """Without WebGL the scene cannot start: the story stays static, all cards visible."""
    hero = (got["probe"] or {}).get("hero")
    if not hero:
        return [f"{label}: no sky scene on the home page"]
    problems = []
    if hero.get("ready") == "true" or hero.get("live") is not False:
        problems.append(f"{label}: the story switched to the scene although it could not start")
    if hero.get("caps") != STEPS:
        problems.append(f"{label}: {hero.get('caps')} of the {STEPS} story cards are visible")
    return problems


def check_home_variants(chrome, origin, work, dist):
    """The home page in a 390 px phone viewport, with reduced motion and without WebGL: every
    ordinary assertion, plus what the scene must do in each."""
    if b'class="ether' not in (dist / "index.html").read_bytes():
        return []
    title = TITLE_RE.search((dist / "index.html").read_text())
    url = origin + "/"
    problems = []

    label = f"index.html at {PHONE_WIDTH} px"
    got = load_viewport(chrome, url, work, PHONE_WIDTH)
    iw = (got["probe"] or {}).get("iw")
    if iw != PHONE_WIDTH:
        problems.append(f"{label}: the page's own width was {iw} px, not {PHONE_WIDTH}: something wider than the "
                        f"phone widened it, or the viewport was not applied")
    problems += page_problems(label, "/", url, got, origin, title)
    problems += scene_problems(label, got, "full")

    label = "index.html with reduced motion"
    got = load(chrome, url, work, REDUCED)
    problems += page_problems(label, "/", url, got, origin, title)
    problems += scene_problems(label, got, "reduced", STILL_STEP)
    problems += chosen_example_problems(label, got)

    label = "index.html without WebGL"
    got = load(chrome, url, work, NO_WEBGL)
    problems += page_problems(label, "/", url, got, origin, title)
    problems += static_steps_problems(label, got)
    problems += chosen_example_problems(label, got)

    if not problems:
        print(f"site browser check: home page at {PHONE_WIDTH} px and with reduced motion: scene drawn, no sideways "
              f"scroll; with reduced motion and without WebGL: the second example readable through its button, "
              f"all {STEPS} story cards visible, the story static without WebGL")
    return problems


def foreign(requests, origin):
    return sorted({url for url in requests if not url.startswith(origin + "/") and url != origin})


def run_control(chrome, work):
    control = work / "control"
    control.mkdir()
    (control / "index.html").write_text(
        "<!doctype html><html><head><title>aip control</title></head><body>"
        '<img src="https://example.com/control.png"><img src="http://192.0.2.10/control-ip.png">'
        "<script>document.cookie = 'aip_session=1; path=/'; document.cookie = 'aip_persist=1; max-age=3600; path=/';"
        "setTimeout(() => fetch('https://example.org/control').catch(() => {}), 800)</script>"
        "</body></html>")
    server, origin = serve(control)
    try:
        got = load(chrome, origin + "/index.html", work)
    finally:
        server.shutdown()
    expected = {"https://example.com/control.png", "http://192.0.2.10/control-ip.png", "https://example.org/control"}
    missing = []
    if not expected <= set(foreign(got["requests"], origin)):
        missing.append(f"outside requests ({foreign(got['requests'], origin)})")
    if not got["probe"] or "aip_session=1" not in got["probe"]["cookie"]:
        missing.append("script-set cookies in document.cookie")
    if "aip_persist" not in got["cookie_rows"]:
        missing.append("the persistent cookie in the profile's cookie database")
    if got["title"] != "aip control" or ("/index.html", 200) not in got["served"]:
        missing.append("a successful load of the control page")
    if missing:
        raise InstrumentFailure("the control page's " + "; ".join(missing) + " were not observed")
    print("site browser check: control page: 3 outside requests attempted (host names and an IP address) "
          "and observed, session and persistent cookies observed")


def run_csp_control(chrome, work, headers):
    """A page served with the site's headers that breaks its policy with an inline script: the
    probe must report the violation, or the check cannot see violations on the site."""
    control = work / "csp-control"
    control.mkdir()
    (control / "index.html").write_text(
        "<!doctype html><html><head><title>aip csp control</title></head><body>"
        "<script>document.title = 'inline script ran'</script></body></html>")
    server, origin = serve(control, headers)
    try:
        got = load(chrome, origin + "/index.html", work)
    finally:
        server.shutdown()
    if got["title"] != "aip csp control" or not got["probe"] or not any(
            v.startswith("script-src") for v in got["probe"].get("csp", [])):
        raise InstrumentFailure("the CSP control page's inline script was not blocked and reported")
    print("site browser check: CSP control page: an inline script was blocked by the site's headers and reported")


def main():
    args = sys.argv[1:]
    with_headers = not (args and args[0] == "--no-site-headers")
    args = args if with_headers else args[1:]
    if len(args) != 1:
        print("usage: site-browser-check.py [--no-site-headers] DIST_DIR", file=sys.stderr)
        return 2
    dist = Path(args[0]).resolve()
    chrome = chrome_binary()
    pages = sorted(p.relative_to(dist).as_posix() for p in dist.rglob("*.html")) if dist.is_dir() else []
    problems, total = [], 0
    try:
        if not chrome:
            raise InstrumentFailure("no Chrome or Chromium found (set CHROME)")
        if not pages:
            raise InstrumentFailure(f"no pages in {dist}")
        check_boundary()
        print("site browser check: running in a network namespace with loopback only; outside addresses unreachable")
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            run_control(chrome, work)
            headers = site_headers() if with_headers else []
            if with_headers:
                run_csp_control(chrome, work, headers)
            server, origin = serve(dist, headers)
            try:
                for page in pages:
                    path = "/" + page
                    expected_title = TITLE_RE.search((dist / page).read_text())
                    got = load(chrome, origin + path, work)
                    total += len(got["requests"])
                    problems += page_problems(page, path, origin + path, got, origin, expected_title)
                    if page == "index.html":
                        if not any(HOME_SCENE in u for u in got["requests"]):
                            problems.append("index.html: the deferred scene code was not loaded, so late requests were not observed")
                        problems += scene_problems("index.html", got, "full")
                    source = (dist / page).read_bytes()
                    if b"data-docs-search" in source and re.search(rb"<pre[^>]*>\s*<code", source):
                        copy = (got["probe"] or {}).get("copy") or {}
                        if not copy.get("expected") or copy.get("copied") != copy.get("expected"):
                            problems.append(f"{page}: clicking a copy button did not copy exactly that code block's text")
                problems += check_docs_search(chrome, origin, work, dist)
                problems += check_home_variants(chrome, origin, work, dist)
            finally:
                server.shutdown()
    except InstrumentFailure as exc:
        print(f"site browser check FAILED (instrument): {exc}", file=sys.stderr)
        return 2
    if problems:
        print("site browser check FAILED:\n- " + "\n- ".join(problems), file=sys.stderr)
        return 1
    print(f"site browser check: {len(pages)} page(s), each served with 200 and rendered with its own title; "
          f"{total} request(s) initiated by pages, all to the local server and answered 200; deferred home page "
          f"code loaded and its scene drawn (also at 390 px, and as a still frame with reduced motion; without WebGL the static steps stay); no page wider "
          f"than its window; no cookie headers, empty document.cookie and no stored cookie on every page; served with "
          f"the site's {len(headers)} header(s), no Content-Security-Policy violation")
    return 0


if __name__ == "__main__":
    sys.exit(main())
