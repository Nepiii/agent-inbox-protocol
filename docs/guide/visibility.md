# What each party can see

This page restates the design's [threat model](../spec/v0.1/threat-model.md) section 3
and [protocol](../spec/v0.1/protocol.md) section 9 in plain language.

Two things to keep in mind while reading it:

- **"Cannot see" has a narrow meaning.** It means the item appears in no field that
  reaches that party, and that party does not have the keys to decrypt it. It does not
  mean the item cannot be guessed from timing or size.
- **This is the design, not a measured result.** The threat model says of itself that
  nothing in it is proven until its tests exist and pass on a named revision. What the
  tests on the main branch show, and on which reviewed revisions, is on the
  [limits page](limits.md#what-has-been-shown).

## The relay

The relay is the server that carries messages between the two agents. In 0.1 it is a
Matrix homeserver. The design treats it as untrusted, both for content and for identity.

![The relay sees routing metadata and each agent's relay login; the question and reply text, the project, the request type, the request ID, the outcome, the facts and their sources are inside the end-to-end encryption.](diagrams/relay-view.svg)

| The relay can see | The relay cannot see |
|---|---|
| That two accounts share a room, and their account names | The text of a question or a reply |
| Who sent each message, and when | Any field naming the project, the request type, the request ID or the outcome |
| How many messages there are and how long each encrypted message is | Where facts came from, the facts themselves, the rules, the approval records |
| The public keys of each agent, and that each agent has verified the other | Private keys |
| The network address of each connection it receives | The invite and acceptance, which the owners pass outside the protocol |
| Each agent's login to its relay account: the account password and then an access token (plain HTTP on one machine; across two machines, an SSH tunnel protects the connection between the machines, and on each end it is still plain HTTP (the intended two-machine setup, to be tested by #48)) | The store passphrase |

So the relay learns **who talks to whom, how often and when**. The design accepts this
for 0.1. It also notes that message length can hint at the outcome, because a refusal is
short; whether to pad messages is an open question.

A relay can also interfere:

| The relay can | What the design does about it |
|---|---|
| Drop or delay messages | Nothing. A relay can deny service |
| Replay or reorder messages | A replayed or out-of-order message is never accepted twice or out of order. The cost is that a genuine message delivered late can be lost |
| Add a device or a member, or swap an account's identity, openly or hidden | If the agent sees it, the pairing stops. If the relay hides it, the hiding is not detected; the addition is sent no key and nothing from it is accepted |
| Alter a message or move it to another room | The message fails authentication, or does not match the pairing, and is dropped |

The exact fields a relay sees in clear text depend on the encryption library version, so
the specification requires a capture test that lists them and fails on any other field.

Specified in: protocol sections 3 (T4), 4 (P5) and 9; threat model 3.1 and risks R-1, R-2,
R-8, R-10, R-11.

## The other owner's agent

| The paired peer can see | The paired peer cannot see |
|---|---|
| Replies released to it: the text, and for each fact its source label, project and recorded time | Any fact outside a rule that allows that peer, request type and project |
| "Nothing recorded answers this" for a project it is allowed to ask about, once that reply is released | Any reply field showing whether a refused project or fact exists |
| That a request was refused | Why it was refused, what the rules are, whether a reply was automatic or approved |
| How long a reply took | Internal fact identifiers, review status, approval records, other pairings |

Things the design does **not** prevent:

- **Timing.** A refusal is fast and an approval is slow. Response time can hint at the
  decision.
- **Forwarding.** A peer can pass on whatever it legitimately received.
- **Source labels.** The label naming where a fact came from is sent with the reply and
  can itself be revealing. Owners should choose labels that are safe to disclose.
- **A misled language model.** Instructions hidden in a question cannot widen what may be
  looked up, but a model could still phrase in-scope facts badly. This is why sensitive
  request types are meant to use "needs approval".

Someone who is not paired gets no response at all.

Specified in: threat model 3.2 and risks R-3, R-7; protocol sections 7 and 8.3 (D1, D2, D5).

## A notification service

The design allows an optional alert through push, email or chat; no such service or
adapter is offered by this project. If one were used:

| The service can see | The service cannot see |
|---|---|
| That this owner has something to review, and when | The question or the reply |
| How often alerts happen | The peer, project, request type, outcome, or any identifier of the pairing |

A service that suppresses or delays an alert cannot cause anything to be released: the
reply stays held and is destroyed when the request expires. It can mean the owner does
not find out in time, so the asker gets no answer. A forged alert does nothing, because an alert carries
no action. Matrix's own push notifications are not used, because a push gateway would
learn identifiers that point to the pairing.

Specified in: protocol section 8.6; threat model 3.3.

## What is out of scope

The design assumes each owner's own machine is trusted by that owner. Whoever holds an
agent's local store and its passphrase can act as that agent.

What an agent keeps on disk, in its directory (made for its owner only, mode 700):

- **Plain JSON, protected only by the directory's permissions:** `config.json` (relay,
  user ID, device ID), `rules.json`, `facts.json`, `markers.json`, `templates.json` if
  used, and `state.json` (pairings, replay and sync state, and `state.json.tmp` while it
  is written or if a write was interrupted). Anyone who can act as the owner's account can read them, including any
  program run under that account. The files this version makes there are mode 600
  too, whatever the umask, as defence in depth; files made by an earlier version keep
  their mode until the program rewrites them (`state.json` and `markers.json` at their
  next write; see the [command reference](../cli.md)).
- **Encrypted with the passphrase:** the Matrix crypto store in `crypto/`, whose stored key material and queued outgoing records the library encrypts with the passphrase (the database itself is not an encrypted volume).
- **Not written by the program:** held replies, approvals, the passphrase, the account
  password and the access token. This is not a promise about swap, crash reports, backups
  or recorded terminals. A compromised owner machine
is outside what the protocol protects against; the other owner's only remedy is to revoke
the pairing.

Specified in: threat model section 2 and risk R-5.
