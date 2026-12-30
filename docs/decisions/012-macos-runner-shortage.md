# Decision 012: a macOS job that gets no runner

Status: **accepted**; this record describes what runs. First accepted on 2026-12-11, extended on
2026-12-24 by the project's owner (#290, #291). Issue: #217.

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
| `macos.yml`: pull requests from this repository, and pushes to `main` | at most 2 | at once |
| `release.yml`: pushes to `main` (dry runs), and version tags | at most 8 | after a wait of 40 minutes each (at least 30 since the Mac was lost, checked again), none 8 hours or more after the run began |
| `release.yml` on a pull request; anything from a fork | none | a person decides |

**It asks only if** the run's Mac build job was cancelled, had no runner and has no steps, each stated in
GitHub's answer, and every other job succeeded or was skipped. For a release run also: it ended as
"failure"; its release job was skipped in every attempt so far; for a tag, the tag is still there,
annotated and on the run's commit; for a dry run, its commit is still the newest on `main`. So a merge
during the wait ends the retries of a dry run, and does not touch those of a tag.

**The separate check of the draft on a Mac is never retried automatically.** If it gets no runner, a person may
re-run that check alone. Never re-run the release job once it has run.

The conditions, and the reasons for each, are written in `.github/workflows/macos-no-runner.yml` and
`macos-no-runner-wait.yml`. `scripts/macos-no-runner-test.py` tests them. If this page and the workflows
differ, the workflows are what runs.

## What the owner accepted (2026-12-24)

- **A tag's attestation and its draft release can appear with nobody pressing anything**, also later than
  8 hours after the run began: the 8 hours limit only the asking. Publishing the draft stays with a person.
- **A cancel may be undone.** A person who cancels only the waiting macOS job leaves the same signs as a
  missing runner. Cancelling the whole release run is respected.
- **Stopping a release takes several steps:** turn the switch off; cancel the runs of both retry workflows
  that are queued or running; cancel the release run; then look for an attempt that started meanwhile, and
  for a draft release. No single step stops everything at once.

## What it replaces

The first version of this decision (#224) allowed two retries for `macos.yml` only and none for a tag. A
trial on 2026-12-11 showed that a re-run asked for with the workflow's own token does start and can get a
runner.

## What stays open

Retries help when a Mac comes back within hours. They add no Macs.
