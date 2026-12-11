# Decision 016: install in one command, with provenance still checked

Status: **proposed**, for review-security and the Product Lead. Issue #238 (the 0.2 gate: a Mac
newcomer to a first answered question in under 15 minutes, one install command, provenance still
checked). Synthetic data only.

## The problem

Today a person installs in two steps: a `git clone` of the repository at the release's commit,
then `python3 -I scripts/install-release.py <tag> <commit>`, with the GitHub CLI signed in (to
check the build's attestation) or a SHA-256 the operator sends (`--digest`). It is careful, and
it was reviewed. But on a Mac, `git` and `python3` are only placeholders until Apple's command
line tools are installed: the first use of either opens Apple's installer, a download of its own
that can take longer than the rest of the round. Most newcomers do not have the GitHub CLI either.
The gate's 15 minutes cannot hold with that first step.

## What must stay true

- **The bytes run are the release's.** The archive's SHA-256 is checked against a value that did
  not come with the download (today: the attestation, or the operator's digest), before anything
  is extracted.
- **No blind trust in a download:** no `curl … | sh` of a script that then trusts whatever it
  fetches.
- **Nothing is installed outside the person's own new folder**, the existing folder is never
  overwritten, and the program is run once by its exact path before it is put in place
  (today's `install-release.py` rules).
- **The person never needs administrator rights.**

## The options

| | **A. A Homebrew tap** | **B. A signed, notarized macOS package** | **C. An installer that verifies the attestation itself** | **D. A reviewed shell installer with pinned digests** |
|---|---|---|---|---|
| The command | `brew install nepiii/agent-inbox/agent-inbox` | open a downloaded `.pkg` | `curl … -o install && sh install` | `curl … -o install && sh install` |
| Needs on a Mac | Homebrew, which itself needs Apple's command line tools | nothing | a Sigstore verifier (for example cosign), not on a Mac | `curl`, `shasum`, `tar`: on every Mac |
| What vouches for the archive | the SHA-256 in the tap's formula | Apple's notarization of our signature | the build's attestation | the SHA-256 pinned in the reviewed installer |
| Linux | rarely used there | no | yes | yes |
| Costs the project | a new repository to keep in step | an Apple developer account, a signing key, notarization in the release | shipping or requiring a verifier | one reviewed script per release, on the site |

## Recommendation: D, with an authenticated bootstrap and a reviewed helper

Three parts, each checked before the next runs. Revised after review-security's design review.

**1. The pasted command authenticates the installer before any shell reads it.**

```
d=$(mktemp -d) && curl -fsSL https://agentinboxprotocol.com/install-<tag> -o "$d/i" && echo "<the installer's SHA-256>  $d/i" | shasum -a 256 -c - && sh "$d/i" && export PATH="$HOME/aip:$PATH"
```

- **Where the expected digest comes from:** the command, whole, is copied from the release notes
  on GitHub (a release bound to its exact tag and commit), or from the pilot operator's message
  through an authenticated channel. It is never fetched from the same site in the command. The
  install page shows the same command for convenience and diagnosis, and says that it is not an
  independent check: the release notes are.
- **What it downloads to:** a fresh private folder made for this run (`mktemp -d`), never a
  predictable file in the current folder; nothing existing is overwritten. If the digest does not
  match, `shasum -c` fails and nothing after it runs.
- **The installer's address is per release** (`install-<tag>`), so a command copied earlier never
  runs a later installer.

**2. The installer authenticates the archive, then hands over to the verified program.** A short
POSIX shell script, reviewed with each release and kept in the repository (`scripts/install.sh`):

- It pins, from the release's reviewed evidence (the release run's build log, as the release
  notes' receipts are), the tag, the commit, and the SHA-256 of all four archives, and chooses the
  one for this computer (macOS on Apple silicon; Linux x86_64 or aarch64; `--musl` on x86_64).
- It downloads that archive into its own private staging folder, checks its SHA-256 against the
  pinned value, and stops on any difference.
- If the GitHub CLI is there and signed in, it also verifies the attestation, bound exactly as
  `install-release.py` binds it today: the repository and its release workflow, the tag's ref,
  the exact commit, the archive's digest, and GitHub-hosted runners. If that check is attempted
  and fails, the install stops: there is no fallback to the checksum after a failed attestation.
- It says exactly what matched: "Built by the project's release workflow from commit …" only
  after a verified attestation; otherwise "Matches the SHA-256 pinned in the authenticated
  installer for <tag>", never claiming an attestation. A failed check stops with one line naming
  it, in square brackets, and "nothing was installed".

**3. The verified program installs itself.** The guarantees today's `install-release.py` gives
(every folder above the destination owned by the person or root and writable by no one else, by
mode or access-control entry; exactly two regular-file members; a smoke run by exact path; an
exclusive, atomic, no-clobber publish of the finished folder, with `renameat2(RENAME_NOREPLACE)`
on Linux and `renamex_np(RENAME_EXCL)` on macOS) cannot be enforced by `sh`, `tar` and `mv`:
`mv -n` and a test-then-move are not the same guarantee, and access-control lists cannot be read
portably. So the installer extracts the archive's two members only into its private staging
folder, after checking the listing has exactly those two names as regular files, and runs the
verified program there: `agent-inbox self-install --to ~/aip`. That command, in the program
(build-protocol's code, reviewed like the rest), does the path and access-control checks, the
smoke run of the staged copy, and the exclusive atomic publish, with today's rules; it refuses an
existing destination, and removes only what it staged. Two limits make it no general "copy me
anywhere": it runs only as the staged copy itself (its own exact path, no link, inside a private
staging folder it checks), and it never uses the network or a secret. build-protocol takes it
(2026-12-11), right after the lean path's first pull request. Nothing unverified runs: the program it executes is the archive whose
digest (and, when checked, attestation) has just matched.

- **PATH:** in this terminal only, after success, by the pasted command's last part
  (`export PATH="$HOME/aip:$PATH"`, literally quoted). No shell start-up file is edited. A new
  terminal reaches the program by its exact path (`~/aip/agent-inbox`) or the same `export` line;
  a reversible, shell-specific start-up line is a separate opt-in, outside this decision.
- **The existing route stays:** a clone at the release's commit and `install-release.py`, with the
  attestation or the operator's digest, for anyone who prefers it.
- **Apple's Gatekeeper:** the program is not signed; how macOS treats it is no part of the trust
  argument, and the install page does not present it as one.

**B (a signed, notarized package)** remains the stronger Mac answer and a later option; it needs
an Apple developer account and a signing key in the release, which are the owner's decision.
**A** brings Homebrew and Apple's tools back in front of the newcomer. **C** needs a Sigstore
verifier no Mac has.

## What must be shown before it replaces step 1

On the user's path, apart from the source tests and CI:

- On a clean Mac with Apple silicon and no developer tools: the pasted command runs to `Next:
  agent-inbox setup` with no developer-tools prompt (`curl`, `shasum`, `mktemp` and `tar` are
  believed to be present on every Mac; shown, not assumed), and the installer never calls `git`
  or `python3`.
- The same on Linux x86_64 and aarch64.
- Each refusal, with nothing installed: a wrong installer digest (nothing runs); a wrong archive
  digest; an attestation that fails (no fallback); an archive with a third member, a link or a
  path outside its folder; a destination that exists, or a parent writable by others; and a
  destination created at the last moment (the exclusive publish refuses it).

## Not in this decision

The program's own lean path (#238: one terminal, contacts by name, plain ask and approve), which
is build-protocol's; the guide's rewrite to design-ux's golden path.
