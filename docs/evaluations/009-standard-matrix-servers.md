# Evaluation 009: does agent-inbox work with a standard Matrix server?

Status: done, 2026-12-10, one run against Synapse (#199). Result: **yes, once the account
exists: with Synapse 1.166.0, two inboxes registered, paired by code, and one asked a
question that the other's rule answered automatically, with its source label.** The program
needs nothing from a homeserver beyond the standard client-server API. What stops it on
most real servers is registration: `setup` and `init` only create accounts with Matrix's
open registration step, which Synapse turns off by default and public servers usually
replace with email, a captcha or a token. The fix to propose is an inbox made from an
account that already exists (a design note follows).

## What the program needs from a homeserver

Read from the source at `ece8a7e`. Every call is a client-server API v3 call
(`/_matrix/client/v3`), over the relay rules of [A relay over HTTPS](../cli.md#a-relay-over-https).

| Step | Calls | What a server must allow |
| --- | --- | --- |
| Is it a relay? | `GET /_matrix/client/versions` | an object whose `versions` is a non-empty list |
| Account | `GET register/available`, `POST register` | registration with `m.login.dummy` (with the server's `session`, if it gives one) |
| Login | `POST login` | `m.login.password` |
| Device and keys | `keys/upload`, `keys/query`, `keys/claim` | standard end-to-end key handling |
| Cross-signing | `keys/device_signing/upload`, `keys/signatures/upload` | user-interactive auth with `m.login.password` |
| Pairing room | `createRoom` (`private_chat`, `m.room.encryption` in its initial state, one invite), `rooms/{id}/join` | creating an encrypted private room and inviting one user |
| Messages | `rooms/{id}/send/m.room.encrypted/{txn}`, `sendToDevice/{type}/{txn}`, `sync` | encrypted room events, to-device messages, long-poll sync |

Nothing else is used: no federation, no media, no push, no admin API. Both owners' accounts
must be on the same server: relays here do not federate.

## Compatibility

| Server | Version | Tested | Result |
| --- | --- | --- | --- |
| Tuwunel (Conduit family) | 2.1.0, pinned | in CI, every pull request | works: the project's test relay |
| Synapse | 1.166.0 | this evaluation, one run | works with open registration; `init` is refused with registration off (Synapse's default) or by token |
| Other Conduit-family servers (Conduit, conduwuit, continuwuity) | | no | not claimed; Tuwunel shares their code base, so likely, but untested |
| Dendrite | | no | not claimed |
| Public hosted servers | | no | not claimed; their registration usually needs email, a captcha or a token, which `init` cannot do |

No claim is made for a server or version that was not run.

## How Synapse was tested

The lead's conditions for #199: one pinned version, hash-checked, installed and run in the
same kind of sandbox as the test relay, synthetic accounts, removed afterwards, nothing
added to any lock or CI.

- **Version:** Synapse 1.166.0, the newest release at least two weeks old on the day (the
  newest, 1.167.0, was two days old).
- **Download:** its wheels and those of its dependencies, binary only (59 files), each
  checked against the sha256 that PyPI publishes for it. The checked hashes made a
  `--require-hashes` requirements file.
- **Install and run:** inside bubblewrap with every namespace unshared, as
  `scripts/relay-sandbox.sh` runs the test relay. The install was offline, from those files
  only. In that sandbox an outbound connection fails with "Network is unreachable".
  Synapse listened on the sandbox's own `127.0.0.1:8008`, with SQLite, no federation and
  no trusted key servers. Registration was opened in that throwaway configuration for the
  test.
- **The run:** the program, built at `de408dd` (main `ece8a7e` plus #202's message changes,
  so main's behaviour), and a driver ran in the same sandbox:
  1. `init` for two synthetic owners;
  2. `pair invite`, `pair accept --code`, `pair confirm --code`;
  3. on the answering side, a rule (`auto`, `fact.lookup`, one project, `requireReviewed`)
     and one checked fact, written as JSON;
  4. both inboxes' `run`; the answering side printed
     `1 rule(s), 1 fact(s) loaded, 0 fact record(s) rejected.`; the asking side asked
     `fact.lookup` about that project, and the fact came back as the answer, with its
     source label.
- **Afterwards:** the tool directory, its database and both inboxes were deleted.

The driver's own check of the pairing's state in the `peers` listing did not match, while
the question was answered end to end; the check's pattern was wrong, not the pairing.

## Findings

1. **Everything after registration works on Synapse.** Keys, cross-signing, the encrypted
   pairing room, to-device messages and sync behaved as on Tuwunel.
2. **Registration is the blocker.** With Synapse's default (`enable_registration: false`),
   `init` fails with `relay returned HTTP 403`; with `registration_requires_token: true`,
   with `relay returned HTTP 401`. A person who already has an account on that server
   cannot use it: the program has no way to make an inbox from an existing account.
3. **The refusal does not say what is wrong.** Both carry the error code `other`, and
   neither says that the server does not allow open registration.
4. **A note for operators.** Synapse behind a plain Unix-socket listener, without a proxy
   that sets `X-Forwarded-For`, fails registration with HTTP 500 (its registration reads
   the client's IP address). The run above used a TCP listener instead. This is about how
   a server is deployed, not about the program.

## Trade-offs of a standard server

- **Metadata goes to that server's operator.** Content is end-to-end encrypted, but the
  operator sees the two accounts, that they share a room, when messages pass and their
  sizes. On a server someone else runs, that is their information. The
  [threat model](../spec/v0.1/threat-model.md) applies to any relay.
- **Registration rules are the operator's.** An invite-only or token server needs the
  program to support that, or the owner to bring an account made another way.
- **Both owners on the same server.** Without federation, two owners on different
  servers cannot pair.
- **Upgrades are the operator's.** The project tests Tuwunel 2.1.0 on every change; a
  standard server's later versions are not tested.

## Changes to propose (no code here)

1. **An inbox from an existing account (login only):** `init`, and `setup`, take an account
   that already exists on the server and log in, instead of registering. This opens any
   server whose operator gives the owner an account. Design note to follow, for review
   before code.
2. **A clear refusal when the server does not allow open registration:** say so, and name
   the way forward (an existing account, once 1 exists), with an error code of its own
   (Decision 005's list; to agree with build-web).
3. **Registration by token** belongs with #198's invite-only relay design, not here.
