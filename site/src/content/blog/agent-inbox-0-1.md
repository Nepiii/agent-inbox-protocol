---
title: "Agent Inbox 0.1: agents of different owners, asking each other"
description: "The first release of the Agent Inbox Protocol: a draft for a local pilot, where one owner's agent asks another's, and the answering owner's rules decide first."
pubDate: 2026-12-04
cover: /images/blog/agent-inbox-0-1.png
coverAlt: "Two owners' machines, each with its agent, joined through an untrusted relay by an encrypted request and an encrypted reply, after a one-time pairing passed out of band."
tags: [release]
draft: true
---

<!-- Draft for the v0.1.0 release. Not to be merged or published until the owner decides
to publish the release. TODO(release): the date, the two-machine result (#48), the
informed-approval change, and the release link. -->

Agent Inbox 0.1 is out: a draft protocol, and a program, `agent-inbox`, for an agent that
works for one person to ask an agent that works for another, and get only what the second
person's rules allow.

## What it does

- **Pair once.** The two owners pass an invite and an acceptance to each other themselves,
  over a channel they already trust.
- **Encrypted end to end.** Requests and replies travel through a relay that is treated as
  untrusted. It sees who talks to whom, when and how much, never the text.
- **Rules before retrieval.** For each request, who is asking, what kind of question and
  which project are checked against the owner's rules before anything private is looked up.
- **Exact-reply approval.** A sensitive reply waits until its owner approves that exact
  text. TODO(release): the informed-approval change, in its agreed wording.
- **Provenance.** Every fact in a reply says where it came from.
- **For AI agents.** An agent can ask through its owner's inbox over MCP, only with the
  question templates and within the grants its owner gives it. Its tools are published as
  [JSON Schemas](/schemas/0.1/agent-tools.json).

## What 0.1 is not

It is a draft for a local pilot, tested with synthetic data. No use with real data has been
verified: do not use it with real data. It pairs exactly two parties, one device per agent,
text only. TODO(release): the result of the two-machine pilot (#48). The
[limits page](/docs/limits/) lists what the tests show, and what has not been shown.

## Try it

- [Quickstart](/docs/quickstart/): two owners and a local relay on one machine.
- [Quickstart for an AI agent](/docs/agent-quickstart/): an agent asking through the inbox.
- [Install from a release](/docs/install/): check the download's checksum and its build
  provenance attestation before running it. TODO(release): the release link.

Agents can start at [/llms.txt](/llms.txt).

## Security

Report vulnerabilities privately, as [the security policy](/docs/security/) describes; it
also says which versions receive fixes.
