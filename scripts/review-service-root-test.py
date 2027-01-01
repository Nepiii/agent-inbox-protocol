#!/usr/bin/env python3
"""Tests of scripts/review-service-root.sh in an isolated harness, as an ordinary user: no root,
no systemd, no network. Each case runs a copy whose constants (paths, owners, pins) point into a
throwaway folder, with fakes first on PATH: systemctl (a small state machine in a JSON file, with
injected faults), runuser and journalctl (the service's replies and audit lines, including the
shapes a false check would accept), id (root), and curl (synthetic files). Synthetic data only.
Run: python3 -I scripts/review-service-root-test.py
"""
import grp
import hashlib
import json
import os
import pwd
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ME = pwd.getpwuid(os.getuid()).pw_name
MY_GROUP = grp.getgrgid(os.getgid()).gr_name
CASES = []
FILES = {"aip-gh-review-service.py": b"#!/usr/bin/python3 -IS\n# synthetic service\n",
         "aip-gh-review.socket": b"[Socket]\n# synthetic socket\n",
         "aip-gh-review.service": b"[Service]\n# synthetic service unit\n"}
LAUNCHER = b"#!/usr/bin/python3\n# synthetic launcher\n"
READ_ONLY = "this service only reads (pr, checks); posting a status is not supported"

SYSTEMCTL = r'''#!/usr/bin/env python3
import json, os, socket, sys
state_path = os.environ["FAKE_STATE"]
st = json.load(open(state_path))
units, run_dir = st["units_dir"], st["run_dir"]
args = sys.argv[1:]
def save():
    json.dump(st, open(state_path, "w"))
def present(u):
    return os.path.exists(os.path.join(units, u))
def fail(op):
    if op in st.get("fail", []):
        sys.exit(1)
if args[:1] == ["show"]:
    fail("show")
    prop, unit = args[2], args[4]
    loaded = st["loaded"].get(unit, False)
    eff = {"DynamicUser": "yes", "NoNewPrivileges": "yes", "PrivateTmp": "yes",
           "ProtectSystem": "strict", "ProtectHome": "yes",
           "ExecStart": "{ path=%s ; argv[]=%s ; ignore_errors=no }" % (st["svc"], st["svc"]),
           "Listen": os.path.join(run_dir, "review.sock") + " (Stream)",
           "SocketGroup": st["builder"], "SocketMode": "0660", "Accept": "no"}
    eff.update(st.get("override", {}))
    if prop == "FragmentPath":
        print(os.path.join(units, unit) if loaded else "")
    elif prop == "DropInPaths":
        print(st.get("dropins", {}).get(unit, ""))
    elif prop == "SourcePath":
        print("")
    elif prop == "UnitFileState":
        if not loaded:
            print(st.get("filestate", {}).get(unit, ""))
        elif unit.endswith(".service"):
            print(st.get("filestate", {}).get(unit, "static"))
        else:
            print(st.get("filestate", {}).get(unit, "enabled" if st["enabled"] else "disabled"))
    elif prop == "ActiveState":
        print(st["active"].get(unit, "inactive"))
    else:
        print(eff.get(prop, ""))
elif args == ["daemon-reload"]:
    fail("daemon-reload")
    st["reloads"] = st.get("reloads", 0) + 1
    st["loaded"] = {u: present(u) for u in ("aip-gh-review.socket", "aip-gh-review.service")}
    save()
elif args[:1] in (["enable"], ["disable"]):
    fail(args[0])
    st["enabled"] = args[0] == "enable"
    st.setdefault("log", []).append(" ".join(args))
    save()
elif args[:1] == ["start"]:
    fail("start")
    os.makedirs(run_dir, exist_ok=True)
    os.chmod(run_dir, 0o755)
    path = os.path.join(run_dir, "review.sock")
    if not os.path.exists(path):
        s = socket.socket(socket.AF_UNIX)
        s.bind(path)
        s.close()
    os.chmod(path, 0o660)
    st["active"][args[1]] = "active"
    st.setdefault("log", []).append(" ".join(args))
    save()
elif args[:1] == ["stop"]:
    fail("stop")
    for u in args[1:]:
        if not st["loaded"].get(u):
            sys.exit(5)
    for u in args[1:]:
        st["active"][u] = "inactive"
        if u.endswith(".socket"):
            p = os.path.join(run_dir, "review.sock")
            if os.path.exists(p):
                os.unlink(p)
    st.setdefault("log", []).append(" ".join(args))
    save()
else:
    sys.exit(9)
'''

# Fake runuser: answers as the service would, by the request's argv, and writes the audit line
# for its own PID; FAKE_SERVICE chooses a faulty shape.
RUNUSER = r'''#!/usr/bin/env python3
import json, os, sys
argv = sys.argv[sys.argv.index("--") + 1:]
req = argv[5:]
mode = os.environ.get("FAKE_SERVICE", "good")
pid, uid = os.getpid(), int(os.environ["FAKE_UID"])
op = req[0]
if op == "pr":
    reply, audit = {"number": int(req[1]), "head_sha": os.environ["FAKE_HEAD"], "state": "closed"}, \
        {"pid": pid, "uid": uid, "op": "pr", "args": req[1:], "outcome": "done"}
elif op == "checks":
    reply, audit = {"sha": req[1], "statuses": [], "check_runs": [{"name": "ci"}]}, \
        {"pid": pid, "uid": uid, "op": "checks", "args": req[1:], "outcome": "done"}
else:
    ro = os.environ["FAKE_READ_ONLY"]
    reply, audit = {"refused": ro}, {"pid": pid, "uid": uid, "op": "post", "args": req[1:],
                                     "outcome": "refused: " + ro}
    if mode == "post-parse-refused":
        msg = "not one of: pr <number>, checks <sha>, post <number> <sha> <state> <review-row>"
        reply, audit = {"refused": msg}, {"pid": pid, "uid": uid, "outcome": "refused: " + msg}
lines = []
if not (mode == "no-post-audit" and op == "post"):
    lines.append(audit)
if mode == "unrelated-refused" and op == "checks":
    lines.append({"pid": pid + 100000, "uid": uid, "op": "checks", "args": ["0" * 40],
                  "outcome": "refused: something"})
if mode == "wrong-uid" and op == "pr":
    lines[0]["uid"] = uid + 1
with open(os.environ["FAKE_JOURNAL"], "a") as j:
    for a in lines:
        j.write("aip-gh-review-service: " + json.dumps(a, sort_keys=True) + "\n")
print(pid, json.dumps(reply, sort_keys=True))
'''

JOURNALCTL = r'''#!/usr/bin/env python3
import os, sys
lines = open(os.environ["FAKE_JOURNAL"]).read().splitlines() if os.path.exists(os.environ["FAKE_JOURNAL"]) else []
a = sys.argv[1:]
mode = os.environ.get("FAKE_JOURNALCTL", "good")
if "--show-cursor" in a:
    if mode != "no-cursor":
        print("synthetic last line")
        print("-- cursor: %d" % len(lines))
    if mode == "cursor-exit-1":
        sys.exit(1)
elif "--after-cursor" in a:
    if mode == "export-fails":
        sys.exit(1)
    for line in lines[int(a[a.index("--after-cursor") + 1]):]:
        print(line)
else:
    for line in lines:
        print(line)
'''


def sha(b):
    return hashlib.sha256(b).hexdigest()


def write_exec(path, text):
    path.write_text(text)
    path.chmod(0o755)


class Case:
    def __init__(self):
        self.root = Path(tempfile.mkdtemp(prefix="aip-rsvc-"))
        CASES.append(self.root)
        r = self.root
        self.bin, self.fix, self.units, self.lbin = r / "bin", r / "fixtures", r / "units", r / "localbin"
        self.run_dir, self.record_dir, self.work = r / "run" / "aip-github", r / "lib" / "rec", r / "work"
        for d in (self.bin, self.fix, self.units, self.lbin, r / "run", r / "lib", self.work):
            d.mkdir(parents=True)
        for d in (self.units, self.lbin):
            d.chmod(0o755)
        for name, data in FILES.items():
            (self.fix / name).write_bytes(data)
        self.launcher = self.lbin / "aip-gh-review"
        self.launcher.write_bytes(LAUNCHER)
        self.launcher.chmod(0o755)
        self.svc = self.lbin / "aip-gh-review-service"
        self.journal = r / "journal"
        self.state = {"units_dir": str(self.units), "run_dir": str(self.run_dir), "svc": str(self.svc),
                      "builder": MY_GROUP, "loaded": {}, "enabled": False, "active": {}}
        self.save()
        text = (HERE / "review-service-root.sh").read_text()
        repl = {"OWNER": ME, "GROUP": MY_GROUP, "BUILDER": MY_GROUP, "LAUNCHER": str(self.launcher),
                "SVC": str(self.svc), "UNITS": str(self.units), "RUN_DIR": str(self.run_dir),
                "RECORD_DIR": str(self.record_dir), "WORK_PARENT": str(self.work),
                "LAUNCHER_SHA": sha(LAUNCHER), "SVC_SHA": sha(FILES["aip-gh-review-service.py"]),
                "SOCKET_SHA": sha(FILES["aip-gh-review.socket"]),
                "SERVICE_SHA": sha(FILES["aip-gh-review.service"])}
        for key, value in repl.items():
            text, n = re.subn(rf"^{key}='[^']*'$", f"{key}='{value}'", text, flags=re.M)
            assert n == 1, key
        self.script = r / "review-service-root.sh"
        self.script.write_text(text)
        write_exec(self.bin / "systemctl", SYSTEMCTL)
        write_exec(self.bin / "runuser", RUNUSER)
        write_exec(self.bin / "journalctl", JOURNALCTL)
        write_exec(self.bin / "id", "#!/bin/sh\nif [ \"$#\" = 1 ]; then echo 0; else echo 1103; fi\n")
        write_exec(self.bin / "curl", "#!/bin/sh\ncase \"$*\" in *rate_limit) printf '{\"resources\": {\"core\":"
                   " {\"remaining\": %s, \"reset\": %s}}}' \"$FAKE_LEFT\" \"$(( $(date +%s) + FAKE_RESET ))\"; exit 0;; esac\n"
                   "out=''; url=''\nwhile [ $# -gt 0 ]; do case \"$1\" in"
                   " -o) out=$2; shift 2;; --proto|--proto-redir) shift 2;; -*) shift;; *) url=$1; shift;;"
                   " esac; done\nf=\"$FIX/${url##*/}\"; [ -f \"$f\" ] || exit 22; cp \"$f\" \"$out\"\n")

    def save(self):
        (self.root / "state.json").write_text(json.dumps(self.state))

    def load(self):
        self.state = json.loads((self.root / "state.json").read_text())
        return self.state

    def run(self, cmd, service="good", left=60, reset=600, journal="good"):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "FAKE_STATE": str(self.root / "state.json"),
               "FIX": str(self.fix), "FAKE_JOURNAL": str(self.journal), "FAKE_SERVICE": service,
               "FAKE_UID": "1103", "FAKE_HEAD": "5d309d2df0cb7f322ccea40cf78898752c551d2f",
               "FAKE_READ_ONLY": READ_ONLY, "FAKE_LEFT": str(left), "FAKE_RESET": str(reset),
               "FAKE_JOURNALCTL": journal, "LC_ALL": "C.UTF-8"}
        return subprocess.run(["sh", str(self.script), cmd], env=env, capture_output=True, text=True, timeout=60)

    def targets(self):
        return [self.svc, self.units / "aip-gh-review.socket", self.units / "aip-gh-review.service"]

    def adopt_all(self):
        for name, path, mode in (("aip-gh-review-service.py", self.svc, 0o755),
                                 ("aip-gh-review.socket", self.units / "aip-gh-review.socket", 0o644),
                                 ("aip-gh-review.service", self.units / "aip-gh-review.service", 0o644)):
            path.write_bytes(FILES[name])
            path.chmod(mode)
        self.state["loaded"] = {"aip-gh-review.socket": True, "aip-gh-review.service": True}
        self.save()


def tearDownModule():
    for root in CASES:
        shutil.rmtree(root, ignore_errors=True)


def make_socket(c):
    import socket
    c.run_dir.mkdir()
    c.run_dir.chmod(0o755)
    sk = socket.socket(socket.AF_UNIX)
    sk.bind(str(c.run_dir / "review.sock"))
    sk.close()
    (c.run_dir / "review.sock").chmod(0o660)


class Run(unittest.TestCase):
    def test_install_check_then_deliberate_rollback(self):
        c = Case()
        r = c.run("run")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("effective configuration: ok", r.stdout)
        self.assertIn("post: reply ok, audit ok", r.stdout)
        self.assertIn("run: installed and checked", r.stdout)
        self.assertTrue(all(p.exists() for p in c.targets()))
        self.assertEqual(sorted(x.name for x in c.units.iterdir()),
                         ["aip-gh-review.service", "aip-gh-review.socket"])
        self.assertEqual(c.run("check").returncode, 0)
        r = c.run("rollback")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(any(p.exists() for p in c.targets()))
        st = c.load()
        self.assertFalse(st["enabled"])
        self.assertEqual(st["active"]["aip-gh-review.socket"], "inactive")
        self.assertFalse((c.record_dir / "record").exists())
        self.assertEqual(list(c.work.iterdir()), [])

    def test_a_second_run_never_undoes_the_first(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        r = c.run("run")
        self.assertEqual(r.returncode, 1)
        self.assertIn("exists from an earlier run: nothing was changed", r.stderr)
        self.assertNotIn("rolling back", r.stdout)
        self.assertTrue(all(p.exists() for p in c.targets()))
        self.assertEqual(c.load()["active"]["aip-gh-review.socket"], "active")

    def test_a_failed_start_rolls_back_this_run(self):
        c = Case()
        c.state["fail"] = ["start"]
        c.save()
        r = c.run("run")
        self.assertEqual(r.returncode, 1)
        self.assertIn("rolling back what this run changed", r.stdout)
        self.assertFalse(any(p.exists() for p in c.targets()))
        self.assertFalse(c.load()["enabled"])
        self.assertFalse((c.record_dir / "record").exists())
        self.assertEqual([x.name for x in c.units.iterdir()], [])

    def test_a_wrong_effective_setting_stops_before_start_and_rolls_back(self):
        c = Case()
        c.state["override"] = {"ProtectHome": "no"}
        c.save()
        r = c.run("run")
        self.assertIn("ProtectHome=yes is not set", r.stderr)
        self.assertNotIn("start aip-gh-review.socket", c.load().get("log", []))
        self.assertFalse(any(p.exists() for p in c.targets()))

    def test_a_failed_check_rolls_back_this_run(self):
        c = Case()
        r = c.run("run", service="no-post-audit")
        self.assertEqual(r.returncode, 1)
        self.assertIn("post: reply ok, audit FAILED", r.stdout)
        self.assertIn("rolling back what this run changed", r.stdout)
        self.assertFalse(any(p.exists() for p in c.targets()))

    def test_adopted_resources_are_left_as_they_were(self):
        c = Case()
        c.adopt_all()
        c.state.update(enabled=True,
                       active={"aip-gh-review.socket": "active", "aip-gh-review.service": "active"})
        c.save()
        make_socket(c)
        r = c.run("run")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(c.load().get("log", []), [])
        r = c.run("rollback")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("kept: aip-gh-review.service (active before)", r.stdout)
        self.assertTrue(all(p.exists() for p in c.targets()))
        st = c.load()
        self.assertTrue(st["enabled"])
        self.assertEqual(st["active"]["aip-gh-review.service"], "active")

    def test_another_run_holds_the_lock(self):
        c = Case()
        c.record_dir.mkdir(mode=0o700)
        (c.record_dir / "lock").touch(mode=0o600)
        holder = subprocess.Popen(["flock", str(c.record_dir / "lock"), "sleep", "5"])
        try:
            import time
            time.sleep(0.3)
            for cmd in ("run", "check", "rollback"):
                r = c.run(cmd)
                self.assertIn("holds the lock", r.stderr, cmd)
            self.assertFalse(any(p.exists() for p in c.targets()))
        finally:
            holder.kill()
            holder.wait()


class RefusesBeforeAnyChange(unittest.TestCase):
    def refused(self, c, words):
        r = c.run("run")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn(words, r.stderr)
        self.assertNotIn("rolling back", r.stdout)
        self.assertFalse((c.record_dir / "record").exists())
        self.assertEqual(c.load().get("log", []), [])
        return r

    def test_an_unsupported_unit_state(self):
        c = Case()
        c.state["filestate"] = {"aip-gh-review.socket": "masked", "aip-gh-review.service": "masked"}
        c.save()
        self.refused(c, "unsupported unit file states")
        self.assertFalse(c.svc.exists())

    def test_a_systemd_query_that_fails(self):
        c = Case()
        c.state["fail"] = ["show"]
        c.save()
        self.refused(c, "systemd did not answer")

    def test_a_service_active_without_its_socket(self):
        c = Case()
        c.adopt_all()
        c.state["active"] = {"aip-gh-review.service": "active"}
        c.save()
        self.refused(c, "unsupported states")

    def test_a_drop_in(self):
        c = Case()
        c.state["dropins"] = {"aip-gh-review.service": "/etc/systemd/system/service.d/10-x.conf"}
        c.save()
        self.refused(c, "has drop-ins")

    def test_a_different_existing_file(self):
        c = Case()
        (c.units / "aip-gh-review.service").write_bytes(b"[Service]\nExecStart=/bin/other\n")
        self.refused(c, "is not the pinned file")
        self.assertEqual((c.units / "aip-gh-review.service").read_bytes(),
                         b"[Service]\nExecStart=/bin/other\n")

    def test_a_folder_at_a_target(self):
        c = Case()
        (c.units / "aip-gh-review.service").mkdir()
        self.refused(c, "is not the pinned file")
        self.assertEqual(list((c.units / "aip-gh-review.service").iterdir()), [])

    def test_a_changed_launcher(self):
        c = Case()
        c.launcher.write_bytes(b"#!/bin/sh\n")
        self.refused(c, "is not the reviewed launcher")

    def test_a_linked_record(self):
        c = Case()
        c.record_dir.mkdir(mode=0o700)
        (c.root / "elsewhere").write_text("")
        (c.record_dir / "record").symlink_to(c.root / "elsewhere")
        r = c.run("run")
        self.assertEqual(r.returncode, 1)
        self.assertIn("is not a", r.stderr)
        self.assertEqual((c.root / "elsewhere").read_text(), "")

    def test_a_linked_runtime_folder(self):
        c = Case()
        (c.root / "elsewhere").mkdir()
        c.run_dir.symlink_to(c.root / "elsewhere")
        self.refused(c, "is not a real")


class Placement(unittest.TestCase):
    def test_a_folder_appearing_at_the_target_gets_no_child(self):
        """Between the plan and the link a folder appears at a target: ln -T refuses, nothing is put
        inside it, the run's own temporary file is removed, and the run rolls back."""
        c = Case()
        target = c.units / "aip-gh-review.socket"
        write_exec(c.bin / "chmod", "#!/bin/sh\ncase \"$2\" in *aip-gh-review.socket.aip-new.*) mkdir -p \"%s\";; esac\n"
                   "exec /bin/chmod \"$@\"\n" % target)
        r = c.run("run")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("could not be placed", r.stderr)
        self.assertTrue(target.is_dir())
        self.assertEqual(list(target.iterdir()), [])
        self.assertEqual([x.name for x in c.units.iterdir()], ["aip-gh-review.socket"])

    def test_a_failure_before_the_units_are_loaded_removes_what_was_placed(self):
        """The executable is placed, then placing the socket unit fails: the run rolls back without
        stopping anything (nothing could have started), and removes the executable it placed."""
        c = Case()
        write_exec(c.bin / "chmod", "#!/bin/sh\ncase \"$2\" in *aip-gh-review.socket.aip-new.*) exit 1;; esac\n"
                   "exec /bin/chmod \"$@\"\n")
        r = c.run("run")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("could not set", r.stderr)
        self.assertIn("that run never reached a step that could start it", r.stdout)
        self.assertNotIn("stop", " ".join(c.load().get("log", [])))
        self.assertFalse(c.svc.exists())
        self.assertEqual([x.name for x in c.units.iterdir()], [])
        self.assertFalse((c.record_dir / "record").exists())

    def test_a_record_not_written_by_this_script_is_refused(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        rec = c.record_dir / "record"
        rec.write_text(rec.read_text() + "adding /etc/passwd /etc/passwd.aip-new.AAAAAA\n")
        r = c.run("rollback")
        self.assertEqual(r.returncode, 1)
        self.assertIn("not one this script writes", r.stderr)
        self.assertTrue(all(p.exists() for p in c.targets()))

    def test_changes_recorded_without_their_baseline_keep_the_record(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        rec = c.record_dir / "record"
        rec.write_text("".join(l for l in rec.read_text().splitlines(True) if not l.startswith("baseline ")))
        r = c.run("rollback")
        self.assertEqual(r.returncode, 1)
        self.assertIn("not one this script writes", r.stderr)
        self.assertTrue(rec.exists())
        self.assertTrue(all(p.exists() for p in c.targets()))

    def test_inconsistent_phases_keep_the_record(self):
        for what, edit in (
                ("a duplicate baseline", lambda t: t.replace("\n", "\n" + t.splitlines()[1] + "\n", 1)),
                ("a second start", lambda t: t + "starting the socket\n"),
                ("a placement without its adding", lambda t: "".join(
                    l for l in t.splitlines(True) if not l.startswith("adding "))),
                ("a start the baseline rules out", lambda t: t.replace("socket=none/inactive", "socket=enabled/active")
                 .replace("service=none/inactive", "service=static/inactive"))):
            with self.subTest(what):
                c = Case()
                self.assertEqual(c.run("run").returncode, 0)
                rec = c.record_dir / "record"
                rec.write_text(edit(rec.read_text()))
                r = c.run("rollback")
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertTrue(rec.exists())
                self.assertTrue(all(p.exists() for p in c.targets()))

    def test_other_separators_or_no_final_newline_keep_everything(self):
        for what, edit in (("CR separators", lambda b: b.replace(b"\n", b"\r")),
                           ("CRLF separators", lambda b: b.replace(b"\n", b"\r\n")),
                           ("no final newline", lambda b: b[:-1]),
                           ("an empty line", lambda b: b + b"\n"),
                           ("a NUL byte", lambda b: b.replace(b"\n", b"\0\n", 1))):
            with self.subTest(what):
                c = Case()
                self.assertEqual(c.run("run").returncode, 0)
                rec = c.record_dir / "record"
                data = edit(rec.read_bytes())
                rec.write_bytes(data)
                r = c.run("rollback")
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn("not one this script writes", r.stderr)
                self.assertEqual(rec.read_bytes(), data)
                self.assertTrue(all(p.exists() for p in c.targets()))
                self.assertEqual(c.load()["active"]["aip-gh-review.socket"], "active")

    def test_a_run_identifier_alone_is_a_clean_prefix(self):
        c = Case()
        c.record_dir.mkdir(mode=0o700)
        rec = c.record_dir / "record"
        rec.write_text("run 20261212T090000Z-1234\n")
        rec.chmod(0o600)
        r = c.run("rollback")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("the record shows no change", r.stdout)
        self.assertFalse(rec.exists())

    def test_a_baseline_install_would_not_accept_is_refused(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        rec = c.record_dir / "record"
        rec.write_text(rec.read_text().replace("service=none/inactive", "service=none/active"))
        r = c.run("rollback")
        self.assertIn("not one this script writes", r.stderr)

    def test_a_file_changed_after_install_is_kept_with_the_record(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        (c.units / "aip-gh-review.service").write_bytes(b"[Service]\n# someone else\n")
        r = c.run("rollback")
        self.assertEqual(r.returncode, 1)
        self.assertIn("not provably the file that run placed", r.stdout)
        self.assertTrue((c.units / "aip-gh-review.service").exists())
        self.assertTrue((c.record_dir / "record").exists())

    def test_identical_bytes_under_another_identity_are_kept(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        unit = c.units / "aip-gh-review.service"
        data = unit.read_bytes()
        unit.unlink()
        unit.write_bytes(data)
        unit.chmod(0o644)
        r = c.run("rollback")
        self.assertEqual(r.returncode, 1)
        self.assertTrue(unit.exists())

    def test_no_record_changes_nothing(self):
        c = Case()
        c.adopt_all()
        r = c.run("rollback")
        self.assertEqual(r.returncode, 0)
        self.assertIn("nothing was changed", r.stdout)
        self.assertTrue(all(p.exists() for p in c.targets()))


class Check(unittest.TestCase):
    def installed(self):
        c = Case()
        self.assertEqual(c.run("run").returncode, 0)
        return c

    def failed(self, **kw):
        c = self.installed()
        r = c.run("check", **kw)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertTrue(all(p.exists() for p in c.targets()), "a stand-alone check changes nothing")
        return r

    def test_an_unrelated_refused_line_does_not_stand_in_for_the_post(self):
        self.assertIn("post: reply ok, audit FAILED", self.failed(service="no-post-audit").stdout)

    def test_a_post_refused_for_another_reason(self):
        self.assertIn("post: reply FAILED, audit FAILED", self.failed(service="post-parse-refused").stdout)

    def test_a_line_from_another_uid(self):
        self.assertIn("pr: reply ok, audit FAILED", self.failed(service="wrong-uid").stdout)

    def test_no_journal_cursor(self):
        self.assertIn("the journal gave no single cursor", self.failed(journal="no-cursor").stderr)

    def test_a_cursor_command_that_fails_after_printing_one(self):
        self.assertIn("could not read the journal's cursor", self.failed(journal="cursor-exit-1").stderr)

    def test_a_failed_journal_read(self):
        self.assertIn("could not read the service's journal", self.failed(journal="export-fails").stderr)

    def test_other_traffic_does_not_matter(self):
        c = self.installed()
        self.assertEqual(c.run("check", service="unrelated-refused").returncode, 0)

    def test_an_implausible_limit_answer_stops_before_reading(self):
        r = self.failed(left=0, reset=90000)
        self.assertIn("limit answer is not as expected", r.stderr)

    def test_a_soon_reset_read_limit_is_waited_for(self):
        c = self.installed()
        r = c.run("check", left=1, reset=0)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("waiting 2 seconds", r.stdout)

    def test_check_needs_a_completed_install(self):
        r = Case().run("check")
        self.assertIn("no completed install is recorded", r.stderr)


if __name__ == "__main__":
    unittest.main()
