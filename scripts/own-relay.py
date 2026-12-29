#!/usr/bin/env python3
"""Your own relay in one command (Decision 008, docs/decisions/008-your-own-relay.md).

Run on a fresh Debian 12 server, as root, from a clone of the project:

  sudo python3 -I scripts/own-relay.py install <name> --ssh-from <addr>... --allow-from <addr>...
  sudo python3 -I scripts/own-relay.py open | restrict --allow-from <addr>...
  sudo python3 -I scripts/own-relay.py invite [--batch N] [--days N] | invites | uninvite <handle> | uninvite --all
  sudo python3 -I scripts/own-relay.py accounts | disable <account>
  sudo python3 -I scripts/own-relay.py stop | start | rollback | status | teardown

Every relay setting below is the pinned relay's own (Tuwunel 2.1.0, tuwunel-example.toml at
tag v2.1.0). Nothing here reads or changes anything at the server's provider.
"""
from __future__ import annotations

import argparse
import base64
import calendar
import contextlib
import errno
import fcntl
import grp
import hashlib
import http.client
import io
import ipaddress
import json
import os
import pty
import pwd
import re
import secrets
import select
import shutil
import socket
import ssl
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

# ---------------------------------------------------------------- pins

RELAY_VERSION = "2.1.0"
RELAY_PINS = {  # as scripts/relay-pins.sh: the archive, then the binary inside it
    "x86_64": ("release-default-x86_64-v1-linux-gnu",
               "05c686aeae2c8ef01d288de844347c0630cd982862b5f9cbb8972cd20dc424a4",
               "099f497c4dbf5c1a17e750d5040fc4092073ed024d434a0e8c9434aacb51730a"),
    "aarch64": ("release-default-aarch64-v8-linux-gnu",
                "9e657ae6b960b93b215f6926e91c02e22fe478576cea765d13a4812f54386049",
                "107647699911998649d462f9d3e6c967d2d34f54a942abc3995ea0a61a4c7303"),
}
CADDY_VERSION = "2.11.9"
CADDY_PINS = {  # the release archive (its SHA-512 matched caddy_2.11.9_checksums.txt), then the binary
    "x86_64": ("linux_amd64", "5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb",
               "a563843e11cbce39c557bd429ebb787d56f49d51d9bbb3292cd9b36b37a60cdf"),
    "aarch64": ("linux_arm64", "5e377cff994fc9362a6fcf695c53f226cfca3a3ef85bd3a3687cf252d6310165",
                "762d7763ed8e303d50bf11fb0274627266907ea8c170720d7d9a6fd0b9bf5c65"),
}

# ---------------------------------------------------------------- places

ROOT = Path(os.environ.get("AIP_RELAY_TEST_ROOT", "/"))  # tests only: a scratch root


def at(path: str) -> Path:
    return ROOT / path.lstrip("/")


STATE = "/var/lib/aip-relay"            # root, 0711: markers and the command's own state
DATA = "/var/lib/aip-relay/data"        # the relay's database, its user only
FRONT = "/var/lib/aip-relay/front"      # Caddy's certificates, its user only
LIB = "/usr/local/lib/aip-relay"        # the two pinned binaries
ETC = "/etc/aip-relay"                  # configuration
UNITS = {
    "aip-relay.service": "/etc/systemd/system/aip-relay.service",
    "aip-relay-front.service": "/etc/systemd/system/aip-relay-front.service",
    "aip-relay-firewall.service": "/etc/systemd/system/aip-relay-firewall.service",
    "aip-relay-guard.service": "/etc/systemd/system/aip-relay-guard.service",
}
JOURNAL_CONF = "/etc/systemd/journald@aip-relay.conf"
USERS = ("aip-relay", "aip-relay-front", "aip-relay-guard")
NFT_TABLE = "aip_relay"
BACKEND_PORT = 6167
GUARD_PORT = 6168                       # the registration guard (scripts/relay-guard.py), loopback
GUARD = "/var/lib/aip-relay/guard"      # the guard's state, its user only
GUARD_SCRIPT = f"{LIB}/relay-guard.py"
ACTIVATION = f"{ETC}/registration-activated"  # root's: the guard reads it and cannot write it
ACTIVATION_OWNER = 0
TEMP_DIRS = (f"{STATE}/.tmp", f"{LIB}/.tmp", f"{ETC}/.tmp")  # this command's temporary files, by disk
ROLLBACKS = f"{STATE}/.rollback"        # the firewall's previous rules, while a change is unconfirmed
CONFIRM_POST = tuple(f"/_matrix/client/{v}/{p}" for v in ("r0", "v3") for p in (  # relay-guard.py's AUTH_POST
    "account/password", "account/deactivate", "account/3pid/add", "delete_devices",
    "keys/device_signing/upload")) + (
    "/_matrix/client/unstable/keys/device_signing/upload",
    "/_matrix/client/v1/login/get_token",
    "/_matrix/client/unstable/org.matrix.msc3882/login/get_token")
RELAY_CGROUP = "/system.slice/aip-relay.service"  # the relay unit's own control group
MARK_STOPPED = f"{STATE}/stopped"
MARK_INCOMPLETE = f"{STATE}/incomplete"
MARK_CLOSING = f"{STATE}/closing"  # `uninvite --all` began and has not ended CLEAN: no start with registration on
MANIFEST = f"{STATE}/owned.json"
ACCESS = f"{STATE}/access.json"
INVITES = f"{STATE}/invites.json"       # handles, expiry and uses as last seen: never tokens
STATIC_TOKEN = f"{STATE}/static-token"  # meets the relay's startup check only; never shown
LOCK = "/run/aip-relay.lock"  # in /run (root's, not world-writable), outside STATE, never removed
MAX_REQUEST = "10 MiB"  # the relay refuses less; the front enforces 1 MB (render_caddyfile)
CONFIRM_SECONDS = 120


class Stop(Exception):
    """A refusal or failure, with what to do next."""


def say(msg: str) -> None:
    print(f"own-relay: {msg}", flush=True)


# ---------------------------------------------------------------- rendering (pure)

def toml_str(value: str) -> str:
    if any(ord(c) < 32 for c in value) or '"' in value or "\\" in value:
        raise Stop("a configuration value holds a character it cannot hold")
    return f'"{value}"'


def render_relay_toml(name: str, static_token: str, registration: bool) -> str:
    """The relay's configuration (Decision 008, 'The relay's configuration')."""
    return "\n".join([
        "# Written by scripts/own-relay.py (Decision 008). Rewritten by install: do not edit.",
        "[global]",
        f"server_name = {toml_str(name)}",
        f"database_path = {toml_str(DATA)}",
        "",
        "[global.http]",
        'ip_source = "rightmost_x_forwarded_for"',
        f"max_request_size = {toml_str(MAX_REQUEST)}",
        "",
        "[global.http.listen]",
        'address = ["127.0.0.1"]',
        f"port = {BACKEND_PORT}",
        "",
        "[global.registration]",
        f"enable = {'true' if registration else 'false'}",
        f"token = {toml_str(static_token)}",
        "yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = false",
        "grant_admin_to_first_user = false",
        "",
        "[global.registration.guests]",
        "enable = false",
        "",
        "[global.federation]",
        "enable = false",
        "",
        "[global.rooms]",
        "federate_by_default = false",
        "",
        "[global.rooms.redaction]",
        "save_unredacted_events = false",
        "",
        "[global.presence]",
        "allow_local = false",
        "allow_incoming = false",
        "allow_outgoing = false",
        "",
        "[global.media.url_preview]",
        "domain_contains_allowlist = []",
        "domain_explicit_allowlist = []",
        "url_contains_allowlist = []",
        "",
        "[global.logging]",
        'filter = "warn"',
        "colors = false",
        "",
    ])


def render_caddyfile(name: str, access: dict, internal_tls: bool = False) -> str:
    """The front. Only the client API, except media, reaches the relay; while restricted, only
    the listed direct peers do (remote_ip, never a forwarded header). No access log."""
    tls = "tls internal" if internal_tls else (
        "tls {\n\t\tissuer acme {\n\t\t\tdisable_http_challenge\n\t\t}\n\t}")
    if access["mode"] == "restricted":
        peers = " ".join(access["allow"])
        matcher = f"\t@outsider not remote_ip {peers}\n"
        # A Matrix-style refusal, so a client reads it as one (the program: relay-access-refused).
        gate = ("\t\theader @outsider Content-Type application/json\n"
                "\t\trespond @outsider `{\"errcode\":\"M_FORBIDDEN\",\"error\":\"This relay is not open to this address.\"}` 403\n")
    else:
        matcher = gate = ""
    return (
        "# Written by scripts/own-relay.py (Decision 008). Rewritten by install: do not edit.\n"
        "{\n"
        "\tadmin off\n"
        "\tpersist_config off\n"
        "\tauto_https disable_redirects\n"
        f"\tstorage file_system {{\n\t\troot {FRONT}\n\t}}\n"
        "\tservers {\n\t\tprotocols h1 h2\n\t}\n"
        "}\n\n"
        f"{name}:443 {{\n"
        f"\t{tls}\n"
        f"{matcher}"
        "\t@media path /_matrix/media/* /_matrix/client/v1/media/*\n"
        "\t@client path /_matrix/client/*\n"
        "\t@register path /_matrix/client/r0/register /_matrix/client/v3/register\n"
        # An invitation is for registering only: what asks for a confirmation goes to the guard.
        "\t@confirm {\n\t\tmethod POST\n\t\tpath " + " ".join(CONFIRM_POST) + "\n\t}\n"
        "\t@delete {\n\t\tmethod DELETE\n\t\tpath /_matrix/client/*\n\t}\n"
        "\t@registerlike path_regexp registerlike (?i)^/_matrix/client/.*register\n"
        "\t# route keeps this order (outside a route, Caddy sorts respond before reverse_proxy)\n"
        "\troute {\n"
        f"{gate}"
        "\t\trequest_body {\n\t\t\tmax_size 1MB\n\t\t}\n"
        "\t\trespond @media 404\n"
        "\t\t# registration only through the guard (Decision 017): the relay's two exact routes,\n"
        "\t\t# and anything else that looks like one, which the guard refuses\n"
        f"\t\treverse_proxy @register 127.0.0.1:{GUARD_PORT}\n"
        f"\t\treverse_proxy @registerlike 127.0.0.1:{GUARD_PORT}\n"
        "\t\t# an invitation is for registering only: the guard refuses it anywhere else\n"
        f"\t\treverse_proxy @confirm 127.0.0.1:{GUARD_PORT}\n"
        f"\t\treverse_proxy @delete 127.0.0.1:{GUARD_PORT}\n"
        f"\t\treverse_proxy @client 127.0.0.1:{BACKEND_PORT}\n"
        "\t\trespond 404\n"
        "\t}\n"
        "}\n"
    )


def render_nft(ssh_from: list[str]) -> str:
    """Inbound: established, loopback, ICMP, DHCP replies, SSH from the given addresses, 443.
    Everything else is dropped, port 80 included."""
    v4 = [a for a in ssh_from if ipaddress.ip_network(a, strict=False).version == 4]
    v6 = [a for a in ssh_from if ipaddress.ip_network(a, strict=False).version == 6]
    lines = [
        "# Written by scripts/own-relay.py (Decision 008). Rewritten by install: do not edit.",
        f"table inet {NFT_TABLE}",
        f"delete table inet {NFT_TABLE}",
        f"table inet {NFT_TABLE} {{",
        "\tcomment \"aip-relay @FINGERPRINT@\"",
        "\tchain input {",
        "\t\ttype filter hook input priority filter; policy drop;",
        "\t\tct state established,related accept",
        "\t\tct state invalid drop",
        '\t\tiif "lo" accept',
        "\t\tmeta l4proto icmp accept",
        "\t\tmeta l4proto ipv6-icmp accept",
        "\t\tudp sport 67 udp dport 68 accept",
        "\t\tudp sport 547 udp dport 546 accept",
    ]
    if v4:
        lines.append(f"\t\ttcp dport 22 ip saddr {{ {', '.join(v4)} }} accept")
    if v6:
        lines.append(f"\t\ttcp dport 22 ip6 saddr {{ {', '.join(v6)} }} accept")
    lines += ["\t\ttcp dport 443 accept", "\t}", "}", ""]
    text = "\n".join(lines)
    return text.replace("@FINGERPRINT@", hashlib.sha256(text.encode()).hexdigest()[:16])


def nft_fingerprint(text: str | None) -> str | None:
    """The fingerprint a rules file puts in the live table; None for 'no table'."""
    if text is None:
        return None
    m = re.search(r'comment "aip-relay ([0-9a-f]{16})"', text)
    return m.group(1) if m else "unknown"


def live_fingerprint(host: "Host") -> str | None:
    """The fingerprint of the table in force: None if there is none. Raises if it cannot be read."""
    tables = host.run(["nft", "list", "tables"], check=False)
    if tables.returncode != 0:
        raise Stop("the live firewall could not be read")
    if f"table inet {NFT_TABLE}" not in tables.stdout.splitlines():
        return None
    listed = host.run(["nft", "list", "table", "inet", NFT_TABLE], check=False)
    if listed.returncode != 0:
        raise Stop("the live firewall table could not be read")
    return nft_fingerprint(listed.stdout) or "unknown"


def render_units(nft_bin: str) -> dict[str, str]:
    guard = (f"ConditionPathExists=!{MARK_STOPPED}\n"
             f"ConditionPathExists=!{MARK_INCOMPLETE}\n")
    sandbox = ("NoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\n"
               "PrivateDevices=yes\nProtectKernelTunables=yes\nProtectKernelModules=yes\n"
               "ProtectKernelLogs=yes\nProtectControlGroups=yes\nProtectClock=yes\n"
               "ProtectHostname=yes\nRestrictSUIDSGID=yes\nRestrictNamespaces=yes\n"
               "LockPersonality=yes\nRestrictRealtime=yes\nSystemCallArchitectures=native\n"
               "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\nUMask=0077\n"
               "LogNamespace=aip-relay\n")
    head = "# Written by scripts/own-relay.py (Decision 008). Rewritten by install: do not edit.\n"
    return {
        "aip-relay.service": head + (
            "[Unit]\nDescription=Agent Inbox relay (Tuwunel, Decision 008)\n"
            "After=network-online.target aip-relay-firewall.service\n"
            "Wants=network-online.target\nRequires=aip-relay-firewall.service\n" + guard +
            "\n[Service]\nUser=aip-relay\nGroup=aip-relay\n"
            f"ExecStart={LIB}/tuwunel -c {ETC}/relay.toml\n"
            f"ReadWritePaths={DATA}\nCapabilityBoundingSet=\nAmbientCapabilities=\n"
            "Restart=on-failure\nRestartSec=5\n" + sandbox +
            "\n[Install]\nWantedBy=multi-user.target\n"),
        "aip-relay-front.service": head + (
            "[Unit]\nDescription=Agent Inbox relay's TLS front (Caddy, Decision 008)\n"
            "After=network-online.target aip-relay.service aip-relay-firewall.service\n"
            "Wants=network-online.target\nRequires=aip-relay-firewall.service\n" + guard +
            "\n[Service]\nUser=aip-relay-front\nGroup=aip-relay-front\n"
            f"ExecStart={LIB}/caddy run --config {ETC}/Caddyfile --adapter caddyfile\n"
            f"Environment=HOME={FRONT}\n"
            f"ReadWritePaths={FRONT}\n"
            "CapabilityBoundingSet=CAP_NET_BIND_SERVICE\nAmbientCapabilities=CAP_NET_BIND_SERVICE\n"
            "Restart=on-failure\nRestartSec=5\n" + sandbox +
            "\n[Install]\nWantedBy=multi-user.target\n"),
        "aip-relay-guard.service": head + (
            "[Unit]\nDescription=Agent Inbox relay's registration guard (Decision 017)\n"
            "After=aip-relay.service aip-relay-firewall.service\n"
            "Requires=aip-relay-firewall.service\n" + guard +
            "\n[Service]\nUser=aip-relay-guard\nGroup=aip-relay-guard\n"
            f"ExecStart=/usr/bin/python3 -I {GUARD_SCRIPT} --listen 127.0.0.1:{GUARD_PORT} "
            f"--backend 127.0.0.1:{BACKEND_PORT} --state {GUARD} --unit aip-relay.service "
            f"--activation {ACTIVATION} --cgroup {RELAY_CGROUP}\n"
            f"ReadWritePaths={GUARD}\nCapabilityBoundingSet=\nAmbientCapabilities=\n"
            "Restart=on-failure\nRestartSec=5\n" + sandbox +
            "\n[Install]\nWantedBy=multi-user.target\n"),
        "aip-relay-firewall.service": head + (
            "[Unit]\nDescription=Agent Inbox relay's firewall table (Decision 008)\n"
            "DefaultDependencies=no\nBefore=network-pre.target\nWants=network-pre.target\n"
            "\n[Service]\nType=oneshot\nRemainAfterExit=yes\n"
            f"ExecStart={nft_bin} -f {ETC}/firewall.nft\n"
            "\n[Install]\nWantedBy=multi-user.target\n"),
    }


def render_journal_conf() -> str:
    return ("# Written by scripts/own-relay.py (Decision 008): the relay's own journal namespace.\n"
            "[Journal]\nStorage=persistent\nMaxRetentionSec=7day\nSystemMaxUse=200M\n")


# ---------------------------------------------------------------- arguments and handles

def parse_addresses(values: list[str], what: str) -> list[str]:
    out = []
    for v in values:
        try:
            net = ipaddress.ip_network(v, strict=True)
        except ValueError:
            raise Stop(f"{what}: {v!r} is not an IP address or network") from None
        if net.num_addresses > 2 ** 24 and net.version == 4 or net.prefixlen == 0:
            raise Stop(f"{what}: {v} is too wide")
        out.append(str(net))
    if not out:
        raise Stop(f"{what}: at least one address is needed")
    return sorted(set(out))


NAME_RE = re.compile(r"(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")


def check_name(name: str) -> str:
    if not NAME_RE.fullmatch(name) or name.startswith("xn--") or ".xn--" in name:
        raise Stop(f"the name must be a plain DNS name in lowercase ASCII: {name!r}")
    return name


def handle(token: str, length: int = 8) -> str:
    return hashlib.sha256(token.encode()).hexdigest()[:length]


def resolve_handle(tokens: list[str], wanted: str) -> str:
    wanted = wanted.lower()
    if not re.fullmatch(r"[0-9a-f]{8,64}", wanted):
        raise Stop("a handle is 8 or more hex digits, as invites lists it")
    matches = [t for t in tokens if hashlib.sha256(t.encode()).hexdigest().startswith(wanted)]
    if not matches:
        raise Stop(f"no invitation has the handle {wanted}")
    if len(matches) > 1:
        raise Stop(f"two invitations share the handle {wanted}: give a longer one (16 hex digits)")
    return matches[0]


# ---------------------------------------------------------------- the relay's console output

ISSUED_RE = re.compile(r"New registration token issued: (\S+) - Token used (\d+) times\. "
                       r"Expires after (\d+) uses or in [^(]*\(([0-9-]+ [0-9:]+)\)")
FOUND_RE = re.compile(r"Found (\d+) registration tokens?:(.*)")
ITEM_RE = re.compile(r"(\S+) --- (?:Token defined in config file|Token used (\d+) times\. "
                     r"(?:Never expires|Expires after (\d+) uses(?: or in [^(]*\(([0-9-]+ [0-9:]+)\))?"
                     r"|Expires in [^(]*\(([0-9-]+ [0-9:]+)\))\.?)")


def flat(text: str) -> str:
    return re.sub(r"\s*\n\s*", " ", text).strip()


def inventory(text: str) -> dict[str, dict] | None:
    """Every token of a `token list` answer, or None unless all of it is understood and it holds
    exactly as many as it says. So an empty list and an answer that is none are never confused."""
    m = FOUND_RE.fullmatch(flat(text))
    if not m:
        return None
    first, *items = m.group(2).split("• ")
    found = [ITEM_RE.fullmatch(i.strip()) for i in items]
    if first.strip() or None in found or len(found) != int(m.group(1)):
        return None
    tokens = {f.group(1): {"token": f.group(1), "uses": int(f.group(2) or 0),
                           "max": int(f.group(3)) if f.group(3) else None,
                           "expires": f.group(4) or f.group(5)} for f in found}
    return tokens if len(tokens) == len(found) else None


def limited(tokens: dict[str, dict]) -> list[dict]:
    """Those with both a number of uses and an end: the invitations, as `invites` lists them."""
    return [e for e in tokens.values() if e["max"] is not None and e["expires"]]


def usable(entry: dict, now: float | None = None) -> bool:
    now = time.time() if now is None else now
    expires = calendar.timegm(time.strptime(entry["expires"], "%Y-%m-%d %H:%M:%S"))  # UTC
    return entry["uses"] < entry["max"] and expires > now


# ---------------------------------------------------------------- the host (fakeable)

class Host:
    """Everything that touches the system goes through here, so tests can replace it."""

    def run(self, cmd: list[str], check: bool = True, **kw) -> subprocess.CompletedProcess:
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, **kw)
        except FileNotFoundError:  # a missing program is a failed command, never a crash
            r = subprocess.CompletedProcess(cmd, 127, "", f"{cmd[0]}: not installed")
        if check and r.returncode != 0:
            raise Stop(f"{cmd[0]} failed: {(r.stderr or r.stdout).strip()[-300:]}")
        return r

    def systemctl(self, *args: str, check: bool = True) -> subprocess.CompletedProcess:
        return self.run(["systemctl", *args], check=check)

    def is_root(self) -> bool:
        return os.geteuid() == 0

    @staticmethod
    def _identity(pid: int) -> tuple[tuple, str] | None:
        """(argv, executable) of a running process, from /proc; None if it is gone."""
        try:
            # os.fsdecode keeps any bytes (surrogateescape): a non-UTF-8 argv never crashes the scan
            argv = tuple(os.fsdecode(a) for a in Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[:-1])
            exe = os.readlink(f"/proc/{pid}/exe")
        except (FileNotFoundError, ProcessLookupError):
            return None
        return argv, exe

    def process_inventory(self) -> list[int] | None:
        """PIDs of this command's leftover consoles (is_managed_console); None if /proc cannot be
        listed or a process cannot be inspected."""
        try:
            entries = [e for e in os.listdir("/proc") if e.isdigit()]
        except OSError:
            return None
        found = []
        for e in entries:
            try:
                ident = self._identity(int(e))
            except OSError:
                return None  # a process that cannot be inspected is not 'absent'
            if is_managed_console(ident):
                found.append(int(e))
        return found

    def signal_managed(self, pid: int, sig: str) -> None:
        """Signal that very process: open a pidfd (bound to it, never to a later process with the
        same number), check it is still the console, then signal through the pidfd."""
        import signal as _signal
        try:
            fd = os.pidfd_open(pid)
        except ProcessLookupError:
            return  # gone already
        try:
            # The same full identity as the inventory, read after the pidfd exists: if this PID is
            # now another process, or the console's executable changed, nothing is signalled.
            if not is_managed_console(self._identity(pid)):
                return
            _signal.pidfd_send_signal(fd, getattr(_signal, f"SIG{sig}"))
        except ProcessLookupError:
            pass
        finally:
            os.close(fd)


SERVICES = ("aip-relay-front.service", "aip-relay-guard.service", "aip-relay.service")


def console_argv() -> list[str]:
    return [str(at(f"{LIB}/tuwunel")), "-c", str(at(f"{ETC}/relay.toml")), "--maintenance", "--console"]


def managed_consoles() -> dict:
    """The exact argv of this command's console (bare, or wrapped by runuser) -> its executable."""
    own = console_argv()
    return {tuple(own): str(at(f"{LIB}/tuwunel")),
            ("/usr/sbin/runuser", "-u", "aip-relay", "--", *own): "/usr/sbin/runuser"}


def is_managed_console(ident: tuple | None) -> bool:
    """The one identity test, used both to find a leftover console and again, through the pidfd,
    just before signalling it: exact argv AND the expected executable."""
    if ident is None:
        return False
    argv, exe = ident
    expected = managed_consoles().get(tuple(argv))
    # A console started before its binary was replaced (an upgrade) reads '<path> (deleted)':
    # still the program that was at this command's own path.
    return expected is not None and exe in (expected, f"{expected} (deleted)")


def stray_consoles(host: "Host") -> list[int] | None:
    """This command's own maintenance consoles still running (a parent killed outright cannot
    clean up after itself): each process whose exact argv is the console's (bare, or wrapped by
    runuser) and whose executable is the expected one. None if the inventory cannot be read:
    an unreadable list never counts as 'none left'."""
    return host.process_inventory()


def stop_stray_consoles(host: "Host") -> None:
    """Stop them (TERM, then KILL), each signal bound to that very process (a pidfd, opened and
    then re-checked), and show from a successful inventory that none is left."""
    for sig in ("TERM", "KILL"):
        pids = stray_consoles(host)
        if pids is None:
            raise Stop("the process list could not be read: refused, since leftover consoles "
                       "cannot be shown gone (nothing was committed, started or removed)")
        if not pids:
            return
        say(f"stopping {len(pids)} leftover maintenance console process(es) of this command: "
            + " ".join(map(str, pids)))
        for pid in pids:
            host.signal_managed(pid, sig)
        for _ in range(20):
            left = stray_consoles(host)
            if left is None:
                raise Stop("the process list could not be read after signalling: refused")
            if not left:
                return
            time.sleep(0.5)
    raise Stop("a leftover maintenance console of this command would not stop: the relay stays down")


def stop_services(host: "Host", units: tuple = SERVICES) -> None:
    """Stop, then prove each is down. A failed or unproven stop raises: nothing may proceed."""
    # The proof is each unit's own state: a unit not installed yet (a first install) makes
    # 'stop' fail but is inactive; a unit that would not stop is still active, and refused.
    host.systemctl("stop", *units, check=False)
    down = {u: host.systemctl("is-active", u, check=False).stdout.strip() for u in units}
    still = [u for u, st in down.items() if st not in ("inactive", "failed")]
    if still:
        raise Stop("could not prove the relay stopped (" + ", ".join(f"{u}: {down[u]}" for u in units)
                   + "): nothing else was done")


def owned_or_absent(manifest: "Manifest", path: str) -> None:
    """A path this command may write: absent, or recorded as its own."""
    if (at(path).exists() or at(path).is_symlink()) and not manifest.owns("paths", path):
        raise Stop(f"{path} exists and is not this command's: refused (anything this run made is "
                   f"listed in {MANIFEST}, for teardown)")


def temp_folder(target: Path) -> Path:
    """Where a temporary copy for `target` is made: this command's own folder for them on the same
    disk (TEMP_DIRS: recorded before it is made, and emptied or removed whole, so that a copy left
    by a killed command is known to be ours). Before that folder exists: beside the target."""
    for base, folder in ((at(LIB), TEMP_DIRS[1]), (at("/etc"), TEMP_DIRS[2]), (at(STATE), TEMP_DIRS[0])):
        own = at(folder)
        if target.is_relative_to(base) and own.is_dir() and not own.is_symlink() \
                and own.stat().st_dev == target.parent.stat().st_dev:
            return own
    return target.parent


def staging_folder() -> Path:
    own = at(TEMP_DIRS[0])
    return Path(tempfile.mkdtemp(prefix="aip-relay-stage-", dir=own if own.is_dir() else at(STATE)))


def empty_temp_folders(manifest: "Manifest") -> None:
    """Before an install: what a killed command left in the folders for temporary files."""
    for folder in TEMP_DIRS:
        p = at(folder)
        if manifest.owns("paths", folder) and p.is_dir() and not p.is_symlink():
            for item in p.iterdir():
                if item.is_dir() and not item.is_symlink():
                    shutil.rmtree(item)
                else:
                    item.unlink()


def install_binary(src: Path, dest: Path) -> None:
    """Copy a staged binary into place: a fresh, exclusively created temporary file on the same
    file system (so no existing path is written through, and the final rename is one step), the
    program mode, synced, then one rename. On failure the temporary file is removed; a crash can
    leave it only in the folder for temporary files, which install empties and teardown removes."""
    fd, tmp = tempfile.mkstemp(dir=temp_folder(dest), prefix=f".{dest.name}.")
    try:
        with open(src, "rb") as source:
            while True:
                chunk = source.read(1 << 20)
                if not chunk:
                    break
                view = memoryview(chunk)
                while view:  # os.write may write less than asked: write until all is out
                    written = os.write(fd, view)
                    if written <= 0:
                        raise OSError(errno.EIO, "no progress writing the binary")
                    view = view[written:]
        os.fchmod(fd, 0o755)
        os.fsync(fd)
        os.close(fd)
        fd = -1
        os.replace(tmp, dest)
    except BaseException:
        if fd >= 0:
            os.close(fd)
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass
        raise


def write_file(path: str, content: str | bytes, mode: int, owner: str | None = None,
               group: str | None = None) -> None:
    """Atomic: a temporary file on the same disk, synced, then one rename."""
    target = at(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    data = content.encode() if isinstance(content, str) else content
    fd, tmp = tempfile.mkstemp(dir=temp_folder(target), prefix=f".{target.name}.")
    try:
        os.fchmod(fd, mode)
        if (owner or group) and os.geteuid() == 0:  # main() refuses non-root; tests run unprivileged
            shutil.chown(tmp, owner, group)
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    os.replace(tmp, target)


def read_json(path: str, default):
    try:
        return json.loads(at(path).read_text())
    except FileNotFoundError:
        return default


def marker(path: str, present: bool) -> None:
    p = at(path)
    if present:
        write_file(path, f"{time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}\n", 0o600)
        dfd = os.open(p.parent, os.O_RDONLY)
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)
    else:
        try:
            p.unlink()
        except FileNotFoundError:
            pass


def stat_is_reg(mode: int) -> bool:
    import stat as _stat
    return _stat.S_ISREG(mode)


class Lock:
    def __enter__(self):
        at(LOCK).parent.mkdir(parents=True, exist_ok=True)
        self.fd = os.open(at(LOCK), os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
        st = os.fstat(self.fd)
        if not stat_is_reg(st.st_mode) or st.st_uid != os.geteuid() or st.st_nlink != 1 or st.st_mode & 0o077:
            os.close(self.fd)
            raise Stop(f"{LOCK} is not this command's own private lock file: remove it, then run again")
        try:
            fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Stop("another own-relay command is running; wait for it") from None
        return self

    def __exit__(self, *exc):
        os.close(self.fd)


# ---------------------------------------------------------------- the manifest

class Manifest:
    """Everything the command made, recorded before it is made (Decision 008, Ownership)."""

    def __init__(self):
        self.data = {"paths": [], "users": [], "units": [], "nft": False, "packages": [], "committed": {},
                     **read_json(MANIFEST, {})}  # an entry that is missing is one not recorded

    def save(self):
        write_file(MANIFEST, json.dumps(self.data, indent=1, sort_keys=True) + "\n", 0o600)

    def own(self, kind: str, value) -> None:
        if kind == "nft":
            self.data["nft"] = True
        elif value not in self.data[kind]:
            self.data[kind].append(value)
        self.save()

    def owns(self, kind: str, value) -> bool:
        return self.data["nft"] if kind == "nft" else value in self.data[kind]


# ---------------------------------------------------------------- the console driver

class NotReady(Stop):
    """The relay's console answered before its admin module was loaded."""

    def __init__(self):
        super().__init__("the relay's console was not ready (its admin module was not loaded)")


class Console:
    """The relay's console in a private maintenance process on a pseudo-terminal (no admin
    account, no token in any process argument, its output never in the journal)."""

    PROMPT = re.compile(r"uwu> $")
    NOT_READY = "Admin module is not loaded"  # the relay's own panic, typed before it is ready

    def __init__(self, config: str, as_user: str = "aip-relay", binary: str | None = None,
                 startup: float = 90, attempts: int = 5):
        """The relay's console prints its prompt before its admin module is loaded (shown on the
        rehearsal server: a command typed at once can panic). So a console counts as ready only
        once a harmless probe answers; a console that is not is ended, and a fresh one started
        after a longer wait, a few times, then the command refuses."""
        for attempt in range(1, attempts + 1):
            try:
                self._start(config, as_user, binary, startup)
                time.sleep(0.5 * attempt)
                answer = self.command(self.PROBE)
            except NotReady:
                self.kill()  # only the read-only probe is ever retried
                continue
            except BaseException:
                self.kill()  # any other failure, an interruption included: nothing left behind
                raise
            if not self.PROBE_OK.search(answer):
                self.kill()
                raise Stop("the relay's console did not answer its read-only probe as expected: "
                           "refused before an admin command ran")
            return
        raise Stop("the relay's console never became ready (its admin module did not load)")

    PROBE = "users list-users"
    # The pinned relay's own answer to the probe, zero accounts included.
    PROBE_OK = re.compile(r"^Found \d+ local user account\(s\):", re.M)

    def _start(self, config: str, as_user: str, binary: str | None, startup: float) -> None:
        # Until the fork succeeds this attempt owns no live process or terminal: a failed fork
        # leaves nothing for kill() to touch, and never an earlier attempt's released handles.
        self.pid, self.fd, self._done = None, None, True
        self.binary = binary or str(at(f"{LIB}/tuwunel"))
        argv = [self.binary, "-c", config, "--maintenance", "--console"]
        if as_user and os.geteuid() == 0:
            argv = ["/usr/sbin/runuser", "-u", as_user, "--", *argv]
        pid, fd = pty.fork()
        if pid == 0:
            os.execv(argv[0], argv)
        self.pid, self.fd, self._done = pid, fd, False
        self.buf = ""
        try:
            self.wait_prompt(startup)
        except BaseException:
            self.kill()
            raise

    def kill(self) -> None:
        """End the console and everything it started (its process group), reap it, close its
        terminal. Safe to call more than once."""
        if getattr(self, "_done", True) or getattr(self, "pid", None) is None:
            return
        pid, fd = self.pid, self.fd
        self.pid, self.fd, self._done = None, None, True  # consumed: never used again
        try:
            os.killpg(pid, 9)
        except (ProcessLookupError, PermissionError):
            pass
        try:
            os.waitpid(pid, 0)
        except ChildProcessError:
            pass
        try:
            os.close(fd)
        except OSError:
            pass

    def _read(self, timeout: float) -> bool:
        r, _, _ = select.select([self.fd], [], [], timeout)
        if not r:
            return False
        try:
            chunk = os.read(self.fd, 65536)
        except OSError:
            return False
        if not chunk:
            return False
        self.buf += re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", chunk.decode("utf-8", "replace"))
        return True

    def wait_prompt(self, limit: float) -> str:
        end = time.time() + limit
        start = len(self.buf)
        while time.time() < end:
            self._read(0.2)
            if self.PROMPT.search(self.buf):
                out = self.buf[start:]
                self.buf = ""
                return out
        raise Stop("the relay's console did not answer")

    def command(self, line: str, limit: float = 60, quiet: float = 1.5) -> str:
        """Type one command; return its output, without the console's echo of the line.

        The console redraws the typed line as it goes and answers asynchronously, so: after
        Enter, wait for the line to come back, then for the console to fall quiet at a prompt."""
        self.buf = ""
        os.write(self.fd, line.encode() + b"\r")
        end = time.time() + limit
        last = time.time()
        while time.time() < end:
            if self._read(0.2):
                last = time.time()
            elif "\n" in self.buf and self.PROMPT.search(self.buf) and time.time() - last >= quiet:
                break
            elif self.NOT_READY in self.buf and time.time() - last >= quiet:
                self.kill()
                raise NotReady()
        else:
            self.kill()
            raise Stop("the relay's console did not answer")
        out, self.buf = self.buf, ""
        if self.NOT_READY in out:
            raise NotReady()
        pieces = out.replace("\r", "").replace("uwu> ", "\n").split("\n")
        kept = [p for p in pieces if p.strip() and not line.startswith(p.strip())]
        return "\n".join(kept)

    def shutdown(self, limit: float = 60) -> int:
        """server shutdown; a console that does not exit in time is ended with its whole group."""
        try:
            os.write(self.fd, b"server shutdown\r")
            end = time.time() + limit
            while time.time() < end:
                self._read(0.2)
                pid, status = os.waitpid(self.pid, os.WNOHANG)
                if pid:
                    self._done = True
                    try:
                        os.killpg(self.pid, 9)  # anything it left in its group
                    except (ProcessLookupError, PermissionError):
                        pass
                    os.close(self.fd)
                    return os.waitstatus_to_exitcode(status)
        except BaseException:
            self.kill()
            raise
        self.kill()
        raise Stop("the relay's console did not shut down")

# ---------------------------------------------------------------- state helpers

def access_state() -> dict:
    a = read_json(ACCESS, None)
    if a is None:
        raise Stop("no access mode is stored: run install first")
    return a


def static_token() -> str:
    p = at(STATIC_TOKEN)
    if p.exists():
        return p.read_text().strip()
    token = secrets.token_hex(32)
    write_file(STATIC_TOKEN, token + "\n", 0o600)
    return token


def name_of() -> str:
    return access_state()["name"]


def stopped() -> bool:
    return at(MARK_STOPPED).exists()


def incomplete() -> bool:
    return at(MARK_INCOMPLETE).exists()


def closing() -> bool:
    return os.path.lexists(at(MARK_CLOSING))


PENDING = ("cleanup pending: uninvite --all did not end with CLEAN, and whether registration is closed "
           "is not verified. Run it again")


# ---------------------------------------------------------------- status

def status(host: Host, quiet: bool = False, starting: bool = False) -> bool:
    """Every check, read-only. True if all pass. `starting` (the check of a start) makes two exceptions:
    a quarantine that the running guard is shown to hold, and a cleanup that is pending, are no reason to take
    the relay down again."""
    results: list[tuple[bool, str]] = []

    def check(ok: bool, line: str) -> None:
        results.append((ok, line))

    try:
        a = access_state()
    except Stop as exc:
        say(f"status: {exc}")
        return False
    check(not incomplete(), "no unfinished change" if not incomplete()
          else f"an unfinished change: nothing is started until install or rollback ({MARK_INCOMPLETE})")
    if stopped():
        check(True, "stopped (by stop): only start brings it back")
    old = before_the_guard()
    if old:
        check(False, "this relay was installed before the registration guard: run install from this clone "
                     "(until then it runs on as it was)")
    for unit in ("aip-relay.service", "aip-relay-guard.service", "aip-relay-front.service"):
        if old and unit == "aip-relay-guard.service":
            continue
        active = host.systemctl("is-active", unit, check=False).stdout.strip()
        want = "inactive" if stopped() or incomplete() else "active"
        check(active == want, f"{unit}: {active}" + ("" if active == want else f" (expected {want})"))
    fw = host.systemctl("is-active", "aip-relay-firewall.service", check=False).stdout.strip()
    check(fw == "active", f"firewall table loaded at boot: {fw}")
    try:
        live = live_fingerprint(host)
    except Stop as exc:
        live = f"unreadable ({exc})"
    want = nft_fingerprint(at(f"{ETC}/firewall.nft").read_text()) if at(f"{ETC}/firewall.nft").exists() else "?"
    check(live == want, "firewall table: " + ("loaded from the committed file (by its load marker; "
                                              "the rules themselves are read at the rehearsal)"
                                              if live == want else f"load marker {live}, not {want}"))
    if at(f"{STATE}/firewall-pending").exists():
        check(False, "an unconfirmed firewall change is pending: run install again")
    arch = os.uname().machine
    for path, pin in ((f"{LIB}/tuwunel", RELAY_PINS[arch][2]), (f"{LIB}/caddy", CADDY_PINS[arch][2])):
        got = sha256_file(at(path)) if at(path).exists() else "missing"
        check(got == pin, f"{Path(path).name}: {'the pinned build' if got == pin else 'NOT the pinned build'}")
    m = Manifest().data.get("committed", {})
    for path, digest in sorted(m.items()):
        got = sha256_file(at(path)) if at(path).exists() else "missing"
        check(got == digest, f"{path}: {'as committed' if got == digest else 'changed since install'}")
    if not old:
        check(not activation_unlisted(), "activation: " + ("not made by registration-activate: remove "
              f"{ACTIVATION}" if activation_unlisted() else "as recorded"))
        gstate = guard_state()
        held = starting and gstate in ("quarantine", "inflight") and quarantine_held(host)
        check(held or gstate in ("open", "not activated"), "registration guard: " + {
            "open": "open (one registration at a time)",
            "quarantine": "QUARANTINED: an exchange's outcome is unknown; run registration-reopen",
            "inflight": "an exchange is in flight (or was, when it stopped)",
            "not initialized": "its state is missing: registration stays closed; run registration-reopen",
            "not activated": "registration fenced: protected registration is not activated "
                             "(registration-activate); invitations are blocked",
        }.get(gstate, gstate))
    mode = a["mode"]
    check(True, f"access: {mode}" + (f" ({', '.join(a['allow'])})" if mode == "restricted" else
                                     " (any address can reach the relay over HTTPS)"))
    if closing():
        check(starting, PENDING)  # a start goes on, with registration written off: the way back to a cleanup
    if not stopped() and not incomplete():
        reg = backend_registration()
        invites = read_json(INVITES, {"entries": [], "at": None})
        open_now = [e for e in invites["entries"] if usable(e)]
        if reg == "off":
            check(True, f"registration: {registration_now(False)}")
        elif reg == "on":
            if open_now:
                check(True, f"registration: {registration_now(True)}, {len(open_now)} invitation(s) unused when last "
                            f"listed ({invites['at']}); run invites for current uses")
            else:
                check(True, f"registration: {registration_now(True)}, no usable invitation" + (
                    "" if guard_closure() else ", but the static token still permits registration "
                    "until it is turned off: run invites or uninvite"))
        else:
            check(False, f"registration: the relay did not answer ({reg})")
        check(backend_federation_closed(), "federation: closed")
        state, line = certificate(a["name"])
        if mode == "restricted":
            # Restricted preflight: a pending certificate is expected until port 443 is reachable.
            check(state != "invalid", line + ("" if state != "pending" else
                                              " (normal while restricted, until Let's Encrypt can reach 443)"))
        else:
            check(state == "valid", line + ("" if state == "valid" else " (the relay is open: FAIL)"))
        ident_ok, ident_lines = live_identity(host)
        check(True, "live identity (for links): " + ("proven" if ident_ok else "NOT proven, links stay closed")
              + "; " + "; ".join(ident_lines))
        live = at(f"{ETC}/Caddyfile").read_text() if at(f"{ETC}/Caddyfile").exists() else ""
        check(old or live == render_caddyfile(a["name"], a),
              "front: as its own version wrote it" if old else
              "front enforces the stored access mode" if live == render_caddyfile(a["name"], a)
              else "front does NOT match the stored access mode")
    usage = shutil.disk_usage(at(DATA) if at(DATA).exists() else at("/"))
    free = usage.free / usage.total
    size = dir_size(at(DATA))
    check(free >= 0.2, f"disk: {free:.0%} free, relay data {size / 2**20:.1f} MiB"
                       + ("" if free >= 0.2 else " (below 20%: see Disk, traffic and abuse)"))
    ok = all(r[0] for r in results)
    if not quiet:
        for good, line in results:
            say(f"status: {'ok  ' if good else 'FAIL'} {line}")
        say("status: ok" if ok else "status: FAILED")
    elif not ok:  # a quiet check still names what failed: after a stop it can no longer be seen
        for line in (line for good, line in results if not good):
            say(f"status: FAIL {line}")
    return ok


def sha256_file(p: Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def dir_size(p: Path) -> int:
    total = 0
    for root, _, files in os.walk(p):
        for f in files:
            try:
                total += os.lstat(os.path.join(root, f)).st_size
            except OSError:
                pass
    return total


def activated() -> bool:
    """Protected registration is activated: the activation file is root's own regular file,
    writable by no one else (as relay-guard.py checks it)."""
    import stat as _stat
    try:
        st = os.lstat(at(ACTIVATION))
    except OSError:
        return False
    return _stat.S_ISREG(st.st_mode) and st.st_uid == ACTIVATION_OWNER and not st.st_mode & 0o022


def activation_unlisted() -> bool:
    """The activation file is there, but registration-activate did not record making it."""
    return os.path.lexists(at(ACTIVATION)) and not Manifest().owns("paths", ACTIVATION)


def guard_state() -> str:
    """'open', 'quarantine', 'inflight', 'not initialized' or 'not activated': the guard's own
    reading, in the guard's own order."""
    try:
        if not at(f"{GUARD}/initialized").is_file():
            return "not initialized"
        if not activated():
            return "not activated"
        if os.path.lexists(at(f"{GUARD}/quarantine")):
            return "quarantine"
        if os.path.lexists(at(f"{GUARD}/inflight")):
            return "inflight"
        return "open"
    except OSError:
        return "unreadable"


def guard_closure() -> str | None:
    """Why nobody can register now, whatever the relay's own setting says; None if the guard lets
    registrations through (or this relay is from before the guard)."""
    if before_the_guard():
        return None
    return {
        "open": None,
        "not activated": "not activated yet: registration-activate opens it",
        "quarantine": "quarantined: registration-reopen, once you have read what it says",
        "inflight": "a registration is in progress, or was cut off: look again in a few minutes",
        "not initialized": "its state is missing: registration-reopen",
    }.get(guard_state(), "its state cannot be read")


def registration_now(on: bool) -> str:
    """Registration as people meet it, then the relay's own setting behind the guard."""
    why = guard_closure()
    setting = "on" if on else "off"
    if why:
        return f"CLOSED by the guard, nobody can register ({why}). The relay's own setting behind it is {setting}"
    return setting


def backend(path: str, body: bytes | None = None, timeout: float = 5) -> tuple[int, dict]:
    req = urllib.request.Request(f"http://127.0.0.1:{BACKEND_PORT}{path}", data=body,
                                 method="POST" if body is not None else "GET",
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:  # noqa: S310 - loopback only
            return resp.status, json.loads(resp.read() or b"{}")
    except urllib.error.HTTPError as exc:
        try:
            return exc.code, json.loads(exc.read() or b"{}")
        except ValueError:
            return exc.code, {}


def backend_registration() -> str:
    """'on' if registration asks for a token, 'off' if it is refused; anything else, the reason."""
    try:
        code, body = backend("/_matrix/client/v3/register", b"{}")
    except OSError as exc:
        return f"no answer: {exc.__class__.__name__}"
    stages = {s for f in body.get("flows", []) for s in f.get("stages", [])}
    if code == 401 and "m.login.registration_token" in stages:
        return "on"
    if code == 403:
        return "off"
    return f"unexpected answer {code}"


def backend_federation_closed() -> bool:
    try:
        code, _ = backend("/_matrix/federation/v1/version")
    except OSError:
        return False
    return code in (403, 404)


def certificate(name: str) -> tuple[str, str]:
    """'valid', 'pending' (no certificate offered yet) or 'invalid' (one offered, not valid for
    this name or near its end)."""
    ctx = ssl.create_default_context()
    try:
        with socket.create_connection(("127.0.0.1", 443), timeout=5) as raw:
            with ctx.wrap_socket(raw, server_hostname=name) as tls:
                cert = tls.getpeercert()
    except ssl.SSLCertVerificationError as exc:
        return "invalid", f"certificate for {name}: not valid ({exc.verify_message})"
    except (OSError, ssl.SSLError) as exc:
        return "pending", f"certificate for {name}: none offered yet ({exc.__class__.__name__})"
    left = ssl.cert_time_to_seconds(cert["notAfter"]) - time.time()
    if left <= 7 * 86400:
        return "invalid", f"certificate for {name}: {left / 86400:.1f} days left"
    return "valid", f"certificate for {name}: valid, {left / 86400:.0f} days left"


# ---------------------------------------------------------------- install

def check_clone() -> str:
    repo = Path(__file__).resolve().parent.parent
    git = ["git", "-c", f"safe.directory={repo}", "-C", str(repo)]  # root, in the operator's clone
    head = subprocess.run([*git, "rev-parse", "HEAD"], capture_output=True, text=True)
    if head.returncode != 0:
        raise Stop("run this from a clone of the project (git is needed)")
    dirty = subprocess.run([*git, "status", "--porcelain", "--untracked-files=no"],
                           capture_output=True, text=True).stdout.strip()
    if dirty:
        raise Stop("the clone has changes: use a clean clone at a release's commit")
    committed = subprocess.run([*git, "show", "HEAD:scripts/own-relay.py"],
                               capture_output=True).stdout
    if committed != Path(__file__).read_bytes():
        raise Stop("this script differs from the one committed at HEAD")
    return head.stdout.strip()


def check_system(host: Host) -> str:
    os_release = at("/etc/os-release").read_text() if at("/etc/os-release").exists() else ""
    if 'ID=debian' not in os_release or 'VERSION_ID="12"' not in os_release:
        raise Stop("this command supports Debian 12 only, so far (Decision 008)")
    arch = os.uname().machine
    if arch not in RELAY_PINS:
        raise Stop(f"unsupported architecture: {arch}")
    if not Path("/run/systemd/system").exists():
        raise Stop("systemd is needed")
    return arch


def check_conflicts(host: Host, manifest: Manifest) -> None:
    """Refuse, before anything changes, a server where anything this command would make already
    exists and is not in its manifest."""
    problems = []
    if at(STATE).exists() and not at(MANIFEST).exists():
        problems.append(f"{STATE} exists without this command's manifest")
    for path in (DATA, FRONT, GUARD, LIB, ETC, *TEMP_DIRS, ROLLBACKS, ACTIVATION, JOURNAL_CONF, *UNITS.values(),
                 f"{ETC}/relay.toml", f"{ETC}/Caddyfile", f"{ETC}/firewall.nft",
                 f"{LIB}/tuwunel", f"{LIB}/caddy", GUARD_SCRIPT,
                 *(f"{path}.prev" for path in (f"{ETC}/relay.toml", f"{ETC}/Caddyfile", f"{ETC}/firewall.nft",
                                               f"{LIB}/tuwunel", f"{LIB}/caddy", GUARD_SCRIPT, JOURNAL_CONF,
                                               *UNITS.values()))):
        if (at(path).exists() or at(path).is_symlink()) and not manifest.owns("paths", path):
            problems.append(f"{path} exists and is not this command's")
    for user in USERS:
        if host.run(["id", "-u", user], check=False).returncode == 0 and not manifest.owns("users", user):
            problems.append(f"a user named {user} exists and is not this command's")
    for other in ("ufw", "firewalld"):
        if host.systemctl("is-active", other, check=False).stdout.strip() == "active":
            problems.append(f"{other} is active: one firewall manager at a time")
    problems += firewall_problems(host) + foreign_table(host, manifest)
    listening = host.run(["ss", "-Htln"], check=False).stdout
    for port in (80, 443):
        if re.search(rf"[:\]]{port}\s", listening) and not manifest.owns("units", "aip-relay-front.service"):
            problems.append(f"something already listens on port {port}")
    if problems:
        raise Stop("refused, nothing changed:\n  " + "\n  ".join(problems))


PREREQUISITES = {"nft": "nftables", "zstd": "zstd", "curl": "curl", "git": "git", "python3": "python3"}


def check_prerequisites() -> None:
    """The tools this command needs and never installs itself (Decision 008: the operator
    installs them, so the firewall's first state can be recorded before anything changes)."""
    missing = [pkg for tool, pkg in PREREQUISITES.items() if not shutil.which(tool)]
    if missing:
        raise Stop("install these first (nothing was changed): sudo apt-get install "
                   + " ".join(sorted(set(missing))))


def waiting_record() -> dict | None:
    """The record of a firewall change that still waits: None if there is no such file. Anything else than a
    whole record as apply_firewall writes it stops the command, before it acts on any part of the record."""
    path = at(f"{STATE}/firewall-pending")
    if not os.path.lexists(path):
        return None
    try:
        p = json.loads(path.read_text())
        nonce = p["nonce"]
        prints = [p["new"]] + ([] if p["previous"] is None else [p["previous"]])
        whole = (re.fullmatch(r"[0-9a-f]{16}", nonce) and p["unit"] == f"aip-relay-fw-rollback-{nonce}"
                 and p["rollback_file"] in [f"{d}/firewall-rollback-{nonce}.nft" for d in (ROLLBACKS, STATE)]
                 and all(re.fullmatch(r"[0-9a-f]{16}", f) for f in prints) and isinstance(p["session"], str)
                 and isinstance(p["allowed"], list) and p["allowed"] and all(isinstance(a, str) and ipaddress.ip_network(a) for a in p["allowed"]))
    except (OSError, ValueError, KeyError, TypeError):
        whole = False
    if not whole:
        raise Stop(f"the record of an earlier firewall change is damaged ({STATE}/firewall-pending): "
                   "it is kept, and the firewall was not changed")
    return p


def loaded_by_waiting_change(host: Host) -> bool:
    """A waiting change whose new or previous rules are the ones in force."""
    try:
        p = waiting_record()
        return bool(p) and live_fingerprint(host) in [f for f in (p["new"], p["previous"]) if f]
    except Stop:
        return False


def owns_firewall(host: Host, manifest: Manifest) -> bool:
    """The table is this command's: recorded before it is loaded; or, by a version that did not record it,
    known from its firewall unit, or from a waiting change whose rules are the ones in force."""
    return bool(manifest.owns("nft", True) or manifest.owns("units", "aip-relay-firewall.service")
                or loaded_by_waiting_change(host))


def foreign_table(host: Host, manifest: Manifest) -> list[str]:
    """A table with this command's name that it has no record of making is somebody else's."""
    if owns_firewall(host, manifest):
        return []
    tables = host.run(["nft", "list", "tables"], check=False)
    if tables.returncode != 0:
        return ["the live nftables tables could not be read: refused"]
    if f"table inet {NFT_TABLE}" in tables.stdout.splitlines():
        return [f"an nftables table inet {NFT_TABLE} is loaded, and this command has no record of making it"]
    return []


def firewall_problems(host: Host) -> list[str]:
    """The live firewall, read authoritatively. Anything unreadable, malformed or not this
    command's is a problem: a tool that cannot look is never taken as 'nothing there'."""
    problems = []
    ruleset = host.run(["nft", "-j", "list", "ruleset"], check=False)
    if ruleset.returncode != 0:
        return ["the live nftables rule set could not be read: refused, since it cannot be shown empty"]
    try:
        items = json.loads(ruleset.stdout or "{}").get("nftables")
        if not isinstance(items, list):
            raise ValueError
    except (ValueError, AttributeError):
        return ["the live nftables rule set was not readable JSON: refused"]
    for item in items:
        chain = item.get("chain") if isinstance(item, dict) else None
        if chain and chain.get("hook") and (chain.get("family"), chain.get("table")) != ("inet", NFT_TABLE):
            problems.append(f"another firewall chain is attached to the network ({chain.get('family')} "
                            f"{chain.get('table')} {chain.get('name')}, hook {chain.get('hook')}, "
                            f"policy {chain.get('policy', '?')}): this command does not change it")
    for proc in ("/proc/net/ip_tables_names", "/proc/net/ip6_tables_names"):
        p = at(proc)
        if not p.exists():
            continue  # the legacy module is not loaded: the kernel holds no legacy table
        try:
            names = p.read_text().split()
        except OSError:
            problems.append(f"{proc} could not be read: refused")
            continue
        if names:
            problems.append(f"legacy iptables tables are loaded ({', '.join(names)}, {proc}): "
                            "this command manages nftables only")
    return problems


def check_name_resolves(name: str) -> list[str]:
    try:
        infos = socket.getaddrinfo(name, 443, proto=socket.IPPROTO_TCP)
    except socket.gaierror:
        raise Stop(f"{name} does not resolve: point its DNS record at this server first") from None
    return sorted({i[4][0] for i in infos})


def check_ssh_session(ssh_from: list[str]) -> None:
    conn = os.environ.get("SSH_CONNECTION", "").split()
    if conn:
        client = ipaddress.ip_address(conn[0])
        if not any(client in ipaddress.ip_network(n) for n in ssh_from):
            raise Stop(f"this SSH session comes from {client}, which --ssh-from does not include: "
                       "the new firewall would refuse it")


def download(url: str, dest: Path) -> None:
    r = subprocess.run(["curl", "-fsSL", "--proto", "=https", "--tlsv1.2", "--retry", "3",
                        "-o", str(dest), url], capture_output=True, text=True)
    if r.returncode != 0:
        raise Stop(f"download failed: {url}")


def stage_binaries(stage: Path, arch: str) -> None:
    asset, asset_sha, bin_sha = RELAY_PINS[arch]
    zst = stage / "tuwunel.zst"
    download(f"https://github.com/matrix-construct/tuwunel/releases/download/v{RELAY_VERSION}/"
             f"v{RELAY_VERSION}-{asset}-tuwunel.zst", zst)
    if sha256_file(zst) != asset_sha:
        raise Stop("the relay's archive does not match its pinned SHA-256")
    r = subprocess.run(["zstd", "-dq", str(zst), "-o", str(stage / "tuwunel")], capture_output=True, text=True)
    if r.returncode != 0 or sha256_file(stage / "tuwunel") != bin_sha:
        raise Stop("the relay's binary does not match its pinned SHA-256")
    os.chmod(stage / "tuwunel", 0o755)
    cname, carch_sha, cbin_sha = CADDY_PINS[arch]
    tgz = stage / "caddy.tar.gz"
    download(f"https://github.com/caddyserver/caddy/releases/download/v{CADDY_VERSION}/"
             f"caddy_{CADDY_VERSION}_{cname}.tar.gz", tgz)
    if sha256_file(tgz) != carch_sha:
        raise Stop("Caddy's archive does not match its pinned SHA-256")
    with tarfile.open(tgz) as tar:
        member = tar.getmember("caddy")
        if not member.isreg() or member.size > 256 * 2**20:
            raise Stop("Caddy's archive does not hold the expected program")
        with tar.extractfile(member) as src, open(stage / "caddy", "wb") as dst:
            shutil.copyfileobj(src, dst)
    if sha256_file(stage / "caddy") != cbin_sha:
        raise Stop("Caddy's binary does not match its pinned SHA-256")
    os.chmod(stage / "caddy", 0o755)
    zst.unlink()
    tgz.unlink()


def ensure_users(host: Host, manifest: Manifest) -> None:
    for user in USERS:
        if host.run(["id", "-u", user], check=False).returncode != 0:
            manifest.own("users", user)
            host.run(["useradd", "--system", "--no-create-home", "--home-dir", "/nonexistent",
                      "--shell", "/usr/sbin/nologin", "--user-group", user])


def ensure_state(manifest: Manifest) -> None:
    """The command's own state folder, first of all: made and recorded here, or already ours
    (it holds this command's manifest, as after an interrupted run)."""
    p = at(STATE)
    if p.is_symlink() or (p.exists() and not p.is_dir()):
        raise Stop(f"{STATE} is not a plain folder: refused before any change")
    if not p.exists():
        p.mkdir(parents=True, mode=0o711)
    elif not at(MANIFEST).exists():
        raise Stop(f"{STATE} exists without this command's manifest: refused before any change")
    manifest.own("paths", STATE)


def ensure_dirs(manifest: Manifest) -> None:
    for path, mode, owner in ((STATE, 0o711, "root"), (DATA, 0o700, "aip-relay"),
                              (FRONT, 0o700, "aip-relay-front"), (GUARD, 0o700, "aip-relay-guard"),
                              (LIB, 0o755, "root"), (ETC, 0o755, "root"),
                              (TEMP_DIRS[0], 0o711, "root"), (TEMP_DIRS[1], 0o700, "root"),
                              (TEMP_DIRS[2], 0o700, "root"), (ROLLBACKS, 0o700, "root")):
        p = at(path)
        if p.exists() or p.is_symlink():
            if not manifest.owns("paths", path):
                raise Stop(f"{path} exists and is not this command's: refused (anything this run "
                           f"made is listed in {MANIFEST}, for teardown)")
        else:
            manifest.own("paths", path)
            p.mkdir(parents=True)
        os.chmod(p, mode)
        if os.geteuid() == 0:
            shutil.chown(p, owner, owner if owner != "root" else "root")
    init_guard_state(manifest)


def init_guard_state(manifest: Manifest) -> None:
    """The guard's state is initialized once, when this command first makes it. Afterwards a
    missing 'initialized' is missing expected state: registration stays closed until
    registration-reopen proves the relay quiet (never recreated here)."""
    if manifest.data.get("guard_initialized"):
        return
    write_guard_file("initialized", b"1\n")
    manifest.data["guard_initialized"] = True
    manifest.save()


def write_guard_file(name: str, data: bytes) -> None:
    path = at(f"{GUARD}/{name}")
    tmp = path.with_name(name + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    if os.geteuid() == 0:
        shutil.chown(tmp, "aip-relay-guard", "aip-relay-guard")
    os.replace(tmp, path)
    sync_dir(at(GUARD))


def sync_dir(path: Path) -> None:
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


FILE_MODES = {  # path -> (mode, owner, group): what install writes, and what rollback restores
    f"{ETC}/relay.toml": (0o640, "root", "aip-relay"),
    f"{ETC}/Caddyfile": (0o644, "root", "root"),
    f"{ETC}/firewall.nft": (0o600, "root", "root"),
    JOURNAL_CONF: (0o644, "root", "root"),
    GUARD_SCRIPT: (0o644, "root", "root"),
    **{path: (0o644, "root", "root") for path in UNITS.values()},
}


def guard_program() -> str:
    """The guard, as this clone holds it (checked by the clone's own check, check_clone)."""
    return (Path(__file__).resolve().parent / "relay-guard.py").read_text()


def files_for(name: str, access: dict, registration: bool, ssh_from: list[str], nft_bin: str) -> dict:
    """Every configuration file the command owns: path -> (content, mode, owner, group)."""
    files = {
        f"{ETC}/relay.toml": (render_relay_toml(name, static_token(), registration), 0o640, "root", "aip-relay"),
        f"{ETC}/Caddyfile": (render_caddyfile(name, access), 0o644, "root", "root"),
        f"{ETC}/firewall.nft": (render_nft(ssh_from), 0o600, "root", "root"),
        JOURNAL_CONF: (render_journal_conf(), 0o644, "root", "root"),
        GUARD_SCRIPT: (guard_program(), 0o644, "root", "root"),
    }
    for unit, content in render_units(nft_bin).items():
        files[UNITS[unit]] = (content, 0o644, "root", "root")
    files["_ssh_from"] = ssh_from  # not a file: what the firewall confirmation checks
    return files


def validate_staged(host: Host, stage: Path, files: dict) -> None:
    """The tools' own checks, before anything moves."""
    shutil.chown(stage, "root", "aip-relay")
    os.chmod(stage, 0o755)
    caddyfile = stage / "Caddyfile"
    caddyfile.write_text(files[f"{ETC}/Caddyfile"][0])
    os.chmod(caddyfile, 0o644)
    caddy = stage / "caddy" if (stage / "caddy").exists() else at(f"{LIB}/caddy")
    validate_front(host, caddy, caddyfile)
    nftfile = stage / "firewall.nft"
    nftfile.write_text(files[f"{ETC}/firewall.nft"][0])
    if host.run(["nft", "-c", "-f", str(nftfile)], check=False).returncode != 0:
        raise Stop("the firewall table did not validate")
    relay_conf = stage / "relay.toml"
    relay_conf.write_text(files[f"{ETC}/relay.toml"][0])
    shutil.chown(relay_conf, "root", "aip-relay")
    os.chmod(relay_conf, 0o640)
    validate_relay(host, stage, relay_conf)


def validate_relay(host: Host, stage: Path, relay_conf: Path) -> None:
    """The relay's own check, in maintenance mode, against a throwaway database."""
    shutil.chown(relay_conf, "root", "aip-relay")
    os.chmod(relay_conf, 0o640)
    tuwunel = stage / "tuwunel" if (stage / "tuwunel").exists() else at(f"{LIB}/tuwunel")
    checkdb = stage / "checkdb"
    checkdb.mkdir()
    shutil.chown(checkdb, "aip-relay", "aip-relay")
    r = host.run(["/usr/sbin/runuser", "-u", "aip-relay", "--", str(tuwunel), "-c", str(relay_conf),
                  "-O", f"database_path={toml_str(str(checkdb))}",
                  "--maintenance", "--execute", "server shutdown"], check=False, timeout=180)
    if r.returncode != 0:
        raise Stop("the relay's configuration did not pass the relay's own check")


def retire_pending(keep: str) -> None:
    """After an outcome is proven and the rollback fenced: the record first (so an interruption
    never leaves a record without its file), then the payload and the confirmation."""
    at(f"{STATE}/firewall-pending").unlink(missing_ok=True)
    for f in (at(keep), at(f"{STATE}/firewall-confirm")):
        f.unlink(missing_ok=True)


def fence_rollback(host: Host, unit: str) -> bool:
    """Stop the rollback's timer and its service, and show both inactive: after this, the
    rollback cannot still be about to run, or running."""
    host.systemctl("stop", f"{unit}.timer", f"{unit}.service", check=False)
    states = [host.systemctl("is-active", f"{unit}.{k}", check=False).stdout.strip()
              for k in ("timer", "service")]
    return all(st in ("inactive", "failed") for st in states)


def reconcile_pending_firewall(host: Host) -> None:
    """A change left unconfirmed by an earlier, interrupted run: fence its rollback, load the
    previous rules it kept, show them in force, and only then forget it. A matching live table
    never counts as confirmed."""
    pending = waiting_record()
    if not pending:
        return
    if not fence_rollback(host, pending["unit"]):
        raise Stop(f"an earlier firewall change is unconfirmed and its rollback could not be "
                   f"fenced; recovery records kept: {STATE}/firewall-pending")
    nft = shutil.which("nft") or "/usr/sbin/nft"
    keep = pending["rollback_file"]
    if live_fingerprint(host) == pending["previous"]:
        retire_pending(keep)  # already proven: the previous rules are in force, the rollback fenced
        say("an earlier unconfirmed firewall change had already been rolled back; its record is retired")
        return
    if not at(keep).exists() or host.run([nft, "-f", str(at(keep))], check=False).returncode != 0:
        raise Stop(f"an earlier firewall change is unconfirmed and its previous rules could not be "
                   f"loaded; recovery records kept: {STATE}/firewall-pending")
    if live_fingerprint(host) != pending["previous"]:
        raise Stop("an earlier firewall change is unconfirmed and the previous rules are not shown "
                   f"in force after loading them; recovery records kept: {STATE}/firewall-pending")
    retire_pending(keep)
    say("an earlier unconfirmed firewall change was rolled back; this run starts from the previous rules")


def validate_front(host: Host, caddy: Path, caddyfile: Path) -> None:
    """caddy validate, as the front's own user, so nothing it touches becomes root's."""
    r = host.run(["/usr/sbin/runuser", "-u", "aip-relay-front", "--", str(caddy), "validate",
                  "--config", str(caddyfile), "--adapter", "caddyfile"], check=False,
                 env={"HOME": FRONT, "PATH": "/usr/sbin:/usr/bin:/sbin:/bin"})
    if r.returncode != 0:
        raise Stop(f"the front's configuration did not validate: {r.stderr.strip()[-300:]}")


def apply_firewall(host: Host, files: dict, stage: Path) -> None:
    """Arm the automatic rollback and prove it armed, then load the new table; keep it only if a
    distinct SSH connection, from an allowed address, confirms within the time. Each outcome is
    shown from the rules in force, by their fingerprint, never assumed."""
    path = f"{ETC}/firewall.nft"
    new = files[path][0]
    want = nft_fingerprint(new)
    reconcile_pending_firewall(host)
    if live_fingerprint(host) == want:
        return
    nft = shutil.which("nft") or "/usr/sbin/nft"
    previous_text = at(path).read_text() if at(path).exists() else None
    previous = nft_fingerprint(previous_text)
    rollback = previous_text if previous_text is not None else \
        f"table inet {NFT_TABLE}\ndelete table inet {NFT_TABLE}\n"
    nonce = secrets.token_hex(8)
    unit = f"aip-relay-fw-rollback-{nonce}"
    keep = f"{ROLLBACKS if at(ROLLBACKS).is_dir() else STATE}/firewall-rollback-{nonce}.nft"
    write_file(keep, rollback, 0o600)
    host.run(["systemd-run", "--unit", unit, "--on-active", f"{CONFIRM_SECONDS}s",
              "--timer-property=AccuracySec=1s", nft, "-f", str(at(keep))])
    if host.systemctl("is-active", f"{unit}.timer", check=False).stdout.strip() != "active":
        at(keep).unlink(missing_ok=True)
        raise Stop("the firewall's automatic rollback could not be armed: the new rules were not loaded")
    pending = f"{STATE}/firewall-pending"
    write_file(pending, json.dumps({
        "nonce": nonce, "unit": unit, "session": os.environ.get("SSH_CONNECTION", ""),
        "allowed": files["_ssh_from"], "new": want, "previous": previous,
        "rollback_file": keep}) + "\n", 0o600)
    loaded = host.run([nft, "-f", str(stage / "firewall.nft")], check=False)
    if loaded.returncode != 0:
        raise Stop("the new firewall did not load; the armed rollback restores the previous rules "
                   f"within {CONFIRM_SECONDS}s. Recovery records: {pending}")
    say("the new firewall is loaded. Within 2 minutes, from a NEW SSH session, run:")
    say(f"  sudo --preserve-env=SSH_CONNECTION python3 -I {Path(__file__).resolve()} confirm-firewall {nonce}")
    say("If you cannot connect, wait: the previous rules come back by themselves.")
    confirm = at(f"{STATE}/firewall-confirm")
    end = time.time() + CONFIRM_SECONDS - 5
    while time.time() < end:
        if confirm.exists() and confirm.read_text().strip() == nonce:
            fenced = fence_rollback(host, unit)
            live = live_fingerprint(host)
            timer = "fenced" if fenced else "not fenced"
            if fenced and live == want:
                retire_pending(keep)
                say("firewall confirmed from a distinct SSH connection; the new rules are in force")
                return
            raise Stop(f"confirmed, but the new rules are not shown in force (timer {timer}, live "
                       f"{live}, expected {want}): the rollback may have run first. Recovery records "
                       f"kept: {pending}; run install again")
        time.sleep(1)
    # Not confirmed: wait for the rollback to finish, fence it, then show which rules are in force.
    for _ in range(min(30, CONFIRM_SECONDS)):
        if live_fingerprint(host) == previous:
            break
        time.sleep(1)
    fenced = fence_rollback(host, unit)
    live = live_fingerprint(host)
    if fenced and live == previous:
        retire_pending(keep)
        raise Stop("the firewall was not confirmed: the previous rules are shown back in force, "
                   "nothing else changed")
    raise Stop(f"the firewall was not confirmed, and the previous rules are NOT shown in force (live "
               f"{live}, expected {previous}). Recovery records kept: {pending} and {keep}; load the "
               "previous rules with nft -f before anything else")


def confirm_firewall(nonce: str) -> None:
    """From a distinct SSH connection, coming from an address the new rules allow."""
    pending = read_json(f"{STATE}/firewall-pending", None)
    if not pending or pending.get("nonce") != nonce:
        raise Stop("no firewall change waits for this confirmation")
    here = os.environ.get("SSH_CONNECTION", "").split()
    if len(here) < 2:
        raise Stop("run it over SSH, with sudo --preserve-env=SSH_CONNECTION, as printed")
    if " ".join(here[:2]) == " ".join(pending.get("session", "").split()[:2]):
        raise Stop("this is the installing session: confirm from a NEW SSH connection")
    client = ipaddress.ip_address(here[0])
    if not any(client in ipaddress.ip_network(n) for n in pending.get("allowed", [])):
        raise Stop(f"this connection comes from {client}, which --ssh-from does not include")
    write_file(f"{STATE}/firewall-confirm", nonce + "\n", 0o600)
    say("confirmed: a new SSH connection reached the server through the new firewall")


def keep_previous(manifest: Manifest, path: str) -> None:
    """Keep what is at `path` as `path`.prev for rollback: whole or not at all. The copy gets its
    name only once it is complete and synced, so a command killed meanwhile leaves no half of one."""
    prev = at(path + ".prev")
    owned_or_absent(manifest, path + ".prev")
    manifest.own("paths", path + ".prev")
    fd, tmp = tempfile.mkstemp(dir=temp_folder(prev), prefix=f".{prev.name}.")
    try:
        with open(at(path), "rb") as src, os.fdopen(fd, "wb") as dst:
            st = os.fstat(src.fileno())
            shutil.copyfileobj(src, dst, 1 << 20)
            dst.flush()
            os.fchmod(dst.fileno(), st.st_mode & 0o7777)
            if os.geteuid() == 0:
                os.fchown(dst.fileno(), st.st_uid, st.st_gid)
            os.fsync(dst.fileno())
        os.replace(tmp, prev)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def forget_previous(manifest: Manifest, prev: str) -> None:
    """Once a kept file is gone its name is nobody's: a later file there is not this command's."""
    if manifest.owns("paths", prev):
        manifest.data["paths"].remove(prev)
        manifest.save()


def files_to_restore(manifest: Manifest) -> list[str]:
    """Every file rollback would put back, all checked before anything is stopped or replaced: the
    kept file, what it replaces, and each file whose mode and owner rollback sets again must be
    recorded as this command's, and plain files."""
    paths = [p for p in manifest.data["committed"] if p != f"{ETC}/Caddyfile"]  # the front is rendered
    paths += [p for p in (f"{LIB}/tuwunel", f"{LIB}/caddy") if p not in paths]
    restore = [p for p in paths if os.path.lexists(at(p + ".prev"))]
    problems = []
    set_again = [p for p in manifest.data["committed"] if p in FILE_MODES]
    for path in dict.fromkeys([*(p + ".prev" for p in restore), *restore, *set_again, f"{ETC}/Caddyfile"]):
        if not os.path.lexists(at(path)):
            continue
        if not manifest.owns("paths", path):
            problems.append(f"{path} is not recorded as this command's")
        elif at(path).is_symlink() or not at(path).is_file():
            problems.append(f"{path} is not a plain file")
    if problems:
        raise Stop("rollback refused, nothing was changed:\n  " + "\n  ".join(problems)
                   + "\nLook at each one and move it elsewhere, then run rollback again")
    return restore


def drop_older_files(manifest: Manifest) -> None:
    """Before a new change, with the last one committed: what it kept for rollback is of no more
    use, and must not be mixed into the rollback of this one."""
    if not incomplete():
        for path in [p for p in manifest.data["paths"] if p.endswith(".prev")]:
            at(path).unlink(missing_ok=True)
            forget_previous(manifest, path)


def activate(host: Host, manifest: Manifest, files: dict, stage: Path, binaries: bool,
             access: dict | None = None) -> None:
    """Mark, prove stopped, swap (owned paths only), commit, start, check live (Decision 008)."""
    files = {k: v for k, v in files.items() if not k.startswith("_")}
    for path in files:
        owned_or_absent(manifest, path)
    drop_older_files(manifest)
    marker(MARK_INCOMPLETE, True)
    stop_services(host)
    stop_stray_consoles(host)  # before any binary is replaced, while they still read as they are
    for path, (content, mode, owner, group) in files.items():
        if not at(path).exists():
            manifest.own("paths", path)
        elif at(path).read_bytes() != content.encode():
            keep_previous(manifest, path)
        write_file(path, content, mode, owner, group)
    if binaries:
        for b in ("tuwunel", "caddy"):
            dest = f"{LIB}/{b}"
            owned_or_absent(manifest, dest)
            if at(dest).exists():
                keep_previous(manifest, dest)
            else:
                manifest.own("paths", dest)
            install_binary(stage / b, at(dest))
    if access is not None:  # the recorded policy changes only here, after the swap, still marked
        if not manifest.owns("paths", ACCESS):
            manifest.own("paths", ACCESS)
        write_file(ACCESS, json.dumps(access, indent=1) + "\n", 0o600)
    for unit in UNITS:
        manifest.own("units", unit)
    host.systemctl("daemon-reload")
    host.systemctl("enable", "--now", "aip-relay-firewall.service")
    host.systemctl("restart", "systemd-journald@aip-relay.service", check=False)
    manifest.data["committed"] = {p: hashlib.sha256(c.encode()).hexdigest() for p, (c, *_rest) in files.items()}
    manifest.save()
    commit_and_start(host)


def before_the_guard() -> bool:
    """This server's relay was installed by a version without the registration guard."""
    return at(MANIFEST).exists() and not at(UNITS["aip-relay-guard.service"]).exists()


def require_guard() -> None:
    """Before the first change of anything that restarts the relay: a restart needs the guard."""
    if before_the_guard():
        raise Stop("this relay was installed before the registration guard: run install from this clone "
                   "first (it keeps the accounts and the access mode). The relay was left as it is: "
                   "nothing was changed")


def hold_off() -> None:
    """While `closing` is there, no start with registration on: whatever wrote the file, it is off."""
    path = f"{ETC}/relay.toml"
    if closing() and (now := at(path).read_text()) != (off := registration_off(now)):
        write_file(path, off, 0o640, "root", "aip-relay")
        manifest = Manifest()
        manifest.data["committed"][path] = hashlib.sha256(off.encode()).hexdigest()
        manifest.save()


def proven_down(host: Host) -> bool:
    return all(host.systemctl("is-active", u, check=False).stdout.strip() in ("inactive", "failed") for u in SERVICES)


def commit_and_start(host: Host) -> None:
    hold_off()  # before the mark goes: from then on a reboot starts what the file says
    stop_stray_consoles(host)  # before the commit: nothing may hold the database
    marker(MARK_INCOMPLETE, False)
    if stopped():
        say("the change is committed; the relay stays stopped (run start to start it)")
        return
    units = tuple(reversed(SERVICES))  # the relay, the guard, then the front
    host.systemctl("enable", *units)
    host.systemctl("start", *units)
    for _ in range(30):
        if backend_registration() in ("on", "off"):
            break
        time.sleep(1)
    if not status(host, quiet=True, starting=True):
        marker(MARK_INCOMPLETE, True)
        stop_services(host)
        status(host)
        raise Stop("the started relay failed its checks: both are stopped again, and stay down "
                   "until install or rollback")


SERVER_NAME_RE = re.compile(r'^server_name = "([^"\\]*)"$', re.M)


def installed_identity() -> dict:
    """The relay's name as the installed files hold it, read only: relay.toml's server_name
    (the name the relay's data was made under), the Caddyfile's site address and access.json.
    Missing files are None; a relay.toml whose server_name line is not ours is a stop."""
    found = {"data": at(DATA).is_dir() and any(at(DATA).iterdir()), "relay": None, "front": None,
             "access": (read_json(ACCESS, None) or {}).get("name")}
    conf = at(f"{ETC}/relay.toml")
    if conf.exists():
        names = SERVER_NAME_RE.findall(conf.read_text())
        if len(names) != 1:
            raise Stop(f"{ETC}/relay.toml has no single server_name line as install writes it: "
                       "nothing was changed; check it by hand")
        found["relay"] = names[0]
    front = at(f"{ETC}/Caddyfile")
    if front.exists():
        sites = re.findall(r"^(\S+):443 \{$", front.read_text(), re.M)
        found["front"] = sites[0] if len(sites) == 1 else "?"
    return found


def check_identity(name: str) -> None:
    """Refuse, before any change, to install over relay data made under another name, or over
    installed files that disagree on the name: the store is never renamed or wiped to fit."""
    found = installed_identity()
    named = {k: v for k, v in found.items() if k != "data" and v is not None}
    if found["data"] and "relay" not in named:
        raise Stop(f"relay data is in {DATA} but no {ETC}/relay.toml names it: nothing was changed. "
                   "Restore relay.toml, or teardown first if the data is not wanted")
    other = sorted({f"{k} {v!r}" for k, v in named.items() if v != name})
    if other:
        raise Stop(f"this server's relay is installed under another name ({', '.join(other)}), "
                   f"not {name!r}: nothing was changed. Its data stays under its own name; "
                   "teardown first to change it")


def install(host: Host, args) -> None:
    head = check_clone()
    arch = check_system(host)
    name = check_name(args.name)
    ssh_from = parse_addresses(args.ssh_from, "--ssh-from")
    manifest = Manifest()
    stored = read_json(ACCESS, None)
    if stored is None:
        if not args.allow_from:
            raise Stop("a first install must be restricted: give --allow-from")
        access = {"name": name, "mode": "restricted", "allow": parse_addresses(args.allow_from, "--allow-from")}
    else:
        if stored["name"] != name:
            raise Stop(f"this server's relay is {stored['name']}: teardown first to change the name")
        access = dict(stored)
        if args.allow_from:
            if access["mode"] == "open":
                raise Stop("the relay is open: use restrict --allow-from to restrict it")
            access["allow"] = parse_addresses(args.allow_from, "--allow-from")
    check_identity(name)
    check_prerequisites()
    check_conflicts(host, manifest)
    addresses = check_name_resolves(name)
    check_ssh_session(ssh_from)
    say(f"installing at clone {head}: https://{name} ({', '.join(addresses)}), access {access['mode']}")
    with Lock():
        ensure_state(manifest)
        ensure_users(host, manifest)
        ensure_dirs(manifest)
        empty_temp_folders(manifest)
        for path in unlisted(manifest):
            say(f"install: left as it is, not recorded as this command's: {path}")
        stage = staging_folder()
        try:
            stage_binaries(stage, arch)
            invites = read_json(INVITES, {"entries": []})
            registration = not closing() and any(usable(e) for e in invites["entries"])
            nft_bin = shutil.which("nft") or "/usr/sbin/nft"
            files = files_for(name, access, registration, ssh_from, nft_bin)
            validate_staged(host, stage, files)
            problems = firewall_problems(host) + foreign_table(host, manifest)  # read again, just before the live change
            if problems:
                raise Stop("refused before the firewall change, nothing applied:\n  " + "\n  ".join(problems))
            manifest.own("nft", True)  # before it is loaded: an install cut off after that is torn down with it
            apply_firewall(host, files, stage)
            activate(host, manifest, files, stage, binaries=True, access=access)
        finally:
            shutil.rmtree(stage, ignore_errors=True)
    say("install: done" + (" (stopped)" if stopped() else ""))


# ---------------------------------------------------------------- access, stop, start

def set_access(host: Host, access: dict) -> None:
    """Validate offline, mark, prove the front stopped, swap the Caddyfile, store the mode, commit.
    A failure before the commit leaves the front down (incomplete), never on the old policy."""
    manifest = Manifest()
    with Lock():
        if incomplete():
            raise Stop("an unfinished change: run install or rollback first")
        require_guard()
        content = render_caddyfile(access["name"], access)
        stage = staging_folder()
        try:
            os.chmod(stage, 0o755)
            (stage / "Caddyfile").write_text(content)
            os.chmod(stage / "Caddyfile", 0o644)
            validate_front(host, at(f"{LIB}/caddy"), stage / "Caddyfile")
            marker(MARK_INCOMPLETE, True)
            stop_services(host, ("aip-relay-front.service",))
            write_file(f"{ETC}/Caddyfile", content, 0o644, "root", "root")
            write_file(ACCESS, json.dumps(access, indent=1) + "\n", 0o600)
            manifest.data["committed"][f"{ETC}/Caddyfile"] = hashlib.sha256(content.encode()).hexdigest()
            manifest.save()
            commit_and_start(host)
        finally:
            shutil.rmtree(stage, ignore_errors=True)


def cmd_open(host: Host) -> None:
    """The explicit public step: only with a valid certificate, the name typed back."""
    a = access_state()
    if a["mode"] == "open":
        say("open: it is already open")
        return
    state, line = certificate(a["name"])
    if state != "valid":
        raise Stop(f"not opened: {line}")
    typed = input(f"Any address will reach https://{a['name']}. Type its name to open it: ")
    if typed.strip() != a["name"]:
        raise Stop("not opened: the name typed did not match")
    set_access(host, {"name": a["name"], "mode": "open", "allow": []})
    say("open: any address can now reach the relay over HTTPS; only invited people can make an account")


def cmd_restrict(host: Host, allow: list[str]) -> None:
    a = access_state()
    set_access(host, {"name": a["name"], "mode": "restricted", "allow": parse_addresses(allow, "--allow-from")})
    say("restrict: only the listed addresses reach the relay")


def cmd_stop(host: Host) -> None:
    with Lock():
        marker(MARK_STOPPED, True)
        stop_services(host)
        host.systemctl("disable", *SERVICES, check=False)
    say("stop: both services are proven stopped, and stay stopped (reboot included) until start")


def cmd_start(host: Host) -> None:
    with Lock():
        if incomplete():
            raise Stop("an unfinished change: run install or rollback first")
        require_guard()
        marker(MARK_STOPPED, False)
        commit_and_start(host)
    say("start: the relay is running")


def cmd_rollback(host: Host) -> None:
    """Back to the previous files, with the front re-rendered from the stored access mode and
    everything validated offline before the commit."""
    with Lock():
        manifest = Manifest()
        if not incomplete():
            raise Stop("nothing to roll back: no unfinished change")
        require_guard()
        restore = files_to_restore(manifest)
        stop_services(host)
        stop_stray_consoles(host)
        a = access_state()
        for path in restore:
            os.replace(at(path + ".prev"), at(path))
            forget_previous(manifest, path + ".prev")
        hold_off()  # an older file may have it on; what is validated below is what starts
        for path in manifest.data["committed"]:
            if path in FILE_MODES and at(path).exists():  # the owner a .prev copy may have lost
                mode, owner, group = FILE_MODES[path]
                os.chmod(at(path), mode)
                if os.geteuid() == 0:
                    shutil.chown(at(path), owner, group)
        # The front always follows the stored mode, never an older file.
        write_file(f"{ETC}/Caddyfile", render_caddyfile(a["name"], a), 0o644, "root", "root")
        stage = staging_folder()
        try:
            os.chmod(stage, 0o755)
            shutil.copy2(at(f"{ETC}/Caddyfile"), stage / "Caddyfile")
            validate_front(host, at(f"{LIB}/caddy"), stage / "Caddyfile")
            relay_conf = stage / "relay.toml"
            shutil.copy2(at(f"{ETC}/relay.toml"), relay_conf)
            validate_relay(host, stage, relay_conf)
        finally:
            shutil.rmtree(stage, ignore_errors=True)
        for path in manifest.data["committed"]:
            if at(path).exists():
                manifest.data["committed"][path] = sha256_file(at(path))
        manifest.save()
        host.systemctl("daemon-reload")
        say("rollback: restored " + (", ".join(restore) or "nothing older") + "; the front follows "
            f"the stored mode ({a['mode']})")
        commit_and_start(host)


# ---------------------------------------------------------------- admin operations

class AdminOp:
    """One admin operation (Decision 008): lock, mark, stop; private console runs while down;
    then commit and start. Any failure inside leaves the mark, so the relay stays down."""

    def __init__(self, host: Host, precheck=None, begun=None):
        self.host = host
        self.begun = begun  # once nothing can start any more, before the services are stopped
        self.precheck = precheck  # under the lock, before the first change; its text stops it

    def __enter__(self):
        self.lock = Lock().__enter__()
        if incomplete():
            self.lock.__exit__(None, None, None)
            raise Stop("an unfinished change: run install or rollback first")
        why = self.precheck() if self.precheck else None
        if why:
            self.lock.__exit__(None, None, None)
            raise Stop(why)
        try:
            require_guard()
            marker(MARK_INCOMPLETE, True)
            if self.begun:
                self.begun()
            stop_services(self.host)
            stop_stray_consoles(self.host)
        except BaseException:
            self.lock.__exit__(None, None, None)
            raise
        return self

    def console(self, commands: list[str]) -> list[str]:
        return self.talk(lambda command: [command(c) for c in commands])

    def talk(self, with_console):
        """One console run; what is asked can depend on what was answered."""
        console = Console(str(at(f"{ETC}/relay.toml")))
        try:
            outputs = with_console(console.command)
            code = console.shutdown()
        finally:
            console.kill()  # idempotent: a no-op after a clean shutdown
        if code != 0:
            raise Stop("the relay's console did not shut down cleanly: the relay stays down "
                       "until install, rollback or a successful rerun")
        return outputs

    def commit(self) -> None:
        commit_and_start(self.host)

    def __exit__(self, exc_type, exc, tb):
        if exc_type is not None and incomplete():
            say("the operation stopped part-way: nothing is started until install, rollback "
                "or a successful rerun")
        elif exc_type is not None and not stopped():
            say("the relay was starting again; whether it runs was not seen: check status")
        self.lock.__exit__(None, None, None)
        return False


def registration_off(conf: str) -> str:
    """The same configuration, of this version or an older one, with registration off."""
    text, n = re.subn(r"(?m)^(\[global\.registration\]\nenable = )(?:true|false)$", r"\1false", conf)
    if n != 1:
        raise Stop(f"{ETC}/relay.toml has no registration setting as install writes it")
    return text


def set_registration(on: bool) -> bool:
    """Writes the relay's own setting, and returns it: never on while `closing` holds it off."""
    on = on and not closing()
    a = access_state()
    content = render_relay_toml(a["name"], static_token(), on)
    write_file(f"{ETC}/relay.toml", content, 0o640, "root", "aip-relay")
    manifest = Manifest()
    manifest.data["committed"][f"{ETC}/relay.toml"] = hashlib.sha256(content.encode()).hexdigest()
    manifest.save()
    return on


def record_invites(entries: list[dict]) -> list[dict]:
    kept = [{"handle": handle(e["token"]), "uses": e["uses"], "max": e["max"], "expires": e["expires"]}
            for e in entries]
    write_file(INVITES, json.dumps({"at": time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime()),
                                    "entries": kept}, indent=1) + "\n", 0o600)
    return kept


def invitations_blocked() -> str | None:
    """Why invitations may not be issued, or None. The expected mode comes from root's own
    manifest: once this command has installed the guard, registration is fenced until activated,
    and an installed guard whose state is missing stays closed. No invitation is issued then."""
    if closing():
        return f"{PENDING}. Nothing was issued and nothing was changed"
    try:
        manifest = json.loads(at(MANIFEST).read_text())
        if not isinstance(manifest, dict) or not isinstance(manifest.get("committed"), dict):
            raise ValueError
    except (OSError, ValueError):
        return ("this server has no readable record of its install: whether registration is "
                "guarded is unknown, so nothing was issued and nothing was changed")
    if not manifest.get("guard_initialized"):
        committed, units = manifest["committed"], manifest.get("units") or []
        guard_signs = (GUARD_SCRIPT in committed or "aip-relay-guard.service" in units
                       or "aip-relay-guard" in (manifest.get("users") or [])
                       or GUARD in (manifest.get("paths") or []) or os.path.lexists(at(GUARD)))
        if guard_signs:
            return ("this server's install record and its guard disagree: whether registration is "
                    "guarded is unknown, so nothing was issued and nothing was changed")
        legacy = ({f"{ETC}/relay.toml", f"{ETC}/Caddyfile"} <= set(committed)
                  and {"aip-relay.service", "aip-relay-front.service"} <= set(units))
        if not legacy:
            return ("this server's install record is incomplete: whether registration is guarded "
                    "is unknown, so nothing was issued and nothing was changed")
        return None  # positively a complete relay from before the guard: unchanged
    if not at(f"{GUARD}/initialized").is_file():
        return ("the registration guard's state is missing: registration stays closed "
                "(registration-reopen): nothing was issued and nothing was changed")
    if activation_unlisted():
        return (f"{ACTIVATION} exists and was not made by registration-activate: nothing was issued "
                "and nothing was changed")
    if not activated():
        return ("registration is fenced until protected registration is activated "
                "(registration-activate): nothing was issued and nothing was changed")
    if os.path.lexists(at(f"{GUARD}/quarantine")):
        return ("registration is quarantined (registration-reopen): nothing was issued and nothing "
                "was changed")
    return None


def guard_refuses_a_token_elsewhere() -> bool:
    """Asked live: the running guard refuses a registration token sent as a confirmation. The
    request names no account and no real token, so nothing could come of it either way."""
    body = json.dumps({"devices": [], "auth": {"type": "m.login.registration_token",
                                               "token": "synthetic-check", "session": "check"}}).encode()
    conn = http.client.HTTPConnection("127.0.0.1", GUARD_PORT, timeout=10)
    try:
        conn.request("POST", CONFIRM_POST[3], body=body, headers={"Content-Type": "application/json"})
        answer = conn.getresponse()
        return answer.status == 403 and b"not accepted by this relay" in answer.read(4096)
    except (OSError, http.client.HTTPException):
        return False
    finally:
        conn.close()


def guard_refuses_registration() -> bool:
    """Asked live: the running guard answers a registration, which holds nothing, with 'closed'."""
    conn = http.client.HTTPConnection("127.0.0.1", GUARD_PORT, timeout=10)
    try:
        conn.request("POST", "/_matrix/client/v3/register", body=b"{}", headers={"Content-Type": "application/json"})
        answer = conn.getresponse()
        return answer.status == 503 and b"Registration is closed on this relay" in answer.read(4096)
    except (OSError, http.client.HTTPException):
        return False
    finally:
        conn.close()


def quarantine_held(host: Host) -> bool:
    """A quarantine whose own record is there, as the guard writes it (no record is no evidence, and an
    in-flight one is not enough), held by the committed guard, which runs and refuses registration.
    Not to be asked under GuardBoundary: the live checks need the guard's own turn. A guard that just
    started turns an in-flight record into a quarantine: a few seconds are given for that. Existing
    accounts can then go on, and registration-reopen, which needs the relay running, can be used."""
    for wait in (1,) * 9 + (0,):
        state = guard_state()
        if state not in ("quarantine", "inflight"):
            return False
        if (state == "quarantine" and unsettled_records(("quarantine",))[0] and not unsettled_records()[1]
                and guard_live_identity(host)[0] and guard_refuses_a_token_elsewhere() and guard_refuses_registration()):
            return True
        time.sleep(wait)
    return False


def cmd_registration_activate(host: Host, confirm=input) -> None:
    """The explicit transition to guarded registration: from here on, invitations can be made and
    used. Only when everything the guard depends on is shown live; otherwise nothing changes."""
    with Lock():
        if incomplete() or stopped():
            raise Stop("the relay is not running as installed: run install, rollback or start first")
        require_guard()
        if activation_unlisted():
            raise Stop(f"{ACTIVATION} exists and was not made by registration-activate: remove it first. "
                       "Nothing was changed")
        state = guard_state()
        if state == "open":
            say("registration-activate: already activated; nothing was changed")
            return
        if state != "not activated" or any(os.path.lexists(at(f"{GUARD}/{n}")) for n in ("quarantine", "inflight")):
            raise Stop("the guard has an unsettled state: run registration-reopen first. Registration "
                       "stays fenced; nothing was changed")
        listed = read_json(INVITES, {"entries": [], "at": None})
        n = len([e for e in listed["entries"] if usable(e)])
        say("registration-activate: an invitation made earlier, unused and not expired, becomes usable again, "
            "with the same expiry and number of uses")
        say(f"registration-activate: {n} such invitation{'' if n == 1 else 's'} when last listed "
            f"({listed['at'] + ' UTC' if listed['at'] else 'never'}). To see them now, run invites; to cancel "
            "one, uninvite <handle>. Both work before this step")
        if confirm("Type activate to go on: ").strip() != "activate":
            raise Stop("not confirmed: registration stays fenced; nothing was changed")
        proven, lines = live_identity(host)
        if not proven:
            raise Stop("not everything is proven live (" + "; ".join(line for line in lines if "NOT proven" in line
                       or "names" in line) + "): registration stays fenced; nothing was changed")
        if not status(host, quiet=True):
            raise Stop("status has a failed check: registration stays fenced; nothing was changed")
        if not guard_refuses_a_token_elsewhere():
            raise Stop("the running guard does not refuse a registration token outside registration: "
                       "registration stays fenced; nothing was changed")
        Manifest().own("paths", ACTIVATION)
        write_file(ACTIVATION, "protected registration, activated by own-relay.py\n", 0o644, "root", "root")
        sync_dir(at(ETC))
        if guard_state() != "open":
            at(ACTIVATION).unlink(missing_ok=True)
            raise Stop("the activation did not take: registration stays fenced")
        say("registration-activate: done; invitations can be made (invite) and used, one registration at a time")


def cmd_invite(host: Host, days: int) -> None:
    if not sys.stdout.isatty():
        raise Stop("invite shows the token once, on a terminal only: run it at a terminal")
    if not 1 <= days <= 30:
        raise Stop("--days is 1 to 30")
    with AdminOp(host, precheck=invitations_blocked) as op:
        out = op.console([f"token issue --once --max-age {days}d", "token list"])
        m = ISSUED_RE.search(re.sub(r"\s*\n\s*", " ", out[0]))
        if not m:
            raise Stop("the relay did not issue a token")
        token = m.group(1)
        listed = inventory(out[1])
        if listed is not None:  # else the record stays as it was, until `invites`
            record_invites(limited(listed))
        set_registration(True)
        op.commit()
    if not stopped() and backend_registration() != "on":
        raise Stop("registration did not turn on: check status")
    print(f"\n  Invitation (handle {handle(token)}), single-use, valid {days} day(s):\n\n    {token}\n",
          flush=True)
    say("give it to one person privately, as you would a password. It is not shown again.")


MOST_IN_BATCH = 20  # each is a console command of its own, and the relay is stopped meanwhile
READER_RE = re.compile(r"[A-Za-z0-9._~-]{1,64}")  # what an inbox takes as an invitation
NONE_MADE = "No invitation was made."
SEE = "  sudo python3 -I scripts/own-relay.py invites"
CANCEL = "and cancel those that are not wanted, with uninvite."
MAYBE_MADE = "Some invitations may have been made. No block is shown."


def when(expires: str) -> time.struct_time:
    return time.strptime(expires, "%Y-%m-%d %H:%M:%S")  # UTC, as the relay prints it


def day(at_: time.struct_time) -> str:
    months = ("January", "February", "March", "April", "May", "June", "July", "August",
              "September", "October", "November", "December")
    return f"{at_.tm_mday} {months[at_.tm_mon - 1]}"


def invitation_block(name: str, entries: list[dict]) -> str:
    """The block an owner pastes in their inbox (Decision 017). Its members stand in this order,
    without spaces: the inbox refuses anything else. Its end is the first one the relay gave."""
    until = time.strftime("%Y-%m-%dT%H:%M:%SZ", min(when(e["expires"]) for e in entries))
    text = json.dumps({"v": 1, "relay": f"https://{name}", "until": until,
                       "invites": [e["token"] for e in entries]}, separators=(",", ":"))
    body = base64.urlsafe_b64encode(text.encode()).decode().rstrip("=")
    lines = [body[i:i + 64] for i in range(0, len(body), 64)]
    return "\n".join(["AIP1-INVITATIONS", *lines, "AIP1-END"])


class BatchRun:
    """One batch at the relay's console. `result` says how it went, and `tokens` is the relay's
    whole list afterwards if it was understood, else None: then nothing is decided from it."""

    def __init__(self, count: int, days: int):
        self.count, self.days = count, days
        self.begun = False  # an issue command was sent: from then on something may exist
        self.result, self.tokens, self.new = "unread", None, []

    def __call__(self, command) -> None:
        before = inventory(command("token list"))
        if before is None:
            return  # nothing was issued, and nothing is changed
        said = {}  # only what the relay itself named as made for us is ever revoked
        self.begun = True
        for _ in range(self.count):
            m = ISSUED_RE.match(flat(command(f"token issue --once --max-age {self.days}d")))
            if not m or m.group(1) in before or m.group(1) in said:
                break
            said[m.group(1)] = {"token": m.group(1), "uses": int(m.group(2)), "max": int(m.group(3)),
                                "expires": m.group(4)}
        after = inventory(command("token list"))
        if (after is not None and len(said) == self.count and self.kept(before, after)
                and set(after) - set(before) == set(said)
                and all(after[t] == e and READER_RE.fullmatch(t) and e["uses"] == 0 and e["max"] == 1
                        and usable(e) for t, e in said.items())):
            self.result, self.tokens, self.new = "whole", after, list(said.values())
            return
        for token in said:
            command(f"token revoke {token}")
        left = inventory(command("token list"))
        if left is None or not set(left) <= set(before) or not self.kept(before, left):
            self.result = "unsure"
            return
        self.result, self.tokens = "cancelled" if said else "none", left

    @staticmethod
    def kept(before: dict, now: dict) -> bool:
        """Every earlier token is there as it was; one that is over may be gone."""
        return all(now.get(t) == e or (t not in now and e["expires"] and not usable({**e, "max": e["uses"] + 1}))
                   for t, e in before.items())


def cmd_invite_batch(host: Host, count: int, days: int, confirm=input) -> None:
    if not (sys.stdout.isatty() and sys.stdin.isatty()):
        raise Stop("invite shows the block once, on a terminal only: run it at a terminal")
    if not 2 <= count <= MOST_IN_BATCH:
        raise Stop(f"--batch is 2 to {MOST_IN_BATCH}")
    if not 1 <= days <= 30:
        raise Stop("--days is 1 to 30")
    if why := invitations_blocked():
        raise Stop(why)
    name = name_of()
    print(f"This makes {count} invitations for new accounts on {name}, in one block.\n"
          "The block needs Agent Inbox 0.3 or later. Version 0.2.x can't take it.\n"
          "The relay stops while they are made, usually for less than a minute.", flush=True)
    try:
        yes = confirm(f"Each works once, until {day(time.gmtime(time.time() + days * 86400))}. "
                      "Go on? [y = yes / Return = no] ")
    except EOFError:
        yes = ""
    if yes.strip().lower() not in ("y", "yes"):
        print(NONE_MADE, flush=True)
        return
    run = BatchRun(count, days)
    try:
        with AdminOp(host, precheck=invitations_blocked) as op:
            op.talk(run)
            if run.tokens is not None:
                record_invites(limited(run.tokens))
                set_registration(any(usable(e) for e in limited(run.tokens)))
            op.commit()
    except (Stop, OSError, KeyboardInterrupt) as exc:
        if not run.begun:
            raise
        # While the relay is down `invites` refuses: bringing it back comes first.
        # `install` first: `rollback` restores the files from before the last change, and after
        # an upgrade those are an older relay's.
        first = (f"The relay is down. Bring it back first, with the addresses you gave at first:\n"
                 f"  sudo python3 -I scripts/own-relay.py install {name} --ssh-from <address>\n"
                 "If that does not work (it can bring back an older version of the relay):\n"
                 "  sudo python3 -I scripts/own-relay.py rollback" if incomplete()
                 else "Check first that the relay is running, with status.")
        text = (f"{exc}\n" if str(exc) else "") + (
            f"{MAYBE_MADE}\n{first}\nThen see them:\n{SEE}\n{CANCEL}")
        if isinstance(exc, KeyboardInterrupt):
            say(f"stopped: {text}")
            raise SystemExit(130) from None  # all is said: main has nothing to add
        raise Stop(text) from None
    # From here on the operation is over and the relay is as it was: running, or stopped by the
    # operator before.
    if run.result == "unread":
        raise Stop(f"{NONE_MADE} The relay's list of invitations could not be read.")
    if run.result == "none":
        raise Stop(f"{NONE_MADE} The relay did not make any.")
    if run.result == "cancelled":
        raise Stop("The relay did not make all of them. Those it made are cancelled. No block is\n"
                   "shown. You can run the command again.")
    if run.result == "unsure":
        raise Stop(f"{MAYBE_MADE} See them:\n{SEE}\n{CANCEL}")
    block = invitation_block(name, run.new)
    these = "\n".join(f"  sudo python3 -I scripts/own-relay.py uninvite {handle(e['token'])}" for e in run.new)
    try:
        if not stopped() and backend_registration() != "on":
            raise Stop(f"The {count} invitations were made, but registration did not turn on. No block is\n"
                       f"shown. Check status. Then cancel these {count}, and make a new block:\n{these}")
        if not stopped():
            print("The relay is running again.", flush=True)
        print(f"""
{count} invitations, in one block. It is shown only once.
Whoever has it can make up to {count} accounts on this relay. Send it privately
to the one person who will share projects, never to a group or an agent.
If that is you, copy it into your own inbox.

{block}

Copy all of it, from AIP1-INVITATIONS to AIP1-END.
In Agent Inbox, type:  add invitations   and paste it there.
When it says "Saved in your inbox", clear this screen and your clipboard.

To see which are unused:  sudo python3 -I scripts/own-relay.py invites
To cancel one:            sudo python3 -I scripts/own-relay.py uninvite <handle>""", flush=True)
    except (OSError, KeyboardInterrupt) as exc:
        # None, part or all of it is on the screen, and it can't be shown again.
        with contextlib.suppress(OSError):
            print(f"\nThe {count} invitations were made, but the block may not be shown whole.\n"
                  f"If AIP1-END is missing, don't use it: cancel these {count}, then make a new block.\n"
                  f"{these}", file=sys.stderr, flush=True)
        if isinstance(exc, OSError):  # what is still held for it can't be written either
            os.dup2(os.open(os.devnull, os.O_WRONLY), sys.__stdout__.fileno())
        raise SystemExit(130 if isinstance(exc, KeyboardInterrupt) else 1) from None


NOT_READ = "the relay's list of invitations could not be read: registration is left as it was"


def cmd_invites(host: Host) -> None:
    with AdminOp(host) as op:
        tokens = inventory(op.console(["token list"])[0])
        if tokens is not None:
            entries = limited(tokens)
            kept = record_invites(entries)
            on = set_registration(any(usable(e) for e in entries))
        op.commit()
    if tokens is None:
        raise Stop(NOT_READ)
    for e in kept:
        state = ("used or expired" if not usable(e) else "usable" if not guard_closure()
                 else "unused, and not usable while registration is closed")
        say(f"invites: {e['handle']}  used {e['uses']}/{e['max']}  expires {e['expires']} UTC  ({state})")
    say(f"invites: registration {registration_now(on)}")


def cmd_uninvite(host: Host, wanted: str) -> None:
    said, left, wrong = "", None, None
    with AdminOp(host) as op:
        before = inventory(op.console(["token list"])[0])
        try:
            if before is None:  # a short list can't show that a handle means only one
                raise Stop(f"nothing was cancelled: {NOT_READ}")
            token = resolve_handle([e["token"] for e in limited(before)], wanted)
        except Stop as exc:
            wrong = exc
        else:
            said, listed = op.console([f"token revoke {token}", "token list"])
            left = inventory(listed)
            if left is not None:
                entries = limited(left)
                record_invites(entries)
                on = set_registration(any(usable(e) for e in entries))
        op.commit()
    if wrong:
        raise wrong
    if left is None:
        answer = "said that it was cancelled" if "revoked successfully" in said else "did not say that it was cancelled"
        raise Stop(f"{wanted}: the relay {answer}, and that could not be checked:\n{NOT_READ}. See it with:\n{SEE}")
    if token in left:
        raise Stop(f"{wanted} was NOT cancelled: the relay still lists it")
    say(f"uninvite: {wanted} revoked; registration {registration_now(on)}")


ALL_CLEAN = "uninvite --all: CLEAN. No unused, unexpired invitation is left, and registration is off."
ALL_FAILED = "uninvite --all: FAILED [{}]. Don't take this relay as closed."


def cancel_every_invitation(op: AdminOp) -> str | None:
    """Cancels each invitation with a use and time left, usable now or only held back by the guard.
    None if a list from a fresh console shows that nothing else changed and nothing is left; else
    the code of what is not certain. It never prints: the relay's answers hold the invitations."""
    static, gone, refused = static_token(), set(), False

    def session(command) -> dict | None:
        nonlocal refused
        before = inventory(command("token list"))
        for e in limited(before or {}):
            if usable(e):
                gone.add(e["token"])
                refused |= "revoked successfully" not in command(f"token revoke {e['token']}")
        return before

    set_registration(False)  # first: whatever happens from here on, the relay starts with it off
    before = op.talk(session)
    after = inventory(op.console(["token list"])[0]) if before is not None else None
    if before is None or after is None:
        return "list-not-understood"
    record_invites(limited(after))
    if refused or gone & set(after):
        return "not-cancelled"
    rest = {t: e for t, e in before.items() if t not in gone}
    if not set(after) <= set(rest) or not BatchRun.kept(rest, after):
        return "list-changed"
    if any((e["max"] is None or e["uses"] < e["max"]) and (e["expires"] is None or usable({**e, "max": e["uses"] + 1}))
           for t, e in after.items() if t != static):
        return "other-token"  # not one of this command's invitations: left alone, and it could be used
    return None


def cmd_uninvite_all(host: Host, confirm=None) -> bool:
    """`uninvite --all`: after the question, one fixed line and nothing else, whatever happens."""
    name, code = name_of(), "not-confirmed"

    def begin() -> str | None:
        """Under the lock: the relay is still the one that was named, and can be worked on."""
        nonlocal code
        try:
            if stopped() or name_of() != name or installed_identity()["relay"] != name:
                return "not the running relay that was named"
            require_guard()
        except Exception:  # noqa: BLE001  nothing was changed
            return "not readable"
        code = "not-checked"
        return None

    print(f"This cancels EVERY unused invitation on {name}, whoever it was made for, and turns\n"
          "registration off. Use it only on a relay set up for a test. Accounts stay. The relay stops meanwhile.", flush=True)
    try:
        yes = (sys.stdin.isatty() and sys.stdout.isatty()
               and (confirm or input)("To go on, type the relay's name: ").strip() == name)
    except (EOFError, KeyboardInterrupt):
        yes = False
    if yes:
        code = "not-started"
        try:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                with AdminOp(host, precheck=begin, begun=lambda: marker(MARK_CLOSING, True)) as op:
                    found = cancel_every_invitation(op)
                    op.commit()
                    off = backend_registration() == "off" and at(f"{ETC}/relay.toml").read_text() == render_relay_toml(
                        name, static_token(), False)
                    result = found if off else "registration-not-off"  # the worse of the two is said
                    if result is None:
                        marker(MARK_CLOSING, False)
            code = result  # only here, with everything closed: None is CLEAN
        except (Exception, KeyboardInterrupt):  # noqa: BLE001  the code says how far it came
            # A mark is no proof: down is said only when each service is seen to be down.
            with contextlib.suppress(Exception, KeyboardInterrupt):
                if code != "not-started" and incomplete() and proven_down(host):
                    code = "relay-down"
    say(ALL_FAILED.format(code) if code else ALL_CLEAN)
    return code is None


ACCOUNT_RE = re.compile(r"@[a-z0-9._=/+-]+:[A-Za-z0-9.-]+")


def cmd_accounts(host: Host) -> None:
    with AdminOp(host) as op:
        out = op.console(["users list-users"])
        op.commit()
    users = sorted(set(ACCOUNT_RE.findall(out[0])))
    for u in users:
        say(f"accounts: {u}")
    say(f"accounts: {len(users)} in all")


def cmd_disable(host: Host, account: str) -> None:
    if not ACCOUNT_RE.fullmatch(account):
        raise Stop("an account is written @name:server, as accounts lists it")
    with AdminOp(host) as op:
        out = op.console([f"users deactivate {account}"])
        op.commit()
    last = out[0].strip().splitlines()[-1] if out[0].strip() else "done"
    say(f"disable: {last}")
    say("disable: its records stay until teardown. Check the receipts for its existing sessions "
        "(Decision 008); if needed, restrict or stop.")


# ---------------------------------------------------------------- teardown

WHOLE_DIRS = (DATA, FRONT, GUARD, *TEMP_DIRS, ROLLBACKS)  # the only folders removed with everything in them

STATE_FILES = (MANIFEST, ACCESS, INVITES, STATIC_TOKEN, MARK_STOPPED, MARK_INCOMPLETE, MARK_CLOSING,
               f"{STATE}/firewall-pending", f"{STATE}/firewall-confirm")


def unit_props(host: Host, unit: str) -> dict:
    out = host.systemctl("show", "-p", "ActiveState", "-p", "InvocationID", "-p", "MainPID",
                         "-p", "ControlGroup", "-p", "KillMode", unit, check=False).stdout
    return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)


def relay_gone(host: Host, cgroup: str) -> tuple[bool, str]:
    """The relay's unit is inactive and the control group its last invocation ran in is gone or
    holds no process at any depth (the kernel's own 'populated 0', descendants included). The
    control group must be known from before the stop; anything unknown or unreadable is a 'no'."""
    props = unit_props(host, "aip-relay.service")
    if props.get("ActiveState") not in ("inactive", "failed"):
        return False, f"aip-relay.service is {props.get('ActiveState') or 'unreadable'}"
    if not cgroup.startswith("/"):
        return False, "the relay's control group was not known before the stop"
    folder = at(f"/sys/fs/cgroup{cgroup}")
    try:
        if not folder.exists():
            return True, "stopped; its control group is gone"
        events = (folder / "cgroup.events").read_text()
    except OSError as exc:
        return False, f"{cgroup} unreadable ({exc.__class__.__name__})"
    if re.search(r"^populated 0$", events, re.M):
        return True, "stopped; no process left in its control group, descendants included"
    return False, f"processes remain in {cgroup}"


def relay_live_identity(host: Host) -> tuple[bool, str, str | None]:
    """The running relay is the pinned binary, started by its unit with the committed
    configuration, migrations on (so its database refuses another server name), and healthy.
    Returns (ok, why, invocation ID). Read from the live process, not only from files."""
    props = unit_props(host, "aip-relay.service")
    if props.get("ActiveState") != "active" or not props.get("InvocationID"):
        return False, f"aip-relay.service is {props.get('ActiveState') or 'unreadable'}", None
    try:
        pid = int(props.get("MainPID", "0"))
        exe = os.readlink(at(f"/proc/{pid}/exe"))
        cmdline = at(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[:-1]
    except (ValueError, OSError) as exc:
        return False, f"the relay's process is unreadable ({exc.__class__.__name__})", None
    arch = os.uname().machine
    if exe != str(at(f"{LIB}/tuwunel")) or sha256_file(at(f"{LIB}/tuwunel")) != RELAY_PINS[arch][2]:
        return False, "the running relay is not the pinned build", None
    if cmdline != [f"{LIB}/tuwunel".encode(), b"-c", f"{ETC}/relay.toml".encode()]:
        return False, "the running relay was not started with the installed configuration", None
    conf = at(f"{ETC}/relay.toml")
    committed = Manifest().data.get("committed", {}).get(f"{ETC}/relay.toml")
    if not conf.exists() or sha256_file(conf) != committed:
        return False, "relay.toml is not as committed", None
    if not loaded_this_generation(pid, f"{ETC}/relay.toml"):
        return False, "relay.toml changed after the relay started: not the generation it runs", None
    if re.search(r"^\s*database_migrations\s*=", conf.read_text(), re.M):
        return False, "relay.toml sets database_migrations: the database's name check may be off", None
    try:
        code, _ = backend("/_matrix/client/versions")
    except OSError:
        code = 0
    if code != 200:
        return False, f"the relay does not answer ({code})", None
    return True, "the pinned relay, as committed, answering", props["InvocationID"]


def process_started(pid: int) -> float | None:
    """When a process started (seconds since the epoch), from the kernel's own records."""
    try:
        stat = at(f"/proc/{pid}/stat").read_text()
        fields = stat[stat.rindex(")") + 2:].split()
        ticks = int(fields[19])  # starttime, field 22 of proc(5)
        boot = int(re.search(r"^btime (\d+)$", at("/proc/stat").read_text(), re.M).group(1))
    except (OSError, ValueError, IndexError, AttributeError):
        return None
    return boot + ticks / os.sysconf("SC_CLK_TCK")


def loaded_this_generation(pid: int, path: str) -> bool:
    """The process started after the file last changed: whatever it read from it, at start or
    on a reload, is the file's current content (which the callers check against the commit)."""
    started = process_started(pid)
    try:
        changed = os.stat(at(path)).st_ctime
    except OSError:
        return False
    return started is not None and changed < started


def front_live_identity(host: Host, name: str) -> tuple[bool, str]:
    """The running front is the pinned Caddy, started by its unit with the committed Caddyfile,
    serving exactly this name, with a certificate valid for it. Read from the live process and
    the live TLS answer, not only from files."""
    props = unit_props(host, "aip-relay-front.service")
    if props.get("ActiveState") != "active":
        return False, f"aip-relay-front.service is {props.get('ActiveState') or 'unreadable'}"
    try:
        pid = int(props.get("MainPID", "0"))
        exe = os.readlink(at(f"/proc/{pid}/exe"))
        cmdline = at(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[:-1]
    except (ValueError, OSError) as exc:
        return False, f"the front's process is unreadable ({exc.__class__.__name__})"
    arch = os.uname().machine
    if exe != str(at(f"{LIB}/caddy")) or sha256_file(at(f"{LIB}/caddy")) != CADDY_PINS[arch][2]:
        return False, "the running front is not the pinned build"
    want = [f"{LIB}/caddy", "run", "--config", f"{ETC}/Caddyfile", "--adapter", "caddyfile"]
    if cmdline != [w.encode() for w in want]:
        return False, "the running front was not started with the installed Caddyfile"
    front = at(f"{ETC}/Caddyfile")
    committed = Manifest().data.get("committed", {}).get(f"{ETC}/Caddyfile")
    if not front.exists() or sha256_file(front) != committed:
        return False, "the Caddyfile is not as committed"
    if not loaded_this_generation(pid, f"{ETC}/Caddyfile"):
        return False, "the Caddyfile changed after the front started: not the generation it serves"
    sites = re.findall(r"^(\S+):443 \{$", front.read_text(), re.M)
    if sites != [name]:
        return False, f"the front serves {sites or 'no site'}, not {name}"
    state, line = certificate(name)
    if state != "valid":
        return False, line
    return True, f"the pinned front, as committed, serving https://{name} ({line})"


def guard_live_identity(host: Host) -> tuple[bool, str]:
    """The running guard is the committed relay-guard.py, started by its unit as rendered, and
    started after the program last changed."""
    props = unit_props(host, "aip-relay-guard.service")
    if props.get("ActiveState") != "active":
        return False, f"aip-relay-guard.service is {props.get('ActiveState') or 'unreadable'}"
    try:
        pid = int(props.get("MainPID", "0"))
        cmdline = at(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[:-1]
    except (ValueError, OSError) as exc:
        return False, f"the guard's process is unreadable ({exc.__class__.__name__})"
    want = ["/usr/bin/python3", "-I", GUARD_SCRIPT, "--listen", f"127.0.0.1:{GUARD_PORT}", "--backend",
            f"127.0.0.1:{BACKEND_PORT}", "--state", GUARD, "--unit", "aip-relay.service",
            "--activation", ACTIVATION, "--cgroup", RELAY_CGROUP]
    if cmdline != [w.encode() for w in want]:
        return False, "the running guard was not started as its unit is written"
    committed = Manifest().data.get("committed", {}).get(GUARD_SCRIPT)
    if not at(GUARD_SCRIPT).exists() or sha256_file(at(GUARD_SCRIPT)) != committed:
        return False, "relay-guard.py is not as committed"
    if not loaded_this_generation(pid, GUARD_SCRIPT):
        return False, "relay-guard.py changed after the guard started"
    return True, "the committed guard, as its unit starts it"


def live_identity(host: Host) -> tuple[bool, list[str]]:
    """The relay's identity as running, for anything that depends on it (links, 017): the
    recorded name, the relay's server_name (enforced by its database at start, migrations on),
    and the front's served host agree, each read live. Any doubt is a 'no'."""
    try:
        name = access_state()["name"]
    except (Stop, KeyError) as exc:
        return False, [f"no recorded name ({exc})"]
    lines, ok = [], True
    found = installed_identity()
    if found["relay"] != name:
        ok = False
        lines.append(f"relay.toml names {found['relay']!r}, not {name!r}")
    relay_ok, why, _inv = relay_live_identity(host)
    ok &= relay_ok
    lines.append(("relay: " if relay_ok else "relay NOT proven: ") + why)
    front_ok, why = front_live_identity(host, name)
    ok &= front_ok
    lines.append(("front: " if front_ok else "front NOT proven: ") + why)
    guard_ok, why = guard_live_identity(host)
    ok &= guard_ok
    lines.append(("guard: " if guard_ok else "guard NOT proven: ") + why)
    return ok, lines


def unsettled_records(names: tuple = ("quarantine", "inflight")) -> tuple[set, list[str]]:
    """Every record of an exchange whose outcome is unknown (the quarantine and a standalone
    in-flight record), read under the guard's boundary. Returns the invocations they name, and
    the problems: a record that cannot be read, or is not one the guard writes for the relay
    unit's own group, is a problem (the guard has never written one without a group)."""
    invocations, problems = set(), []
    import stat as _stat
    for name in names:
        path = at(f"{GUARD}/{name}")
        if not os.path.lexists(path):  # as the guard itself judges presence
            continue
        try:
            if not _stat.S_ISREG(os.lstat(path).st_mode):
                problems.append(f"{name}: not a regular file")
                continue
            data = json.loads(path.read_text())
        except (OSError, ValueError):
            problems.append(f"{name}: unreadable")
            continue
        record = data.get("inflight") if name == "quarantine" and isinstance(data, dict) else data
        if not (isinstance(record, dict) and isinstance(record.get("invocation"), str)
                and re.fullmatch(r"[0-9a-f]{32}", record["invocation"])
                and record.get("cgroup") == RELAY_CGROUP):
            problems.append(f"{name}: not a record of the relay unit's own group")
            continue
        invocations.add(record["invocation"])
    return invocations, problems


class GuardBoundary:
    """The guard's own serialization boundary (relay-guard.py takes the same flock for each
    registration): while held, no registration reaches the relay."""

    def __enter__(self):
        self.fd = os.open(at(f"{GUARD}/boundary.lock"), os.O_RDWR | os.O_CREAT, 0o600)
        if os.geteuid() == 0:
            os.fchown(self.fd, pwd.getpwnam("aip-relay-guard").pw_uid, grp.getgrnam("aip-relay-guard").gr_gid)
        deadline = time.monotonic() + GUARD_WAIT
        while True:
            try:
                fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return self
            except BlockingIOError:
                if time.monotonic() > deadline:
                    os.close(self.fd)
                    raise Stop("a registration exchange is still in progress: try again shortly")
                time.sleep(0.2)

    def __exit__(self, *exc):
        os.close(self.fd)


GUARD_WAIT = 300  # above the guard's absolute exchange bound (250 s)
RELAY_PROOF_SECONDS = 30  # for the restarted relay to be proven


def cmd_registration_reopen(host: Host) -> None:
    """Reopen registration after a quarantine, or when the guard's state is missing: only when
    the relay invocation that may still be working is shown gone and a new one is shown to be
    the pinned relay as committed. Nothing is replayed: a settled request may already have made
    its account."""
    with Lock():
        if incomplete() or stopped():
            raise Stop("the relay is not running as installed: run install, rollback or start first")
        require_guard()
        state = guard_state()
        if state == "unreadable":
            raise Stop(f"{GUARD} is unreadable: registration stays closed")
        needed = [n for n in ("quarantine", "inflight") if os.path.lexists(at(f"{GUARD}/{n}"))]
        if not at(f"{GUARD}/initialized").is_file():
            needed.append("not initialized")
        if not needed:
            say(f"registration-reopen: nothing to reopen (the guard is {state}; activation is "
                "registration-activate's, never this command's)")
            return
        state = ", ".join(needed)
        with GuardBoundary():
            say(f"registration-reopen: the guard is {state}; restarting the relay to end any exchange")
            before = unit_props(host, "aip-relay.service")
            old, cgroup = before.get("InvocationID", ""), before.get("ControlGroup", "")
            if before.get("ActiveState") == "active" and not (old and cgroup):
                raise Stop("the running relay's invocation or control group is unknown: registration stays closed")
            if before.get("KillMode") != "control-group":
                raise Stop("the relay's unit does not stop its whole control group (KillMode): "
                           "registration stays closed")
            if cgroup and cgroup != RELAY_CGROUP:
                raise Stop(f"the relay runs in {cgroup}, not its unit's own group: registration stays closed")
            unsettled, problems = unsettled_records()
            if problems:
                raise Stop("the record of the unsettled exchange cannot be verified ("
                           + "; ".join(problems) + "): registration stays closed")
            cgroup = RELAY_CGROUP  # every invocation of the unit runs here: its emptiness covers the unsettled one
            known = ({old} | unsettled) - {"", None}
            host.systemctl("stop", "aip-relay.service", check=False)
            gone, why = relay_gone(host, cgroup or "?")
            if not gone:
                raise Stop(f"could not prove the relay stopped ({why}): registration stays closed")
            host.systemctl("start", "aip-relay.service", check=False)
            ok, why = False, "not started"
            for _ in range(RELAY_PROOF_SECONDS):
                first = unit_props(host, "aip-relay.service")
                ok, why, inv = relay_live_identity(host)
                then = unit_props(host, "aip-relay.service")
                if ok and inv in known:
                    ok, why = False, "the running invocation is not a new one"
                if ok and not (first.get("InvocationID") == inv == then.get("InvocationID")
                               and first.get("MainPID") == then.get("MainPID")):
                    ok, why = False, "the relay changed during the check"
                if ok:
                    break
                time.sleep(1)
            if not ok:
                raise Stop(f"the restarted relay is not proven ({why}): registration stays closed")
            for name in ("inflight", "quarantine"):
                if os.path.lexists(at(f"{GUARD}/{name}")):
                    os.unlink(at(f"{GUARD}/{name}"))
            if not at(f"{GUARD}/initialized").is_file():
                write_guard_file("initialized", b"1\n")
            sync_dir(at(GUARD))
        if activated():
            say("registration-reopen: done. The relay was restarted and the registration guard reopened. Run status "
                "to check whether registration is enabled. Check accounts for any made before the stop")
        else:
            say("registration-reopen: recovered; the relay was restarted, and registration stays "
                "fenced: protected registration is not activated. Check accounts for any made before the stop")


def teardown(host: Host, confirm=input) -> bool:
    """Remove what the manifest lists, nothing else. The lock is taken first, and the inventory
    and the name are read under it. On any failure, keep a manifest of what is left, say so,
    and return False."""
    with Lock():
        if not at(MANIFEST).exists():
            raise Stop("nothing to tear down: no manifest")
        manifest = Manifest()
        a = read_json(ACCESS, {"name": "?"})
        typed = confirm(f"This deletes the relay at {a['name']} and all its data. Type its name: ")
        if typed.strip() != a["name"]:
            raise Stop("not torn down: the name typed did not match")
        return _teardown_locked(host, manifest)


def unlisted(manifest: Manifest) -> list[str]:
    """What is in this command's folders and is not recorded as its own. Never removed: a name
    that looks like one of ours is no proof."""
    known = {*manifest.data["paths"], *STATE_FILES}
    pending = waiting_record() or {}
    known.add(pending.get("rollback_file"))
    return [f"{folder}/{item.name}" for folder in (STATE, LIB, ETC) if at(folder).is_dir()
            for item in sorted(at(folder).iterdir()) if f"{folder}/{item.name}" not in known]


def _teardown_locked(host: Host, manifest: Manifest) -> bool:
    removed, failed = [], []
    pending = waiting_record()  # stops here, before anything is, if it is damaged
    stop_services(host)  # raises before anything is destroyed: manifest and firewall untouched
    stop_stray_consoles(host)
    if pending and not fence_rollback(host, pending["unit"]):
        raise Stop("a firewall rollback from an interrupted install could not be fenced: nothing "
                   f"was removed; its records are kept ({STATE}/firewall-pending)")
    for unit in manifest.data["units"]:
        host.systemctl("disable", unit, check=False)
    if owns_firewall(host, manifest):
        host.systemctl("stop", "aip-relay-firewall.service", check=False)
        host.run(["nft", "delete", "table", "inet", NFT_TABLE], check=False)
        try:
            gone = live_fingerprint(host) is None
        except Stop:
            gone = False
        (removed if gone else failed).append(f"nftables table inet {NFT_TABLE}"
                                             + ("" if gone else " (not shown absent)"))
    else:
        for problem in foreign_table(host, manifest):
            say(f"teardown: left as it is: {problem}")
    host.systemctl("stop", "systemd-journald@aip-relay.service", check=False)
    journal = at("/var/log/journal")
    for d in sorted(journal.glob("*.aip-relay")) if journal.exists() else []:
        try:
            shutil.rmtree(d)
            removed.append(str(d))
        except OSError:
            failed.append(str(d))
    left = []
    kept = []
    for path in sorted(manifest.data["paths"], key=len, reverse=True):
        if path == STATE:
            continue  # last, below: its own records are still in it
        p = at(path)
        try:
            if p.is_dir() and not p.is_symlink():
                if path in WHOLE_DIRS:
                    shutil.rmtree(p)  # written by the services themselves: all of it is the relay's
                else:
                    # Its own listed files are gone already (deepest first); anything else in here
                    # was put there by someone else and stays, with the folder.
                    inside = sorted(x.name for x in p.iterdir())
                    if inside:
                        if any(f"{path}/{n}" in left for n in inside):
                            left.append(path)  # one of its own entries failed: retried with it
                            continue
                        kept.append(f"{path} (holds what is not recorded as this command's: {', '.join(inside)})")
                        continue
                    p.rmdir()
            elif p.exists() or p.is_symlink():
                p.unlink()
            else:
                continue
            removed.append(path)
        except OSError:
            failed.append(path)
            left.append(path)
    host.systemctl("daemon-reload", check=False)
    left_users = []
    for user in manifest.data["users"]:
        if host.run(["userdel", user], check=False).returncode == 0:
            removed.append(f"user {user}")
        else:
            failed.append(f"user {user}")
            left_users.append(user)
    for pkg in manifest.data["packages"]:
        if host.run(["apt-get", "remove", "-y", pkg], check=False).returncode == 0:
            removed.append(f"package {pkg} (installed by install)")
        else:
            failed.append(f"package {pkg}")
    for r in removed:
        say(f"teardown: removed {r}")
    for k in kept:
        say(f"teardown: kept {k}")
    if failed:
        manifest.data.update(paths=[*left, STATE], users=left_users)
        at(STATE).mkdir(parents=True, exist_ok=True)
        manifest.save()
        for f in failed:
            say(f"teardown: NOT removed: {f}")
        say(f"teardown: partial; what is left is listed in {MANIFEST}: run teardown again")
        return False
    if pending and pending.get("rollback_file") and Path(pending["rollback_file"]).parent == Path(STATE):
        at(pending["rollback_file"]).unlink(missing_ok=True)  # named by this command's own record
    for path in STATE_FILES:
        at(path).unlink(missing_ok=True)
    try:
        if at(STATE).exists():
            at(STATE).rmdir()
            removed.append(STATE)
    except OSError:
        say(f"teardown: kept {STATE} (holds what is not recorded as this command's: "
            + ", ".join(sorted(x.name for x in at(STATE).iterdir())) + ")")
    say(f"teardown: {LOCK} stays (an empty lock file in /run, gone at the next reboot)")
    say("teardown: not removed here, and yours to remove at the provider: the server, its disks, "
        "snapshots and backups, its reserved address, the DNS record, and the provider's own logs. "
        "Copies on people's own computers stay theirs.")
    return True


# ---------------------------------------------------------------- main

def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="own-relay.py", description=__doc__.splitlines()[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    i = sub.add_parser("install")
    i.add_argument("name")
    i.add_argument("--ssh-from", nargs="+", required=True)
    i.add_argument("--allow-from", nargs="+", default=[])
    sub.add_parser("open")
    r = sub.add_parser("restrict")
    r.add_argument("--allow-from", nargs="+", required=True)
    v = sub.add_parser("invite")
    v.add_argument("--days", type=int)
    v.add_argument("--batch", type=int, metavar="N")
    sub.add_parser("invites")
    u = sub.add_parser("uninvite", allow_abbrev=False)  # --all in full, or nothing
    which = u.add_mutually_exclusive_group(required=True)
    which.add_argument("handle", nargs="?")
    which.add_argument("--all", action="store_true")
    sub.add_parser("accounts")
    d = sub.add_parser("disable")
    d.add_argument("account")
    for name in ("stop", "start", "rollback", "status", "teardown", "registration-reopen", "registration-activate"):
        sub.add_parser(name)
    c = sub.add_parser("confirm-firewall")
    c.add_argument("nonce")
    args = p.parse_args(argv)
    host = Host()
    try:
        if not host.is_root():
            raise Stop("run it as root (sudo)")
        if args.cmd == "install":
            install(host, args)
        elif args.cmd == "open":
            cmd_open(host)
        elif args.cmd == "restrict":
            cmd_restrict(host, args.allow_from)
        elif args.cmd == "invite":
            if args.batch is None:
                cmd_invite(host, 7 if args.days is None else args.days)
            else:
                cmd_invite_batch(host, args.batch, 30 if args.days is None else args.days)
        elif args.cmd == "invites":
            cmd_invites(host)
        elif args.cmd == "uninvite":
            if args.all:
                return 0 if cmd_uninvite_all(host) else 1
            cmd_uninvite(host, args.handle)
        elif args.cmd == "accounts":
            cmd_accounts(host)
        elif args.cmd == "disable":
            cmd_disable(host, args.account)
        elif args.cmd == "stop":
            cmd_stop(host)
        elif args.cmd == "start":
            cmd_start(host)
        elif args.cmd == "rollback":
            cmd_rollback(host)
        elif args.cmd == "status":
            return 0 if status(host) else 1
        elif args.cmd == "teardown":
            return 0 if teardown(host) else 1
        elif args.cmd == "registration-reopen":
            cmd_registration_reopen(host)
        elif args.cmd == "registration-activate":
            cmd_registration_activate(host)
        elif args.cmd == "confirm-firewall":
            confirm_firewall(args.nonce)
    except Stop as exc:
        say(f"stopped: {exc}")
        return 1
    except KeyboardInterrupt:
        say("interrupted, with an unfinished change: nothing is started until install or rollback; see status" if incomplete()
            else "interrupted: no unfinished change is left; check status")
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
