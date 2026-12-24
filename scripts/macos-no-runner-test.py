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

    def __init__(self, run, jobs, page_size=100, count=lambda page, real: real):
        """`count(page, real)` is the total_count the API gives on that page (None: none)."""
        self.run, self.jobs, self.page_size, self.count = run, jobs, page_size, count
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
    def decide(self, run, jobs, switch="", run_id=str(RUN), page_size=100, count=lambda page, real: real):
        api = Api(run, jobs, page_size, count)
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
        self.assertEqual(outputs, {"eligible": "true", "authorized": "false", "run_id": str(RUN), "attempt": "1"})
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
        grants = [n for n, l in enumerate(WORKFLOW.splitlines()) if l.strip() == "actions: write"]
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

    def test_a_release_run_that_is_not_a_dry_run_on_main_is_never_retried(self):
        real = {"conclusion": "success", "runner_id": 7, "runner_name": "GitHub Actions 7", "steps": [{"name": "x"}]}
        cases = {
            "a tag's run": (release_run(head_branch="v0.1.2"), release_jobs()),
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
        _, text = self.decide(release_run(head_branch="v0.1.2"), release_jobs(), switch="on")
        self.assertIn("a release run is run again only by a person", text)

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
        self.assertEqual(outputs, {"eligible": "false", "authorized": "false", "run_id": "", "attempt": ""})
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
    def retry(self, run, attempt="1"):
        api = Api(run, [])
        try:
            r, _, _ = execute(script("RETRY"), api, {"RUN_ID": str(RUN), "ATTEMPT": attempt})
        finally:
            api.close()
        return r, api.log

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
