# Agent Inbox 0.1: the agent requester interface

Version: **0.1 (draft)**. Status: contract for milestone 2 (issue #45); **not
implemented**. The bridge that implements it is #46. Companion to the
[protocol](protocol.md) and the [threat model](threat-model.md) (section 3.4). All
names, keys and content in the examples are synthetic.

The key words MUST, MUST NOT, SHOULD, MAY are used as in RFC 2119.

## 1. Scope

This is a **local** interface: how an AI agent harness on the owner's machine asks a
paired peer a question through the owner's running inbox, and receives the answer. It
adds nothing to the wire. A question asked through it is an ordinary request (protocol
section 6) from the owner's agent, and the peer cannot tell it from one the owner typed.

This first slice is **requester-only**. The responder stays as it is: deterministic,
with rules, facts and the release gate of protocol section 8. No model takes part in
answering, and nothing here gives an agent harness any part in it.

Out of scope for this slice: free-text questions (section 8 says what they would need),
model-assisted replies (#50), importing facts from real work (#51), and any remote
access to the interface.

## 2. Parties

| Party | What it is |
|---|---|
| Owner process | The one running `agent-inbox run` of an owner. It alone holds the store and its lock, the keys, rules, facts, pairings and the terminal. |
| Agent harness | An AI agent program (an MCP client) acting for the owner. **Untrusted by the inbox**: it may hold the owner's private context, and it may be misled by what it reads. |
| Bridge | A small program the harness starts, speaking MCP over its standard input and output. It holds no credential, does not open the store, and forwards each tool call to the endpoint. |
| Endpoint | A local socket served by the owner process for the bridge. Nothing else listens for agent calls. |

## 3. Boundary configurations

What the inbox can claim depends on how the harness is separated from the owner's
files and terminal. The owner process MUST know which configuration it runs in. It
prints that at start, and every tool result states it (`isolation` in section 6).

| | Configuration | Claimed |
|---|---|---|
| **A. Isolated** | The harness and its bridge run as a **separate Unix account** that is not the owner's. The owner's store directory stays private to the owner (protocol storedir checks). The endpoint accepts only that account (AR2). | The harness cannot reach the owner's store, keys, rules, facts, held replies or terminal, except through the tools of section 6. This is the **only** configuration in which the interface may be described as protecting the owner's private work. |
| B. Sandboxed, same account | The harness runs under the owner's account inside a namespace sandbox that hides the owner's files and terminal. | **Not claimed.** A process under the same account keeps ways to reach the owner process that a sandbox must close one by one (signals, `ptrace` and `/proc` where permitted, the terminal, shared temporary directories). No test here establishes that a given sandbox closes all of them. Recorded as weaker; nothing in the docs may rely on it. |
| C. None | The harness runs under the owner's account with no sandbox. | **No isolation.** Allowed only with synthetic data (M2.2). The owner process prints `no isolation: the agent runs as you and can read everything you can` at start, and every tool result carries `"isolation": "none"`. |

Creating the separate account for configuration A is an owner action on a real
machine. The inbox does not create accounts or change permissions.

## 4. Endpoint and bridge

- AR1. **One owner loop.** The endpoint exists only while the owner process runs. Agent
  calls are handed to the same loop that serves the owner's commands, as their own
  command type, one at a time. They are never translated into the owner's command set.
  There is one store-lock holder: the owner process.
- AR2. **Caller identity.** The endpoint is a Unix domain socket. On every connection
  the owner process reads the peer's credentials from the kernel (`SO_PEERCRED`) and
  accepts only the configured harness account: in configuration A that account and no
  other, not even the owner's own; in C the owner's account. A rejected connection gets
  no tool and no information.
- AR3. **Credentialless bridge.** The bridge holds no secret, token, store path or
  passphrase, and none is passed to it. It never opens the store or any owner file. Its
  identity is what the kernel reports for its connection.
- AR4. **Fail closed.** If the endpoint is absent or the owner process exits, every tool
  returns `inbox-unavailable`. The bridge does not retry by opening anything itself, and
  does not start an owner process.
- AR5. **Session.** A connection is one session. Handles (section 7) are bound to the
  caller account **and** the session; they end when the session ends.

## 5. Templates and grants

### 5.1 Templates (owner file)

The owner writes request templates in `templates.json` in the store directory, beside
`rules.json` ([example](examples/templates.json)). The file is read when `run` starts and
does not change while it runs.

| Field | Meaning |
|---|---|
| `id` | Template ID: 1 to 64 characters from `A-Z a-z 0-9 - _`. |
| `type` | A registered request type (protocol section 6). |
| `project` | The project the question is about. |
| `text` | The question as the peer will read it, with placeholders `{name}`. |
| `inputs` | One entry per placeholder, each with a `kind` from the table below. |
| `validMinutes` | The request's validity, 1 to 10080 (seven days, R3). |

| Input kind | Accepts |
|---|---|
| `choice` | One of the listed `values` (each 1 to 64 printable characters). |
| `date` | A calendar date `YYYY-MM-DD`. |
| `integer` | A decimal integer between `min` and `max`. |
| `reference` | 1 to `maxLength` (at most 64) characters from `A-Z a-z 0-9 - _ .` |

- T1. There is no free-text kind. Every character an agent can put into a question is
  drawn from the grammar of one input kind.
- T2. Every placeholder has exactly one input, and every input is used. A template that
  breaks a rule here, or names an unregistered type, is rejected as a whole at load and
  reported to the owner (as facts are, F4). Other templates are unaffected.
- T3. The template's `text` is the owner's own words and is sent to the peer, encrypted,
  with the inputs filled in. The owner chooses what a template discloses.

### 5.2 Grants (in the owner process only)

A grant lets the harness ask one paired peer with one or more templates, a bounded
number of times, for a bounded time. **No grant means no ask (default deny).**

| Field | Meaning |
|---|---|
| `grant` | Grant ID: random, at least 128 bits, opaque to the agent. |
| `peer` | One active pairing (`pairing-NNNN`). |
| `templates` | Template IDs. Each must have the grant's `type` and `project`. |
| `type`, `project` | As in the templates. |
| `purpose` | An owner-written label, 1 to 120 characters. **Local only**: shown to the owner and in the agent's grant listing, never sent to the peer. |
| `maxAsks` | 1 to 50. |
| `expiresAt` | At most 24 hours after creation. |

- G1. **Only the owner creates a grant**, with a command inside `run` that shows every
  field in full and creates the grant only on confirmation. The owner can list grants
  with their remaining asks, and end one at once.
- G2. **Grants live only in the owner process.** They are never written to disk. They
  end at `expiresAt`, when the owner ends them, when their pairing is revoked or halted,
  and when the owner process exits. A new `run` starts with none.
- G3. **Enforced before every send.** An ask is accepted only if, at that moment, the
  grant exists, belongs to the caller, has not expired or ended, has an ask left, its
  pairing is active, and the template is one of the grant's. The ask is counted when it
  is accepted, and is not given back if the question fails later. Immediately before
  the request is handed to encryption, the owner process checks again that the grant has
  not ended and that the pairing is still active; if either fails, nothing is sent.
- G4. A grant does not change the responder in any way, and does not let the agent see
  or change rules, facts, pairings or held replies.

## 6. Tools

The agent API is exactly these three tools. Each result carries
`"isolation": "isolated" | "none"` (configuration A or C) and, on success, only the
fields listed.

| Tool | Input | Result |
|---|---|---|
| `inbox_grants` | none | The caller's live grants: `grant`, `peer`, `type`, `project`, `purpose`, `templates` (each with `id`, `text` and `inputs` as in `templates.json`), `asksLeft`, `expiresAt`. |
| `inbox_ask` | `grant`, `template`, `inputs` (an object: input name to value) | `handle`, `expiresAt` (the request's). |
| `inbox_answer` | `handle` | `status`: `pending`, `answered`, `no-facts`, `refused` or `expired`. With `answered`: `statements` (each `text` and `provenance` with `source`, `project`, `recordedAt`) and `untrusted: true`. |

Errors are codes without payload: `inbox-unavailable`, `not-permitted` (no such grant
for this caller, ended, expired, no ask left, pairing not active, template not in the
grant), `invalid-input` (with the input's **name** only), `too-many-open` (the owner's
existing limit of open questions), and `unknown-handle`.

- AR6. **What the agent side never gets.** No tool, error or result gives the harness:
  the owner's command set or terminal; a raw send of any envelope; a shell or file
  access; pairing, pins, invites or revocation; any change to rules, facts or
  templates; any listing of requests, facts, rules, pairings or held replies beyond its
  own grants; any search or export; approval or refusal of anything.
- AR7. **No payloads in diagnostics.** Template inputs, question text and answer text
  never appear in an error, a log line, a line on the owner's terminal or the bridge's
  output other than the tool result itself.

## 7. Handles and answers

- H1. `inbox_ask` returns a **handle**: random, at least 128 bits, opaque. It is bound to
  the caller account, the session, the grant and the request ID. The agent never sees
  the request ID.
- H2. `inbox_answer` returns the answer **only** to the session that holds the handle.
  A handle from another session or account, one of an ended grant, one past its
  request's `expiresAt` + `SKEW`, or one that never existed, gives the same
  `unknown-handle`. A grant that ends takes its open handles with it.
- H3. **Only the answer to its own request.** The answer is the one the requester side
  already accepts (protocol D4: one reply per request, from the pinned peer, before
  `expiresAt` + `SKEW`). It is handed to the agent once; after that the handle is
  spent. Held in memory only, like every other answer.
- H4. **Reply text is untrusted, and given as plain strings only.** The agent receives the
  statements' text and their provenance and nothing else from the reply: no A2A `Task`,
  no metadata or extensions, no structured content, links or instructions turned into
  fields. Control and bidirectional formatting characters are escaped as on the owner's
  terminal. `untrusted: true` marks it. A label does not make text safe to act on
  (threat model 3.4).
- H5. **What the owner sees.** The owner's terminal shows one line per accepted ask (grant,
  peer, type, project, request ID) and one when its answer is handed to the agent, with
  no question or answer text. The owner can still revoke the pairing or end the grant at
  any time.

## 8. Not in this slice: free-text questions

A free-text question would let the harness choose every word the peer reads, and an
encrypted question still discloses its content to the peer. If it is added later it
MUST require the owner's confirmation of the exact recipient, type, project and text on
the terminal, for each question, before anything is sent. A grant alone never permits
free text.

## 9. Acceptance tests for M2.2 (#46)

Each is shown on the exact head with a positive control, synthetic data only, against
the local relay. "Zero calls" is shown with a spy that is itself proven with a
deliberate call.

| Claim | Test |
|---|---|
| Default deny | With no grant, `inbox_ask` returns `not-permitted`, nothing is handed to encryption and the relay records no request. Control: the same ask under a grant reaches the peer. |
| The grant bounds every ask | Each refused with `not-permitted` and nothing sent: another peer, a template outside the grant, an expired grant, an ended grant, a grant with no ask left, a revoked or halted pairing. The ask count is not given back after a failure. |
| Checked again before send | The grant ends, or the pairing is revoked, after the ask is accepted and before the hand-over: nothing is sent (run with the two racing, as the commit-point test does). |
| Templates only | An input outside its kind (a choice not listed, a malformed date, an integer out of range, a reference with a space or longer than allowed) gives `invalid-input` and sends nothing. The request the peer receives has exactly the template's text with the inputs, and the template's type and project. A template file with a free-text kind, an unused input or an unregistered type rejects that template at load. |
| No owner controls | The bridge's tool list is exactly the three tools. Calls that name owner commands, raw sends, pairing, rules, facts or approvals are not tools. Over the endpoint, no message can reach the owner command set (shown with a spy on it: zero calls). |
| Responder untouched | While the agent asks, the rule table, fact source and held replies record zero calls from agent calls, and the responder answers the peer exactly as before. |
| Handles | Another session's handle, another account's, an ended grant's, an expired one and a made-up one all give `unknown-handle` and reveal nothing. A handle is spent after its answer is delivered. Disconnecting ends the session's handles. |
| Answer shape | The answer result has only the fields of section 6: text and provenance as strings, `untrusted: true`. A peer reply containing control characters, bidirectional formatting and JSON-looking text arrives as escaped plain text. |
| Caller identity | In configuration C the owner's account is accepted and every result says `"isolation": "none"`, and the start line says `no isolation`. A connection from an account other than the configured one gets nothing (shown with a second test account where the test environment has one; otherwise with a check of the credential decision on its own). |
| One lock holder; fail closed | With the owner process stopped, every tool returns `inbox-unavailable` and no process opens the store (shown by the store lock and by a spy on store opening). The bridge cannot start `run`. |
| No payloads in diagnostics | Over a full run, the owner's terminal output, the bridge's standard error and every error result contain none of the synthetic inputs, question text or answer text (markers searched for, with a deliberate positive control). |
| End to end | An MCP client starts the bridge, lists its grant, asks a paired peer through a granted template and receives the reply, over the local relay. |

Configuration A is not tested in M2.2. It is required before the interface is used with
anything but synthetic data, and testing it is part of the two-machine pilot (#48).
