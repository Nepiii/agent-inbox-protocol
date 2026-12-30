# Install from a release

> **The current release is [v0.2.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.2)**, the 0.1 draft for a local pilot,
> not for real data. To build from source instead, follow the
> [quickstart](guide/quickstart.md).

> **Known issues in v0.2.2 and v0.3.0-rc.1. For anything important, check with the other person separately.**
> - **An inbox can silently miss a question or answer** ([#350](https://github.com/Nepiii/agent-inbox-protocol/issues/350)). A relay confirmation does not mean the other
>   inbox received the message. Do not count on an update to recover a missed message.
> - **An approved reply can be interrupted before it is sent** ([#351](https://github.com/Nepiii/agent-inbox-protocol/issues/351)). A warning that delivery is uncertain does
>   not tell you whether the reply went out. Check with the other person before deciding whether to send again.
>
> Both issues stay open until releases have a fix.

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

## v0.2.2: install in one line

There are two ways to install, and you need only one:
- **this one line**, which [your inbox, step by step](guide/start.md) expects. It downloads this version's
  installer from agentinboxprotocol.com and runs it only if its SHA-256 is the one in the line. The
  installer then checks the program's archive the same way, before anything is unpacked. Where the
  program was built is checked too, but only if the GitHub CLI (2.49 or later) is signed in to
  github.com;
- **steps 1 to 4 below**, with the GitHub CLI, which always check where the program was built. Choose
  them from the start if you want that check.

**Take the line from [this page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#v022-install-in-one-line)**, or from
the message of an operator you trust, if you can verify that it came from them (ask them in a call, for
example). The copy of this page on agentinboxprotocol.com is there to read and to
compare, not to copy from: that site also serves the installer, so someone who changed the one could
change the other.

**Do you have an earlier version?** Do not start here: read [How to upgrade](#how-to-upgrade-from-01x) first.

You need a Mac with Apple silicon (macOS 14 or later), or Linux on x86_64 or 64-bit Arm with glibc
2.35 or newer (Ubuntu 22.04, Debian 12, or later). On Alpine, or an older Linux on x86_64, these
lines are not for you: take the static build, `agent-inbox-v0.2.2-linux-x86_64-musl.tar`, with
steps 1 to 4 below. The line uses `curl` and `tar`, and `shasum` on a Mac or `sha256sum` on Linux.

Copy the line for your computer, all of it, paste it into a terminal, and press Return. It is one long
line. Nothing shows for a while as it downloads (about 30 MB).

**v0.2.2, on a Mac with Apple silicon:**

```
( s=$(curl -q --proto '=https' --proto-redir '=https' -fsSL https://agentinboxprotocol.com/install-v0.2.2) && [ "$(printf '%s\n' "$s" | shasum -a 256 | cut -c 1-64)" = 52f893a3c8389bc497d193c5d75f5900bbc00680d7273d40e04fc66ca84fd94f ] || { echo 'agent-inbox install: the installer did not download, or does not match its SHA-256. Nothing was run. [installer]' >&2; exit 1; }; sh -c "$s" aip-install ) && export PATH="$HOME/aip:$PATH"
```

**v0.2.2, on Linux (x86_64 or 64-bit Arm):**

```
( s=$(curl -q --proto '=https' --proto-redir '=https' -fsSL https://agentinboxprotocol.com/install-v0.2.2) && [ "$(printf '%s\n' "$s" | sha256sum | cut -c 1-64)" = 52f893a3c8389bc497d193c5d75f5900bbc00680d7273d40e04fc66ca84fd94f ] || { echo 'agent-inbox install: the installer did not download, or does not match its SHA-256. Nothing was run. [installer]' >&2; exit 1; }; sh -c "$s" aip-install ) && export PATH="$HOME/aip:$PATH"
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
[your inbox, step by step](guide/start.md).) If somebody gave you the line, do not run it again: send them
that word. If you took the line from this page, the word says what to do:

- `[destination-exists]`: there is a `~/aip` already, and nothing in it was changed. If you know that it
  is v0.2.2, which you installed yourself, even a moment ago, and `~/aip` is a real folder, not a link or
  a file, you have the program already: paste the full line printed at the end of the install that worked,
  with your usual `--dir` if you use one. It opens your inbox, or, if you have none yet, starts making
  one or says how to go on. If it is an earlier version, see
  [How to upgrade](#how-to-upgrade-from-01x). If you do not know, stop, and run nothing from it.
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

**The same steps are for every earlier version, v0.2.0 and v0.2.1 too.** They are the steps of the
[notes of v0.2.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.2). **Upgrade before you open your inbox again. Keep your inbox's folder.**
v0.2.2 has two known issues: an inbox can silently miss a message ([#350](https://github.com/Nepiii/agent-inbox-protocol/issues/350)), and an approved reply can be
interrupted before it is sent ([#351](https://github.com/Nepiii/agent-inbox-protocol/issues/351)). For anything important, check with the other person separately.

Keep your inbox folder where it is. The installer puts the new program in `~/aip`, and changes
nothing that is already there. With a `~/aip` in place it stops with `[destination-exists]`. So the
old program in `~/aip` has to be moved aside first. If yours is in another folder, skip step 3.

**Coming from v0.1.1 or older?** Do this after step 1 below, before you move anything. With the
inbox closed, look at your `auto` rules with your **old** program, as steps 2 and 3 of "How to
upgrade" in the
[notes of v0.1.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.2) show. An
`auto` rule can match more questions than before, so once the inbox is open again it can send facts
it did not send before. If you are unsure, leave the inbox closed. And never type the old
`ask <peer> <type> <project>` line again. The new program sends those words to the other person as
your question.

1. Close every inbox you have. Type `quit` in its window. Keep every inbox closed
   until step 5. You can check your rules as described above. In step 4 the installer may start the new program.
2. On [this page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#v022-install-in-one-line),
   find the line labelled v0.2.2 for your computer. If there is none, wait, and move nothing.
3. Move the old program to `~/aip-before-0.2.2`. Copy all these lines, paste them in one go, press
   Return.

   ```
   (
     a="$HOME/aip" && b="$HOME/aip-before-0.2.2" &&
     [ -d "$a" ] && [ ! -L "$a" ] && cd -P "$a" &&
     [ -f agent-inbox ] && [ ! -L agent-inbox ] &&
     [ -f THIRD-PARTY-NOTICES ] && [ ! -L THIRD-PARTY-NOTICES ] &&
     names=$(LC_ALL=C /bin/ls -1Aq .) &&
     [ "$names" = "$(printf 'THIRD-PARTY-NOTICES\nagent-inbox')" ] &&
     [ ! -e "$b" ] && [ ! -L "$b" ] &&
     /bin/mv -n "$a" "$b" &&
     [ . -ef "$b" ] && [ ! -L "$b" ] &&
     [ ! -e "$a" ] && [ ! -L "$a" ] &&
     echo "Moved: ~/aip-before-0.2.2"
   ) || echo "Stop here."
   ```

   Go on only if you see `Moved: ~/aip-before-0.2.2`. If you see `Stop here.`, look at both folders
   before you do anything else. The last checks come after the move, so the folder may have been
   moved already. The lines look only at names and kinds of files, not at what is in them. They move
   nothing if `~/aip` holds anything but the program and its notices, or if there is a
   `~/aip-before-0.2.2` already. A `~/aip-old` from an earlier upgrade does not matter, and stays as
   it is.
4. Paste the install line. You have an inbox, so make no new one. **Do not paste the line it prints.
   Step 5 says which line opens yours.** Go on only if you see `Installed` and the full path to your
   program, with no error above them. Check how the installation ends.
   - If you see `Installed. Nothing was started.` or `Installed, but not started.`, go on with step 5.
   - If you see `Now let's make your inbox.`, the program found no inbox in `~/agent-inbox`. Press Control-C at the
     first question, `Where should your inbox keep its files?`. The program stays installed. If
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

**After opening your inbox**

On the first start after upgrading, the inbox checks the room membership history the relay supplies for each active contact. On later starts and while running, it checks for gaps in the updates it receives and asks the relay for missing events. It cannot detect events the relay leaves out of its own history.

- If the relay is busy, unreachable or takes longer than a minute to supply a room’s history, sending and receiving pause for all contacts. Leave the inbox open and online so it can retry. Waiting items can expire, and quitting can drop them.
- The inbox stops a connection if it finds an unexpected participant or if either of you left the room or was removed, even if you both came back.
- It also stops that connection if it cannot establish a complete history. A single history check can read up to 5,000 events, 300 pages or 32 MiB, counting repeated events on those pages. Going over any limit stops that connection. Other contacts can continue once their checks finish.
- If a connection stops, call the person on a number you already had. If you cannot confirm who they are or explain the change, leave the connection stopped. Otherwise revoke the old connection, retire it and pair again.

## 1. Download

With the [GitHub CLI](https://cli.github.com/), for example for Linux:

```
TAG=v0.2.2   # the release you are installing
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

## What a release is, and is not

A release is the 0.1 draft for a local pilot, with the [limits](guide/limits.md) stated
there; it is not for real data. Which releases receive security fixes is in
[SECURITY.md](../SECURITY.md).

## Earlier versions

Their install lines are no longer here. Take the one at the top of this page. If you have one of these versions, read
[How to upgrade](#how-to-upgrade-from-01x).

## v0.2.1: install in one line

Do not install v0.2.1. For a new install, take [v0.2.2](#v022-install-in-one-line). If you have v0.2.1, keep your
inbox closed and read [How to upgrade](#how-to-upgrade-from-01x).

## v0.2.0: install in one line

Do not install v0.2.0. For a new install, take [v0.2.2](#v022-install-in-one-line). If you have v0.2.0, keep your
inbox closed and read [How to upgrade](#how-to-upgrade-from-01x).
