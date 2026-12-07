#!/usr/bin/python3 -IS
"""Read-only GitHub lookups for the review seat, whose sandbox cannot run sudo.

Installed as /usr/local/bin/aip-gh-review-service (root, 0755) and run by systemd as a dynamic,
unprivileged user on the socket /run/aip-github/review.sock (group comms, 0660: only the comms
account's processes, and root, can connect). See docs/agent-github-identity.md.

One request per connection: one line of JSON, at most 4 KiB, {"argv": [...]}, which must be
received in full within 10 seconds (a limit on receiving the request, not on the lookup); one line
of JSON back. The argv is the command line of aip-gh-review (the reviewed launcher, imported from
/usr/local/bin/aip-gh-review after its root-ownership is checked) and is validated by that
launcher's own parse(); this service answers only its two reads:
    ["pr", "<number>"]   ["checks", "<sha>"]
The reply is the launcher's JSON object, or {"refused": "<reason>"}.

No token at all: the repository is public, so the reads are made without one, and the broker is
never run. Posting the review status is not supported: every comms seat shares one UID, so a post
open to the socket would let any builder submit a status attributed to the review App. A write path
needs a distinct reviewer identity, provisioned and reviewed on its own.

Bounded: at most MAX_CLIENTS connections at once (more are refused at once), 4 KiB per request.
Every request leaves one audit line on stderr (the journal): the caller's PID and UID, the
operation and its validated arguments, and the outcome. No GitHub body.
"""
import importlib.machinery
import importlib.util
import json
import os
import socket
import stat
import struct
import sys
import threading
import time

LAUNCHER = "/usr/local/bin/aip-gh-review"
MAX_REQUEST = 4096
DEADLINE = 10.0
MAX_CLIENTS = 4
SD_LISTEN_FDS_START = 3


class Refused(Exception):
    pass


def root_file(path, lstat=os.lstat):
    """A regular file, and every directory above it, root-owned with no group or other write, and
    no link anywhere on the way (the installed paths need none)."""
    parts = path.split("/")[1:]
    if not path.startswith("/") or any(p in ("", ".", "..") for p in parts):
        raise Refused(f"not a plain absolute path: {path}")
    current = "/"
    for i, part in enumerate(["", *parts]):
        if part:
            current = f"{current.rstrip('/')}/{part}"
        try:
            st = lstat(current)
        except OSError:
            raise Refused(f"{current} is missing") from None
        last = i == len(parts)
        if stat.S_ISLNK(st.st_mode) or st.st_uid != 0 or st.st_mode & 0o022 \
                or (last and not stat.S_ISREG(st.st_mode)) or (not last and not stat.S_ISDIR(st.st_mode)):
            raise Refused(f"{current} is not a root-controlled {'file' if last else 'directory'}")


def load_launcher(path=LAUNCHER, lstat=os.lstat):
    root_file(path, lstat)
    loader = importlib.machinery.SourceFileLoader("aip_gh_review", path)
    spec = importlib.util.spec_from_loader("aip_gh_review", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def read_request(conn, deadline=DEADLINE):
    """One line of at most MAX_REQUEST bytes, received in full within `deadline` seconds (a limit
    on receiving the request only)."""
    end = time.monotonic() + deadline
    data = b""
    while b"\n" not in data:
        left = end - time.monotonic()
        if left <= 0:
            raise Refused("the request did not arrive in time")
        conn.settimeout(left)
        try:
            chunk = conn.recv(MAX_REQUEST + 1 - len(data))
        except socket.timeout:
            raise Refused("the request did not arrive in time") from None
        if not chunk:
            raise Refused("the request ended before its end of line")
        data += chunk
        if len(data) > MAX_REQUEST:
            raise Refused("the request is too large")
    line, _, rest = data.partition(b"\n")
    if rest:
        raise Refused("one request per connection")
    try:
        request = json.loads(line)
    except ValueError:
        raise Refused("the request is not JSON") from None
    argv = request.get("argv") if isinstance(request, dict) else None
    if not isinstance(request, dict) or set(request) != {"argv"} or not isinstance(argv, list) \
            or not all(isinstance(a, str) for a in argv):
        raise Refused("the request must be exactly {\"argv\": [strings]}")
    return argv


def peer(conn):
    pid, uid, gid = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
    return pid, uid


def handle(conn, launcher, seams):
    """One connection: the request, the checks, the operation, the reply and the audit line."""
    pid, uid = peer(conn)
    audit = {"pid": pid, "uid": uid}
    try:
        argv = read_request(conn, seams.get("deadline", DEADLINE))
        try:
            op, args = launcher.parse(["aip-gh-review", *argv])
        except launcher.Usage:
            raise Refused("not one of: pr <number>, checks <sha>, post <number> <sha> <state> <review-row>") from None
        audit.update(op=op, args=args)
        if op not in ("pr", "checks"):
            raise Refused("this service only reads (pr, checks); posting a status is not supported")
        api, repo = seams["config"] if "config" in seams else launcher.read_config()
        base = f"{api}/repositories/{repo}"
        open_url = seams.get("open_url") or launcher.opener()
        # No token: the repository is public, and the broker is never run.
        if op == "pr":
            out = launcher.op_pr(base, args[0], None, open_url)
        else:
            out = launcher.op_checks(base, args[0], None, open_url)
        audit["outcome"] = "done"
    except (Refused, getattr(launcher, "Refused", Refused)) as exc:
        out = {"refused": str(exc)}
        audit["outcome"] = f"refused: {exc}"
    try:
        conn.sendall((json.dumps(out, sort_keys=True) + "\n").encode())
    except OSError:
        pass
    print("aip-gh-review-service: " + json.dumps(audit, sort_keys=True), file=sys.stderr, flush=True)


def serve(listener, launcher, seams=None, stop=None):
    """Accepts connections, at most MAX_CLIENTS at once; one more is refused at once."""
    seams = seams or {}
    slots = threading.BoundedSemaphore(seams.get("max_clients", MAX_CLIENTS))
    listener.settimeout(0.5)
    while not (stop and stop.is_set()):
        try:
            conn, _ = listener.accept()
        except socket.timeout:
            continue
        if not slots.acquire(blocking=False):
            with conn:
                try:
                    conn.sendall(b'{"refused": "the service is busy; try again"}\n')
                except OSError:
                    pass
            continue

        def run(c=conn):
            try:
                with c:
                    handle(c, launcher, seams)
            finally:
                slots.release()
        threading.Thread(target=run, daemon=True).start()


def main():
    if os.environ.get("LISTEN_PID") != str(os.getpid()) or os.environ.get("LISTEN_FDS") != "1":
        print("aip-gh-review-service: refused: must be started by its systemd socket", file=sys.stderr)
        return 1
    try:
        launcher = load_launcher()
    except Refused as exc:
        print(f"aip-gh-review-service: refused: {exc}", file=sys.stderr)
        return 1
    listener = socket.socket(fileno=SD_LISTEN_FDS_START)
    serve(listener, launcher)
    return 0


if __name__ == "__main__":
    sys.exit(main())
