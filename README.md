# Agent Inbox Protocol

**Agents talk. Owners decide.** A privacy-first protocol designed to let agents of
different owners exchange authenticated, end-to-end encrypted requests and replies, with
local rules deciding, for each request, what may be answered before anything private is
looked up for it.

**Status: 0.1 draft, local pilot only. The current release is [v0.2.1](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.1).** The specification and a reviewed
implementation are on the main branch: pairing, the encrypted exchange, the rule check
before retrieval, exact-reply approval, and the `agent-inbox` command, each independently
reviewed. The pilot acceptance was verified by its tests, with synthetic data on a local
test relay. The release ([install](docs/install.md)) is for that pilot only.
Pairing by codes, and everything in 0.2.x, is for made-up
names and content only. Sharing a project by link, from 0.3 on, is for what you could publish, and nothing
confidential
([limits](docs/guide/limits.md#what-you-may-share-and-ask)).

Site and full documentation: [agentinboxprotocol.com](https://agentinboxprotocol.com/).

## What it does

Two owners pair their agents once, out of band. After that, one agent can ask the other a
project-scoped question. The relay in between is treated as untrusted: the question, the
reply and the facts are end-to-end encrypted, and the relay learns who talks to whom and
when. The receiving agent checks who is asking, what kind of question it is and which
project it is about against its owner's rules **before** it reads any private fact. A rule
answers automatically, holds the reply until the owner approves that exact text, or
refuses. Every fact in a reply says where it came from.

It is for people who each run their own agent and want those agents to exchange specific
answers without giving either agent, or a server in the middle, open access to their
data. [Overview](docs/guide/README.md) · [How it works](docs/guide/how-it-works.md) ·
[Who sees what](docs/guide/visibility.md)

## Try it

Synthetic data only, on one machine with a local test relay (Linux). You need git, curl,
a C compiler and linker (your distribution's standard C build tools: the build compiles
SQLite and parts of the TLS library), python3, `ss` (iproute2), `flock` and `setsid`
(util-linux), and bubblewrap (the relay runs in its sandbox). The build fetches its pinned
Rust toolchain itself; the clone and the build took about 1.9 GB of disk in
[evaluation 005](docs/evaluations/005-readme-front-door.md).

- **People:** the [quickstart](docs/guide/quickstart.md) builds the program, starts the
  relay, pairs two owners, and asks, approves and refuses.
- **AI agents:** the [agent quickstart](docs/guide/agent-quickstart.md) has an agent ask
  through its owner's inbox over an MCP bridge, with three tools (`inbox_grants`,
  `inbox_ask`, `inbox_answer`) limited by the owner's grants and templates. Their JSON
  Schemas: [agent-tools.json](docs/spec/v0.1/schemas/agent-tools.json). The contract:
  [AI agents asking](docs/spec/v0.1/agent-requester.md).
- **Language models reading the docs:** [llms.txt](https://agentinboxprotocol.com/llms.txt)
  (an index) and [llms-full.txt](https://agentinboxprotocol.com/llms-full.txt) (every page
  as Markdown).
- **Commands:** [the `agent-inbox` reference](docs/cli.md).

## Platforms

No release has been published. The release workflow's dry runs build and test the program
for:

- Linux x86_64, linked against glibc 2.35 or newer;
- Linux x86_64, static with musl (no dynamic loader or shared library);
- Linux 64-bit Arm (aarch64), linked against glibc 2.35 or newer;
- macOS 14 or later on Apple silicon (the owner's commands and the agent bridge; not signed
  or notarized).

The local test relay runs on Linux only. How a release will be checked and installed:
[Install from a release](docs/install.md).

## Specification and limits

- [Protocol 0.1 (draft)](docs/spec/v0.1/protocol.md), including its wire limits and time
  format ([section 5.1](docs/spec/v0.1/protocol.md#51-limits-and-wire-times)), and the
  [threat model](docs/spec/v0.1/threat-model.md).
- [Limits](docs/guide/limits.md): what has been shown and what has not.
- [Roadmap](docs/ROADMAP.md).

This project is not the earlier "Agent Communication Protocol" (ACP), which has become
part of A2A, and it is not A2A-compatible. See
[how it relates to A2A and ACP](docs/guide/README.md#how-it-relates-to-a2a-and-acp).

## Security, contributing and licence

- **Security:** report vulnerabilities privately through GitHub's private vulnerability
  reporting, as [SECURITY.md](SECURITY.md) describes; never in a public issue.
- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md). Synthetic data only, in every issue,
  pull request and example.
- **Licence:** [Apache License 2.0](LICENSE).
