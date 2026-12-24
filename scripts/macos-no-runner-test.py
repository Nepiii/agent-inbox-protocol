"""Tests of .github/workflows/macos-no-runner.yml (Decision 012): its two scripts, taken
from the workflow file itself, run against a local stand-in for GitHub's API that serves
synthetic run and job records shaped like the API's. Nothing here reaches GitHub.

Run: python3 -I scripts/macos-no-runner-test.py
"""
import copy
import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import textwrap
import threading
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORKFLOW = (ROOT / ".github/workflows/macos-no-runner.yml").read_text()
REPO = "example-owner/example-repo"
RUN = 1000001
WORKFLOW_ID = 4242
RELEASE_ID = 4343
TAG, COMMIT, TAG_OBJECT = "v0.1.2", "c" * 40, "d" * 40
NO_TAG = {"tag": "", "tag_object": "", "commit": ""}


def script(marker):
    """The script between `<<'MARKER'` and its closing line, as the shell gives it."""
    start = WORKFLOW.index(f"<<'{marker}'\n") + len(f"<<'{marker}'\n")
    end = WORKFLOW.index(f"\n          {marker}\n", start)
    return textwrap.dedent(WORKFLOW[start:end]) + "\n"


def run_record(**changes):
    record = {
        "id": RUN, "run_attempt": 1, "status": "completed", "conclusion": "cancelled",
        "event": "pull_request", "head_branch": "some-branch",
        "path": ".github/workflows/macos.yml", "workflow_id": WORKFLOW_ID,
        "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO},
    }
    record.update(changes)
    return record


def release_run(**changes):
    """A dry run of the release workflow, on the push of a commit to main."""
    return run_record(**{"event": "push", "head_branch": "main", "workflow_id": RELEASE_ID,
                         "path": ".github/workflows/release.yml", **changes})


def tag_run(**changes):
    """A version tag's release run whose macOS job got no runner, as on 2026-12-24."""
    return release_run(**{"head_branch": TAG, "head_sha": COMMIT, "conclusion": "failure", **changes})


def tag_answers(attempts=("a-person",), earlier=None, ref=None, target=None):
    """The API's further answers for a tag's run: the tag, and each attempt (who asked for it,
    its jobs: `earlier` gives those of an earlier attempt that differ)."""
    base = f"/repos/{REPO}"
    answers = {
        f"{base}/git/ref/tags/{TAG}": {"ref": "refs/tags/" + TAG, "object": {"type": "tag", "sha": TAG_OBJECT}, **(ref or {})},
        f"{base}/git/tags/{TAG_OBJECT}": {"tag": TAG, "object": {"type": "commit", "sha": COMMIT, **(target or {})}},
    }
    for n, who in enumerate(attempts, 1):
        path = f"{base}/actions/runs/{RUN}/attempts/{n}"
        answers[path] = {"id": RUN, "run_attempt": n, "triggering_actor": who if who is None else {"login": who}}
        if n < len(attempts):
            listed = (earlier or {}).get(n, release_jobs())
            answers[path + "/jobs"] = {"total_count": len(listed), "jobs": listed}
    return answers


def release_jobs(macos=None, release=None):
    # The jobs of a dry run whose macOS job got no runner, as GitHub gave them on 2026-12-22.
    ran = {"conclusion": "success", "runner_id": 7, "runner_name": "GitHub Actions 7", "steps": [{"name": "x"}]}
    skipped = {"conclusion": "skipped", "runner_id": None, "runner_name": None}
    return [macos_job(name="plan (exact commit; tag checks)", **ran),
            macos_job(name="linux x86_64 (tests, release build, checks, tar)", **ran),
            macos_job(name="linux x86_64 static musl (tests, release build, checks, tar)", **ran),
            macos_job(name="linux aarch64 (tests, release build, checks, tar)", **ran),
            macos_job(name="macos arm64 (tests, release build, checks, tar)", **(macos or {})),
            macos_job(name="release (checksums, provenance attestation, draft release)", **(release or skipped)),
            macos_job(name="dry run (nothing uploaded, attested or released)", **skipped)]


def macos_job(**changes):
    # The shape GitHub gave on 2026-12-10 for a job that got no runner.
    job = {
        "name": "macos (owner program for Apple silicon, built and tested)",
        "status": "completed", "conclusion": "cancelled", "runner_id": 0, "runner_name": "",
        "steps": [], "started_at": "2026-01-01T00:00:00Z", "completed_at": "2026-01-01T00:15:01Z",
    }
    job.update(changes)
    return job


class Api:
    """A stand-in for the API: fixed answers by path, and a log of every request."""

    def __init__(self, run, jobs, page_size=100, count=lambda page, real: real, more=None):
        """`count(page, real)` is the total_count the API gives on that page (None: none)."""
        self.run, self.jobs, self.page_size, self.count = run, jobs, page_size, count
        self.more = more or {}
        self.log = []
        api = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def answer(self, status, body=None):
                data = json.dumps(body).encode() if body is not None else b""
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                api.log.append(("GET", self.path))
                path, _, query = self.path.partition("?")
                if path in api.more:
                    return self.answer(200, copy.deepcopy(api.more[path]))
                for file, workflow_id in (("macos.yml", WORKFLOW_ID), ("release.yml", RELEASE_ID)):
                    if path == f"/repos/{REPO}/actions/workflows/{file}":
                        return self.answer(200, {"id": workflow_id, "path": ".github/workflows/" + file})
                if path == f"/repos/{REPO}/actions/runs/{RUN}":
                    return self.answer(200, copy.deepcopy(api.run))
                prefix = f"/repos/{REPO}/actions/runs/{RUN}/attempts/{api.run['run_attempt']}/jobs"
                if path == prefix:
                    page = int(dict(p.split("=") for p in query.split("&"))["page"])
                    size = api.page_size
                    batch = api.jobs[(page - 1) * size:page * size]
                    body = {"jobs": batch}
                    count = api.count(page, len(api.jobs))
                    if count is not None:
                        body["total_count"] = count
                    return self.answer(200, body)
                return self.answer(404, {"message": "Not Found"})

            def do_POST(self):
                api.log.append(("POST", self.path))
                if self.path == f"/repos/{REPO}/actions/runs/{RUN}/rerun-failed-jobs":
                    return self.answer(201)
                return self.answer(404, {"message": "Not Found"})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def execute(code, api, env):
    with tempfile.TemporaryDirectory() as tmp:
        out, summary = pathlib.Path(tmp, "out"), pathlib.Path(tmp, "summary")
        out.write_text("")
        summary.write_text("")
        full = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "GITHUB_API_URL": api.url,
                "GH_TOKEN": "synthetic-token", "REPO": REPO,
                "GITHUB_OUTPUT": str(out), "GITHUB_STEP_SUMMARY": str(summary), **env}
        r = subprocess.run([sys.executable, "-I", "-"], input=code, text=True, env=full,
                           capture_output=True, timeout=60)
        outputs = dict(line.split("=", 1) for line in out.read_text().splitlines() if "=" in line)
        return r, outputs, summary.read_text()


class Decide(unittest.TestCase):
    def decide(self, run, jobs, switch="", run_id=str(RUN), page_size=100, count=lambda page, real: real, more=None):
        api = Api(run, jobs, page_size, count, more)
        try:
            r, outputs, summary = execute(script("POLICY"), api, {"RUN_ID": run_id, "SWITCH": switch})
        finally:
            api.close()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("POST", [m for m, _ in api.log], "the deciding script made a request that writes")
        self.assertIn(summary.strip(), r.stdout)
        return outputs, r.stdout

    def test_a_macos_job_with_no_runner_is_eligible(self):
        outputs, text = self.decide(run_record(), [macos_job()])
        self.assertEqual(outputs, {"eligible": "true", "authorized": "false", "run_id": str(RUN), "attempt": "1", **NO_TAG})
        self.assertIn("got no runner", text)
        self.assertIn("901 s", text)
        self.assertIn("a person should re-run its failed jobs (retry switch off)", text)

    def test_the_switch_is_on_only_when_it_is_exactly_on(self):
        for value, said in [("on", "on"), ("", "off"), ("On", "off"), ("ON", "off"), ("true", "off"), ("on ", "off")]:
            outputs, text = self.decide(run_record(), [macos_job()], switch=value)
            self.assertIn(f"(retry switch {said})", text, value)
            self.assertEqual(outputs["authorized"], "true" if said == "on" else "false", value)
        # Never authorized for a run that is not eligible, switch on or not.
        outputs, _ = self.decide(run_record(run_attempt=3), [macos_job()], switch="on")
        self.assertEqual((outputs["eligible"], outputs["authorized"]), ("false", "false"))

    def test_the_write_job_runs_on_the_authorization_alone(self):
        # Expressions compare strings without case, so the switch is never compared in one:
        # the write job's only condition is the decide job's exact "true".
        retry = WORKFLOW[WORKFLOW.index("\n  retry:\n"):]
        self.assertIn("\n    if: needs.decide.outputs.authorized == 'true'\n", retry)
        self.assertEqual([l for l in WORKFLOW.splitlines() if l.strip().startswith("if:")],
                         ["    if: needs.decide.outputs.authorized == 'true'"])
        self.assertIn("\n    needs: decide\n", retry)
        # Only the retry job may write; the workflow and the decide job read at most.
        grants = [n for n, l in enumerate(WORKFLOW.splitlines()) if l.strip().endswith(": write")]
        self.assertEqual(len(grants), 1)
        self.assertLess(WORKFLOW[:WORKFLOW.index("\n  retry:\n")].count("\n"), grants[0])
        self.assertIn("\npermissions: {}\n", WORKFLOW)

    def test_an_incomplete_or_malformed_list_of_jobs_is_never_enough(self):
        jobs = [macos_job()] + [macos_job(name=f"ok {n}", conclusion="success", runner_id=n + 1) for n in range(3)]
        for case, count in {
            "no count": lambda page, real: None,
            "a count that is not a number": lambda page, real: "4",
            "more jobs said than given (an empty page early)": lambda page, real: real + 2,
            "fewer jobs said than given": lambda page, real: real - 1,
            "a count that changes between pages": lambda page, real: real if page == 1 else real + 1,
        }.items():
            outputs, text = self.decide(run_record(), jobs, switch="on", page_size=2, count=count)
            self.assertEqual((outputs["eligible"], outputs["authorized"]), ("false", "false"), f"{case}: {text}")
        # The same list, complete and consistent: eligible (control).
        outputs, _ = self.decide(run_record(), jobs, switch="on", page_size=2)
        self.assertEqual((outputs["eligible"], outputs["authorized"]), ("true", "true"))

    def test_a_push_to_main_and_the_second_attempt_are_eligible(self):
        outputs, _ = self.decide(run_record(event="push", head_branch="main"), [macos_job()])
        self.assertEqual(outputs["eligible"], "true")
        outputs, _ = self.decide(run_record(run_attempt=2), [macos_job()])
        self.assertEqual(outputs["eligible"], "true")

    def test_what_is_never_retried(self):
        cases = {
            "attempt 3": (run_record(run_attempt=3), [macos_job()]),
            "a fork's pull request": (run_record(head_repository={"full_name": "someone/fork"}), [macos_job()]),
            "another repository": (run_record(repository={"full_name": "someone/other"}), [macos_job()]),
            "another workflow file": (run_record(path=".github/workflows/ci.yml"), [macos_job()]),
            "the release file with macos.yml's ID": (release_run(workflow_id=WORKFLOW_ID), release_jobs()),
            "another workflow ID": (run_record(workflow_id=WORKFLOW_ID + 1), [macos_job()]),
            "a push to another branch": (run_record(event="push", head_branch="feature"), [macos_job()]),
            "a tag push": (run_record(event="push", head_branch="v0.1.1"), [macos_job()]),
            "a manual run": (run_record(event="workflow_dispatch"), [macos_job()]),
            "a successful run": (run_record(conclusion="success"), [macos_job(conclusion="success", runner_id=7)]),
            "a run not completed": (run_record(status="in_progress"), [macos_job()]),
            "a job that ran and failed": (run_record(conclusion="failure"), [macos_job(conclusion="failure", runner_id=7, runner_name="r", steps=[{"name": "x"}])]),
            "cancelled with a runner": (run_record(), [macos_job(runner_id=7, runner_name="GitHub Actions 7")]),
            "a runner ID without a name": (run_record(), [macos_job(runner_id=7)]),
            "a runner name without an ID": (run_record(), [macos_job(runner_name="GitHub Actions 7")]),
            "cancelled with steps": (run_record(), [macos_job(steps=[{"name": "Set up job"}])]),
            "another job's name": (run_record(), [macos_job(name="linux (tests)")]),
            "no job at all": (run_record(), []),
            "another job failed beside it": (run_record(), [macos_job(), macos_job(name="extra", conclusion="failure", runner_id=3)]),
        }
        for case, (run, jobs) in cases.items():
            outputs, text = self.decide(run, jobs)
            self.assertEqual(outputs.get("eligible"), "false", f"{case}: {text}")
            self.assertIn("nothing to do", text, case)

    def test_a_release_dry_run_on_main_is_eligible_at_most_twice(self):
        for attempt, expected in [(1, "true"), (2, "true"), (3, "false")]:
            outputs, text = self.decide(release_run(run_attempt=attempt), release_jobs(), switch="on")
            self.assertEqual((outputs["eligible"], outputs["authorized"]), (expected, expected), text)
        outputs, _ = self.decide(release_run(), release_jobs())
        self.assertEqual((outputs["eligible"], outputs["authorized"]), ("true", "false"), "the switch is off")

    def tag(self, attempts=("a-person",), run=None, jobs=None, **answers):
        outputs, text = self.decide(tag_run(run_attempt=len(attempts), **(run or {})), release_jobs() if jobs is None else jobs,
                                    switch="on", more=tag_answers(attempts, **answers))
        self.assertEqual(outputs["eligible"], outputs["authorized"])
        return outputs["authorized"], text

    def test_a_version_tags_run_is_retried_at_most_twice_whoever_pressed_before(self):
        bot = "github-actions[bot]"
        for attempts, expected in [
            (("a-person",), "true"),
            (("a-person", bot), "true"),
            (("a-person", bot, bot), "false"),
            # A person's own re-runs do not use the two retries up, and do not renew them.
            (("a-person", "a-person", "a-person", "a-person"), "true"),
            (("a-person", "a-person", "a-person", "a-person", bot), "true"),
            (("a-person", "a-person", "a-person", "a-person", bot, bot), "false"),
            (("a-person", bot, bot, "a-person"), "false"),
            # The first attempt is the push of the tag, whoever pushed it: never a retry.
            ((bot, bot), "true"),
            (("a-person",) * 20, "true"),
            (("a-person",) * 21, "false"),
        ]:
            authorized, text = self.tag(attempts)
            self.assertEqual(authorized, expected, f"{attempts}: {text}")
        _, text = self.tag(("a-person", bot, bot))
        self.assertIn("it was retried 2 times already; a person re-runs its failed jobs", text)
        # A candidate's tag as well; and with the switch off, only a report.
        name = "v0.2.0-rc.1"
        more = {k.replace(TAG, name): v for k, v in tag_answers(ref={"ref": "refs/tags/" + name}).items()}
        for switch, expected in [("on", "true"), ("", "false"), ("On", "false")]:
            outputs, text = self.decide(tag_run(head_branch=name), release_jobs(), switch=switch, more=more)
            self.assertEqual((outputs["eligible"], outputs["authorized"]), ("true", expected), text)

    def test_a_tags_run_is_left_to_a_person_unless_only_the_runner_was_missing(self):
        real = {"conclusion": "success", "runner_id": 7, "runner_name": "GitHub Actions 7", "steps": [{"name": "x"}]}
        failed = {**real, "conclusion": "failure"}
        two = ("a-person", "a-person")
        for case, arguments in {
            "the run was cancelled": {"run": {"conclusion": "cancelled"}},
            "the run timed out": {"run": {"conclusion": "timed_out"}},
            "the run succeeded": {"run": {"conclusion": "success"}},
            "the run is not completed": {"run": {"status": "in_progress", "conclusion": None}},
            "started by hand on the tag": {"run": {"event": "workflow_dispatch"}},
            "from a fork": {"run": {"head_repository": {"full_name": "someone/fork"}}},
            "the macOS job ran and failed": {"jobs": release_jobs(macos=failed)},
            "the macOS job was cancelled with a step begun": {"jobs": release_jobs(macos={"steps": [{"name": "x"}]})},
            "the release job ran": {"jobs": release_jobs(release=real)},
            "the release job failed": {"jobs": release_jobs(release=failed)},
            "the release job ran in an earlier attempt": {"attempts": two, "answers": {"earlier": {1: release_jobs(release=real)}}},
            "the release job failed in an earlier attempt": {"attempts": two, "answers": {"earlier": {1: release_jobs(release=failed)}}},
            "no release job in an earlier attempt": {"attempts": two, "answers": {"earlier": {1: []}}},
            "a Linux job failed too": {"jobs": release_jobs() + [macos_job(name="another linux job", conclusion="failure", runner_id=8)]},
            "nobody named for an attempt": {"attempts": ("a-person", None)},
            "an empty name for an attempt": {"attempts": ("a-person", "")},
            "the tag now points at another commit": {"answers": {"target": {"sha": "e" * 40}}},
            "the tag points at no commit": {"answers": {"target": {"type": "tree"}}},
            "a lightweight tag": {"answers": {"ref": {"object": {"type": "commit", "sha": COMMIT}}}},
            "another tag's answer": {"answers": {"ref": {"ref": "refs/tags/v0.1.20"}}},
            "the run names no commit": {"run": {"head_sha": None}, "answers": {"target": {"sha": None}}},
        }.items():
            answers = arguments.pop("answers", {})
            authorized, text = self.tag(**arguments, **answers)
            self.assertEqual(authorized, "false", f"{case}: {text}")
            if case == "a lightweight tag":
                self.assertIn("the version tag is not an annotated tag", text)
        # A branch named like a version, or a tag that is gone: there is no such tag to read.
        outputs, text = self.decide(tag_run(), release_jobs(), switch="on", more={})
        self.assertEqual(outputs["authorized"], "false")
        self.assertIn("the version tag could not be read (HTTP 404)", text)
        # Names that are not a version's.
        for name in ("v1", "v0.1.2-beta", "v0.1.2/x", "xv0.1.2", "v0.1.2\n", "V0.1.2", None, ""):
            outputs, text = self.decide(tag_run(head_branch=name), release_jobs(), switch="on", more=tag_answers())
            self.assertEqual(outputs["authorized"], "false", f"{name!r}: {text}")
            self.assertIn("neither to main nor of a version tag", text)
        # Only the release workflow has a tag's run.
        _, text = self.decide(run_record(event="push", head_branch=TAG, head_sha=COMMIT, conclusion="failure"), [macos_job()],
                              switch="on", more=tag_answers())
        self.assertIn("neither to main nor of a version tag", text)
        # The same shapes, whole (control).
        self.assertEqual(self.tag(two)[0], "true")

    def test_a_release_run_that_is_neither_on_main_nor_a_tags_is_never_retried(self):
        real = {"conclusion": "success", "runner_id": 7, "runner_name": "GitHub Actions 7", "steps": [{"name": "x"}]}
        cases = {
            "another branch's run": (release_run(head_branch="feature"), release_jobs()),
            "a pull request's dry run": (release_run(event="pull_request", head_branch="notes"), release_jobs()),
            "a manual run": (release_run(event="workflow_dispatch"), release_jobs()),
            "the release job ran": (release_run(), release_jobs(release=real)),
            "the release job was cancelled": (release_run(), release_jobs(release={"conclusion": "cancelled"})),
            "no release job in the list": (release_run(), [j for j in release_jobs() if not j["name"].startswith("release (")]),
            "two release jobs": (release_run(), release_jobs() + [release_jobs()[5]]),
            "the macOS job ran and failed": (release_run(conclusion="failure"), release_jobs(macos={**real, "conclusion": "failure"})),
            "a Linux job failed too": (release_run(conclusion="failure"), release_jobs() + [macos_job(name="another linux job", conclusion="failure", runner_id=8)]),
            "only the other workflow's job name": (release_run(), [j for j in release_jobs() if not j["name"].startswith("macos")] + [macos_job()]),
        }
        for case, (run, jobs) in cases.items():
            outputs, text = self.decide(run, jobs, switch="on")
            self.assertEqual((outputs["eligible"], outputs["authorized"]), ("false", "false"), f"{case}: {text}")
        self.assertIn("the release job was not skipped", self.decide(release_run(), release_jobs(release=real), switch="on")[1])

    def test_missing_or_doubled_data_is_never_evidence_of_no_runner(self):
        """Each field must be there with exactly the value GitHub gives; one macOS job only."""
        def without(field):
            job = macos_job()
            del job[field]
            return job

        broken = {f"no {f}": without(f) for f in ("status", "conclusion", "runner_id", "runner_name", "steps")}
        for field, values in {"runner_id": (None, "0", False, 0.5), "runner_name": (None, 0), "steps": (None, {}, "")}.items():
            for value in values:
                broken[f"{field} {value!r}"] = macos_job(**{field: value})
        mac = "macos arm64 (tests, release build, checks, tar)"
        for case, job in broken.items():
            others = [j for j in release_jobs() if j["name"] != mac]
            for run, jobs in ((run_record(), [job]), (release_run(), others + [{**job, "name": mac}])):
                outputs, text = self.decide(run, jobs, switch="on")
                self.assertEqual((outputs["eligible"], outputs["authorized"]), ("false", "false"), f"{case}: {text}")
        for case, run, jobs in [
            ("two macOS jobs", run_record(), [macos_job(), macos_job()]),
            ("two release macOS jobs", release_run(), release_jobs() + [macos_job(name=mac)]),
            ("a macOS job that ran beside it", run_record(), [macos_job(), macos_job(conclusion="success", runner_id=7, runner_name="r")]),
            ("no workflow ID", run_record(workflow_id=None), [macos_job()]),
            ("a workflow ID as text", run_record(workflow_id=str(WORKFLOW_ID)), [macos_job()]),
            ("a release job not completed", release_run(), release_jobs(release={"conclusion": "skipped", "status": "queued"})),
        ]:
            outputs, text = self.decide(run, jobs, switch="on")
            self.assertEqual((outputs["eligible"], outputs["authorized"]), ("false", "false"), f"{case}: {text}")
        # The control: the same shapes, whole and single.
        for run, jobs in ((run_record(), [macos_job()]), (release_run(), release_jobs())):
            outputs, _ = self.decide(run, jobs, switch="on")
            self.assertEqual((outputs["eligible"], outputs["authorized"]), ("true", "true"))

    def test_the_names_it_looks_for_are_the_workflows_own(self):
        """A renamed job or workflow would silently stop the retry, or its release check."""
        release = (ROOT / ".github/workflows/release.yml").read_text()
        macos = (ROOT / ".github/workflows/macos.yml").read_text()
        self.assertTrue(release.startswith("name: release\n"))
        self.assertTrue(macos.startswith("name: macos\n"))
        self.assertIn("\n    workflows: [macos, release]\n", WORKFLOW)
        self.assertEqual(release.count("\n    name: macos arm64 ("), 1)
        self.assertEqual(release.count("\n    name: release ("), 1)
        self.assertEqual(macos.count("\n    name: macos ("), 1)

    def test_a_run_id_that_is_not_a_number_is_not_used(self):
        outputs, text = self.decide(run_record(), [macos_job()], run_id="1; echo x")
        self.assertEqual(outputs, {"eligible": "false", "authorized": "false", "run_id": "", "attempt": "", **NO_TAG})
        self.assertIn("not a number", text)

    def test_skipped_jobs_beside_it_are_expected_and_every_page_is_read(self):
        jobs = [macos_job(name=f"skipped {n}", conclusion="skipped") for n in range(5)] + [macos_job()]
        outputs, _ = self.decide(run_record(), jobs, page_size=2)
        self.assertEqual(outputs["eligible"], "true")
        # A failure on the last page is seen too.
        jobs = [macos_job()] + [macos_job(name=f"ok {n}", conclusion="success", runner_id=n + 1) for n in range(4)]
        jobs.append(macos_job(name="late", conclusion="failure", runner_id=9))
        outputs, _ = self.decide(run_record(), jobs, page_size=2)
        self.assertEqual(outputs["eligible"], "false")


class Retry(unittest.TestCase):
    def retry(self, run, attempt="1", more=None, **tag):
        api = Api(run, [], more=more)
        try:
            r, _, _ = execute(script("RETRY"), api, {"RUN_ID": str(RUN), "ATTEMPT": attempt, "TAG": "", "TAG_OBJECT": "", "COMMIT": "",
                                                     **{k.upper(): v for k, v in tag.items()}})
        finally:
            api.close()
        return r, api.log

    def test_a_tags_retry_reads_the_tag_and_the_run_again_after_the_decision(self):
        """The two scripts one after the other, as the workflow runs them: what the first gives
        is what the second gets, and what changed in between is what the second must see."""
        api = Api(tag_run(), release_jobs(), more=tag_answers())
        try:
            r, given, _ = execute(script("POLICY"), api, {"RUN_ID": str(RUN), "SWITCH": "on"})
        finally:
            api.close()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(given, {"eligible": "true", "authorized": "true", "run_id": str(RUN), "attempt": "1",
                                 "tag": TAG, "tag_object": TAG_OBJECT, "commit": COMMIT})
        given = {k: given[k] for k in ("tag", "tag_object", "commit")}
        base = f"/repos/{REPO}"
        # Nothing changed: the tag, its object, the run, then the one request.
        r, log = self.retry(tag_run(), more=tag_answers(), **given)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(log, [("GET", f"{base}/git/ref/tags/{TAG}"), ("GET", f"{base}/git/tags/{TAG_OBJECT}"),
                               ("GET", f"{base}/actions/runs/{RUN}"), ("POST", f"{base}/actions/runs/{RUN}/rerun-failed-jobs")])
        other = "e" * 40
        replaced = tag_answers(ref={"object": {"type": "tag", "sha": other}})
        replaced[f"{base}/git/tags/{other}"] = {"tag": TAG, "object": {"type": "commit", "sha": COMMIT}}
        no_object = tag_answers()
        del no_object[f"{base}/git/tags/{TAG_OBJECT}"]
        for case, run, more, changed in [
            ("the tag was removed", {}, {}, {}),
            ("the tag was replaced, on the same commit", {}, replaced, {}),
            ("the tag became a lightweight one", {}, tag_answers(ref={"object": {"type": "commit", "sha": COMMIT}}), {}),
            ("the same sha, not as a tag object", {}, tag_answers(ref={"object": {"type": "commit", "sha": TAG_OBJECT}}), {}),
            ("the tag has no object in the answer", {}, tag_answers(ref={"object": None}), {}),
            ("the answer is another tag's", {}, tag_answers(ref={"ref": "refs/tags/v0.1.20"}), {}),
            ("the tag object cannot be read", {}, no_object, {}),
            ("the tag object names another commit", {}, tag_answers(target={"sha": other}), {}),
            ("the tag object names no commit", {}, tag_answers(target={"type": "tree"}), {}),
            ("a person cancelled the run", {"conclusion": "cancelled"}, tag_answers(), {}),
            ("the run is another tag's", {"head_branch": "v0.1.3"}, tag_answers(), {}),
            ("the run is of another commit", {"head_sha": other}, tag_answers(), {}),
            ("the run was not a push", {"event": "workflow_dispatch"}, tag_answers(), {}),
            ("the run is another workflow's", {"path": ".github/workflows/macos.yml"}, tag_answers(), {}),
            ("no tag was given", {}, tag_answers(), {"tag": ""}),
            ("no tag object was given", {}, tag_answers(), {"tag_object": ""}),
            ("no commit was given", {}, tag_answers(), {"commit": ""}),
            ("nothing of the tag was given", {}, tag_answers(), dict(NO_TAG)),
            ("a name that is not a version's", {"head_branch": "v1/../x"}, tag_answers(), {"tag": "v1/../x"}),
        ]:
            r, log = self.retry(tag_run(**run), more=more, **{**given, **changed})
            self.assertNotEqual(r.returncode, 0, case)
            self.assertIn("nothing asked", r.stderr, case)
            self.assertNotIn("Traceback", r.stderr, case)
            self.assertNotIn("POST", [m for m, _ in log], case)
            if changed and changed != NO_TAG:
                self.assertEqual(log, [], f"{case}: tag data that is not whole is not used at all")
        # Another attempt began, or it ended well: not an error, and nothing is asked.
        for run in ({"run_attempt": 2, "status": "queued", "conclusion": None}, {"run_attempt": 2}, {"status": "in_progress", "conclusion": None}, {"conclusion": "success"}):
            r, log = self.retry(tag_run(**run), more=tag_answers(), **given)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("nothing asked", r.stdout)
            self.assertNotIn("POST", [m for m, _ in log])

    def test_a_dry_run_on_main_is_asked_for_again_without_a_tag(self):
        r, log = self.retry(release_run())
        self.assertEqual((r.returncode, log[-1][0]), (0, "POST"), r.stderr)

    def test_it_reads_again_then_asks_once(self):
        r, log = self.retry(run_record())
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(log, [("GET", f"/repos/{REPO}/actions/runs/{RUN}"),
                               ("POST", f"/repos/{REPO}/actions/runs/{RUN}/rerun-failed-jobs")])
        self.assertIn("HTTP 201", r.stdout)

    def test_nothing_is_asked_when_the_run_has_moved_on(self):
        for case, run in {
            "a person re-ran it": run_record(run_attempt=2, status="queued", conclusion=None),
            "it is running again": run_record(status="in_progress"),
            "it succeeded": run_record(conclusion="success"),
        }.items():
            r, log = self.retry(run)
            self.assertEqual(r.returncode, 0, f"{case}: {r.stderr}")
            self.assertNotIn("POST", [m for m, _ in log], case)
            self.assertIn("nothing asked", r.stdout, case)

    def test_without_a_run_or_an_attempt_nothing_is_read_or_asked(self):
        r, log = self.retry(run_record(), attempt="")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(log, [])


if __name__ == "__main__":
    unittest.main()
