# Agent Inbox Protocol: trust model and data contract

Version: **0.1 (draft)**. Status: draft. Implemented for the local pilot on the main branch
(#17, #21, #23) and the `agent-inbox` command (#29), exercised only by its tests against a
local test relay; length padding
(Q5) is open and not implemented. Not released. Tracks issue #2.
Companion documents: [threat model](threat-model.md), [examples](examples/),
[agent requester interface](agent-requester.md) (local, milestone 2; not implemented),
[Recommendation 001: ACP and A2A review](../../recommendations/001-acp-a2a-review.md).

The key words MUST, MUST NOT, SHOULD, MAY are used as in RFC 2119. All names, keys and
content in the examples are synthetic.

## 1. Scope and summary

Two owners pair their agents. One agent sends a request; the other decides locally whether
to answer, and with what. The contract fixes five things:

1. **Transport.** Matrix end-to-end encryption (Olm and Megolm) carries every message. The
   relay is a Matrix homeserver. Of the messages it sees only ciphertext and the metadata in
   section 9; separately, each agent authenticates to its relay account, which the relay
   also sees (section 9). This spec defines no cryptography.
2. **Identity.** A peer is the account whose cross-signing identity the owner verified
   at pairing, speaking through the one device pinned with it. Nothing inside a message
   can assert identity.
3. **Order of checks.** For each request, peer, request type and project are checked
   against local rules **before** that request causes any private source to be consulted.
4. **Release.** A rule gives one of three decisions: `auto`, `needs-approval`, `refuse`.
   Approval binds to the exact reply.
5. **Provenance.** Every fact in a reply names its source and project.

Message bodies reuse the A2A `Message` and `Task` shapes
([A2A v1.0.0 §4.1](https://a2a-protocol.org/latest/specification/#41-core-objects)), as
recommended in Recommendation 001. A2A's HTTP transport is not used.

Out of scope for 0.1: more than two parties per pairing, more than one device per agent,
attachments, streaming, public discovery, and federation between unrelated relays.

## 2. Roles

| Role | Meaning |
|---|---|
| Owner | The person an agent acts for. Makes pairing and approval decisions. |
| Agent | The owner's local program. Holds keys, rules, facts and approval records on the owner's machine. |
| Peer | The other owner's agent, once paired. |
| Relay | The Matrix homeserver(s) that route events. Untrusted for content and for identity. |
| Alert surface | Any notification channel off the owner's machine (push, email, chat). Untrusted for content. |
| Agent harness | An AI agent on the owner's machine that asks questions through the owner's running agent, within the owner's grants ([agent requester interface](agent-requester.md)). Untrusted by the inbox. Not a party on the wire: its questions are the owner agent's requests. |

## 3. Transport profile

Matrix references are to
[Client-Server API v1.19](https://spec.matrix.org/v1.19/client-server-api/).

- T1. Messages are sent as room events in a room that has
  [`m.room.encryption`](https://spec.matrix.org/v1.19/client-server-api/#mroomencryption)
  set to [`m.megolm.v1.aes-sha2`](https://spec.matrix.org/v1.19/client-server-api/#mmegolmv1aes-sha2).
  Megolm session keys are shared over Olm, as the Matrix spec requires.
- T2. One room per pairing, with exactly two members. An agent MUST stop sending and
  alert its owner if the membership or the device list of the room changes. This holds for
  the whole history of the room, also for a member who has left again: when the relay leaves
  events out of a sync answer (`limited`), the agent MUST read the missing ones, and check
  them, before it admits anything of that answer, sends anything or saves its new position.
  Two outcomes end a reading that has no proof of being
  whole. *Held*: the relay can't be reached, is busy or is too slow. Nothing is decided; the
  position stays, nothing is sent or admitted for any pairing, and the agent asks again.
  *Suspended*: the relay refuses the history, what it gives is contradictory or can't be read,
  or it is more than the agent's bound. The agent suspends that one pairing durably before the
  position moves, and the others go on. An agent
  that has not followed a room since its creation reads its members from there once, before
  it uses the pairing. A member who was away and came back changes the membership too: the
  relay need not have shown what happened meanwhile. After both have joined, any leaving,
  removal or new invitation of either, the agent's own included, therefore suspends the
  pairing. This finds what the relay supplies, not what the relay hides.
- T3. An agent MUST encrypt only to the pinned device of the peer and MUST accept
  incoming events only under the session binding in section 4.1. The relay controls
  membership and device lists, so neither is trusted.
- T4. **Replayed room events.** The Matrix spec gives this duty to the client ("clients
  must guard against replay attacks by keeping track of the ratchet indices of Megolm
  sessions"), and the library may not do it. The agent keeps a **high-water mark**: for
  each local pairing and each Megolm session accepted for it under 4.1, the highest
  message index admitted so far.
  1. The mark is consulted only after the event passed B1 to B4 and its decrypted payload
     is this protocol's event for that pairing room. The index is read through the
     library from the ciphertext that just authenticated.
  2. An index that is not strictly higher than the mark is dropped. This includes a
     genuine message that arrives after a later one: the relay's ordering is not trusted,
     so a lower index is never admitted, seen before or not.
  3. Otherwise the agent advances the mark **durably** (written and synced to stable
     storage, replacing the old value atomically) and only then hands the envelope on.
     Compare and advance are one step; two deliveries of one index cannot both pass.
  4. Admission is therefore at most once. If the agent stops between the durable advance
     and the hand-over, that message is lost and is not admitted again. This includes a
     stop between two messages of one answer of the relay, and a message whose key came
     late (B6).
  5. A mark is kept for as long as its session key remains usable by the agent. Marks
     are stored with the pairing they belong to; they are never cleared while the
     pairing exists, also after it is revoked. The owner MAY **retire** a revoked
     pairing: in one durable write of the state, its record and its marks are deleted
     and its room ID is added to a permanent record of used rooms. That record is
     consulted wherever P9 consults the pairings, and nothing in it can become a pairing
     again: a retired room is never used again, so its old sessions can never be
     presented to a pairing (B4), and an event in it belongs to no pairing and is not
     admitted. Only a revoked pairing can be retired, and retiring cannot be undone. If
     the write fails, the agent halts (item 6). The state then opens either as it was
     (the pairing revoked, with its marks) or as retired (its room in the record of
     used rooms), never as a mix: the new state replaces the old in one step, and only
     a failure after that step (syncing its directory) leaves it applied. In both
     states the room stays refused.
  6. If the marks of a pairing are missing, unreadable or cannot be written, the agent
     accepts nothing for that pairing and halts it. A new pairing uses a new room (P9),
     so the old sessions are not accepted for it (B4). The store has one writer at a
     time: a second agent instance on the same store is refused. If the pairing state is
     gone while the key store survives, the agent does not start as if it were new. If
     a mark cannot be written, the agent stops admitting and sending altogether until
     it is restarted. A store restored from an older copy
     cannot be detected by the agent; that is a compromise of the owner's machine
     (threat model R-5).
  7. **The number of marks is bounded**: at most 10,000 for one pairing and 20,000 for
     the store, across all its pairings (5.1 L3). The bound is checked when an event
     whose session has no mark yet has passed item 1. If adding its mark would pass
     either bound, the agent suspends that pairing durably, before anything of the event
     is admitted, and keeps every mark it has. A suspended pairing admits and sends
     nothing, also after a restart; the owner recovers by revoking it, retiring it or
     other revoked pairings (item 5), and pairing again. An event of a session that
     already has a mark is checked against it (items 2 and 3) as before, also at the
     bound. If the suspension cannot be written, the agent halts (item 6). The bound
     governs adding marks: a store that already holds more still opens. At the store's
     bound, a new session of any pairing suspends that pairing, even if its own marks are
     few.

  T4 is transport admission. R6 in section 6 is separate: it is the request-level
  replay marker and applies to what T4 admitted.
- T5. An agent MUST NOT upload room keys to
  [server-side key backup](https://spec.matrix.org/v1.19/client-server-api/#server-side-key-backups),
  and MUST NOT answer key requests or share keys with any device other than the pinned one.
- T6. The implementation MUST use an existing, maintained Matrix end-to-end encryption
  library and MUST NOT implement Olm, Megolm or any primitive itself. The library is
  chosen in #4 (decision Q2).
- T7. The library MUST provide, in a way the agent can rely on: (a) verification of an
  account's cross-signing identity and of the device signatures under it; (b) for each
  decrypted event, its own verdict that the sending device is signed by a verified
  identity, together with which device that is and whether the session key was received
  directly or imported; and (c) control over which devices receive room keys, with the
  chosen recipients visible to the agent before anything is sent. If the chosen library
  cannot do all three, the implementation stops and the Product Lead is told. The agent
  compares identifiers and public-key fingerprints with the pin; it performs no
  signature or key check of its own.

## 4. Identity and pairing

An agent identity is one Matrix account with exactly one device and a
[cross-signing](https://spec.matrix.org/v1.19/client-server-api/#cross-signing) identity. When an agent is set up it creates that
identity once, signs its device with it, and publishes the public parts; the private keys
stay in the library's encrypted local store. The relay may require the account password
for that one upload; the agent uses it once and does not keep it. On every start the
agent establishes from the relay's answer, not from the presence of local keys, that the
identity is published and has signed its device. A first setup that was cut off is
finished with the same identity. The local store is the authority for the agent's own
identity: its public fingerprints are recorded when the identity is created, before
anything is uploaded. An identity is created only in a store that never had one, and only
if the relay holds none for the account. If the relay shows a different identity for the
agent's own account, that answer is not passed to the library (which would otherwise
discard the private keys that no longer match), nothing is uploaded, and the agent stops.
"Different" is judged on all three keys of the identity (master, self-signing and
user-signing): account, usage and a key map with exactly one key, compared with the
library's own equality against the identity the library holds locally. An answer in
which some of the three are missing, or that does not parse, is an error and never
counts as "no identity published". That conclusion is drawn only from a well-formed,
successful answer to the agent's own query: a JSON object, no failure reported, every key
section an object, nothing about other accounts, and the agent's own device in it.
Anything else is unknown rather than absent, and nothing is published.
If a store that had an identity has lost its keys, the agent stops and does not create
another. The same boundary applies to key queries the library starts on its own, and an
answer containing accounts that were not asked about is refused.

The **pin** of a peer is what the owner received out of band, four public values:

| Field | Meaning |
|---|---|
| `userId` | The peer's Matrix account. |
| `masterKey` | Ed25519 public key of the account's cross-signing master key. |
| `deviceId` | The one device that may speak for the account. |
| `deviceKey` | Ed25519 public key of that device. |

Pairing is the out-of-band verification the Matrix spec describes under
[device verification](https://spec.matrix.org/v1.19/client-server-api/#device-verification) and
[cross-signing](https://spec.matrix.org/v1.19/client-server-api/#cross-signing): the owners exchange public-key fingerprints over a
channel they already trust. No new mechanism is introduced, and what the owner does is
unchanged: pass one invite and one acceptance.

1. **Invite.** Alice's agent creates an [invite](examples/invite.json): `inviteId`, her
   pin and an expiry, `expiresAt`, a wire time (5.1 L1). Alice gives it to Bob out of
   band. An invite whose `expiresAt` is in any other form is not an invite.
2. **Acceptance.** Bob's agent binds Alice from the invite (4.1 B1), creates the pairing
   room, invites Alice's user ID, and produces an [acceptance](examples/acceptance.json):
   the same `inviteId`, Bob's pin, and the `roomId` of the room it created. Bob gives it
   to Alice out of band.
3. **Confirmation.** Alice's agent binds Bob from the acceptance (4.1 B1), joins the
   room named in the acceptance, and the pairing becomes active.

A pairing becomes active for an agent only when 4.1 B1 has succeeded for the peer. On
any failure pairing fails and the owner is told.

Rules:

- P1. An invite is single use and expires. It contains public values only. It is not a
  credential: knowing an invite does not pair anyone, because step 3 needs the acceptance
  that the owner supplies.
- P2. The out-of-band channel MUST protect integrity. It need not be confidential.
- P2a. **A channel that may not protect integrity** (an invite or acceptance sent as a
  file by email or chat) is made sufficient by a transaction code (Decision 002).
  - The code is SHA-256("aip-0.1 pairing code\0" ‖ kind ‖ "\0" ‖ the invite's or
    acceptance's bytes without trailing whitespace), its first 80 bits read big-endian,
    shown as 25 decimal digits. The kind is `invite` or `acceptance`.
  - The sender's agent prints the code of what it wrote. The receiver's agent computes it
    over the bytes it received, at most 16 KiB, and parses those same bytes as one
    object of the expected kind, strictly (5.1 L4).
  - The owners compare the two codes over a channel on which they recognise each other.
  - An agent acts on a received invite or acceptance only after its owner confirms that
    the codes match. Without an owner at a terminal, it acts only on one of two:
    - the expected code, compared exactly. It counts only when it came from the expected
      sender over a channel that authenticates that sender and protects integrity,
      independently of the channel that brought the file; a code that came with the file
      verifies nothing.
    - an assertion by the caller that the channel that brought the file itself
      authenticates the expected sender and protects integrity (P2). Nothing is compared,
      and the result says so.
  - Before that, nothing is stored, sent or signed, and an invite is not consumed. An
    output file is created, new, before anything changes state, so that a destination
    that cannot be written stops the command first.
- P3. Owners MAY replace the exchange of fingerprints with Matrix
  [SAS verification](https://spec.matrix.org/v1.19/client-server-api/#short-authentication-string-sas-verification)
  performed by the library; the result is the same pin, and 4.1 applies unchanged.
- P4. Each pairing has a local `pairingId`. Rules and approval records refer to it. It is
  never sent.
- P5. **Halt on observed change, fail closed on missing information.** When the agent
  observes a replaced identity (new master key), a changed device key, or any
  additional device on the peer's account, including one signed by the pinned identity,
  it halts the pairing: nothing more is sent to or accepted from that peer until the
  owners pair again. The same happens when expected identity or device information is
  missing or does not match. The agent tells its owner and never re-verifies by itself.
  A hostile relay can conceal a new device, a room member or an identity reset from the
  agent. The guarantee is therefore not that every change on the relay is detected, but
  that whatever is hidden gains nothing: no key is sent to it (B7) and nothing from it
  is accepted (B2 to B4).
- P6. Events that fail the session binding in 4.1, including any from an unpaired sender,
  are dropped without any reply.
- P7. Either owner can revoke a pairing locally. Revocation takes effect at once and
  needs no cooperation from the peer or the relay: from that moment nothing is accepted
  from or released to that peer, including replies already held or approved (8.5).
- P8. Losing the local store loses the device and identity keys. There is no key backup
  (T5); the agent gets a new identity and every pairing is made again.
- P9. **The pairing room is named out of band, and is new.** The inviter joins exactly
  the room named in the acceptance and no room the relay offers. Neither agent uses a
  room that belongs, or ever belonged, to one of its pairings, retired ones included
  (T4.5): the invitee refuses such a room when the relay returns it at creation, and the
  inviter refuses an acceptance that names one. Old Megolm sessions can therefore never be presented to a pairing whose
  replay marks are empty (T4).
- P10. **Before publishing anything about a peer**, the agent checks the whole
  candidate against the pin: identity, exactly one device, its ID and key, and the
  identity's signature on it. Only then does it sign the peer's identity (B1).
- P11. **The relay's answer must be complete.** When the agent re-checks a peer, the
  relay's key answer itself MUST contain the account's cross-signing keys and exactly the
  pinned device. A missing or partial answer is a failed check, never a reason to fall
  back on what the library remembers. The answer must also be valid in itself: the
  library's signature checks are applied to the device keys and to the identity's
  signature over them as the relay just sent them, and what the library holds afterwards
  must be exactly that answer. A library that keeps its earlier copy after rejecting an
  update does not thereby show that the current answer was acceptable, and equal key
  material is not proof of a valid signature: the self-signing key is compared as a whole
  signed object, signatures included, with the one the library verified.

### 4.1 Session binding

The trust decisions below are the library's (T7). They follow the Matrix rules for
[validation of incoming decrypted events](https://spec.matrix.org/v1.19/client-server-api/#validation-of-incoming-decrypted-events),
[verification of the sending user](https://spec.matrix.org/v1.19/client-server-api/#verification-of-the-sending-user-for-incoming-events)
(by cross-signing) and [Megolm](https://spec.matrix.org/v1.19/client-server-api/#mmegolmv1aes-sha2). The agent adds only
comparisons with the pin and fails closed on anything missing, changed or mismatched.

- B1. **Identity and device.** All of these MUST hold for the peer's account: the
  library holds a cross-signing identity for it whose master key equals the pinned
  `masterKey`; that identity is verified by this agent; the account has exactly one
  device; its ID and Ed25519 key equal the pinned `deviceId` and `deviceKey`; and the
  library reports the device as signed by that identity. The agent verifies the identity
  (signs it with its own user-signing key) only during pairing, and only after the master
  key matched the owner-supplied pin.
- B2. **Verdict.** An event is accepted only if the library's verdict for it is
  *verified*: the Megolm session is linked to a device that is cross-signed by a verified
  identity. A verdict that merely says the device is cross-signed is not enough, because
  it also holds for an identity nobody verified.
- B3. **Direct provenance.** The session's room key MUST have arrived directly over Olm
  from the pinned device. A key that was imported, forwarded, or restored from a backup
  is refused, whatever its verdict.
- B4. **Events.** In addition: the event's `sender` is the pinned user ID; the device
  the library names as sender is the pinned device and B1 holds at that moment; and the
  event's `room_id`, and the `room_id` inside the decrypted payload, are the pairing room.
- B5. The cleartext `sender_key` and `device_id` of a Megolm event MUST NOT be used to
  identify the sender or to look up a session.
- B6. An event that fails B1 to B5 is discarded before anything in sections 5 to 8 runs:
  no rule lookup, no reply. There is one exception, for an event of which nothing can be
  judged yet. The relay delivers a room key apart from the event it is for, and may give
  the event first. If the pairing is active, the event claims the pinned account as its
  sender, and the one thing that fails is that its room key is missing, the agent MAY
  keep it, encrypted, and judge it again later:
  - Until then it counts as not accepted: nothing is looked up, answered or decided
    because of it, no key is asked for, and the order is not taken from anything it says
    of itself. Every rule holds when it is judged again, as for an event that comes then.
    Any other failure is final, at the first try and at each later one.
  - It is written in the same write as the sync position that is past it, and leaves
    in the write that has its replay mark. Kept are the ciphertext and the few clear
    fields beside it that the library is given with it: the event's type, claimed sender,
    ID and time, and the algorithm, session ID, `sender_key` and `device_id` of its
    content. The clear fields are the relay's word. As on time (B5), `sender_key` and
    `device_id` decide nothing about who sent it, which session it is in or its order.
  - What is kept is tried again, in the order in which it came, at every answer of the
    relay and before anything newer is read, so that no newer event of its session raises
    the mark above it first (T4).
  - It is not tried once it has been kept for one hour, also if its key is there by
    then, and it goes with its pairing: at a revocation, a suspension or a changed
    binding. A restart does not begin the hour again. The agent deletes what is over the
    next time it starts, looks at an answer of the relay or takes a turn of its loop,
    also while the relay cannot be reached; an agent that is not running deletes nothing.
  - The hour ends the kept copy. It adds nothing to how long the message is valid: its
    own `expiresAt` is judged when it is read. If the relay gives the event again while
    its key is there, that is an event that comes then, judged as any other. If it gives
    it again without a key, the hour does not begin again as long as the agent remembers
    it: it remembers the last 16 of a pairing whose hour ended, not those that found no
    room. So a relay that repeats events can have one kept again after 16 others.
  - At most 16 events and 512 KiB are kept for one pairing, and 64 events and 2 MiB in
    the store; one more is given up at once. The bytes are those of the kept event as
    compact JSON; the record around each comes on top. These bounds and the hour are
    provisional ceilings, not a promise that a message is kept that long. Measured once
    on the project's Linux build machine, one answer of the relay takes the agent 22 ms
    with none kept, and up to 0.26 s with 64 and 2 MiB kept, 100 more arriving in it.
  - The owner is told that messages were given up, several as one, without whom they
    claim to be from. What is still to be told is stored with what gave it up; a stop
    in the moment between taking it up and showing it loses the notice.
- B7. **Recipients.** Before sending, the agent re-checks B1 against the relay's current
  answer and halts on any difference (P5). It asks the library to share the room key
  with verified devices only, and then inspects what the library actually prepared:
  - If a room key has to be shared, the recipients MUST be exactly the pinned device of
    the pinned account: not more, not fewer, not none. Anything else sends nothing and
    halts the pairing.
  - If the library prepares no key message, that is acceptable only when the message
    will be encrypted under a Megolm session whose key this agent has itself already
    sent to that same bound device. An empty recipient list is otherwise not evidence
    of anything: the agent sends nothing and halts. In particular, before the first
    key has been shared, "no eligible recipient" is a failure.

  This applies to both agents.

A second device is refused even when the pinned identity signed it. Cross-signing would
allow it; 0.1 does not (decision Q4), so that a stolen identity key cannot add a
listener unnoticed.

## 5. Message envelope

The decrypted Megolm payload is a Matrix event of type
`io.github.nepiii.agent_inbox.v0.message`. The name is **unstable**: a placeholder for the
pilot and not a compatibility commitment (decision Q1). Its `content` is:

| Field | Type | Meaning |
|---|---|---|
| `aip` | string | Contract version, `"0.1"`. |
| `kind` | string | `request`, `reply` or `received`. |
| `body` | object | For `request`: `{ "message": <A2A Message> }`. For `reply`: `{ "task": <A2A Task> }`. For `received`: `{ "inReplyTo": <messageId> }`. |

- E1. The sender of a message is the pairing whose session binding (4.1) the event passed.
  No field in the payload is read to determine the sender, and none exists for that purpose.
- E2. A receiver MUST fail closed: an unknown `aip` major or minor version, an unknown
  `kind`, a missing extension, or a body that does not validate is never processed
  further. Whether it gets a response, and which, is fixed by 8.2 step 2.
- E3. Nothing in this envelope may appear outside the ciphertext. In particular an agent
  MUST NOT set `m.relates_to` (Matrix requires it in
  [cleartext](https://spec.matrix.org/v1.19/client-server-api/#forming-relationships-between-events)),
  and correlates messages only by `inReplyTo` inside the payload.

### 5.1 Limits and wire times

A receiver checks these after it has decrypted and decoded the event, and before it builds
the question, matches it, keeps it or shows it, and before any rule or fact is
consulted; anything over them is malformed (8.2): a request gets the uniform refusal,
and a reply is dropped and never answered. Characters are Unicode scalar values.

| What | Limit |
|---|---|
| A request's `parts` | At most 16, each with `text`; at most 4000 characters of text in all. |
| An `answer` reply's artifact | Exactly one, with 1 to 16 text parts, at most 4000 characters of text in all, and exactly one provenance entry per part. |
| A provenance `source` | 1 to 128 characters. |
| A `project` | 1 to 128 bytes, in a request and in provenance. |

- L1. **Wire times.** Every time on the wire (a request's `createdAt` and
  `expiresAt`, provenance `recordedAt`, and an invite's `expiresAt`) is RFC 3339 in UTC,
  written `YYYY-MM-DDTHH:MM:SS`, optionally followed by a `.` and 1 to 9 digits, and then
  an uppercase `Z`. A time with an offset, a lowercase `t` or `z`, or another form is
  malformed. This is a format rule; the checks of what a time means (R3, D4, P1) still
  apply. Owners' own files keep their formats (section 7).
- L2. A sender stays within these limits: an owner's question over 4000 characters, or
  one about a project over 128 bytes, is not sent; a template that could render a longer
  question is rejected when templates are loaded; a reply is composed from the matching
  facts in order while its parts and text fit; and an owner's edit that would take a held
  answer past 4000 characters in all is refused, leaving it as it was.
- L3. **Replay state.** The agent keeps one replay mark (T4) for each Megolm session
  from which it has admitted a room event for a pairing (transport admission, T4.3), for
  as long as the pairing exists (T4.5). It keeps at most 10,000 marks for one pairing
  and 20,000 for the store; a new session past either bound suspends the pairing
  (T4.7), and retiring revoked pairings frees capacity (T4.5). These two bounds are
  provisional. They count marks only, not the size of the store, the encryption
  library's own store or the record of used rooms. The marks live in the state file,
  which is rewritten and synced at every state write (each admission, each sync
  position and each send), so their cost is paid on every write. Measured on the
  project's Linux build machine (one run of ten admissions each, through the agent and
  a local relay): with one mark the state file is 789 bytes and a sync that admits one
  event takes 51 ms (median); at 10,000 marks, 0.50 MB and 100 ms; at 20,000, 1.0 MB and
  152 ms, with 8 MB more resident memory after the store is reopened. Moving the marks
  out of the state file, so that the bounds can rise without that cost, is tracked in
  #145.
- L4. **No repeated keys.** JSON in which an object has the same key twice, at any depth,
  is malformed where the agent reads it from another party: a relay response, an invite
  or acceptance, an agent's MCP message, an endpoint call and a line of `run`'s machine
  channel (each refused as malformed input already is). JSON parsers disagree on which
  value a repeated key keeps, so no reading of it is safe. A sender MUST NOT repeat a key.
  A decrypted payload is the exception in 0.1: the pinned encryption library parses the
  plaintext before the agent sees it (matrix-sdk-crypto 0.20, `InboundGroupSession::decrypt`),
  keeping the last value of a repeated key and replacing invalid UTF-8, so the agent cannot
  refuse either there (threat model R-18; #137).

## 6. Request

A request is an A2A `Message` with `role` `ROLE_USER`, the extension
`urn:agent-inbox:v0:request` listed in `extensions`, and this object under the same key in
`metadata` ([example](examples/request.json)):

| Field | Required | Meaning |
|---|---|---|
| `type` | yes | Request type from the registry below. |
| `project` | yes | The project scope the requester is asking about. A claim, not an authority. |
| `createdAt` | yes | Wire time (5.1). |
| `expiresAt` | yes | Wire time (5.1) after which the request MUST NOT be processed. |

`messageId` is the request ID. `parts` carries the question as text, within the limits
of 5.1. `role` MUST be exactly `ROLE_USER`; a request with another role, or none, is
malformed (8.2) and gets the uniform refusal. The role is a format rule: it says nothing
about who sent the request (E1).

Request types in 0.1:

| Type | Meaning |
|---|---|
| `fact.lookup` | A question answered from the project's recorded facts. |
| `billing.question` | A question about amounts, invoices or payment for the project. |
| `activity.query` | A question about what the owner or their agent has been doing. |

- R1. An unknown type is refused. New types need a new contract version.
- R2. `contextId` is not used for scope. The scope inputs are `project` and `type`,
  and they select facts only through what the owner recorded on each fact (F3).
- R3. **Validity.** With the receiver's clock `now`, skew allowance `SKEW` = 5 minutes
  and `MAX_VALIDITY` = 7 days, a request is valid only if `createdAt` <= `now` + `SKEW`,
  `now` < `expiresAt`, and `expiresAt` - `createdAt` <= `MAX_VALIDITY`. `expiresAt` is the
  single cutoff: after it the request is not processed and no reply to it is released
  (8.5), and the requester stops accepting a reply at `expiresAt` + `SKEW`.
- R5. **Request ID.** `messageId` MUST be a string of 1 to 64 characters from
  `A-Z a-z 0-9 - _`. Anything else is not a usable ID.
- R6. **Replay marker.** Before step 3 of 8.2 the receiver claims the request with a
  durable marker (pairing, request ID, `expiresAt`). The claim is one atomic transaction
  that does these in order: look up the marker, and if it exists, drop the request as a
  repeat without processing or response; otherwise check the limit (R7), and if it is
  reached, refuse; otherwise insert the marker. Only the delivery whose insert succeeded
  continues, so concurrent deliveries of one ID cause one retrieval, and a repeat of a
  recorded request is always dropped, also when the limit is reached. A marker is
  removed only after `expiresAt` + `SKEW`.
- R7. **Bounded state.** A receiver holds at most `MAX_LIVE` markers per pairing
  (default 256). When the limit is reached, requests that are not repeats are refused; a
  live marker is never evicted to make room. R3 and R5 bound the size and lifetime of
  each marker.
- R8. **Restart and loss.** Markers survive restart. If the marker store of a pairing is
  lost or cannot be read, the receiver durably records a **recovery barrier** equal to
  the recovery time plus `SKEW`, before it accepts anything, and from then on refuses
  every request from that pairing whose `createdAt` is not later than the barrier. Any
  request admitted before the loss had `createdAt` at most `SKEW` ahead of the clock
  then (R3), so it lies behind the barrier. If the barrier cannot be recorded durably,
  or the clock cannot be trusted to be at or after its value before the loss, the
  pairing is suspended until the owners pair again.
- R9. **What the guarantee is.** For a given pairing, a request ID leads to at most one
  retrieval while its marker is live. `createdAt` and `expiresAt` are inside the
  authenticated payload, so a copy of a recorded request replayed after its marker is
  removed is the same expired request and is refused under R3. A request that was
  refused in step 2 was never recorded and caused no retrieval; if the same ID arrives
  again it is validated afresh and may be accepted if it is then valid and within the
  limit. A peer that reuses an old ID with new times after the marker is gone has sent
  a new request.
- R4. The question text is untrusted input. It MUST NOT influence the rule decision or
  the retrieval scope, which depend only on the pinned sender, `type` and `project`.

## 7. Facts and provenance

A fact is the unit the recipient stores and retrieves ([example](examples/fact.json)).
This is the local contract for #5; only the parts marked "sent" leave the machine.

| Field | Required | Sent | Meaning |
|---|---|---|---|
| `id` | yes | no | Local identifier. |
| `project` | yes | yes, in provenance | Exactly one project scope. |
| `answers` | yes | no | The request types (section 6) this fact may be used to answer. A non-empty list of registered types. |
| `statement` | yes | only as reply text | The fact. At most 4000 characters (5.1). |
| `provenance.source` | yes | yes | Owner-chosen reference to the record the fact came from. A reference, never content; choose labels that are safe to disclose. At most 128 characters. |
| `provenance.recordedAt` | yes | yes | RFC 3339 time the source recorded it, with any offset in the fact file. Sent as a wire time in UTC (5.1). |
| `synonyms` | no | no | Other wordings a question may use for this fact. |
| `reviewed` | no | no | `true` when the owner has checked the fact. |

- F1. A fact without a project or without provenance MUST NOT be used in a reply.
- F2. `reviewed` and `synonyms` may change which decision applies or which in-scope fact
  matches. They never widen the scope.
- F3. **The request type is a boundary the owner sets.** The requester chooses the
  `type` of a request, so the type alone protects nothing. What protects a fact is its
  `answers` list: a fact is in scope for a request only if its `project` equals the
  request's `project` **and** its `answers` contains the request's `type`. A billing
  fact that lists only `billing.question` cannot be obtained by asking a `fact.lookup`.
  The fact source enforces this itself: it is asked for one project and one type and
  reads only matching facts. Reading more and filtering afterwards does not satisfy F3.
- F4. `answers` is validated when facts are loaded, not when a question arrives. A fact
  whose `answers` is missing, empty, not a list, contains anything that is not a
  registered type, or mixes registered and unregistered entries, is rejected as a whole
  at load: it answers nothing, and no part of it is salvaged. The loader reports the
  rejected fact to the owner; other, valid facts are unaffected.
- F5. **Listing a fact under several types lets the peer choose.** A peer may send any
  request type it has a rule for. A fact listed under several types can therefore be
  reached through whichever of those types has the most permissive path for that peer,
  subject to the effective decision (8.1) and the release gate (8.5). Example, with no
  `requireReviewed` on either rule: a fact lists `fact.lookup` and `billing.question`,
  and the owner's rules make the first `auto` and the second `needs-approval`; the peer
  gets the fact automatically by asking a `fact.lookup`. List a fact under a type only
  if that type's release rule is acceptable for that fact.

## 8. Decision, reply and release

### 8.1 Rules

A rule is the tuple (`peer`, `requestType`, `project`) with a `decision`
([example](examples/rules.json)). Matching is exact; there are no wildcards in 0.1. No
matching rule means `refuse`. A rule MAY add `requireReviewed: true`. The **effective decision** is the
rule's decision, except that `auto` with `requireReviewed` becomes `needs-approval` when
any fact used in the reply is not `reviewed`, or when that cannot be established.

### 8.2 Order of processing

The receiver MUST perform these steps in this order and stop at the first failure.

| Step | Action | Touches private sources |
|---|---|---|
| 1 | Decrypt and apply the session binding (4.1). Failure: drop, no response. | no |
| 2 | Validate, in this order: `kind`; a usable request ID (R5); `aip` version and extension; every required metadata field and its format; validity (R3, R8). Then claim the request in one transaction (R6): repeat, drop; limit reached (R7), refuse; otherwise record the marker. | no |
| 3 | Look up the rule for (pairing, `type`, `project`) in the rule table. `refuse` or no rule: send the refusal. | no |
| 4 | Retrieve, restricted to facts whose `project` equals the request's `project` and whose `answers` contains the request's `type` (F3). No other fact is read. | yes, that project and type only |
| 5 | Compose the reply. Every statement used carries provenance in the same project (F1). | no |
| 6 | Release through the gate in 8.5: `auto` goes straight to the gate, `needs-approval` is held for the owner first (8.4). | no |

"Touches private sources" means what the request causes to be looked up. Loading the owner's
fact file when the agent starts (F4) is independent of any request. A request refused
before retrieval (no matching rule, or a `refuse` rule) causes no fact lookup; a request
whose rule allowed retrieval can still end in the uniform refusal at the release gate (8.5),
for example after the owner declines.

Steps 1 to 3 consult only the pairing list, the replay markers and the rule table. They
MUST NOT read, count or test the existence of any fact **or any project**, in any store:
a project that does not exist and a project with no rule for this peer take the same
path through the same code.

Responses to a failure in step 2:

| Condition | Response |
|---|---|
| `kind` is unknown, or is `reply` or `received` and invalid | None. A reply is never answered. |
| No usable request ID | None. There is nothing trustworthy to correlate a response with. |
| Repeat of a recorded request ID (R6) | None. |
| Usable ID, but `aip` version or extension not supported | `unsupported`, once. |
| Usable ID and supported version, but a required field is missing or malformed, the request is not valid (R3, R8), or the limit is reached (R7) | The uniform refusal, once. |

A receiver sends at most one final response per recorded request ID. A request refused
in step 2 leaves no marker, so a later delivery of it is a fresh request (R9). The
requester has by then closed that request ID on the refusal and ignores any further
reply to it (D4).

### 8.3 Reply

A reply is an A2A `Task` ([example](examples/reply.json),
[refusal](examples/refusal.json)). `metadata["urn:agent-inbox:v0:reply"]` holds `inReplyTo`
(the request ID) and `outcome`:

| `outcome` | `status.state` | Content |
|---|---|---|
| `answer` | `TASK_STATE_COMPLETED` | One artifact with an `artifactId`, text parts, and `provenance` (list of `source`, `project`, `recordedAt`, one entry per part) in the artifact's extension metadata, within the limits of 5.1. An `answer` that is not is dropped, never answered and never accepted. |
| `no-facts` | `TASK_STATE_COMPLETED` | No artifact. The project is in scope for this peer and holds nothing that answers. |
| `refused` | `TASK_STATE_REJECTED` | No artifact, no reason, no other field. |
| `unsupported` | `TASK_STATE_REJECTED` | Version, kind or extension not supported (E2). |

- D1. **Uniform refusal.** Every policy refusal is byte-for-byte the same apart from
  `id` and `inReplyTo`: an unknown project, a project that exists but is not allowed, a
  type that is not allowed, an invalid or expired request, a held reply that was
  refused at the gate (8.5), and an owner who declined all look alike. No field of a
  refusal lets a peer learn whether a project or a fact exists. A held reply that
  expires, or whose pairing is revoked, gets no response at all (G1, G2). Timing and
  length are not covered by this rule (threat model R-2, R-3).
- D2. `no-facts` is itself a disclosure. It is produced only after step 3 passed, and it
  is released under the same decision as an answer: under `needs-approval` the owner
  approves it first.
- D3. The receiver MAY send `received` after step 2, and if it does, it MUST do so for
  every request that passes step 2, whatever the decision. No other interim status is
  sent. The time a reply takes is a residual signal (threat model, R-3).
- D4. The requester accepts at most one reply per outstanding request ID, and only from
  the pinned peer it sent the request to. The first accepted reply closes the request ID.
- D5. The reply does not say whether it was released automatically or approved. That is
  the recipient's local policy and is not disclosed. (This narrows the sketch in
  Recommendation 001, which showed an approval label on the wire.)

### 8.4 Approval

- A1. The owner is shown the complete reply that will be sent: text and provenance.
  The owner is also shown the question it answers, so that the decision is informed:
  - The question is the request's text parts exactly as admitted. It is shown only on
    the owner's explicit request to see the reply, as untrusted data from the peer:
    labelled as such, set apart from the reply and the agent's own labels, each part
    on its own line in double quotes. Inside the quotes a backslash is written `\\`, a
    quote `\"`, and every control character (Cc), format character (Cf), line or
    paragraph separator (Zl, Zp), space separator other than U+0020 (Zs) and
    default-ignorable code point (Unicode 15.0) is written as `\u{…}`. So every part,
    the empty part included, has its own form and can be read back exactly.
    Characters that merely look alike are not told apart. Showing the question changes
    nothing in the rule decision or the scope (R4).
  - The question is kept only in memory, with the held item, and only within bounds:
    at most 16 parts and 4000 characters as written above, checked as it is read. A
    question over either bound is not kept at all, only the fact that it was too long.
    At most 64 held items keep their question at a time, whatever its size (an empty
    question counts as one); so at most 64 questions, 1024 parts and 256,000 characters
    as written are kept. Past that, a newly held item keeps only the fact that its
    question was not kept. A question is discarded with its item (sent, declined,
    expired, revoked or at stop), which gives its place back. It is never written to the store, an
    approval record, an alert, a listing, an error or a log, and nothing new is sent.
    Once shown, it is on the owner's terminal; the terminal's scrollback and any
    recording of the session are outside the program.
  - A reply whose question was not kept cannot be approved; the owner can still decline
    it. A display that was not written completely does not count as shown.
- A2. On approval the agent writes a local approval record
  ([example](examples/approval-record.json)) with the request ID, `pairingId`, type,
  project, decision and `replySha256`: SHA-256 over the reply `task` object serialised
  with JCS ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)).
- A3. Any edit to the reply produces a new snapshot and needs a new approval; an
  approval record that does not match is void, and the item stays held (G7).
- A5. The owner may decline. The held reply is destroyed and the uniform refusal is sent
  through the gate.
- A4. The record never leaves the machine. Approval is evidence only to the owner's own
  agent; a peer cannot verify it and nothing on the wire claims it.

### 8.5 Release gate

A composed reply (outcome `answer` or `no-facts`) is kept as a local **release item**:
one immutable serialised copy of the reply `task` (the **snapshot**), plus the request,
the `pairingId` and the IDs of the facts used. The ID list is written with the snapshot,
in the same step, and names every fact the snapshot uses; for an `answer` it is never
empty. Only the snapshot is ever sent. The gate
never retrieves fact content: it checks the recorded fact IDs against their current
scope metadata, and a snapshot whose facts no longer qualify is refused, not recomposed.

Every release item, automatic or approved, passes the gate. The gate evaluates current
state, in this order, and yields exactly one result:

| # | Condition at the gate | Result |
|---|---|---|
| G1 | Pairing revoked, or the session binding (4.1) no longer holds | **Discard.** Item destroyed. Nothing is sent, not even a refusal. |
| G2 | `now` >= the request's `expiresAt` (R3) | **Discard.** Nothing is sent. |
| G3 | The snapshot's `inReplyTo` is not the request ID, or a provenance entry is outside the request's project (F1) | **Refuse.** Item destroyed, uniform refusal sent. |
| G3a | **Fact list.** For an `answer`: the release item has no list of fact IDs, the list is empty, it cannot be read or trusted, it was not produced together with this exact snapshot, or it does not cover every fact used in it. For a `no-facts` snapshot the list is empty and that is correct. **Eligibility.** For any listed fact ID: the fact no longer exists or was replaced, its scope metadata cannot be read or trusted, its `project` is no longer the request's project, or its `answers` no longer contains the request's `type` (F3) | **Refuse.** A matching approval does not override this, and it is decided before G6 to G8: a missing or empty list never leads to hold or approval. |
| G4 | The current effective decision (8.1) for (pairing, `type`, `project`) is `refuse`, or there is no rule | **Refuse.** |
| G5 | The owner declined this item (A5) | **Refuse.** |
| G6 | Effective decision is `needs-approval` and no approval record exists for this request ID | **Hold.** Item kept for the owner. Nothing is sent. |
| G7 | Effective decision is `needs-approval` and a record exists, but its decision is not `approved`, or its request ID, `pairingId`, type, project or `replySha256` does not match the request and the snapshot | **Hold.** The record is void; the owner must approve the current snapshot. Nothing is sent. |
| G8 | Effective decision is `auto`, or `needs-approval` with a matching `approved` record | **Send** the snapshot. |

- G9. **Effective decision is recomputed at the gate** from the current rule and the
  current `reviewed` state of the facts listed in the release item. An item composed
  under `auto` is therefore held (G6) if the rule has since become `needs-approval`, or
  if `requireReviewed` applies and a listed fact is no longer `reviewed`. G9 is reached
  only after G3a passed, so the fact list is complete and every listed fact still
  exists and is in scope; a missing list or a vanished fact is a refusal under G3a, not
  a reason to hold. This reads only the `reviewed` flag of facts already in scope for
  this request.
- G10. **Commit point.** The gate and the hand-over of the snapshot to the library for
  encryption form one critical section per pairing, mutually exclusive with revocation,
  rule changes, approval and decline for that pairing, and with every change to a fact
  that G3a or G9 reads: edits to its scope metadata (`project`, `answers`, `reviewed`),
  and its deletion or replacement. A revocation, rule change or fact change that
  completed before the critical section began is seen by it; one that has not begun
  waits until the snapshot is handed over or refused. A reply is *released* when
  the library has taken the snapshot inside that section. There is no queue of gated
  plaintext replies: anything waiting to be sent is either a release item that has not
  yet passed the gate, or ciphertext.
- G10a. **After the hand-over.** From the moment the library has taken the snapshot the
  agent retains no plaintext of that reply and no approval record for it, whatever
  happens next: the ciphertext may be stored and delivered later, or it may turn out
  that it could not be stored. In neither case is the reply encrypted or released a
  second time. If the ciphertext could not be stored, or the hand-over was abandoned
  after the library had taken the snapshot, the owner is told that the outcome is
  uncertain, never that nothing was handed over. For a uniform refusal or an
  `unsupported` answer the owner is told so without which one it was. Uncertain also
  covers ciphertext that was stored although the hand-over was abandoned: that same
  ciphertext may still be sent to the relay, also more than once, subject to expiry and
  revocation. That the relay accepts it does not mean that it was received. "Retains" is
  about what the agent keeps and could use again: the item on the desk, its record,
  anything a retry would read. It does not describe the library's own working memory
  during the encryption.
  Before the library has taken the snapshot, there are two cases. A transient failure
  (the relay cannot be reached) or an abandoned attempt leaves the item and its
  approval record as they were, to be put through the gate again. If the attempt finds
  that `expiresAt` has passed or that the pairing or its session binding no longer
  holds, the item is destroyed under G1 or G2 and nothing is sent. Delivery of the
  ciphertext to the relay is not part of the critical section and MUST NOT be waited
  for inside it.
- G10b. **Undelivered ciphertext.** Encrypted events that the relay has not yet accepted
  are kept at rest only in the agent's encrypted local store (section 4): no other
  file holds the queue or any part of it. An entry holds the
  encrypted event for the paired device and what is needed to route it (pairing, room,
  transaction ID, deadline); it never holds plaintext, keys or fact text. An entry is
  deleted when the relay confirms delivery, when its deadline is reached, and when its
  pairing is revoked or halted (G12a says when a hand-over that is already taken may delay
  that deletion). The deadline of a reply or refusal is the `expiresAt`
  of the request it answers. The deadline of the agent's own request is that request's
  `expiresAt`; a request is not encrypted at or after it. An event with no usable
  request deadline (`received`, `unsupported`) has a deadline 5 minutes after it was
  encrypted. An entry is deleted from the store before the agent forgets it, and
  writes of the queue reach the store in the order of the changes they record, also
  when the step that asked for one is abandoned; so an interrupted deletion is made
  again and a deleted entry cannot reappear after a restart. A running agent need not
  wait for the store to confirm a deletion at a deadline before it goes on. Once a store
  failure is known, the running agent starts no further deliveries or retries; one already
  under way may still reach the relay, and at a restart what the store still holds counts
  again, subject to its deadline and pairing. Once an entry is due, or
  its pairing is revoked or halted, the agent begins no delivery of it and retries
  none; the same holds after its deletion. This is a statement about what the agent
  does, not about the network: a delivery that was already under way may have reached
  the relay, and what the relay accepted cannot be recalled. The number of entries is bounded
  (64 in the reference implementation); at the bound nothing further is handed over,
  and replies stay held under G6 to G8. An entry that cannot be delivered MUST NOT stop
  the agent from receiving.
- G10c. **The end of a released reply.** (Coming in 0.3.2, not in 0.3.1.)
  So that the owner can be told after a restart what
  became of a released reply, its entry MAY also hold: the minute of the owner's approval and the
  place of that approval among those of the same minute, or, if it was released without an
  approval, that fact, the minute of the release and the placeholder 1. When such an entry is
  deleted before the owner was told its end, the same write MAY leave a record of that end in the
  same encrypted store: the pairing, those three values, the reason (confirmed, deadline, pairing
  ended, not known) and the time of the end. The record holds no ciphertext, room, transaction ID,
  request ID, name or text, is never an entry (no delivery, retry, deadline or bound of G10b
  applies to it), and says only what the agent knows: without a confirmation it is not evidence
  that the relay lacks the event. A complete write of the line to the owner's own terminal starts
  its deletion; it does not prove that the owner read it. A crash, a failed write or a deletion not
  confirmed when the program ends (the reference implementation waits up to 1 second) can repeat
  the notice. The number of records is bounded: the reference implementation keeps the 64 newest
  by the time of the end. Deletion of a record begins 30 days after the end: the reference
  implementation looks once a minute while the store is open, and at the next opening if it is
  closed then; the disk and the machine's scheduling (a computer that sleeps) can delay it. The record is told to the owner only, never to a requester or on a machine channel.
- G11. The bytes encrypted are the snapshot that was checked, for the pairing G1
  checked. The reply is not re-serialised, re-composed or re-read from an editable
  store between the check and the hand-over.
- G12. A held item is re-evaluated whenever the owner approves or declines, when a rule,
  a fact it uses or the pairing changes, and at `expiresAt`. A uniform refusal sent by
  the gate is itself subject to G1 and G2. What "at `expiresAt`" means depends on
  whether the owner's agent is running:
  - G12a. **Running.** The agent keeps a timer for the earliest deadline among held
    items and undelivered ciphertext (G10b). When a held item's `expiresAt` is reached,
    or its pairing is revoked or halted, the item and its approval record are destroyed
    at that moment, with no action by the owner and whether or not the relay can be
    reached. Undelivered ciphertext is deleted from the store by the same timer at its
    deadline, also while the agent is waiting for the relay in any other step. The
    timer follows what is held and stored as it changes: an item or entry that appears
    in the middle of a step is still destroyed at its own deadline. A halt or
    revocation takes effect when it is found, before any further request to the
    relay: from that moment nothing held or stored for the pairing is sent, and both
    are destroyed without waiting for the step in which it was found to finish.
    Expiry takes effect at the deadline. If the library has already taken a snapshot
    (G10a), only the remaining local work of that one hand-over may delay cleanup. This
    holds for the deadline of a held item, of undelivered ciphertext, of an open question
    of the owner or of a requester, and for the end of a requester's grant and of a
    share. Cleanup starts as soon as the hand-over finishes. The reference implementation
    abandons unfinished work at the first opportunity at or after the earliest
    outstanding deadline plus 10 seconds and reports uncertainty under G10a. This bounds
    the allowed wait, not disk or scheduling time. Before another take, delivery or
    retry, everything due is processed. This extends no permission, validity or send
    time. A halt and a revocation still apply immediately when known.
    Receiving does not wait for a delivery or a hand-over to finish. This is the way an agent is meant to be run; deletion at the deadline
    depends on it.
  - G12b. **Not running.** In 0.1 held items and approval records exist only in the
    memory of the running agent. Nothing held is written to disk. Stopping the agent,
    or its failure, destroys every held item and every approval; the requester gets no
    answer and has to ask again with a new request, and after a restart the owner has
    no record of what was held. There is nothing held to restore or to delete at
    start. This states a limit; it does not permit running without the timer. The
    only things that outlast the process are undelivered ciphertext (G10b) and the
    records of ends not told yet (G10c, coming in 0.3.2, not in 0.3.1): an agent
    that starts MUST delete every entry that is due or whose pairing is no longer
    active before it asks the relay anything, so that this happens with the relay
    unreachable. If the agent stops between a hand-over and its report to the owner,
    the owner learns no more of that reply than G10b and G10c hold; the agent MUST NOT infer it
    and MUST NOT compose the reply again from a repeated request (R6, R9).

Once a reply is released it cannot be recalled; revocation stops everything after the
commit point of the last release.

### 8.6 Alerts

When a reply is held, the agent MAY notify the owner through an alert surface. The alert
MUST be [generic](examples/alert.json): no reply or question text, no peer, no project, no
request type, no identifier that the surface could link to a pairing. The agent MUST NOT
register a Matrix pusher; a
[push gateway](https://spec.matrix.org/v1.19/push-gateway-api/) receives at least the room
and event IDs, which identify the pairing. No alert is sent for refusals.

## 9. Relay metadata

What the relay necessarily sees for each message ([example](examples/relay-view.json)):

| Visible to the relay | Why |
|---|---|
| Sender user ID, room ID, event ID, server timestamp | Matrix routing. |
| Event type `m.room.encrypted`, algorithm, Megolm session ID. Also the sender's device ID and Curve25519 key if the library sends the deprecated `device_id` and `sender_key` fields (Matrix: SHOULD still be sent) | Required by [`m.room.encrypted`](https://spec.matrix.org/v1.19/client-server-api/#mroomencrypted). |
| Ciphertext length; time and frequency of messages | Unavoidable without padding or cover traffic. |
| Room membership and state; device public keys; account data the agent uploads | Stored by the homeserver in cleartext. |
| The network address of each connection it receives | Network layer. In the pilot the relay is local, so this is the local machine or the end of an SSH tunnel. |
| The agent's relay-account authentication: the account password at registration and at each login, then an access token on every request | Matrix account authentication, separate from end-to-end encryption. In the pilot it travels as plain HTTP on the local machine; across two machines, an SSH tunnel protects the connection between the machines, and on each end it is still plain HTTP (the intended two-machine setup, to be tested by #48). The store passphrase and the agent's private keys are never sent. |

In addition, once per agent and once per pairing, not per message:

| Visible to the relay at setup and pairing | Why |
|---|---|
| Each account's public cross-signing keys and the signature on its device (agent setup) | Cross-signing, as used by this Matrix binding. Another transport binding would not have this. |
| Each agent's signature over its peer's master key (pairing) | The library publishes the verification. It tells the relay that A verified B. The relay already sees that A and B share a room; this adds that the relationship was confirmed by the owners. For the pilot the relay is local and run by the pilot itself (Q3); this must be reconsidered before any hosted relay. |

The exact cleartext fields depend on the library chosen in #4. The relay capture test in
#4 lists the fields the pinned library version emits and fails on any field outside
that list. It also captures the cross-signing and verification-signature uploads, so
that this table is checked against what was actually sent.

To keep this minimal an agent MUST:

- M1. Set no room name, topic, avatar or alias, and no display name or avatar that names
  an owner, a peer or a project.
- M2. Send no cleartext event other than the membership and encryption state Matrix
  needs: no typing notifications, read receipts, reactions or relations.
- M3. Put project names, request types, request IDs and all content only inside the
  ciphertext.

## 10. Versioning

`aip` is `major.minor`. A minor version may only add optional fields. Anything that
changes a decision, a required field, the order in 8.2 or the transport profile is a
major version. Extension URNs carry the major version (`v0`). Receivers fail closed on
any version they do not implement (E2); there is no downgrade negotiation.

## 11. Relation to Recommendation 001

| Recommendation | Where it lands |
|---|---|
| 1. A2A data model inside an encrypted envelope | Sections 3, 5, 6, 8.3. |
| 2. Do not build on ACP | Nothing from ACP is required. |
| 3. Mandatory recipient-enforced rules | Section 8. |
| 4. Fail closed; metadata carries no authority | 4.1, E1, E2, R4, A4, D5. `from` and the approval label from the 001 sketch are removed. |
| Gaps 1 to 7 | 1: section 3. 2: 8.1, 8.2. 3: section 7. 4: 8.4, 8.5. 5: Matrix store and forward. 6: T4, R3, R6 to R8. 7: section 4. |

A2A Agent Cards and card signing are not used in 0.1: identity is the pinned key, and
the invite carries what a card would.

## 12. Decisions and open questions

| # | Question | Status |
|---|---|---|
| Q1 | Event type namespace | Decided (Product Lead, PR #10): keep `io.github.nepiii.agent_inbox.v0` for the pilot, unstable. A permanent name is chosen with the owner before any release. |
| Q2 | Encryption library | `matrix-sdk-crypto` and `matrix-sdk-sqlite`, conditionally, per [decision 001](../../decisions/001-transport.md). `matrix-sdk-crypto` is now pinned at `=0.20.1` and `matrix-sdk-sqlite` at `=0.20.0`; why each pin moved is recorded in [decision 001, section 5a](../../decisions/001-transport.md#5a-the-pin-moved-to-0200-2026-11-29). #4 (merged as #17) demonstrates T7 and the store on 0.20.0 (decision 001, section 5a). |
| Q3 | Who runs the relay for the pilot | Decided (Product Lead, PR #10): a local homeserver run by the pilot with synthetic accounts. A hosted relay is a new metadata recipient and an owner decision. |
| Q4 | Multi-device and cross-signing | Decided (Product Lead, on review-security's independent recommendation, 2026-11-28): cross-signing is used from 0.1, because the pinned library gives its per-event verdict only for cross-signed identities ([decision 001](../../decisions/001-transport.md), section 5). One device per agent stays; multi-device is a later version. |
| Q5 | Length padding of payloads | Open; needs an established scheme, not a new one. |
| Q6 | How an AI agent asks through the inbox | Decided (Product Lead, 2026-11-29, on review-security's constraints): requester-only first, through owner templates under in-process grants of at most 24 hours, over a credentialless local bridge to the one owner process; the purpose label stays local; the agent receives only its own answers, as untrusted text. A separate Unix account for the harness is required before anything but synthetic data ([agent requester interface](agent-requester.md)). |
