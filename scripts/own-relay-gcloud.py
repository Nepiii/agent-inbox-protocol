#!/usr/bin/env python3
"""A restricted, disposable relay for a test, on a small server in a Google Cloud project that holds nothing
else. NOT general hosting, and not a supported way to run a relay: that is scripts/own-relay.py, on a server
of your own. You run this in your own Cloud Shell, one word at a time, always with the project's ID, the zone
and the relay's name:

  look     reads only
  create   makes the server, after you typed: create
  setup    installs the relay of one release on it, open to one internet address only, and checks it; asks
           before each of its four parts. Needs the release's tag, its full commit, and the SHA-256 of its
           scripts/own-relay.py and scripts/relay-guard.py, from a source you trust
  door     signs in to the server
  remove   takes away exactly what create made, by its numeric ID, after you typed: remove. The address goes
           last, when the lifetime of the DNS entry that named it is over

Everything is read before the first change; what can't be read, or isn't its own, stops it. Nothing is tried
twice. What it began and what was confirmed is kept in the file "progress" before and after each change.
setup and door each make a key for that visit only, keep it in a folder in memory, and take it off the server
afterwards. A visit that did not end in order is the last one: then only remove is left. It prints no key,
and never an address you typed. After a stop, CODE names the place in this file without any detail."""

import collections
import contextlib
import datetime
import fcntl
import ipaddress
import json
import os
import re
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import urllib.error
import urllib.request
from pathlib import Path

PROJECT = ZONE = REGION = NAME = ""  # given with every word
IAP_RANGE, IAP, BACKUP = "35.235.240.0/20", "iap.googleapis.com", "backupdr.googleapis.com"  # Google's sign-in tunnel
KINDS = (
    "instances",
    "disks",
    "snapshots",
    "machine-images",
    "images",
    "instance-templates",
    "resource-policies",
    "addresses",
    "forwarding-rules",
    "routers",
    "firewall-rules",
    "networks subnets",
    "networks",
)
OURS = {
    "networks": ("relay-net",),
    "networks subnets": ("relay-sub",),
    "firewall-rules": ("relay-ssh", "relay-https"),
    "addresses": ("relay-ip",),
    "instances": ("relay-test",),
    "disks": ("relay-test",),
}
PUBLIC = re.compile(r"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI[A-Za-z0-9+/]{43}")
HERE = Path.home() / "own-relay-gcloud"  # what was begun and confirmed, and how each step ended: no key, no secret
MEMORY = Path("/dev/shm")  # a visit's key is written here only
SUBNET, BASE = "10.80.0.0/24", {"block-project-ssh-keys": "true", "enable-guest-attributes": "TRUE"}
VM, USER, FOLDER = "relay-test", "operator", "/home/operator/relay"
SOURCE = "https://github.com/Nepiii/agent-inbox-protocol.git"
FILES = ("scripts/own-relay.py", "scripts/relay-guard.py")
CLEAN = "own-relay: uninvite --all: CLEAN. No unused, unexpired invitation is left, and registration is off."


class Stop(Exception):
    """Why it stopped, for the screen, and where in this file, for a report that shows nothing else."""

    def __init__(self, why):
        super().__init__(why)
        frame = sys._getframe(1)
        self.line = str((frame.f_back if frame.f_code.co_name == "need" else frame).f_lineno)


WORDS = ("look", "create", "setup", "door", "remove")


def stopped(why):
    """The reason is for the screen. The code is one of WORDS and a line of this file: never anything read or typed."""
    if isinstance(why, (Stop, KeyboardInterrupt, EOFError)):
        text, line = str(why) or "interrupted", getattr(why, "line", "interrupted")
    else:  # never a raw error: it could show more than it should
        own = [f.f_lineno for f, _ in traceback.walk_tb(why.__traceback__) if f.f_code.co_filename == HERE_CODE]
        text, line = "an unexpected error, " + type(why).__name__, own[-1] if own else "unexpected"
    print(f"STOPPED: {text}\nCODE: {WORDS[WORDS.index(sys.argv[1])]}-{line}")


HERE_CODE = stopped.__code__.co_filename


def place(kind):
    if kind in ("instances", "disks"):
        return ["--zone=" + ZONE]
    return ["--region=" + REGION] if kind in ("addresses", "networks subnets") else []


def gcloud(*args, project=True):
    try:
        done = subprocess.run(
            ["gcloud", *args, *([f"--project={PROJECT}"] if project else []), "--quiet"],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=600,
        )
    except subprocess.TimeoutExpired:
        raise Stop(f"Google did not answer in time: {' '.join(args[:4])}") from None
    if done.returncode:
        raise Stop(f"Google refused or could not answer: {' '.join(args[:4])}")
    return done.stdout


def read(*args, project=True):
    try:
        return json.loads(gcloud(*args, "--format=json", project=project))
    except ValueError:
        raise Stop(f"an answer could not be read: {' '.join(args[:4])}") from None


def need(ok, what):
    if not ok:
        raise Stop(what)


def last(url):
    return str(url or "").rsplit("/", 1)[-1]


def inventory():
    found = {}
    for kind in KINDS:
        items = read("compute", *kind.split(), "list", *(["--no-standard-images"] if kind == "images" else []))
        need(
            isinstance(items, list)
            and all(isinstance(i, dict) and i.get("name") and str(i.get("id", "")).isdigit() for i in items),
            f"a list could not be read: {kind}",
        )
        for i in items:
            found[(kind, i["name"], last(i.get("zone") or i.get("region")))] = i
    return found


def show(found):
    return ", ".join(f"{k} {n}" for k, n, _ in sorted(found)) or "nothing"


def project_facts():
    """What of the project itself would change who gets in or what runs."""
    p = read("projects", "describe", PROJECT, project=False)
    need(p.get("projectId") == PROJECT and p.get("lifecycleState") == "ACTIVE", "this is not the expected project")
    host = gcloud("compute", "shared-vpc", "get-host-project", PROJECT, "--format=json", project=False).strip()
    need(host in ("", "{}", "null", "[]"), "the project uses a shared network")
    info = read("compute", "project-info", "describe")
    need(isinstance(info.get("commonInstanceMetadata"), dict), "the project's metadata could not be read")
    meta = {m["key"]: m.get("value", "") for m in info["commonInstanceMetadata"].get("items", [])}
    login = read("resource-manager", "org-policies", "describe", "compute.requireOsLogin", "--effective")
    rule = login.get("booleanPolicy") if isinstance(login, dict) else None
    need(
        isinstance(rule, dict)
        and login.get("constraint") == "constraints/compute.requireOsLogin"
        and set(rule) <= {"enforced"}
        and isinstance(rule.get("enforced", False), bool),
        "the OS Login rule could not be read",
    )
    services = {
        last(s.get("name")) if not s.get("config") else s["config"]["name"]
        for s in read("services", "list", "--enabled")
    }
    need("compute.googleapis.com" in services, "the list of services could not be read")
    return meta, rule.get("enforced", False), services


def trouble(meta, login, services):
    out = [
        f"the project sets {k} for every server"
        for k in sorted(meta)
        if k.startswith(("startup-script", "shutdown-script", "user-data"))
    ]
    if login or str(meta.get("enable-oslogin", "")).lower() == "true":
        out.append("OS Login is on: the sign-in would differ")
    if BACKUP in services:
        out.append("Google's Backup service is on: a backup plan could apply")
    return out


def look():
    facts = project_facts()
    found = inventory()
    rights = read("projects", "get-ancestors-iam-policy", PROJECT, project=False)
    need(
        isinstance(rights, list) and rights and all(isinstance(r.get("policy"), dict) for r in rights),
        "who has rights could not be read",
    )
    count = collections.Counter(
        (r.get("type", "?"), b.get("role", "?"), m.split(":")[0])
        for r in rights
        for b in r["policy"].get("bindings", [])
        for m in b.get("members", [])
    )
    need(count, "who has rights could not be read")
    entry()
    need(
        MEMORY.is_dir() and shutil.which("ssh") and shutil.which("ssh-keygen"),
        "this is not the Cloud Shell this was written for",
    )
    print("In the project now:", show(found))
    print(
        "Against creation:",
        "; ".join(trouble(*facts)) or "nothing",
        "| project-wide SSH keys:",
        "yes" if facts[0].get("ssh-keys") or facts[0].get("sshKeys") else "no",
    )
    print(
        "Rights, by level, role and kind of member, with how many"
        " (this does not show WHO: look at that yourself, in private):"
    )
    for (level, role, kind), n in sorted(count.items()):
        print(f"  {level}  {role}  {kind}: {n}")
    print("LOOKED. Nothing was changed.")


def describe(kind, name):
    return read("compute", *kind.split(), "describe", name, *place(kind))


# ---- what was begun and what was confirmed


def private_folder():
    HERE.mkdir(mode=0o700, exist_ok=True)
    s = HERE.lstat()
    need(not HERE.is_symlink() and s.st_uid == os.getuid() and not s.st_mode & 0o077, f"others can read {HERE}")


def save(p):
    """Whole or not at all, and on the disk before the next step."""
    fd = os.open(HERE / "progress.new", os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(p, f)
        f.flush()
        os.fsync(fd)
    os.replace(HERE / "progress.new", HERE / "progress")
    folder = os.open(HERE, os.O_RDONLY)
    os.fsync(folder)
    os.close(folder)


def load():
    try:
        p = json.loads((HERE / "progress").read_text())
        ok = (
            p["project"] == PROJECT
            and (p["zone"], p["name"]) == (ZONE, NAME)
            and p["visit"] in ("none", "underway")
            and re.fullmatch(r"[0-9a-f]{16}", p["run"])
            and isinstance(p["shown"], bool)
            and (p["ttl"] is None or type(p["ttl"]) is int and p["ttl"] >= 0)
            and (p["gone"] is None or stamp(p["gone"]))
            and p["step"] in ("creating", "created", "setup", "stopped", "ready", "removing", "removed")
            and p["iap"] in ("was on", "was off", "begun", "switched on")
            and all(
                i["name"] in OURS[i["kind"]] and (i["id"] is None or i["id"].isdigit()) and stamp(i["begun"])
                for i in p["items"]
            )
            and len({(i["kind"], i["name"]) for i in p["items"]}) == len(p["items"])
            and isinstance(p["files"], list)
        )
    except FileNotFoundError:
        raise Stop("nothing was begun here: there is no progress file") from None
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        ok = False
    need(
        ok, "the progress file can't be read, or is of another project, zone or name. You have to look at it yourself"
    )
    return p


def stamp(text):
    return datetime.datetime.fromisoformat(str(text).replace("Z", "+00:00"))


def now():
    return datetime.datetime.now(datetime.timezone.utc)


def google_files():
    """Names only: sign-in files that Google's tool may leave here."""
    config = Path(os.environ.get("CLOUDSDK_CONFIG") or Path.home() / ".config/gcloud")
    return sorted(
        str(f)
        for pattern in ("credentials*", "access_tokens*", "legacy_credentials/*", "application_default*")
        for f in config.glob(pattern)
    ) + sorted(str(f) for f in (Path.home() / ".ssh").glob("google_compute*"))


def receipt(p):
    return (
        PROJECT
        + "; "
        + "; ".join(f"{i['kind']} {i['name']} {i['id'] or 'NOT CONFIRMED'}" for i in p["items"])
        + f"; sign-in tunnel service {p['iap']}"
    )


def nothing_pending():
    need(
        read("compute", "operations", "list", "--filter=status!=DONE") == [],
        "Google is still working on something. Wait five minutes, then use the same word again",
    )


def mark(p):
    return "own-relay-gcloud run " + p["run"]


def create():
    need(not (HERE / "progress").exists() or load()["step"] == "removed", "this was begun before. Use  remove  first")
    facts = project_facts()
    found = inventory()
    need(not found, "the project is not empty: " + show(found))
    need(not trouble(*facts), "; ".join(trouble(*facts)))
    nothing_pending()
    need(entry() == [], f"there is a DNS entry {NAME} already: take it away first")
    private_folder()
    print(
        f"This makes, in {PROJECT}, {ZONE}:"
        " one small server with one disk, one address, one network, two firewall rules"
        + ("." if IAP in facts[2] else ", and switches on Google's sign-in tunnel service.")
        + "\nIt costs money from now on: roughly 17 to 20 US dollars for 30 days when this was written, before tax."
        "\nGoogle deletes the server after 30 days. The address costs on until you use  remove ."
    )
    need(input("Type  create  to go on: ").strip() == "create", "you did not type create. Nothing was made")
    p = {
        "project": PROJECT,
        "zone": ZONE,
        "name": NAME,
        "step": "creating",
        "visit": "none",
        "iap": "was on" if IAP in facts[2] else "was off",
        "items": [],
        "files": google_files(),
        "run": secrets.token_hex(8),  # stands in every description, so that what this run made can be told apart
        "address": None,
        "shown": False,  # whether create ever showed the address
        "ttl": None,  # the longest lifetime seen of a DNS entry with this address, in seconds
        "gone": None,  # when that entry was first seen to be gone
        "end": None,
    }
    save(p)

    def begin(kind, name):
        p["items"].append({"kind": kind, "name": name, "id": None, "begun": now().isoformat()})
        save(p)

    def confirm(kind, name):
        got = describe(kind, name)
        need(str(got.get("id", "")).isdigit() and got.get("name") == name, f"no ID could be read for {name}")
        need(kind == "disks" or got.get("description") == mark(p), f"it does not carry this run's mark: {name}")
        next(i for i in p["items"] if (i["kind"], i["name"]) == (kind, name))["id"] = str(got["id"])
        save(p)
        return got

    def make(kind, name, *args):
        begin(kind, name)
        gcloud("compute", *kind.split(), "create", name, *place(kind), "--description=" + mark(p), *args)
        return confirm(kind, name)

    try:
        if p["iap"] == "was off":
            p["iap"] = "begun"
            save(p)
            gcloud("services", "enable", IAP)
            for _ in range(12):
                if IAP in project_facts()[2]:
                    break
                time.sleep(5)
            else:
                raise Stop("the sign-in tunnel service is not shown as on")
            p["iap"] = "switched on"
            save(p)
        make("networks", "relay-net", "--subnet-mode=custom")
        sub = make("networks subnets", "relay-sub", "--network=relay-net", "--range=" + SUBNET)
        need(
            sub.get("ipCidrRange") == SUBNET
            and last(sub.get("network")) == "relay-net"
            and last(sub.get("region")) == REGION
            and not sub.get("secondaryIpRanges"),
            "read back, not as set: relay-sub",
        )
        want = {"relay-ssh": ("22", {IAP_RANGE}), "relay-https": ("443", {"0.0.0.0/0"})}
        for rule, (port, sources) in want.items():
            make(
                "firewall-rules",
                rule,
                "--network=relay-net",
                "--direction=INGRESS",
                f"--allow=tcp:{port}",
                "--source-ranges=" + ",".join(sorted(sources)),
                "--target-tags=relay",
            )
        got = make("addresses", "relay-ip")
        address = got.get("address")
        need(
            is_public(address) and got.get("addressType") == "EXTERNAL" and last(got.get("region")) == REGION,
            "read back, not as set: relay-ip",
        )
        end = now().replace(microsecond=0) + datetime.timedelta(days=30)
        p.update(address=address, end=end.isoformat())
        save(p)
        begin("disks", VM)
        make(
            "instances",
            VM,
            "--machine-type=e2-small",
            "--image-family=debian-12",
            "--image-project=debian-cloud",
            "--boot-disk-size=10GB",
            "--boot-disk-auto-delete",
            "--subnet=relay-sub",
            "--address=relay-ip",
            "--tags=relay",
            "--no-service-account",
            "--no-scopes",
            "--metadata=" + ",".join(f"{k}={v}" for k, v in BASE.items()),
            f"--termination-time={end:%Y-%m-%dT%H:%M:%SZ}",
            "--instance-termination-action=DELETE",
        )
        disk = confirm("disks", VM)
        check(describe("instances", VM), disk, address, end)
        for rule, (port, sources) in want.items():
            f = describe("firewall-rules", rule)
            need(
                last(f.get("network")) == "relay-net"
                and f.get("direction") == "INGRESS"
                and f.get("disabled") is False
                and not f.get("denied")
                and set(f.get("sourceRanges", [])) == sources
                and f.get("allowed") == [{"IPProtocol": "tcp", "ports": [port]}]
                and f.get("targetTags") == ["relay"]
                and not f.get("sourceTags"),
                f"read back, not as set: {rule}",
            )
        net = describe("networks", "relay-net")
        need(
            net.get("autoCreateSubnetworks") is False
            and not net.get("peerings")
            and [last(s) for s in net.get("subnetworks", [])] == ["relay-sub"],
            "read back, not as set: relay-net",
        )
        after = inventory()
        proven(p, after)
        need(len(after) == len(p["items"]), "something that was made is not there: " + show(after))
        need(not trouble(*project_facts()), "the project's settings changed meanwhile")
    except (Stop, KeyboardInterrupt) as why:
        stopped(why)
        print(f"Something may have been made. Do not use  create  again. Use  remove\nRECEIPT {receipt(p)}")
        raise SystemExit(1)
    p.update(step="created", shown=True)
    save(p)
    print(
        f"DONE. Google deletes the server at {end:%Y-%m-%d %H:%M} UTC."
        f" That does not free the address or the DNS entry.\nRECEIPT {receipt(p)}\nADDRESS {address}"
    )


def is_public(ip):
    try:
        a = ipaddress.IPv4Address(ip)
        return isinstance(ip, str) and str(a) == ip and a.is_global and not a.is_multicast
    except ValueError:
        return False


def metadata(vm):
    return {m["key"]: m.get("value") for m in vm.get("metadata", {}).get("items", [])}


def check(vm, disk, address, end):
    s, nic = vm.get("scheduling", {}), vm.get("networkInterfaces", [])
    try:
        when = stamp(s.get("terminationTime"))
        inside = ipaddress.ip_address(nic[0]["networkIP"]) in ipaddress.ip_network(SUBNET)
    except (ValueError, KeyError, IndexError):
        when, inside = None, False
    facts = {
        "deadline": when == end,
        "deletion at the deadline": s.get("instanceTerminationAction") == "DELETE",
        "one disk that goes with the server": len(vm.get("disks", [])) == 1
        and vm["disks"][0].get("autoDelete") is True
        and vm["disks"][0].get("boot") is True
        and last(vm["disks"][0].get("source")) == VM,
        "the disk": str(disk.get("sizeGb")) == "10"
        and not disk.get("resourcePolicies")
        and [last(u) for u in disk.get("users", [])] == [VM],
        "address": is_public(address)
        and len(nic) == 1
        and [c.get("natIP") for c in nic[0].get("accessConfigs", [])] == [address]
        and not nic[0].get("ipv6AccessConfigs"),
        "network": inside
        and last(nic[0].get("network")) == "relay-net"
        and last(nic[0].get("subnetwork")) == "relay-sub",
        "no service account": not vm.get("serviceAccounts"),
        "no schedule or backup": not vm.get("resourcePolicies"),
        "tag": vm.get("tags", {}).get("items") == ["relay"],
        "metadata": metadata(vm) == BASE,
    }
    need(all(facts.values()), "read back, not as set: " + ", ".join(k for k, ok in facts.items() if not ok))


# ---- the DNS entry, asked at the domain's own name servers


def web(name, kind):
    try:
        with urllib.request.urlopen(f"https://dns.google/resolve?name={name}&type={kind}", timeout=20) as r:
            return [a["data"].rstrip(".") for a in json.load(r)["Answer"] if a["type"] == {"NS": 2, "A": 1}[kind]]
    except (OSError, ValueError, KeyError, TypeError):
        raise Stop("the domain's name servers could not be found") from None


def ask(server):
    """One question over UDP. The answer has to be that server's own, whole, and to this question."""
    query = (
        secrets.token_bytes(2)
        + b"\0\0\0\1\0\0\0\0\0\0"
        + b"".join(bytes([len(x)]) + x.encode() for x in NAME.split("."))
        + b"\0\0\1\0\1"
    )
    for _ in range(3):
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.settimeout(5)
                s.connect((server, 53))
                s.send(query)
                a = s.recv(4096)
            flags, _, n = struct.unpack("!HHH", a[2:8])
            if (
                a[:2] != query[:2]
                or a[12 : len(query)] != query[12:]
                or not flags & 0x8400 == 0x8400
                or flags & 0x200
                or flags & 15 not in (0, 3)
            ):
                continue
            at, out = len(query), []
            for _ in range(n):
                while a[at] and a[at] < 192:
                    at += a[at] + 1
                at += 2 if a[at] >= 192 else 1
                kind, _, ttl, size = struct.unpack("!HHIH", a[at : at + 10])
                out.append((socket.inet_ntoa(a[at + 10 : at + 10 + size]) if kind == 1 else "another kind", ttl))
                at += 10 + size
            return out
        except (OSError, IndexError, struct.error):
            continue
    raise Stop("a name server of the domain gave no usable answer about the DNS entry")


def entry():
    servers = web(NAME.split(".", 1)[1], "NS")
    need(len(servers) >= 2, "the domain's name servers could not be found")
    answers = [ask(web(n, "A")[0]) for n in servers]
    need(
        all(sorted(a) == sorted(answers[0]) for a in answers),
        "the domain's name servers don't agree yet. Wait five minutes, then use the same word again",
    )
    return answers[0]


def name_now(p):
    """The DNS entry now: none, or one with this run's address. Its lifetime, and when it was gone, are kept."""
    there = entry()
    need(
        there == [] or [a for a, _ in there] == [p["address"]],
        f"the DNS entry {NAME} leads to something else. Delete nothing there. You have to look at it yourself",
    )
    if there:
        p.update(ttl=max(p["ttl"] or 0, there[0][1]), gone=None)
    elif p["ttl"] is not None and not p["gone"]:
        p["gone"] = now().isoformat()
    save(p)
    return there


# ---- a visit to the server


class Visit:
    folder = None


def the_server(p, extra=None):
    """The very server that create made, by its number, as it was made."""
    ids = {(i["kind"], i["name"]): i["id"] for i in p["items"]}
    vm, disk = describe("instances", VM), describe("disks", VM)
    need(
        ids.get(("instances", VM))
        and vm.get("id") == ids[("instances", VM)]
        and disk.get("id") == ids[("disks", VM)],
        "this is not the server that was made",
    )
    need(vm.get("status") == "RUNNING", "the server is not running")
    meta = metadata(vm)
    left = meta.pop("ssh-keys", None)
    need(
        left == extra,
        "the server's keys are not as set",
    )
    vm["metadata"] = {"items": [{"key": k, "value": v} for k, v in meta.items()]}
    check(vm, disk, p["address"], stamp(p["end"]))


@contextlib.contextmanager
def visit(p):
    """One key, one visit. It counts as underway, for good, unless it ends in order: the body went through, the
    server refuses the key, and its files here are gone."""
    need(p["visit"] == "none", "an earlier visit did not end in order. Only  remove  is left")
    the_server(p)
    p["visit"] = "underway"
    save(p)
    Visit.folder = Path(tempfile.mkdtemp(prefix="aip-", dir=MEMORY))
    registered = False
    try:
        made = subprocess.run(
            ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", USER, "-f", str(Visit.folder / "key")],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=60,
        )
        line = " ".join((Visit.folder / "key.pub").read_text().split()[:2]) if made.returncode == 0 else ""
        need(PUBLIC.fullmatch(line), "a key could not be made")
        host_key()
        registered = True
        gcloud(
            "compute",
            "instances",
            "add-metadata",
            VM,
            *place("instances"),
            f"--metadata=ssh-keys={USER}:{line} {USER}",
        )
        the_server(p, f"{USER}:{line} {USER}")
        yield
    finally:
        why, before = None, sys.exc_info()[1]
        try:
            if registered:
                forget_key()
        except (Stop, KeyboardInterrupt) as stopped:
            why = stopped or "interrupted"
        finally:
            shutil.rmtree(Visit.folder, ignore_errors=True)
        gone = not why and not Visit.folder.exists()
        if gone and not before:
            p["visit"] = "none"
        else:
            p["step"] = "stopped"
        save(p)  # first: a closed window can't be printed to
        print(
            "This visit's key: "
            + ("the server refuses it now, and its files here are deleted." if gone else "NOT shown to be gone.")
        )
        if not gone and not before:
            raise Stop(f"this visit's key is not shown to be gone: {why or 'its files could not be deleted'}")


def forget_key():
    gcloud("compute", "instances", "remove-metadata", VM, *place("instances"), "--keys=ssh-keys")
    need(metadata(describe("instances", VM)) == BASE, "the key's entry is still there")
    for _ in range(12):
        done = on("true", "the key no longer opens the server", limit=60, must=False)
        if done.returncode == 255 and "Permission denied" in done.stderr:
            return
        time.sleep(5)
    raise Stop("not shown that the server refuses it")


def ssh(*command, tty=False):
    tunnel = f"gcloud compute start-iap-tunnel {VM} 22 --listen-on-stdin --project={PROJECT}"
    tunnel += f" --zone={ZONE} --verbosity=error"
    return [
        "ssh",
        "-F",
        "none",
        *(["-tt"] if tty else []),
        "-i",
        str(Visit.folder / "key"),
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "PreferredAuthentications=publickey",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        f"UserKnownHostsFile={Visit.folder / 'known_hosts'}",
        "-o",
        "GlobalKnownHostsFile=/dev/null",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        f"HostKeyAlias={VM}",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "ConnectTimeout=20",
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "LogLevel=ERROR",
        "-o",
        "ProxyCommand=" + tunnel,
        f"{USER}@{VM}",
        *command,
    ]


def log(what, code, began):
    """How a step ended. Never what it said."""
    fd = os.open(HERE / "log", os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(f"{now():%H:%M:%S} {what}: exit {code}, {time.monotonic() - began:.0f} s\n")


def reason(text):
    """The relay program's own last word on why it stopped, without addresses and long codes."""
    said = [x for x in text.replace("\r", "").splitlines() if x.startswith("own-relay: stopped: ")]
    return (
        ": " + re.sub(r"\d+\.\d+\.\d+\.\d+(/\d+)?|[A-Za-z0-9_~+=-]{16,}", "(left out)", said[-1][20:])[:200]
        if said
        else ""
    )


def on(command, what, feed="", limit=300, must=True):
    """One command on the server. Its output is only looked at: not shown, not kept."""
    began = time.monotonic()
    try:
        done = subprocess.run(
            ssh(command), input=feed, capture_output=True, text=True, errors="replace", timeout=limit
        )
    except subprocess.TimeoutExpired:
        log(what, "none, no answer in time", began)
        raise Stop(f"{what}: no answer in time") from None
    log(what, done.returncode, began)
    need(done.returncode == 0 or not must, what + reason(done.stdout + "\n" + done.stderr))
    return done.stdout if must else done


def talk(command, what, react, limit=900, tty=False):
    """A command that needs an answer while it runs. Ends in time, and leaves nothing open."""
    began, seen = time.monotonic(), b""
    run = subprocess.Popen(
        ssh(command, tty=tty), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    )
    timer = threading.Timer(limit, run.kill)
    timer.start()
    try:
        while piece := os.read(run.stdout.fileno(), 4096):
            seen += piece
            need(len(seen) < 1 << 20, f"{what}: it says too much")
            if answer := react(seen):
                run.stdin.write(answer)
                run.stdin.flush()
        code = run.wait(timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        code = "none"
    finally:
        timer.cancel()
        if run.poll() is None:
            run.kill()
            run.wait()
        for stream in (run.stdin, run.stdout):
            with contextlib.suppress(OSError):
                stream.close()
        log(what, run.returncode, began)
    text = seen.decode(errors="replace").replace("\r", "")
    need(code == 0, what + reason(text))
    return text


def relay(args):
    return f"cd {FOLDER} && sudo --preserve-env=SSH_CONNECTION python3 -I scripts/own-relay.py {args}"


def host_key():
    """The server's own key as Google's signed-in interface gives it, never as the network does."""
    for _ in range(18):
        try:
            got = [
                g
                for g in read(
                    "compute", "instances", "get-guest-attributes", VM, "--query-path=hostkeys/", *place("instances")
                )
                if g.get("key") == "ssh-ed25519"
            ]
        except Stop:
            got = []  # not there until the server has started
        if got:
            need(
                len(got) == 1 and PUBLIC.fullmatch("ssh-ed25519 " + str(got[0].get("value"))),
                "the server's identity could not be read",
            )
            (Visit.folder / "known_hosts").write_text(f"{VM} ssh-ed25519 {got[0]['value']}\n")
            return
        time.sleep(10)
    raise Stop("Google does not show the server's identity")


def signed_in(what, not_boot=None):
    for _ in range(18):
        done = on("cat /proc/sys/kernel/random/boot_id", what, limit=60, must=False)
        need(
            "HOST IDENTIFICATION" not in done.stderr and "Host key verification failed" not in done.stderr,
            "the server's identity does not match",
        )
        if done.returncode == 0 and done.stdout.strip() != not_boot:
            return done.stdout.strip()
        time.sleep(10)
    raise Stop(what)


def outside():
    """From Cloud Shell, whose address is not listed: a good certificate, and refused."""
    try:
        with urllib.request.urlopen(f"https://{NAME}/_matrix/client/versions", timeout=30):
            code = 200
    except urllib.error.HTTPError as refused:
        code = refused.code
        refused.close()
    except (OSError, ValueError):
        code = 0
    inside = on(
        f"curl -sS -m 20 -o /dev/null -w '%{{http_code}}' https://{NAME}/_matrix/client/versions",
        "asking from the server itself",
    ).strip()
    need(
        code == 403 and inside == "403",
        "an address that is not listed was not refused, or the certificate is not good",
    )


def install(allow):
    """The one command that needs a second sign-in: the new firewall is kept only if that one gets through."""
    told = []

    def react(seen):
        m = re.search(rb"confirm-firewall ([0-9a-f]{16})\s*\n", seen)
        if m and not told:
            told.append(1)
            on(relay("confirm-firewall " + m[1].decode()), "the firewall, confirmed by a second sign-in")

    talk(relay(f"install {NAME} --ssh-from {IAP_RANGE} --allow-from {allow}/32"), "the installation", react)
    need(told, "the firewall was not confirmed by a second sign-in")


def cleaned():
    told = []

    def react(seen):
        if seen.endswith(b"name: ") and not told:
            told.append(1)
            time.sleep(1)  # after the question, like a person
            return NAME.encode() + b"\n"

    lines = talk(relay("uninvite --all"), "the cleanup command", react, tty=True).strip().splitlines()
    need(lines and lines[-1] == CLEAN, "the cleanup command did not end with CLEAN")
    print("  " + CLEAN)


def ready():
    status = on(relay("status"), "the relay's own check")
    need(
        status.strip().splitlines()[-1:] == ["own-relay: status: ok"] and "FAIL" not in status,
        "the relay's own check",
    )


def release(tag, commit, script, guard):
    """What the server has to hold. All four come from you, not from anything fetched."""
    need(re.fullmatch(r"v[0-9][0-9A-Za-z.-]{0,40}", tag), "that is not a release's tag")
    need(re.fullmatch(r"[0-9a-f]{40}", commit), "that is not a full commit")
    need(all(re.fullmatch(r"[0-9a-f]{64}", h) for h in (script, guard)) and script != guard, "that is not a SHA-256")
    return dict(zip(FILES, (script, guard)))


def setup(tag, commit, script, guard):
    p = load()
    need(
        p["step"] == "created",
        "setup runs once, after create"
        + (". It was begun before: use  remove , then begin again" if p["step"] != "creating" else ""),
    )
    hashes = release(tag, commit, script, guard)
    there = name_now(p)
    need(there, f"the DNS entry {NAME} does not give this server's address yet")
    need(there[0][1] <= 300, "the DNS entry's lifetime (TTL) is longer than 300 seconds")
    allow = input(
        "The internet address to let in, four numbers with dots. It stays in this window and on the server:\n> "
    ).strip()
    need(is_public(allow), "that is not a public address like 8.8.8.8")

    def part(n, text):
        need(input(f"\nPart {n} of 4: {text}\nPress Return to go on, or type stop: ").strip() == "", "you stopped it")

    part(1, "get the server ready, and the relay's program from its public release (about 4 minutes)")
    p["step"] = "setup"
    save(p)
    try:
        with visit(p):
            install_and_check(allow, part, tag, commit, hashes)
    except (Stop, KeyboardInterrupt, EOFError) as why:
        p["step"] = "stopped"
        save(p)
        print()
        stopped(why)
        print("Do not use  setup  again. Use  remove")
        raise SystemExit(1)
    p["step"] = "ready"
    save(p)
    print(f"\nREADY.\nThe relay: https://{NAME}")


def install_and_check(allow, part, tag, commit, hashes):
    signed_in("the first sign-in")
    on(
        '. /etc/os-release; [ "$ID $VERSION_ID $(uname -m)" = "debian 12 x86_64" ]'
        " && [ ! -e /etc/aip-relay ] && [ ! -e /var/lib/aip-relay ]",
        "a fresh Debian 12 server",
    )
    on(
        "sudo apt-get -q update && sudo DEBIAN_FRONTEND=noninteractive apt-get -q install -y git nftables zstd curl",
        "Debian's own packages",
        limit=600,
    )
    on(f"git clone -q --depth 1 --branch {tag} {SOURCE} {FOLDER}", "the release")
    got = on(
        f"cd {FOLDER} && git rev-parse HEAD && git status --porcelain | wc -l && sha256sum {' '.join(hashes)}",
        "the release's files",
    ).split()
    need(
        got == [commit, "0", *(x for name, h in hashes.items() for x in (h, name))],
        "the server got something else than that release",
    )
    print("  Ready: a fresh server, exactly that release.")
    part(2, "install the relay, closed to everyone but the address you typed (about 3 minutes)")
    install(allow)
    for _ in range(36):
        if (
            on(
                f"timeout 15 openssl s_client -connect {NAME}:443 -servername {NAME} -verify_return_error </dev/null",
                "the certificate",
                must=False,
            ).returncode
            == 0
        ):
            break
        time.sleep(5)
    outside()
    print("  Installed. The certificate is good. An address that is not listed is refused.")
    part(3, "switch on sign-up by invitation, then restart the server (about 3 minutes)")
    on(relay("registration-activate"), "sign-up by invitation", feed="activate\n")
    ready()
    before = signed_in("a sign-in")
    on("sudo systemctl reboot", "the restart", must=False)
    signed_in("a sign-in after the restart", not_boot=before)
    on("timeout 180 systemctl is-system-running --wait", "the server after the restart", must=False)
    ready()
    outside()
    print("  Restarted. A new sign-in works, and an address that is not listed is still refused.")
    part(4, "check that nothing is open: no invitation, no account (about 1 minute)")
    cleaned()
    need(
        on(relay("accounts"), "the accounts").strip().splitlines()[-1] == "own-relay: accounts: 0 in all",
        "there is an account already",
    )
    need(
        on(relay("invites"), "the invitations").strip().splitlines()[-1] == "own-relay: invites: registration off",
        "sign-up is not off, or there is an invitation",
    )
    ready()
    print("  No account, no invitation, sign-up off.")


def door():
    p = load()
    need(
        p["step"] == "ready" and p["visit"] == "none",
        "the relay is not ready, or an earlier visit did not end in order",
    )
    print(
        "You are signing in to the server: about half a minute."
        " To leave, type  exit , and wait for the line SIGNED OUT."
    )
    with visit(p):
        code = subprocess.run(ssh(f"cd {FOLDER} && exec bash -l", tty=True)).returncode
        cleared = wipe()
        need(0 <= code < 255, "the connection ended by itself. Do not use  door  again")
    if not cleared:
        print("This window's earlier text could not be cleared: close it.")
    print("SIGNED OUT.")


def wipe():
    """The screen, what can be scrolled back, and what tmux keeps. Not what a browser keeps."""
    print("\033[H\033[2J\033[3J", end="", flush=True)
    pane = os.environ.get("TMUX_PANE")
    return not pane or subprocess.run(["tmux", "clear-history", "-t", pane], capture_output=True).returncode == 0


# ---- taking it away


def proven(p, found):
    """All there is ours by its number, in our place, and used by nothing else. Otherwise nothing is touched."""
    known = {(i["kind"], i["name"]): i["id"] for i in p["items"]}
    for (kind, name, place), item in found.items():
        need(
            known.get((kind, name)) == item["id"],
            f"not proven to be ours: {kind} {name}. You have to look at it yourself",
        )
        need(
            place
            == {"instances": ZONE, "disks": ZONE, "addresses": REGION, "networks subnets": REGION}.get(kind, place),
            f"in another place: {kind} {name}",
        )
        if kind == "instances":
            need([last(d.get("source")) for d in item.get("disks", [])] == [VM], "the server has another disk")
        if kind in ("disks", "addresses"):
            need([last(u) for u in item.get("users", [])] in ([], [VM]), f"in use by something else: {kind} {name}")
        if kind == "networks":
            need(
                not item.get("peerings") and [last(s) for s in item.get("subnetworks", [])] in ([], ["relay-sub"]),
                "the network is joined to another",
            )


def settle(p):
    """What was begun without a clear answer is taken only if it shows itself that this run made it: by the run's
    mark, and for the disk by being the only disk of this run's server. Anything else is left for you."""
    found = inventory()
    for i in sorted(p["items"], key=lambda i: i["kind"] == "disks"):  # the disk last: it needs the server's ID
        there = [x for (k, n, _), x in found.items() if (k, n) == (i["kind"], i["name"])]
        if i["id"] or not there:
            continue
        what = f"{i['kind']} {i['name']}"
        ours = len(there) == 1 and stamp(there[0].get("creationTimestamp")) >= stamp(i["begun"])
        if i["kind"] == "disks":
            vm = [x for (k, n, _), x in found.items() if (k, n) == ("instances", VM)]
            known = [x["id"] for x in p["items"] if x["kind"] == "instances"]
            ours = ours and len(vm) == 1 and [vm[0]["id"]] == known
            ours = ours and [last(d.get("source")) for d in vm[0].get("disks", [])] == [VM]
            ours = ours and [last(u) for u in there[0].get("users", [])] == [VM]
            why = "it is the only disk of this run's server"
        else:
            ours = ours and there[0].get("description") == mark(p)
            why = "it carries this run's mark"
        need(ours, f"not proven that this run made it: {what}. It stays. You have to look at it yourself")
        print(f"  No clear answer came when this was made: {what}. This run made it: {why}, and it is not older.")
        i["id"] = there[0]["id"]
        if i["kind"] == "addresses" and not p["address"]:
            p["address"] = there[0].get("address")
        save(p)


def no_record():
    """A missing file proves nothing: not that nothing was made, nor how the service was set or a visit ended."""
    found, (_, _, services), there = inventory(), project_facts(), entry()
    print("At Google now:", show(found), "| sign-in tunnel service:", "on" if IAP in services else "off", end=" ")
    print("| DNS entry:", "there" if there else "none")
    raise Stop("there is no record here of what was made. This has to be reconciled by hand. Nothing was changed")


def target(p):
    print(
        f"To be removed:\n  Project: {PROJECT}\n  Zone:    {ZONE}\n  Server:  {VM}"
        f"\n  Address: {p['address'] if p['shown'] else 'never shown by create'}"
    )


def after_removal(p):
    """Reads once more, and says exactly what was looked for."""
    left, (meta, _, services) = inventory(), project_facts()
    need(not left, "still there: " + show(left))
    print("Looked for and found none in this project: " + ", ".join(KINDS) + ".")
    if meta.get("ssh-keys") or meta.get("sshKeys"):
        print("NOTE: the project's settings hold SSH keys. This program made none there.")
    new = [f for f in google_files() if f not in p["files"]]
    print("Sign-in files of Google's tool that are new here since create: " + (", ".join(new) or "none") + ".")
    need(
        p["iap"] == "was on" or IAP not in services,
        "all else is removed, but Google's sign-in tunnel service is on, and it is not proven that this run"
        " switched it on. It stays on. You have to look at it yourself",
    )
    print("REMOVED.")


def take(p, *kinds):
    """Deletes this run's things of these kinds, one by one, with everything read again before each."""
    for kind in kinds:
        for name in OURS[kind]:
            found = inventory()
            proven(p, found)
            if any((k, n) == (kind, name) for k, n, _ in found):
                need(kind != "addresses" or not name_now(p), f"the DNS entry {NAME} is there again. " + KEPT)
                gcloud("compute", *kind.split(), "delete", name, *place(kind))
                need(not any((k, n) == (kind, name) for k, n, _ in inventory()), f"still there: {kind} {name}")
                print("removed:", kind, name)


KEPT = "The address stays reserved and costs on"


def unnamed(p):
    """The address may go only when nothing leads to it any more: the DNS entry is gone, and has been for as long as
    its longest lifetime that was seen here. How long an entry lives that was never seen here is not known."""
    if name_now(p):
        said = input(
            "Now delete, where you keep the domain, the one line you made for this relay:"
            f" {NAME} with {p['address']} . No other line.\nAfter that press Return here."
            " If anything differs, type  stop : "
        )
        need(said.strip() == "", "you stopped it. " + KEPT)
        for _ in range(18):
            with contextlib.suppress(Stop):
                if not name_now(p):
                    break
            time.sleep(10)
        need(p["gone"], "the DNS entry is still there. " + KEPT)
    if p["ttl"] is None:
        need(
            not p["shown"],
            f"there is no DNS entry, but it is not proven that there was none, or how long it lived. {KEPT}."
            " You have to look at it yourself",
        )
        said = input(
            f"There is no DNS entry for {NAME}, and create never showed you an address."
            "\nIf you never made a DNS entry for this relay, type  none : "
        )
        need(said.strip() == "none", "you did not type none. " + KEPT)
        return
    until = stamp(p["gone"]) + datetime.timedelta(seconds=p["ttl"] + 1)
    left = (until - now()).total_seconds()
    need(
        left <= 301,
        f"the old DNS entry may be remembered for {p['ttl']} seconds. {KEPT}."
        f" Use  remove  again after {until + datetime.timedelta(minutes=1):%Y-%m-%d %H:%M} UTC",
    )
    if left > 0:
        print(f"Waiting {left:.0f} seconds, until the lifetime of the old DNS entry is over ...", flush=True)
        time.sleep(left)


def remove():
    if not (HERE / "progress").exists():
        return no_record()
    p = load()
    if p["step"] == "removed":
        return after_removal(p)
    target(p)
    project_facts()
    nothing_pending()
    settle(p)
    name_now(p)
    found = inventory()
    proven(p, found)
    print("  There now, all of it made by this run:", show(found))
    need(
        input("Is that right? Type  remove  to delete all of this for good, the address last: ").strip() == "remove",
        "you did not type remove. Nothing was removed",
    )
    p["step"] = "removing"
    save(p)
    take(p, "instances", "disks", "firewall-rules", "networks subnets", "networks")
    if p["iap"] == "switched on" and IAP in project_facts()[2]:
        gcloud("services", "disable", IAP)
        need(IAP not in project_facts()[2], "the sign-in tunnel service is still on")
        print("switched off again: the sign-in tunnel service")
    if any(kind == "addresses" for kind, _, _ in inventory()) or name_now(p):
        unnamed(p)
        take(p, "addresses")
    after_removal(p)
    p["step"] = "removed"
    save(p)
    (HERE / "log").unlink(missing_ok=True)


@contextlib.contextmanager
def alone():
    """One word at a time, also from two tabs. A closed window ends it like Control-C, so that it tidies up."""

    def ended(*_):
        raise KeyboardInterrupt

    for s in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(s, ended)
    fd = os.open(Path.home(), os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    except BlockingIOError:
        raise Stop("this program is at work in another tab: use that one") from None
    finally:
        os.close(fd)


def main():
    global PROJECT, ZONE, REGION, NAME
    words = dict(zip(WORDS, (look, create, setup, door, remove)))
    word, given = (sys.argv + [""])[1], sys.argv[2:]
    if word not in words or len(given) != (7 if word == "setup" else 3):
        print("Use:  look | create | door | remove  PROJECT-ID ZONE RELAY-NAME")
        print(" or:  setup  PROJECT-ID ZONE RELAY-NAME  TAG COMMIT SHA256-OF-OWN-RELAY SHA256-OF-RELAY-GUARD")
        return 2
    project, zone, name = given[:3]
    try:
        need(re.fullmatch(r"[a-z][a-z0-9-]{4,28}[a-z0-9]", project), "that is not a Google Cloud project ID")
        need(re.fullmatch(r"[a-z]+-[a-z]+[0-9]{1,2}-[a-z]", zone), "that is not a zone")
        label = r"[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?"
        need(len(name) < 200 and re.fullmatch(rf"({label}\.){{2,}}[a-z]{{2,63}}", name), "that is not a relay's name")
        PROJECT, ZONE, REGION, NAME = project, zone, zone.rsplit("-", 1)[0], name
        with alone():
            return words[word](*given[3:]) or 0
    except (Exception, KeyboardInterrupt) as why:
        stopped(why)
        return 1


if __name__ == "__main__":
    sys.exit(main())
