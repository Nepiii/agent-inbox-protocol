#!/usr/bin/env python3
"""The registration guard in front of an own relay (scripts/own-relay.py, Decision 017).

The guard sits between the front and the relay on loopback. It handles one registration at a time.

- Registration: it forwards only the exact registration routes of the pinned relay (Tuwunel
  2.1.0): POST /_matrix/client/{r0,v3}/register (no `kind`, or kind=user), and the read-only GETs
  .../register/available and .../registration_token/validity. It compares the raw request target.
- Other confirmations: an invitation is for registering only. Requests in which a signed-in user
  confirms who they are (AUTH_POST, and every DELETE of the client API) pass through here too. For
  other confirmations the guard accepts only the forms in harmless_auth. They need no boundary,
  and work while registration is closed.
- Anything else sent to it, in any other spelling, is refused (403), nothing forwarded.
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
- Registration is fenced until activated: without the activation file (--activation, owned by
  root and writable by no one else, so this service cannot make it; written only by
  `own-relay.py registration-activate` once its readiness checks pass) every POST register is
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
# The pinned relay's requests that ask for a confirmation, at each of their paths, beside DELETE
# .../devices/{id}. To be read again from its source when the pin changes.
ROUTES_READ_FROM = "2.1.0"
AUTH_POST = {f"/_matrix/client/{v}/{p}" for v in ("r0", "v3") for p in (
    "account/password", "account/deactivate", "account/3pid/add", "delete_devices",
    "keys/device_signing/upload")} | {
    "/_matrix/client/unstable/keys/device_signing/upload",
    "/_matrix/client/v1/login/get_token",
    "/_matrix/client/unstable/org.matrix.msc3882/login/get_token",
}
AUTH_TYPES = {"m.login.password", "m.login.dummy"}
MAX_BODY = 1024 * 1024          # the front's own limit
MAX_RESPONSE = 64 * 1024        # a registration answer is small; more is not a settled answer
EXCHANGE_SECONDS = 250.0        # above the relay's own request_timeout (240 s): it settles first
WAIT_SECONDS = 10.0             # for the boundary
MAX_WAITING = 8                 # admission: more are refused at once
MAX_WORKERS = 32                # connections served at once; more are refused before any read
READ_SECONDS = 10.0             # to receive a whole request (headers and body)
WRITE_SECONDS = 10.0            # for each write of an answer to a caller
GRACE_SECONDS = 5.0             # for an exchange's worker to end once its socket is shut
PASS_REQUEST = ("content-type", "authorization", "user-agent", "x-forwarded-for", "accept", "host")
PASS_RESPONSE = ("content-type", "retry-after", "access-control-allow-origin",
                 "access-control-allow-methods", "access-control-allow-headers")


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


def systemd_invocation(unit: str) -> tuple[str, int, str] | None:
    """One reading of the relay unit: its invocation ID, main PID and control group, or None if
    it is not running or cannot be read (then registration stays closed)."""
    try:
        out = subprocess.run(["systemctl", "show", "-p", "InvocationID", "-p", "MainPID",
                              "-p", "ActiveState", "-p", "ControlGroup", unit], capture_output=True,
                             text=True, timeout=10, check=True).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    props = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if props.get("ActiveState") != "active" or not props.get("InvocationID") or not props.get("ControlGroup"):
        return None
    try:
        pid = int(props.get("MainPID", "0"))
    except ValueError:
        return None
    return (props["InvocationID"], pid, props["ControlGroup"]) if pid > 0 else None


class Guard:
    def __init__(self, backend: tuple[str, int], state: str, invocation, log=None,
                 exchange_seconds: float = EXCHANGE_SECONDS, wait_seconds: float = WAIT_SECONDS,
                 max_waiting: int = MAX_WAITING, activation: str | None = None,
                 activation_owner: int = 0, expected_cgroup: str | None = None,
                 grace_seconds: float = GRACE_SECONDS):
        self.backend = backend
        self.state = state
        self.invocation = invocation
        self.activation = activation
        self.activation_owner = activation_owner
        self.expected_cgroup = expected_cgroup
        self.grace_seconds = grace_seconds
        self.exchange_seconds = exchange_seconds
        self.wait_seconds = wait_seconds
        self.lock = threading.Lock()
        self.admission = threading.BoundedSemaphore(max_waiting)
        self.log = log or (lambda line: print(line, file=sys.stderr, flush=True))
        self.local = threading.local()
        self.paths = {name: os.path.join(state, name)
                      for name in ("initialized", "inflight", "quarantine", "boundary.lock")}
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
            if not self.activated():
                return "not activated"
            for name in ("quarantine", "inflight"):
                if os.path.lexists(self.paths[name]):
                    return name
        except OSError:
            return "state unreadable"
        return None

    def activated(self) -> bool:
        """The activation file exists, is a regular file owned by the expected owner (root), and
        nobody else may write it: this service cannot have made it."""
        if not self.activation:
            return False
        try:
            st = os.lstat(self.activation)
        except OSError:
            return False
        import stat as _stat
        return (_stat.S_ISREG(st.st_mode) and st.st_uid == self.activation_owner
                and not st.st_mode & 0o022)

    # ---------------------------------------------------------------- the boundary

    def exchange(self, method: str, target: str, headers: dict, body: bytes):
        """One POST register under the boundary. Returns (status, headers, body). The boundary,
        and the admission slot, stay held until the exchange with the relay has really ended."""
        if not self.admission.acquire(blocking=False):
            return busy()
        held = [self.admission.release]
        try:
            deadline = time.monotonic() + self.wait_seconds
            if not self.lock.acquire(timeout=self.wait_seconds):
                return busy()
            held.append(self.lock.release)
            try:
                fd = os.open(self.paths["boundary.lock"], os.O_RDWR | os.O_CREAT, 0o600)
            except OSError:
                return closed()
            held.append(lambda: os.close(fd))  # releases the flock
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
            dangling = getattr(self.local, "dangling", None)
            self.local.dangling = None

            def release():
                for undo in reversed(held):
                    undo()
            if dangling is not None:
                self.log("guard: an abandoned exchange is still ending; registration stays held")

                def reap():
                    dangling.finish()
                    release()
                threading.Thread(target=reap, daemon=True).start()
            else:
                release()

    def under_boundary(self, method, target, headers, body):
        if self.closed_reason():
            return closed()
        before = self.invocation()
        if before is None or len(before) != 3 or before[2] != self.expected_cgroup:
            return closed()  # not one verified reading of the relay in its own group
        record = {"invocation": before[0], "pid": before[1], "cgroup": before[2], "since": time.time()}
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
        enforced from outside the exchange. The guard opens the socket itself and keeps it, so
        shutting it at the deadline ends the exchange whichever object holds it then. Only an
        answer whose end is defined (Content-Length, or chunked to its last chunk) and of
        bounded size is definitive."""
        box: dict = {}
        started = time.monotonic()
        raw = socket.create_connection(self.backend, timeout=self.exchange_seconds)
        conn = http.client.HTTPConnection(*self.backend, timeout=self.exchange_seconds)
        conn.sock = raw

        def run():
            try:
                conn.request(method, target, body=body, headers=headers)
                resp = box["response"] = conn.getresponse()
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
        worker.join(max(0.0, self.exchange_seconds - (time.monotonic() - started)))
        if worker.is_alive():
            try:
                raw.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            worker.join(self.grace_seconds)
            abandoned = Abandoned(worker, box, conn, raw)
            if worker.is_alive():
                self.local.dangling = abandoned
            else:
                abandoned.finish()
            raise TimeoutError("exchange bound")
        close_all(box, conn, raw)
        if "error" in box:
            raise box["error"]
        return box["result"]

    def confirmed(self, method, target, headers, body):
        """A signed-in user's request that may carry a confirmation: forwarded only if that
        confirmation is an ordinary one (harmless_auth). Registration's state does not matter."""
        if not harmless_auth(body):
            return refused()
        return self.bounded(method, target, headers, body)

    def passthrough(self, method, target, headers):
        """A read-only GET: forwarded without the boundary, still bounded."""
        if self.closed_reason() == "not initialized":
            return closed()
        return self.bounded(method, target, headers, None)

    def bounded(self, method, target, headers, body):
        """Forward without the boundary. If the exchange is abandoned at the deadline and its
        worker lives on, this request's worker slot stays held (this thread waits) until that
        worker has ended and its resources are closed."""
        try:
            return self.forward(method, target, headers, body)
        except Exception:  # noqa: BLE001
            return unavailable()
        finally:
            dangling = getattr(self.local, "dangling", None)
            self.local.dangling = None
            if dangling is not None:
                dangling.finish()


class Abandoned:
    """An exchange cut at its deadline whose worker had not yet ended: finishing it waits for the
    worker, then closes its answer, connection and socket."""

    def __init__(self, worker, box, conn, raw):
        self.worker, self.box, self.conn, self.raw = worker, box, conn, raw

    def finish(self) -> None:
        self.worker.join()
        close_all(self.box, self.conn, self.raw)


def close_all(box: dict, conn, raw) -> None:
    """Close the answer, the connection and the socket: the answer's file holds the socket open
    otherwise."""
    for thing in (box.get("response"), conn, raw):
        try:
            if thing is not None:
                thing.close()
        except OSError:
            pass


def busy():
    body = json.dumps({"errcode": "M_LIMIT_EXCEEDED", "error": "Registration is busy: try again shortly.",
                       "retry_after_ms": 2000}).encode()
    return 429, {"Content-Type": "application/json"}, body


def closed():
    return 503, {"Content-Type": "application/json"}, matrix_error(
        "M_FORBIDDEN", "Registration is closed on this relay for now: ask its operator.")


def unavailable():
    return 503, {"Content-Type": "application/json"}, matrix_error(
        "M_UNKNOWN", "The relay did not complete this request: ask its operator.")


def refused():
    return 403, {"Content-Type": "application/json"}, matrix_error(
        "M_FORBIDDEN", "This request is not accepted by this relay.")


def harmless_auth(body: bytes) -> bool:
    """The body's confirmation is an ordinary one: there is none yet, it only
    names its session, or it is of a type in AUTH_TYPES. A body this and the relay could read
    differently (not JSON, a name twice, no object) is not harmless."""
    def once(pairs):
        names = [k for k, _ in pairs]
        if len(names) != len(set(names)):
            raise ValueError("a name twice")
        return dict(pairs)
    if not body:
        return True
    try:
        data = json.loads(body.decode("utf-8"), object_pairs_hook=once)
    except (ValueError, RecursionError):
        return False
    if not isinstance(data, dict):
        return False
    if "auth" not in data:
        return True
    auth = data["auth"]
    if not isinstance(auth, dict):
        return False
    if "type" not in auth:
        return set(auth) == {"session"}
    return isinstance(auth["type"], str) and auth["type"] in AUTH_TYPES


def route(method: str, target: str):
    """Which allowlist entry a raw request target is: ('post', path), ('get', path), ('auth', a
    label without the path's names) or None."""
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
    if method == "POST" and path in AUTH_POST:
        return ("auth", path)
    if method == "DELETE" and path.startswith("/_matrix/client/"):
        return ("auth", "client")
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
                length = int(self.headers.get("Content-Length", "0" if kind[0] == "auth" else ""))
            except ValueError:
                return refused()
            if not 0 <= length <= MAX_BODY:
                return refused()
            body = self.rfile.read(length)
            if len(body) != length:
                return refused()
            self.read_done()
            headers["Content-Length"] = str(length)
            if kind[0] == "auth":
                return guard.confirmed(method, self.path, headers, body)
            return guard.exchange(method, self.path, headers, body)

        def read_done(self):
            if hasattr(self.server, "request_read"):
                self.server.request_read(self.request)

        def answer(self, status, headers, body):
            try:
                self.request.settimeout(WRITE_SECONDS)  # a caller that never reads cannot hold a worker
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
                request.setblocking(False)  # never wait on the accept thread
                request.send(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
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

    def handle_error(self, request, client_address):
        """A caller that left mid-way is ordinary: no traceback (and nothing of the request)."""
        exc = sys.exc_info()[1]
        if not isinstance(exc, OSError):
            print(f"guard: request failed ({exc.__class__.__name__})", file=sys.stderr, flush=True)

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
    p.add_argument("--activation", required=True)
    p.add_argument("--cgroup", required=True, help="the relay unit's own control group")
    a = p.parse_args(argv)
    listen, backend = parse_hostport(a.listen), parse_hostport(a.backend)
    guard = Guard(backend, a.state, lambda: systemd_invocation(a.unit), activation=a.activation,
                  expected_cgroup=a.cgroup)
    server = BoundedServer(listen, make_handler(guard))
    guard.log(f"guard: listening on {a.listen}, registration {guard.closed_reason() or 'open'}")
    server.serve_forever()


if __name__ == "__main__":
    main()
