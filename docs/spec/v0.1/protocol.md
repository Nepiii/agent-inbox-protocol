# Agent Inbox Protocol: trust model and data contract

Version: **0.1 (draft)**. Status: for review; not implemented. Tracks issue #2.
Companion documents: [threat model](threat-model.md), [examples](examples/),
[Recommendation 001: ACP and A2A review](../../recommendations/001-acp-a2a-review.md).

The key words MUST, MUST NOT, SHOULD, MAY are used as in RFC 2119. All names, keys and
content in the examples are synthetic.

## 1. Scope and summary

Two owners pair their agents. One agent sends a request; the other decides locally whether
to answer, and with what. The contract fixes five things:

1. **Transport.** Matrix end-to-end encryption (Olm and Megolm) carries every message. The
   relay is a Matrix homeserver and sees only ciphertext and the metadata in section 9.
   This spec defines no cryptography.
2. **Identity.** A peer is the Matrix device whose key the owner verified at pairing.
   Nothing inside a message can assert identity.
3. **Order of checks.** Peer, request type and project are checked against local rules
   **before** any private source is touched.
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

## 3. Transport profile

Matrix references are to
[Client-Server API v1.19](https://spec.matrix.org/v1.19/client-server-api/).

- T1. Messages are sent as room events in a room that has
  [`m.room.encryption`](https://spec.matrix.org/v1.19/client-server-api/#mroomencryption)
  set to [`m.megolm.v1.aes-sha2`](https://spec.matrix.org/v1.19/client-server-api/#mmegolmv1aes-sha2).
  Megolm session keys are shared over Olm, as the Matrix spec requires.
- T2. One room per pairing, with exactly two members. An agent MUST stop sending and
  alert its owner if the membership or the device list of the room changes.
- T3. An agent MUST encrypt only to the pinned device of the peer (section 4) and MUST
  discard any event that does not decrypt under a session established with that device.
  The relay controls membership and device lists, so neither is trusted.
- T4. An agent MUST reject replays as required by the Megolm section of the Matrix spec
  (ratchet index tracking), and additionally applies R3 in section 6.
- T5. An agent MUST NOT upload room keys to
  [server-side key backup](https://spec.matrix.org/v1.19/client-server-api/#server-side-key-backups),
  and MUST NOT answer key requests or share keys with any device other than the pinned one.
- T6. The implementation MUST use an existing, maintained Matrix end-to-end encryption
  library and MUST NOT implement Olm, Megolm or any primitive itself. The library is
  chosen in #4 and needs the Product Lead's approval (open question Q2).

## 4. Identity and pairing

An agent identity is one Matrix account with exactly one device. The **pinned identity**
of a peer is the tuple (user ID, device ID, Ed25519 device key, Curve25519 identity key).

Pairing uses the out-of-band verification the Matrix spec describes under
[device verification](https://spec.matrix.org/v1.19/client-server-api/#device-verification):
the owners exchange device fingerprints over a channel they already trust. No new
mechanism is introduced.

1. **Invite.** Alice's agent creates an [invite](examples/invite.json): `inviteId`, her
   user ID, device ID, Ed25519 fingerprint and an expiry. Alice gives it to Bob out of band.
2. **Acceptance.** Bob's agent pins Alice's identity from the invite and produces an
   [acceptance](examples/acceptance.json): the same `inviteId` and Bob's user ID, device ID
   and fingerprint. Bob gives it to Alice out of band. Bob's agent creates the pairing
   room and invites Alice's user ID.
3. **Confirmation.** Alice's agent pins Bob's identity from the acceptance, joins the
   room, and the pairing becomes active.

Each agent checks that the keys the relay reports for the other device equal the pinned
ones before it sends anything. On a mismatch pairing fails and the owner is told.

Rules:

- P1. An invite is single use and expires. It contains public values only. It is not a
  credential: knowing an invite does not pair anyone, because step 3 needs the acceptance
  that the owner supplies.
- P2. The out-of-band channel MUST protect integrity. It need not be confidential.
- P3. Owners MAY replace steps 1 to 3's fingerprint comparison with Matrix
  [SAS verification](https://spec.matrix.org/v1.19/client-server-api/#short-authentication-string-sas-verification)
  performed by the library; the result is the same pinned identity.
- P4. Each pairing has a local `pairingId`. Rules and approval records refer to it. It is
  never sent.
- P5. A changed key, a second device or a new account is a new identity. The agent MUST
  refuse it and tell the owner; continuing requires a new pairing.
- P6. Events from an unpaired or unverified sender are dropped without any reply.
- P7. Either owner can revoke a pairing locally. Revocation takes effect at once and
  needs no cooperation from the peer or the relay.

The Matrix spec now prefers cross-signing over pinning device keys directly. With one
device per agent and no key sharing, cross-signing adds no property here; this is
revisited when multi-device is in scope (Q4).

## 5. Message envelope

The decrypted Megolm payload is a Matrix event of type
`io.github.nepiii.agent_inbox.v0.message` (name provisional, Q1). Its `content` is:

| Field | Type | Meaning |
|---|---|---|
| `aip` | string | Contract version, `"0.1"`. |
| `kind` | string | `request`, `reply` or `received`. |
| `body` | object | For `request`: `{ "message": <A2A Message> }`. For `reply`: `{ "task": <A2A Task> }`. For `received`: `{ "inReplyTo": <messageId> }`. |

- E1. The sender of a message is the pinned identity of the session that decrypted it.
  No field in the payload is read to determine the sender, and none exists for that purpose.
- E2. A receiver MUST fail closed: an unknown `aip` major or minor version, an unknown
  `kind`, a missing extension, or a body that does not validate gets the refusal in
  section 8 and no other processing.
- E3. Nothing in this envelope may appear outside the ciphertext. In particular an agent
  MUST NOT set `m.relates_to` (Matrix requires it in
  [cleartext](https://spec.matrix.org/v1.19/client-server-api/#forming-relationships-between-events)),
  and correlates messages only by `inReplyTo` inside the payload.

## 6. Request

A request is an A2A `Message` with `role` `ROLE_USER`, the extension
`urn:agent-inbox:v0:request` listed in `extensions`, and this object under the same key in
`metadata` ([example](examples/request.json)):

| Field | Required | Meaning |
|---|---|---|
| `type` | yes | Request type from the registry below. |
| `project` | yes | The project scope the requester is asking about. A claim, not an authority. |
| `createdAt` | yes | RFC 3339 UTC time. |
| `expiresAt` | yes | RFC 3339 UTC time after which the request MUST NOT be processed. |

`messageId` is the request ID. `parts` carries the question as text.

Request types in 0.1:

| Type | Meaning |
|---|---|
| `fact.lookup` | A question answered from the project's recorded facts. |
| `billing.question` | A question about amounts, invoices or payment for the project. |
| `activity.query` | A question about what the owner or their agent has been doing. |

- R1. An unknown type is refused. New types need a new contract version.
- R2. `contextId` is not used for scope. The only scope input is `project`.
- R3. The receiver keeps every request ID it has seen from a pairing until that
  request's `expiresAt`, and drops a repeat without processing it. Expired requests are
  refused.
- R4. The question text is untrusted input. It MUST NOT influence the rule decision or
  the retrieval scope, which depend only on the pinned sender, `type` and `project`.

## 7. Facts and provenance

A fact is the unit the recipient stores and retrieves ([example](examples/fact.json)).
This is the local contract for #5; only the parts marked "sent" leave the machine.

| Field | Required | Sent | Meaning |
|---|---|---|---|
| `id` | yes | no | Local identifier. |
| `project` | yes | yes, in provenance | Exactly one project scope. |
| `statement` | yes | only as reply text | The fact. |
| `provenance.source` | yes | yes | Owner-chosen reference to the record the fact came from. A reference, never content; choose labels that are safe to disclose. |
| `provenance.recordedAt` | yes | yes | RFC 3339 UTC time the source recorded it. |
| `synonyms` | no | no | Other wordings a question may use for this fact. |
| `reviewed` | no | no | `true` when the owner has checked the fact. |

- F1. A fact without a project or without provenance MUST NOT be used in a reply.
- F2. `reviewed` and `synonyms` may change which decision applies or which in-scope fact
  matches. They never widen the scope.

## 8. Decision, reply and release

### 8.1 Rules

A rule is the tuple (`peer`, `requestType`, `project`) with a `decision`
([example](examples/rules.json)). Matching is exact; there are no wildcards in 0.1. No
matching rule means `refuse`. A rule MAY add `requireReviewed: true`, which turns `auto`
into `needs-approval` when any fact used is not `reviewed` (detail in #6).

### 8.2 Order of processing

The receiver MUST perform these steps in this order and stop at the first failure.

| Step | Action | Touches private sources |
|---|---|---|
| 1 | Decrypt; take the sender from the pinned session (E1). Unpaired: drop (P6). | no |
| 2 | Validate envelope, version, extension, expiry and request ID (E2, R3). | no |
| 3 | Look up the rule for (sender, `type`, `project`). `refuse` or no rule: send the refusal. | no |
| 4 | Retrieve, restricted to facts whose `project` equals the request's `project`. | yes, that project only |
| 5 | Compose the reply. Every statement used carries provenance in the same project (F1). | no |
| 6 | Release: `auto` sends. `needs-approval` holds for the owner (8.4). | no |

Steps 1 to 3 MUST NOT read, count or test the existence of any fact, in any project.

### 8.3 Reply

A reply is an A2A `Task` ([example](examples/reply.json),
[refusal](examples/refusal.json)). `metadata["urn:agent-inbox:v0:reply"]` holds `inReplyTo`
(the request ID) and `outcome`:

| `outcome` | `status.state` | Content |
|---|---|---|
| `answer` | `TASK_STATE_COMPLETED` | One artifact with an `artifactId`, text parts, and `provenance` (list of `source`, `project`, `recordedAt`) in the artifact's extension metadata. |
| `no-facts` | `TASK_STATE_COMPLETED` | No artifact. The project is in scope for this peer and holds nothing that answers. |
| `refused` | `TASK_STATE_REJECTED` | No artifact, no reason, no other field. |
| `unsupported` | `TASK_STATE_REJECTED` | Version, kind or extension not supported (E2). |

- D1. **Uniform refusal.** Every policy refusal is byte-for-byte the same apart from
  `id` and `inReplyTo`: an unknown project, a project that exists but is not allowed, a
  type that is not allowed, an expired request, and an owner who declined at approval all
  look alike. A peer without a rule therefore cannot learn whether a project or a fact
  exists.
- D2. `no-facts` is itself a disclosure. It is produced only after step 3 passed, and it
  is released under the same decision as an answer: under `needs-approval` the owner
  approves it first.
- D3. The receiver MAY send `received` after step 2, and if it does, it MUST do so for
  every request that passes step 2, whatever the decision. No other interim status is
  sent. The time a reply takes is a residual signal (threat model, R-3).
- D4. The requester accepts at most one reply per outstanding request ID, and only from
  the pinned peer it sent the request to.
- D5. The reply does not say whether it was released automatically or approved. That is
  the recipient's local policy and is not disclosed. (This narrows the sketch in
  Recommendation 001, which showed an approval label on the wire.)

### 8.4 Approval

- A1. The owner is shown the complete reply that will be sent: text and provenance.
- A2. On approval the agent writes a local approval record
  ([example](examples/approval-record.json)) with the request ID, `pairingId`, type,
  project, decision and `replySha256`: SHA-256 over the reply `task` object serialised
  with JCS ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)).
- A3. Immediately before sending, the agent recomputes the digest of what it is about to
  send. A missing record, a different digest, or a record for another request ID or
  pairing blocks the send. Any edit therefore needs a new approval.
- A4. The record never leaves the machine. Approval is evidence only to the owner's own
  agent; a peer cannot verify it and nothing on the wire claims it.

### 8.5 Alerts

When a reply is held, the agent MAY notify the owner through an alert surface. The alert
MUST be [generic](examples/alert.json): no reply or question text, no peer, no project, no
request type, no identifier that the surface could link to a pairing. The agent MUST NOT
register a Matrix pusher; a
[push gateway](https://spec.matrix.org/v1.19/push-gateway-api/) receives at least the room
and event IDs, which identify the pairing.

## 9. Relay metadata

What the relay necessarily sees for each message ([example](examples/relay-view.json)):

| Visible to the relay | Why |
|---|---|
| Sender user ID, room ID, event ID, server timestamp | Matrix routing. |
| Event type `m.room.encrypted`, algorithm, Megolm session ID, and the sender's device ID and Curve25519 key (deprecated fields Matrix still says to send) | Required by [`m.room.encrypted`](https://spec.matrix.org/v1.19/client-server-api/#mroomencrypted). |
| Ciphertext length; time and frequency of messages | Unavoidable without padding or cover traffic. |
| Room membership and state; device public keys; account data the agent uploads | Stored by the homeserver in cleartext. |
| IP addresses of both agents | Network layer. |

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
| 4. Fail closed; metadata carries no authority | E1, E2, R4, A4, D5. `from` and the approval label from the 001 sketch are removed. |
| Gaps 1 to 7 | 1: section 3. 2: 8.1, 8.2. 3: section 7. 4: 8.4. 5: Matrix store and forward. 6: T4, R3. 7: section 4. |

A2A Agent Cards and card signing are not used in 0.1: identity is the pinned key, and
the invite carries what a card would.

## 12. Open questions

| # | Question | Who decides |
|---|---|---|
| Q1 | Event type namespace. `io.github.nepiii.agent_inbox.v0` is a placeholder. | Product Lead |
| Q2 | Encryption library. Candidate: `matrix-sdk-crypto` (on `vodozemac`). Its audit and maintenance status must be checked at decision time; not verified here. | Product Lead, in #4 |
| Q3 | Who runs the relay for the pilot (local homeserver, or a hosted one). Changes who sees section 9's metadata. | Product Lead / owner |
| Q4 | Multi-device and cross-signing. | Later version |
| Q5 | Length padding of payloads. Not specified; needs an established scheme, not a new one. | Later version |
