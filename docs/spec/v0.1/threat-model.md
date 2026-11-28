# Agent Inbox Protocol 0.1: threat model

Version: **0.1 (draft)**. Companion to the [protocol](protocol.md); rule numbers refer to
it. This describes the design. Nothing here is proven until the tests in section 5 exist
and pass on a named revision.

## 1. What is protected

| Asset | Where it lives |
|---|---|
| Facts and their sources | Recipient's machine. |
| Which projects exist, and whether a fact exists | Recipient's machine. |
| Question and reply text | Both owners' machines; ciphertext in transit and on the relay. |
| Rules, approval records, pairing list | Each owner's machine. |
| Device private keys | Each owner's machine. |

## 2. Assumptions

- Each owner's machine and local agent are trusted by that owner.
- The out-of-band channel used at pairing preserves integrity (P2).
- The Matrix encryption library is correct. Olm and Megolm give confidentiality and
  authenticity of content against the relay; this spec inherits their properties and
  their limits and adds none.
- The relay may be curious or malicious. A paired peer may be malicious.

## 3. What each party can and cannot see

### 3.1 Relay (Matrix homeserver and its operator)

| Can see | Cannot see |
|---|---|
| That two accounts share a room, and their user IDs | Question or reply text |
| Time, count and ciphertext length of every message | Project, request type, request ID, outcome (answer, no-facts or refusal) |
| Sender and sending device of each event, event ID, Megolm session ID | Provenance, facts, rules, approval records |
| Device public keys, room state, IP addresses | Private keys |
| Invites to the pairing room | The out-of-band invite and acceptance |

| Can do | Limited by |
|---|---|
| Drop, delay, reorder or replay events | Replays rejected (T4, R3); expiry (R3). Dropping is denial of service and is not prevented. |
| Add a device or member, or present different keys | Agent encrypts only to the pinned device and stops on any change (T2, T3, P5). |
| Tamper with ciphertext or cleartext fields | Megolm authentication; no cleartext field is trusted (E1, E3). |
| Infer activity from traffic volume and timing | Not prevented (R-1, R-2). |

If the peers use different homeservers, each relay sees the above.

### 3.2 Peer (the other owner's paired agent)

| Can see | Cannot see |
|---|---|
| Replies released to it: text and provenance (`source`, `project`, `recordedAt`) | Any fact outside a (peer, type, project) rule that allows it |
| `no-facts` for a project it is allowed to ask about, once released | Whether a refused project or fact exists (D1) |
| That a request was refused | Why it was refused; the rules; whether a reply was automatic or approved (D5) |
| How long a reply took | Fact IDs, `synonyms`, `reviewed`, approval records, other pairings |

| Can do | Limited by |
|---|---|
| Ask for any project or type | Default refuse; exact-match rules checked before retrieval (8.1, 8.2). |
| Put instructions in the question text | Text does not affect the decision or scope (R4). Retrieval is limited to the project even if the agent's language model is misled. A misled model could still phrase in-scope facts badly, which is why sensitive types use `needs-approval`. |
| Replay or flood requests | Request ID cache and expiry (R3). Rate limiting is left to the implementation. |
| Forward what it legitimately received | Not prevented. Release is the owner's decision. |
| Send a crafted reply to the requester | Requester treats reply text as untrusted input and accepts one reply per request from the pinned peer (D4). |

An unpaired party can see and do nothing beyond what the relay allows any Matrix user:
its events are dropped without reply (P6).

### 3.3 Cloud alert surface (push, email or chat used for review alerts)

| Can see | Cannot see |
|---|---|
| That this owner has something to review, and when | Question or reply text |
| How often alerts occur | Peer, project, request type, outcome, any pairing identifier |

| Can do | Limited by |
|---|---|
| Suppress or delay an alert | Reply stays held; nothing is released without local approval (A3). |
| Forge an alert | An alert carries no action. Approval happens only in the local agent, on the exact text (A1). |

Matrix push is not used, because a push gateway learns room and event IDs (8.5).

## 4. Residual risks

| # | Risk | Status |
|---|---|---|
| R-1 | The relay learns who talks to whom, and when. | Accepted for 0.1. Reduced by who runs the relay (Q3). |
| R-2 | Ciphertext length can hint at the outcome (a refusal is short). | Open (Q5). |
| R-3 | Response time can hint at the decision (a refusal is fast, an approval is slow). | Accepted for 0.1; D3 forbids explicit status. |
| R-4 | Megolm does not give post-compromise security within a session. A stolen device key exposes that session's traffic. | Inherited from Matrix. Mitigated by revoke and re-pair (P5, P7); session rotation follows the library defaults. |
| R-5 | A compromised owner machine exposes everything on it. | Out of scope. |
| R-6 | An owner approves a reply they did not read carefully. | Out of scope; A1 ensures the exact reply is what is shown. |
| R-7 | A provenance `source` label is itself revealing. | Owner guidance in section 7 of the protocol. |
| R-8 | The relay denies service. | Not prevented. |

## 5. Tests that must back these claims

Each implementation ticket shows the refusal as well as the success.

| Claim | Test | Ticket |
|---|---|---|
| Relay sees only ciphertext and section 9 metadata | Capture everything the relay stores and logs during a request and reply; no plaintext, project or type appears. | #4 |
| Unpaired or tampered messages are rejected | Event from an unpinned device, and a modified ciphertext, are dropped; no reply, no rule lookup. | #4 |
| Key or device change stops traffic | Present a different key for the peer; agent refuses to send and alerts. | #4 |
| Checks precede retrieval | Denied type, denied project and unknown project: a spy on the fact source records zero calls of any kind. | #5 |
| Scope holds | Allowed request: the source is called with that project only; a fact from another project never appears. | #5 |
| Uniform refusal | The three denied cases and an owner decline produce identical replies apart from `id` and `inReplyTo`. | #5, #6 |
| No provenance, no release | A reply using a fact without provenance is blocked. | #5 |
| Approval binds to the exact reply | Approved reply sends; the same reply edited by one character, or sent to another pairing, is blocked. | #6 |
| `no-facts` follows the release decision | Under `needs-approval`, `no-facts` is held until approved. | #6 |
| Alerts are generic | The alert payload equals the fixed generic text and contains no field from the request. | #6 |
| Replay and expiry | A repeated request ID is dropped without a second source call; an expired request is refused. | #4, #5 |
| Fail closed | Unknown version, kind or missing extension gets `unsupported` and no rule lookup. | #4 |
