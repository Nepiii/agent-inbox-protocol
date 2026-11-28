# Limits

What Agent Inbox Protocol 0.1 is not, what has been shown, and what has not. If a
statement elsewhere in this guide seems to promise more than this page, this page is
right.

## Where the project stands

| Part | State on the main branch |
|---|---|
| Specification 0.1 and threat model | Merged, as a **draft** |
| Transport decision (decision 001) | Merged, with status **proposed**: provisional until accepted |
| Encrypted pairing, request and reply | **Not on main.** Independently reviewed in pull request #17, which is waiting on a dependency-licence decision |
| Rule check before retrieval; scoped facts | **Not on main.** Independently reviewed in pull request #21 |
| Approval of the exact reply, release gate, alerts | **Not on main**, and no reviewed evidence yet |
| Command-line tool | **Does not exist** |
| End-to-end pilot | **Not run** |
| Release | **None.** There is nothing to install |

Sources: [protocol](../spec/v0.1/protocol.md) header ("not implemented");
[decision 001](../decisions/001-transport.md) status line and section 5; the
`independent-review` status on pull requests #17 and #21; [roadmap](../ROADMAP.md).

## What 0.1 is limited to

- **Local pilot only.** 0.1 is designed for a pilot in which the relay is a local server
  run by the pilot itself. A relay hosted by someone else would be a new recipient of
  metadata and is an owner decision that has not been taken (protocol section 12, Q3).
- **Loopback relay.** The transport has been demonstrated against exactly one relay
  setup: Tuwunel 1.9.4 bound to the local loopback address. Nothing is claimed for any
  other server, for two different servers, or for a relay reached over a network
  (decision 001, section 5, "Relay under test").
- **Synthetic data only.** Every test, example and capture uses synthetic accounts and
  content. Nothing has been tried with real records.
- **One device per agent, two parties per pairing.** A second device on an account is
  refused even when the account's own identity signed it. No attachments, no streaming,
  no public discovery, no federation between unrelated relays (protocol sections 1
  and 4.1).
- **Unstable.** The message type name is a placeholder for the pilot and not a
  compatibility commitment. Anything may change before a release (protocol section 5 and
  section 12, Q1).
- **No key backup.** Losing an agent's local store means a new identity and pairing
  again (protocol P8).

## Compatibility

| Question | Answer |
|---|---|
| Is 0.1 A2A-compatible? Can an A2A client talk to an Agent Inbox agent? | **No.** 0.1 implements no A2A binding, no A2A operations and no Agent Card. It reuses the shapes of a few A2A objects only |
| Is it compatible with ACP? | **No.** Nothing from ACP is used |
| Can another Matrix client take part in a pairing? | **No.** Messages are a custom, unstable type, and only the pinned device is accepted |
| Can a Matrix homeserver relay Agent Inbox traffic? | **Shown for one setup only:** Tuwunel 1.9.4 on loopback, in the transport tests of pull request #17. Not shown for any other server, and no cross-server claim is made |

Sources: decision 001, section 7, for A2A, ACP and other Matrix clients; decision 001,
section 5 ("Relay under test"), for the relay.

## The cryptography

Agent Inbox defines no cryptography of its own. It relies on an existing Matrix
encryption library, and it inherits that library's properties and limits.

- **Audit status.** No public security audit applicable to the library that makes the
  trust decisions (`matrix-sdk-crypto`) was found in the sources the project searched;
  others may exist. One public report was found, from 2022, covering an underlying
  component (`vodozemac`) as it was then, not the version pinned now. **This stack should
  not be described as audited.**
- **A stolen session key exposes the rest of that session.** The underlying group
  encryption does not recover by itself after a key is compromised. The remedy in 0.1 is
  to revoke and pair again.
- **Why this transport.** The choice rests on maturity and on being able to run it
  locally for a pilot, not on it having the strongest security properties of the options
  compared. The decision record lists what the choice costs and when to reopen it.

Sources: decision 001, sections 1, 3 ("Public security reviews found") and 4; threat
model R-4.

## What has been shown

Nothing has been demonstrated on the main branch, because no implementation is merged
there. Two pull requests have been independently reviewed at a named revision. Both are
**unmerged**, and both used synthetic data only.

### Transport: pull request #17 at `28771e6`

With `matrix-sdk-crypto` 0.19.1 and synthetic accounts, against Tuwunel 1.9.4 bound to
loopback:

- A message is accepted only when the library's own verdict says it came from a device
  signed by the pinned, verified identity, with the key received directly from the pinned
  device.
- Before a key is sent, the recipients the library chose are inspected and must be
  exactly the pinned device.
- Refused in the tests: wrong or substituted keys, a replaced identity, a third room
  member, and moved, altered, unencrypted, replayed and reordered messages.
- A second device on the peer's account, whether the relay shows it or hides it, is
  shared no key and no message from it is accepted. This does not mean a hidden device is
  detected: the protocol does not detect what a relay conceals.
- The local key store rejects a wrong passphrase, and an agent keeps its identity and a
  working pairing across a restart.
- A capture test for one pairing, request and reply found none of the synthetic plaintext
  markers in the recorded traffic or in the relay files that were searched, while a
  deliberately unencrypted test message was found in both.

The limits the reviewer recorded on that evidence:

- The capture test is **bounded and synthetic**. It is not a general assurance about what
  a relay stores, about a hosted relay, or about a release.
- The code path that refuses a wrong or empty recipient set is covered by unit tests
  only.
- No test stops the process in the middle of a write.

Source: decision 001, section 5, evidence table.

### Rule check before retrieval: pull request #21 at `5d6dd43`

The independent reviewer reports that this revision's synthetic tests demonstrate the
rule check happening before any private source is read, retrieval limited to in-scope
facts, and the uniform refusal. This guide relies on the reviewer's `independent-review`
status on that revision; the result is not yet recorded in a merged document, and no
further detail is claimed here.

## What has not been shown

Not demonstrated on the main branch: everything, as above.

Written in the specification and not yet covered by reviewed evidence on any revision:

- That an approval binds to the exact reply and that any edit voids it.
- That the release gate behaves as specified when a rule, a fact or the pairing changes
  while a reply is waiting.
- That alerts contain nothing but the generic text.
- That the fields a relay sees are exactly those listed in the specification, beyond the
  bounded capture above.
- Any relay other than the one loopback setup above.
- An end-to-end run of the whole pilot.

The tests that must back each claim are listed in the
[threat model](../spec/v0.1/threat-model.md), section 5.

## Risks the design accepts or does not address

| Risk | Status in 0.1 |
|---|---|
| The relay learns who talks to whom, and when | Accepted |
| Encrypted message length can hint at the outcome | Open; padding is undecided |
| Response time can hint at the decision | Accepted |
| A message can be lost if the agent stops at the wrong moment or the relay delivers it late | Accepted; the asker sees a missing reply |
| A wrong or backwards-moving clock on the receiving machine | Accepted |
| The relay denies service | Not prevented |
| A hidden identity replacement or added device on the relay | Not always detected; what is hidden receives no key and is not accepted from |
| A compromised owner machine or stolen store with its passphrase | Out of scope |
| An owner approves a reply without reading it | Out of scope; the exact reply is what is shown |
| A source label that is itself revealing | Owner's responsibility |

Source: threat model, section 4.

## No release assurance

There is no release, no supported version, and no statement that this software is fit
for use with real data. Vulnerability reports go through the private route in
[SECURITY.md](../../SECURITY.md).
