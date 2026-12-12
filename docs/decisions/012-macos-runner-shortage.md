# Decision 012: a macOS job that gets no runner

Status: accepted, 2026-12-11: the Product Lead's choices (below), after review-security's
final look. This accepts the design; the workflow code and a write-enabled rollout are
reviewed on their own.
Issue: #217.

## What happened

On 2026-12-10, macOS jobs on GitHub's `macos-26` label were cancelled several times
without ever getting a runner. Each such job, read back from the Actions API, has the
same shape: conclusion `cancelled`, `runner_id` 0, no runner name, no steps, and about
15 minutes between its start and its end (900 to 901 seconds by the timestamps). For example:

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

A small workflow, run by GitHub when a run of the standalone `macos` workflow completes
(`workflow_run`, `completed`), as it is on the default branch.

**Scope at first:** runs of `.github/workflows/macos.yml` only, for pull requests from
branches of this repository and for pushes to `main`. Not pull requests from forks. Not
the `release` workflow: its dry runs may follow once this has shown itself on `macos`
runs; its tag runs are not retried automatically (see below).

**Permissions and code:**

- Two jobs. The first decides and reports, with `actions: read` only: it reads the run
  and its jobs and writes its decision, with the run's ID and attempt, to its log and
  summary. The second, the only one with `actions: write`, runs only when the first says
  the run is eligible **and** the switch is on: the repository variable
  `MACOS_NO_RUNNER_RETRY` equal to `on`. A missing or any other value means off, and then
  the second job does not run at all: no write token is made.
- `actions: write` is as wide for that token as for an App (option 3: it could also
  cancel or delete runs, logs and artifacts, or disable workflows); the code path is
  narrow, the permission is not.
- No checkout, no third-party action, no artifact, no cache, no secret. Nothing from the
  pull request (branch name, title, any text) enters a shell command.
- The policy is a short inline script in the workflow. Its decision is tested on
  synthetic, recorded API answers, with the script taken from the workflow file itself.

**What it checks, from the API, not from the event alone:**

- the run belongs to this repository and to the workflow at the path
  `.github/workflows/macos.yml` (its path and ID, not its display name);
- its event is `pull_request` from a branch of this repository, or `push` to `main`;
- its latest attempt is the one that completed, its attempt number is 1 or 2, and it did
  not succeed;
- all of the attempt's jobs (every page): at least one is the `macos` job with the
  no-runner signature: `cancelled`, `runner_id` 0, no runner name, no steps. Any other
  job that is not a success must be one that is expected to be skipped after it; any
  other outcome means no retry;
- the job's time between start and end is near 15 minutes, as corroboration only, not as
  a hard bound (run 48629715272's attempt 1 was 901 seconds by its timestamps).

**What the write job does:** it reads the run again just before the call, then makes one call,
"re-run failed jobs" for that run
(`POST /repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs`). No retry of the
call itself. One retry workflow at a time per target run (concurrency on the run's ID).
After attempt 3, a person decides.

**What it cannot know:** the signature shows that no runner was given; it does not show
that GitHub, rather than a person, cancelled the job. A person who cancels a job while it
waits for a runner leaves the same signature. The endpoint names a run, not an attempt,
so a person's own re-run at the same moment can race with it; the read just before the
call narrows that, and does not close it. This rollout therefore needs one of two
choices by the Product Lead:

- **retry:** accept that a person's cancel of a queued job on these runs may be undone,
  with a stop switch (a repository variable the workflow reads first; off means it only
  reports); or
- **report only:** the workflow says in its log and summary that the job got no runner
  and that a person should re-run it, and re-runs nothing.

One thing is not documented and must be shown, not assumed: GitHub's documentation says
that events made with the built-in token start no new workflow run, and does not say
whether a re-run requested with that token runs. An accepted request (HTTP 201) is not
that evidence; a next attempt that starts, and its job that gets a runner, is.

**For the tag's run:** no automatic retry. A retried build there would let the job that
writes the draft and the attestation run, which is a different permission boundary. The
tag's run keeps the manual retry in the same run, by a person.

### 3. Letting the seats' App re-run jobs

The App would need `actions: write` on the repository. That permission also allows
cancelling and deleting runs, deleting logs and artifacts, and disabling workflows. It
is much wider than "re-run a job that got no runner", it needs the owner's change to the
App, and option 2 makes it unnecessary for this case.

Proposed: no.

## What the release procedure would say

Under "The tag and the draft", step 6:

> If the run's macOS job got no runner (cancelled, with no runner and no steps), nothing
> was released: a person re-runs the failed jobs of that same run (no new tag, nothing to
> delete). The repository's automatic retry does not act on tag runs. A macOS job that ran
> and failed is a failure, as today.

## Done (from #217)

The write trial must show first that a re-run requested with the built-in token starts at all:
GitHub's documentation does not say. Until a run's next attempt is seen to start from the
retry's request, nothing else about the retry counts as shown. If it does not start, the
retry cannot work this way, and the choice comes back here.

- The choice is written in `docs/release-procedure.md`.
- Report mode (switch off), on a `macos` run that is not a release: for a job that got no
  runner, the first job's log and summary name the run and its attempt and say that a
  person should re-run it; there is no write token, no call and no new attempt from the
  workflow.
- Retry mode (switch on): the same, then the write job's log shows the call, and the
  run's next attempt is seen to start and its macOS job to get a runner. If a second
  automatic retry is claimed, the next completed event is shown to reach the workflow;
  otherwise a person stays the fallback after the first retry.

## The write trial (2026-12-11)

The owner turned the switch on at about 13:46Z, supervised, with a cutoff of 20:00Z. What the
reporter decided was read from each of its runs' logs:

- Until 15:27Z, every reporter run that fired was for a `macos` run that had succeeded: each
  decided "nothing to do" and its retry job was skipped. No write was made.
- 15:28Z: reporter run 48813844954, for `macos` run 48810860996 (a pull request's run, not a
  release), decided that the macOS job had got no runner (cancelled, no runner, no steps, 936
  seconds from start to end) and asked for a retry. Its retry job (150084202449) made the one
  call; the run's attempt 2 started at 15:28:17Z, started by `github-actions[bot]` within
  that job's own minute. Its macOS job got a runner at 15:38:25Z and ended with success at
  15:49:06Z.
- The first outcome was reported to the Product Lead at 15:39Z, for the switch to be turned
  off; the trial watcher stopped there.

So a re-run requested with the built-in token does start, and its macOS job can get a runner:
the condition in "Done" above is shown for one retry. A second automatic retry was not seen,
so a person stays the fallback after the first.

## review-security's view (2026-12-11, on 712a3c5f and 21284ab6)

Taken into this version: the job-scoped built-in token in a default-branch `workflow_run`
workflow, with no App grant; the narrow first scope (the `macos` workflow, this
repository's pull requests and `main`); no automatic retry on tag runs; the signature as
necessary, not sufficient, evidence; duration as corroboration only; expected skips
allowed; latest attempt, every page of jobs, a read before the call, no blind retries,
one per run, a stop after attempt 3; and the trial's evidence beyond an accepted request.
On 21284ab6: a read-only report job and a write job that runs only when eligible and
switched on (a missing or unknown value is off), and Done split by mode.
`macos-15` is reasonable as its own label change if both builds still check the
advertised minimum and the tests pass; that check reads the program's metadata, and is
not a run on macOS 14.

## The Product Lead's choices (2026-12-11)

1. **Retry, with the stop switch** (`MACOS_NO_RUNNER_RETRY`; off unless set to `on`). It
   is first built and run in report mode; the switch is turned on for the write trial.
   Accepted trade-off: a person who cancels a macOS job
   that is still waiting for a runner, on a pull request or a push to `main`, may see it
   started again. That is rare, and the harm is bounded at two retries; the stop switch
   turns the retry into a report.
2. **`macos-15` first, as its own small change**, so that it shows whether the label
   alone ends the shortage. The retry follows as a second change.
