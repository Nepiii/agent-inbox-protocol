# Recommendation 001: ACP and A2A review

Status: draft for review. Input to issue #2 (M1.1 protocol trust and data contract).
Sources (retrieved 2026-11-28). Section numbers refer to A2A specification **v1.0.0**; the `latest`
URL moves, so re-check anchors when the spec version changes.

- A2A specification v1.0.0: <https://a2a-protocol.org/latest/specification/>. Anchors used:
  [§4.1.3 states](https://a2a-protocol.org/latest/specification/#413-taskstate) · [§4.1.7 Artifact](https://a2a-protocol.org/latest/specification/#417-artifact) ·
  [§4.6 extensions](https://a2a-protocol.org/latest/specification/#46-extensions) · [§7 auth](https://a2a-protocol.org/latest/specification/#7-authentication-and-authorization) ·
  [§8.2 discovery](https://a2a-protocol.org/latest/specification/#82-discovery-mechanisms) · [§8.4 card signing](https://a2a-protocol.org/latest/specification/#84-agent-card-signing) ·
  [§13.1 scoping](https://a2a-protocol.org/latest/specification/#131-data-access-and-authorization-scoping) ·
  [§13.2 push](https://a2a-protocol.org/latest/specification/#132-push-notification-security)
- ACP welcome page: <https://agentcommunicationprotocol.dev/introduction/welcome>
- ACP to A2A migration guide (SDK renames and extension mapping only; says nothing about trust):
  <https://github.com/i-am-bee/beeai-platform/blob/main/docs/stable/community/acp-a2a-migration-guide.mdx>

All examples are synthetic.

## Recommendation

1. **Adopt A2A's data model and vocabulary; do not adopt A2A's transport.** Model the Agent Inbox
   request and reply as an A2A `Message` / `Task` carried *inside* an end-to-end encrypted
   envelope. A2A secures traffic with TLS between client and server (§7.1) and says nothing about
   payload encryption through intermediaries, so a relay speaking A2A over HTTPS would see
   plaintext. Transport (Matrix is a candidate) is decided in #2.
2. **Do not build on ACP.** It has been folded into A2A ("ACP is now part of A2A under the Linux
   Foundation"). Two ideas carry forward and are worth keeping: content identified by MIME type,
   and discovery that works while the agent is offline (relevant to pairing by invite).
3. **Make the recipient-enforced requirements mandatory, not optional.** A2A lets servers choose
   their authorization model (§7.5, §13.1). Agent Inbox fixes one: peer + request type + project
   checked before any private retrieval, provenance on every fact, and exact-text approval before
   release. These ride in an A2A extension (§4.6, `A2A-Extensions`).
4. **A plain A2A client being able to parse a message is not permission to take part.** The
   Agent Inbox rules fail closed: a peer that does not support or has not negotiated the extension
   gets a refusal, never a best-effort reply. Metadata values such as `from`, `project` or an
   approval label are self-asserted. They carry no authority. Input to #2: bind sender to the
   authenticated paired identity of the encrypted channel, and bind approval to the recipient's
   own local exact-reply approval record, never to a label in the message.

## What to reuse

| Need | A2A reference | Use |
|---|---|---|
| Peer identity card | Agent Card §8, §4.4 | Shape for the pairing card (name, skills, interfaces, security). |
| Card integrity | §8.4 (JWS RFC 7515 + JCS RFC 8785; `kid` required; expired or revoked keys MUST NOT be used) | Reuse for signing the card. Algorithm not mandated; choose one in #2 from a standard library. |
| Request and reply shape | §4.1.4 Message, §4.1.6 Part, §4.1.7 Artifact | Reuse. `contextId` can carry the project scope identifier, but see gap 2. |
| Lifecycle | §4.1.3 states | Map: `SUBMITTED`, `WORKING`, `COMPLETED`, `FAILED`, `CANCELED`, `REJECTED` (= refused by local rule). |
| Extensions | §4.6 | Carry provenance, project scope, approval state. |
| Auth before leak | §13.1 (authorization checks MUST occur before queries that could leak resource existence) | Same principle as ours; extend to project scope. |
| Webhook hygiene | §13.2 | Only relevant if a cloud alert surface uses webhooks. |

## Gaps: what A2A does not give us, and who enforces it

| # | Gap | Evidence | Enforced by |
|---|---|---|---|
| 1 | No end-to-end encryption of message content | §7.1 requires only TLS; no payload encryption through intermediaries | Transport layer (#2); relay never holds plaintext |
| 2 | A2A allows project-based authorization (§13.1 lists project or workspace membership) and requires checks before queries that could leak existence, but does not prescribe our policy | §13.1, §7.5 | Recipient's local rules: peer + request type + project, checked before any private retrieval; fail closed |
| 3 | No provenance fields on facts | Not in §4.1 | Extension: source, scope, timestamp per fact |
| 4 | No exact-text approval | `INPUT_REQUIRED` (§4.1.3) means the *requester* must supply input, not that the owner approves a reply; §7.6.4 says auth-required is not authorization | Owner approval state bound to a hash of the exact reply text |
| 5 | Async delivery assumes a reachable HTTP server | Push is a webhook POST (§13.2); §3.7: messages MUST NOT be considered reliable delivery for critical information | Relay store-and-forward with acknowledgements (#2) |
| 6 | Replay and dedup are optional | `messageId` dedup is "MAY" | Mandatory nonce and dedup in our contract |
| 7 | Nothing binds a card to an owner-authenticated trust relationship | §8.2 allows direct configuration of card URL or content, which fits invite pairing; trust is not addressed | Owner-approved pairing binds the peer's key to the card (#2); unpaired peers are refused |

Not examined here: the Matrix specification and any library choice. Those belong to #2.

## Example (synthetic)

Request, as the plaintext inside the encrypted envelope. Fields under `metadata` are self-asserted
and illustrative; the recipient takes the sender from the authenticated channel, not from `from`:

```json
{
  "message": {
    "messageId": "msg-0001",
    "contextId": "project:example-garden-app",
    "role": "ROLE_USER",
    "parts": [{ "text": "What deadline did we agree for the seed order?" }],
    "extensions": ["urn:agent-inbox:v0:request"],
    "metadata": {
      "urn:agent-inbox:v0:request": {
        "type": "fact-lookup",
        "project": "example-garden-app",
        "from": "peer:alice-agent",
        "nonce": "n-7f3a"
      }
    }
  }
}
```

Reply, after the recipient's local rule returned `needs-approval` and the owner approved:

```json
{
  "task": {
    "id": "task-0001",
    "contextId": "project:example-garden-app",
    "status": { "state": "TASK_STATE_COMPLETED" },
    "artifacts": [{
      "artifactId": "art-0001",
      "parts": [{ "text": "Seed order is due on 2030-03-01." }],
      "metadata": {
        "urn:agent-inbox:v0:reply": {
          "approval": "approved-exact-text",
          "approvedTextSha256": "<sha256 of the text above>",
          "provenance": [{ "source": "note:example-001", "project": "example-garden-app", "recordedAt": "2030-02-10T09:00:00Z" }]
        }
      }
    }]
  }
}
```

A refusal is `TASK_STATE_REJECTED` with no artifact and no provenance, so a refusal discloses
nothing about whether the fact exists.

## Test cases for the open gaps

Written as requirements for the implementation tickets; each pairs a success with a refusal.

| Gap | Test | Expected |
|---|---|---|
| 1 | Relay logs and stores captured while a request and reply pass | No plaintext of content or project name appears. |
| 2 | Peer with access to project A asks for project B | `REJECTED`; the private source (a spy) receives zero calls. |
| 2 | Peer and project allowed, request type not allowed | `REJECTED`; spy receives zero calls. |
| 2 | Allowed peer, type and project | Source is called once, only with the project scope. |
| 3 | Reply contains a fact with no provenance | Release blocked. |
| 4 | Owner edits the text after approval | Hash mismatch; release blocked. |
| 4 | Approval granted for reply X, sent text is X | Released. |
| 5 | Recipient offline at send time | Delivered after reconnect, once. |
| 6 | Same nonce or `messageId` sent twice | Second one is dropped; source not called twice. |
| 7 | Request from an unpaired peer | Refused before any rule evaluation or retrieval. |
