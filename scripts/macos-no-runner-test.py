"""Tests of .github/workflows/macos-no-runner.yml and macos-no-runner-wait.yml (Decision 012):
the script that both jobs of the first run, taken from the workflow file itself, against a local
stand-in for GitHub's API that serves synthetic records shaped like the API's. Nothing here
reaches GitHub.

Run: python3 -I scripts/macos-no-runner-test.py
"""
import concurrent.futures
import copy
import http.server
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
FILES = ROOT / ".github/workflows"
WORKFLOW = (FILES / "macos-no-runner.yml").read_text()
WAITING = (FILES / "macos-no-runner-wait.yml").read_text()
REPO = "example-owner/example-repo"
BASE = f"/repos/{REPO}/actions"
RUN, WAIT = 1000001, 2000002
IDS = {"macos.yml": 4242, "release.yml": 4343, "macos-no-runner-wait.yml": 4444}
TAG, COMMIT, TAG_OBJECT, OTHER = "v0.1.2", "c" * 40, "d" * 40, "e" * 40
BOT, PERSON = "github-actions[bot]", "a-person"
MINUTE = 60


# Before the script: its clock is the real one, and what a file says, in seconds.
CLOCK = "import os, time\nreal = time.time\ntime.time = lambda: real() + float(open(os.environ['CLOCK']).read())\n"


def script():
    """The script between `<<'POLICY'` and its closing line, as the shell gives it."""
    start = WORKFLOW.index("<<'POLICY'\n") + len("<<'POLICY'\n")
    return textwrap.dedent(WORKFLOW[start:WORKFLOW.index("\n          POLICY\n", start)]) + "\n"


def ago(seconds):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - seconds))


def job(name, conclusion="success", **changes):
    ran = conclusion in ("success", "failure")
    return {"name": name, "status": "completed", "conclusion": conclusion, "completed_at": ago(41 * MINUTE),
            "runner_id": 7 if ran else None, "runner_name": "GitHub Actions 7" if ran else None,
            "steps": [{"name": "x"}] if ran else [], **changes}


def lost(name, **changes):
    """A job that got no runner, as GitHub gave it on 2026-12-10, 12-22 and 12-24."""
    return job(name, "cancelled", **{"runner_id": 0, "runner_name": "", **changes})


MAC = "macos (owner program for Apple silicon, built and tested)"
RELEASE_MAC = "macos arm64 (tests, release build, checks, tar)"
RELEASE_JOB = "release (checksums, provenance attestation, draft release)"
DRAFT_MAC = "draft check on hosted macOS (the draft's Mac program starts)"


def release_jobs(macos=None, release=None):
    """The jobs of a release run whose macOS job got no runner."""
    return [job("plan (exact commit; tag checks)"), job("linux x86_64 (tests, release build, checks, tar)"),
            job("linux x86_64 static musl (tests, release build, checks, tar)"),
            job("linux aarch64 (tests, release build, checks, tar)"),
            {**lost(RELEASE_MAC), **(macos or {})}, {**job(RELEASE_JOB, "skipped"), **(release or {})},
            job("dry run (nothing uploaded, attested or released)", "skipped"), job(DRAFT_MAC, "skipped")]


def record(file, **changes):
    return {"id": RUN, "run_attempt": 1, "status": "completed", "conclusion": "failure", "event": "push",
            "head_branch": "main", "head_sha": COMMIT, "path": ".github/workflows/" + file, "workflow_id": IDS[file],
            "created_at": ago(90 * MINUTE), "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO}, **changes}


class World:
    """What GitHub would answer: one run, its attempts, the wait for it, and the refs."""

    def __init__(self, file="release.yml", name=TAG, attempts=(PERSON,), jobs=None, run=None, ref=None, target=None,
                 earlier=None, wait=None, wait_jobs=None, trigger=None, page_size=100, count=lambda page, real: real, put=None):
        self.release = file == "release.yml"
        self.page_size, self.count, self.log, self.after = page_size, count, [], None
        self.attempt = len(attempts)
        self.trigger = trigger or (str(WAIT) if self.release else str(RUN), "1" if self.release else str(self.attempt))
        if jobs is None:
            jobs = release_jobs() if self.release else [lost(MAC)]
        self.answers = {f"{BASE}/workflows/{f}": {"id": i, "path": ".github/workflows/" + f} for f, i in IDS.items()}
        self.answers[f"{BASE}/runs/{RUN}"] = record(file, **{"head_branch": name, "run_attempt": self.attempt, **(run or {})})
        self.answers[f"{BASE}/runs/{WAIT}"] = record("macos-no-runner-wait.yml", **{
            "id": WAIT, "event": "workflow_run", "conclusion": "success", "display_title": f"release run {RUN}", **(wait or {})})
        self.jobs = {(RUN, n): release_jobs() for n in range(1, self.attempt)}
        self.jobs.update({(RUN, n): listed for n, listed in (earlier or {}).items()})
        self.jobs[RUN, self.attempt] = jobs
        self.jobs[WAIT, 1] = [job(f"wait (after attempt {self.attempt})")] if wait_jobs is None else wait_jobs
        for n, who in enumerate(attempts, 1):
            self.answers[f"{BASE}/runs/{RUN}/attempts/{n}"] = {
                "id": RUN, "run_attempt": n, "triggering_actor": who if who is None else {"login": who}}
        refs = f"/repos/{REPO}/git/ref/"
        tagged = {"ref": "refs/tags/" + str(name), "object": {"type": "tag", "sha": TAG_OBJECT}}
        main = {"ref": "refs/heads/main", "object": {"type": "commit", "sha": COMMIT}}
        self.answers[refs + "heads/main"] = {**main, **((ref or {}) if name == "main" else {})}
        if name != "main":
            self.answers[refs + f"tags/{name}"] = {**tagged, **(ref or {})}
        self.answers[f"/repos/{REPO}/git/tags/{TAG_OBJECT}"] = {"object": {"type": "commit", "sha": COMMIT, **(target or {})}}
        for path, changes in (put or {}).items():
            self.answers[path].update(changes)

    def get(self, full):
        path, _, query = full.partition("?")
        found = re.fullmatch(re.escape(BASE) + r"/runs/([0-9]+)/attempts/([0-9]+)/jobs", path)
        if not found:
            return copy.deepcopy(self.answers.get(path))
        jobs = self.jobs.get((int(found[1]), int(found[2])))
        if jobs is None:
            return None
        page = int(dict(p.split("=") for p in query.split("&"))["page"])
        batch = jobs[(page - 1) * self.page_size:page * self.page_size] if self.page_size else jobs
        count = self.count(page, len(jobs))
        return {"jobs": batch, **({} if count is None else {"total_count": count})}

    def __enter__(self):
        world = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def answer(self, status, body):
                data = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                world.log.append(("GET", self.path))
                body = world.get(self.path)
                if world.after:
                    world.after(self.path)
                self.answer(404 if body is None else 200, body or {"message": "Not Found"})

            def do_POST(self):
                world.log.append(("POST", self.path))
                self.answer(201 if self.path == f"{BASE}/runs/{RUN}/rerun-failed-jobs" else 404, {})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()

    def execute(self, ask, switch, agreed=""):
        self.log.clear()
        with tempfile.TemporaryDirectory() as tmp:
            out, summary = pathlib.Path(tmp, "out"), pathlib.Path(tmp, "summary")
            out.touch()
            self.clock = pathlib.Path(tmp, "clock")
            self.clock.write_text("0")
            env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "GH_TOKEN": "synthetic-token", "REPO": REPO,
                   "GITHUB_API_URL": f"http://127.0.0.1:{self.server.server_address[1]}",
                   "GITHUB_OUTPUT": str(out), "GITHUB_STEP_SUMMARY": str(summary), "SWITCH": switch,
                   "TRIGGER_ID": self.trigger[0], "TRIGGER_ATTEMPT": self.trigger[1], "ASK": ask, "AGREED": agreed, "CLOCK": str(self.clock)}
            r = subprocess.run([sys.executable, "-I", "-"], input=CLOCK + script(), text=True, env=env, capture_output=True, timeout=60)
            outputs = dict(line.split("=", 1) for line in out.read_text().splitlines())
        return r, outputs


def posts(world):
    return [path for method, path in world.log if method == "POST"]


class Cases(unittest.TestCase):
    def decide(self, world, switch="on"):
        with world:
            r, outputs = world.execute("no", switch)
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        self.assertEqual(posts(world), [], "the deciding job made a request that writes")
        self.assertEqual(set(outputs), {"authorized", "agreed"})
        if switch == "on":
            self.assertEqual(outputs["authorized"], "true" if outputs["agreed"] else "false")
        return bool(outputs["agreed"]), r.stdout, outputs

    def every(self, cases, expected):
        """{case: (World's arguments, words the reason must hold)}, a few at a time."""
        def one(item):
            arguments, words = item[1]
            return item[0], words, self.decide(World(**arguments))
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            for case, words, (eligible, text, _) in pool.map(one, cases.items()):
                self.assertEqual(eligible, expected, f"{case}: {text}")
                self.assertIn(words, text, case)


class Decide(Cases):
    def test_what_is_eligible(self):
        many = [lost(MAC)] + [job(f"other {n}", "skipped" if n % 2 else "success") for n in range(5)]
        self.every({
            "a pull request": ({"file": "macos.yml", "name": "some-branch", "run": {"event": "pull_request"}}, "0 of 2 retries used"),
            "a push to main": ({"file": "macos.yml", "name": "main"}, "0 of 2 retries used"),
            "its second attempt": ({"file": "macos.yml", "name": "main", "attempts": (PERSON, BOT)}, "1 of 2 retries used"),
            "a run that ended as cancelled, of macos.yml": ({"file": "macos.yml", "name": "main", "run": {"conclusion": "cancelled"}}, ""),
            "other jobs, read over three pages": ({"file": "macos.yml", "name": "main", "jobs": many, "page_size": 2}, ""),
            "a version tag's release": ({}, "0 of 8 retries used"),
            "a candidate's": ({"name": "v0.2.0-rc.1"}, "0 of 8 retries used"),
            "a dry run on main": ({"name": "main"}, "0 of 8 retries used"),
        }, True)

    def test_what_is_agreed_on_is_the_run_the_attempt_the_commit_and_the_tag_object(self):
        _, _, outputs = self.decide(World(attempts=(PERSON, BOT)))
        whole = {"run": RUN, "attempt": 2, "commit": COMMIT, "tag_object": TAG_OBJECT}
        agreed = json.loads(outputs["agreed"])
        self.assertAlmostEqual(agreed.pop("deadline"), time.time() + (8 * 60 - 90) * MINUTE, delta=30)
        self.assertEqual(agreed, whole)
        _, _, outputs = self.decide(World(name="main"))
        self.assertEqual({k: v for k, v in json.loads(outputs["agreed"]).items() if k != "deadline"}, {**whole, "attempt": 1, "tag_object": ""})
        _, _, outputs = self.decide(World(file="macos.yml", name="main"))
        self.assertEqual(json.loads(outputs["agreed"]), {"run": RUN, "attempt": 1, "commit": "", "tag_object": "", "deadline": 0})

    def test_the_switch_is_on_only_when_it_is_exactly_on(self):
        for value in ("on", "", "On", "ON", "true", "on "):
            eligible, text, outputs = self.decide(World(), switch=value)
            self.assertTrue(eligible)
            self.assertEqual(outputs["authorized"], "true" if value == "on" else "false", value)
            self.assertIn("a retry is asked for (retry switch on)" if value == "on" else "a person should re-run its failed jobs (retry switch off)", text)

    def test_macos_runs_that_are_not_retried(self):
        pull = {"file": "macos.yml", "name": "some-branch", "run": {"event": "pull_request"}}
        main = {"file": "macos.yml", "name": "main"}
        self.every({
            "the third attempt": ({**main, "attempts": (PERSON, BOT, BOT)}, "no retry after 2"),
            "a person's third, too": ({**main, "attempts": (PERSON,) * 3}, "no retry after 2"),
            "a fork's pull request": ({**pull, "run": {"event": "pull_request", "head_repository": {"full_name": "someone/fork"}}}, "not from a branch"),
            **{f"the answer's ID is {i!r}": ({**main, "run": {"id": i}}, "the answer is for another run") for i in (None, RUN + 1, str(RUN), float(RUN))},
            "another repository": ({**main, "run": {"repository": {"full_name": "someone/other"}}}, "not this repository's"),
            "another workflow file": ({**main, "run": {"path": ".github/workflows/ci.yml"}}, "not of a workflow"),
            "another workflow's ID": ({**main, "run": {"workflow_id": 9}}, "the run is not of"),
            "the ID's answer is for another file": ({**main, "put": {f"{BASE}/workflows/macos.yml": {"path": ".github/workflows/ci.yml"}}}, "the run is not of"),
            "no workflow ID": ({**main, "run": {"workflow_id": None}}, "the run is not of"),
            "no ID on either side": ({**main, "run": {"workflow_id": None}, "put": {f"{BASE}/workflows/macos.yml": {"id": None}}}, "the run is not of"),
            "an ID as text": ({**main, "run": {"workflow_id": str(IDS["macos.yml"])}}, "the run is not of"),
            "a push to another branch": ({**main, "name": "feature"}, "not a run this workflow acts on"),
            "a tag": ({**main, "name": TAG}, "not a run this workflow acts on"),
            "by hand": ({**main, "run": {"event": "workflow_dispatch"}}, "not a run this workflow acts on"),
            "a run that succeeded": ({**main, "run": {"conclusion": "success"}}, "the run succeeded"),
            "no conclusion": ({**main, "run": {"conclusion": None}}, "it ended as None"),
            "a run still going": ({**main, "run": {"status": "in_progress"}}, "no longer the latest"),
            "an attempt that is not the latest": ({**main, "run": {"run_attempt": 2}}, "no longer the latest"),
            "a release run that did not wait": ({"trigger": (str(RUN), "1")}, "not of a workflow"),
            "not a number": ({**main, "trigger": ("1; echo x", "1")}, "not a number"),
            "no attempt": ({**main, "trigger": (str(RUN), "")}, "not a number"),
        }, False)

    def test_only_a_job_that_shows_it_had_no_runner_counts(self):
        cases = {"it failed": job(MAC, "failure"), "it succeeded": job(MAC), "cancelled with a runner": lost(MAC, runner_id=7, runner_name="r"),
                 "a runner ID only": lost(MAC, runner_id=7), "a runner name only": lost(MAC, runner_name="r"),
                 "cancelled with a step": lost(MAC, steps=[{"name": "Set up job"}]), "another job's name": lost("linux (tests)"), "not completed": lost(MAC, status="queued")}
        for field, values in {"runner_id": (None, "0", False, 0.5), "runner_name": (None, 0), "steps": (None, {}, "")}.items():
            cases.update({f"{field} {v!r}": lost(MAC, **{field: v}) for v in values})
        for field in ("status", "conclusion", "runner_id", "runner_name", "steps"):
            cases["no " + field] = {k: v for k, v in lost(MAC).items() if k != field}
        table = {}
        for case, one in cases.items():
            table[case] = ({"file": "macos.yml", "name": "main", "jobs": [one]}, "no macOS job without a runner")
            if one.get("name") == MAC:
                listed = [j for j in release_jobs() if j["name"] != RELEASE_MAC] + [{**one, "name": RELEASE_MAC}]
                table["release, " + case] = ({"jobs": listed}, "no macOS job without a runner")
        main = {"file": "macos.yml", "name": "main"}
        table.update({
            "no job": ({**main, "jobs": []}, "no macOS job"),
            "two of them": ({**main, "jobs": [lost(MAC)] * 2}, "no macOS job"),
            "one that ran beside it": ({**main, "jobs": [lost(MAC), job(MAC)]}, "no macOS job"),
            "another job failed": ({**main, "jobs": [lost(MAC), job("x", "failure")]}, "another job did not succeed"),
            "another job lost its runner too": ({"jobs": release_jobs() + [lost("another linux job")]}, "another job did not succeed"),
            "another job still runs": ({**main, "jobs": [lost(MAC), job("x", status="in_progress")]}, "another job did not succeed"),
            "a failure on the last page": ({**main, "page_size": 2, "jobs": [lost(MAC)] + [job(str(n)) for n in range(4)] + [job("late", "failure")]}, "another job did not succeed"),
        })
        self.every(table, False)

    def test_an_incomplete_or_malformed_list_of_jobs_is_never_enough(self):
        jobs = [lost(MAC)] + [job(f"ok {n}") for n in range(3)]
        arguments = {"file": "macos.yml", "name": "main", "jobs": jobs, "page_size": 2}
        self.every({case: ({**arguments, "count": count}, "the list of jobs") for case, count in {
            "no count": lambda page, real: None,
            "a count that is text": lambda page, real: "4",
            "more said than given": lambda page, real: real + 2,
            "fewer said than given": lambda page, real: real - 1,
            "a count that changes": lambda page, real: real if page == 1 else real + 1,
        }.items()}, False)
        self.every({"a job that is no record": ({**arguments, "jobs": jobs + ["x"]}, "malformed"),
                    "no list": ({**arguments, "jobs": {"0": jobs[0]}, "page_size": None}, "malformed"),
                    "more than ten pages": ({**arguments, "jobs": jobs + [job(f"more {n}") for n in range(8)], "page_size": 1}, "too many jobs")}, False)
        self.every({"whole (control)": (arguments, "")}, True)


class Release(Cases):
    def test_at_most_eight_retries_whoever_pressed_between(self):
        yes = {"a person pressed it 20 times": (PERSON,) * 20, "seven": (PERSON,) + (BOT,) * 7,
               "seven, and a person's between": (PERSON, BOT, BOT, PERSON, BOT, BOT, PERSON, BOT, BOT, BOT),
               # The first attempt is the push itself, whoever pushed: never a retry.
               "pushed by the bot, then seven": (BOT,) * 8}
        no = {"eight": (PERSON,) + (BOT,) * 8, "eight, then a person's": (PERSON,) + (BOT,) * 8 + (PERSON,)}
        for name in (TAG, "main"):
            self.every({c: ({"name": name, "attempts": a}, "of 8 retries used") for c, a in yes.items()}, True)
            self.every({c: ({"name": name, "attempts": a}, "no retry after 8") for c, a in no.items()}, False)
            self.every({"attempt 21": ({"name": name, "attempts": (PERSON,) * 21}, "no retry after attempt 20")}, False)

    def test_not_before_30_minutes_and_not_from_8_hours_on(self):
        def after(seconds):
            return {"jobs": release_jobs(macos={"completed_at": ago(seconds)})}

        def began(seconds):
            return {"run": {"created_at": ago(seconds)}}
        hours = 8 * 60 * MINUTE
        for name in (TAG, "main"):
            self.every({"30 minutes": ({"name": name, **after(30 * MINUTE)}, ""), "a minute under 8 hours": ({"name": name, **began(hours - MINUTE)}, "")}, True)
            self.every({"just under 30 minutes": ({"name": name, **after(30 * MINUTE - 20)}, "seconds since the Mac was lost"),
                        "a time to come": ({"name": name, **after(-MINUTE)}, "seconds since the Mac was lost"),
                        "8 hours": ({"name": name, **began(hours)}, "8 hours ago or more"),
                        "a day": ({"name": name, **began(3 * hours)}, "8 hours ago or more")}, False)
        self.every({f"{what} {value!r}": ({key: inner}, "is not known") for value in (None, "", "soon", 5) for what, key, inner in (
            ("lost", "jobs", release_jobs(macos={"completed_at": value})), ("began", "run", {"created_at": value}))}, False)

    def test_what_is_left_to_a_person(self):
        real, failed = job(RELEASE_JOB), job(RELEASE_JOB, "failure")
        two = (PERSON, PERSON)
        for name in (TAG, "main"):
            self.every({case: ({"name": name, **arguments}, words) for case, (arguments, words) in {
                "the run was cancelled": ({"run": {"conclusion": "cancelled"}}, "it ended as cancelled"),
                "no conclusion": ({"run": {"conclusion": None}}, "it ended as None"),
                "it timed out": ({"run": {"conclusion": "timed_out"}}, "it ended as timed_out"),
                "it succeeded": ({"run": {"conclusion": "success"}}, "the run succeeded"),
                "it runs": ({"run": {"status": "in_progress", "conclusion": None}}, "no longer the latest"),
                "a later attempt than the wait's": ({"attempts": two, "wait_jobs": [job("wait (after attempt 1)")]}, "attempt 1 is no longer the latest"),
                "by hand": ({"run": {"event": "workflow_dispatch"}}, "not a run this workflow acts on"),
                "a pull request": ({"run": {"event": "pull_request"}}, "not a run this workflow acts on"),
                "a fork": ({"run": {"head_repository": {"full_name": "someone/fork"}}}, "not from a branch"),
                "macos.yml's ID": ({"run": {"workflow_id": IDS["macos.yml"]}}, "the run is not of"),
                "the release job ran": ({"jobs": release_jobs(release=real)}, "the release job was not skipped"),
                "the release job was cancelled": ({"jobs": release_jobs(release={"conclusion": "cancelled"})}, "the release job was not skipped"),
                "the release job waits": ({"jobs": release_jobs(release={"status": "queued"})}, "the release job was not skipped"),
                "the draft check's Mac, after the draft was made": ({"jobs": release_jobs(macos=job(RELEASE_MAC), release=real)[:-1] + [lost(DRAFT_MAC)]}, "the release job was not skipped"),
                "two release jobs": ({"jobs": release_jobs() + [job(RELEASE_JOB, "skipped")]}, "the release job was not skipped"),
                "no release job": ({"jobs": [j for j in release_jobs() if j["name"] != RELEASE_JOB]}, "the release job was not skipped"),
                "it ran in an earlier attempt": ({"attempts": two, "earlier": {1: release_jobs(release=real)}}, "not skipped in attempt 1"),
                "it failed in an earlier attempt": ({"attempts": two, "earlier": {1: release_jobs(release=failed)}}, "not skipped in attempt 1"),
                "nobody named for an attempt": ({"attempts": (PERSON, None)}, "who asked for attempt 2 is not known"),
                "a name that is no text": ({"attempts": (PERSON, 5)}, "who asked for attempt 2 is not known"),
                "another attempt's answer": ({"attempts": two, "put": {f"{BASE}/runs/{RUN}/attempts/1": {"run_attempt": 2}}}, "who asked for attempt 1 is not known"),
                "an empty name": ({"attempts": (PERSON, "")}, "who asked for attempt 2 is not known"),
                "no commit": ({"run": {"head_sha": None}}, "the run's commit is not known"),
                "another ref in the answer": ({"ref": {"ref": "refs/tags/v0.1.20"}}, "the answer is for another ref"),
                "no object in the answer": ({"ref": {"object": None}}, ""),
            }.items()}, False)

    def test_the_tag_must_be_there_and_main_must_not_have_gone_on(self):
        self.every({
            "the tag on another commit": ({"target": {"sha": OTHER}}, "does not point at the run's commit"),
            "the tag on no commit": ({"target": {"type": "tree"}}, "does not point at the run's commit"),
            "a lightweight tag": ({"ref": {"object": {"type": "commit", "sha": COMMIT}}}, "not an annotated tag"),
            "a tag object named by no SHA": ({"ref": {"object": {"type": "tag", "sha": "x/../y"}}}, "not an annotated tag"),
            "a tag object that cannot be read": ({"ref": {"object": {"type": "tag", "sha": OTHER}}}, "could not be read (HTTP 404)"),
            "main went on": ({"name": "main", "ref": {"object": {"type": "commit", "sha": OTHER}}}, "main has gone on"),
            "main is no commit": ({"name": "main", "ref": {"object": {"type": "tag", "sha": COMMIT}}}, "main has gone on"),
            **{f"the name {n!r}": ({"name": n}, "not a run this workflow acts on")
               for n in ("feature", "v1", "v0.1.2-beta", "v0.1.2/x", "xv0.1.2", "v0.1.2\n", "V0.1.2", None, "")},
        }, False)
        gone = World()
        del gone.answers[f"/repos/{REPO}/git/ref/tags/{TAG}"]
        eligible, text, _ = self.decide(gone)
        self.assertFalse(eligible)
        self.assertIn("the version tag could not be read (HTTP 404)", text)

    def test_the_wait_must_be_ours_whole_and_say_what_it_was_for(self):
        self.every({
            "the answer is for another run": ({"wait": {"id": WAIT + 1}}, "the answer is for another run"),
            "the run it names is answered by another": ({"run": {"id": RUN + 1}}, "the answer is for another run"),
            "it was cancelled": ({"wait": {"conclusion": "cancelled"}}, "there was no wait"),
            "it was skipped": ({"wait": {"conclusion": "skipped"}}, "there was no wait"),
            "it still waits": ({"wait": {"status": "in_progress"}}, "there was no wait"),
            "started otherwise": ({"wait": {"event": "pull_request"}}, "not started by a run that ended"),
            "from another branch": ({"wait": {"head_branch": "feature"}}, "not started by a run that ended"),
            "of a fork": ({"wait": {"head_repository": {"full_name": "someone/fork"}}}, "not from a branch"),
            "another file's ID": ({"wait": {"workflow_id": 9}}, "the run is not of"),
            "for a run that is not a release": ({"file": "macos.yml", "name": "main", "trigger": (str(WAIT), "1")}, "not of a workflow"),
            **{f"named {t!r}": ({"wait": {"display_title": t}}, "does not say which attempt")
               for t in (None, "", "release run", "release run x", f"release run {RUN} ", f"xrelease run {RUN}", f"release run {RUN}\n", "release run 0")},
            **{f"its job named {n!r}": ({"wait_jobs": [job(n)]}, "does not say which attempt")
               for n in (None, "wait", "wait (after attempt )", "wait (after attempt 0)", "wait (after attempt 1) x", "wait (after attempt 1/2)")},
            "no job": ({"wait_jobs": []}, "does not say which attempt"),
            "two jobs": ({"wait_jobs": [job("wait (after attempt 1)")] * 2}, "does not say which attempt"),
            "its job was skipped": ({"wait_jobs": [job("wait (after attempt 1)", "skipped")]}, "does not say which attempt"),
        }, False)


class Retry(Cases):
    """The two jobs one after the other, as the workflow runs them."""

    def after_the_decision(self, change=None, switch="on", agreed=None, during=None, **arguments):
        world = World(**arguments)
        with world:
            _, outputs = world.execute("no", "on")
            self.assertEqual(outputs["authorized"], "true")
            if change:
                change(world)
            world.after = during and (lambda path: during(world, path))
            r, _ = world.execute("yes", switch, outputs["agreed"] if agreed is None else agreed)
        self.assertNotIn("Traceback", r.stderr)
        return r, world

    def test_it_decides_again_then_asks_once(self):
        for arguments in ({}, {"name": "main"}, {"file": "macos.yml", "name": "main"}, {"attempts": (PERSON, BOT, PERSON)}):
            r, world = self.after_the_decision(**arguments)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("HTTP 201", r.stdout)
            self.assertEqual(posts(world), [f"{BASE}/runs/{RUN}/rerun-failed-jobs"])
            self.assertEqual(world.log[-2:], [("GET", f"{BASE}/runs/{RUN}"), ("POST", posts(world)[0])])
            self.assertEqual(sum("/jobs?" in path for _, path in world.log[:-2]), len(arguments.get("attempts", "1")) + (arguments.get("file") is None), "it did not decide again")

    def test_nothing_is_asked_when_something_changed_in_between(self):
        run, ref, tag = f"{BASE}/runs/{RUN}", f"/repos/{REPO}/git/ref/tags/{TAG}", f"/repos/{REPO}/git/tags/"

        def put(path, **changes):
            return lambda world: world.answers[path].update(changes)

        def replaced(world):
            world.answers[ref]["object"] = {"type": "tag", "sha": OTHER}
            world.answers[tag + OTHER] = {"object": {"type": "commit", "sha": COMMIT}}

        def pressed_and_lost(world):
            # A person's attempt in between, lost as well: it has its own wait; this one is over.
            world.answers[run]["run_attempt"] = 2
            world.jobs[RUN, 2] = release_jobs()
            world.answers[f"{BASE}/runs/{RUN}/attempts/2"] = {"run_attempt": 2, "triggering_actor": {"login": PERSON}}

        for case, arguments, change in [
            ("the tag was removed", {}, lambda world: world.answers.pop(ref)),
            ("the tag was replaced, on the same commit", {}, replaced),
            ("the tag is on another commit", {}, lambda world: world.answers[tag + TAG_OBJECT]["object"].update(sha=OTHER)),
            ("a person cancelled the run", {}, put(run, conclusion="cancelled")),
            ("main went on", {"name": "main"}, lambda world: world.answers[f"/repos/{REPO}/git/ref/heads/main"]["object"].update(sha=OTHER)),
            ("the 8 hours ended", {}, put(run, created_at=ago(8 * 60 * MINUTE))),
            ("the Mac job is another now", {}, lambda world: world.jobs[RUN, 1][4].update(runner_id=7)),
            ("the run cannot be read", {}, lambda world: world.answers.pop(run)),
        ]:
            r, world = self.after_the_decision(change, **arguments)
            self.assertEqual((r.returncode, posts(world)), (1, []), f"{case}: {r.stdout}{r.stderr}")
        for case, change in {
            "a person pressed: it runs": put(run, run_attempt=2, status="queued", conclusion=None),
            "a person pressed: lost again": pressed_and_lost,
            "it runs again": put(run, status="in_progress", conclusion=None),
            "it succeeded": put(run, conclusion="success"),
        }.items():
            r, world = self.after_the_decision(change)
            self.assertEqual((r.returncode, posts(world)), (0, []), f"{case}: {r.stdout}{r.stderr}")
            self.assertIn("nothing", r.stdout, case)

    def test_the_last_look_sees_what_changed_while_it_decided_again(self):
        """The tag or main is read last, then the run once more: the change comes in between."""
        def then(changes=None, clock=None):
            def during(world, path):
                if path.startswith(f"/repos/{REPO}/git/") and not path.endswith("/tags/" + TAG):
                    if changes is None:
                        world.answers.pop(f"{BASE}/runs/{RUN}", None)
                    world.answers.get(f"{BASE}/runs/{RUN}", {}).update(changes or {})
                    world.clock.write_text(str(clock or 0))
            return during
        for name in (TAG, "main"):
            for changes, code, words in [
                ({"run_attempt": 2}, 0, "no longer the latest"),
                ({"status": "queued", "conclusion": None}, 0, "no longer the latest"),
                ({"conclusion": "success"}, 0, "the run succeeded"),
                ({"conclusion": "cancelled"}, 1, "it ended as cancelled"),
                ({"conclusion": None}, 1, "it ended as None"),
                ({"conclusion": "timed_out"}, 1, "it ended as timed_out"),
                ({"id": RUN + 1}, 1, "the run's id"), ({"event": "workflow_dispatch"}, 1, "the run's event"),
                ({"head_branch": "v0.1.3"}, 1, "the run's head_branch"), ({"head_sha": OTHER}, 1, "the run's head_sha"),
                ({"path": ".github/workflows/macos.yml"}, 1, "the run's path"), ({"workflow_id": 9}, 1, "the run's workflow_id"),
                ({"created_at": ago(MINUTE)}, 1, "the run's created_at"),
                ({"repository": None}, 1, "the run's repository"), ({"head_repository": {"full_name": "someone/fork"}}, 1, "the run's head_repository"),
                (None, 1, "the run could not be read (HTTP 404)"),
            ]:
                r, world = self.after_the_decision(name=name, during=then(changes))
                self.assertEqual((r.returncode, posts(world)), (code, []), f"{changes}: {r.stdout}{r.stderr}")
                self.assertIn(words, r.stdout)
                self.assertIn("nothing asked", r.stdout)
            # The run is whole, but its 8 hours end while GitHub answers for the last time.
            left = (8 * 60 - 90) * MINUTE
            r, world = self.after_the_decision(name=name, during=then({}, clock=left + 5))
            self.assertEqual((r.returncode, posts(world)), (1, []), r.stdout)
            self.assertIn("8 hours ago or more; a person re-runs its failed jobs; nothing asked", r.stdout)
            r, world = self.after_the_decision(name=name, during=then({}, clock=left - MINUTE))
            self.assertEqual((r.returncode, len(posts(world))), (0, 1), f"a minute before (control): {r.stdout}")

    def test_the_tag_or_main_is_read_after_all_else_but_the_run(self):
        for name, reads in ((TAG, 2), ("main", 1)):
            r, world = self.after_the_decision(name=name, attempts=(PERSON, BOT))
            paths = [path for _, path in world.log]
            self.assertTrue(all(p.startswith(f"/repos/{REPO}/git/") for p in paths[-2 - reads:-2]), paths)
            self.assertFalse(any(p.startswith(f"/repos/{REPO}/git/") for p in paths[:-2 - reads]), paths)

    def test_only_what_was_agreed_and_only_with_the_switch_on(self):
        same = {"run": {"created_at": ago(90 * MINUTE)}}
        whole = json.loads(self.decide(World(**same))[2]["agreed"])
        r, world = self.after_the_decision(agreed=json.dumps(whole, sort_keys=True), **same)
        self.assertEqual((r.returncode, len(posts(world))), (0, 1), "whole (control)")
        for agreed in ("", "{}", "null", *(json.dumps({**whole, **other}, sort_keys=True) for other in (
                {"tag_object": OTHER}, {"attempt": 2}, {"commit": OTHER}, {"run": RUN + 1}, {"deadline": whole["deadline"] + 3600}))):
            r, world = self.after_the_decision(agreed=agreed, **same)
            self.assertEqual((r.returncode, posts(world)), (1, []), agreed)
        for switch in ("", "off", "On"):
            r, world = self.after_the_decision(switch=switch)
            self.assertEqual((r.returncode, posts(world)), (1, []), switch)

    def test_turned_off_during_the_wait_nothing_is_authorized(self):
        # The workflow that decides is queued when the wait ends, and reads the switch then.
        _, _, outputs = self.decide(World(), switch="off")
        self.assertEqual(outputs["authorized"], "false")


class Files(unittest.TestCase):
    """What the script cannot see: how the workflows are put together."""

    def test_the_write_job_runs_on_the_authorization_alone(self):
        decide, retry = WORKFLOW.split("\n  retry:\n")
        self.assertEqual([l for l in WORKFLOW.splitlines() if l.strip().startswith("if:")], ["    if: needs.decide.outputs.authorized == 'true'"])
        self.assertIn("\n    if: needs.decide", retry)
        self.assertIn("\n    needs: decide\n", retry)
        self.assertIn("\npermissions: {}\n", WORKFLOW)
        self.assertEqual(re.findall(r"^ +[a-z-]+: write$", WORKFLOW, re.M), ["      actions: write"])
        self.assertIn("\n      actions: write\n", retry)
        # Both jobs run one script; only the second may ask.
        self.assertIn("\n        run: &policy |\n", decide)
        self.assertTrue(retry.endswith("\n        run: *policy\n"))
        self.assertIn('\n          ASK: "no"\n', decide)
        self.assertIn('\n          ASK: "yes"\n', retry)
        self.assertIn("\n          AGREED: ${{ needs.decide.outputs.agreed }}\n", retry)
        self.assertEqual(WORKFLOW.count("          SWITCH: ${{ vars.MACOS_NO_RUNNER_RETRY }}\n"), 2)
        # The number of the run and of the attempt, and nothing else of the event, reach a job.
        used = set(re.findall(r"github\.event\.workflow_run\.(\w+)", WORKFLOW.split("\njobs:\n")[1]))
        self.assertEqual(used, {"id", "run_attempt"})

    def test_the_wait_holds_nothing_and_is_long_enough(self):
        self.assertEqual(re.findall(r"^ *permissions:.*$", WAITING, re.M), ["permissions: {}", "    permissions: {}"])
        for word in ("secrets", "vars.", "token", "uses:", "write"):
            self.assertNotIn(word, "\n".join(l for l in WAITING.splitlines() if not l.startswith("#")))
        slept = int(re.search(r"\n        run: sleep ([0-9]+)\n$", WAITING)[1])
        limit = int(re.search(r"\n    timeout-minutes: ([0-9]+)\n", WAITING)[1])
        self.assertGreaterEqual(slept, 30 * MINUTE + 5 * MINUTE)
        self.assertGreater(limit * MINUTE, slept)
        # Eight of them fit: 25 minutes for the first attempt, 15 for each that is lost after it.
        self.assertLess(25 * MINUTE + 8 * slept + 7 * 15 * MINUTE, 8 * 60 * MINUTE)
        # Its own names are the ones that the script reads back.
        self.assertIn('\nrun-name: "release run ${{ github.event.workflow_run.id }}"\n', WAITING)
        self.assertIn("\n    name: wait (after attempt ${{ github.event.workflow_run.run_attempt }})\n", WAITING)
        self.assertEqual(len(re.findall(r"^  [a-z-]+:$", WAITING.split("\njobs:\n")[1], re.M)), 1, "one job")
        self.assertIn("github.event.workflow_run.event == 'push' && github.event.workflow_run.conclusion != 'success'", WAITING)

    def test_the_names_they_look_for_are_the_workflows_own(self):
        """A renamed job or workflow would silently stop the retry, or its release check."""
        release, macos = ((FILES / f).read_text() for f in ("release.yml", "macos.yml"))
        self.assertTrue(release.startswith("name: release\n"))
        self.assertTrue(macos.startswith("name: macos\n"))
        self.assertTrue(WAITING.startswith("name: macos-no-runner-wait\n"))
        self.assertIn("\n    workflows: [macos, macos-no-runner-wait]\n", WORKFLOW)
        self.assertIn("\n    workflows: [release]\n", WAITING)
        self.assertEqual(release.count("\n    name: macos arm64 ("), 1)
        self.assertEqual(release.count("\n    name: release ("), 1)
        self.assertEqual(release.count("\n    name: " + DRAFT_MAC + "\n"), 1)
        self.assertEqual(macos.count("\n    name: macos ("), 1)


if __name__ == "__main__":
    unittest.main()
