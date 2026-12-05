# Install from a release

> **No release has been published yet.** Until one is, build from source as the
> [quickstart](guide/quickstart.md) describes. This page says how to install and check a
> release once one exists, so that it can be reviewed before the first one.

A release holds the `agent-inbox` program for Linux (x86_64 and 64-bit Arm) and macOS, a checksum file, and a build
provenance attestation for each program. It does not hold the local relay: the relay is
set up from the repository, as in the quickstart's second step.

| File | What it is |
|---|---|
| `agent-inbox-<tag>-linux-x86_64.tar` | The program for Linux on x86_64. It is linked against the system's glibc (it needs only libc, libm and libgcc_s); the oldest glibc it runs on is stated in that release's notes. SQLite is built in. |
| `agent-inbox-<tag>-linux-x86_64-musl.tar` | The same program for Linux on x86_64, linked statically with musl: the release check proves it needs no dynamic loader and no shared library, so no glibc version. It is meant for Alpine, slim agent containers and systems with a glibc older than the floor; the release is not tested on those. SQLite is built in. |
| `agent-inbox-<tag>-linux-aarch64.tar` | The same as the glibc build, for Linux on 64-bit Arm (aarch64: for example Graviton, Ampere or a Raspberry Pi with a 64-bit system). The same glibc floor applies. |
| `agent-inbox-<tag>-linux-aarch64-musl.tar` | The same as the musl build, for Linux on 64-bit Arm: static, with no dynamic loader and no shared library. Rust's aarch64 musl target does not build position-independent static programs, so this one loads at a fixed address (the x86_64 one at a random one). |
| `agent-inbox-<tag>-macos-arm64.tar` | The program for macOS 14 or later on Apple silicon: the owner's commands (`init`, `pair` and `run`, including `run --agent-endpoint`, which opens the endpoint for an AI agent) and, since #110, `bridge`, which the requesting agent's harness starts. It is **not signed and not notarized** by Apple. |
| `SHA256SUMS` | The SHA-256 of each tar. |

**Which Linux tar.** On a usual distribution with a recent glibc, either works; the glibc
one is the reference build. On Alpine, in a minimal container, or where the glibc one
says a `GLIBC_` version is not found, take the musl one. On Alpine, install the system's CA
certificates (`apk add ca-certificates`) if your relay uses `https`: the program checks a
relay's certificate against the system's store.

Each tar holds exactly two files: the program, `agent-inbox`, and `THIRD-PARTY-NOTICES`, the
licence notices of the software built into it. All five builds are made by the repository's
release workflow (`.github/workflows/release.yml`) on GitHub's hosted runners, from the
commit the release tag points at, after that commit's tests have passed there.

## 1. Download

With the [GitHub CLI](https://cli.github.com/), for example for Linux:

```
TAG=v0.1.0   # the release you are installing
gh release download "$TAG" --repo Nepiii/agent-inbox-protocol \
  --pattern "agent-inbox-$TAG-linux-x86_64.tar" --pattern SHA256SUMS
```

For the static build, the pattern is `agent-inbox-$TAG-linux-x86_64-musl.tar`; on 64-bit Arm,
`agent-inbox-$TAG-linux-aarch64.tar` or `agent-inbox-$TAG-linux-aarch64-musl.tar` (`uname -m`
says `aarch64`). Use the same name in the file names below.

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
  --signer-workflow Nepiii/agent-inbox-protocol/.github/workflows/release.yml \
  --source-ref "refs/tags/$TAG" \
  --deny-self-hosted-runners
```

This succeeds only if the file's SHA-256 has a build provenance attestation made by the
release workflow of this repository, on a GitHub-hosted runner, for that tag. The
attestation names the commit it was built from. Do not use a program for which this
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
downloaded with `gh` or `curl` is not marked. Check the checksum and the attestation
first, whatever the download path.

## What a release is, and is not

A release is the 0.1 draft for a local pilot, with the [limits](guide/limits.md) stated
there; it is not for real data. Which releases receive security fixes is in
[SECURITY.md](../SECURITY.md).
