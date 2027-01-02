"""Tests of .github/workflows/macos-no-runner.yml and its two waits, macos-no-runner-wait.yml and
macos-no-runner-wait-macos.yml (Decision 012): the script that both jobs of the first run, taken from the workflow file itself, against a local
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
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parent.parent
FILES = ROOT / ".github/workflows"
WORKFLOW = (FILES / "macos-no-runner.yml").read_text()
WAITING = (FILES / "macos-no-runner-wait.yml").read_text()
WAITING_MACOS = (FILES / "macos-no-runner-wait-macos.yml").read_text()
REPO = "example-owner/example-repo"
BASE = f"/repos/{REPO}/actions"
RUN, WAIT = 1000001, 2000002
IDS = {"macos.yml": 4242, "release.yml": 4343, "macos-no-runner-wait.yml": 4444, "macos-no-runner-wait-macos.yml": 4545}
PULLS = f"/repos/{REPO}/pulls?state=open&head=example-owner%3A"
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
    return {"name": name, "status": "completed", "conclusion": conclusion, "started_at": ago(56 * MINUTE), "completed_at": ago(41 * MINUTE),
            "runner_id": 7 if ran else None, "runner_name": "GitHub Actions 7" if ran else None,
            "steps": [{"name": "x"}] if ran else [], **changes}


def lost(name, **changes):
    """A job that got no runner, as GitHub gave it on 2026-12-10, 12-22 and 12-24."""
    return job(name, "cancelled", **{"runner_id": 0, "runner_name": "", **changes})


MAC = "macos (owner program for Apple silicon, built and tested)"
RELEASE_MAC = "macos arm64 (tests, release build, checks, tar)"
RELEASE_JOB = "release (checksums, provenance attestation, draft release)"
DRAFT_MAC = "draft check on hosted macOS (the draft's Mac program starts)"


def pull(name, **changes):
    """An open pull request of this repository, as the list of them gives it."""
    ours = {"full_name": REPO}
    return {"number": 77, "state": "open", "draft": False, "head": {"ref": name, "sha": COMMIT, "repo": ours}, "base": {"ref": "main", "repo": ours},
            "created_at": ago(3 * 24 * 60 * MINUTE), **changes}


def release_jobs(macos=None, release=None):
    """The jobs of a release run whose macOS job got no runner."""
    return [job("plan (exact commit; tag checks)"), job("linux x86_64 (tests, release build, checks, tar)"),
            job("linux x86_64 static musl (tests, release build, checks, tar)"),
            job("linux aarch64 (tests, release build, checks, tar)"),
            {**lost(RELEASE_MAC), **(macos or {})}, {**job(RELEASE_JOB, "skipped"), **(release or {})},
            job("dry run (nothing uploaded, attested or released)", "skipped"), job(DRAFT_MAC, "skipped")]


CHECK = 3000003  # the ID of the draft's check in the newest attempt
MADE = {"started_at": "2027-01-02T10:36:02Z", "completed_at": "2027-01-02T10:36:24Z", "runner_id": 98}


def drafted(attempt=1, check=None, release=None, **others):
    """The jobs of a tag's run that made its draft, and whose last check got no runner, as GitHub
    gave them on 2027-01-02: a later attempt repeats the others with new IDs, the same times and runners."""
    jobs = release_jobs(macos=job(RELEASE_MAC), release={**job(RELEASE_JOB), **MADE, **(release or {})})[:-1]
    for name, changes in others.items():
        next(j for j in jobs if j["name"].startswith(name.replace("_", " "))).update(changes)
    return jobs + [{**lost(DRAFT_MAC), "id": CHECK, "run_id": RUN, "run_attempt": attempt, **(check or {})}]


def record(file, **changes):
    return {"id": RUN, "run_attempt": 1, "status": "completed", "conclusion": "failure", "event": "push",
            "head_branch": "main", "head_sha": COMMIT, "path": ".github/workflows/" + file, "workflow_id": IDS[file],
            "created_at": ago(90 * MINUTE), "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO},
            "pull_requests": [], **changes}


class World:
    """What GitHub would answer: one run, its attempts, the wait for it, and the refs."""

    def __init__(self, file="release.yml", name=TAG, attempts=(PERSON,), jobs=None, run=None, ref=None, target=None,
                 earlier=None, wait=None, wait_jobs=None, trigger=None, waited=None, pulls=None, page_size=100, count=lambda page, real: real, put=None):
        self.release = file == "release.yml"
        self.page_size, self.count, self.log, self.after = page_size, count, [], None
        self.attempt = len(attempts)
        waited = self.release if waited is None else waited
        self.trigger = trigger or (str(WAIT) if waited else str(RUN), "1" if waited else str(self.attempt))
        if jobs is None:
            jobs = release_jobs() if self.release else [lost(MAC)]
        self.answers = {f"{BASE}/workflows/{f}": {"id": i, "path": ".github/workflows/" + f} for f, i in IDS.items()}
        self.answers[f"{BASE}/runs/{RUN}"] = record(file, **{"head_branch": name, "run_attempt": self.attempt, **(run or {})})
        self.answers[f"{BASE}/runs/{WAIT}"] = record("macos-no-runner-wait.yml" if self.release else "macos-no-runner-wait-macos.yml", **{
            "id": WAIT, "event": "workflow_run", "conclusion": "success", "display_title": f"{'release' if self.release else 'macos'} run {RUN}", **(wait or {})})
        self.answers[PULLS + urllib.parse.quote(str(name), safe="") + "&per_page=100"] = [pull(name)] if pulls is None else pulls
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
            return copy.deepcopy(self.answers.get(full, self.answers.get(path)))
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
                self.answer(404 if body is None else 200, {"message": "Not Found"} if body is None else body)

            def do_POST(self):
                world.log.append(("POST", self.path))
                self.answer(201 if self.path in (f"{BASE}/runs/{RUN}/rerun-failed-jobs", f"{BASE}/jobs/{CHECK}/rerun") else 404, {})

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


MAIN = {"file": "macos.yml", "name": "main"}
PULL = {"file": "macos.yml", "name": "some-branch", "run": {"event": "pull_request"}}


class Decide(Cases):
    def test_what_is_eligible(self):
        many = [lost(MAC)] + [job(f"other {n}", "skipped" if n % 2 else "success") for n in range(5)]
        self.every({
            "a pull request": (PULL, "0 of 8 retries used"),
            "a branch with other signs in its name": ({**PULL, "name": "a/b&state=all#%41 +é"}, "0 of 8 retries used"),
            "a push to main": (MAIN, "0 of 8 retries used"),
            "its second attempt": ({**MAIN, "attempts": (PERSON, BOT)}, "1 of 8 retries used"),
            "its third, after a wait": ({**MAIN, "attempts": (PERSON, BOT, BOT), "waited": True}, "2 of 8 retries used"),
            "a pull request's third, after a wait": ({**PULL, "attempts": (PERSON, BOT, BOT), "waited": True}, "2 of 8 retries used"),
            "a run that ended as cancelled, of macos.yml": ({"file": "macos.yml", "name": "main", "run": {"conclusion": "cancelled"}}, ""),
            "other jobs, read over three pages": ({"file": "macos.yml", "name": "main", "jobs": many, "page_size": 2}, ""),
            "a version tag's release": ({}, "0 of 8 retries used"),
            "a candidate's": ({"name": "v0.2.0-rc.1"}, "0 of 8 retries used"),
            "a dry run on main": ({"name": "main"}, "0 of 8 retries used"),
        }, True)

    def test_what_is_agreed_on_is_the_run_the_attempt_the_commit_and_the_tag_object(self):
        _, _, outputs = self.decide(World(attempts=(PERSON, BOT)))
        whole = {"run": RUN, "attempt": 2, "commit": COMMIT, "tag_object": TAG_OBJECT, "pull": 0, "draft_check": 0, "released": []}
        agreed = json.loads(outputs["agreed"])
        self.assertAlmostEqual(agreed.pop("deadline"), time.time() + (8 * 60 - 90) * MINUTE, delta=30)
        self.assertEqual(agreed, whole)
        _, _, outputs = self.decide(World(name="main"))
        self.assertEqual({k: v for k, v in json.loads(outputs["agreed"]).items() if k != "deadline"}, {**whole, "attempt": 1, "tag_object": ""})
        for arguments, number in ((MAIN, 0), (PULL, 77)):
            _, _, outputs = self.decide(World(**arguments))
            agreed = json.loads(outputs["agreed"])
            self.assertAlmostEqual(agreed.pop("deadline"), time.time() + (8 * 60 - 90) * MINUTE, delta=30)
            self.assertEqual(agreed, {"run": RUN, "attempt": 1, "commit": COMMIT, "tag_object": "", "pull": number, "draft_check": 0, "released": []})

    def test_the_switch_is_on_only_when_it_is_exactly_on(self):
        for value in ("on", "", "On", "ON", "true", "on "):
            eligible, text, outputs = self.decide(World(), switch=value)
            self.assertTrue(eligible)
            self.assertEqual(outputs["authorized"], "true" if value == "on" else "false", value)
            self.assertIn("a retry is asked for (retry switch on)" if value == "on" else "a person should re-run its failed jobs (retry switch off)", text)

    def test_macos_runs_that_are_not_retried(self):
        main = MAIN
        self.every({
            "a fork's pull request": ({**PULL, "run": {"event": "pull_request", "head_repository": {"full_name": "someone/fork"}}}, "not from a branch"),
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

    def test_two_at_once_then_six_after_a_wait_whoever_pressed_between(self):
        """Every attempt is asked for on one way only: at once, or after its wait."""
        for run in (MAIN, PULL):
            for attempts, at_once in {
                (PERSON,): True, (PERSON, BOT): True, (PERSON, PERSON): True, (PERSON,) * 20: True,
                (PERSON, PERSON, BOT, PERSON): True, (BOT, BOT): True,  # the first attempt is no retry
                (PERSON, BOT, BOT): False, (PERSON, BOT, BOT, PERSON): False, (PERSON, BOT, PERSON, BOT): False,
                (PERSON,) + (BOT,) * 7: False, (PERSON, BOT, BOT, PERSON, BOT, BOT, PERSON, BOT, BOT, BOT): False,
            }.items():
                arguments = {**run, "attempts": attempts}
                self.every({f"at once, {attempts}": ({**arguments, "waited": False}, "of 8 retries used")}, at_once)
                self.every({f"after a wait, {attempts}": ({**arguments, "waited": True}, "of 8 retries used")}, not at_once)
            self.every({f"{case}, waited {waited}": ({**run, "attempts": attempts, "waited": waited}, words)
                        for waited in (False, True) for case, attempts, words in (
                            ("eight", (PERSON,) + (BOT,) * 8, "no retry after 8"),
                            ("eight, then a person's", (PERSON,) + (BOT,) * 8 + (PERSON,), "no retry after 8"),
                            ("attempt 21", (PERSON,) * 21, "no retry after attempt 20"),
                            ("nobody named for an attempt", (PERSON, None, BOT), "who asked for attempt 2 is not known"),
                            ("an empty name", (PERSON, ""), "who asked for attempt 2 is not known"))}, False)

    def test_a_macos_wait_speaks_for_macos_alone_and_was_long_enough(self):
        third = {"attempts": (PERSON, BOT, BOT), "waited": True}

        def after(seconds):
            return {**third, "jobs": [lost(MAC, completed_at=ago(seconds))]}
        for run in (MAIN, PULL):
            self.every({"30 minutes (control)": ({**run, **after(30 * MINUTE)}, "")}, True)
            self.every({
                "just under 30 minutes": ({**run, **after(30 * MINUTE - 20)}, "seconds since the Mac was lost"),
                "a time to come": ({**run, **after(-MINUTE)}, "seconds since the Mac was lost"),
                "an older attempt's wait": ({**run, **third, "wait_jobs": [job("wait (after attempt 2)")]}, "attempt 2 is no longer the latest"),
                "the release's wait": ({**run, **third, "wait": {"path": ".github/workflows/macos-no-runner-wait.yml", "workflow_id": IDS["macos-no-runner-wait.yml"]}}, "does not say which attempt"),
                "the release's wait, named as this one": ({**run, **third, "wait": {"path": ".github/workflows/macos-no-runner-wait.yml", "workflow_id": IDS["macos-no-runner-wait.yml"], "display_title": f"release run {RUN}"}}, "not of a workflow"),
                "named as the release's": ({**run, **third, "wait": {"display_title": f"release run {RUN}"}}, "does not say which attempt"),
                "it was cancelled": ({**run, **third, "wait": {"conclusion": "cancelled"}}, "there was no wait"),
                "from another branch": ({**run, **third, "wait": {"head_branch": "feature"}}, "not started by a run that ended"),
            }, False)
        # And this wait cannot lead to a release.
        mine = {"path": ".github/workflows/macos-no-runner-wait-macos.yml", "workflow_id": IDS["macos-no-runner-wait-macos.yml"]}
        for name in (TAG, "main"):
            self.every({"macos' wait for a release run": ({"name": name, "wait": {**mine, "display_title": f"macos run {RUN}"}}, "not of a workflow"),
                        "named as a release's": ({"name": name, "wait": mine}, "does not say which attempt")}, False)

    def test_no_macos_retry_from_8_hours_on(self):
        hours = 8 * 60 * MINUTE
        for run in (MAIN, PULL):
            for third in ({}, {"attempts": (PERSON, BOT, BOT), "waited": True}):
                def began(value):
                    return {**run, **third, "run": {**run.get("run", {}), "created_at": value}}
                self.every({"a minute under": (began(ago(hours - MINUTE)), "")}, True)
                self.every({"8 hours": (began(ago(hours)), "8 hours ago or more"), "a day": (began(ago(3 * hours)), "8 hours ago or more"),
                            **{f"began {v!r}": (began(v), "is not known") for v in (None, "", "soon", 5)}}, False)

    def test_the_pull_request_must_be_the_one_open_and_on_this_commit(self):
        name, fork = "some-branch", {"full_name": "someone/fork"}
        head = pull(name)["head"]
        cases = {
            "none": ([], "not one open pull request"), "two": ([pull(name), pull(name, number=78)], "but 2"),
            "no record": (["x"], "not one open pull request"), "closed": ([pull(name, state="closed")], "not open, or is a draft"),
            "no state": ([pull(name, state=None)], "not open, or is a draft"),
            **{f"draft {v!r}": ([pull(name, draft=v)], "not open, or is a draft") for v in (True, None, 0, "false")},
            "a newer commit": ([pull(name, head={**head, "sha": OTHER})], "has gone on to another commit"),
            "no commit": ([pull(name, head={**head, "sha": None})], "has gone on to another commit"),
            "a fork's": ([pull(name, head={**head, "repo": fork})], "not one of this repository's"),
            "its fork was deleted": ([pull(name, head={**head, "repo": None})], "not one of this repository's"),
            "into another repository": ([pull(name, base={"ref": "main", "repo": fork})], "not one of this repository's"),
            "another branch": ([pull(name, head={**head, "ref": "other"})], "not one of this repository's"),
            "no number": ([pull(name, number=None)], "not one of this repository's"),
            "no list": ({"0": pull(name)}, "the pull request could not be read"),
            "one made after the run began": ([pull(name, number=78, created_at=ago(MINUTE))], "younger than the run"),
            **{f"made {v!r}": ([pull(name, created_at=v)], "is not known") for v in (None, "", "soon", 5)},
        }
        began = ago(90 * MINUTE)
        # What GitHub names for the run itself, if anything.
        named = {"another": [{"number": 78}], "two": [{"number": 77}, {"number": 78}], "the same twice": [{"number": 77}] * 2, "no number": [{}],
                 "a number as text": [{"number": "77"}], "no record": ["x"], "nothing at all": None, "no list": {"number": 77}}
        for third in ({}, {"attempts": (PERSON, BOT, BOT), "waited": True}):
            self.every({case: ({**PULL, **third, "pulls": pulls}, words) for case, (pulls, words) in cases.items()}, False)
            self.every({f"the run names {case}": ({**PULL, **third, "run": {"event": "pull_request", "pull_requests": of_run}}, "not of this pull request alone")
                        for case, of_run in named.items()}, False)
            self.every({"the run names this one (control)": ({**PULL, **third, "run": {"event": "pull_request", "pull_requests": [{"number": 77}]}}, ""),
                        "made in the run's own second (control)": (
                            {**PULL, **third, "run": {"event": "pull_request", "created_at": began}, "pulls": [pull(name, created_at=began)]}, "")}, True)
            self.every({"main went on": ({**MAIN, **third, "ref": {"object": {"type": "commit", "sha": OTHER}}}, "main has gone on"),
                        "the run has no commit": ({**PULL, **third, "run": {"event": "pull_request", "head_sha": None}}, "is not known"),
                        "the run has no branch": ({**PULL, **third, "name": None}, "is not known")}, False)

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
                "the release job ran": ({"jobs": release_jobs(release=real)}, "the release job " + ("has run" if name == TAG else "was not skipped")),
                "the release job was cancelled": ({"jobs": release_jobs(release={"conclusion": "cancelled"})}, "the release job was not skipped"),
                "the release job waits": ({"jobs": release_jobs(release={"status": "queued"})}, "the release job was not skipped"),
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
            "for a run that is not a release": ({**MAIN, "waited": True, "wait": {"path": ".github/workflows/macos-no-runner-wait.yml", "workflow_id": IDS["macos-no-runner-wait.yml"], "display_title": f"release run {RUN}"}}, "not of a workflow"),
            **{f"named {t!r}": ({"wait": {"display_title": t}}, "does not say which attempt")
               for t in (None, "", "release run", "release run x", f"release run {RUN} ", f"xrelease run {RUN}", f"release run {RUN}\n", "release run 0")},
            **{f"its job named {n!r}": ({"wait_jobs": [job(n)]}, "does not say which attempt")
               for n in (None, "wait", "wait (after attempt )", "wait (after attempt 0)", "wait (after attempt 1) x", "wait (after attempt 1/2)")},
            "no job": ({"wait_jobs": []}, "does not say which attempt"),
            "two jobs": ({"wait_jobs": [job("wait (after attempt 1)")] * 2}, "does not say which attempt"),
            "its job was skipped": ({"wait_jobs": [job("wait (after attempt 1)", "skipped")]}, "does not say which attempt"),
        }, False)


class DraftCheck(Cases):
    """After a draft was made: its last check alone, by its ID, and only if it never had a Mac."""

    def test_it_is_asked_for_when_it_is_the_only_job_missing(self):
        two = (PERSON, BOT)
        self.every({
            "the first attempt": ({"jobs": drafted()}, f"the draft's check (job {CHECK}) got no runner"),
            "a candidate's": ({"name": "v0.2.0-rc.1", "jobs": drafted()}, "0 of 8 retries used"),
            "lost twice": ({"attempts": two, "jobs": drafted(2), "earlier": {1: drafted()}}, "1 of 8 retries used"),
            "after the build had lost its Mac": ({"attempts": (PERSON, BOT, BOT), "jobs": drafted(3), "earlier": {2: drafted(2)}}, "2 of 8 retries used"),
            "the seventh was the last": ({"attempts": (PERSON,) + (BOT,) * 7, "jobs": drafted(8), "earlier": {n: drafted(n) for n in range(5, 8)}}, "7 of 8 retries used"),
        }, True)
        _, text, outputs = self.decide(World(jobs=drafted()))
        self.assertEqual(json.loads(outputs["agreed"])["draft_check"], CHECK)
        _, text, outputs = self.decide(World(jobs=drafted()), switch="off")
        self.assertEqual(outputs["authorized"], "false")
        self.assertIn("a person may re-run that one job, and no other (retry switch off)", text)

    def test_what_is_left_to_a_person(self):
        two, three, hours = (PERSON, PERSON), (PERSON,) * 3, 8 * 60 * MINUTE
        once = "does not have each job of a release once"
        alone, other, ran = "not the draft's check alone", "another job did not succeed", "had a runner in attempt 1"

        def now(words, **arguments):
            return {"jobs": drafted(**arguments)}, words

        def before(words, **arguments):
            return {"attempts": two, "jobs": drafted(2), "earlier": {1: drafted(**arguments)}}, words
        self.every({
            "it had a runner": now(alone, check={"runner_id": 7}), "it had a runner's name": now(alone, check={"runner_name": "x"}),
            "it had a step": now(alone, check={"steps": [{"name": "Set up job"}]}), "it failed": now(alone, check=job(DRAFT_MAC, "failure")),
            "it succeeded": now(alone, check=job(DRAFT_MAC)), "it waits": now(alone, check={"status": "queued", "conclusion": None}),
            "it timed out": now(alone, check={"conclusion": "timed_out"}),
            **{f"no {key}": now(alone, check={key: None}) for key in ("runner_id", "runner_name", "steps")},
            "two checks": ({"jobs": drafted() + [lost(DRAFT_MAC)]}, once), "no check": ({"jobs": drafted()[:-1]}, once),
            **{f"without {gone['name']}": ({"jobs": [j for j in drafted() if j["name"] != gone["name"]]}, once) for gone in drafted() if gone["name"] != RELEASE_JOB},
            **{f"{twice['name']} twice": ({"jobs": drafted() + [twice]}, once) for twice in drafted() if twice["name"] != RELEASE_JOB},
            **{f"{gone['name']} gone, the count made up by another": ({"jobs": [j for j in drafted() if j["name"] != gone["name"]] + [drafted()[n - 1]]}, once)
               for n, gone in enumerate(drafted()) if gone["name"] != RELEASE_JOB and n != 6},
            "a job gone in an earlier attempt": ({"attempts": two, "jobs": drafted(2), "earlier": {1: drafted()[1:]}}, "attempt 1 does not have each job"),
            "a job twice in an earlier attempt": ({"attempts": two, "jobs": drafted(2), "earlier": {1: drafted()[1:] + [drafted()[1]]}}, "attempt 1 does not have each job"),
            "a job gone before the release": ({"attempts": two, "jobs": drafted(2), "earlier": {1: release_jobs()[1:]}}, "attempt 1 does not have each job"),
            "the build lost its Mac too": now(other, macos_arm64=lost(RELEASE_MAC)),
            "a build was skipped": now(other, linux_aarch64={"conclusion": "skipped"}), "a build failed": now(other, linux_aarch64={"conclusion": "failure"}),
            "plan was skipped": now(other, plan={"conclusion": "skipped"}), "the dry run ran as well": now(other, dry_run={"conclusion": "success"}),
            "a job nobody knows was skipped": ({"jobs": drafted() + [job("new", "skipped")]}, once),
            **{f"the release job: {c!r}": now("the release job was not skipped", release={"conclusion": c}) for c in ("failure", "cancelled", "timed_out", None)},
            "the release job still runs": now("the release job was not skipped", release={"status": "in_progress"}),
            "the release job had no runner": now("the release job was not skipped", release={"runner_id": 0}),
            "the release job had no step": now("the release job was not skipped", release={"steps": []}),
            "two release jobs": ({"jobs": drafted() + [job(RELEASE_JOB)]}, "the release job was not skipped"),
            "nobody knows when it began": now("is not known", release={"started_at": None}), "nobody knows when it ended": now("is not known", release={"completed_at": ""}),
            **{f"its ID is {i!r}": now("not known by its ID", check={"id": i}) for i in (None, 0, -1, str(CHECK), True, float(CHECK))},
            "it is another run's": now("not known by its ID", check={"run_id": RUN + 1}), "another attempt's": now("not known by its ID", check={"run_attempt": 2}),
            "earlier it failed": before(ran, check=job(DRAFT_MAC, "failure")), "earlier it had a step": before(ran, check={"steps": [{"name": "x"}]}),
            "earlier it succeeded": before(ran, check=job(DRAFT_MAC)), "earlier it was not there": ({"attempts": two, "jobs": drafted(2), "earlier": {1: drafted()[:-1]}}, once),
            "skipped again after it had run": ({"attempts": three, "jobs": drafted(3), "earlier": {1: drafted()}}, "skipped in attempt 2, after it had run"),
            "skipped again between two that show it": ({"attempts": three + (PERSON,), "jobs": drafted(4), "earlier": {2: drafted(2)}}, "skipped in attempt 3, after it had run"),
            **{f"without a release, the check was there before: {c}": ({"attempts": two, "jobs": drafted(2), "earlier": {1: release_jobs()[:-1] + [one]}}, "was not skipped in attempt 1, without a release")
               for c, one in (("lost", lost(DRAFT_MAC)), ("failed", job(DRAFT_MAC, "failure")), ("passed", job(DRAFT_MAC)), ("waiting", job(DRAFT_MAC, "skipped", status="queued")))},
            **{f"the release job ran twice: another {key}": before("the release job of attempt 1 is another one", release={key: value})
               for key, value in (("started_at", "2027-01-02T09:00:00Z"), ("completed_at", "2027-01-02T10:36:25Z"), ("runner_id", 99))},
            "earlier the release job failed": before("the release job of attempt 1 is another one", release={"conclusion": "failure"}),
            "the release job was made, then is skipped": ({"attempts": two, "earlier": {1: drafted()}}, "not skipped in attempt 1"),
            "the run was cancelled": ({"jobs": drafted(), "run": {"conclusion": "cancelled"}}, "it ended as cancelled"),
            "on main": ({"name": "main", "jobs": drafted()}, "the release job was not skipped"),
            "the tag went": ({"jobs": drafted(), "ref": {"object": {"type": "commit", "sha": COMMIT}}}, "not an annotated tag"),
            "just under 30 minutes": now("seconds since the Mac was lost", check={"completed_at": ago(30 * MINUTE - 20)}),
            "8 hours": ({"jobs": drafted(), "run": {"created_at": ago(hours)}}, "8 hours ago or more"),
            "eight retries": ({"attempts": (PERSON,) + (BOT,) * 8, "jobs": drafted(9)}, "no retry after 8"),
            "an incomplete list": ({"jobs": drafted(), "count": lambda page, real: real + 1}, "the list of jobs"),
        }, False)
        public = World(jobs=drafted())
        public.answers[f"/repos/{REPO}/releases/tags/{TAG}"] = {"draft": False}
        eligible, text, _ = self.decide(public)
        self.assertFalse(eligible)
        self.assertIn("a release is public for the tag", text)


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
        third = {"attempts": (PERSON, BOT, BOT), "waited": True}
        for arguments in ({}, {"name": "main"}, MAIN, PULL, {**MAIN, **third}, {**PULL, **third}, {"attempts": (PERSON, BOT, PERSON)}):
            r, world = self.after_the_decision(**arguments)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("HTTP 201", r.stdout)
            self.assertEqual(posts(world), [f"{BASE}/runs/{RUN}/rerun-failed-jobs"])
            self.assertEqual(world.log[-2:], [("GET", f"{BASE}/runs/{RUN}"), ("POST", posts(world)[0])])
            # The jobs of every attempt and of the wait for a release; of the last one and of a wait, if any, for macos.yml.
            read = 1 + bool(arguments.get("waited")) if arguments.get("file") else len(arguments.get("attempts", "1")) + 1
            self.assertEqual(sum("/jobs?" in path for _, path in world.log[:-2]), read, "it did not decide again")

    def test_the_drafts_check_is_asked_for_alone_and_once(self):
        ref, public = f"/repos/{REPO}/git/ref/tags/{TAG}", f"/repos/{REPO}/releases/tags/{TAG}"
        two = {"attempts": (PERSON, BOT), "jobs": drafted(2), "earlier": {1: drafted()}}
        for arguments in ({"jobs": drafted()}, two):
            r, world = self.after_the_decision(**arguments)
            self.assertEqual((r.returncode, posts(world)), (0, [f"{BASE}/jobs/{CHECK}/rerun"]), r.stdout + r.stderr)
            self.assertEqual(world.log[-2:], [("GET", f"{BASE}/runs/{RUN}"), ("POST", posts(world)[0])])
            self.assertIn(("GET", public), world.log)
        last = lambda world: world.jobs[RUN, 1][-1]
        for case, change in {
            "it has a step now": lambda world: last(world).update(steps=[{"name": "x"}]),
            "it is another job now": lambda world: last(world).update(id=CHECK + 1),
            "the release job is another now": lambda world: next(j for j in world.jobs[RUN, 1] if j["name"] == RELEASE_JOB).update(conclusion="failure"),
            "the draft was published": lambda world: world.answers.update({public: {"draft": False}}),
            "the tag was removed": lambda world: world.answers.pop(ref),
            "the run was cancelled": lambda world: world.answers[f"{BASE}/runs/{RUN}"].update(conclusion="cancelled"),
            "the release job is skipped now: never as failed jobs": lambda world: world.jobs.update({(RUN, 1): release_jobs()}),
        }.items():
            r, world = self.after_the_decision(change, jobs=drafted())
            self.assertEqual((r.returncode, posts(world)), (1, []), f"{case}: {r.stdout}{r.stderr}")
        # Another execution of the release job, as good as the first: what was agreed on is that first one.
        for key, value in (("started_at", "2027-01-02T10:36:01Z"), ("completed_at", "2027-01-02T10:36:25Z"), ("runner_id", 99)):
            def another(world):
                for jobs in (world.jobs[RUN, n] for n in range(1, world.attempt + 1)):
                    next(j for j in jobs if j["name"] == RELEASE_JOB)[key] = value
            for arguments in ({"jobs": drafted()}, {**two, "jobs": drafted(2), "earlier": {1: drafted()}}):
                r, world = self.after_the_decision(another, **arguments)
                self.assertEqual((r.returncode, posts(world)), (1, []), f"{key}: {r.stdout}{r.stderr}")
                self.assertIn("not what was decided on", r.stderr)
        r, world = self.after_the_decision(lambda world: world.answers[f"{BASE}/runs/{RUN}"].update(run_attempt=2, status="queued", conclusion=None), jobs=drafted())
        self.assertEqual((r.returncode, posts(world)), (0, []), "a person pressed")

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

    def test_a_macos_retry_is_not_asked_when_something_changed_in_between(self):
        run, pulls = f"{BASE}/runs/{RUN}", PULLS + "some-branch&per_page=100"

        def pressed(world):
            n = world.answers[run]["run_attempt"] + 1
            world.answers[run].update(run_attempt=n)
            world.jobs[RUN, n] = [lost(MAC)]
            world.answers[f"{BASE}/runs/{RUN}/attempts/{n}"] = {"run_attempt": n, "triggering_actor": {"login": PERSON}}

        def ran(world):
            world.jobs[RUN, world.attempt][0].update(steps=[{"name": "Set up job"}])
        for third in ({}, {"attempts": (PERSON, BOT, BOT), "waited": True}):
            for case, code, arguments, change in [
                ("closed", 1, PULL, lambda world: world.answers.update({pulls: []})),
                ("made a draft", 1, PULL, lambda world: world.answers[pulls][0].update(draft=True)),
                ("a newer commit", 1, PULL, lambda world: world.answers[pulls][0]["head"].update(sha=OTHER)),
                ("closed, and a new one on the same commit", 1, PULL, lambda world: world.answers.update({pulls: [pull("some-branch", number=78, created_at=ago(MINUTE))]})),
                ("another, as old as it, on the same commit", 1, PULL, lambda world: world.answers[pulls][0].update(number=78)),
                ("main went on", 1, MAIN, lambda world: world.answers[f"/repos/{REPO}/git/ref/heads/main"]["object"].update(sha=OTHER)),
                ("the job has a step now", 1, MAIN, ran),
                ("a person pressed: it runs", 0, PULL, lambda world: world.answers[run].update(run_attempt=9, status="queued", conclusion=None)),
                ("a person pressed: lost again", 0, PULL, pressed),
                ("a person pressed on main: lost again", 0, MAIN, pressed),
            ]:
                r, world = self.after_the_decision(change, **arguments, **third)
                if case.endswith("lost again") and not third:
                    # Started by the older attempt's end: that attempt is over. The new one has its own.
                    self.assertIn("attempt 1 is no longer the latest", r.stdout)
                self.assertEqual((r.returncode, posts(world)), (code, []), f"{case}: {r.stdout}{r.stderr}")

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
            self.assertIn("8 hours ago or more; the rest is a person's; nothing asked", r.stdout)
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
        for one, actions in ((decide, "read"), (retry, "write")):
            self.assertIn(f"\n    permissions:\n      actions: {actions}\n      contents: read\n      pull-requests: read\n    ", one)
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

    def test_a_wait_holds_nothing_and_is_long_enough(self):
        ended = "github.event.workflow_run.conclusion != 'success'"
        for waiting, word, condition, before, waits in (
            (WAITING, "release", f"    if: github.event.workflow_run.event == 'push' && {ended}\n", 0, 8),
            (WAITING_MACOS, "macos", f"""    if: >-
      github.event.workflow_run.run_attempt > 2
      && github.event.workflow_run.run_attempt <= 20
      && {ended}
      && github.event.workflow_run.head_repository.full_name == github.repository
      && (github.event.workflow_run.event == 'pull_request' || github.event.workflow_run.event == 'push')
""", 2, 6)):
            self.assertEqual(re.findall(r"^ *permissions:.*$", waiting, re.M), ["permissions: {}", "    permissions: {}"])
            for no in ("secrets", "vars.", "token", "uses:", "write"):
                self.assertNotIn(no, "\n".join(l for l in waiting.splitlines() if not l.startswith("#")))
            slept = int(re.search(r"\n        run: sleep ([0-9]+)\n$", waiting)[1])
            limit = int(re.search(r"\n    timeout-minutes: ([0-9]+)\n", waiting)[1])
            self.assertGreaterEqual(slept, 30 * MINUTE + 5 * MINUTE)
            self.assertGreater(limit * MINUTE, slept)
            # All of them fit: 25 minutes for the first attempt, 15 for each that is lost after it.
            self.assertLess(25 * MINUTE + waits * slept + (before + waits - 1) * 15 * MINUTE, 8 * 60 * MINUTE)
            # Its own names are the ones that the script reads back.
            self.assertIn(f'\nrun-name: "{word} run ${{{{ github.event.workflow_run.id }}}}"\n', waiting)
            self.assertIn("\n    name: wait (after attempt ${{ github.event.workflow_run.run_attempt }})\n", waiting)
            self.assertEqual(len(re.findall(r"^  [a-z-]+:$", waiting.split("\njobs:\n")[1], re.M)), 1, "one job")
            self.assertIn("\n" + condition, waiting)
            # A later attempt of the same run, and nothing else, ends it.
            name = re.match("name: (.*)\n", waiting)[1]
            self.assertIn(f"\n  group: {name}-${{{{ github.event.workflow_run.id }}}}\n  cancel-in-progress: true\n", waiting)

    def test_one_at_a_time_per_run_on_both_ways(self):
        # The wait's name and the name made for a run that ended are the same text.
        group = "macos-no-runner-${{ github.event.workflow_run.event == 'workflow_run' && github.event.workflow_run.display_title || format('macos run {0}', github.event.workflow_run.id) }}"
        self.assertIn(f"\n  group: {group}\n  cancel-in-progress: false\n", WORKFLOW)

    def test_the_names_they_look_for_are_the_workflows_own(self):
        """A renamed job or workflow would silently stop the retry, or its release check."""
        release, macos = ((FILES / f).read_text() for f in ("release.yml", "macos.yml"))
        self.assertTrue(release.startswith("name: release\n"))
        self.assertTrue(macos.startswith("name: macos\n"))
        self.assertTrue(WAITING.startswith("name: macos-no-runner-wait\n"))
        self.assertTrue(WAITING_MACOS.startswith("name: macos-no-runner-wait-macos\n"))
        self.assertIn("\n    workflows: [macos, macos-no-runner-wait, macos-no-runner-wait-macos]\n", WORKFLOW)
        self.assertIn("\n    workflows: [macos]\n", WAITING_MACOS)
        self.assertIn("\n    workflows: [release]\n", WAITING)
        self.assertEqual(release.count("\n    name: macos arm64 ("), 1)
        self.assertEqual(release.count("\n    name: release ("), 1)
        self.assertEqual(release.count("\n    name: " + DRAFT_MAC + "\n"), 1)
        self.assertEqual(release.count("\n    name: dry run ("), 1)
        self.assertEqual(macos.count("\n    name: macos ("), 1)

    def test_no_job_needs_the_drafts_check(self):
        """GitHub runs a job asked for by its ID together with every job that needs it."""
        jobs = (FILES / "release.yml").read_text().split("\njobs:\n")[1]
        needs = re.findall(r"^    needs: *(.*(?:\n      .*)*)", jobs, re.M)
        self.assertGreaterEqual(len(needs), 3)
        self.assertEqual([n for n in needs if "draft-on-mac" in n], [])
        self.assertEqual(jobs.count("\n  draft-on-mac:\n"), 1)


if __name__ == "__main__":
    unittest.main()
