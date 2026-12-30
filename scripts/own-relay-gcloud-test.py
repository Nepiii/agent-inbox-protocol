#!/usr/bin/env python3
"""Tests of scripts/own-relay-gcloud.py against a stand-in for Google that keeps state. Nothing here reaches
Google or a server: the stand-in knows only the calls the program makes, and the relay's lines are the ones
scripts/own-relay.py prints. What Google really answers is not shown by these tests. All data is made up."""

import contextlib
import copy
import datetime
import socket
import struct
import threading
import importlib.util
import io
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

spec = importlib.util.spec_from_file_location("own_relay_gcloud", Path(__file__).with_name("own-relay-gcloud.py"))
s = importlib.util.module_from_spec(spec)
spec.loader.exec_module(s)
PUB = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI" + "A" * 43
# Public addresses are needed here, as the program refuses all others. None of them is ever contacted.
MADE, LET_IN, IP = ("create", "enable", "delete", "disable", "add-metadata", "remove-metadata"), "8.8.4.4", "8.8.8.10"
TAG, COMMIT = "v9.9.9", "c" * 40
HASHES = {"scripts/own-relay.py": "1" * 64, "scripts/relay-guard.py": "2" * 64}
GIVEN = ("a-made-up-project", "xx-test1-a", "relay.example.org")
RELEASE = (TAG, COMMIT, *HASHES.values())
s.PROJECT, s.ZONE, s.NAME = GIVEN
s.REGION = "xx-test1"

CLOCK = [0.0]  # sleeping only moves the clock that the program and the stand-in read
s.time.sleep = lambda seconds: CLOCK.__setitem__(0, CLOCK[0] + seconds)
REAL_NOW = s.now
s.now = lambda: REAL_NOW() + datetime.timedelta(seconds=CLOCK[0])
REAL_POPEN = subprocess.Popen
stamp = lambda ago=0: (s.now() - datetime.timedelta(seconds=ago)).isoformat()


class Cloud:
    def __init__(self, **kw):
        self.r = {k: {} for k in s.KINDS}
        self.meta = {}
        self.login = False
        self.services = {"compute.googleapis.com"}
        self.calls = []
        self.n = 100
        self.fail = self.fail_after = self.cut = None
        self.garble = None
        self.lie = {}
        self.host = ""
        self.state = "ACTIVE"
        self.dns = []
        self.hook = None
        self.home = Path(tempfile.mkdtemp()) / "state"
        self.memory = Path(tempfile.mkdtemp())
        self.pending = []
        self.ssh = []
        self.bad = {}
        self.boot = 1
        self.front = 403
        self.say = {}
        self.last = s.CLEAN
        self.install = "exit 0"
        self.slow_iap = 0
        self.rule = {"constraint": "constraints/compute.requireOsLogin", "booleanPolicy": {}}
        self.new_files = []
        self.__dict__.update(kw)

    def put(self, kind, name, **kw):
        self.n += 1
        self.r[kind][name] = {"name": name, "id": str(self.n), "creationTimestamp": stamp(), **kw}
        return self.r[kind][name]

    def run(self, cmd, **_):
        if cmd[0] == "ssh-keygen":
            Path(cmd[-1]).write_text("SECRET")
            Path(cmd[-1] + ".pub").write_text(self.bad.get("pub", PUB) + " owner")
            return subprocess.CompletedProcess(cmd, 0, b"", b"")
        if cmd[0] == "tmux":
            return subprocess.CompletedProcess(cmd, 0, b"", b"")
        if cmd[0] == "ssh":
            return self.server(cmd)
        a = [x for x in cmd[1:] if x != "--quiet"]
        line = " ".join(a)
        self.calls.append(line)
        if self.hook:
            self.hook(line)
        if self.fail and self.fail in line:
            return subprocess.CompletedProcess(cmd, 1, "", "user:someone@example.org denied")
        out = self.answer(a, line)
        if self.garble and self.garble in line:
            out = "{not json"
        if self.cut and self.cut in line:
            raise self.cut_by
        if self.fail_after and self.fail_after in line:
            return subprocess.CompletedProcess(cmd, 1, "", "late")
        return subprocess.CompletedProcess(cmd, 0, out if isinstance(out, str) else json.dumps(out), "")

    def answer(self, a, line):
        z, g = "https://x/zones/" + s.ZONE, "https://x/regions/" + s.REGION
        if a[:2] == ["projects", "describe"]:
            return {"name": "x", "projectId": s.PROJECT, "lifecycleState": self.state}
        if "get-host-project" in a:
            return self.host
        if a[:3] == ["compute", "project-info", "describe"]:
            return {"commonInstanceMetadata": {"items": [{"key": k, "value": v} for k, v in self.meta.items()]}}
        if a[0] == "resource-manager":
            return {**self.rule, "booleanPolicy": {"enforced": True}} if self.login else self.rule
        if a[:2] == ["services", "list"]:
            return [{"config": {"name": n}} for n in sorted(self.services)]
        if a[:2] == ["services", "enable"]:
            self.services.add(a[2])
            return ""
        if a[:2] == ["services", "disable"]:
            self.services.discard(a[2])
            return ""
        if a[:2] == ["projects", "get-ancestors-iam-policy"]:
            return [
                {
                    "type": "organization",
                    "policy": {
                        "bindings": [
                            {"role": "roles/owner", "members": ["user:someone@example.org", "group:all@example.org"]}
                        ]
                    },
                }
            ]
        assert a[0] == "compute", line
        kind, a = ("networks subnets", a[3:]) if a[1:3] == ["networks", "subnets"] else (a[1], a[2:])
        R = self.r.get(kind)
        o = dict(x[2:].split("=", 1) for x in a if x.startswith("--") and "=" in x)
        d = o.get("description")
        if kind == "operations":
            return self.pending
        if a[0] == "add-metadata":
            k, v = o["metadata"].split("=", 1)
            R[a[1]]["metadata"]["items"] = [x for x in R[a[1]]["metadata"]["items"] if x["key"] != k] + [
                {"key": k, "value": v}
            ]
            return ""
        if a[0] == "remove-metadata":
            R[a[1]]["metadata"]["items"] = [x for x in R[a[1]]["metadata"]["items"] if x["key"] != o["keys"]]
            return ""
        if a[0] == "get-guest-attributes":
            return self.bad.get("hostkey", [{"key": "ssh-ed25519", "value": PUB.split()[1]}])
        if a[0] == "list":
            return [self.told(kind, n) for n in R]
        n = a[1]
        if a[0] == "describe":
            return self.told(kind, n)
        if a[0] == "delete":
            del R[n]
            if kind == "instances" and not self.lie.get("disk stays"):
                self.r["disks"].pop(n, None)
            if kind == "networks subnets":
                self.r["networks"]["relay-net"]["subnetworks"] = []
            for x in self.r["addresses"].values():
                x["users"] = []
            for x in self.r["disks"].values():
                x["users"] = []
            return ""
        assert a[0] == "create" and n not in R, line
        if kind == "networks":
            self.put(kind, n, description=d, subnetworks=[], autoCreateSubnetworks=False)
        elif kind == "networks subnets":
            self.put(kind, n, description=d, region=g, ipCidrRange=o["range"], network="x/" + o["network"])
            self.r["networks"]["relay-net"]["subnetworks"].append("x/" + n)
        elif kind == "addresses":
            self.put(kind, n, description=d, region=g, address=IP, addressType="EXTERNAL", users=[])
        elif kind == "firewall-rules":
            p, port = o["allow"].split(":")
            self.put(
                kind,
                n,
                description=d,
                network="x/" + o["network"],
                direction=o["direction"],
                disabled=False,
                sourceRanges=o["source-ranges"].split(","),
                targetTags=[o["target-tags"]],
                allowed=[{"IPProtocol": p, "ports": [port]}],
            )
        else:
            assert kind == "instances", line
            m = o["metadata"].split(",")
            self.r["addresses"]["relay-ip"]["users"] = ["x/" + n]
            self.put("disks", n, zone=z, sizeGb="10", users=["x/" + n])
            self.put(
                kind,
                n,
                description=d,
                zone=z,
                scheduling={
                    "terminationTime": o["termination-time"].replace("Z", ".000+00:00"),
                    "instanceTerminationAction": o["instance-termination-action"],
                },
                tags={"items": [o["tags"]]},
                disks=[{"autoDelete": "--boot-disk-auto-delete" in a, "boot": True, "source": "x/" + n}],
                networkInterfaces=[
                    {
                        "network": "x/relay-net",
                        "subnetwork": "x/relay-sub",
                        "networkIP": "10.80.0.2",
                        "accessConfigs": [{"natIP": IP}],
                    }
                ],
                status="RUNNING",
                metadata={"items": [dict(zip(("key", "value"), x.split("=", 1))) for x in m]},
            )
        return ""

    def server(self, cmd):
        c = cmd[-1]
        self.ssh.append(c)
        assert all(x in cmd for x in ("StrictHostKeyChecking=yes", "ForwardAgent=no")) and "SECRET" not in " ".join(
            cmd
        )
        if not any(
            x["key"] == "ssh-keys" for x in self.r["instances"][s.VM]["metadata"]["items"]
        ) and not self.lie.get("key stays"):
            return subprocess.CompletedProcess(cmd, 255, "", "Permission denied (publickey).")
        assert Path(cmd[cmd.index("-i") + 1]).parent.parent == self.memory
        for k, v in self.bad.items():
            if k in c and isinstance(v, BaseException):
                raise v
            if not isinstance(v, tuple):
                continue
            code, out, err = v
            if k in c:
                return subprocess.CompletedProcess(cmd, code, out, err)
        if "reboot" in c:
            self.boot += 1
            return subprocess.CompletedProcess(cmd, 255, "", "closed")
        out = (
            f"boot{self.boot}\n"
            if "boot_id" in c
            else (
                "403"
                if "http_code" in c
                else (
                    "own-relay: status: ok\n"
                    if c.endswith("status")
                    else (
                        "own-relay: accounts: 0 in all\n"
                        if c.endswith("accounts")
                        else "own-relay: invites: registration off\n" if c.endswith("invites") else ""
                    )
                )
            )
        )
        if "sha256sum" in c:
            out = "\n".join(["c" * 40, "0", *(f"{h}  {n}" for n, h in HASHES.items())])
        return subprocess.CompletedProcess(cmd, 0, out, "")

    def popen(self, cmd, **kw):
        c = cmd[-1]
        self.ssh.append(c)
        script = (
            f"printf 'To go on, type the relay name: '; read x; echo; [ \"$x\" = {s.NAME} ] && echo '{self.last}'"
            if "uninvite" in c
            else "echo own-relay: x; "
            + ("" if self.install.startswith("true") else "echo '  sudo confirm-firewall 0123456789abcdef'; ")
            + self.install
        )
        run = REAL_POPEN(["bash", "-c", script], **kw)
        self.children.append(run)
        return run

    children = []

    def web(self, url, timeout=0):
        assert url == f"https://{s.NAME}/_matrix/client/versions"
        if self.front == 200:
            return contextlib.nullcontext()
        if self.front == 0:
            raise s.urllib.error.URLError("certificate")
        raise s.urllib.error.HTTPError(url, self.front, "", {}, io.BytesIO())

    def entry(self):
        if self.dns is None:
            raise s.Stop("a name server of the domain gave no usable answer about the DNS entry")
        return self.dns

    def gone(self):
        self.dns = []
        return ""

    def answer_to(self, prompt):
        for k, v in {
            "Type  create": "create",
            "The internet address": LET_IN,
            "Part": "",
            "Type  remove": "remove",
            "Now delete": self.gone,
            "There is no DNS entry": "none",
            **self.say,
        }.items():
            if k in prompt:
                last = v
        if isinstance(last, BaseException):
            raise last
        return last() if callable(last) else last

    def told(self, kind, n):
        x = copy.deepcopy(self.r[kind][n])
        for path, v in self.lie.items():
            if isinstance(path, tuple) and path[:2] == (kind, n):
                y = x
                for k in path[2:-1]:
                    y = y[k]
                y.pop(path[-1], None) if v is None and isinstance(y, dict) else y.__setitem__(path[-1], v)
        return x

    def changes(self):
        return [c for c in self.calls if any(w in c.split()[:4] for w in MADE)]


LINES = len(Path(s.__file__).read_text().splitlines())
CODES = {
    f"CODE: {word}-{end}"
    for word in ("look", "create", "setup", "door", "remove")
    for end in ("interrupted", *range(1, LINES + 1))
}


def go(cloud, *argv):
    out = io.StringIO()
    cloud.calls = []
    cloud.children = []
    with mock.patch.object(s.subprocess, "run", cloud.run), mock.patch.object(
        s.subprocess, "Popen", cloud.popen
    ), mock.patch.object(s.urllib.request, "urlopen", cloud.web), mock.patch.object(
        s, "entry", cloud.entry
    ), mock.patch.object(
        s, "HERE", cloud.home
    ), mock.patch.object(
        s, "MEMORY", cloud.memory
    ), mock.patch.object(
        s, "google_files", lambda: cloud.new_files
    ), mock.patch(
        "builtins.input", cloud.answer_to
    ), mock.patch.object(
        s.signal, "signal"
    ), mock.patch.object(
        s.sys, "argv", ["x", *argv, *(GIVEN if len(argv) == 1 else ()), *(RELEASE if argv == ("setup",) else ())]
    ), contextlib.redirect_stdout(
        out
    ):
        try:
            code = s.main()
        except SystemExit as e:
            code = e.code
    text = out.getvalue()
    files = "".join(f.read_text() for f in cloud.home.iterdir()) if cloud.home.exists() else ""
    codes = re.findall(r"^CODE:.*$", text, re.M)  # held to the fixed set at every stop of every test here
    assert set(codes) <= CODES and (code != 1 or codes), codes
    for x in ("@", PUB, "SECRET", LET_IN):
        assert x not in text and x not in files, "something private was shown or kept"
    assert "0123456789abcdef" not in files and not list(cloud.memory.iterdir()), "a visit left something"
    assert all(
        r.poll() is not None and r.stdin.closed and r.stdout.closed for r in cloud.children
    ), "a stream or a child was left open"
    return code, text


make = lambda c: go(c, "create")
progress = lambda c: json.loads((c.home / "progress").read_text())


def rewrite(c, **kw):
    (c.home / "progress").write_text(json.dumps({**progress(c), **kw}))


def setUpModule():
    """A home of its own: the program locks its owner's home, and two runs of these tests must not meet there."""
    home = mock.patch.dict("os.environ", HOME=tempfile.mkdtemp())
    home.start()
    unittest.addModuleCleanup(home.stop)


class Server(unittest.TestCase):
    def refused(self, cloud, *argv, says=""):
        code, out = go(cloud, *argv)
        self.assertEqual((code, cloud.changes()), (1, []), out)
        self.assertIn("STOPPED: " + says, out)
        return out

    def built(self, **kw):
        """Made, and the name leads to it, as the owner is told to do then."""
        c = Cloud(**kw)
        code, out = make(c)
        self.assertEqual(code, 0, out)
        c.dns = [(IP, 300)]
        return c

    def test_made_as_wanted_then_removed(self):
        for was_on in (False, True):
            c = Cloud()
            c.services |= {s.IAP} if was_on else set()
            code, out = make(c)
            self.assertEqual(code, 0, out)
            self.assertTrue(out.endswith(f"ADDRESS {IP}\n"))
            self.assertEqual(progress(c)["iap"], "was on" if was_on else "switched on")
            self.assertEqual(
                {x["key"] for x in c.r["instances"][s.VM]["metadata"]["items"]}, set(s.BASE), "no key on the server"
            )
            self.assertTrue(all(i["id"] for i in progress(c)["items"]))
            self.assertEqual((c.home / "progress").stat().st_mode & 0o777, 0o600)
            self.refused(c, "create", says="this was begun before")
            c.dns = [(IP, 300)]
            code, out = go(c, "remove")
            self.assertEqual(code, 0, out)
            self.assertEqual([f.name for f in c.home.iterdir()], ["progress"])
            self.assertEqual(progress(c)["step"], "removed")
            self.assertFalse(any(c.r.values()))
            self.assertEqual(s.IAP in c.services, was_on)
            self.assertFalse([x for x in c.calls if "delete-disks" in x])
            for word in ("empty", "everything"):
                self.assertNotIn(word, out)
            self.assertTrue(out.endswith("REMOVED.\n"))
            self.assertIn("Looked for and found none in this project: instances, disks, snapshots", out)
            code, again = go(c, "remove")
            self.assertEqual((code, c.changes()), (0, []), again)
            self.assertTrue(again.endswith("REMOVED.\n"))
            c.put("disks", "x")
            self.refused(c, "remove", says="still there: disks x")
            c.r["disks"].clear()
            for word in ("setup", "door"):
                self.refused(c, word)
            self.assertEqual(make(c)[0], 0, "and a new test can begin")

    def test_look_changes_nothing(self):
        code, out = go(c := Cloud(meta={"ssh-keys": "x", "startup-script": "x"}), "look")
        self.assertEqual((code, c.changes()), (0, []))
        self.assertIn("sets startup-script", out)
        self.assertIn("SSH keys: yes", out)
        self.assertFalse(c.home.exists())
        self.assertIn("organization  roles/owner  group: 1", out)
        for f in ("get-ancestors", "project-info", "org-policies", "services list", "compute disks list"):
            for how in ("fail", "garble"):
                self.refused(Cloud(**{how: f}), "look")
        self.refused(Cloud(dns=None), "look")

    def test_nothing_is_made_unless_all_is_read_and_empty(self):
        a = ("create",)
        for k in s.KINDS:
            for how in ("fail", "garble"):
                self.refused(Cloud(**{how: f"compute {k} list"}), *a)
            c = Cloud()
            c.put(k, "x")
            self.refused(c, *a, says="the project is not empty")
        c = Cloud()
        c.put("networks", "relay-net")
        c.put("networks subnets", "relay-sub", region="other")
        self.refused(c, *a, says="the project is not empty")
        for kw in (
            {"host": '{"name": "h"}'},
            {"state": "DELETE_REQUESTED"},
            {"login": True},
            {"meta": {"enable-oslogin": "TRUE"}},
            {"meta": {"startup-script-url": "x"}},
            {"services": {"compute.googleapis.com", s.BACKUP}},
            {"services": set()},
            {"fail": "org-policies"},
            {"garble": "project-info"},
            *(
                {"rule": r}
                for r in (
                    {},
                    [],
                    {"booleanPolicy": {}},
                    {"constraint": "constraints/compute.requireOsLogin"},
                    {"constraint": "constraints/compute.requireOsLogin", "booleanPolicy": {"enforced": "false"}},
                    {"constraint": "constraints/compute.requireOsLogin", "listPolicy": {}},
                    {"constraint": "constraints/compute.requireOsLogin", "booleanPolicy": {"other": 1}},
                )
            ),
            {"dns": [(IP, 300)]},
            {"dns": None},
            {"pending": [{"name": "x"}]},
            {"say": {"Type  create": "yes"}},
            {"say": {"Type  create": EOFError()}},
        ):
            with self.subTest(kw):
                c = Cloud(**kw)
                self.refused(c, *a)
                self.assertFalse((c.home / "progress").exists())
        c = Cloud()
        c.home.mkdir()
        c.home.chmod(0o755)
        self.refused(c, *a, says="others can read")

    def test_each_setting_is_read_back(self):
        vm, d, f, g, ip, sub = (
            ("instances", s.VM),
            ("disks", s.VM),
            ("firewall-rules", "relay-ssh"),
            ("firewall-rules", "relay-https"),
            ("addresses", "relay-ip"),
            ("networks subnets", "relay-sub"),
        )
        lies = [
            (vm + ("scheduling", "terminationTime"), None),
            (vm + ("scheduling", "terminationTime"), "2030-01-01T00:00:00Z"),
            (vm + ("scheduling", "instanceTerminationAction"), "STOP"),
            (vm + ("disks", 0, "autoDelete"), False),
            (vm + ("serviceAccounts",), [{"email": "x"}]),
            (vm + ("resourcePolicies",), ["daily"]),
            (vm + ("tags", "items"), []),
            (vm + ("metadata", "items", 0, "value"), "false"),
            (vm + ("metadata", "items", 1, "value"), "FALSE"),
            (vm + ("networkInterfaces", 0, "accessConfigs"), [{"natIP": "8.8.8.99"}]),
            (vm + ("networkInterfaces", 0, "network"), "x/default"),
            (vm + ("networkInterfaces", 0, "subnetwork"), "x/default"),
            (vm + ("networkInterfaces", 0, "networkIP"), "10.0.0.2"),
            (vm + ("networkInterfaces", 0, "networkIP"), None),
            (d + ("resourcePolicies",), ["daily"]),
            (d + ("sizeGb",), "500"),
            (d + ("users",), []),
            (f + ("sourceRanges",), ["0.0.0.0/0"]),
            (f + ("network",), "x/other"),
            (f + ("targetTags",), []),
            (f + ("allowed",), [{"IPProtocol": "tcp"}]),
            (f + ("disabled",), True),
            (g + ("sourceRanges",), ["8.8.8.8/32"]),
            (g + ("allowed",), [{"IPProtocol": "tcp", "ports": ["1-65535"]}]),
            (("networks", "relay-net", "peerings"), [{"name": "x"}]),
            (("networks", "relay-net", "autoCreateSubnetworks"), True),
            (sub + ("ipCidrRange",), "10.0.0.0/8"),
            (sub + ("network",), "x/default"),
            (sub + ("region",), "x/xx-other1"),
            *((ip + ("address",), v) for v in (None, "", "10.0.0.1", "x")),
            (ip + ("addressType",), "INTERNAL"),
        ]
        for path, v in lies:
            with self.subTest(path=path, v=v):
                c = Cloud(lie={path: v})
                code, out = make(c)
                self.assertEqual(code, 1, out)
                self.assertIn("read back, not as set", out)
                self.assertIn("Do not use  create  again", out)
                self.assertIn("relay-net 1", out)
                self.assertEqual(progress(c)["step"], "creating")
                self.refused(c, "setup", says="setup runs once")
                self.refused(c, "create")

    STEPS = (
        "services enable",
        "networks create",
        "subnets create",
        "rules create relay-ssh",
        "rules create relay-https",
        "addresses create",
        "instances create",
    )

    def test_every_place_where_create_can_end_leaves_a_way_back(self):
        """Refused before anything; made but answered with an error; no answer in time; the window closed.
        Never a second try, never a blind deletion."""
        for step in self.STEPS:
            for how in ("fail", "fail_after", subprocess.TimeoutExpired("gcloud", 1), KeyboardInterrupt()):
                with self.subTest(step=step, how=how):
                    c = Cloud(**({how: step} if isinstance(how, str) else {"cut": step, "cut_by": how}))
                    code, out = make(c)
                    self.assertEqual(code, 1, out)
                    self.assertEqual(sum(step in x for x in c.calls), 1)
                    self.assertIn("STOPPED", out)
                    self.assertNotIn("DONE", out)
                    c.fail = c.fail_after = c.cut = None
                    self.refused(c, "create", says="this was begun before")
                    p = progress(c)
                    made = how != "fail"
                    if step == "services enable":
                        self.assertEqual((p["iap"], p["items"]), ("begun", []))
                    else:
                        self.assertIsNone(p["items"][-1]["id"])
                        self.assertIn("NOT CONFIRMED", out)
                    if made and step != "services enable":
                        c.pending = [{"name": "x"}]
                        self.refused(c, "remove", says="Google is still working")
                        c.pending = []
                    code, out = go(c, "remove")
                    if made and step == "services enable":
                        self.assertEqual((code, c.services >= {s.IAP}), (1, True))
                        self.assertIn("not proven that this run switched it on. It stays on", out)
                        self.assertNotIn("REMOVED", out)
                        continue
                    if made:
                        self.assertIn("This run made it: ", out)
                    self.assertEqual(code, 0, out)
                    self.assertFalse(any(c.r.values()))
                    self.assertNotIn(s.IAP, c.services)

    def test_only_what_shows_itself_as_this_runs_is_adopted(self):
        """Nobody is asked: a mark that is missing, another run's or older by one second leaves the thing alone."""
        for step, kind, name in (
            ("networks create", "networks", "relay-net"),
            ("addresses create", "addresses", "relay-ip"),
            ("instances create", "instances", s.VM),
        ):
            for how in ("missing", "other run", "a second older", "no time", "ours"):
                with self.subTest(kind=kind, how=how):
                    c = Cloud(fail_after=step)
                    make(c)
                    c.fail_after = None
                    it = c.r[kind][name]
                    begun = next(i for i in progress(c)["items"] if (i["kind"], i["name"]) == (kind, name))["begun"]
                    before = (s.stamp(begun) - datetime.timedelta(seconds=1)).isoformat()
                    it.update(
                        {
                            "missing": {"description": None},
                            "other run": {"description": "own-relay-gcloud run " + "0" * 16},
                            "a second older": {"creationTimestamp": before},
                            "no time": {"creationTimestamp": None},
                            "ours": {},
                        }[how]
                    )
                    if how == "ours":
                        self.assertEqual(go(c, "remove")[0], 0)
                    else:
                        self.refused(c, "remove")
                        self.assertIn(name, c.r[kind])

    def test_a_disk_is_adopted_only_as_the_one_disk_of_this_runs_server(self):
        def older(c):
            c.r["disks"][s.VM]["creationTimestamp"] = stamp(7200)

        for change in (
            older,
            lambda c: c.r["instances"].clear(),
            lambda c: c.r["instances"][s.VM].update(description="x"),
            lambda c: c.r["instances"][s.VM].update(disks=[]),
            lambda c: c.r["disks"][s.VM].update(users=[]),
        ):
            c = Cloud(fail_after="instances create")
            make(c)
            c.fail_after = None
            change(c)
            self.refused(c, "remove", says="not proven that this run made it")
            self.assertIn(s.VM, c.r["disks"])

    def test_a_disk_of_a_server_that_was_replaced_is_not_adopted(self):
        c = Cloud(fail="disks describe")  # the server is confirmed, its disk is not
        make(c)
        c.fail = None
        c.r["instances"][s.VM]["id"] = "999"
        self.refused(c, "remove", says="not proven that this run made it: disks " + s.VM)
        self.assertEqual([i["id"] for i in progress(c)["items"] if i["kind"] == "disks"], [None])

    def test_a_thing_without_the_mark_is_noticed_at_once(self):
        c = Cloud(lie={("addresses", "relay-ip", "description"): "x"})
        code, out = make(c)
        self.assertEqual(code, 1)
        self.assertIn("it does not carry this run's mark: relay-ip", out)

    def held(self, c, why):
        """All is gone but the address, which stays because of the name."""
        code, out = go(c, "remove")
        self.assertEqual(code, 1, out)
        self.assertIn(why, out)
        self.assertIn("The address stays reserved", out)
        self.assertEqual([k for k in c.r if c.r[k]], ["addresses"])
        return out

    def test_the_address_waits_for_the_names_lifetime(self):
        # The usual way: the entry is seen, deleted when asked for, and its five minutes are waited for.
        c = self.ready_to_set_up()
        before = CLOCK[0]
        code, out = go(c, "remove")
        self.assertEqual(code, 0, out)
        self.assertGreater(CLOCK[0] - before, 299)
        self.assertLess(out.index("removed: instances"), out.index("Waiting 30"))
        self.assertLess(out.index("Waiting 30"), out.index("removed: addresses"))
        # Too long, seen by setup and shortened since, or seen only now: the server goes, the address waits.
        for seen_before in (True, False):
            c = self.ready_to_set_up(dns=[(IP, 3600)])
            if seen_before:
                self.refused(c, "setup", says="the DNS entry's lifetime (TTL) is longer than 300 seconds")
                c.dns = [(IP, 300)]
            self.held(c, "may be remembered for 3600 seconds")
            CLOCK[0] += 3000
            self.held(c, "may be remembered for 3600 seconds")
            CLOCK[0] += 700
            self.assertEqual(go(c, "remove")[0], 0)
        # Interrupted while it waits: the next time only the rest is waited for, and the name is asked again.
        for back in (False, True):
            c = self.ready_to_set_up()
            with mock.patch.object(s.time, "sleep", side_effect=KeyboardInterrupt):
                self.assertEqual(go(c, "remove")[0], 1)
            self.assertEqual([k for k in c.r if c.r[k]], ["addresses"])
            CLOCK[0] += 200
            c.dns = [(IP, 300)] if back else []
            before = CLOCK[0]
            code, out = go(c, "remove")
            self.assertEqual(code, 0, out)
            self.assertAlmostEqual(CLOCK[0] - before, 301 if back else 101, delta=15)
        # Back at the last moment.
        c = self.ready_to_set_up()
        real = s.time.sleep

        def comes_back(seconds):
            real(seconds)
            c.dns = [(IP, 300)]

        with mock.patch.object(s.time, "sleep", comes_back):
            self.held(c, f"the DNS entry {s.NAME} is there again")
        self.assertIsNone(progress(c)["gone"])

    def test_a_name_that_was_never_seen_needs_its_own_proof(self):
        c = self.built()  # the address was shown, so an entry may have been made, and removed unseen
        c.dns = []
        self.held(c, "it is not proven that there was none, or how long it lived")
        self.held(c, "You have to look at it yourself")
        for said, code in (("", 1), ("none", 0)):
            c = Cloud(fail_after="addresses create")
            make(c)
            c.fail_after = None
            c.say["There is no DNS entry"] = said
            got, out = go(c, "remove")
            self.assertEqual(got, code, out)
            self.assertIn("Address: never shown by create", out)
            self.assertEqual(bool(c.r["addresses"]), bool(code))

    def test_a_progress_file_that_is_not_whole_stops(self):
        c = self.built()
        good = (c.home / "progress").read_text()
        for bad in (
            "",
            "{",
            "null",
            "[]",
            "5",
            *(
                json.dumps({**json.loads(good), **x})
                for x in (
                    {"project": "other"},
                    {"step": "x"},
                    {"iap": "x"},
                    {"run": "x"},
                    {"shown": 1},
                    {"ttl": "300"},
                    {"ttl": True},
                    {"gone": "yesterday"},
                    {"items": [{"kind": "disks", "name": "theirs", "id": "5", "begun": stamp()}]},
                    {"items": [{"kind": "disks", "name": s.VM, "id": "x", "begun": stamp()}]},
                    {"items": json.loads(good)["items"] * 2},
                )
            ),
        ):
            with self.subTest(bad=bad[:40]):
                (c.home / "progress").write_text(bad)
                for word in ("setup", "door", "remove"):
                    self.refused(c, word, says="the progress file can't be read")

    def test_removal_deletes_nothing_on_any_mismatch(self):
        def case(change, says="", **kw):
            c = self.built()
            change(c)
            self.refused(c, "remove", says=says)

        for k in s.OURS:
            for n in s.OURS[k]:
                case(lambda c: c.r[k][n].update(id="999"), "not proven to be ours")
                case(
                    lambda c: rewrite(c, items=[i for i in progress(c)["items"] if (i["kind"], i["name"]) != (k, n)]),
                    "not proven to be ours",
                )
        for k in s.KINDS:
            case(lambda c: c.put(k, "theirs"), "not proven to be ours")
        case(
            lambda c: c.r["instances"][s.VM]["disks"].append({"source": "x/data", "autoDelete": True}),
            "the server has another disk",
        )
        case(lambda c: c.r["addresses"]["relay-ip"].update(users=["x/other"]), "in use by something else")
        case(lambda c: c.r["disks"][s.VM].update(users=["x/other"]), "in use by something else")
        case(lambda c: c.r["networks"]["relay-net"].update(peerings=[1]), "the network is joined")
        case(lambda c: c.r["networks"]["relay-net"]["subnetworks"].append("x/other"), "the network is joined")
        case(lambda c: c.r["instances"][s.VM].update(zone="x/xx-other1-b"), "in another place")
        for dns in ([("8.8.8.99", 300)], [("another kind", 300)], [(IP, 300), ("8.8.8.99", 300)], None):
            case(lambda c: setattr(c, "dns", dns))
        for f in ("compute disks list", "project-info", "operations list"):
            case(lambda c: setattr(c, "fail", f))
        case(lambda c: c.say.update({"Type  remove": "yes"}), "you did not type remove")
        case(lambda c: setattr(c, "pending", [1]), "Google is still working")

    def test_removal_stops_when_something_changes_on_the_way(self):
        def on(word, do):
            c = self.built()
            done = []

            def hook(line):
                if word in line and not done:
                    done.append(1)
                    do(c)

            c.hook = hook
            return c

        c = on("instances delete", lambda c: c.r["firewall-rules"]["relay-ssh"].update(id="999"))
        code, out = go(c, "remove")
        self.assertEqual(code, 1)
        self.assertIn("not proven to be ours: firewall-rules relay-ssh", out)
        self.assertIn("relay-ssh", c.r["firewall-rules"])
        c = self.built()
        c.say["Type  remove"] = lambda: (c.r["instances"][s.VM]["disks"].append({"source": "x/data"}), "remove")[1]
        self.refused(c, "remove", says="the server has another disk")
        c = self.built()
        c.fail = "instances delete"
        code, out = go(c, "remove")
        self.assertEqual((code, len(c.changes())), (1, 1), "not tried twice, nothing after it")
        c.fail = None
        self.assertEqual(go(c, "remove")[0], 0, "and it can be used again")
        c = self.built()
        c.lie["disk stays"] = 1
        code, out = go(c, "remove")
        self.assertEqual(code, 0, out)
        self.assertIn("removed: disks relay-test", out)
        c = self.built()
        c.meta["ssh-keys"] = "x"
        c.new_files = ["/x/credentials.db"]
        out = go(c, "remove")[1]
        self.assertIn("settings hold SSH keys", out)
        self.assertIn("new here since create: /x/credentials.db", out)

    def ready_to_set_up(self, **kw):
        c = self.built()
        c.dns = [(IP, 300)]
        c.__dict__.update(kw)
        return c

    def test_setup_then_the_door_then_removal(self):
        c = self.ready_to_set_up()
        code, out = go(c, "setup")
        self.assertEqual(code, 0, out)
        self.assertIn("READY.\nThe relay: https://relay.example.org", out)
        self.assertIn("This visit's key: the server refuses it now, and its files here are deleted.", out)
        self.assertNotIn("NOTE", out)
        done = " | ".join(c.ssh)
        order = [
            "os-release",
            "apt-get",
            "git clone",
            "sha256sum",
            f"install {s.NAME} --ssh-from {s.IAP_RANGE} --allow-from {LET_IN}/32",
            "confirm-firewall 0123456789abcdef",
            "s_client",
            "http_code",
            "registration-activate",
            "reboot",
            "boot_id",
            "http_code",
            "uninvite --all",
            "accounts",
            "invites",
            "status",
            "true",
        ]
        at = -1
        for x in order:
            at = done.index(x, at + 1)
        self.assertNotRegex(done, r"own-relay.py (open|invite)\b")
        self.assertEqual(
            {x["key"] for x in c.r["instances"][s.VM]["metadata"]["items"]}, set(s.BASE), "the key is off the server"
        )
        self.refused(c, "setup", says="setup runs once")
        code, out = go(c, "door")
        self.assertEqual(code, 0, out)
        self.assertEqual({x["key"] for x in c.r["instances"][s.VM]["metadata"]["items"]}, set(s.BASE))
        self.assertTrue(out.endswith("SIGNED OUT.\n"))
        c.dns = []
        self.assertEqual(go(c, "remove")[0], 0)

    def test_a_visit_needs_the_very_server_and_leaves_no_key(self):
        c = self.ready_to_set_up()
        self.assertEqual(go(c, "setup")[0], 0)
        vm = c.r["instances"][s.VM]
        good = copy.deepcopy(vm)
        for change in (
            {"id": "999"},
            {"status": "TERMINATED"},
            {"disks": []},
            {"metadata": {"items": good["metadata"]["items"] + [{"key": "startup-script", "value": "x"}]}},
            {"metadata": {"items": good["metadata"]["items"] + [{"key": "ssh-keys", "value": "eve:ssh-rsa x"}]}},
        ):
            vm.update(copy.deepcopy(change))
            self.refused(c, "door")
            vm.clear()
            vm.update(copy.deepcopy(good))
        vm["metadata"]["items"].append({"key": "ssh-keys", "value": s.USER + ":" + PUB})
        self.refused(c, "door", says="the server's keys are not as set")

    NO_KEY = set(s.BASE)

    def keys(self, c):
        return {x["key"] for x in c.r["instances"][s.VM]["metadata"]["items"]}

    def test_only_a_visit_that_ended_in_order_is_followed_by_another(self):
        """Whatever else happened, also when the program or its machine was gone at once: only removal is left."""
        c = self.ready_to_set_up()
        self.assertEqual(go(c, "setup")[0], 0)
        ready = copy.deepcopy({k: v for k, v in c.__dict__.items() if k != "children"})
        home = progress(c)

        class Killed(BaseException):
            pass

        def killed(line):
            if "add-metadata" in line:
                raise Killed

        cases = {
            "bad key": {"bad": {"pub": "ssh-rsa AAAA"}},
            "no host key": {"bad": {"hostkey": []}},
            "registration unclear": {"fail_after": "add-metadata"},
            "not taken off": {"fail": "remove-metadata"},
            "still accepted": {"lie": {"key stays": 1}},
            "interrupted at the end": {"cut": "remove-metadata", "cut_by": KeyboardInterrupt()},
            "connection lost": {"bad": {"exec bash -l": (255, "", "")}},
            "killed by a signal": {"bad": {"exec bash -l": (-9, "", "")}},
            "window closed": {"bad": {"exec bash -l": KeyboardInterrupt()}},
            "unexpected": {"bad": {"exec bash -l": OSError("secret detail")}},
        }
        for name, kw in cases.items():
            with self.subTest(name):
                c.__dict__.update({k: copy.deepcopy(v) for k, v in ready.items() if k not in ("home", "memory")})
                (c.home / "progress").write_text(json.dumps(home))
                c.__dict__.update(kw)
                code, out = go(c, "door")
                self.assertEqual((code, progress(c)["visit"], progress(c)["step"]), (1, "underway", "stopped"), out)
                self.assertNotIn("SIGNED OUT.\n", out.split("wait for the line SIGNED OUT.")[1])
                self.assertNotIn("secret detail", out)
                c.__dict__.update({"fail": None, "fail_after": None, "cut": None, "lie": {}, "bad": {}})
                n = len(c.ssh)
                for word in ("door", "setup", "create"):
                    self.refused(c, word)
                self.assertEqual(len(c.ssh), n)
                c.dns = []
                self.assertEqual(go(c, "remove")[0], 0)
        c = self.ready_to_set_up()
        self.assertEqual(go(c, "setup")[0], 0)
        c.hook = killed  # the machine is gone: nothing tidies up, a new one finds only the file
        with mock.patch.object(s, "forget_key", side_effect=Killed), self.assertRaises(Killed):
            go(c, "door")
        [shutil.rmtree(f) for f in c.memory.iterdir()]
        c.hook = None
        self.assertEqual((progress(c)["visit"], progress(c)["step"]), ("underway", "ready"))
        self.refused(c, "door", says="the relay is not ready, or an earlier visit did not end in order")
        self.refused(c, "setup")
        c = self.ready_to_set_up(fail="remove-metadata")
        code, out = go(c, "setup")
        self.assertEqual((code, progress(c)["step"], progress(c)["visit"]), (1, "stopped", "underway"))
        self.assertNotIn("READY.", out)

    def test_a_lost_record_proves_nothing(self):
        for there in (True, False):
            c = self.built()
            (c.home / "progress").unlink()
            c.r = c.r if there else {k: {} for k in c.r}
            out = self.refused(
                c, "remove", says="there is no record here of what was made. This has to be reconciled by hand"
            )
            self.assertIn("sign-in tunnel service: on", out)
            self.assertNotIn("REMOVED", out)
            self.assertEqual("nothing" in out.split("|")[0], not there)
        c = self.built()
        c.dns = [("8.8.8.99", 300)]
        self.refused(c, "remove", says=f"the DNS entry {s.NAME} leads to something else")
        c.dns = [(IP, 300)]
        for said, why in (("stop", "you stopped it"), ("", "the DNS entry is still there")):
            c.say["Now delete"] = said
            out = self.held(c, why)
        c.say = {}
        code, out = go(c, "remove")
        self.assertEqual(code, 0, out)
        c = Cloud(fail="networks create")
        make(c)
        c.dns = [(IP, 300)]
        self.refused(c, "remove", says=f"the DNS entry {s.NAME} leads to something else")

    def test_setup_does_not_begin_without_its_ground(self):
        for kw in (
            {"dns": []},
            {"dns": None},
            {"dns": [(IP, 300), ("8.8.8.11", 300)]},
            {"dns": [(IP, 3600)]},
            {"say": {"Part 1": "stop"}},
            *(
                {"say": {"The internet address": x}}
                for x in ("10.0.0.1", "", "8.8.8.8/0", "8.8.8.8; reboot", "2001:db8::1", "224.0.0.1")
            ),
        ):
            with self.subTest(kw):
                c = self.ready_to_set_up(**kw)
                self.refused(c, "setup")
                self.assertEqual(c.ssh, [])
                c.dns, c.say = [(IP, 300)], {}
                self.assertEqual(go(c, "setup")[0], 0, "and it can still be done")
        self.refused(Cloud(), "setup")
        self.refused(Cloud(), "door")
        self.refused(self.built(), "door", says="the relay is not ready")

    def test_a_release_is_named_in_full(self):
        ok = ["v1.2.3-rc.1", "a" * 40, "1" * 64, "2" * 64]
        self.assertEqual(s.release(*ok), dict(zip(s.FILES, ok[2:])))
        for i, bad in (
            (0, "main"),
            (0, "v1;x"),
            (0, "--help"),
            (1, "a" * 12),
            (1, "A" * 40),
            (2, "1" * 63),
            (3, "x" * 64),
            (3, "1" * 64),
        ):
            with self.subTest(i=i, bad=bad), self.assertRaises(s.Stop):
                s.release(*[bad if n == i else v for n, v in enumerate(ok)])
        for i in range(2, 4):
            c = self.ready_to_set_up()
            wrong = [*RELEASE]
            wrong[i] = "3" * 64
            code, out = go(c, "setup", *GIVEN, *wrong)
            self.assertEqual(code, 1)
            self.assertIn("something else than that release", out)
            self.assertNotIn("own-relay.py", "".join(x for x in c.ssh if "sudo" in x))

    def test_started_as_a_person_does_an_unexpected_error_shows_only_its_kind_and_place(self):
        """By a relative path, in its own process, with a home that isn't there and whose name is a secret."""
        folder = Path(tempfile.mkdtemp())
        shutil.copy(s.__file__, folder / "relay.py")
        done = subprocess.run(
            [sys.executable, "-I", "relay.py", "look", *GIVEN],
            cwd=folder,
            env={"PATH": "", "HOME": str(folder / "secret-name")},
            capture_output=True,
            text=True,
            timeout=60,
        )
        self.assertEqual((done.returncode, done.stderr), (1, ""))
        self.assertNotIn("secret-name", done.stdout)
        self.assertIn(done.stdout.splitlines()[-1], CODES)
        self.assertIn("an unexpected error, FileNotFoundError", done.stdout)

    def test_what_is_typed_is_exact_and_bound_to_what_was_begun(self):
        P, Z, N = GIVEN
        for given in (
            ("", Z, N),
            ("A", Z, N),
            (P + ";x", Z, N),
            (P, "", N),
            (P, "xx-test1", N),
            (P, "xx-test1-a --x", N),
            (P, Z, "example.org"),
            (P, Z, "Relay.example.org"),
            (P, Z, N + "."),
            (P, Z, "-x.example.org"),
            (P, Z, N + "/x"),
        ):
            with self.subTest(given):
                self.refused(Cloud(), "look", *given, says="that is not a")
        c = self.ready_to_set_up()
        for given in (("another-project", Z, N), (P, "xx-test1-b", N), (P, Z, "other.example.org")):
            for word in ("create", "door", "remove"):
                self.refused(
                    c, word, *given, says="the progress file can't be read, or is of another project, zone or name"
                )
            self.refused(c, "setup", *given, *RELEASE)

    def test_setup_stops_at_the_first_thing_that_is_not_right(self):
        for name, kw in {
            "stop typed": {"say": {"Part 2": "stop"}},
            "window closed": {"say": {"Part 3": KeyboardInterrupt()}},
            "no host key": {"bad": {"hostkey": []}},
            "other server": {"bad": {"boot_id": (255, "", "Host key verification failed.")}},
            "no sign-in": {"bad": {"boot_id": (255, "", "x")}},
            "not fresh": {"bad": {"os-release": (1, "", "")}},
            "another release": {"bad": {"sha256sum": (0, "x", "")}},
            "install fails": {"install": "echo 'own-relay: stopped: not from 8.8.4.4 0123456789abcdef'; exit 1"},
            "no second sign-in asked": {"install": "true"},
            "install never ends": {"install": "sleep 60", "limit": 1},
            "too much": {"install": "yes | head -c 3000000"},
            "firewall not confirmed": {"bad": {"confirm-firewall": (1, "", "")}},
            "let in from outside": {"front": 200},
            "no good certificate": {"front": 0},
            "let in from the server": {"bad": {"http_code": (0, "200", "")}},
            "no activation": {"bad": {"registration-activate": (1, "", "")}},
            "status": {"bad": {"own-relay.py status": (0, "own-relay: status: FAIL x\nown-relay: status: ok", "")}},
            "not CLEAN": {"last": "own-relay: uninvite --all: FAILED [relay-down]."},
            "an account": {"bad": {"accounts": (0, "own-relay: accounts: 1 in all", "")}},
            "sign-up on": {"bad": {"own-relay.py invites": (0, "own-relay: invites: registration on", "")}},
        }.items():
            with self.subTest(name):
                c = self.ready_to_set_up(**kw)
                real = s.talk
                quick = (lambda *a, **k: real(*a, **{**k, "limit": kw["limit"]})) if "limit" in kw else real
                with mock.patch.object(s, "talk", quick):
                    code, out = go(c, "setup")
                self.assertEqual(code, 1, out)
                self.assertIn("STOPPED: ", out)
                self.assertNotIn("READY.", out)
                self.assertEqual(
                    {x["key"] for x in c.r["instances"][s.VM]["metadata"]["items"]}, set(s.BASE), "no key left"
                )
                if name == "install fails":
                    self.assertIn("STOPPED: the installation: not from (left out) (left out)", out)
                n = len(c.ssh)
                self.refused(c, "setup")
                self.refused(c, "door")
                self.assertEqual(len(c.ssh), n, "nothing more on that server")
                c.dns = []
                self.assertEqual(go(c, "remove")[0], 0)

    def test_one_word_at_a_time(self):
        with s.alone(), self.assertRaisesRegex(s.Stop, "another tab"), s.alone():
            pass
        self.assertEqual(
            [
                go(Cloud(), *a)[0]
                for a in (
                    (),
                    ("look", *GIVEN, "x"),
                    ("setup", *GIVEN),
                    ("setup", *GIVEN, *RELEASE[:3]),
                    ("--help",),
                    ("rem",),
                )
            ],
            [2] * 6,
        )


class Names(unittest.TestCase):
    """The question to a name server, against a real local one that answers as told."""

    def asked(self, flags=0x8400, answers=((1, IP, 300),), twist=lambda a: a):
        real = socket.socket
        server = real(socket.AF_INET, socket.SOCK_DGRAM)
        server.bind(("127.0.0.1", 0))
        server.settimeout(5)

        def serve():
            with contextlib.suppress(OSError):
                while True:
                    q, who = server.recvfrom(4096)
                    a = q[:2] + struct.pack("!HHHHH", flags, 1, len(answers), 0, 0) + q[12:]
                    for kind, v, ttl in answers:
                        b = socket.inet_aton(v) if kind == 1 else b"\1x\0"
                        a += b"\xc0\x0c" + struct.pack("!HHIH", kind, 1, ttl, len(b)) + b
                    server.sendto(twist(a), who)

        class Local(real):
            def connect(self, where):
                assert where[1] == 53
                super().connect(server.getsockname())

            def settimeout(self, _):
                super().settimeout(0.3)

        x = threading.Thread(target=serve)
        x.start()
        try:
            with mock.patch.object(s.socket, "socket", Local):
                return s.ask("ignored")
        finally:
            server.settimeout(0.01)
            [q := real(socket.AF_INET, socket.SOCK_DGRAM), q.sendto(b"x" * 12, server.getsockname()), q.close()]
            x.join(1)
            server.close()

    def test_answers(self):
        self.assertEqual(self.asked(), [(IP, 300)])
        self.assertEqual(self.asked(0x8403, ()), [])
        self.assertEqual(self.asked(answers=()), [])
        self.assertEqual(self.asked(answers=((5, "", 60), (1, IP, 60))), [("another kind", 60), (IP, 60)])
        for kw in (
            {"flags": 0x8000},
            {"flags": 0x8600},
            {"flags": 0x8402},
            {"flags": 0x8405},
            {"flags": 0x0400},
            {"twist": lambda a: b"\0\0" + a[2:]},
            {"twist": lambda a: a[:-3]},
            {"twist": lambda a: a[:12] + b"\5other" + a[18:]},
            {"twist": lambda a: b""},
        ):
            with self.subTest(kw), self.assertRaises(s.Stop):
                self.asked(**kw)

    def test_all_name_servers_have_to_agree(self):
        for answers, ok in (([[], []], True), ([[(IP, 300)], []], False)):
            with mock.patch.object(
                s, "web", lambda n, k: ["a", "b"] if k == "NS" else ["192.0.2.1"]
            ), mock.patch.object(s, "ask", side_effect=answers):
                if ok:
                    self.assertEqual(s.entry(), [])
                else:
                    self.assertRaisesRegex(s.Stop, "don't agree", s.entry)
        with mock.patch.object(s, "web", lambda n, k: ["a"]):
            self.assertRaises(s.Stop, s.entry)


if __name__ == "__main__":
    unittest.main()
