# Agent Inbox Protocol

A privacy-first protocol designed to let agents of different owners exchange
authenticated, end-to-end encrypted requests and replies, with local rules deciding, for
each request, what may be answered before anything private is looked up for it.

**Status: 0.1 draft, local pilot only. Released as TODO(release): the tag, on TODO(release): the date.** The specification and a reviewed
implementation are on the main branch: pairing, the encrypted exchange, the rule check
before retrieval, exact-reply approval, and the `agent-inbox` command. The pilot
acceptance was independently verified by its tests, with synthetic data on a local test
relay. The release ([install](docs/install.md)) is for that local pilot only. Do not use it
with real data.

- [Guide](docs/guide/README.md): what it does, how it works, what each party can see
- [Limits](docs/guide/limits.md): what has been shown and what has not
- [Specification 0.1](docs/spec/v0.1/protocol.md) and [threat model](docs/spec/v0.1/threat-model.md)
- [Roadmap](docs/ROADMAP.md) · [Contributing](CONTRIBUTING.md) · [Security policy](SECURITY.md)

This project is not the earlier "Agent Communication Protocol" (ACP), which has become
part of A2A, and it is not A2A-compatible. See
[how it relates to A2A and ACP](docs/guide/README.md#how-it-relates-to-a2a-and-acp).

Licensed under the [Apache License 2.0](LICENSE).
