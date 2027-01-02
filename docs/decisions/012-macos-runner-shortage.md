# Decision 012: a macOS job that gets no runner

Status: **accepted**; this record describes what runs. First accepted on 2026-12-11, extended on
2026-12-24 by the project's owner (#290, #291), and on 2027-01-01 by the project's lead for
`macos.yml` (see "Later retries for pull requests and `main`"). Issue: #217.

## The problem

GitHub sometimes has no Mac for a job. It then cancels the job after about 15 minutes. That time is
what was seen, not a documented value. Nothing has failed in the program, but the run ends without
success, and a person had to press "Re-run failed jobs". On 2026-12-24 one release run lost four
attempts this way in four hours.

No release comes out half-built: the job that attests and drafts needs all four builds.

## What was decided

1. **Both Mac build jobs run on `macos-15`** (#226). The oldest macOS the program runs on is set by the
   build target, 14.0, not by this label.
2. **The repository asks GitHub to run the failed jobs again**, a limited number of times, and only
   while the repository variable `MACOS_NO_RUNNER_RETRY` is exactly `on`. Otherwise it only reports.
3. **The seats' GitHub App gets no right to re-run jobs.** That right also allows cancelling runs and
   deleting logs. The retry uses the workflow's own token, in one job.

| Run | Automatic retries | When |
|---|---|---|
| `macos.yml`: pull requests from this repository, and pushes to `main` | at most 8 | the first 2 at once; the others after a wait of 40 minutes each (at least 30 since the Mac was lost, checked again); none 8 hours or more after the run began |
| `release.yml`: pushes to `main` (dry runs), and version tags | at most 8 | after a wait of 40 minutes each (at least 30 since the Mac was lost, checked again), none 8 hours or more after the run began |
| `release.yml` on a pull request; anything from a fork | none | a person decides |

**It asks only if** the run's Mac build job was cancelled, had no runner and has no steps, each stated in
GitHub's answer, and every other job succeeded or was skipped. So a Mac job that ran any step is never
started again by this. A person's own re-runs are not counted, and no attempt after the 20th is looked at.
For a run on `main`, its commit must still be the newest there. For a pull request, exactly one open pull
request of this repository has the run's branch, it is not a draft, the run's commit is its newest, and
it was there when the run began; if GitHub names a pull request for the run, it must be that one alone.
GitHub often names none. Then another pull request of the same branch, closed since, may be the one the run
was started for; the branch and the commit are the same.
For a release run also: it ended as
"failure"; for a retry of its builds, its release job was skipped in every attempt so far; for a tag,
the tag is still there, annotated and on the run's commit. So a merge during the wait ends the retries of a run on `main`, and
does not touch those of a tag.

**The separate check of the draft on a Mac** (`draft-on-mac`, version tags only) is asked for again in the same
way since 2027-01-02, alone and by its own ID, if it is the only job missing and never had a runner in any
attempt. The release job must have succeeded exactly once, and GitHub must answer 404 when asked for a release of
the tag. Wait, number and hours are the run's own, shared with its build. That 404 says only that none is public:
this token cannot see a draft, so it does not show that the draft exists or is unchanged. Who publishes checks
that. After a real failure of the check nothing is asked. The release job is never run again once it has run, by
anybody.

The conditions, and the reasons for each, are written in `.github/workflows/macos-no-runner.yml`,
`macos-no-runner-wait.yml` (for releases) and `macos-no-runner-wait-macos.yml`. `scripts/macos-no-runner-test.py` tests them. If this page and the workflows
differ, the workflows are what runs.

## What the owner accepted (2026-12-24)

- **A tag's attestation and its draft release can appear with nobody pressing anything**, also later than
  8 hours after the run began: the 8 hours limit only the asking. Publishing the draft stays with a person.
- **A cancel may be undone.** A person who cancels only the waiting macOS job leaves the same signs as a
  missing runner. Cancelling the whole release run is respected.
- **Stopping a release takes several steps:** turn the switch off; cancel the runs of both retry workflows
  that are queued or running; cancel the release run; then look for an attempt that started meanwhile, and
  for a draft release. No single step stops everything at once.

## Later retries for pull requests and `main` (2027-01-01)

Until then a run of `macos.yml` had two retries, both at once. Of the last 60 such runs on pull requests
(26 to 31 December 2026), 28 got no Mac at first. 19 of the 28 got one with the two retries; 9 did not, and
one of those 9 succeeded after a person pressed. How many of the 9 later retries would have saved is not
known.

- **A cancelled Mac job may be started again.** Cancelling the waiting job, or a whole run of `macos.yml`
  while its Mac job waits, leaves the same signs as a missing runner.
- **To stop it for one run:** cancel its run of `macos-no-runner-wait-macos`, and a run of `macos-no-runner`
  that is queued or running. Closing the pull request or making it a draft stops what is checked after
  that, not a request already made. For all runs: turn the switch off, and cancel what is queued or
  running of these workflows. Each way, then look for an attempt that started meanwhile, and cancel it.
- **A draft gets no automatic retry**, not even the first two.
- **What it costs:** each wait holds one Linux runner for 40 minutes. If nobody else starts an attempt, a
  run can have seven waits (after attempts 3 to 9), 280 minutes, of which six can lead to a retry; more if
  somebody does. A wait also comes after a real failure, and with the switch off. A pull request can stay without a result for a little
  more than 8 hours. The check is not a required one.
- Nothing changes for releases: their wait, their conditions and their number of retries are as before, and
  a release run on a pull request still gets none.

## What it replaces

The first version of this decision (#224) allowed two retries for `macos.yml` only and none for a tag. A
trial on 2026-12-11 showed that a re-run asked for with the workflow's own token does start and can get a
runner.

## What stays open

Retries help when a Mac comes back within hours. They add no Macs.
