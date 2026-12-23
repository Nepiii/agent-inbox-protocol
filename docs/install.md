# Install from a release

> **The current release is [v0.1.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.2)**, the 0.1 draft for a local pilot,
> not for real data. To build from source instead, follow the
> [quickstart](guide/quickstart.md).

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

## The short way, for the step-by-step guide

There are two ways to install, and you need only one:
- **this short way**, which [your inbox, step by step](guide/start.md) expects. It checks that the
  file is exactly the one whose SHA-256 is written on this page. It does **not** check the build
  provenance attestation, which says where the file was built;
- **steps 1 to 4 below**, with the GitHub CLI, which check the attestation too, before anything is
  unpacked. Choose them from the start if you want that check.

**Do you have an earlier 0.1.x?** First read "Before you upgrade" in the
[notes of v0.1.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.2): check your
`auto` rules while your inbox is still closed, and note that `ask` is typed another way. The new
program goes into a folder of its own; your inbox's folder is not touched.

You need a Mac with Apple silicon (macOS 14 or later), or Linux on x86_64 or 64-bit Arm with glibc
2.35 or newer (Ubuntu 22.04, Debian 12, or later). On Alpine, or an older Linux on x86_64, these
lines are not for you: take the static build, `agent-inbox-v0.1.2-linux-x86_64-musl.tar`, with
steps 1 to 4 below. The lines use `curl`, `tar` and `mktemp`, and `shasum` on a
Mac or `sha256sum` on Linux. They download into a temporary folder in your home
folder, check the file there, unpack it, run the program once with `--help`, and only then put it
in place as a new folder, `~/aip`.

Copy all the lines for your computer, paste them into a terminal, and press Return. Nothing shows
while it downloads (about 30 MB); it can take a minute or more.

On a Mac with Apple silicon:

```
NAME=agent-inbox-v0.1.2-macos-arm64.tar &&
SUM=b5409238095332b2c3187dd98539cf4768d78e579ac6899c76e438192fbf7793 &&
[ ! -e "$HOME/aip" ] && [ ! -L "$HOME/aip" ] || { echo "File exists: $HOME/aip"; false; } &&
( GET="$(mktemp -d "$HOME/.aip-install.XXXXXX")" && trap 'rm -rf "$GET"' EXIT INT TERM HUP && cd "$GET" &&
  curl -q --proto '=https' --proto-redir '=https' -fsSL -o "$NAME" "https://github.com/Nepiii/agent-inbox-protocol/releases/download/v0.1.2/$NAME" &&
  printf '%s  %s\n' "$SUM" "$NAME" | shasum -a 256 --check &&
  mkdir -m 700 aip && tar -xf "$NAME" -C aip && aip/agent-inbox --help > /dev/null &&
  { mv -n aip "$HOME/"; [ ! -e aip ] || { echo "Not put in place: $HOME/aip"; false; }; } ) &&
export PATH="$HOME/aip:$PATH" && printf '%s\n' "$HOME/aip/agent-inbox"
```

On Linux:

```
case "$(uname -m)" in
  x86_64) SUM=d6d374dc5066201b7e601da7d1dba944d728fb2dcd89ac356aa9efd5067e2e17 ;;
  aarch64) SUM=996c33b587f8a5b30437ff39c67851ffaab9106539b7056221ab9ef327169713 ;;
  *) SUM=none ;;
esac
NAME="agent-inbox-v0.1.2-linux-$(uname -m).tar" &&
[ ! -e "$HOME/aip" ] && [ ! -L "$HOME/aip" ] || { echo "File exists: $HOME/aip"; false; } &&
( GET="$(mktemp -d "$HOME/.aip-install.XXXXXX")" && trap 'rm -rf "$GET"' EXIT INT TERM HUP && cd "$GET" &&
  curl -q --proto '=https' --proto-redir '=https' -fsSL -o "$NAME" "https://github.com/Nepiii/agent-inbox-protocol/releases/download/v0.1.2/$NAME" &&
  printf '%s  %s\n' "$SUM" "$NAME" | sha256sum --check &&
  mkdir -m 700 aip && tar -xf "$NAME" -C aip && aip/agent-inbox --help > /dev/null &&
  { mv -n aip "$HOME/"; [ ! -e aip ] || { echo "Not put in place: $HOME/aip"; false; }; } ) &&
export PATH="$HOME/aip:$PATH" && printf '%s\n' "$HOME/aip/agent-inbox"
```

It worked if the last two lines are the file's name with `OK`, and the program's full path. The
short name `agent-inbox` works in that window; the full path works in any window. Nothing on your
computer is changed but the new folder.

Each step runs only if the one before it worked. **If the last line is not the program's path,
stop.** Run nothing from this try, and leave any `~/aip` as it is. Then look at the last message:

- `File exists`: there is a `~/aip` already, and it was not changed. Look at what it holds before
  you decide anything about it.
- `FAILED`: the file is not the one this page names, and it was not unpacked. Paste the lines again.
  If it happens twice, tell us privately, as [SECURITY.md](../SECURITY.md) says, not in a public
  issue: someone may have changed the file on its way to you.
- A message of `curl`: the download failed. Check your connection, and paste the lines again.
- `Not put in place`: something came into `~/aip` meanwhile, or the folder could not be made. What
  is there was not changed.
- Anything else: a later step stopped, and the message says which. If it is about the program
  itself, see what you need, above; on x86_64 Linux, the static build may run.

The new folder is put in place whole, or not at all. The lines remove their temporary folder, a
hidden one in your home folder whose name starts with `.aip-install.`, also when a step fails, or
when you stop them or close the window. If one ever stays, nothing uses it.

The checksum shows that the file is the one this page names. To check also where it was built, use
steps 1 to 4 instead; they need the GitHub CLI.

## 1. Download

With the [GitHub CLI](https://cli.github.com/), for example for Linux:

```
TAG=v0.1.2   # the release you are installing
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
attestation before you unpack; the short way checks the SHA-256 written on this page instead.

## What a release is, and is not

A release is the 0.1 draft for a local pilot, with the [limits](guide/limits.md) stated
there; it is not for real data. Which releases receive security fixes is in
[SECURITY.md](../SECURITY.md).
