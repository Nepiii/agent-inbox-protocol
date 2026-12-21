#!/usr/bin/env python3
"""The registration guard in front of an own relay (scripts/own-relay.py, Decision 017).

The pinned relay (Tuwunel 2.1.0) does not serialize the use of a single-use registration
token: concurrent registrations can each spend it. This guard sits between the front (Caddy)
and the relay, on loopback only, and is the one way registration reaches the relay:

- It forwards only the exact registration routes of the pinned relay: POST
  /_matrix/client/{r0,v3}/register (no `kind`, or kind=user), and the read-only GETs
  .../register/available and .../registration_token/validity. Anything else sent to it is
  refused (403), nothing forwarded. The relay matches the raw path exactly, so the guard
  compares the raw request target and refuses any other spelling.
- Every POST register goes through one boundary, in this process (a lock) and on disk (an
  exclusive flock on <state>/boundary.lock, which the operator's recovery also takes): one
  registration exchange with the relay at a time.
- Before forwarding, it writes an in-flight record (the relay's systemd invocation, its main
  PID, the time), durably: file and folder synced. Only a complete response of bounded size,
  from the same relay invocation, clears it, durably. Anything else (no complete answer within
  the absolute bound, a broken connection, an oversized answer, the relay restarted meanwhile,
  this process stopping) leaves registration quarantined: every POST register is refused (503)
  until `own-relay.py registration-reopen` proves the relay invocation that may still be working
  is gone and a new, healthy one runs. Nothing is retried or replayed.
- Missing expected state is closed, not fresh: without <state>/initialized (written by install)
  registration is refused.
- Registration is fenced until activated: without <state>/activated, written only by
  `own-relay.py registration-activate` once its readiness checks pass, every POST register is
  refused. Recovery never activates.

It logs one line per request: method, route, status, milliseconds; never the query, headers or
body. Standard library only. Usage (by its systemd unit):
  relay-guard.py --listen 127.0.0.1:6168 --backend 127.0.0.1:6167 --state <dir> --unit aip-relay.service
"""
from __future__ import annotations

import argparse
import fcntl
import http.client
import http.server
import json
import os
import socket
import subprocess
import sys
import threading
import time
import urllib.parse

POST_ROUTES = {"/_matrix/client/r0/register", "/_matrix/client/v3/register"}
GET_ROUTES = {
    "/_matrix/client/r0/register/available",
    "/_matrix/client/v3/register/available",
    "/_matrix/client/v1/register/m.login.registration_token/validity",
    "/_matrix/client/unstable/org.matrix.msc3231/register/org.matrix.msc3231.login.registration_token/validity",
}
MAX_BODY = 1024 * 1024          # the front's own limit
MAX_RESPONSE = 64 * 1024        # a registration answer is small; more is not a settled answer
EXCHANGE_SECONDS = 250.0        # above the relay's own request_timeout (240 s): it settles first
WAIT_SECONDS = 10.0             # for the boundary
MAX_WAITING = 8                 # admission: more are refused at once
MAX_WORKERS = 32                # connections served at once; more are refused before any read
READ_SECONDS = 10.0             # to receive a whole request (headers and body)
PASS_REQUEST = ("content-type", "authorization", "user-agent", "x-forwarded-for", "accept", "host")
PASS_RESPONSE = ("content-type", "retry-after")


def matrix_error(code: str, text: str) -> bytes:
    return json.dumps({"errcode": code, "error": text}).encode()


def write_durably(path: str, data: bytes) -> None:
    """Write a new file and make its content and its name durable (file, then folder)."""
    tmp = f"{path}.tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    os.replace(tmp, path)
    sync_dir(os.path.dirname(path))


def remove_durably(path: str) -> None:
    os.unlink(path)
    sync_dir(os.path.dirname(path))


def sync_dir(folder: str) -> None:
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def systemd_invocation(unit: str) -> tuple[str, int] | None:
    """The relay unit's current invocation ID and main PID, or None if it is not running or
    cannot be read (then registration stays closed)."""
    try:
        out = subprocess.run(["systemctl", "show", "-p", "InvocationID", "-p", "MainPID",
                              "-p", "ActiveState", unit], capture_output=True, text=True,
                             timeout=10, check=True).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    props = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if props.get("ActiveState") != "active" or not props.get("InvocationID"):
        return None
    try:
        pid = int(props.get("MainPID", "0"))
    except ValueError:
        return None
    return (props["InvocationID"], pid) if pid > 0 else None


class Guard:
    def __init__(self, backend: tuple[str, int], state: str, invocation, log=None,
                 exchange_seconds: float = EXCHANGE_SECONDS, wait_seconds: float = WAIT_SECONDS,
                 max_waiting: int = MAX_WAITING):
        self.backend = backend
        self.state = state
        self.invocation = invocation
        self.exchange_seconds = exchange_seconds
        self.wait_seconds = wait_seconds
        self.lock = threading.Lock()
        self.admission = threading.BoundedSemaphore(max_waiting)
        self.log = log or (lambda line: print(line, file=sys.stderr, flush=True))
        self.paths = {name: os.path.join(state, name)
                      for name in ("initialized", "activated", "inflight", "quarantine", "boundary.lock")}
        self.startup()

    # ---------------------------------------------------------------- state

    def startup(self) -> None:
        """An in-flight record found at start means an exchange whose outcome is unknown."""
        if os.path.lexists(self.paths["inflight"]):
            self.quarantine("an exchange was in flight when the guard last stopped")

    def quarantine(self, why: str) -> None:
        record = {"since": time.time(), "why": why}
        try:
            with open(self.paths["inflight"], "rb") as f:
                record["inflight"] = json.loads(f.read() or b"null")
        except (OSError, ValueError):
            record["inflight"] = None
        try:
            write_durably(self.paths["quarantine"], json.dumps(record).encode() + b"\n")
            if os.path.lexists(self.paths["inflight"]):
                remove_durably(self.paths["inflight"])
        except OSError as e:
            # The quarantine could not be written: the in-flight record (if any) stays, and that
            # alone keeps registration closed; say so.
            self.log(f"guard: QUARANTINE NOT RECORDED ({e.__class__.__name__}); registration stays closed")
        self.log(f"guard: registration quarantined: {why}")

    def closed_reason(self) -> str | None:
        """Why registration is closed now, or None. Anything unreadable is closed."""
        try:
            if not os.path.isfile(self.paths["initialized"]):
                return "not initialized"
            if not os.path.isfile(self.paths["activated"]):
                return "not activated"
            for name in ("quarantine", "inflight"):
                if os.path.lexists(self.paths[name]):
                    return name
        except OSError:
            return "state unreadable"
        return None

    # ---------------------------------------------------------------- the boundary

    def exchange(self, method: str, target: str, headers: dict, body: bytes):
        """One POST register under the boundary. Returns (status, headers, body)."""
        if not self.admission.acquire(blocking=False):
            return busy()
        try:
            deadline = time.monotonic() + self.wait_seconds
            if not self.lock.acquire(timeout=self.wait_seconds):
                return busy()
            try:
                fd = os.open(self.paths["boundary.lock"], os.O_RDWR | os.O_CREAT, 0o600)
            except OSError:
                self.lock.release()
                return closed()
            try:
                while True:
                    try:
                        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        break
                    except BlockingIOError:
                        if time.monotonic() >= deadline:
                            return busy()
                        time.sleep(0.05)
                return self.under_boundary(method, target, headers, body)
            finally:
                os.close(fd)  # releases the flock
                self.lock.release()
        finally:
            self.admission.release()

    def under_boundary(self, method, target, headers, body):
        if self.closed_reason():
            return closed()
        before = self.invocation()
        if before is None:
            return closed()
        record = {"invocation": before[0], "pid": before[1], "since": time.time()}
        try:
            write_durably(self.paths["inflight"], json.dumps(record).encode() + b"\n")
        except OSError:
            return closed()
        try:
            status, rheaders, rbody = self.forward(method, target, headers, body)
        except Exception as e:  # noqa: BLE001: any failure is an unknown outcome
            self.quarantine(f"no complete answer from the relay ({e.__class__.__name__})")
            return unavailable()
        after = self.invocation()
        if after != before:
            self.quarantine("the relay's invocation changed during the exchange")
            return unavailable()
        try:
            remove_durably(self.paths["inflight"])
        except OSError:
            self.quarantine("the in-flight record could not be cleared")
            return unavailable()
        return status, rheaders, rbody

    def forward(self, method, target, headers, body):
        """Send to the relay and read its whole answer, within an absolute wall-clock bound
        enforced from outside the exchange: at the deadline its socket is shut and the exchange
        counts as unknown. Only an answer whose end is defined (Content-Length, or chunked to
        its last chunk) and of bounded size is definitive."""
        box: dict = {}
        conn = http.client.HTTPConnection(*self.backend, timeout=self.exchange_seconds)

        def run():
            try:
                conn.request(method, target, body=body, headers=headers)
                resp = conn.getresponse()
                if resp.length is None and not resp.chunked:
                    raise ValueError("an answer whose end is not defined")
                chunks, size = [], 0
                while True:
                    chunk = resp.read1(16384)
                    if not chunk:
                        break
                    size += len(chunk)
                    if size > MAX_RESPONSE:
                        raise ValueError("oversized answer")
                    chunks.append(chunk)
                if resp.length:
                    raise ValueError("incomplete answer")
                out = {k: v for k, v in resp.getheaders() if k.lower() in PASS_RESPONSE}
                box["result"] = (resp.status, out, b"".join(chunks))
            except BaseException as e:  # noqa: BLE001: reported to the caller below
                box["error"] = e

        worker = threading.Thread(target=run, daemon=True)
        worker.start()
        worker.join(self.exchange_seconds)
        if worker.is_alive():
            try:
                if conn.sock is not None:
                    conn.sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            conn.close()
            raise TimeoutError("exchange bound")
        conn.close()
        if "error" in box:
            raise box["error"]
        return box["result"]

    def passthrough(self, method, target, headers):
        """A read-only GET: forwarded without the boundary, still bounded."""
        if self.closed_reason() == "not initialized":
            return closed()
        try:
            return self.forward(method, target, headers, None)
        except Exception:  # noqa: BLE001
            return unavailable()


def busy():
    body = json.dumps({"errcode": "M_LIMIT_EXCEEDED", "error": "Registration is busy: try again shortly.",
                       "retry_after_ms": 2000}).encode()
    return 429, {"Content-Type": "application/json"}, body


def closed():
    return 503, {"Content-Type": "application/json"}, matrix_error(
        "M_FORBIDDEN", "Registration is closed on this relay for now: ask its operator.")


def unavailable():
    return 503, {"Content-Type": "application/json"}, matrix_error(
        "M_UNKNOWN", "The relay did not complete this registration: ask its operator.")


def refused():
    return 403, {"Content-Type": "application/json"}, matrix_error(
        "M_FORBIDDEN", "This request is not accepted by this relay.")


def route(method: str, target: str):
    """Which allowlist entry a raw request target is: ('post', path), ('get', path) or None."""
    if not target.startswith("/") or "#" in target:
        return None
    path, _, query = target.partition("?")
    if method == "POST" and path in POST_ROUTES:
        params = urllib.parse.parse_qs(query, keep_blank_values=True, strict_parsing=bool(query))
        if set(params) - {"kind"} or params.get("kind", ["user"]) != ["user"]:
            return None
        return ("post", path)
    if method == "GET" and path in GET_ROUTES:
        return ("get", path)
    return None


def make_handler(guard: Guard):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):  # the default logs the request line, query included
            pass

        def handle_one(self, method: str) -> None:
            started = time.monotonic()
            try:
                kind = route(method, self.path)
                status, headers, body = self.dispatch(method, kind)
            except ValueError:
                kind, (status, headers, body) = None, refused()
            label = kind[1] if kind else "refused"
            self.answer(status, headers, body)
            guard.log(f"guard: {method} {label} {status} {int((time.monotonic() - started) * 1000)}ms")

        def dispatch(self, method, kind):
            if kind is None:
                return refused()
            if self.headers.get("Transfer-Encoding"):
                return refused()
            headers = {k: v for k, v in self.headers.items() if k.lower() in PASS_REQUEST}
            if kind[0] == "get":
                if self.headers.get("Content-Length", "0") != "0":
                    return refused()
                self.read_done()
                return guard.passthrough(method, self.path, headers)
            try:
                length = int(self.headers.get("Content-Length", ""))
            except ValueError:
                return refused()
            if not 0 <= length <= MAX_BODY:
                return refused()
            body = self.rfile.read(length)
            if len(body) != length:
                return refused()
            self.read_done()
            headers["Content-Length"] = str(length)
            return guard.exchange(method, self.path, headers, body)

        def read_done(self):
            if hasattr(self.server, "request_read"):
                self.server.request_read(self.request)

        def answer(self, status, headers, body):
            try:
                self.send_response(status)
                for k, v in headers.items():
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(body)
            except OSError:
                pass  # the caller left: the exchange with the relay was already settled
            self.close_connection = True

        def do_POST(self):
            self.handle_one("POST")

        def do_GET(self):
            self.handle_one("GET")

        def do_PUT(self):
            self.handle_one("PUT")

        def do_DELETE(self):
            self.handle_one("DELETE")

        def do_PATCH(self):
            self.handle_one("PATCH")

        def do_OPTIONS(self):
            self.handle_one("OPTIONS")

        def do_HEAD(self):
            self.handle_one("HEAD")

    return Handler


class BoundedServer(http.server.ThreadingHTTPServer):
    """At most `workers` connections at once: a slot is taken before any byte is read, and a
    connection with none free gets a short refusal. Each request must arrive whole within
    READ_SECONDS, or its connection is shut."""
    daemon_threads = True

    def __init__(self, address, handler, workers: int = MAX_WORKERS, read_seconds: float = READ_SECONDS):
        super().__init__(address, handler)
        self.slots = threading.BoundedSemaphore(workers)
        self.read_seconds = read_seconds

    def process_request(self, request, client_address):
        if not self.slots.acquire(blocking=False):
            try:
                request.sendall(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            except OSError:
                pass
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, client_address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self, request, client_address):
        timer = threading.Timer(self.read_seconds, lambda: _shut(request))
        self._timers = getattr(self, "_timers", {})
        self._timers[id(request)] = timer
        timer.start()
        try:
            super().process_request_thread(request, client_address)
        finally:
            timer.cancel()
            self._timers.pop(id(request), None)
            self.slots.release()

    def request_read(self, request) -> None:
        """The whole request is in: its read deadline no longer applies."""
        timer = getattr(self, "_timers", {}).get(id(request))
        if timer:
            timer.cancel()


def _shut(sock) -> None:
    try:
        sock.shutdown(socket.SHUT_RDWR)
    except OSError:
        pass


def parse_hostport(value: str) -> tuple[str, int]:
    host, _, port = value.rpartition(":")
    if host != "127.0.0.1":
        raise SystemExit("relay-guard: loopback (127.0.0.1) only")
    return host, int(port)


def main(argv=None) -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--listen", required=True)
    p.add_argument("--backend", required=True)
    p.add_argument("--state", required=True)
    p.add_argument("--unit", required=True)
    a = p.parse_args(argv)
    listen, backend = parse_hostport(a.listen), parse_hostport(a.backend)
    guard = Guard(backend, a.state, lambda: systemd_invocation(a.unit))
    server = BoundedServer(listen, make_handler(guard))
    guard.log(f"guard: listening on {a.listen}, registration {guard.closed_reason() or 'open'}")
    server.serve_forever()


if __name__ == "__main__":
    main()
