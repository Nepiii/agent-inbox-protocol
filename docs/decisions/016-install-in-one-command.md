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

## Recommendation: D, with the attestation checked whenever it can be

A short POSIX shell installer, reviewed like any change, published on the project's site with
each release, and kept in the repository (`scripts/install.sh`):

- **It pins the release:** the tag, the commit and the SHA-256 of each of the four archives are
  written into the script, from the release run's build log (as the release notes' receipts are),
  and reviewed with it.
- **One command, which checks the installer before running it:** the pasted line carries the
  installer's own SHA-256, and runs it only if that matches:

  ```
  curl -fsSL https://agentinboxprotocol.com/install-<tag> -o aip-install && echo "<the installer's SHA-256>  aip-install" | shasum -a 256 -c && sh aip-install
  ```

  So nothing downloaded runs before it is verified: the line checks the installer, and the
  installer checks the archive against the digests pinned in it. It is never `curl | sh`. The
  line is published, whole, in the release notes and on the install page; a person copies it from
  there.
- **What it does:** choose the archive for this computer (macOS on Apple silicon, Linux x86_64 or
  aarch64, `--musl` on x86_64); refuse if `~/aip` exists or anything above it is writable by
  others; download the archive over HTTPS into a private staging folder; check its SHA-256
  against the pinned value; if the GitHub CLI is there and signed in, also check its attestation
  (the release workflow, at the tag, from the commit); extract exactly the two expected files;
  run the program once by its exact path; only then move the staging folder into place.
- **Apple's Gatekeeper:** a file fetched with `curl` carries no quarantine flag, so the unsigned
  program runs without a warning, as today. A program downloaded through a browser would be
  blocked; the install page says so.
- **Where the trust sits:** in the page the person copies the line from (the release notes on
  GitHub, and the install page on the project's site, whose files are checked live against the
  reviewed build after each deploy). That page fixes the installer's SHA-256; the installer, once
  verified, fixes the archives'. The installer's address is per release (`install-<tag>`), so a
  line copied earlier never runs a later installer. The attestation is checked whenever the
  GitHub CLI is there, and remains the stronger check.

What it replaces: the guide's step 1 for a person (the clone and `install-release.py` stay, for
someone who wants to build from a checked-out commit or check the attestation without the
installer).

**B (a signed, notarized package)** is the stronger answer for a Mac and may follow; it needs an
Apple developer account and a signing key in the release, which are the owner's decision. **A**
adds Homebrew and Apple's tools back in front of the newcomer. **C** needs a verifier no Mac has.

## What the person sees, and the program on their PATH

design-ux's golden path (#239, step 1) asks for one pasted line that ends with the program ready
in this Terminal and in new ones, with no separate `export PATH` line, and a last line
`Next: agent-inbox setup`.

- **What it says it checked:** the installer names the check it actually made: "Built by the
  project's release workflow from commit …" only when it verified the attestation (the GitHub CLI
  was there); otherwise "Matches the checksum pinned in this installer for <tag>". It never says
  more than it checked. A failed check stops with one line naming it, in square brackets, and
  nothing installed.
- **This Terminal:** a program cannot change the environment of the terminal that started it. So
  the pasted line itself ends with `&& export PATH="$HOME/aip:$PATH"`, run by the person's own
  shell after the installer succeeded.
- **New terminals** need the shell's start-up file to name `~/aip`. That is a change outside the
  person's new folder, so it is proposed, not assumed: the installer adds one line, between
  marker comments naming Agent Inbox, to `~/.zprofile` (zsh, the Mac's default) or `~/.profile`
  (other shells), only if it is not there already; it says so on screen, with the exact file and
  line; it never rewrites anything else in the file; and the guide's last step says how to take
  the line out. Without that line, every new terminal needs the `export` line, as today.

## To check before it is built

- On a fresh Mac with no developer tools: that `curl`, `shasum` and `tar` run without opening
  Apple's installer (believed so, not yet checked on a fresh machine).
- That the installer itself never invokes `git` or `python3`.
- review-security's view on the trust placed in the site's HTTPS delivery, and on whether the
  installer's own SHA-256 belongs in the release notes.

## Not in this decision

The program's own lean path (#238: one terminal, contacts by name, plain ask and approve), which
is build-protocol's; the guide's rewrite to design-ux's golden path.
