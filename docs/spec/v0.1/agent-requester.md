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
| **A. Isolated** | The harness and its bridge run as a **separate Unix account** that is not the owner's. The owner's store directory stays private to the owner (protocol storedir checks). The endpoint accepts only that account (AR3), and the bridge checks that it reached the owner's (AR3). | The harness cannot reach the owner's store, keys, rules, facts, held replies or terminal, except through the tools of section 6. This is the **only** configuration in which the interface may be described as protecting the owner's private work. |
| B. Sandboxed, same account | The harness runs under the owner's account inside a namespace sandbox that hides the owner's files and terminal. | **Not claimed.** A process under the same account keeps ways to reach the owner process that a sandbox must close one by one (signals, `ptrace` and `/proc` where permitted, the terminal, shared temporary directories). No test here establishes that a given sandbox closes all of them. Recorded as weaker; nothing in the docs may rely on it. |
| C. None | The harness runs under the owner's account with no sandbox. | **No isolation.** Allowed only with synthetic data (M2.2). The owner process prints `no isolation: the agent runs as you and can read everything you can` at start, and every tool result carries `"isolation": "none"`. |

Configuration A is a **deployment precondition**, not something inferred from a
configuration label. It requires all of these, and the inbox does not establish them
by itself:

- The harness account is a different UID from the owner's and is a member of no
  privileged group (for example `sudo`, `wheel`, `adm`, `disk`, `docker`), and of no
  group that can read or write the owner's files.
- It has no shared access to the owner's files, secrets or terminal: no shared
  directory, no readable copy of the store or its passphrase, no access to the owner's
  terminal devices or terminal-multiplexer sockets.
- The endpoint directory lets that account through and no other (AR2).

Creating the separate account is an owner action on a real machine. The inbox does not
create accounts or change permissions. Before isolation is claimed, the two-machine
pilot (#48) MUST show, with actual distinct accounts and a positive control for each:
both identity directions of AR3, and that the harness account is denied the
owner's store directory, the owner's other files and the owner's terminal.

## 4. Endpoint and bridge

- AR1. **One owner loop.** The endpoint exists only while the owner process runs. Agent
  calls are handed to the same loop that serves the owner's commands, as their own
  command type, one at a time. They are never translated into the owner's command set.
  There is one store-lock holder: the owner process.
- AR2. **The endpoint's place.** The endpoint is a Unix domain socket at a pathname
  configured on both sides (owner process and bridge), never discovered or taken from
  the harness. It lies in a directory that the owner process creates, that the owner
  owns, and that nobody else can write, rename or replace; every directory above it
  satisfies the same checks as the store directory's parents. Traversal of the
  directory and connection to the socket are allowed to the configured harness account
  only (in A: a group whose only member is that account, or an access-control entry
  naming it; in C: the directory is private to the owner, mode 700). The owner process
  refuses to serve the endpoint if any of this does not hold, and removes the socket
  when it exits.
- AR3. **Both identities are checked, by the kernel's account of each side.**
  - The owner process reads each connecting peer's UID from the kernel (`SO_PEERCRED`)
    and accepts only the configured harness UID: in A that UID and no other, not even
    the owner's own; in C the owner's own. A rejected connection gets no tool and no
    information.
  - The bridge reads the UID of the process it connected to the same way and compares
    it with a separately configured **expected owner UID**. If they differ, it closes
    the connection without sending any call and without accepting any result, and
    every tool returns `inbox-unavailable`.
  - In C both UIDs are the owner's, so the bridge's check shows only that it reached a
    process of the owner's account, not that this is the inbox. That is part of what
    `no isolation` means.
- AR4. **Credentialless bridge.** The bridge holds no secret, token, store path or
  passphrase, and none is passed to it. It never opens the store or any owner file. Its
  identity is what the kernel reports for its connection.
- AR5. **Fail closed.** If the endpoint is absent, fails AR3, or the owner process
  exits, every tool returns `inbox-unavailable`. The bridge does not retry by opening
  anything itself, and does not start an owner process.
- AR6. **Session.** A bridge holds one persistent, verified connection for its session;
  that connection is the session. If it breaks, the session has ended: a reconnection
  is verified again (AR3) and is a new session, which holds none of the old session's
  handles. Handles (section 7) are bound to the caller UID **and** the session.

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
| `validMinutes` | The request's validity, 1 to 10080 (seven days, R3), cut short to the grant's end (G3). |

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
  with the inputs filled in. The owner chooses what a template discloses. An input's
  grammar limits its **format**, not its meaning: a `reference` or `integer` can still
  carry a value the owner considers sensitive (an invoice number, an amount). A template
  and a grant **do not guarantee** that nothing sensitive is disclosed; they bound what
  can be said, to whom, how often and until when.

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

- G1. **Only the owner creates a grant**, with a command inside `run` that creates it only
  on confirmation. Before confirming, the owner is shown every field and, for each
  template: its text as the peer will read it with the placeholders marked, each
  input's permitted choices, range or grammar, and the statement that **every input
  value the agent chooses is sent to the peer**. The owner can list grants with their
  remaining asks, and end one at once.
- G2. **Grants live only in the owner process.** They are never written to disk. They
  end at `expiresAt`, when the owner ends them, when their pairing is revoked or halted,
  and when the owner process exits. A new `run` starts with none.
- G3. **Accepted.** An ask is accepted only if, at that moment, the grant exists, belongs
  to the caller, has not expired or ended, has an ask left, its pairing is active, the
  caller's session is live, and the template is one of the grant's. The ask is counted
  when it is accepted and is not given back if the question fails later. An accepted
  ask waits in the owner process's memory to be committed. The request's `expiresAt`
  is the earlier of its `createdAt` plus the template's `validMinutes` and the
  grant's `expiresAt`, so that no request asked under a grant outlives it.
- G4. A grant does not change the responder in any way, and does not let the agent see
  or change rules, facts, pairings or held replies.
- G5. **The commit boundary.** An ask is **committed** when the owner loop hands the
  request to the encryption library and the resulting ciphertext is stored as
  undelivered ciphertext (protocol G10b). Commits are made one at a time by the owner
  loop. Immediately before each commit, the owner loop checks again that the grant has
  not ended or expired, that the pairing is active, and that the asking session is still
  live; if any of these fails, the ask is dropped and nothing is encrypted.
- G6. **What ends what.** Grant end (by the owner, or by revocation or halt of its
  pairing), grant expiry, the end of the asking session and the exit of the owner
  process:
  - **before the commit** drop the ask: nothing is encrypted, nothing is sent, the use
    stays counted, and nothing about it survives the process.
  - **after the commit** do not recall it. The committed request is undelivered
    ciphertext under protocol G10b, like any request the owner asked: it is delivered,
    also by a later `run` after a restart, until the request's `expiresAt`, when it is
    deleted; revocation or halt of the pairing deletes it at once. Ending the grant,
    its expiry, disconnecting and exiting stop new commits; **they do not stop delivery
    of a request already committed.** When the owner ends a grant, the owner process
    says exactly how many of its questions are already encrypted and still queued for
    delivery, the latest time until which any of them can still be delivered (the
    latest `expiresAt` among them, never later than the grant's own end, G3), and that
    revoking the pairing stops them: "Grant ended. 2 questions asked under it are
    already encrypted and queued for pairing-0001 and may still be delivered until
    2030-02-12T18:00:00Z; revoke pairing-0001 to stop them." With none queued, it says
    so ("No question asked under it is waiting for delivery").
  - The handle ends with its grant or session either way, and **never revives**: not by
    reconnection, not after a restart, not for an answer that arrives later. An answer
    to a request whose handle has ended is accepted by the requester side as usual
    (protocol D4), handed to nobody and discarded; the owner's terminal shows one line
    with the request ID and no text.
  This reuses G10b's existing retention unchanged: no new data about agent asks is
  stored.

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
grant), `invalid-input`, `too-many-open` (the owner's existing limit of open
questions), and `unknown-handle`. `invalid-input` names the input only when the name is
one the template declares, and never repeats a value; a missing, extra or unknown input
name gives `invalid-input` with no name, so nothing the caller made up is echoed.

- AR7. **What the agent side never gets.** No tool, error or result gives the harness:
  the owner's command set or terminal; a raw send of any envelope; a shell or file
  access; pairing, pins, invites or revocation; any change to rules, facts or
  templates; any listing of requests, facts, rules, pairings or held replies beyond its
  own grants; any search or export; approval or refusal of anything.
- AR8. **No payloads in diagnostics.** Template inputs, question text and answer text
  never appear in an error, a log line, a line on the owner's terminal or the bridge's
  output other than the tool result itself.

## 7. Handles and answers

- H1. `inbox_ask` returns a **handle**: random, at least 128 bits, opaque. It is bound to
  the caller account, the session, the grant and the request ID. The agent never sees
  the request ID.
- H2. **A handle is live** from the ask until it is spent, its grant ends (G6) or its
  session ends (AR6). `inbox_answer` on a live handle of the caller's own session
  returns `pending`, or, exactly once, the final status, after which the handle is
  spent:
  - `answered`, `no-facts` or `refused`: the reply the requester side accepted
    (protocol D4: one reply per request, from the pinned peer, before `expiresAt` +
    `SKEW`);
  - `expired`: `expiresAt` + `SKEW` of the request passed with no reply accepted, or
    the ask was dropped at the commit boundary because the request's deadline came
    first.
  Every other call gives the same `unknown-handle`, revealing nothing: a spent handle,
  a handle of another session or account, one whose grant or session has ended, and
  one that never existed. An ask dropped at the commit boundary for any other reason
  (G5) has ended its handle with the grant or session that caused it.
- H3. **Checked again at hand-off.** Immediately before an answer is handed to the agent,
  the owner loop checks again that the handle is live, that it belongs to this caller
  UID and session, and that its grant has not ended. If any check fails, the answer is
  discarded as in G6 and the call gives `unknown-handle`. Answers are held in memory
  only, like every other answer, until handed off or discarded.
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
| Commit boundary, before | After an ask is accepted and before it is committed, each of these drops it with nothing encrypted or sent and the use still counted: the grant ends, the grant expires, the pairing is revoked, the session ends, the owner process exits (then a restart: nothing about the ask exists and nothing is sent). Run with each racing the commit, as the commit-point test does. |
| Commit boundary, after | A committed request whose grant then ends, expires or whose session ends is still delivered when the relay accepts events, and the owner's message on ending the grant gives the exact number of queued questions, the latest `expiresAt` among them and the revoke instruction (also with none queued); the same after a restart with the relay unreachable at first. Revoking the pairing deletes it (read from the store). Its later answer is discarded with an ids-only owner line, and no handle, old or new, returns it. |
| Templates only | An input outside its kind (a choice not listed, a malformed date, an integer out of range, a reference with a space or longer than allowed) gives `invalid-input` and sends nothing. The request the peer receives has exactly the template's text with the inputs, and the template's type and project. A template file with a free-text kind, an unused input or an unregistered type rejects that template at load. |
| No owner controls | The bridge's tool list is exactly the three tools. Calls that name owner commands, raw sends, pairing, rules, facts or approvals are not tools. Over the endpoint, no message can reach the owner command set (shown with a spy on it: zero calls). |
| Responder untouched | While the agent asks, the rule table, fact source and held replies record zero calls from agent calls, and the responder answers the peer exactly as before. |
| Handles | Another session's handle, another account's, an ended grant's, a spent one and a made-up one all give `unknown-handle` with identical results. `expired` is returned once, for a live handle whose request passed `expiresAt` + `SKEW` unanswered, and the handle is then `unknown-handle`. A reconnection is a new session without the old handles. An answer that arrives while the grant is ending is not handed off (the hand-off check of H3, run racing). |
| Answer shape | The answer result has only the fields of section 6: text and provenance as strings, `untrusted: true`. A peer reply containing control characters, bidirectional formatting and JSON-looking text arrives as escaped plain text. |
| Endpoint identity | In configuration C: the owner's account is accepted, every result says `"isolation": "none"` and the start line says `no isolation`. The bridge sends no call and accepts no result when the process it reached does not have the expected owner UID (shown with a stand-in endpoint and a configured UID that differs, and the credential decisions of both sides tested on their own); the owner process refuses to serve an endpoint whose directory or a parent is writable by others, is a link, or is not the owner's. A broken connection ends the session; the reconnection is verified again. Distinct accounts are not claimed here (configuration A is #48). |
| One lock holder; fail closed | With the owner process stopped, every tool returns `inbox-unavailable` and no process opens the store (shown by the store lock and by a spy on store opening). The bridge cannot start `run`. |
| No payloads in diagnostics | Over a full run, the owner's terminal output, the bridge's standard error and every error result contain none of the synthetic inputs, question text or answer text, and none of a marker placed in an extra, unknown input name and value and in an extra field of a peer reply (markers searched for, with a deliberate positive control). `invalid-input` names only inputs the template declares. |
| End to end | An MCP client starts the bridge, lists its grant, asks a paired peer through a granted template and receives the reply, over the local relay. |

Configuration A is not tested in M2.2. It is required before the interface is used with
anything but synthetic data, and testing it is part of the two-machine pilot (#48).
