# Release procedure

How a release of `agent-inbox` is prepared, built, checked and published, with
`.github/workflows/release.yml`. Users' side: [Install from a release](install.md).

**Who decides.** Pushing the release tag is public the moment it happens, and so is the
build provenance attestation the tag's run makes. Both wait for the owner's go, like
publishing the release itself. The owner decides after the two-machine pilot (#48) and
after review-security's verification of the candidate. No seat pushes a version tag or
publishes a release.

**Status: the release path is not enabled yet.** The workflow has no tag trigger, so every
run is a dry run. It is enabled only together with the owner gate described in
[Before release is enabled](#before-release-is-enabled).

## Before release is enabled

Three parts, all required:

1. **Version tags cannot be made or moved except for the approved candidate.** A
   repository ruleset on `refs/tags/v*`:
   - update and deletion of a version tag are blocked for everyone, always;
   - creation is blocked as well, and any exception allows only the exact tag being
     released, briefly, and is never usable by the token the seats use.

   The seats currently act through the owner's own GitHub account, so neither a rule that
   only the owner may create tags, nor lifting the block for one tag, excludes them on its
   own. A creation exception is acceptable only with either a genuinely separate
   authorized actor and credential that the seats cannot use (for example, if the agents
   get their own GitHub identity), or, for a temporary exact-tag exception, separately
   verified exclusion of the seats' credential for the whole window. Update and deletion
   stay blocked throughout. Which of these applies is still to be decided. Rulesets need
   the Administration permission, which the seats' token does not have: the owner sets
   them.
2. **The tagged commit must be a proven candidate.** For a tag run, `plan` confirms
   through the Actions API (with `actions: read`, in `plan` only) that this workflow ran
   on exactly that commit as a dry run, on a push to `main`, and succeeded; if it cannot
   confirm that, for any reason, it fails and nothing is built or released. This check is
   in the workflow already; it has no effect until part 3.
3. **Then the tag trigger is added back**, in a reviewed change that review-security
   verifies against the ruleset as configured: who exactly can create a version tag, that
   the seats' credential cannot, and that the authorized tag can only be bound to an
   approved candidate commit.

Until all three are in place, the steps below up to step 4 can be followed, and the rest
cannot.

## What the workflow does

| Run | Trigger | Builds and checks | Uploads, attests, releases |
|---|---|---|---|
| Dry run | A pull request or a push to `main` that changes the workflow, the release build scripts or the release notes; or a manual run (workflow_dispatch) | Yes | No: the log says each was skipped |
| Release (not enabled yet) | A pushed tag `vX.Y.Z` or `vX.Y.Z-suffix` | Yes | A **draft** release only |

In both, from the same exact commit:

- `plan` checks the commit. For a tag, it also checks that the tag is annotated, points at a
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
- `linux-aarch64` and `linux-musl-aarch64` are the same two jobs on GitHub's 64-bit Arm
  image of Ubuntu 22.04 (`ubuntu-22.04-arm`, glibc 2.35, so the same floor), building for the
  host (`aarch64-unknown-linux-gnu` and `aarch64-unknown-linux-musl`; no cross build). The
  script takes each architecture's loader, machine and tar names from `arch_profile`. Rust's
  aarch64 musl target does not build static PIEs, so for it step 3 checks a static executable
  instead (ELF type EXEC, no interpreter, no shared library and no load-path tags), logged as
  `linkage: static, not position-independent`; the tars are `agent-inbox-linux-aarch64.tar`
  and `agent-inbox-linux-aarch64-musl.tar`.
- `macos` runs `scripts/macos-check.sh`, as `.github/workflows/macos.yml` does.
- Each build job prints its tar's SHA-256.

Only for a tag, the `release` job then runs. It is the only job with write permissions:
`contents` for the draft, and `id-token` and `attestations` for the provenance. It:

1. checks each tar against the SHA-256 its build job printed;
2. names the tars with the tag and writes `SHA256SUMS`;
3. makes a build provenance attestation for the five tars;
4. creates the draft release with the notes.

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
   - the five tars' SHA-256;
   - the line `linkage: static PIE (no interpreter, no shared library, no load-path tags)` from the
     x86_64 musl job, and `linkage: static, not position-independent (…)` from the aarch64 one;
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

5. **The actor authorized under the gate (part 1 of "Before release is enabled") makes
   the annotated tag and pushes it.** No seat does, whatever its instructions: approval
   does not give the seats' shared credential the right to create a version tag.

   ```
   git tag -a v0.1.0 <candidate commit> -m "agent-inbox v0.1.0"
   git push origin v0.1.0
   ```

6. **The release workflow runs for the tag.** If `plan` refuses (the tag is not annotated,
   the commit is not on `main`, the notes are missing or unfinished, or the commit has no
   successful dry run of its own from a push to `main`: part 2 of "Before release is
   enabled"), nothing is built and nothing is released. The tag is already public: see "If something fails".
7. **Check the draft** as a user would, with the tag and the candidate commit:

   ```
   gh release download v0.1.0 --repo Nepiii/agent-inbox-protocol --dir draft-check
   cd draft-check && sha256sum --check SHA256SUMS
   gh attestation verify agent-inbox-v0.1.0-linux-x86_64.tar --repo Nepiii/agent-inbox-protocol \
     --signer-workflow Nepiii/agent-inbox-protocol/.github/workflows/release.yml \
     --source-ref refs/tags/v0.1.0 --source-digest <candidate commit> --deny-self-hosted-runners
   ```

   Do the same for the other Linux tars and the macOS tar. Unpack each tar: it must hold exactly two files,
   `agent-inbox` and `THIRD-PARTY-NOTICES`, and the notices' `Cargo.lock sha256` line must
   be the SHA-256 of the candidate commit's `Cargo.lock`. On a matching machine, run
   `agent-inbox --help`. review-security makes
   the final verification of the candidate here.
8. **The owner publishes the draft** (the release page, Publish release). Only then is the
   release public.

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
| `docs/install.md` | The "No release has been published yet" note: the current release and its tag |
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
  - Delete the draft (`gh release delete v0.1.0 --yes`, which keeps the tag).
  - The tag, and any attestation already made, stay public and cannot be taken back.
  - Do not move or reuse the tag. The fix is released under the next version (for
    example `v0.1.1`), from step 1.
  - Say in that release's notes what happened to the previous tag.
- **After publishing:** a release is not changed. A fix is a new release, and `SECURITY.md`
  says which versions receive fixes.
