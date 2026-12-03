# How it works

This page describes the 0.1 **design**. It says "the agent does X" where the
specification requires X. The main branch implements it for the local pilot, with the
`agent-inbox` command ([quickstart](quickstart.md)). What its tests show, and what has
not been shown, is on the [limits page](limits.md). Section numbers refer to the
[protocol specification](../spec/v0.1/protocol.md).

The examples use two synthetic owners, Alice and Bob.

## 1. Pairing

Pairing is how each agent learns, from its owner, exactly which other agent it may talk
to.

1. Alice's agent creates an **invite**. It contains public values only: her agent's
   account, the public key of her agent's identity, and the one device that may speak for
   it, plus an expiry. Alice gives it to Bob outside the protocol, for example in person
   or over a channel they already trust.
2. Bob's agent records Alice from the invite and produces an **acceptance** with the same
   public values for Bob's agent. Bob gives it back to Alice the same way.
3. Alice's agent records Bob from the acceptance. The pairing is now active.

What matters about this:

- The values the owner received are called the **pin**. From then on a message is
  accepted only if the encryption library reports that it came from exactly the pinned
  identity and the pinned device. Nothing written inside a message can claim to be from
  someone.
- The channel used to pass the invite must be one where nobody can alter it. It does not
  have to be secret, because the invite holds only public values, and knowing an invite
  does not pair anyone.
- If the other side's identity or device appears to change, or expected information is
  missing, the agent stops using the pairing and tells its owner. It never re-verifies by
  itself. A hostile relay can hide such a change; the design's answer is that whatever is
  hidden is sent nothing and nothing from it is accepted.
- Either owner can revoke a pairing locally at any time, without the other side or the
  relay.
- There is no key backup. If an agent's local store is lost, it gets a new identity and
  every pairing has to be made again.

Specified in: section 4 (P1, P2, P5, P7, P8) and 4.1 (B1 to B7).

## 2. A request

A request is one question with four labels set by the asker:

| Label | Meaning |
|---|---|
| Type | One of three kinds in 0.1: a lookup of recorded project facts, a billing question, or a question about the owner's activity |
| Project | Which project the question is about |
| Created at, expires at | When it was written and when it stops being valid (at most 7 days later) |

The project and the type are **claims by the asker**, not permissions. The question text
is treated as untrusted input: it must not change which rule applies or what may be
looked up.

Once a request has been recorded, it leads to at most one lookup of private information:
a repeat of it is dropped without a response. Expired requests are not processed, and no
reply is released after a request has expired.

Specified in: section 6 (R1, R3, R4, R6, R9).

## 3. The rule check, before anything private is read

The receiving agent works through fixed steps and stops at the first failure:

1. Decrypt the message and confirm it comes from the pinned peer. If not, drop it
   silently.
2. Check the request is well formed, not expired and not a repeat.
3. Look up the owner's rule for this **peer, request type and project**. No matching rule
   means refuse.
4. Only now, read facts, and only those whose project is the requested project and which
   the owner has marked as usable for this request type.
5. Compose the reply. Every statement carries where it came from.
6. Release it through the gate described below.

This is per request. The agent loads its owner's facts file when it starts, independent
of any request; what the steps govern is what a request causes to be looked up. A request
refused before retrieval (no matching rule, or a rule that refuses) causes no fact lookup;
one whose rule allowed retrieval can still end in the uniform refusal at the release gate,
for example after the owner declines.

![For each request, steps 1 to 3 consult only the pairings, the requests already seen and the rule table; no rule, or a rule that refuses, stops there; the first fact lookup is at step 4, only for facts of the requested project marked for the request type; the release gate sends a reply only if its checks permit.](diagrams/rule-check.svg)

The first three steps consult only the list of pairings, the record of requests already
seen, and the rule table. They are not allowed to read, count or test for the existence
of any fact or any project. A project that does not exist and a project the peer is not
allowed to ask about are handled identically.

Rules match exactly; there are no wildcards in 0.1.

A request type is chosen by the asker, so the type alone protects nothing. What protects
a fact is the owner's own list, on that fact, of the request types it may answer. A
billing fact that lists only the billing type cannot be obtained by asking a general
lookup. The other side of this: a fact listed under two types can be reached through
whichever of those has the more permissive rule, so a fact should be listed under a type
only if that type's rule is acceptable for it.

Every refusal looks the same. The reply does not say why, and no field of it reveals
whether a project or a fact exists. How long a reply takes and how long the encrypted
message is are **not** hidden; see [what each party can see](visibility.md).

Specified in: sections 7 (F3, F5), 8.1, 8.2 and 8.3 (D1).

## 4. The three decisions

| Decision | What happens |
|---|---|
| Automatic | The reply goes to the release gate and is sent only if the gate's checks on the current state permit it |
| Needs approval | The reply is held on the owner's machine until the owner approves or declines it, and then goes through the same gate |
| Refuse | When the rule itself refuses, nothing private was read. The uniform refusal is sent only if the pairing still holds and the request has not expired; otherwise nothing is sent |

A rule can also require that every fact used has been reviewed by the owner; if one has
not, an automatic decision becomes "needs approval".

The reply does not tell the asker whether it was released automatically or approved.

Specified in: sections 8.1, 8.3 (D5) and 8.5.

## 5. Approval of the exact reply

When a reply needs approval:

- The owner is shown the **complete reply that would be sent**: the text and where each
  fact came from.
- Approving it records a fingerprint (a SHA-256 hash) of that exact reply on the owner's
  machine.
- If the reply is edited in any way afterwards, the approval no longer matches, counts
  for nothing, and the reply stays held until the owner approves the new version.
- The owner can decline. The held reply is destroyed, and the decline goes through the
  release gate like everything else.
- The approval record never leaves the owner's machine, and nothing sent to the peer
  claims that an approval happened.

### The release gate

Just before anything is sent, whether an automatic reply, an approved reply or a refusal
after a decline, a final **release gate** re-checks the current state. In order:

| The gate finds | Result |
|---|---|
| The pairing has been revoked, or the message can no longer be tied to the pinned peer | **Nothing is sent**, not even a refusal |
| The request has expired | **Nothing is sent**, not even a refusal |
| The stored reply does not belong to this request or names a source outside the requested project; or a fact used in it no longer exists, has been replaced, or is no longer in scope for this project and request type | The stored reply is refused, not rewritten. An approval does not override this. A replaced fact counts even if the replacement would have the same scope |
| The reply is an answer, and there is no complete, trustworthy record of which facts this exact reply used, or the current scope of one of those facts cannot be read or trusted | Refused, even if approved. It is never held or sent. A genuine "nothing recorded answers this" reply uses no facts, so its empty record is correct |
| The rule now refuses, or there is no rule any more | Refused |
| The owner declined | Refused |
| The rule requires approval and there is no matching approval of this exact reply | Held for the owner |
| Otherwise | The stored reply is sent |

"Refused" here means the uniform refusal, and it is itself sent only if the first two
checks pass. So an asker gets the uniform refusal, after a decline or any other refusal
at the gate, only if the pairing still holds and the request has not expired; otherwise
the asker gets nothing. What is encrypted is the
same stored copy that was checked.

Once a reply has been released it cannot be recalled.

Specified in: sections 8.4 (A1 to A5) and 8.5 (G1 to G12).

## 6. Alerts

The specification allows, but does not require, an agent to notify the owner through a
service off the owner's machine, such as push, email or chat, when a reply is waiting for
approval. This describes a rule for any such notification; no notification service or
adapter is offered by this project. That alert is **generic**: a fixed
sentence saying an item is waiting. It contains no question or reply text, no peer, no
project, no request type and no identifier that the service could link to a pairing. The
alert carries no action; approving happens only in the local agent. No alert is sent for
refusals.

Specified in: section 8.6; threat model section 3.3.
