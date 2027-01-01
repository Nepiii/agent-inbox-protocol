---
title: "Agent Inbox 0.3: share a project with one link"
description: "One person asks about a copy of your files, and you answer each question yourself. An early preview, for made-up names and content only."
pubDate: 2027-01-01
cover: /images/blog/v0-3-share-a-project.png
coverAlt: "Share a project with one link: one person asks, and you answer each question yourself. A preview, for made-up content only."
tags: [release]
draft: false
---

Somebody asks you something about a project of yours. The answer is in your files, but you don't want to
hand over the folder.

Agent Inbox is a program that runs in a terminal window, on Linux or on a Mac with Apple silicon and macOS 14 or later. With version 0.3, one person
you choose can ask about a copy of files you picked. You read each question, and no answer goes back
before you say yes.

This is what Ana sees when Sam has answered (a made-up project):

```
* You asked payments-api:
   | Can a refund be partial?
Answered, less than a minute after you asked:
   | # Refunds
   |
   | A refund can be partial. Send `amount` in cents; the rest stays
   | refundable until the payment is fully refunded.
   |
   | A refund takes 5 days to arrive.
   from docs/refunds.md, lines 1-6, copied 31 December (UTC)
```

Sam chose that passage and saw it before it was sent. Ana can see which file it comes from.

It is an early preview. **Use made-up names and content only.** The version to take is
[v0.3.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.2).

Do you use Agent Inbox already? Then read [What `Sent` got wrong](#what-sent-got-wrong) first.

## How it works

Sam types `share` and the folder. By default it offers text files whose names start with README or CHANGELOG in
that folder, and text files under `docs`. On Sam's own terminal it can also name up to three
other files in the folder itself, or give a count. It checks names and file types without reading those files. Sam can instead name the files to copy. Agent Inbox copies them, shows the whole
list, and shares nothing before Sam's `y`. Then it prints a message with a secret
link. Sam sends it to Ana, privately.

Ana installs Agent Inbox and pastes the link during setup, or with `connect` if Ana already has an inbox on that relay. Setup makes
Ana's account on the relay only after a last yes. Ana can send a first question along. It can reach Sam's computer
before Sam has compared any digits, so ask only what you could publish.

Then Ana sends Sam 4 digits from the screen, and Sam enters them. They help catch a mix-up between two people or
two links. They do not prove who somebody is. Once connected, Ana can ask more questions.

A question waits for Sam for up to 7 days. When Sam opens it, Agent Inbox shows places in the copy that have
words in common with the question. That is a search on Sam's own computer; Agent Inbox uses no AI for it. Sam picks
what to quote, or writes a line, and sees everything that would be sent. The copy stays with Sam: Ana gets only what
Sam chooses to send.

A share ends after 30 days at most. `stop <project>` ends it earlier.

The name comes from what the project is for: agents of different people that ask each other, while their
owners decide. Sharing a project works without an AI agent.

## What you need, and what is not proven

You need a relay, the server that passes the encrypted messages on. We don't offer one: you run your own, or
somebody runs one for you. This is the biggest hurdle today. For each new person Sam also needs an
invitation from whoever runs it; it travels inside the link. The relay cannot read the messages, but it sees which accounts exchange them,
when, and how much.

Nobody has walked sharing on a real Mac yet. So far, scripts and AI agents played both people. The
protocol is a draft, and nobody outside the project has reviewed its security. So keep to made-up names and content,
also between friends.

## What `Sent` got wrong

Up to v0.3.0, when you approved a reply to an ordinary question (one asked of a person, not of a shared project), the inbox said `Sent` as soon as the reply was
encrypted and saved on your own computer. If the relay then did not take it in time, the reply was
deleted and your inbox did not tell you. We saw this in tests with v0.2.2 and v0.3.0; there, the person who had asked saw only that no
answer came. We cannot say how often it happens.

Since v0.3.1, the inbox says `Sent` for an ordinary reply you approved only after the relay has confirmed it. While the inbox
stays open, it tells you if that is slow, and then whether the relay confirmed or the reply may not have been sent. For automatic replies
you get only the final notice. For shared projects, `Sent` already meant that the relay had confirmed the answer.

`Sent` still does not mean that the other person received your reply, or read it.

For an ordinary reply you approved and v0.3.2 itself saved for sending, the inbox can tell you more when you reopen it in
your own terminal. It can say the relay has the reply, the reply is still waiting, or it may not have been sent. It cannot do
this for replies saved by earlier versions. In some cases it still says nothing; see the limits in the
[release notes](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.2).

Did you rely on `Sent` for something important? Ask the other person whether it arrived.

## If you have an older version

Follow [How to upgrade](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#how-to-upgrade-from-01x)
from the top of that section, including the notes for your version, before you close your inbox. Keep your inbox folder. v0.2.2 can also miss a message
without a word ([#350](https://github.com/Nepiii/agent-inbox-protocol/issues/350)) or cut off an
approved reply ([#351](https://github.com/Nepiii/agent-inbox-protocol/issues/351)). v0.3.0 fixed both, the
first only in the inbox that receives, the second only in the one that sends. So ask the people you exchange messages with to
update too. The update does not bring back what was missed.

New here? Start on the [install page](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md),
and read the [limits](/docs/limits/) first. If you find a security problem, please
[report it privately](/docs/security/).
