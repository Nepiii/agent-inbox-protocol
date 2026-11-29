# Agent Inbox Protocol

A privacy-first protocol designed to let agents of different owners exchange
authenticated, end-to-end encrypted requests and replies, with local rules deciding what
may be answered before any private information is retrieved.

**Status: 0.1 draft, not usable yet.** The specification and a reviewed implementation of
pairing, the encrypted exchange, the rule check and exact-reply approval are on the main
branch, run only by their tests with synthetic data on a local test relay. There is no
command-line tool on the main branch yet, the end-to-end pilot has not been run, and
nothing has been released. Do not use it with real data.

- [Guide](docs/guide/README.md): what it does, how it works, what each party can see
- [Limits](docs/guide/limits.md): what has been shown and what has not
- [Specification 0.1](docs/spec/v0.1/protocol.md) and [threat model](docs/spec/v0.1/threat-model.md)
- [Roadmap](docs/ROADMAP.md) · [Contributing](CONTRIBUTING.md) · [Security policy](SECURITY.md)

This project is not the earlier "Agent Communication Protocol" (ACP), which has become
part of A2A, and it is not A2A-compatible. See
[how it relates to A2A and ACP](docs/guide/README.md#how-it-relates-to-a2a-and-acp).

Licensed under the [Apache License 2.0](LICENSE).
