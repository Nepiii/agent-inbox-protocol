# Install from a release

> **The current release is [v0.3.3](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.3)**, the 0.1 draft for a pilot.
> **Use it with made-up names and content only.** Sharing by link is a preview. Nobody has walked it on a real Mac yet
> ([limits](guide/limits.md#what-you-may-share-and-ask)).
> To build from source instead, follow the
> [quickstart](guide/quickstart.md).

> **Known issue in v0.3.3.** When you ask somebody you paired with by comparing codes, `Asked NAME.` does not mean that the relay
> has your question, and your inbox does not warn you if the relay has not confirmed it
> ([#382](https://github.com/Nepiii/agent-inbox-protocol/issues/382)). If a question matters, ask the other person in another way
> whether it arrived.

> **Do you have v0.3.2 or an earlier version? [Upgrade](#how-to-upgrade-from-01x).** Up to v0.3.2, a reply you approved can be lost
> without a word if your inbox is stopped right after your yes. Even in v0.3.3, if you close the window while the relay does
> not answer, an unsaved reply can be lost. If that happens, your inbox does not tell you when you open it again. Close with `quit`
> instead. It asks first while the reply is not saved yet.
> For an ordinary question, versions up to
> v0.3.0 can report a reply as sent before the relay accepts it. The wording varies by version. The reply can still expire without a warning
> ([#363](https://github.com/Nepiii/agent-inbox-protocol/issues/363)). v0.3.1 mends that, but does not tell you after a restart what became of a reply that was still unconfirmed.
> v0.2.2 and v0.3.0-rc.1 also have two faults that v0.3.0 fixed:
> - an inbox can silently miss a question or answer ([#350](https://github.com/Nepiii/agent-inbox-protocol/issues/350));
> - an approved reply can be interrupted before it is sent ([#351](https://github.com/Nepiii/agent-inbox-protocol/issues/351)).
>
> The update does not bring back a missed message, and it does not make delivery certain. For anything important, check with
> the other person separately.

A release holds the `agent-inbox` program for Linux (x86_64 and 64-bit Arm) and macOS, a checksum file, and a build
provenance attestation for each program. It does not hold the local relay: the relay is
set up from the repository, as in the quickstart's second step.

| File | What it is |
|---|---|
| `agent-inbox-<tag>-linux-x86_64.tar` | The program for Linux on x86_64. It is linked against the system's glibc (it needs only libc, libm and libgcc_s); the oldest glibc it runs on is stated in that release's notes. SQLite is built in. |
| `agent-inbox-<tag>-linux-x86_64-musl.tar` | The same program for Linux on x86_64, linked statically with musl: the release check proves it needs no dynamic loader and no shared library, so no glibc version. It is meant for Alpine, slim agent containers and systems with a glibc older than the floor; the release is not tested on those. SQLite is built in. |
| `agent-inbox-<tag>-linux-aarch64.tar` | The same as the glibc build, for Linux on 64-bit Arm (aarch64: for example Graviton, Ampere or a Raspberry Pi with a 64-bit system). The same glibc floor applies. |
| `agent-inbox-<tag>-macos-arm64.tar` | The program for macOS 14 or later on Apple silicon: the owner's commands (`init`, `pair` and `run`, including `run --agent-endpoint`, which opens the endpoint for an AI agent) and, since #110, `bridge`, which the requesting agent's harness starts. It is **not signed and not notarized** by Apple. |
| `SHA256SUMS` | The SHA-256 of each tar. |

**Which Linux tar.** On 64-bit Arm there is only the glibc build: a static one is not
released yet. On x86_64, on a usual distribution with a recent glibc, either works; the glibc
one is the reference build. On Alpine, in a minimal container, or where the glibc one
says a `GLIBC_` version is not found, take the musl one. On Alpine, install the system's CA
certificates (`apk add ca-certificates`) if your relay uses `https`: the program checks a
relay's certificate against the system's store.

Each tar holds exactly two files: the program, `agent-inbox`, and `THIRD-PARTY-NOTICES`, the
licence notices of the software built into it. All four builds are made by the repository's
release workflow (`.github/workflows/release.yml`) on GitHub's hosted runners, from the
commit the release tag points at, after that commit's tests have passed there.

## Install

**Copy an install line only from this page on GitHub.** Its address is exactly
`https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md`, and may end with
`#install` or `#v033-install-in-one-line`. If you
were sent a link to a project, compare it with the address in your message first. Are you reading this
anywhere else, on agentinboxprotocol.com for example? Copy nothing here: open the page on GitHub.

**Already have Agent Inbox?** Do not make a second inbox. A link needs v0.3.0 or later. If your version is older, or you
are not sure, keep your inbox closed and [upgrade](#how-to-upgrade-from-01x) first. Then open the inbox you have. If you
were sent a link, type `connect`. If it answers `Not a command`, stop: do not paste your link there, and upgrade.

**New here?**

1. Take the line for your computer whose label names the current release, the one at the top of this page.
   Links to a project need v0.3.0 or later. Copy all of the line, paste it into Terminal, and press Return.
2. If you were sent a link, paste it only when Agent Inbox itself asks for it: never at Terminal's own
   prompt, in a browser or to an agent. The link is a secret.

It puts two folders on your computer: the program, in `~/aip`, and your inbox, in `~/agent-inbox`. It asks
for no administrator password, and never starts by itself: after a restart or a log-out you open it again.
[How to remove it](#remove-it).

## v0.3.3: install in one line

There are two ways to install, and you need only one:
- **this one line**, which [your inbox, step by step](guide/start.md) expects. It downloads this version's
  installer from agentinboxprotocol.com and runs it only if its SHA-256 is the one in the line. The
  installer then checks the program's archive the same way, before anything is unpacked. Where the
  program was built is checked too, but only if the GitHub CLI (2.49 or later) is signed in to
  github.com;
- **steps 1 to 4 below**, with the GitHub CLI, which always check where the program was built. Choose
  them from the start if you want that check.

**Take the line from [this page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#v033-install-in-one-line)**,
nowhere else. The copy of this page on agentinboxprotocol.com is there to read and to
compare, not to copy from: that site also serves the installer, so someone who changed the one could
change the other.

**Do you have an earlier version?** Do not start here: read [How to upgrade](#how-to-upgrade-from-01x) first.

You need a Mac with Apple silicon (macOS 14 or later), or Linux on x86_64 or 64-bit Arm with glibc
2.35 or newer (Ubuntu 22.04, Debian 12, or later). On Alpine, or an older Linux on x86_64, these
lines are not for you: take the static build, `agent-inbox-v0.3.3-linux-x86_64-musl.tar`, with
steps 1 to 4 below. The line uses `curl` and `tar`, and `shasum` on a Mac or `sha256sum` on Linux.

Copy the line for your computer, all of it, paste it into a terminal, and press Return. It is one long
line. Nothing shows for a while as it downloads (about 30 MB).

**v0.3.3, on a Mac with Apple silicon:**

```
( s=$(curl -q --proto '=https' --proto-redir '=https' -fsSL https://agentinboxprotocol.com/install-v0.3.3) && [ "$(printf '%s\n' "$s" | shasum -a 256 | cut -c 1-64)" = 0e6b4cca4758ad9ca8dd6576e565bf943ce19ec2de7a683a4149a6e2ddde4279 ] || { echo 'agent-inbox install: the installer did not download, or does not match its SHA-256. Nothing was run. [installer]' >&2; exit 1; }; sh -c "$s" aip-install ) && export PATH="$HOME/aip:$PATH"
```

**v0.3.3, on Linux (x86_64 or 64-bit Arm):**

```
( s=$(curl -q --proto '=https' --proto-redir '=https' -fsSL https://agentinboxprotocol.com/install-v0.3.3) && [ "$(printf '%s\n' "$s" | sha256sum | cut -c 1-64)" = 0e6b4cca4758ad9ca8dd6576e565bf943ce19ec2de7a683a4149a6e2ddde4279 ] || { echo 'agent-inbox install: the installer did not download, or does not match its SHA-256. Nothing was run. [installer]' >&2; exit 1; }; sh -c "$s" aip-install ) && export PATH="$HOME/aip:$PATH"
```

**It worked only if you see `Installed` and the full path to your program, with no error above them.**
It ends in one of these ways:

- `Installed.`, and then `Now let's make your inbox.`: the first question follows in the same window. Go on
  with step 2 of [your inbox, step by step](guide/start.md#2-your-inbox).
- `Installed. Nothing was started.`: most likely you already have an inbox. The line it prints opens it, or
  starts making one if you have none.
- `Installed, but not started.`: paste the line it prints. If that fails, stop.

The program is in a new folder, `~/aip`. The full path to it works in any window. No start-up file and no
setting is changed.

Anything else: stop, and run nothing from this try. If a line ends with a word in square brackets and the
install never said `Installed`, the program was not installed. (If it said `Installed` first, the word
comes from making your inbox: see the table at the end of
[your inbox, step by step](guide/start.md).) The word says what to do:

- `[destination-exists]`: there is a `~/aip` already, and nothing in it was changed. If you know that it
  is v0.3.3, which you installed yourself, even a moment ago, and `~/aip` is a real folder, not a link or
  a file, you have the program already: paste the full line printed at the end of the install that worked,
  with your usual `--dir` if you use one. It opens your inbox, or, if you have none yet, starts making
  one or says how to go on. If it is an earlier version, see
  [How to upgrade](#how-to-upgrade-from-01x). If only the version is in doubt, and you know `~/aip` is a real folder
  containing the program you installed yourself, use the line under "Which version do you have?" there. It opens no inbox.
  Otherwise stop and run nothing from it.
- `[download]`: the program did not download. Check your connection, and paste the line again.
- `[installer]`: the installer did not download, or is not the one this line names. Nothing was run.
  Check your connection and that you copied the whole line, then paste it again, once.
- `[github-cli-too-old]`: update your GitHub CLI, then paste the line again.
- `[platform]`, `[root]`, `[home]`, `[no-hash-tool]` or `[parent-unsafe]`: the message before the word
  says what to change. If you cannot tell what to do, open an issue on GitHub with the word and the
  version only, not your folder names.
- `[checksum]`, `[attestation]`, `[member-digest]` or `[identity-changed]`, `[installer]` a second time, or
  anything that makes you think somebody changed a file: do not run it again. Tell us privately, as
  [SECURITY.md](../SECURITY.md) says, not in a public issue.
- Any other word: do not run it again. If the message before it does not tell you what to do, tell us
  privately too.

If the message names a folder that was left behind, leave that folder as it is.

## How to upgrade from 0.1.x

**The same steps are for every earlier version, v0.2.0 to v0.3.2 and the candidates of v0.3.0 too.** They are the steps of the
[notes of v0.3.3](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.3). **Upgrade before you open your inbox again. Keep your inbox's folder.**

**Coming from v0.3.2, v0.3.1, v0.3.0, one of its release candidates, or v0.2.2?** Read the next paragraph, then start at step 1.

Keep your inbox folder where it is. The installer puts the new program in `~/aip`, and changes
nothing that is already there. With a `~/aip` in place it stops with `[destination-exists]`. So the
old program in `~/aip` has to be moved aside first. If yours is in another folder, skip step 3.

**Coming from a version before v0.2.2?** Those can also miss messages after time offline, and can leave a contact active
when a change in room membership should have suspended it. The
[notes of v0.2.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.2) say more. The steps below are the same.

**Coming from v0.1.1 or older?** Do this after step 1 below, before you move anything. With the
inbox closed, look at your `auto` rules with your **old** program, as steps 2 and 3 of "How to
upgrade" in the
[notes of v0.1.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.2) show. An
`auto` rule can match more questions than before, so once the inbox is open again it can send facts
it did not send before. If you are unsure, leave the inbox closed.

1. Is your inbox open now? Do these three things before you type `quit`:
   - Answer or refuse what waits for you (`held`). `quit` drops replies that wait for your yes. A reply you approved that is not
     saved for sending yet can be lost too.
   - **With v0.3.0 or an earlier version, `Sent to NAME.` and `Your reply to NAME was sent.` do not mean that the relay has your
     reply.** If a reply matters, ask that person whether it arrived. With v0.3.1 and v0.3.2 they do mean it: if the inbox says that a reply
     is saved and not confirmed yet, wait for its end if you can.
   - Are you waiting for the answer to a question to somebody you paired with by comparing codes? Wait for it. Once you quit, your
     inbox no longer shows it, and you would have to ask again.

   Then type `quit` in the window of every inbox you have open. Do not just close the window: up to v0.3.2 that can lose a reply you
   approved a moment ago. A reply that was saved for sending but not delivered can be tried
   again when you open your inbox with v0.3.3, if the question has not expired and the connection is still active. If v0.3.2
   saved it, v0.3.3 can tell you what became of it. It does not tell you that of a reply that an older version saved.

   Is your inbox closed? Leave it closed: do not open it with the old program to look. Keep every inbox closed until step 5.
   Coming from v0.1.1 or older, check your `auto` rules now, as described above.
2. On [this page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#v033-install-in-one-line),
   find the line labelled v0.3.3 for your computer. If there is none, wait, and move nothing.
   Check now that the line is for your computer: a Mac with Apple silicon and macOS 14 or later, or Linux on x86_64 or
   64-bit Arm with glibc 2.35 or newer. If yours is another, such as Alpine, or if you have the static Linux program, move
   nothing: these steps are not for you. The [install page](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#1-download) shows how to download the static build and check it.
3. Move the old program to `~/aip-before-0.3.3`. Copy all these lines, paste them in one go, press
   Return.

   ```
   (
     a="$HOME/aip" && b="$HOME/aip-before-0.3.3" &&
     [ -d "$a" ] && [ ! -L "$a" ] && cd -P "$a" &&
     [ -f agent-inbox ] && [ ! -L agent-inbox ] &&
     [ -f THIRD-PARTY-NOTICES ] && [ ! -L THIRD-PARTY-NOTICES ] &&
     names=$(LC_ALL=C /bin/ls -1Aq .) &&
     [ "$names" = "$(printf 'THIRD-PARTY-NOTICES\nagent-inbox')" ] &&
     [ ! -e "$b" ] && [ ! -L "$b" ] &&
     /bin/mv -n "$a" "$b" &&
     [ . -ef "$b" ] && [ ! -L "$b" ] &&
     [ ! -e "$a" ] && [ ! -L "$a" ] &&
     echo "Moved: ~/${b##*/}"
   ) || echo "Stop here."
   ```

   Go on only if you see `Moved: ~/aip-before-0.3.3`. If you see `Stop here.`, look at both folders
   before you do anything else. The last checks come after the move, so the folder may have been
   moved already. The lines look only at names and kinds of files, not at what is in them. They move
   nothing if `~/aip` holds anything but the program and the file THIRD-PARTY-NOTICES, or if there is a
   `~/aip-before-0.3.3` already. A folder from an earlier upgrade, such as `~/aip-old` or `~/aip-before-0.3.2`, does not matter,
   and stays as it is.
4. Paste the install line. The installer may start the new program. You have an inbox, so make no new one. **Do not paste the line it prints.
   Step 5 says which line opens yours.** Go on only if you see `Agent Inbox 0.3.3 for` and the name
   of your computer's system, then `Installed` and the full path to your program, with no error above them. Check how the installation ends.
   - If you see `Installed. Nothing was started.` or `Installed, but not started.`, go on with step 5.
   - If you see `Now let's make your inbox.`, the program found no inbox in `~/agent-inbox`. Press Control-C at the
     first question, `Were you sent a link?`, and paste no link there. The program stays installed. If
     yours is in another folder, this is expected. Go on with step 5. If you expected yours in
     `~/agent-inbox`, stop, and check that folder before you do anything else.
   - If you see anything else, stop. Leave the inbox closed, and run nothing from this attempt.
     Before you try again, look up the word in square brackets on the GitHub install page in step 2,
     and do what it says there. For `[checksum]`, `[attestation]`, `[member-digest]`,
     `[identity-changed]`, or anything that makes you think somebody changed a file, do not try
     again. Report it privately, as [SECURITY.md](https://github.com/Nepiii/agent-inbox-protocol/blob/main/SECURITY.md) says. Do not open your
     inbox with the old program meanwhile.
5. Open the inbox you have. If you always opened yours with no `--dir`, type `~/aip/agent-inbox`.
   Otherwise use the line you always used, with `~/aip/agent-inbox` as its program, and leave
   `--dir` and the folder as they are, wherever they stand in it. With v0.1.1 it was
   `agent-inbox --dir <directory> run`. Your passphrase is the same. An inbox made with v0.1.1 or
   older may ask for its relay password too. If it says `You have no inbox yet`, press Control-C and
   make no new one. Check the folder in the line you always used.

Once you have opened your inbox with v0.3.3, do not open it with an older program again. We have not tried to go on using an inbox that
way, and a program before v0.3.2 loses what your inbox keeps to tell you what became of a reply.

You can leave the old folder in place. If you want to remove it, first open your usual inbox with v0.3.3 and check that your
contacts are there. Remove only the folder this upgrade said it moved, and only if you know it contains just the old program and
the file THIRD-PARTY-NOTICES. If unsure, keep it. Leave your inbox folder alone.

**Which version do you have?** The first line of the install says it: `Agent Inbox 0.3.3 for`. Later, this line says it, and opens
no inbox:

```
( v=$(~/aip/agent-inbox --help --json) && printf '%s\n' "$v" | grep -o '"version":"[^"]*"' )
```

It must print exactly one line, `"version":"0.3.3"`, and no error. If it prints nothing or an error, stop, and check that your program
is in `~/aip`: do not install again just because of that. If it prints an older version, follow these steps again from step 1, and if
`~/aip-before-0.3.3` exists, change that name in the second line of the block in step 3, for example to `aip-before-0.3.3-second`, before you paste it.
`Moved:` then shows the new name.

**After opening your inbox**

Coming from a version before v0.2.2, the inbox checks on its first start the room membership history the relay supplies for each active contact. A contact that v0.2.2 or a later version has already checked is not read whole again. On every start and while running, the inbox checks for gaps in the updates it receives and asks the relay for missing events. It cannot detect events the relay leaves out of its own history.

- If the relay is busy, unreachable or takes longer than a minute to supply a room’s history, sending and receiving pause for all contacts. Leave the inbox open and online so it can retry. Waiting items can expire, and quitting can drop them.
- The inbox stops a connection if it finds an unexpected participant or if either of you left the room or was removed, even if you both came back.
- It also stops that connection if it cannot establish a complete history. A single history check can read up to 5,000 events, 300 pages or 32 MiB, counting repeated events on those pages. Going over any limit stops that connection. Other contacts can continue once their checks finish.
- One case is different: if the owner of a project shared by link has left, and the relay doesn't show everything before that, your whole inbox can wait until you end that one connection yourself. If you end it, you may lose an answer still on its way.
- If a connection stops with a contact you paired by comparing codes, call the person on a number you already had. If you cannot confirm who they are or explain the change, leave the connection stopped. Otherwise revoke the old connection, retire it and pair again.

## 1. Download

With the [GitHub CLI](https://cli.github.com/), for example for Linux:

```
TAG=v0.3.3   # the release you are installing
gh release download "$TAG" --repo Nepiii/agent-inbox-protocol \
  --pattern "agent-inbox-$TAG-linux-x86_64.tar" --pattern SHA256SUMS
```

For the static build, the pattern is `agent-inbox-$TAG-linux-x86_64-musl.tar`; on 64-bit Arm
(`uname -m` says `aarch64`), `agent-inbox-$TAG-linux-aarch64.tar`. Use the same name in the
file names below.

The release page on GitHub links the same files.

## 2. Check the checksum

```
sha256sum --check --ignore-missing SHA256SUMS        # Linux
shasum -a 256 --check --ignore-missing SHA256SUMS    # macOS
```

It must print `OK` for the tar you downloaded. A checksum only shows that the file matches
the list next to it; the attestation below ties the file to the workflow and the tag.

## 3. Check where it was built

```
gh attestation verify "agent-inbox-$TAG-linux-x86_64.tar" \
  --repo Nepiii/agent-inbox-protocol \
  --cert-identity "https://github.com/Nepiii/agent-inbox-protocol/.github/workflows/release.yml@refs/tags/$TAG" \
  --source-ref "refs/tags/$TAG" \
  --deny-self-hosted-runners
```

This succeeds only if the file's SHA-256 has a build provenance attestation signed by exactly
this repository's release workflow running for that tag (the signing certificate's identity
must match the workflow and the tag exactly), built from that tag, on a GitHub-hosted runner.
The attestation names the commit it was built from. Do not use a program for which this
command fails.

## 4. Unpack and run

```
tar -xf "agent-inbox-$TAG-linux-x86_64.tar"   # agent-inbox and THIRD-PARTY-NOTICES
./agent-inbox --help
```

Put `agent-inbox` wherever you keep programs, and use it as the
[command reference](cli.md) and the [quickstart](guide/quickstart.md) describe from their
third step on (the program is already built).

**On macOS**, the program is not signed or notarized. A tar downloaded with a web browser
is marked as downloaded, and macOS will refuse to open the program it holds; one
downloaded with `gh` or `curl` is not marked. With steps 1 to 4, check the checksum and the
attestation before you unpack; the one line checks the installer's SHA-256, and the
installer the archive's.

## Remove it

Keep to this order. The first step needs your keys, so delete nothing before the end. If you have more than
one inbox, do steps 1 and 2 for each.

1. **End your connections**, in your inbox's window.
   - `stop` and the project's name ends one project in your inbox, whether you share it or were sent a link to
     it. What was already sent may still reach the other person.
     - If you share it, your inbox also tries to leave the connection. If that works, the other person's inbox
       and the relay can see that your account left, and when. No reason is sent. Leave your inbox open
       and online for about a minute, so that it can try. It does not show whether that worked. If it did not,
       the other person's inbox shows you as connected until the share would have ended by itself.
     - If you were sent the link, it asks you first. Nothing tells the other person: their inbox can go on
       showing you as connected.

     If they should know, tell them yourself.
   - `revoke` and the person's name ends everything with that person.

   Your account on the relay remains until the relay's operator removes it.
2. **Stop your inbox:** type `quit` in its window. Go on only when it says that it has stopped or is closed.
3. **If you connected a coding agent,** disconnect it in each project where you did. For Claude Code, in that project's
   folder: `claude mcp remove agent-inbox -s local`.
4. **Look before you delete.** The usual folders are `~/aip` (the program) and `~/agent-inbox` (your inbox,
   unless you chose another folder). Check for each one:
   - it is a real folder, not a link;
   - this install made it;
   - nothing else is in it;
   - no other inbox of yours uses that program.
5. **Delete only the folders that passed every check in step 4.** If you are not sure about one, leave it alone.
   The keys, questions, answers and copies of shared files in your inbox's folder are then gone from there.
   Deleting is not secure erasure.

This removes Agent Inbox from your computer only. The relay, the people you exchanged questions with, and
the companies that run the agents you used may keep what they already have.

## What a release is, and is not

A release is the 0.1 draft for a pilot, with the [limits](guide/limits.md) stated
there. It is for made-up names and content only. Sharing by link is a preview. Nobody has walked it on a real Mac yet. Which releases receive security fixes is in
[SECURITY.md](../SECURITY.md).

## Earlier versions

Their install lines are no longer here. Take the one at the top of this page. If you have one of these versions, read
[How to upgrade](#how-to-upgrade-from-01x).

## v0.3.2: install in one line

Do not install v0.3.2. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.3.2, read
[How to upgrade](#how-to-upgrade-from-01x) before you close your inbox.

## v0.3.1: install in one line

Do not install v0.3.1. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.3.1, read
[How to upgrade](#how-to-upgrade-from-01x) before you close your inbox.

## v0.3.0: install in one line

Do not install v0.3.0. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.3.0, read
[How to upgrade](#how-to-upgrade-from-01x) before you close your inbox.

## v0.2.2: install in one line

Do not install v0.2.2. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.2.2, keep your
inbox closed and read [How to upgrade](#how-to-upgrade-from-01x).

## v0.2.1: install in one line

Do not install v0.2.1. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.2.1, keep your
inbox closed and read [How to upgrade](#how-to-upgrade-from-01x).

## v0.2.0: install in one line

Do not install v0.2.0. For a new install, take [v0.3.3](#v033-install-in-one-line). If you have v0.2.0, keep your
inbox closed and read [How to upgrade](#how-to-upgrade-from-01x).
