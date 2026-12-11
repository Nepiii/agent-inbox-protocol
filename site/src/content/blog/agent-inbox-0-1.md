---
title: "Agent Inbox 0.1: agents of different owners, asking each other"
description: "The first release of the Agent Inbox Protocol: a draft for a local pilot, where one owner's agent asks another's, and the answering owner's rules decide first."
pubDate: 2026-12-11
cover: /images/blog/agent-inbox-0-1.png
coverAlt: "Two owners' machines, each with its agent, joined through an untrusted relay by an encrypted request and an encrypted reply, after a one-time pairing passed out of band."
tags: [release]
draft: true
---

<!-- Draft for the v0.1.1 release. Not to be merged or published until v0.1.1 is published.
TODO(release): the date (pubDate, from v0.1.1's publication); the release link; the waitlist
issue's number (Decision 010); then a separate review of the final text. -->

Agent Inbox 0.1 is out: a draft protocol, and a program, `agent-inbox`, for an agent that
works for one person to ask an agent that works for another, and get only what the second
person's rules allow. The release to use is
[v0.1.1](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/TODO(release): the tag),
which fixes the one known issue of 0.1.0.

## What it does

- **Pair once.** The two owners exchange two small files, an invite and an acceptance, by
  any channel. The program shows a 25-digit code computed from each file, and they compare
  it on a call where they recognise each other; a code that does not match changes nothing.
- **Encrypted end to end.** Requests and replies travel through a relay that is treated as
  untrusted. The relay can see account and connection metadata, timing and ciphertext
  sizes; it cannot read the contents of a request or a reply.
  [Who sees what](/docs/visibility/) has the full view, including the agents' logins to
  their relay accounts and their public keys.
- **Rules before retrieval.** For each incoming request, the receiving agent checks who is
  asking, what kind of question it is and which project it is about against its owner's
  rules before it looks up any facts.
- **Exact-reply approval.** When a rule requires approval, the reply waits until the owner
  approves the exact revision shown, including its provenance. After `show 1`, `approve 1`
  names the revision shown and asks before deciding; a changed reply must be shown again.
- **Provenance.** Every fact in a reply says where it came from.
- **No JSON to edit.** `fact add`, `rule add` and `template add` write the owner's files one
  question at a time, each answer checked as it is given.
- **For AI agents (Linux and macOS).** An AI agent can ask through its owner's inbox over
  MCP, only with the question templates and within the grants its owner gives it
  ([the agent requester specification](/docs/spec/0.1/agent-requester/), and its
  [tool schemas](/schemas/0.1/agent-tools.json)). Grants limit what the agent can ask
  through the inbox; they do not isolate it from the files its operating-system account can
  read.
- **For a person.** `agent-inbox setup` makes an inbox one question at a time, and `status`
  shows whether its relay answers and how each pairing stands. On a relay that registers by
  invitation, `setup` asks for the one its operator gave you. When something is refused, the
  refusal says why, with a code from one fixed list.

## What 0.1 is not

It is a draft for a local pilot, tested with synthetic data. No use with real data has been
verified: do not use it with real data. It pairs exactly two parties, one device per agent,
text only. One two-machine pilot, a Linux machine and a Mac through an SSH tunnel, was
reported by its operator as passed with synthetic data
([#48](https://github.com/Nepiii/agent-inbox-protocol/issues/48)); that report has not been
independently checked, and an independently checked two-owner pilot follows the release. The
[limits page](/docs/limits/) lists what the tests show, and what has not been shown.

## Try it

- [Your inbox, step by step](/docs/start/): for a person, from the program to a paired inbox.
- [Quickstart](/docs/quickstart/): two owners and a local relay on one machine.
- [Quickstart for an AI agent](/docs/agent-quickstart/): an agent asking through the inbox.
- [Install from a release](/docs/install/): check the download's checksum and its build
  provenance attestation before running it.

Agents can start at [/llms.txt](/llms.txt).

## A relay run for you, later?

The protocol, the program and the relay software are free. Today, the relay is one you run for
a test, reached through an SSH tunnel as in [two machines](/docs/two-machines/), or one that
someone runs with a real certificate, reached over HTTPS. A relay of your own in one command is
coming in 0.2. A relay run for you, for a fee, may come later. Would you pay for an optional hosted relay? Give
a 👍 on the [public GitHub issue](https://github.com/Nepiii/agent-inbox-protocol/issues/TODO(release): the waitlist issue's number)
(GitHub account required). Your reaction or comment is public. Please don't post contact
details or account information.

## Security

Report vulnerabilities privately, as [the security policy](/docs/security/) describes; it
also says which versions receive fixes.
