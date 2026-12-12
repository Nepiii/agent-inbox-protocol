# Evaluation 009: does agent-inbox work with a standard Matrix server?

Status: done, 2026-12-10, one run against Synapse (#199). Result, for what was run: **one
sandboxed Synapse 1.166.0, with its open (`m.login.dummy`) registration enabled, carried
the whole flow over loopback HTTP: two inboxes registered with `init`, paired by code, and
one asked a question that the other's rule answered automatically, with its source
label.** That is one server, one version, one run, not a general claim about Synapse or
any other server, and not about a remote server over HTTPS. What stops the program on most
real servers is registration: `setup` and `init` only create accounts with that open step,
which Synapse turns off by default and public servers usually replace with email, a
captcha or a token. Opening public sign-up is not a workaround. The change to propose is
an inbox made from an account that already exists (a design note follows).

## What the program needs from a homeserver

Read from the source at `ece8a7e`. Version discovery is unversioned
(`/_matrix/client/versions`); the remaining calls use the client-server API v3
(`/_matrix/client/v3`), over the relay rules of [A relay over HTTPS](../cli.md#a-relay-over-https).

| Step | Calls | What a server must allow |
| --- | --- | --- |
| Is it a relay? | `GET /_matrix/client/versions` | an object whose `versions` is a non-empty list |
| Account | `GET register/available`, `POST register` | registration with `m.login.dummy` (with the server's `session`, if it gives one) |
| Login | `POST login` | `m.login.password` |
| Device and keys | `keys/upload`, `keys/query`, `keys/claim` | standard end-to-end key handling |
| An inbox from an existing account (Decision 009, PR 2; added after this run) | `GET devices`, `POST logout` | the account's own device list; logging out the one device the program made, when it does not make the inbox |
| Cross-signing | `keys/device_signing/upload`, `keys/signatures/upload` | user-interactive auth with `m.login.password` |
| Pairing room | `createRoom` (`private_chat`, `m.room.encryption` in its initial state, one invite), `rooms/{id}/join` | creating an encrypted private room and inviting one user |
| Messages | `rooms/{id}/send/m.room.encrypted/{txn}`, `sendToDevice/{type}/{txn}`, `sync` | encrypted room events, to-device messages, long-poll sync |

Nothing else is used: no media, no push, no admin API. The program uses only this
client-server flow, and both owners' accounts must be on the same server; whether a server
federates with others plays no part in it.

## Compatibility

| Server | Version | Tested | Result |
| --- | --- | --- | --- |
| Tuwunel (Conduit family) | 2.1.0, pinned | in CI, every pull request | works: the project's test relay |
| Synapse | 1.166.0 | this evaluation, one run, loopback HTTP | the flow above ran with open registration enabled; `init` is refused with registration off (Synapse's default) or by token |
| Other Conduit-family servers (Conduit, conduwuit, continuwuity) | | no | not claimed |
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

1. **In that run, the components exercised worked on Synapse 1.166.0:** registration with
   the open step, login, device keys, cross-signing, the encrypted pairing room, to-device
   messages, sync, and one automatic fact reply. Nothing is claimed for other versions,
   other settings or a remote server over HTTPS.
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

- **What that server's operator sees.** Questions and replies are end-to-end encrypted, so
  their content is not readable there. The account itself is not: the program sends the
  account's password to the server at registration and at each login, and the server
  authenticates the account. Beyond that the operator sees, for example, the two accounts,
  that they share a room, when messages pass and the ciphertext's length; that list is
  not complete. The [threat model](../spec/v0.1/threat-model.md) separates account
  authentication from the claims about content and metadata, and applies to any relay.
- **Registration rules are the operator's.** An invite-only or token server needs the
  program to support that, or the owner to bring an account made another way.
- **Both owners on the same server.** Without federation, two owners on different
  servers cannot pair.
- **Upgrades are the operator's.** The project tests Tuwunel 2.1.0 on every change; a
  standard server's later versions are not tested.

## Changes to propose (no code here)

1. **An inbox from an existing account (login only):** `init`, and `setup`, take an account
   that already exists on the server and log in, instead of registering. This is proposed
   for servers that give the owner an account and also support password login with its
   user-interactive auth and the other calls above. Design note to follow, for review
   before code.
2. **A clear refusal when the server does not allow open registration:** say so, and name
   the way forward (an existing account, once 1 exists), with an error code of its own
   (Decision 005's list; to agree with build-web).
3. **Registration by token** belongs with #198's invite-only relay design, not here.
