#!/usr/bin/env python3
"""The SSH tunnel from your machine to the pilot relay, with nothing to edit.

The pilot relay listens on 127.0.0.1:8008 of the relay machine only. This makes your machine's
127.0.0.1:8008 reach it through SSH access you already have, the way docs/two-machines.md
describes, without writing an SSH configuration by hand:

    scripts/relay-tunnel.py
    scripts/relay-tunnel.py --host <address> --user <account> [--port <n>] --key <file>
    scripts/relay-tunnel.py --from-ssh-config <host>

With no options it asks, one question at a time, for the relay machine's address, your account
on it, its SSH port and your key file; the second form takes the same values as options. Your
SSH configuration is not read. The third form is an explicit choice: it runs `ssh -G <host>` with
your own SSH configuration, which can run commands it names (a Match exec, for example), to find
that host's address, account, port and key; it says so before it runs, prints what it found, and
then uses those values exactly like the other forms. The tunnel itself never uses your SSH
configuration.

Needs Python 3, OpenSSH (ssh, ssh-keyscan, ssh-keygen) and, to see the listener, lsof (macOS)
or ss (Linux): all part of macOS with Apple's command line tools, and of usual Linux systems.

Either way:
- The relay machine's host key must match the SHA-256 fingerprint its operator gave you through
  a channel you trust. The script asks for it (or takes --fingerprint), reads the key the host
  presents, and stops unless they match. It never trusts a key on first use.
- It writes a one-off SSH configuration and known_hosts file in a new private folder (mode 700,
  removed when the tunnel ends), checks the settings ssh will actually use with that file alone,
  and stops on any difference.
- It checks that nothing listens on 127.0.0.1:8008, starts ssh in the foreground, checks that
  the listener is that ssh process on 127.0.0.1 only, and asks the relay for its versions list
  through the tunnel (plain HTTP to loopback, no proxy, at most 15 seconds in all). It checks
  again that ssh runs and owns the listener before it prints success.
- Then it prints `tunnel: relay at http://127.0.0.1:8008 answers (via ssh to <account>@<address>)`
  and keeps the tunnel up until you press Ctrl-C or close the terminal.

The versions answer shows that a relay answers through the tunnel; it does not prove which
relay. While the tunnel is up, any process and any account on your machine can reach
127.0.0.1:8008 (loopback is local, not private).

A route that needs a proxy or a jump host (for example gcloud's IAP) is not supported by this
script yet. Exit codes: 0 the tunnel ended by Ctrl-C; 1 refused or failed; 2 bad usage.
"""
import argparse
import ipaddress
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import socket
from pathlib import Path

PORT = 8008
ALIAS = "aip-pilot-relay"
FINGERPRINT_RE = re.compile(r"SHA256:[A-Za-z0-9+/]{43}")
USER_RE = re.compile(r"[a-z_][a-z0-9_.-]{0,31}")
HOSTNAME_RE = re.compile(r"(?=.{1,253}$)[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*")
ALIAS_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
LISTEN_SECONDS = 120   # long enough to type a key's passphrase
PROBE_SECONDS = 15
MAX_ANSWER = 64 * 1024


class Refused(Exception):
    pass


class Tools:
    """The programs this script runs, by absolute path, and the few calls it makes. Tests replace
    the instance; nothing on the command line or in the environment reaches it."""

    def __init__(self):
        self.ssh = self.find("ssh", ["/usr/bin/ssh"])
        self.keyscan = self.find("ssh-keyscan", ["/usr/bin/ssh-keyscan"])
        self.keygen = self.find("ssh-keygen", ["/usr/bin/ssh-keygen"])
        self.system = platform.system()
        if self.system == "Darwin":
            self.lsof = self.find("lsof", ["/usr/sbin/lsof"])
        else:
            self.ss = self.find("ss", ["/usr/bin/ss", "/usr/sbin/ss", "/bin/ss", "/sbin/ss"])

    @staticmethod
    def find(name, candidates):
        for path in candidates:
            if os.path.isfile(path) and os.access(path, os.X_OK):
                return path
        raise Refused(f"{name} was not found at {', '.join(candidates)}")

    def run(self, argv, stdin=None, timeout=30):
        """Runs a program with a minimal environment; returns (exit code, stdout, stderr)."""
        env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": os.environ.get("HOME", "/"), "LANG": "C"}
        try:
            done = subprocess.run(argv, input=stdin, capture_output=True, text=True, timeout=timeout, env=env)
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise Refused(f"{Path(argv[0]).name} could not be run ({exc.__class__.__name__})") from None
        return done.returncode, done.stdout, done.stderr

    def start(self, argv):
        """Starts the tunnel in the foreground: it shares this terminal, so ssh can ask for a key's
        passphrase. Only SSH_AUTH_SOCK is passed on (for a key held by your SSH agent)."""
        env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": os.environ.get("HOME", "/"), "LANG": "C"}
        if os.environ.get("SSH_AUTH_SOCK"):
            env["SSH_AUTH_SOCK"] = os.environ["SSH_AUTH_SOCK"]
        return subprocess.Popen(argv, env=env)

    def listeners(self, port):
        """[(pid, address)] of every TCP listener on `port`, any address."""
        if self.system == "Darwin":
            code, out, _ = self.run([self.lsof, "-nP", f"-iTCP:{port}", "-sTCP:LISTEN", "-F", "pn"])
            if code not in (0, 1):
                raise Refused("lsof could not list the listeners")
            found, pid = [], None
            for line in out.splitlines():
                if line.startswith("p"):
                    pid = int(line[1:])
                elif line.startswith("n") and pid is not None:
                    found.append((pid, line[1:].rsplit(":", 1)[0]))
            return found
        code, out, _ = self.run([self.ss, "-Hltnp", f"sport = :{port}"])
        if code != 0:
            raise Refused("ss could not list the listeners")
        found = []
        for line in out.splitlines():
            fields = line.split()
            if len(fields) < 4:
                continue
            address = fields[3].rsplit(":", 1)[0].strip("[]")
            pids = [int(p) for p in re.findall(r"pid=(\d+)", line)] or [None]
            found += [(pid, address) for pid in pids]
        return found

    @staticmethod
    def versions(port, end):
        """GET /_matrix/client/versions on 127.0.0.1:`port` (HTTP/1.0: no proxy, no redirect
        followed), every wait bounded by the time left until `end` (time.monotonic()). Returns
        (status, body)."""
        left = end - time.monotonic()
        if left <= 0:
            raise TimeoutError("no time left")
        with socket.create_connection(("127.0.0.1", port), timeout=left) as conn:
            conn.sendall(b"GET /_matrix/client/versions HTTP/1.0\r\nHost: 127.0.0.1\r\n"
                         b"Accept: application/json\r\n\r\n")
            data = b""
            while True:
                left = end - time.monotonic()
                if left <= 0:
                    raise TimeoutError("the answer did not end in time")
                conn.settimeout(left)
                chunk = conn.recv(65536)
                if not chunk:
                    break
                data += chunk
                if len(data) > MAX_ANSWER + 16384:
                    raise Refused("the relay's answer is larger than expected")
        head, sep, body = data.partition(b"\r\n\r\n")
        status = head.split(b"\r\n", 1)[0].split()
        if not sep or len(status) < 2 or not status[0].startswith(b"HTTP/1.") or not status[1].isdigit():
            raise ValueError("not an HTTP answer")
        return int(status[1]), body


def plain(text, what):
    """A value going into the SSH configuration: printable, no quote, backslash, % or $ (which
    ssh would expand), no leading or trailing space."""
    if not isinstance(text, str) or not text or text != text.strip() \
            or any(ord(c) < 32 or ord(c) == 127 or c in '"\\%$' for c in text):
        raise Refused(f"the {what} has a character this script does not accept: {text!r}")
    return text


def check_host(host):
    plain(host, "host address")
    try:
        ipaddress.ip_address(host)
        return host
    except ValueError:
        pass
    if not HOSTNAME_RE.fullmatch(host):
        raise Refused(f"the host address is neither an IP address nor a host name: {host!r}")
    return host


def check_user(user):
    if not USER_RE.fullmatch(plain(user, "account")):
        raise Refused(f"the account name is not a usual one (lowercase letters, digits, _ . -): {user!r}")
    return user


def check_port(port):
    if not re.fullmatch(r"[1-9][0-9]{0,4}", str(port)) or not 1 <= int(port) <= 65535:
        raise Refused(f"the SSH port must be a number from 1 to 65535: {port!r}")
    return int(port)


def check_key(key):
    path = Path(plain(key, "key file")).expanduser()
    if not path.is_absolute():
        path = Path.cwd() / path
    plain(str(path), "key file")
    if not path.is_file():
        raise Refused(f"the key file {path} does not exist")
    return str(path)


def check_fingerprint(text):
    text = text.strip()
    if not FINGERPRINT_RE.fullmatch(text):
        raise Refused("a fingerprint looks like SHA256: followed by 43 letters, digits, + or /")
    return text


def from_ssh_config(alias, tools):
    """Your own SSH configuration's address, account, port and key for `alias`, read once with
    `ssh -G`. This runs your configuration (an explicit choice: --from-ssh-config)."""
    if not ALIAS_RE.fullmatch(alias):
        raise Refused(f"not a plain SSH host name: {alias!r}")
    code, out, _ = tools.run([tools.ssh, "-G", alias])
    if code != 0:
        raise Refused(f"your SSH configuration could not be read for {alias}")
    values = {}
    for line in out.splitlines():
        key, _, value = line.partition(" ")
        values.setdefault(key, []).append(value)
    for key in ("proxycommand", "proxyjump"):
        if any(v.lower() != "none" for v in values.get(key, [])):
            raise Refused(f"{alias} needs a proxy or a jump host ({key}): this script does not support that route yet")
    keys = [k for k in values.get("identityfile", []) if os.path.isfile(os.path.expanduser(k))]
    if len(keys) != 1:
        raise Refused(f"{alias}: found {len(keys)} key files that exist; name one with --key")
    host, user, port = (values.get(k, [""])[0] for k in ("hostname", "user", "port"))
    return check_host(host), check_user(user), check_port(port), check_key(keys[0])


def host_key(host, port, fingerprint, tools):
    """The one ED25519 host key `host` presents, if its fingerprint is `fingerprint`."""
    code, out, _ = tools.run([tools.keyscan, "-T", "10", "-t", "ed25519", "-p", str(port), host], timeout=20)
    lines = [l for l in out.splitlines() if l and not l.startswith("#")]
    if code != 0 or len(lines) != 1:
        raise Refused(f"{host} did not present exactly one ED25519 host key (got {len(lines)})")
    fields = lines[0].split()
    if len(fields) != 3 or fields[1] != "ssh-ed25519" or not re.fullmatch(r"[A-Za-z0-9+/]+={0,2}", fields[2]):
        raise Refused(f"{host}'s host key answer is not one ED25519 key")
    code, out, _ = tools.run([tools.keygen, "-l", "-E", "sha256", "-f", "-"], stdin=f"x {fields[1]} {fields[2]}\n")
    got = out.split()
    if code != 0 or len(got) < 2 or not FINGERPRINT_RE.fullmatch(got[1]):
        raise Refused("the host key's fingerprint could not be computed")
    if got[1] != fingerprint:
        raise Refused(f"{host} presents a host key with fingerprint {got[1]}, not {fingerprint}: "
                      "do not connect; ask the relay machine's operator")
    name = host if port == 22 else f"[{host}]:{port}"
    return f"{name} {fields[1]} {fields[2]}\n"


def write_new(path, text):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(text)


def config_text(host, user, port, key, folder):
    known = plain(str(Path(folder) / "known_hosts"), "folder")
    lines = [f"Host {ALIAS}", f"    HostName {host}", f"    User {user}", f"    Port {port}",
             f'    IdentityFile "{key}"', "    IdentitiesOnly yes", f'    UserKnownHostsFile "{known}"',
             "    GlobalKnownHostsFile /dev/null", "    KnownHostsCommand none", "    StrictHostKeyChecking yes",
             "    UpdateHostKeys no", "    VerifyHostKeyDNS no", "    CheckHostIP no", "    ProxyJump none",
             "    ProxyCommand none", "    ForkAfterAuthentication no", "    SessionType none", "    RequestTTY no",
             "    ControlMaster no", "    ControlPath none", "    ForwardAgent no", "    ForwardX11 no",
             "    GatewayPorts no", "    PermitLocalCommand no", "    AddKeysToAgent no", "    ExitOnForwardFailure yes",
             "    ServerAliveInterval 15", "    ServerAliveCountMax 3",
             f"    LocalForward 127.0.0.1:{PORT} 127.0.0.1:{PORT}"]
    return "\n".join(lines) + "\n"


def expected_settings(host, user, port, key, folder):
    return {"hostname": [host], "user": [user], "port": [str(port)], "identityfile": [key],
            "identitiesonly": ["yes"], "userknownhostsfile": [str(Path(folder) / "known_hosts")],
            "globalknownhostsfile": ["/dev/null"], "stricthostkeychecking": ["true"], "updatehostkeys": ["false"],
            "verifyhostkeydns": ["false"], "checkhostip": ["no"], "forkafterauthentication": ["no"],
            "sessiontype": ["none"], "requesttty": ["false"], "controlmaster": ["false"], "forwardagent": ["no"],
            "forwardx11": ["no"], "gatewayports": ["no"], "permitlocalcommand": ["no"], "addkeystoagent": ["false"],
            "exitonforwardfailure": ["yes"], "clearallforwardings": ["no"], "tunnel": ["false"],
            "localforward": [f"[127.0.0.1]:{PORT} [127.0.0.1]:{PORT}"]}


# Settings that must not be set at all (ssh -G leaves out a setting that is none).
ABSENT = ("proxycommand", "proxyjump", "knownhostscommand", "controlpath", "remoteforward", "dynamicforward",
          "localcommand", "remotecommand", "include")


def check_settings(config, expected, tools):
    """The settings ssh will use with this configuration file alone, compared in code."""
    code, out, _ = tools.run([tools.ssh, "-G", "-F", config, ALIAS])
    if code != 0:
        raise Refused("ssh could not read the tunnel's configuration")
    got = {}
    for line in out.splitlines():
        key, _, value = line.partition(" ")
        got.setdefault(key, []).append(value)
    problems = [f"{k} is {got.get(k)}, expected {v}" for k, v in expected.items() if got.get(k) != v]
    problems += [f"{k} is set ({got[k]})" for k in ABSENT if k in got]
    if problems:
        raise Refused("the tunnel's settings are not the expected ones: " + "; ".join(problems))


def wait_listener(child, tools, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if child.poll() is not None:
            raise Refused(f"ssh ended (exit {child.returncode}) before the tunnel was up")
        found = tools.listeners(PORT)
        if found:
            if any(pid != child.pid or address != "127.0.0.1" for pid, address in found):
                raise Refused(f"the listeners on port {PORT} are not only this ssh on 127.0.0.1: {found}")
            return
        time.sleep(0.5)
    raise Refused(f"the tunnel did not start listening within {seconds} s")


def probe(tools, seconds):
    """The relay's versions list through the tunnel, within `seconds` in all."""
    end, last = time.monotonic() + seconds, "no answer"
    while time.monotonic() < end:
        try:
            status, body = tools.versions(PORT, end)
            if status != 200:
                raise Refused(f"the answer through the tunnel is HTTP {status}, not a relay's versions list")
            if len(body) > MAX_ANSWER:
                raise Refused("the relay's answer is larger than expected")
            answer = json.loads(body)
            versions = answer.get("versions") if isinstance(answer, dict) else None
            if isinstance(versions, list) and versions and all(isinstance(v, str) for v in versions):
                return
            raise Refused("the answer through the tunnel is not a relay's versions list")
        except (OSError, ValueError) as exc:  # TimeoutError and ConnectionRefusedError are OSErrors
            last = exc.__class__.__name__
            time.sleep(max(0.0, min(1.0, end - time.monotonic())))
    raise Refused(f"no relay answered through the tunnel within {seconds} s ({last}); "
                  "is the relay running on the relay machine?")


def still_up(child, tools):
    """Right before success is printed: ssh still runs and still owns the only listener."""
    if child.poll() is not None:
        raise Refused(f"ssh ended (exit {child.returncode}) while the relay was being checked")
    found = tools.listeners(PORT)
    if not found or any(pid != child.pid or address != "127.0.0.1" for pid, address in found):
        raise Refused(f"the listener on port {PORT} is no longer only this ssh on 127.0.0.1: {found}")


def parse(argv):
    p = argparse.ArgumentParser(prog="relay-tunnel.py", description="The SSH tunnel to the pilot relay.")
    p.add_argument("--host")
    p.add_argument("--user")
    p.add_argument("--port", default="22")
    p.add_argument("--key")
    p.add_argument("--from-ssh-config", metavar="HOST")
    p.add_argument("--fingerprint")
    args = p.parse_args(argv)
    explicit = [args.host, args.user, args.key]
    if args.from_ssh_config:
        if any(explicit) or args.port != "22":
            p.error("--from-ssh-config takes no --host, --user, --port or --key")
    elif any(explicit) and not all(explicit):
        p.error("give --host, --user and --key (and --port if not 22), or --from-ssh-config <host>, or nothing")
    args.interactive = not args.from_ssh_config and not any(explicit)
    return args


def ask_route(ask):
    """With no options: the address, account, port and key, one question at a time. Your SSH
    configuration is not read (that is --from-ssh-config, an explicit choice)."""
    host = check_host(ask("The relay machine's address: ").strip())
    user = check_user(ask("Your account on it: ").strip())
    port = check_port(ask("Its SSH port [22]: ").strip() or "22")
    key = check_key(ask("Your SSH key file for it (for example ~/.ssh/id_ed25519): ").strip())
    return host, user, port, key


def discover(alias, tools, out):
    out(f"tunnel: --from-ssh-config runs your own SSH configuration for {alias} (ssh -G), which can "
        "run commands it names (a Match exec, for example), to find its address, account, port and key")
    host, user, port, key = from_ssh_config(alias, tools)
    out(f"tunnel: from your SSH configuration for {alias}: {user}@{host}, port {port}, key {key}")
    out("tunnel: the tunnel itself does not use your SSH configuration")
    return host, user, port, key


def main(argv=None, tools=None, ask=input, out=print):
    args = parse(sys.argv[1:] if argv is None else argv)
    folder, child = None, None
    try:
        tools = tools or Tools()
        if args.interactive:
            host, user, port, key = ask_route(ask)
        elif args.from_ssh_config:
            host, user, port, key = discover(args.from_ssh_config, tools, out)
        else:
            host, user, port, key = check_host(args.host), check_user(args.user), check_port(args.port), check_key(args.key)
        fingerprint = check_fingerprint(args.fingerprint if args.fingerprint else
                                        ask("SHA-256 fingerprint of the relay machine's host key, as its operator gave it to you: "))
        if tools.listeners(PORT):
            raise Refused(f"something already listens on port {PORT} here; stop it (or an earlier tunnel) first")
        known = host_key(host, port, fingerprint, tools)
        out(f"tunnel: {host}'s host key matches {fingerprint}")
        folder = tempfile.mkdtemp(prefix="aip-tunnel-")
        folder = os.path.realpath(folder)
        write_new(os.path.join(folder, "known_hosts"), known)
        config = os.path.join(folder, "ssh_config")
        write_new(config, config_text(host, user, port, key, folder))
        check_settings(config, expected_settings(host, user, port, key, folder), tools)
        child = tools.start([tools.ssh, "-N", "-F", config, ALIAS])
        wait_listener(child, tools, LISTEN_SECONDS)
        probe(tools, PROBE_SECONDS)
        still_up(child, tools)
        out(f"tunnel: relay at http://127.0.0.1:{PORT} answers (via ssh to {user}@{host})")
        out("tunnel: keep this terminal open; Ctrl-C ends the tunnel")
        code = child.wait()
        raise Refused(f"the tunnel ended (ssh exited with {code})")
    except KeyboardInterrupt:
        out("tunnel: ended")
        return 0
    except (Refused, EOFError) as exc:
        print(f"tunnel: refused: {exc}" if isinstance(exc, Refused) else "tunnel: stopped", file=sys.stderr)
        return 1
    finally:
        if child is not None and child.poll() is None:
            child.send_signal(signal.SIGTERM)
            try:
                child.wait(5)
            except subprocess.TimeoutExpired:
                child.kill()
        if folder:
            shutil.rmtree(folder, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
