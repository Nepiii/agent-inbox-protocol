# Decision 016: install in one command, with provenance still checked

Status: **accepted** (2026-12-11): the Product Lead's decision, after review-security's security
design sign-off; both implementations (the installer, and the program's `self-install`) are
reviewed separately before rollout. **Amended 2026-12-25** (below: "Amendment: where the line is
given"). Issue #238 (the 0.2 gate: a Mac newcomer to a first answered
question in under 15 minutes, one install command, provenance still checked). Synthetic data only.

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
| The command | `brew install nepiii/agent-inbox/agent-inbox` | open a downloaded `.pkg` | a download, then a verifier the Mac lacks | one pasted command that checks the installer's pinned SHA-256 before running it (below) |
| Needs on a Mac | Homebrew, which itself needs Apple's command line tools | nothing | a Sigstore verifier (for example cosign), not on a Mac | `curl`, `shasum`, `tar`: on every Mac |
| What vouches for the archive | the SHA-256 in the tap's formula | Apple's notarization of our signature | the build's attestation | the SHA-256 pinned in the reviewed installer |
| Linux | rarely used there | no | yes | yes |
| Costs the project | a new repository to keep in step | an Apple developer account, a signing key, notarization in the release | shipping or requiring a verifier | one reviewed script per release, on the site |

## Recommendation: D, with an authenticated bootstrap and a reviewed helper

Three parts, each checked before the next runs. Revised after review-security's design review.

**1. The pasted command authenticates the installer before any shell reads it.**

```
d=$(mktemp -d) && curl -q --proto =https --proto-redir =https -fsSL https://agentinboxprotocol.com/install-<tag> -o "$d/i" && echo "<the installer's SHA-256>  $d/i" | shasum -a 256 -c - && sh "$d/i" && export PATH="$HOME/aip:$PATH"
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
  it, in square brackets, and "nothing was installed". One refusal says more (from v0.2.1): when
  `~/aip` is a real folder already, four more lines say that this same version, if the person
  knows that is what it is, is opened with the line its install printed; that an older one is
  upgraded first; and to run nothing if unsure. They name no path and claim nothing about what is
  in the folder.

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
(2026-12-11), right after the lean path's first pull request. Nothing unverified runs: the program
it executes is the archive whose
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

## Coming back later: the exact line to reopen

PATH is set only in the terminal where the command ran, and no start-up file is edited. So a
person who comes back tomorrow needs the program's full path. The Product Lead's requirement
(2026-12-11): the install's last lines, and the program whenever the inbox closes, print the one
exact line that reopens it by full path, for example `~/aip/agent-inbox …` with the inbox's own
folder, so that pasting that one line is all it takes. The installer prints it after a successful
install (just before `Next: agent-inbox setup`); the program prints it when an inbox closes
(build-protocol's, in design-ux's words, as part of the lean path).

**From v0.2.1 the installer opens the way itself.** After a verified install, and once its staging
folder is gone, it runs the installed program by its full path (`agent-inbox first-start`,
[cli.md](../cli.md)). The program prints the line to reopen first, and then starts `setup`, but
only for a person at that terminal, with no secret in the environment, and with nothing in the
default folder yet, or only what a `setup` that stopped before it made any key left there (an empty
`agent.lock` and an empty `crypto` folder). It never opens an inbox that is there, gives no agent access, and never asks for
a link. One consequence: the pasted command's last part, which sets PATH, runs only after that
inbox closes, and not after Control-C; so none of these lines uses the short name `agent-inbox`.

## Implementation boundaries

From review-security's design sign-off (2026-12-11). Both implementations, the installer and the
program's `self-install`, are reviewed separately before rollout.

**The command and the installer**
- The site points people to the exact official GitHub release, or to the operator's authenticated
  message, for the command to paste. Any copy on the site is labelled diagnostic, so the guide
  never teaches people to take an "independent" pin from the origin that serves the script. The
  trusted note (the command) is kept apart from the artifact it verifies, and the installer's
  digest is bound to the exact release tag and commit.
- HTTPS only, redirects included, with normal certificate checks, and no ambient `curl`
  configuration that could change them (the command passes `-q` so no `.curlrc` is read).
- Cleanup removes only this run's own private staging, on success and on failure. No
  predictable destination; no binary found through PATH is ever run.
- The hash tool is the one each platform really has: `shasum -a 256` on a Mac, `sha256sum` on
  Linux; the release notes give each platform's command.

**The program's `self-install`, a narrow install operation**
- The archive's bytes are verified before anything is extracted. Its members are checked with a
  strict parser, or listing and extraction are shown to read exactly the same archive: exactly two
  canonical regular files, no duplicates, extension headers, links or path tricks.
- The verified binary is run only by its exact staged path. Only the two verified files are copied
  into a fresh private staging folder under the checked destination's parent, so that the final
  exclusive rename is on one filesystem (the download's temporary folder may be on another).
- No generic recursive move, no privilege escalation, and no overwrite or cleanup of anyone else's
  destination. The owner, access-control and ancestor checks hold through publication, and the
  copy smoke-tested and published is the verified one. If any guarantee is unavailable, it stops.
- It cannot serve as a general copy tool or a privileged install path.

## What must be shown before it replaces step 1

On the user's path, apart from the source tests and CI:

- On a clean Mac with Apple silicon and no developer tools: the pasted command runs to `Next:
  agent-inbox setup` with no developer-tools prompt (`curl`, `shasum`, `mktemp` and `tar` are
  believed to be present on every Mac; shown, not assumed), and the installer never calls `git`
  or `python3`.
- The same on Linux x86_64 and aarch64.
- Each refusal, with nothing installed and PATH and the start-up files untouched: a wrong
  installer digest (nothing runs); a wrong archive digest; an attestation that fails (no fallback,
  and never described as verified; the checksum-only route is a named route chosen by the
  bootstrap, not a recovery after a failed attestation); an archive with a third member, a
  duplicate, a link or a path outside its folder; a destination that exists, or a parent writable
  by others; a destination created at the moment of publication; and a temporary folder on another
  volume than the destination.
- The existing verified route (`install-release.py`) still works.

## Not in this decision

The program's own lean path (#238: one terminal, contacts by name, plain ask and approve), which
is build-protocol's; the guide's rewrite to design-ux's golden path.

## Amendment: where the line is given (2026-12-25)

The Product Lead's decision, with review-security's conditions. Where this section and the text above
differ, this section holds.

**What changed.** A release's text is never edited after publication, so that it can be compared with its
file in `docs/releases/`. The line pins the installer's SHA-256, and the installer pins the archives, which exist
only after the tag is built. So the release's text cannot hold the line. **Its source is now
[`docs/install.md`](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md) on GitHub**, or, as before, the
operator's message through an authenticated channel.

**What stays.** The line does not come from the site that serves the installer. The site shows the same page as a copy,
labelled as one, and the guide links to GitHub in full.

**What is lost.** A release's text is bound to its tag; a page on `main` is not. Whoever can change `main` can change
the line. The page is a changeable index: only the version in the line's address and the SHA-256 in it are
fixed.

**So, for each release:**
- a section that names the version, kept when later versions are added; each line is labelled with its version, which
  is also in its address (`install-<tag>`);
- a reader takes only the line labelled with the version they want. If there is none, they wait, and never take another
  version's;
- a line on `main` is public at once. So the installer is served first; then both exact lines are checked
  independently against the tag, the commit, the four archives and the served bytes; only then are they merged.
