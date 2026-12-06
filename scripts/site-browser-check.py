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

Accessibility, on every page (through the DevTools protocol, at 1280 x 900; over a gradient,
contrast is measured from a screenshot of the backgrounds with the page's text made transparent, and
must hold behind 95% of the area of the text's own line boxes): every image has an
alt attribute and every SVG or canvas is hidden from assistive technology or is role="img" with a
name; headings start at h1 and never skip a level; text meets WCAG AA contrast (4.5:1, or 3:1 for
large text) against the CSS backgrounds behind it, under both the light and the dark colour-scheme
preference; every control has an accessible name; Tab from the top reaches every control, each
showing a focus indicator with at least 3:1 contrast. On the home page, the hero's controls are
operated with real key presses (Pause with Enter, the examples with Enter and Space, Pause again
with Space): each press must arrive as a click and set or flip its aria-pressed. A control page
with one planted fault of each kind must have each reported.

Before the site, the same instrument runs on a synthetic control page that requests an
image by host name, an image by IP address, makes a delayed fetch, and sets a session and a
persistent cookie; if the check does not catch all of them, it fails as an instrument
failure, so a broken instrument cannot pass the site.

Usage: loopback-only.sh site-browser-check.py [--no-site-headers] DIST_DIR   (CHROME overrides the browser)
--no-site-headers serves without the site's headers; only the instrument's own negative controls
(site-browser-check-test.py) use it, so a blocked request still shows as the request it was.
Exit 0 clean, 1 findings, 2 the instrument could not run or failed its control.
"""
import base64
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
import zlib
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
# The accessibility audit, evaluated in each page through the DevTools protocol (so the site's
# Content-Security-Policy does not apply to it and nothing is added to the page): window.__aip
# gets audit() (images, headings, contrast, names), tabbable() (every control a keyboard user
# should reach, each marked with data-aip-k) and focus() (the focused control and its indicator).
# Colours are normalised through a 1x1 canvas, so any CSS colour syntax is read as sRGB.
# Contrast is measured against the CSS backgrounds behind the text (each gradient stop is a
# candidate and the worst one counts; opacity is applied), not against canvas pixels; text over a
# background image is reported as unmeasured, never passed.
A11Y_LIB = r"""(() => {
const cv = document.createElement('canvas'); cv.width = cv.height = 1;
const cx = cv.getContext('2d', {willReadFrequently: true});
function rgba(c) {
  if (!c || c === 'transparent') return [0, 0, 0, 0];
  cx.clearRect(0, 0, 1, 1); cx.fillStyle = '#000'; cx.fillStyle = c; cx.fillRect(0, 0, 1, 1);
  const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255];
}
const over = (f, b) => [0, 1, 2].map(i => f[i] * f[3] + b[i] * (1 - f[3])).concat([1]);
function lum(c) {
  return [0, 1, 2].map(i => { const v = c[i] / 255; return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); })
    .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
}
const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
const STOP = /(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\([^()]*\)|#[0-9a-fA-F]{3,8}\b/g;
// The possible opaque colours behind an element, from its own background up to the page.
function backdrop(e) {
  backdrop.gradient = false;
  const chain = [];
  for (let n = e; n && n.nodeType === 1; n = n.parentElement) chain.push(n);
  let cands = [[255, 255, 255, 1]];
  for (const n of chain.reverse()) {
    const s = getComputedStyle(n);
    const bg = rgba(s.backgroundColor);
    if (bg[3] > 0) cands = cands.map(c => over(bg, c));
    const img = s.backgroundImage;
    if (img && img !== 'none') {
      if (/url\(/.test(img)) return null;
      const all = (img.match(STOP) || []).map(rgba), stops = all.filter(c => c[3] > 0);
      // What is under the gradient shows through only where a stop is not opaque.
      const through = !all.length || all.some(c => c[3] < 1);
      if (stops.length) { backdrop.gradient = true; cands = cands.flatMap(c => (through ? [c] : []).concat(stops.map(st => over(st, c)))); }
    }
    const seen = new Set(); cands = cands.filter(c => { const k = c.slice(0, 3).map(Math.round).join(); return seen.has(k) ? false : seen.add(k); }).slice(0, 24);
  }
  return cands;
}
// A rectangle in page coordinates (independent of the scroll position).
const box = (r, pad) => [r.left + scrollX - pad, r.top + scrollY - pad, r.width + 2 * pad, r.height + 2 * pad];
const visible = e => { const s = getComputedStyle(e); if (s.display === 'none' || s.visibility !== 'visible') return false;
  const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0; };
const hiddenAT = e => !!e.closest('[aria-hidden="true"]');
function desc(e) {
  let d = e.tagName.toLowerCase();
  if (e.id) d += '#' + e.id; else if (e.classList.length) d += '.' + [...e.classList].slice(0, 2).join('.');
  const t = (e.getAttribute('aria-label') || e.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 40);
  return t ? d + ' "' + t + '"' : d;
}
function textName(e) {
  let t = '';
  for (const n of e.childNodes) {
    if (n.nodeType === 3) t += n.textContent;
    else if (n.nodeType === 1) {
      if (n.getAttribute('aria-hidden') === 'true' || getComputedStyle(n).display === 'none') continue;
      const tag = n.tagName.toLowerCase();
      if (tag === 'img') t += ' ' + (n.getAttribute('alt') || '');
      else if (tag === 'svg') t += ' ' + (n.getAttribute('aria-label') || (n.querySelector('title') || {}).textContent || '');
      else t += ' ' + ((n.getAttribute('aria-label') || '').trim() || textName(n));
    }
  }
  return t.replace(/\s+/g, ' ').trim();
}
function accName(e) {
  const lb = e.getAttribute('aria-labelledby');
  if (lb) { const t = lb.split(/\s+/).map(id => (document.getElementById(id) || {}).textContent || '').join(' ').trim(); if (t) return t; }
  const al = (e.getAttribute('aria-label') || '').trim(); if (al) return al;
  if (e.labels && e.labels.length) { const t = [...e.labels].map(l => l.textContent).join(' ').trim(); if (t) return t; }
  if (/^(submit|button|reset)$/.test(e.type || '') && e.value) return e.value;
  return textName(e) || (e.getAttribute('title') || '').trim();
}
const CONTROLS = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=tab],' +
  '[role=checkbox],[role=switch],[role=menuitem],[tabindex]:not([tabindex="-1"])';
function tabbable() {
  const list = [...document.querySelectorAll(CONTROLS)].filter(e => !e.disabled && e.tabIndex >= 0 && visible(e) && !e.closest('[inert]'));
  list.forEach((e, i) => { e.dataset.aipK = String(i); });
  return list.map(desc);
}
function audit(contrastOnly) {
  const out = {images: [], headings: [], contrast: [], names: [], samples: [], measured: 0, unmeasured: 0};
  if (!contrastOnly) {
    for (const img of document.querySelectorAll('img'))
      if (!img.hasAttribute('alt') && !hiddenAT(img)) out.images.push(desc(img) + ': no alt attribute');
    for (const g of document.querySelectorAll('svg, canvas')) {
      if ((g.parentElement && g.parentElement.closest('svg')) || hiddenAT(g)) continue;
      const role = g.getAttribute('role');
      const named = (g.getAttribute('aria-label') || '').trim() || g.getAttribute('aria-labelledby') ||
        (g.tagName.toLowerCase() === 'svg' && ((g.querySelector(':scope > title') || {}).textContent || '').trim());
      if (role === 'presentation' || role === 'none' || (role === 'img' && named)) continue;
      out.images.push(desc(g) + ': neither aria-hidden nor role="img" with a name');
    }
    const hs = [...document.querySelectorAll('h1,h2,h3,h4,h5,h6,[role="heading"]')]
      .filter(h => getComputedStyle(h).display !== 'none' && !hiddenAT(h));
    let prev = 0;
    for (const h of hs) {
      const lvl = h.getAttribute('role') === 'heading' ? parseInt(h.getAttribute('aria-level') || '2', 10) : parseInt(h.tagName[1], 10);
      if (!prev && lvl !== 1) out.headings.push('the first heading is h' + lvl + ': ' + desc(h));
      else if (prev && lvl > prev + 1) out.headings.push('h' + prev + ' is followed by h' + lvl + ': ' + desc(h));
      prev = lvl;
    }
    if (!hs.length) out.headings.push('the page has no heading');
    for (const c of document.querySelectorAll(CONTROLS))
      if (visible(c) && !hiddenAT(c) && !accName(c)) out.names.push(desc(c) + ': no accessible name');
  }
  for (const e of document.body.querySelectorAll('*')) {
    if (/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE)$/.test(e.tagName) || e.closest('svg')) continue;
    if (![...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())) continue;
    if (!visible(e) || e.closest(':disabled')) continue;
    const r = e.getBoundingClientRect();
    if (r.width <= 1 || r.height <= 1 || r.right <= 0) continue;  // visually hidden or parked off screen
    let op = 1; for (let n = e; n && n.nodeType === 1; n = n.parentElement) op *= parseFloat(getComputedStyle(n).opacity);
    if (op < 0.05) continue;
    const s = getComputedStyle(e), fg = rgba(s.color); fg[3] *= op;
    const bgs = backdrop(e);
    if (!bgs) { out.unmeasured++; out.contrast.push(desc(e) + ': text over a background image, contrast not measurable'); continue; }
    const size = parseFloat(s.fontSize), weight = parseInt(s.fontWeight, 10) || 400;
    const need = size >= 24 || (size >= 18.66 && weight >= 700) ? 3 : 4.5;
    out.measured++;
    // Over a gradient, what is behind the text depends on where it sits: measured from pixels.
    if (backdrop.gradient) {
      // Only behind the text itself: the line boxes of the element's own text, not its padding,
      // border or rounded corners.
      const areas = [];
      for (const n of e.childNodes) {
        if (n.nodeType !== 3 || !n.textContent.trim()) continue;
        const rg = document.createRange(); rg.selectNodeContents(n);
        for (const q of rg.getClientRects()) if (q.width > 0 && q.height > 0) areas.push(box(q, 0));
      }
      out.samples.push({desc: desc(e), areas, color: fg, need, inner: null}); continue;
    }
    const worst = Math.min(...bgs.map(b => ratio(over(fg, b), b)));
    if (worst < need - 0.005) out.contrast.push(desc(e) + ': ' + worst.toFixed(2) + ':1, needs ' + need + ':1');
  }
  return out;
}
function focus() {
  const e = document.activeElement;
  if (!e || e === document.body || e === document.documentElement) return {body: true};
  const s = getComputedStyle(e);
  // The indicator's colours: the outline's, and a box-shadow ring's. A two-tone indicator (a light
  // outline with a dark halo) passes when either colour has the contrast.
  const colors = [];
  const outlined = s.outlineStyle !== 'none' && (s.outlineStyle === 'auto' || parseFloat(s.outlineWidth) > 0);
  if (outlined) colors.push(s.outlineColor);
  if (s.boxShadow && s.boxShadow !== 'none') { const c = (s.boxShadow.match(STOP) || [null])[0]; if (c) colors.push(c); }
  let worst = null, sample = null;
  if (colors.length) {
    const bgs = backdrop(e.parentElement || e), cs = colors.map(rgba);
    if (backdrop.gradient) {
      // The band around the element, measured from pixels.
      const r = e.getBoundingClientRect(), off = Math.max(parseFloat(s.outlineOffset) || 0, 0);
      const w = outlined ? Math.max(parseFloat(s.outlineWidth) || 1, 1) : 3;
      const shadow = colors.length > 1 || !outlined;
      sample = {desc: desc(e), areas: [box(r, off + w)], inner: box(r, shadow ? 0 : off), colors: cs, need: 3};
    } else if (bgs) worst = Math.max(...cs.map(c => Math.min(...bgs.map(b => ratio(over(c, b), b)))));
  }
  return {k: e.dataset.aipK || null, desc: desc(e), ring: colors.length > 0, ratio: worst, sample};
}
// For a screenshot of the backgrounds alone: every text made transparent (inline, so the page's
// Content-Security-Policy allows it), then restored.
const hidden = [];
function hideText() {
  for (const e of document.querySelectorAll('body, body *')) {
    hidden.push([e, e.style.getPropertyValue('color'), e.style.getPropertyPriority('color'),
                 e.style.getPropertyValue('-webkit-text-fill-color'), e.style.getPropertyValue('text-shadow')]);
    e.style.setProperty('color', 'transparent', 'important');
    e.style.setProperty('-webkit-text-fill-color', 'transparent', 'important');
    e.style.setProperty('text-shadow', 'none', 'important');
  }
  if (document.activeElement) document.activeElement.blur();
  return true;
}
function showText() {
  for (const [e, c, p, f, t] of hidden.splice(0)) {
    e.style.setProperty('color', c, p); e.style.setProperty('-webkit-text-fill-color', f); e.style.setProperty('text-shadow', t);
  }
  return true;
}
window.__aip = {audit, tabbable, focus, hideText, showText, ratio, over};
return true;
})()"""
A11Y_CATEGORIES = ("images", "headings", "contrast", "names", "focus", "keyboard")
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


A11Y_VIEWPORT = {"width": 1280, "height": 900, "deviceScaleFactor": 1, "mobile": False}
TAB, ENTER, SPACE = ("Tab", "Tab", 9, None), ("Enter", "Enter", 13, "\r"), (" ", "Space", 32, " ")
HERO_BUTTONS = ("[...document.querySelectorAll('.ether button, .ether [role=button]')]"
                ".filter(b => !b.hidden && getComputedStyle(b).display !== 'none')"
                ".map(b => ({k: b.dataset.aipK || null, pause: b.classList.contains('pause'),"
                " pressed: b.getAttribute('aria-pressed'), name: b.textContent.trim()}))")
CLICKS = ("window.__aipClicks = []; document.addEventListener('click', e => { const b = e.target.closest &&"
          " e.target.closest('button, [role=button]'); if (b) window.__aipClicks.push(b.dataset.aipK || null); }, true); true")


def evaluate(pipe, session, expression, label):
    reply = pipe.call("Runtime.evaluate", {"expression": expression, "returnByValue": True}, session)
    if "exceptionDetails" in reply:
        detail = reply["exceptionDetails"]
        raise InstrumentFailure(f"{label}: the accessibility pass failed in the page: {detail.get('text')} "
                                f"{((detail.get('exception') or {}).get('description') or '')[:200]}")
    return reply.get("result", {}).get("value")


def press(pipe, session, key):
    """A real key press through the browser's input pipeline (not a synthetic DOM event)."""
    name, code, vk, text = key
    base = {"key": name, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk}
    pipe.call("Input.dispatchKeyEvent", {"type": "keyDown", **base, **({"text": text, "unmodifiedText": text} if text else {})},
              session)
    pipe.call("Input.dispatchKeyEvent", {"type": "keyUp", **base}, session)


def wait_for(pipe, session, expression, label, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if evaluate(pipe, session, expression, label) is True:
            return True
        time.sleep(0.25)
    return False


def png_pixels(data):
    """An 8-bit, non-interlaced RGB or RGBA PNG (as Chrome's screenshots are): width, height,
    bytes per pixel and the unfiltered pixel rows. Anything else is an instrument failure."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise InstrumentFailure("the screenshot is not a PNG")
    pos, idat, header = 8, bytearray(), None
    while pos + 8 <= len(data):
        length, kind = int.from_bytes(data[pos:pos + 4], "big"), data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            header = body
        elif kind == b"IDAT":
            idat += body
    if not header or header[8] != 8 or header[9] not in (2, 6) or header[12] != 0:
        raise InstrumentFailure("the screenshot is not an 8-bit, non-interlaced RGB or RGBA PNG")
    width, height = int.from_bytes(header[0:4], "big"), int.from_bytes(header[4:8], "big")
    bpp = 4 if header[9] == 6 else 3
    raw, stride = zlib.decompress(bytes(idat)), width * bpp
    out, prev, i = bytearray(height * stride), bytearray(stride), 0
    for y in range(height):
        kind, line = raw[i], bytearray(raw[i + 1:i + 1 + stride])
        i += 1 + stride
        if kind == 1:
            for x in range(bpp, stride):
                line[x] = (line[x] + line[x - bpp]) & 255
        elif kind == 2:
            line = bytearray((a + b) & 255 for a, b in zip(line, prev))
        elif kind == 3:
            for x in range(stride):
                line[x] = (line[x] + (((line[x - bpp] if x >= bpp else 0) + prev[x]) >> 1)) & 255
        elif kind == 4:
            for x in range(stride):
                a, b, c = (line[x - bpp] if x >= bpp else 0), prev[x], (prev[x - bpp] if x >= bpp else 0)
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        elif kind != 0:
            raise InstrumentFailure(f"the screenshot has an unknown PNG filter {kind}")
        out[y * stride:(y + 1) * stride] = line
        prev = line
    return width, height, bpp, out


def contrast_ratio(a, b):
    def lum(c):
        lin = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in (x / 255 for x in c[:3])]
        return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
    x, y = lum(a), lum(b)
    return (max(x, y) + 0.05) / (min(x, y) + 0.05)


def pixel_contrast(pipe, session, label, samples):
    """Contrast of text (or a focus ring) over a gradient, from the pixels behind it: the page's
    text is made transparent, the region holding the samples is captured once, and each sample's
    colour is composited over every (sampled) pixel of its area. A sample passes when 95% of
    those pixels give at least the needed ratio. Returns (description, ratio, needed) failures."""
    areas = [a for s in samples for a in s["areas"]]
    if not areas:
        return [(s["desc"], None, s["need"]) for s in samples]
    x0 = max(0, int(min(a[0] for a in areas)))
    y0 = max(0, int(min(a[1] for a in areas)))
    x1 = int(max(a[0] + a[2] for a in areas)) + 1
    y1 = int(max(a[1] + a[3] for a in areas)) + 1
    evaluate(pipe, session, "window.__aip.hideText()", label)
    try:
        time.sleep(0.2)
        shot = pipe.call("Page.captureScreenshot", {"format": "png", "captureBeyondViewport": True,
                                                     "clip": {"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0,
                                                              "scale": 1}}, session, timeout=60)
    finally:
        evaluate(pipe, session, "window.__aip.showText()", label)
    width, height, bpp, px = png_pixels(base64.b64decode(shot["data"]))
    failures = []
    for sample in samples:
        inner = sample.get("inner")
        best = sample_worst(px, width, height, bpp, x0, y0, sample["areas"], inner,
                            sample.get("colors") or [sample["color"]])
        if best is None:
            failures.append((sample["desc"], None, sample["need"]))
        elif best < sample["need"] - 0.005:
            failures.append((sample["desc"], best, sample["need"]))
    return failures


def sample_worst(px, width, height, bpp, x0, y0, areas, inner, colors):
    """The ratio that 95% of the sampled pixels of `areas` (less `inner`) reach. At each pixel the
    best of `colors` counts: a two-tone indicator shows wherever one of its colours stands out."""
    values = []
    for x, y, w, h in areas:
        step = max(1, int(((w * h) / 2500) ** 0.5))
        for py in range(int(y), int(y + h), step):
            for px_ in range(int(x), int(x + w), step):
                if inner and inner[0] <= px_ < inner[0] + inner[2] and inner[1] <= py < inner[1] + inner[3]:
                    continue
                ix, iy = px_ - x0, py - y0
                if not (0 <= ix < width and 0 <= iy < height):
                    continue
                o = (iy * width + ix) * bpp
                bg = px[o:o + 3]
                values.append(max(contrast_ratio([fg[i] * fg[3] + bg[i] * (1 - fg[3]) for i in range(3)], bg)
                                  for fg in colors))
    if not values:
        return None
    values.sort()
    return values[int(len(values) * 0.05)]


def a11y_page(pipe, session, url, label, hero):
    """One page's accessibility findings, by category, and what was measured."""
    found = {c: [] for c in A11Y_CATEGORIES}
    pipe.call("Emulation.setEmulatedMedia", {"features": [{"name": "prefers-color-scheme", "value": "light"}]}, session)
    # The old document carries a marker; the new one is loaded when it has none and is complete.
    evaluate(pipe, session, "window.__aipOld = true", label)
    pipe.call("Page.navigate", {"url": url}, session)
    if not wait_for(pipe, session, "!window.__aipOld && document.readyState === 'complete'", label, 40):
        raise InstrumentFailure(f"{label}: the page did not finish loading for the accessibility pass")
    if evaluate(pipe, session, "location.href", label) != url:
        # A page that ends elsewhere is already a finding of the ordinary load (its title).
        return found, {"measured": 0, "unmeasured": 0, "stops": 0}
    if hero and not wait_for(pipe, session, "(() => { const p = document.querySelector('.ether .pause');"
                             " return !p || !p.hidden; })()", label, 40):
        found["keyboard"].append(f"{label}: the hero's Pause button never appeared")
    time.sleep(1)
    if evaluate(pipe, session, A11Y_LIB, label) is not True:
        raise InstrumentFailure(f"{label}: the accessibility audit did not install")
    stats = {"measured": 0, "unmeasured": 0, "stops": 0}
    for scheme, contrast_only in (("light", False), ("dark", True)):
        pipe.call("Emulation.setEmulatedMedia", {"features": [{"name": "prefers-color-scheme", "value": scheme}]}, session)
        got = evaluate(pipe, session, f"window.__aip.audit({json.dumps(contrast_only)})", label)
        stats["measured"] += got["measured"]
        stats["unmeasured"] += got["unmeasured"]
        for category in ("images", "headings", "names", "contrast"):
            tag = f" ({scheme} scheme)" if category == "contrast" else ""
            found[category] += [f"{label}{tag}: {p}" for p in got[category]]
        if got["samples"]:
            for name, value, need in pixel_contrast(pipe, session, label, got["samples"]):
                found["contrast"].append(f"{label} ({scheme} scheme): {name}: " + (
                    "nothing behind it could be captured" if value is None else
                    f"{value:.2f}:1 behind 95% of it, needs {need}:1"))
    pipe.call("Emulation.setEmulatedMedia", {"features": [{"name": "prefers-color-scheme", "value": "light"}]}, session)

    # Keyboard: Tab from the top through the page; every control must be reached, each showing
    # a focus indicator with at least 3:1 contrast against what is behind it.
    targets = evaluate(pipe, session, "window.__aip.tabbable()", label)
    evaluate(pipe, session, "window.scrollTo(0, 0); document.activeElement && document.activeElement.blur(); true", label)
    reached, rings = set(), []
    for _ in range(2 * len(targets) + 6):
        if len(reached) == len(targets):
            break
        press(pipe, session, TAB)
        f = evaluate(pipe, session, "window.__aip.focus()", label)
        if f.get("body") or f.get("k") is None or f["k"] in reached:
            continue
        reached.add(f["k"])
        if not f["ring"]:
            found["focus"].append(f"{label}: {f['desc']}: no visible focus indicator")
        elif f.get("sample"):
            rings.append(f["sample"])
        elif f["ratio"] is None:
            found["focus"].append(f"{label}: {f['desc']}: focus indicator over a background image, contrast not measurable")
        elif f["ratio"] < 3 - 0.005:
            found["focus"].append(f"{label}: {f['desc']}: focus indicator {f['ratio']:.2f}:1, needs 3:1")
    if rings:
        for name, value, need in pixel_contrast(pipe, session, label, rings):
            found["focus"].append(f"{label}: {name}: " + ("focus indicator not captured" if value is None else
                                                          f"focus indicator {value:.2f}:1 over 95% of its band, needs {need}:1"))
    stats["stops"] = len(reached)
    for k, name in enumerate(targets):
        if str(k) not in reached:
            found["keyboard"].append(f"{label}: {name}: not reached with Tab")
    if hero:
        found["keyboard"] += hero_keys(pipe, session, label, len(targets))
    return found, stats


def hero_keys(pipe, session, label, count):
    """The hero's controls, operated from the keyboard alone: Pause with Enter, each example
    (the last first) with Enter or Space, then Pause again with Space. Each press must reach the
    control as a click and, where it has aria-pressed, set it (an example) or flip it (Pause)."""
    buttons = evaluate(pipe, session, HERO_BUTTONS, label)
    if not buttons:
        return [f"{label}: no hero controls found"]
    evaluate(pipe, session, CLICKS, label)
    pauses = [b for b in buttons if b["pause"]]
    picks = [b for b in buttons if not b["pause"]][::-1]
    plan = ([(pauses[0], ENTER)] if pauses else []) + [(b, ENTER if i % 2 == 0 else SPACE) for i, b in enumerate(picks)] \
        + ([(pauses[0], SPACE)] if pauses else [])
    problems = []
    for button, key in plan:
        name = f"the hero's {button['name'] or 'unnamed'} control"
        if button["k"] is None:
            problems.append(f"{label}: {name} is not in the keyboard order")
            continue
        for _ in range(2 * count + 6):
            press(pipe, session, TAB)
            if evaluate(pipe, session, "window.__aip.focus()", label).get("k") == button["k"]:
                break
        else:
            problems.append(f"{label}: {name}: not reached with Tab")
            continue
        state = f"document.querySelector('[data-aip-k=\"{button['k']}\"]')"
        before = evaluate(pipe, session, f"{state}.getAttribute('aria-pressed')", label)
        clicks = evaluate(pipe, session, "window.__aipClicks.length", label)
        press(pipe, session, key)
        time.sleep(0.3)
        after = evaluate(pipe, session, f"{state}.getAttribute('aria-pressed')", label)
        new = evaluate(pipe, session, f"window.__aipClicks.slice({clicks})", label)
        expected = None if before is None else ("true" if not button["pause"] else ("false" if before == "true" else "true"))
        if button["k"] not in new or (expected is not None and after != expected):
            problems.append(f"{label}: {name} did not respond to {key[1]} (aria-pressed {before!r} -> {after!r})")
    return problems


def a11y_session(chrome, work):
    profile = work / "a11y-profile"
    shutil.rmtree(profile, ignore_errors=True)
    flags = [f for f in CHROME_FLAGS if not f.startswith("--virtual-time-budget")]
    pipe = Pipe(chrome, [*flags, f"--user-data-dir={profile}"])
    try:
        target = pipe.call("Target.createTarget", {"url": "about:blank"})["targetId"]
        session = pipe.call("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
        pipe.call("Emulation.setDeviceMetricsOverride", A11Y_VIEWPORT, session)
        pipe.call("Emulation.setFocusEmulationEnabled", {"enabled": True}, session)
    except InstrumentFailure:
        pipe.close()
        raise
    return pipe, session


def run_a11y_control(chrome, work):
    """A page with one planted fault of each kind the audit checks: each must be reported, or the
    audit cannot see that kind of fault on the site."""
    control = work / "a11y-control"
    control.mkdir()
    (control / "index.html").write_text(
        "<!doctype html><html><head><title>aip accessibility control</title>"
        "<style>.faint { color: #aaa; background: #fff; } a.bare:focus { outline: none; }</style></head><body>"
        "<h1>Control</h1><h3>A skipped level</h3>"
        '<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="10" height="10">'
        '<svg width="10" height="10"><rect width="10" height="10"/></svg>'
        '<p class="faint">Faint text</p>'
        '<button><svg width="10" height="10" aria-hidden="true"><rect width="10" height="10"/></svg></button>'
        '<a class="bare" href="#x">A link without a focus ring</a></body></html>')
    server, origin = serve(control)
    pipe, session = a11y_session(chrome, work)
    try:
        found, _ = a11y_page(pipe, session, origin + "/index.html", "accessibility control", False)
    finally:
        pipe.close()
        server.shutdown()
    missing = [c for c in ("images", "headings", "contrast", "names", "focus") if not found[c]]
    if missing or len(found["images"]) < 2:
        raise InstrumentFailure("the accessibility control page's planted faults were not all reported: "
                                + ", ".join(missing or ["the second image fault"]))
    print("site browser check: accessibility control page: a missing alt, an unhidden SVG, a skipped heading level, "
          "low contrast, an unnamed button and a missing focus indicator, each reported")


def check_a11y(chrome, origin, work, dist, pages):
    """Every page: images, headings, contrast in both colour-scheme preferences, names, keyboard
    reach and visible focus; on the home page, the hero's controls operated by keyboard."""
    pipe, session = a11y_session(chrome, work)
    found = {c: [] for c in A11Y_CATEGORIES}
    measured = unmeasured = stops = 0
    try:
        for page in pages:
            hero = page == "index.html" and b'class="ether' in (dist / page).read_bytes()
            page_found, stats = a11y_page(pipe, session, origin + "/" + page, page, hero)
            for c in A11Y_CATEGORIES:
                found[c] += page_found[c]
            measured, unmeasured, stops = measured + stats["measured"], unmeasured + stats["unmeasured"], stops + stats["stops"]
    finally:
        pipe.close()
    counts = ", ".join(f"{c} {len(found[c])}" for c in A11Y_CATEGORIES)
    print(f"site browser check: accessibility on {len(pages)} page(s): {measured} text element(s) measured for contrast in "
          f"the light and dark colour-scheme preferences ({unmeasured} not measurable), {stops} Tab stop(s); findings: {counts}")
    return [p for c in A11Y_CATEGORIES for p in found[c]]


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
            run_a11y_control(chrome, work)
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
                problems += check_a11y(chrome, origin, work, dist, pages)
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
          f"the site's {len(headers)} header(s), no Content-Security-Policy violation; no accessibility finding")
    return 0


if __name__ == "__main__":
    sys.exit(main())
