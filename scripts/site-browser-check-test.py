#!/usr/bin/env python3
"""Negative controls for scripts/site-browser-check.py: each synthetic site breaks one
condition and must fail with exit 1; a clean one must pass. Run inside the boundary:
    scripts/loopback-only.sh python3 -I scripts/site-browser-check-test.py
"""
import concurrent.futures
import importlib.machinery
import os
import importlib.util
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CHECK = Path(__file__).resolve().parent / "site-browser-check.py"
def sub(text, old, new):
    """text with `old` replaced by `new`; `old` must occur exactly once, or a case would silently
    test the clean site instead of its fault."""
    if text.count(old) != 1:
        raise SystemExit(f"site-browser-check-test: a case's target occurs {text.count(old)} time(s): {old[:60]!r}")
    return text.replace(old, new)


HOME = ('<!doctype html><html><head><title>Home</title><meta name="viewport" content="width=device-width, initial-scale=1">'
        '<link rel="stylesheet" href="/_astro/home.css"></head><body><h1>Home</h1><section class="ether" data-story="0"><ol class="story">'
        + ''.join(f'<li class="card">Step {n}</li>' for n in range(1, 4)) + '</ol>'
        '<div class="picks"><button data-pick="0" aria-pressed="true">Allowed</button>'
        '<button data-pick="1" aria-pressed="false">Needs approval</button></div>'
        '<div class="reply" data-decision="pending"><q class="draft">The invoice is 120 euros.</q>'
        '<button data-decide="approved">Approve</button><button data-decide="refused">Refuse</button>'
        '<button data-decide="pending" hidden>Decide again</button></div>'
        '</section>{body}'
        '<script type="module" src="/_astro/ether-scene.js"></script></body></html>')
HOME_CSS = ".live .card { opacity: .8; }\nbutton:focus-visible { outline: 3px solid #000; outline-offset: 2px; }\n"
# A stand-in for the scene: only with WebGL does it mark itself drawn, in the motion mode the
# browser asks for, and switch the story to the scene.
# The example buttons work with or without WebGL, as on the real page: each selects itself alone
# (aria-pressed) and shows its example (data-story).
HERO_STATE = ("document.querySelectorAll('[data-pick]').forEach(b => b.addEventListener('click', () => {"
              " document.querySelectorAll('[data-pick]').forEach(o => o.setAttribute('aria-pressed', String(o === b)));"
              " document.querySelector('.ether').dataset.story = b.dataset.pick; }));"
              # The held reply: Approve or Refuse, then Decide again; the focus moves to the button
              # that replaces the one pressed, and a refusal hides the draft.
              " const rp = document.querySelector('.reply'); if (rp) rp.querySelectorAll('[data-decide]').forEach(b =>"
              " b.addEventListener('click', () => { const d = b.dataset.decide; rp.dataset.decision = d;"
              " const ap = rp.querySelector('[data-decide=\"approved\"]'), rf = rp.querySelector('[data-decide=\"refused\"]'),"
              " ag = rp.querySelector('[data-decide=\"pending\"]'); ap.hidden = rf.hidden = d !== 'pending';"
              " ag.hidden = d === 'pending'; rp.querySelector('.draft').hidden = d === 'refused';"
              " (d === 'pending' ? ap : ag).focus(); }));")
SCENE = (HERO_STATE +"const pick = document.querySelector('[data-pick=\"1\"]'); if (pick) pick.addEventListener('click', () => {"
         " document.querySelector('.story').innerHTML = '<li class=card>What is the invoice amount?</li>"
         "<li class=card>Needs Bob\\'s approval</li><li class=card>120 euros</li>'; });"
         " const h = document.querySelector('.ether'); const r = matchMedia('(prefers-reduced-motion: reduce)').matches;"
         " const gl = document.createElement('canvas').getContext('webgl');"
         " if (h && gl) { h.dataset.motion = r ? 'reduced' : 'full'; h.dataset.phase = r ? 'rest' : 'intro'; h.dataset.ready = 'true';"
         " h.classList.add('live'); setTimeout(() => { h.dataset.phase = 'rest'; }, 1000); }\n")
DOCS = ('<!doctype html><html><head><title>Docs</title></head><body><h1>Docs</h1><div data-docs-search><ol class="results"></ol></div>'
        '<article class="doc"><pre><code>agent-inbox pair invite</code></pre></article>'
        '<script type="module" src="/_astro/docs.js"></script></body></html>')
TWO_PAGES = ('<!doctype html><html><head><title>Docs</title><style>{style}</style></head><body><h1>Docs</h1>'
             '<p><a href="#x">the same link</a></p></body></html>')
A11Y_PAGE = '<!doctype html><html><head><title>Docs</title></head><body><h1>Docs</h1>{}</body></html>'
CASES = {
    "clean": ({}, 0, None),
    "outside image": ({"index.html": HOME.format(body='<img src="https://example.com/x.png">')}, 1, "requested https://example.com/x.png"),
    "late outside fetch": ({"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                            "<script>setTimeout(() => fetch('http://192.0.2.20/late').catch(() => {}), 5000)</script></body></html>"},
                           1, "requested http://192.0.2.20/late"),
    "session cookie": ({"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                        "<script>document.cookie = 'a=1; path=/'</script></body></html>"}, 1, "document.cookie is not empty"),
    "persistent cookie": ({"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                           "<script>document.cookie = 'a=1; max-age=600; path=/'</script></body></html>"},
                          1, "cookie(s) in the browser's cookie database"),
    "missing asset": ({"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                       '<img src="/missing.png"></body></html>'}, 1, "/missing.png answered 404"),
    "page that ends elsewhere": ({"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                                  "<script>location.replace('/')</script></body></html>"},
                                 1, "docs/index.html: the rendered page does not carry its own title"),
    "deferred code not loaded": ({"index.html": '<!doctype html><html><head><title>Home</title></head><body></body></html>'},
                                 1, "deferred scene code was not loaded"),
    "scene that does not draw": ({"_astro/ether-scene.js": "export {};\n"}, 1, "index.html: the sky scene did not draw"),
    "reduced motion ignored": ({"_astro/ether-scene.js": sub(SCENE, "const r = matchMedia", "const r = false && matchMedia")},
                               1, "index.html with reduced motion: the sky scene ran with motion 'full'"),
    "page wider than a phone": ({"index.html": HOME.format(body='<div style="width:600px">wide</div>')},
                                1, "index.html at 390 px: the page's own width was 608 px, not 390"),
    "story switched without WebGL": ({"_astro/ether-scene.js": sub(SCENE, "if (h && gl)", "if (h)")},
                                  1, "index.html without WebGL: the story switched to the scene although it could not start"),
    "second example unreadable": ({"_astro/ether-scene.js": sub(SCENE, "120 euros", "")},
                                  1, "the second example, chosen with its button, is not readable on screen"),
    "choice lost when the scene mounts": ({"_astro/ether-scene.js": sub(SCENE,
        # Mounted later (as the real scene is, when the page is idle), resetting the story.
        "h.classList.add('live');", "h.classList.add('live'); setTimeout(() => { document.querySelector('.story').innerHTML = "
        "'<li class=card>Step 1</li><li class=card>Step 2</li><li class=card>Step 3</li>'; }, 1500);")},
        1, "index.html with reduced motion: the second example, chosen with its button, is not readable on screen"),
    "cards hidden without WebGL": ({"_astro/home.css": HOME_CSS + ".story li:nth-child(n+2) { display: none; }\n"},
                                   1, "index.html without WebGL: 1 of the 3 story cards are visible"),
    # Docs search and copy: a leak that happens only in search mode, a search box without an
    # index, and copy buttons that write something else than the code.
    "search-mode leak": ({"docs/index.html": DOCS, "docs/search.json": "[]",
                          "_astro/docs.js": "if (location.hash.includes('q=')) fetch('https://example.com/leak?' + location.hash.slice(1)).catch(() => {});\n"},
                         1, "docs search: requested https://example.com/leak"),
    "search without an index": ({"docs/index.html": DOCS, "_astro/docs.js": "\n"},
                                1, "the build has no /docs/search.json"),
    "copy writes other text": ({"docs/index.html": DOCS, "docs/search.json": "[]",
                                "_astro/docs.js": "for (const pre of document.querySelectorAll('pre')) { const b = document.createElement('button');"
                                                  " b.className = 'copy'; b.onclick = () => navigator.clipboard.writeText('other'); pre.append(b); }\n"},
                               1, "did not copy exactly that code block's text"),
    # Accessibility: one fault of each kind on an otherwise clean page.
    "image without alt": ({"docs/index.html": A11Y_PAGE.format(
        '<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" width="10" height="10">')}, 1, "no alt attribute"),
    "skipped heading level": ({"docs/index.html": A11Y_PAGE.format('<h3>Too deep</h3>')}, 1, "h1 is followed by h3"),
    "faint text": ({"docs/index.html": A11Y_PAGE.format('<p style="color: #bbb">faint</p>')}, 1, "needs 4.5:1"),
    "no focus indicator": ({"docs/index.html": A11Y_PAGE.format('<a href="#x" style="outline: none">a link</a>')},
                           1, "focus changes nothing visible"),
    "unnamed button": ({"docs/index.html": A11Y_PAGE.format('<button style="width: 20px; height: 20px"></button>')},
                       1, "no accessible name"),
    "invisible label": ({"docs/index.html": A11Y_PAGE.format(
        '<button><span style="visibility: hidden">Invisible label</span></button>')}, 1, "no accessible name"),
    # The same link markup and size on two pages, its focus ring removed on the second by that page's
    # own stylesheet: each page's focus must be measured on that page, so the second is flagged.
    "same control, ring removed on one page": ({
        "docs/index.html": TWO_PAGES.format(style="a:focus-visible { outline: 3px solid #000; outline-offset: 4px; }"),
        "docs/other/index.html": TWO_PAGES.format(style="a:focus-visible { outline: none; }")},
        1, "docs/other/index.html: a \"the same link\": focus changes nothing visible"),
    "focus ring always there": ({"docs/index.html": A11Y_PAGE.format(
        '<a href="#x" style="outline: none; box-shadow: 0 0 0 2px #000">a link</a>')}, 1, "focus changes nothing visible"),
    # The example: a control only a mouse can use (Enter on a div never arrives as a click), a
    # single question, and questions that do not show which one is selected.
    "hero control mouse-only": ({"index.html": sub(HOME.format(body="<p>home</p>"),
        "</section>", '<div role="button" tabindex="0" data-pick="2" aria-pressed="false">Pick</div></section>')},
        1, "did not respond to Enter"),
    "example with one question": ({"index.html": sub(HOME.format(body="<p>home</p>"),
        '<button data-pick="1" aria-pressed="false">Needs approval</button>', '')}, 1, "question button(s), needs at least two"),
    # The hero has no Pause button, so it must come to rest by itself, and then stay still.
    "scene that never rests": ({"_astro/ether-scene.js": sub(SCENE, "h.dataset.phase = 'rest'; }, 1000)", "0; }, 1000)")},
                               1, "never came to rest"),
    "scene that moves at rest": ({"_astro/ether-scene.js": SCENE + (
        "const cv = document.createElement('canvas'); cv.width = 200; cv.height = 100;"
        " document.querySelector('.ether').prepend(cv); const g = cv.getContext('2d'); let n = 0;"
        " (function f() { g.fillStyle = 'hsl(' + (n++ % 360) + ',80%,50%)'; g.fillRect(0, 0, 200, 100);"
        " requestAnimationFrame(f); })();\n")}, 1, "still moves on its own at rest"),
    # The held reply: a refusal that still shows the draft, and focus dropped when the pressed
    # button disappears.
    "refusal still shows the draft": ({"_astro/ether-scene.js": sub(SCENE, "rp.querySelector('.draft').hidden = d === 'refused';", "")},
                                      1, "must not be after a refusal"),
    "decision drops the focus": ({"_astro/ether-scene.js": sub(SCENE, "(d === 'pending' ? ap : ag).focus();", "")},
                                 1, "that replaced the one pressed"),
    "hero selection not shown": ({"_astro/ether-scene.js": sub(SCENE,
        "o.setAttribute('aria-pressed', String(o === b))", "0")}, 1, "did not select it alone"),
}
# With the site's own headers (site/headers), as the check runs on the real build: a clean site
# passes, and a page breaking the Content-Security-Policy is a finding.
HEADER_CASES = {
    "clean, with the site's headers": ({}, 0, None),
    "inline script, with the site's headers": (
        {"docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body>'
                            "<script>document.body.dataset.x = '1'</script></body></html>"},
        1, "docs/index.html: Content-Security-Policy violation: script-src-elem inline"),
    "outside image, with the site's headers": (
        {"index.html": HOME.format(body='<img src="https://example.com/x.png">')},
        1, "index.html: Content-Security-Policy violation: img-src https://example.com/x.png"),
}


def site(root, overrides):
    files = {"index.html": HOME.format(body="<p>home</p>"), "_astro/ether-scene.js": SCENE, "_astro/home.css": HOME_CSS,
             "docs/index.html": '<!doctype html><html><head><title>Docs</title></head><body><h1>Docs</h1><p>docs</p></body></html>'}
    files.update(overrides)
    for rel, text in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def silent_browser_checks():
    """The DevTools pipe must fail promptly, and close within its bound, when the browser stays
    alive and never answers, and when it exits at once."""
    loader = importlib.machinery.SourceFileLoader("aip_browser_check", str(CHECK))
    spec = importlib.util.spec_from_loader("aip_browser_check", loader)
    check = importlib.util.module_from_spec(spec)
    loader.exec_module(check)
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        for name, body in (("silent", "exec sleep 60"), ("gone", "exit 0")):
            fake = Path(tmp) / name
            fake.write_text(f"#!/bin/sh\n{body}\n")
            fake.chmod(0o700)
            start = time.monotonic()
            pipe = check.Pipe(str(fake), [])
            try:
                pipe.call("Browser.getVersion", timeout=0.5)
                failures.append(f"{name} browser: a call returned without a reply")
            except check.InstrumentFailure:
                pass
            failed_after = time.monotonic() - start
            pipe.close(grace=1)
            closed_after = time.monotonic() - start
            if failed_after > 2 or closed_after > 5 or pipe.proc.poll() is None:
                failures.append(f"{name} browser: call failed after {failed_after:.1f} s, closed after {closed_after:.1f} s")
            print(f"{'ok' if not failures else 'FAIL'}: {name} browser: the call failed after {failed_after:.1f} s, "
                  f"closed after {closed_after:.1f} s")
    failures += round_trip_check()
    return failures


# A fake browser that answers one DevTools command correctly: reads fd 3 up to the NUL, writes
# the matching reply on fd 4, then waits to be closed.
FAKE_BROWSER = """import json, os, sys, time
buf = b""
while b"\\0" not in buf:
    chunk = os.read(3, 65536)
    if not chunk:
        sys.exit(1)
    buf += chunk
msg = json.loads(buf.split(b"\\0", 1)[0])
os.write(4, json.dumps({"id": msg["id"], "result": {"product": "fake"}}).encode() + b"\\0")
time.sleep(30)
"""
ROUND_TRIP = """import importlib.machinery, importlib.util, os, sys
fds = sorted(int(n) for n in os.listdir("/proc/self/fd"))
loader = importlib.machinery.SourceFileLoader("c", sys.argv[1])
spec = importlib.util.spec_from_loader("c", loader)
check = importlib.util.module_from_spec(spec)
loader.exec_module(check)
pipe = check.Pipe(sys.argv[2], [])
try:
    print("fds-before", fds, "reply", pipe.call("Browser.getVersion", timeout=10))
finally:
    pipe.close(grace=1)
"""


def round_trip_check():
    """A successful command and reply through the pipe, from a fresh process whose first free
    descriptors are 3 and 4 (the numbers the browser's channel uses)."""
    with tempfile.TemporaryDirectory() as tmp:
        fake = Path(tmp) / "browser.py"
        fake.write_text(FAKE_BROWSER)
        launcher = Path(tmp) / "browser"
        launcher.write_text(f"#!/bin/sh\nexec {sys.executable} -I {fake}\n")
        launcher.chmod(0o700)
        run = subprocess.run([sys.executable, "-I", "-c", ROUND_TRIP, str(CHECK), str(launcher)],
                             capture_output=True, text=True, timeout=60, close_fds=True)
        ok = run.returncode == 0 and "'product': 'fake'" in run.stdout and "fds-before [0, 1, 2" in run.stdout
        print(f"{'ok' if ok else 'FAIL'}: round trip from a fresh process: {run.stdout.strip()[:120]}")
        return [] if ok else [f"round trip: {run.stdout[-300:]} {run.stderr[-300:]}"]


def main():
    failures = silent_browser_checks()
    runs = [(name, case, ["--no-site-headers"]) for name, case in CASES.items()]
    runs += [(name, case, []) for name, case in HEADER_CASES.items()]

    def one(run_spec):
        name, (overrides, code, needle), flags = run_spec
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            site(root, overrides)
            run = subprocess.run([sys.executable, "-I", str(CHECK), *flags, str(root)], capture_output=True, text=True,
                                 timeout=900)
            ok = run.returncode == code and (needle is None or needle in run.stderr)
            return name, ok, run.returncode, (None if ok else
                                               f"{name}: expected exit {code} with {needle!r}, got {run.returncode}: "
                                               f"{run.stderr[-400:]}")

    # Each case is independent (its own directory, server port and browser profiles), so several run
    # at once; results are reported in the cases' own order.
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(4, (os.cpu_count() or 2) - 1))) as pool:
        for name, ok, code, failure in pool.map(one, runs):
            print(f"{'ok' if ok else 'FAIL'}: {name}: exit {code}")
            if failure:
                failures.append(failure)
    if failures:
        print("site browser check controls FAILED:\n- " + "\n- ".join(failures), file=sys.stderr)
        return 1
    print(f"site browser check controls: {len(runs)} synthetic site(s), each condition caught")
    return 0


if __name__ == "__main__":
    sys.exit(main())
