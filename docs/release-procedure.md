# Release procedure

How a release of `agent-inbox` is prepared, built, checked and published, with
`.github/workflows/release.yml`. Users' side: [Install from a release](install.md).

**Who decides.** Pushing the release tag is public the moment it happens, and so is the
build provenance attestation the tag's run makes. Both wait for the owner's go, like
publishing the release itself. The owner decides after the two-machine pilot (#48) and
after review-security's verification of the candidate. No seat pushes a version tag or
publishes a release.

**Status: the release path is enabled**, behind the owner gate described in
[Before release is enabled](#before-release-is-enabled). A version tag pushed by the owner
starts a release run; every other run is a dry run.

## Before release is enabled

Three parts, all required:

1. **Only the owner can create a version tag, and nobody can move or delete one.** Two
   repository rulesets on `refs/tags/v*`, both active:
   - `release tags: create` (ruleset 28869220) blocks creating a version tag. Its only
     bypass is the repository's admin role, which on this personal repository is the owner
     alone.
   - `release tags: never move or delete` (ruleset 28869242) blocks updating and deleting a
     version tag, for everyone, with no bypass.

   The seats do not act as the owner: since the switch to the GitHub Apps
   ([the agents' GitHub identity](agent-github-identity.md)) they reach GitHub only through
   the agents' App (and the review App), and an App installation is not the admin role. The
   API reports `current_user_can_bypass: never` on both rulesets for the agents' App.
   Rulesets need the Administration permission, which neither App has: only the owner can
   change them.

   **The live refusal test**, made once before the first tag and recorded on the release
   row, uses two temporary rulesets, never a real version tag (a version tag could then
   never be moved or deleted). The owner adds two rulesets on `refs/tags/ruleset-test-*`
   matching the two above, with the same rules and bypass (one for create, one for update
   and delete). Then:
   - the agents' App, used by a seat, tries to create `ruleset-test-1`: **refused** by the
     rule;
   - the owner creates `ruleset-test-1` on any commit with his own account: **allowed**;
   - the agents' App tries to move it to another commit and to delete it: **both refused**;
   - the owner removes the temporary rulesets, then the test tag;
   - the owner reads both version-tag rulesets on their settings page (an admin view: the
     Apps cannot read bypass lists): `release tags: create` lists only the repository admin
     role as a bypass, always; `release tags: never move or delete` lists no bypass at all.

   Each result is recorded with the command and GitHub's answer, and the bypass lists as
   read. If the agents' App can do any of the three, the owner cannot create the test tag,
   or either bypass list differs, stop: the release waits until the rulesets are fixed and
   the test passes.
2. **The tagged commit must be a proven candidate.** For a tag run, `plan` confirms
   through the Actions API (with `actions: read`, in `plan` only) that this workflow ran
   on exactly that commit as a dry run, on a push to `main`, and succeeded; if it cannot
   confirm that, for any reason, it fails and nothing is built or released.
3. **The tag trigger** (`push: tags: ['v*']` in the workflow), added in a reviewed change
   that review-security verified against the rulesets as configured: who exactly can
   create a version tag, that the seats' credentials cannot, and that a tag releases only a
   commit with a green dry run from a push to `main` (part 2). That change is itself a
   change to the workflow, so its merge commit has its own dry run and can be the
   candidate.

The live refusal test (part 1) must pass before the first tag is pushed.

## What the workflow does

| Run | Trigger | Builds and checks | Uploads, attests, releases |
|---|---|---|---|
| Dry run | A pull request or a push to `main` that changes the workflow, the release build scripts or the release notes; or a manual run (workflow_dispatch) | Yes | No: the log says each was skipped |
| Release | A pushed tag `vX.Y.Z` or `vX.Y.Z-rc.N`, by the owner (part 1) | Yes | A **draft** release only |

In both, from the same exact commit:

- `plan` checks the commit. For a tag, it also checks that the tag is `vX.Y.Z` or `vX.Y.Z-rc.N`
  with `X.Y.Z` the version in the commit's `Cargo.toml`, is annotated, points at a
  commit on `main`, and has finished release notes in `docs/releases/<tag>.md` (no
  `TODO(release)` left).
- `linux` runs the full agent tests (`scripts/rust-check.sh`), then the release build, its
  checks, the check that `THIRD-PARTY-NOTICES` is exactly what
  `scripts/third-party-notices.py` makes from the commit's `Cargo.lock`, and its tar
  (`scripts/linux-release-check.sh`), all on the pinned `ubuntu-22.04`
  image that builds the shipped program. Its glibc (2.35) sets the oldest glibc the
  program needs, so it also runs on Debian 12 and Ubuntu 22.04. CI tests on a newer
  image; this job is the proof on the shipping one.
- `linux-musl` runs the same tests and checks for the static build, in one step with one
  fresh private build root made for the run (`AIP_MUSL_TARGET_DIR`, removed after)
  (`RUST_CHECK_TARGET` and `RELEASE_TARGET` set to `x86_64-unknown-linux-musl`, with
  `musl-tools` from the runner's archive for the C parts): step 3 of
  `scripts/linux-release-check.sh` then checks that the program is a static PIE (ELF type
  DYN with the PIE flag, no interpreter, a dynamic table for self-relocation only: no
  shared library and no load-path tags), logged as `linkage: static PIE`, and the tar is
  `agent-inbox-linux-x86_64-musl.tar`.
- `linux-aarch64` is the `linux` job on GitHub's 64-bit Arm image of Ubuntu 22.04
  (`ubuntu-22.04-arm`, glibc 2.35, so the same floor), building for the host
  (`aarch64-unknown-linux-gnu`; no cross build). The script takes each architecture's loader,
  machine and tar name from `arch_profile`; the tar is `agent-inbox-linux-aarch64.tar`. There
  is no aarch64 static build: the pinned toolchain makes no static PIE for
  `aarch64-unknown-linux-musl`, and a static program at a fixed address is not released.
- `macos` runs `scripts/macos-check.sh`, as `.github/workflows/macos.yml` does.
- Each build job prints its tar's SHA-256.

Only for a tag, the `release` job then runs. It is the only job with write permissions:
`contents` for the draft, and `id-token` and `attestations` for the provenance. It first lists
the releases and stops if one, or a draft, has this tag. That is all it checks: if an earlier
run attested and stopped before its draft, there is no draft to find, and running it again would
attest a second time. So **this job is never run again once it has run**, whatever its result
(step 7). It:

1. checks each tar against the SHA-256 its build job printed;
2. names the tars with the tag and writes `SHA256SUMS`;
3. makes a build provenance attestation for the four tars;
4. creates the draft release with the notes;
5. reads the macOS tar and `SHA256SUMS` back from the draft, each by its asset ID, and
   compares them with what the build job printed and with the file it wrote.

Then `draft-on-mac` (`scripts/draft-mac-check.py`) starts the draft's macOS program on a fresh
hosted Mac. It gets the bytes that were read back, hashes them again before unpacking, and
checks the two files, the architecture, `--help`, and that `--help --json` names macOS and the
version in the tagged commit's `Cargo.toml`. It can only read: only a job that may write can see
a draft, so the release job hands it the bytes. It shows that the program starts on the hosted
macOS that its log names. It does not show the public installer, a download with a browser,
every Mac, or setup.

The bytes read back are kept for 7 days as a file of the workflow run. This repository is
public, so that file counts as public from that moment, even while the release is a draft.

A draft is visible only to the repository's writers until it is published by hand.

The builds are not claimed to be bit-for-bit reproducible. The procedure is repeatable,
and each run records its commit, its runners and its SHA-256 values in its log.

## Before the tag

1. **The release notes:** finish `docs/releases/<tag>.md`: the two-machine result from
   #48, and no `TODO(release)` left. The minimum glibc they state is the floor declared in
   `scripts/linux-release-check.sh`, which the check enforces. Merge them through review
   like any change.
2. **The candidate and its evidence:** that merge commit on `main` is the candidate; call
   its full SHA C. Each check below must have run on exactly C, as its log shows (a
   check on any other commit, the pull request's head or merge revision included, does
   not count):
   - `ci` (`.github/workflows/ci.yml`) on the push of C to `main`;
   - the release workflow's dry run on the push of C. It runs by itself, as the push
     changes the release notes. In it:
     - `plan` prints `commit C; event push; tag none; release false`;
     - the Linux job, on `ubuntu-22.04`, runs the full agent tests in exact-commit mode
       (`scripts/rust-check.sh` with `EXPECTED_HEAD` set to C: the tests the pull
       request's `acceptance` job runs, including the release program's pilot path), then
       `scripts/linux-release-check.sh`;
     - the macOS job runs `scripts/macos-check.sh` with `EXPECTED_HEAD` set to C.

   A push to `main` has no `acceptance` check: that job runs only for pull requests. For
   the candidate, the dry run's Linux job is the exact-commit test run. From the dry run,
   record:
   - the run;
   - the four tars' SHA-256;
   - the line `linkage: static PIE (no interpreter, no shared library, no load-path tags)` from the
     musl job;
   - the line `newest glibc symbol: GLIBC_<x.y> (floor <x.y>)` from each glibc Linux job
     (x86_64 and aarch64), which must agree with the notes.

   If any of these is missing, failed, or names another commit, C is not a candidate. If
   anything merges after C, the new head of `main` is not the candidate until it has all
   of them itself, from its own push to `main`: merge a change to the release notes. A run
   by hand (workflow_dispatch) gives extra diagnostics only; it does not make a candidate,
   and the tag check in `plan` does not accept it.
3. **Review:** review-security checks the candidate:
   - the exact commit C and the tag name to be used;
   - step 2's checks, each on C;
   - the documented build inputs;
   - the dry run's per-platform checksums;
   - the workflow as reviewed and pinned;
   - `SECURITY.md`'s reporting path and supported versions.
4. **The owner's go:** for this exact commit and tag name.

## The tag and the draft

5. **The owner makes the annotated tag and pushes it, with his own account**: the admin
   role, the only bypass of the creation rule (part 1 of "Before release is enabled"). No
   seat does, whatever its instructions; the seats' Apps cannot create a version tag.

   ```
   git tag -a v0.1.0 <candidate commit> -m "agent-inbox v0.1.0"
   git push origin v0.1.0
   ```

6. **The release workflow runs for the tag.** If `plan` refuses (the tag has another
   form or is not `Cargo.toml`'s version, it is not annotated,
   the commit is not on `main`, the notes are missing or unfinished, or the commit has no
   successful dry run of its own from a push to `main`: part 2 of "Before release is
   enabled"), nothing is built and nothing is released. The tag is already public: see "If something fails".
7. **Check the draft** as a user would, with the tag and the candidate commit:

   ```
   gh release download v0.1.0 --repo Nepiii/agent-inbox-protocol --dir draft-check
   cd draft-check && sha256sum --check SHA256SUMS
   gh attestation verify agent-inbox-v0.1.0-linux-x86_64.tar --repo Nepiii/agent-inbox-protocol \
     --cert-identity https://github.com/Nepiii/agent-inbox-protocol/.github/workflows/release.yml@refs/tags/v0.1.0 \
     --source-ref refs/tags/v0.1.0 --source-digest <candidate commit> --deny-self-hosted-runners
   ```

   Do the same for the other Linux tars and the macOS tar. Unpack each tar: it must hold exactly two files,
   `agent-inbox` and `THIRD-PARTY-NOTICES`, and the notices' `Cargo.lock sha256` line must
   be the SHA-256 of the candidate commit's `Cargo.lock`. On a matching machine, run
   `agent-inbox --help`. review-security makes
   the final verification of the candidate here.

   `draft-on-mac` must have passed as well. The owner's own check on a Mac is no longer a step beside it;
   it is the fallback below. If the job got no machine from GitHub,
   the automatic retry asks for that job alone again, after a wait, while its switch is on
   ([Decision 012](decisions/012-macos-runner-shortage.md)); a person may do the same. Nothing else is run
   again. Then look that only `draft-on-mac` ran again: plan, the four builds and the release job must show
   the same start, end and runner as before. Their IDs are new in each attempt. If it failed for any
   other reason, the draft is not published. If it gets no machine at all, only the lead's explicit approval and the owner's check stand in for it, for that one
   release; that is not proof that the job works.

   A re-run of `draft-on-mac` tests the bytes that the release job read back earlier. It does not
   look at the draft again.

   The release job itself is never run again once it has run. If it stopped before its end,
   for example after attesting and before the draft, or with a draft but no read-back, hold the
   release: compare by hand what exists (the attestations, the draft, its files) with the build
   jobs' SHA-256 values, and decide with review-security. Do not use "Re-run failed jobs" then.

   **Immediately before publishing**, read the draft afresh, whatever was checked before: its
   release ID, that it is still a draft, its tag and the tag's commit, whether it is marked as a
   pre-release, and the five files with their asset IDs. The mark must be there for a candidate
   (`vX.Y.Z-rc.N`) and must not be there for any other tag. For a candidate, also note the ID and
   the tag of the release that is the latest now.
   Compare the four tars' SHA-256 values with `SHA256SUMS` and with the build jobs' logs, `SHA256SUMS` itself with the one the release job printed, and the notes with
   `docs/releases/<tag>.md` at the tagged commit. Verify the attestations. review-security does this independently. Any difference holds the release.
8. **The owner publishes the draft** (the release page, Publish release). Only then is the
   release public. The workflow set the pre-release mark, and its read-back checked it, but the
   workflow does not see a later change; that is why it is read again in step 7. Leave it as it
   is. After publishing a candidate, read back that it is a pre-release and that the latest
   release still has the ID and the tag noted in step 7.

## The site at release

Until a release is published, the site and the docs say that none exists. The pages that
change when one is are prepared in advance in an unmerged draft pull request, with
`TODO(release)` markers. The site's build refuses `TODO(release)` in any built file (pages,
styles, scripts, images, data) or in `README.md`, so that pull request cannot be merged while a placeholder remains. After step 8,
fill in every marker from the published release, have it reviewed, merge it, and publish
the site.

| File | What changes |
|---|---|
| `README.md` | The status line and "Nothing has been released": name the release, for the local pilot only |
| `SECURITY.md` | "No release has been published yet": the latest release is the supported one |
| `docs/install.md` | The "No release has been published yet" note: the current release and its tag. In a second pull request, after the installer is served and checked: this version's own section with its two install lines ([Decision 016](decisions/016-install-in-one-command.md), the amendment) |
| `site/public/install-<tag>.txt` | The installer that `scripts/install-compose.py` makes from the published archives, served at `/install-<tag>`. Merged and deployed first, with no install line on any page yet |
| `docs/guide/limits.md` | "Nothing has been released", the "No release assurance" section, and the two-machine row (the result of #48, only from its independently checked evidence) |
| `docs/guide/README.md`, `docs/guide/quickstart.md` | "Nothing has been released" in their status lines |
| `site/src/lib/site.ts` | The status shown on every page ("not released") |
| `site/src/pages/index.astro` | The home page's status section |
| `site/src/lib/docs-map.ts` | The install page's description, also used in `llms.txt` |
| `site/src/content/blog/` | The announcement (#93), whose markers are filled in the same way |

Unchanged at release: the specification stays a draft (its own "Not released" refers to the
specification), and nothing claims more than the release and its checked evidence show.

## If something fails

- **Before the tag:** fix it on `main` through review, and start again at step 1.
- **After the tag, before publishing:**
  - Hold first, and delete nothing: compare by hand what exists (step 7). If only
    `draft-on-mac` got no machine, keep the draft: that job is asked for again alone, or the lead's
    approval and the owner's check stand in for it.
  - Only if the owner then decides to give this release up: delete the draft
    (`gh release delete v0.1.0 --yes`, which keeps the tag).
  - The tag, and any attestation already made, stay public and cannot be taken back.
  - Do not move or reuse the tag. The fix is released under the next version (for
    example `v0.1.1`), from step 1.
  - Say in that release's notes what happened to the previous tag.
- **After publishing:** a release is not changed. A fix is a new release, and `SECURITY.md`
  says which versions receive fixes.
