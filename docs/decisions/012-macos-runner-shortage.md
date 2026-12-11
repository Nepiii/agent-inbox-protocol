# Decision 012: a macOS job that gets no runner

Status: proposed, 2026-12-10, for review-security's view and the Product Lead's choice.
Issue: #217.

## What happened

On 2026-12-10, macOS jobs on GitHub's `macos-26` label were cancelled several times
without ever getting a runner. Each such job, read back from the Actions API, has the
same shape: conclusion `cancelled`, `runner_id` 0, no runner name, no steps, and exactly
15 minutes between its start and its end. For example:

- the candidate's release dry run (run 48629715242, commit `a20a5542`): its macOS job
  lost its runner in attempts 1 and 2, and ran in attempt 3;
- the `macos` run on the same push (48629715272): attempt 1 lost its runner, attempt 2 ran.

Each re-run was started by the owner: the seats' GitHub Apps cannot re-run a workflow.
The tag's own run (48644395888) got its runner at the first attempt.

GitHub's documentation says only that "during periods of high demand, jobs that run on
macOS runners may take longer to start". It gives no queue limit; the 15 minutes is
what was observed here, not a documented value.

## What is already safe

A release cannot be half-built by this. In `release.yml` the `release` job, the only one
that writes (the draft, the checksums, the attestation), needs all four build jobs. A
macOS job that gets no runner makes the run fail before `release` starts: no draft, no
attestation. The tag stays as it is, and nothing about it needs to change.

What it costs is a person: someone with the right to re-run jobs has to notice and click
"Re-run failed jobs".

## Options

### 1. The runner label

`MACOSX_DEPLOYMENT_TARGET=14.0` in `scripts/macos-check.sh` sets the oldest macOS the
program runs on, and that script checks it in the built program. The runner label does
not change that minimum. It decides which macOS the tests run on and which SDK builds the
program.

GitHub's current table lists these arm64 labels: `macos-15`, `macos-26`, `macos-latest`
(and `xcode-27`). `macos-14` is no longer listed. One job names one label: `runs-on`
with several labels means a runner with all of them, not any of them, so there is no
fallback to another label within a job.

Proposed: move both macOS jobs (`macos.yml`, `release.yml`) to `macos-15`. Its tests then
run on the macOS closest to the advertised minimum. This is **not** a claim that
`macos-15` has more runners: GitHub publishes no capacity per label, and the retry below
is what handles a shortage on any label.

### 2. An automatic, bounded retry inside the repository

A small workflow, run by GitHub when a `macos` or `release` run completes
(`workflow_run`):

- **Permissions:** the built-in token with `actions: write` only. No secret, no checkout,
  no code from the repository or from a pull request. A `workflow_run` workflow always
  runs as it is on the default branch, so a pull request cannot change what it does.
  `actions: write` is as wide for this token as for an App (option 3: it could also
  cancel or delete runs, logs and artifacts, or disable workflows); here it exists only
  inside that one job, for the job's duration, and the job makes only the call below.
- **When it acts:** only if the run did not succeed, its attempt number is below 3, and
  every job that did not succeed in its latest attempt is a macOS job with the shape
  above (`cancelled`, `runner_id` 0, no steps). A job that ran and failed, or a run a
  person cancelled after its job had a runner, is never retried.
- **What it does:** one call, "re-run failed jobs" for that run
  (`POST /repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs`). GitHub
  re-runs the failed jobs and the jobs that depend on them, in the same run, on the same
  commit.
- **Bound:** at most two retries per run (attempts 2 and 3). After that, a person decides.

The decision (which jobs, which attempt) would be a script with its own tests on recorded
API answers, like the repository's other scripts.

One thing is not documented and must be shown, not assumed: GitHub's documentation says
that events made with the built-in token start no new workflow run, and does not say
whether a re-run requested with that token runs. The first trial answers it (see "Done").

**For the tag's run:** the same retry applies. A retried macOS job builds the same commit
in the same run; `release` then runs as it would have, with its usual checks of each tar
against the SHA-256 its build job printed. The macOS tar is not identical byte for byte
from one build to the next (the draft of v0.1.0 already differed from its dry run), so
the procedure already does not compare it with the dry run's.

### 3. Letting the seats' App re-run jobs

The App would need `actions: write` on the repository. That permission also allows
cancelling and deleting runs, deleting logs and artifacts, and disabling workflows. It
is much wider than "re-run a job that got no runner", it needs the owner's change to the
App, and option 2 makes it unnecessary for this case.

Proposed: no.

## What the release procedure would say

Under "The tag and the draft", step 6:

> If the run's macOS job got no runner (cancelled, with no runner and no steps), the
> repository's retry starts it again, at most twice, in the same run. If it still has no
> runner, nothing was released: anyone with the right re-runs the failed jobs of that same
> run (no new tag, nothing to delete). A macOS job that ran and failed is a failure, as
> today.

## Done (from #217)

The trial must show first that a re-run requested with the built-in token starts at all:
GitHub's documentation does not say. Until a run's next attempt is seen to start from the
retry's request, nothing else about the retry counts as shown. If it does not start, the
retry cannot work this way, and the choice comes back here.

- The choice is written in `docs/release-procedure.md`.
- A pull request's macOS job that got no runner was retried without a person: the
  retry's own log shows the decision and the re-run, and the run's next attempt shows the
  job with a runner.

## Questions for review-security

1. Is `actions: write` for the built-in token, in a `workflow_run` workflow that runs no
   repository code, acceptable for this?
2. Should the retry also act on the tag's run, or only on pull requests and pushes to
   `main`, leaving the tag's run to a person?
3. Is "no runner" (`cancelled`, `runner_id` 0, no steps) narrow enough as the only case
   retried?
