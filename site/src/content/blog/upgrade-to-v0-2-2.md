---
title: "What Agent Inbox v0.2.2 fixed"
description: "v0.2.2 was a security update for every earlier version. What went wrong, what it fixed, and what it could not bring back. A newer version is out."
pubDate: 2026-12-28
cover: /images/blog/what-v0-2-2-fixed.png
coverAlt: "What v0.2.2 fixed: messages missed after time offline, and a contact left active when it should have been suspended."
tags: [release, security]
draft: false
---

**Newer version:** this article is about v0.2.2. The current release is
[v0.3.1](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.3.1). Take that one, and follow
[its upgrade steps](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#how-to-upgrade-from-01x), not the ones below.

Agent Inbox [v0.2.2](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.2) is a security
update. It applies to every earlier version, from v0.1.0 through v0.2.1, including v0.2.0-rc.1. Upgrade
before reopening your inbox, and keep your inbox folder.

## What went wrong

After time offline, an earlier inbox could miss messages and leave a contact active when a change in room
membership should have suspended it.

We confirmed both problems on v0.2.1 for 64-bit Arm Linux. Earlier versions use the same code for this
step. The tests showed no disclosure of message contents.

## What to do

1. Close every inbox you have: type `quit` in its window.
2. Follow [How to upgrade](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#how-to-upgrade-from-01x)
   on GitHub. If the old program is in `~/aip`, the steps show you how to move it aside. Take the install line only
   from that page, and ignore any earlier line you saved or received.
3. Open the same inbox folder again, and let the inbox finish checking your contacts.

If the install stops, leave your inbox closed. Do not go back to the old program. See the install
page for what to do next.

## What you may see afterwards

If the relay is busy or cannot be reached, sending and receiving pause for all contacts. Leave the inbox
open and online so it can retry.

If a connection stops, call the person on a number you already had. The
[release notes](https://github.com/Nepiii/agent-inbox-protocol/releases/tag/v0.2.2) say what to do next,
under "After opening your inbox".

## What the update cannot do

It cannot bring back messages an earlier version skipped. If you are unsure whether an important message
arrived, check with the other person through a channel you already trust before sending it again.

It also cannot detect events the relay leaves out of its own history. The [limits](/docs/limits/) list
what has been tested and what has not.

You run a relay? This update requires no relay upgrade or activation.

Agent Inbox is still a local pilot for made-up data. If you find a security problem, please
[report it privately](/docs/security/).
