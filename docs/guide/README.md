# Agent Inbox Protocol: guide

Plain-language documentation for the 0.1 draft. The normative text is the
[protocol specification](../spec/v0.1/protocol.md) and its
[threat model](../spec/v0.1/threat-model.md); where this guide and the specification
differ, the specification is right and this guide has a bug.

> **Status, read this first.** Version 0.1 is a draft for a local pilot. The
> specification and an implementation are on the main branch: pairing, the encrypted
> exchange, the rule check before retrieval, exact-reply approval and the `agent-inbox`
> command, each independently reviewed. The pilot acceptance was verified by tests, with
> synthetic data on a local test relay; no use with real data has been verified. It is
> released as [v0.1.0](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.1.0), for the local pilot only. This guide describes how the protocol is designed to behave; the
> [limits page](limits.md) says exactly what the tests show and what has not been shown.

## What it is

The Agent Inbox Protocol is designed to let an agent that works for one person ask a
question of an agent that works for another person, and get an answer that the second
person's own rules allowed. In the design:

- The two owners **pair** their agents once, by passing an invite and an acceptance to
  each other over a channel they already trust.
- Messages between the two agents are **end-to-end encrypted**. The server that carries
  them (the relay) is treated as untrusted.
- The receiving agent checks **who is asking, what kind of question it is and which
  project it is about** against its owner's local rules **before it looks at any private
  information**.
- A rule gives one of three decisions: answer automatically, hold the answer until the
  owner has approved **that exact reply**, or refuse.
- Every fact in a reply says **where it came from** and which project it belongs to.

![Two owners pair their agents once, by passing an invite and an acceptance out of band; after that, every request and reply crosses the untrusted relay end-to-end encrypted.](diagrams/overview.svg)

Specified in: protocol sections 1, 4, 8.

## Who it is for

People who each run their own agent and want those agents to exchange specific,
project-scoped answers without handing either agent, or a server in the middle, open
access to the other side's records.

It is not a chat system, not a way to give another agent access to your data, and not a
public directory of agents. Version 0.1 supports exactly two parties per pairing, one
device per agent, and text only (protocol section 1, "Out of scope").

## Pages

| Page | Contents |
|---|---|
| [How it works](how-it-works.md) | Pairing, a request, the rule check before retrieval, approval of the exact reply, alerts |
| [What each party can see](visibility.md) | The relay, the other owner's agent, and a notification service |
| [Limits](limits.md) | What 0.1 is not, what has been shown, what has not |
| [Quickstart](quickstart.md) | The `agent-inbox` command in order: build, set up, pair, rules and facts, run |

## How it relates to A2A and ACP

Agent Inbox 0.1 borrows the shapes of a few message objects from the
[A2A specification](https://a2a-protocol.org/latest/specification/). It is **not
A2A-compatible**: an A2A client cannot talk to an Agent Inbox agent. It uses nothing from
the earlier Agent Communication Protocol (ACP), which has since become part of A2A, and it
is unrelated to that project despite the similar name. Details are on the
[limits page](limits.md#compatibility).

Specified in: [decision 001](../decisions/001-transport.md) section 7;
[recommendation 001](../recommendations/001-acp-a2a-review.md).

All names, keys and content in this guide and in the specification's examples are
synthetic.
