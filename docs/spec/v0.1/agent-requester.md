# Agent Inbox 0.1: the agent requester interface

Version: **0.1 (draft)**. Status: contract for milestone 2 (issue #45). Implemented
for synthetic data in configuration C only by #46 (`run --agent-endpoint`,
`agent-inbox bridge`; see [the command](../../cli.md)); configuration A is not
implemented (#48). Companion to the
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
  - The owner process reads each connecting peer's UID from the kernel (`SO_PEERCRED`
    on Linux, `getpeereid` on macOS)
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
| `project` | The project the question is about: 1 to 128 bytes (protocol 5.1). |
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
- T4. **Limits.** A rendered question must stay within protocol 5.1 (4000 characters).
  A template whose `text`, with every placeholder counted as 64 characters (the longest
  any input kind allows), could be longer is rejected at load, as in T2.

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
  ask waits in the owner process's memory for its take (G5). The request's `expiresAt`
  is the earlier of its `createdAt` plus the template's `validMinutes` and the
  grant's `expiresAt`, so that no request asked under a grant outlives it.
- G4. A grant does not change the responder in any way, and does not let the agent see
  or change rules, facts, pairings or held replies.
- G5. **The take.** The cutoff for an ask is the **take**: the moment the owner loop
  takes the authorized request for encryption. Takes are made one at a time by the owner
  loop, in order with everything else the loop observes. Immediately before a take, on a
  fresh clock reading, the loop checks again that the grant has not ended or expired,
  that the pairing is active, that the asking session is live and that the request's
  `expiresAt` is still ahead. If any check fails, or if the loop has observed a grant
  end, revocation, halt or session end before the take, the ask is dropped and nothing
  is encrypted. A grant end or disconnect observed after the take does not undo it.
- G6. **After the take.** The request is encrypted and stored as undelivered ciphertext
  (protocol G10b), and only once it is stored durably may it be dispatched. A taken ask
  is **never taken again**: not after a failure, not after a restart, and no new durable
  record is made to prevent it (a taken ask exists only in the running process). Dispatch
  never begins for a request that has no stored ciphertext. Two cases differ:
  - **The running process observes the failure** (encryption or the store write fails):
    the inbox makes no promise that encryption did not happen. Nothing is resubmitted,
    and the owner is told on the terminal that the outcome is not known, as for a reply
    under G10a. If the handle's grant and session are still live, the handle's final
    status is `uncertain`, returned once; otherwise H2a applies.
  - **The process stops** between the take and durable storage: nothing is promised
    after that. No notice is given at the next start, and no handle status exists: the
    bridge gets `inbox-unavailable` while the endpoint is gone (AR5), and after it
    reconnects the old handle gives `unknown-handle` (AR6). Nothing is retried or
    reconstructed. What was or was not stored is then whatever G10b finds at start.
- G7. **What ends what.**
  - **Before the take**, a grant end (by the owner, or by revocation or halt of the
    pairing), grant expiry, the end of the asking session and the exit of the owner
    process all drop the ask: nothing is encrypted, nothing is sent, the use stays
    counted, and nothing about it survives the process.
  - **After the take**, stored ciphertext follows G10b unchanged:
    - **The owner ends the grant early, the session ends, or the owner process exits:**
      the ciphertext is not recalled. It may still be dispatched until the request's
      `expiresAt`, also by a later `run` after a restart. Ending the grant, disconnecting
      and exiting stop new takes, **not delivery of a request already stored.** When the
      owner ends a grant, the owner process says exactly how many of its questions are
      already encrypted and still queued for delivery, the latest time until which any
      of them can still be delivered (the latest `expiresAt` among them, never later
      than the grant's own end, G3), and that revoking the pairing stops them: "Grant
      ended. 2 questions asked under it are already encrypted and queued for
      pairing-0001 and may still be delivered until 2030-02-12T18:00:00Z; revoke
      pairing-0001 to stop them." With none queued, it says so ("No question asked
      under it is waiting for delivery"). The message is truthful about takes still in
      progress: ending a grant is served by the same owner loop that makes takes, so the
      loop first settles every take under that grant (its ciphertext stored, or its
      failure observed) and only then counts and reports. A take whose storage failed
      is reported separately ("1 question's outcome is not known: it may or may not
      have been encrypted, and it will not be sent again by this inbox"), and is never
      counted as "none waiting".
    - **The grant expires naturally:** every request asked under it is then due,
      because its `expiresAt` is at most the grant's (G3). Under G10b no dispatch of it
      is begun or retried, and it is deleted: by the running agent at that time, and by
      a starting agent before it asks the relay anything. A delivery already in flight
      is governed by G10b: it may have reached the relay, and cannot be recalled.
    - **The pairing is revoked or halted:** the ciphertext is deleted at once (G10b).
  - **The handle ends with its grant or session either way, and never revives**: not by
    reconnection, not after a restart, not for an answer that arrives later.
  - **A late answer.** The requester side keeps its outstanding requests in memory
    only. In the same owner process, an answer to a request whose handle has ended is
    discarded, and the owner's terminal shows one line with the request ID and no text.
    After a restart nothing about earlier asks is known: an answer to one is an
    unmatched reply and is dropped unseen, as today, with no notice. No requester
    identity or handle is stored to make a notice possible.
  This reuses G10b's existing retention unchanged: no new data about agent asks is
  stored.

## 6. Tools

The agent API is exactly these three tools. Each result carries
`"isolation": "isolated" | "none"` (configuration A or C) and, on success, only the
fields listed. Their input and result schemas are published as data in
[schemas/agent-tools.json](schemas/agent-tools.json), in the form of an MCP `tools/list`
result. That file is the bridge's own `tools/list`, each tool's `outputSchema` included,
and the results the bridge gives conform to it (a test checks every one); the examples in
[examples/agent-tools.json](examples/agent-tools.json) conform to it.

| Tool | Input | Result |
|---|---|---|
| `inbox_grants` | none | The caller's live grants: `grant`, `peer`, `type`, `project`, `purpose`, `templates` (each with `id`, `text` and `inputs` as in `templates.json`), `asksLeft`, `expiresAt`. |
| `inbox_ask` | `grant`, `template`, `inputs` (an object: input name to value) | `handle`, `expiresAt` (the request's). |
| `inbox_answer` | `handle` | `status`: `pending`, `answered`, `no-facts`, `refused`, `expired` or `uncertain`. With `answered`: `statements` (each `text` and `provenance` with `source`, `project`, `recordedAt`) and `untrusted: true`. |

Errors are codes without payload: `inbox-unavailable`, `invalid-call` (the call's
arguments do not fit the tool: a missing, extra or wrongly typed argument; nothing of
them is repeated), `not-permitted` (no such grant for this caller, ended, expired, no ask
left, pairing not active, template not in the grant), `invalid-input`, `too-many-open`
(the owner's existing limit of open questions), `unknown-handle`, and `result-too-large`
(any tool: the result would be longer than 1 MiB, the most the bridge reads; it is not
sent, nothing of it is left out silently, and the session stays open; for `inbox_grants`
this means the grants and their templates are too many or too long: ask the owner to end
some grants or shorten their templates). Only an
`invalid-input` result, from `inbox_ask`, may carry `input`. `invalid-input` names the input only when the name is
one the template declares, and never repeats a value; a missing, extra or unknown input
name gives `invalid-input` with no name, so nothing the caller made up is echoed.

- AR7. **What the agent side never gets.** No tool, error or result gives the harness:
  the owner's command set or terminal; a raw send of any envelope; a shell or file
  access; pairing, pins, invites or revocation; any change to rules, facts or
  templates; any listing of requests, facts, rules, pairings or held replies beyond its
  own grants; any search or export; approval or refusal of anything.
- AR8. **No payloads in diagnostics.** Template inputs, question text and answer text
  never appear in an error, a log line, a line on the owner's terminal or the bridge's
  output other than the tool result itself. This is about the asking side's
  diagnostics. On the answering side, an incoming question is shown to that owner
  only on an explicit `show` of a held reply, as untrusted data (protocol A1). That
  is the owner reviewing a reply, not a diagnostic. Nothing else on either side
  carries the question.

## 7. Handles and answers

- H1. `inbox_ask` returns a **handle**: random, at least 128 bits, opaque. It is bound to
  the caller account, the session, the grant and the request ID. The agent never sees
  the request ID.
- H2. **A handle is live** from the ask until it is spent, its grant ends (G7) or its
  session ends (AR6). `inbox_answer` on a live handle of the caller's own session
  returns `pending`, or, exactly once, the final status, after which the handle is
  spent:
  - `answered`, `no-facts` or `refused`: the reply the requester side accepted
    (protocol D4: one reply per request, from the pinned peer);
  - `expired`: the request's `expiresAt` passed with no reply accepted, or the ask was
    dropped before the take because that deadline came first (G5);
  - `uncertain`: the take happened, but the request's storage was not confirmed (G6).
    It may or may not reach the peer, and it will not be sent again.
- H2a. **Precedence.** A handle whose grant or session has ended gives `unknown-handle`
  whatever else is true of its request, also when the request's deadline passed at the
  same moment. So a request whose `expiresAt` was cut to the grant's end (G3) never
  shows `expired`; `expired` is seen only when the template's validity ends while the
  grant and session are still live. Every other call also gives the same
  `unknown-handle`, revealing nothing: a spent handle, a handle of another session or
  account, and one that never existed.
- H2b. **Answer cutoff.** For agent asks, an answer is accepted only while `now` is
  before the request's `expiresAt`, as the current requester code does (no `SKEW`
  window after it). #46 implements and tests this cutoff; it is not inherited from
  protocol R3's wording.
- H3. **Checked again at hand-off.** Immediately before an answer is handed to the agent,
  the owner loop checks again that the handle is live, that it belongs to this caller
  UID and session, and that its grant has not ended. If any check fails, the answer is
  discarded as in G7 and the call gives `unknown-handle`. Answers are held in memory
  only, like every other answer, until handed off or discarded.
- H4. **Reply text is untrusted, and given as plain strings only.** The agent receives the
  statements' text and their provenance and nothing else from the reply: no A2A `Task`,
  no metadata or extensions, no structured content, links or instructions turned into
  fields. Control and bidirectional formatting characters are escaped as on the owner's
  terminal. `untrusted: true` marks it. A label does not make text safe to act on
  (threat model 3.4).
- H4a. **Limits.** An answer reaches the agent only within protocol 5.1: at most 16
  statements, at most 4000 characters of statement text in all, each with one
  provenance entry (a `source` of at most 128 characters, a `project` of at most 128
  bytes, and a wire time). A reply that is not within them is dropped when it arrives
  and is never an answer.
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
| Before the take | After an ask is accepted and before its take, each of these drops it with nothing encrypted or sent and the use still counted: the grant ends, the grant expires, the request's deadline passes, the pairing is revoked, the session ends, the owner process exits (then a restart: nothing about the ask exists and nothing is sent). Each is run on both sides of the take, racing it, as the commit-point test does: observed before the take, nothing is encrypted (spy on the library's encryption: zero calls); observed after, the take stands. |
| After the take | (a) **Early end:** the owner ends the grant, or the session ends, after the take: the stored request is still delivered when the relay accepts events, before its `expiresAt`, also after a restart with the relay unreachable at first; the owner's message on ending the grant gives the exact number of queued questions, the latest `expiresAt` among them and the revoke instruction (also with none queued). The grant is ended while a take under it has its store write still pending: the message comes only after that write is settled, counts it if it was stored, and reports it separately if it failed; it never says none is waiting while one could still be dispatched. (b) **Natural expiry:** the grant expires with a taken request still undelivered: no dispatch is begun or retried, and the entry is deleted by the running agent, and by a starting agent before its first relay call (read from the store). (c) **Revocation** deletes it at once. (d) **Observed failure, live process:** the encryption or store write fails: the owner is told the outcome is not known, the handle gives `uncertain` once while grant and session are live (and `unknown-handle` if either has ended), nothing is resubmitted, and no dispatch begins (relay records nothing). (d') **Process stopped between take and storage:** while it is down the bridge gets `inbox-unavailable`; after a restart and reconnect the old handle gives `unknown-handle`, no notice is given, nothing is retried or reconstructed, and no dispatch begins unless G10b finds stored ciphertext. In every case dispatch never begins without stored ciphertext. (e) **Late answer:** in the same process, an answer after the handle ended is discarded with an ids-only owner line; after a restart, it is dropped unseen with no line. No new durable record of the ask, its handle or its requester exists (the store holds only the G10b ciphertext entry, if one was stored). No handle, old or new, returns it. |
| Templates only | An input outside its kind (a choice not listed, a malformed date, an integer out of range, a reference with a space or longer than allowed) gives `invalid-input` and sends nothing. The request the peer receives has exactly the template's text with the inputs, and the template's type and project. A template file with a free-text kind, an unused input or an unregistered type rejects that template at load. |
| No owner controls | The bridge's tool list is exactly the three tools. Calls that name owner commands, raw sends, pairing, rules, facts or approvals are not tools. Over the endpoint, no message can reach the owner command set (shown with a spy on it: zero calls). |
| Responder untouched | While the agent asks, the rule table, fact source and held replies record zero calls from agent calls, and the responder answers the peer exactly as before. |
| Handles | Another session's handle, another account's, an ended grant's, a spent one and a made-up one all give `unknown-handle`, with identical results. With a template valid for less than the grant: the request passes its `expiresAt` unanswered while grant and session are live, the handle gives `expired` once and then `unknown-handle`. With the request cut to the grant's end: at that moment the handle gives `unknown-handle`, never `expired`. An answer arriving at or after the request's `expiresAt` is not accepted (H2b). A reconnection is a new session without the old handles. An answer that arrives while the grant is ending is not handed off (the hand-off check of H3, racing it). |
| Answer shape | The answer result has only the fields of section 6: text and provenance as strings, `untrusted: true`. A peer reply containing control characters, bidirectional formatting and JSON-looking text arrives as escaped plain text. |
| Endpoint identity | In configuration C: the owner's account is accepted, every result says `"isolation": "none"` and the start line says `no isolation`. The bridge sends no call and accepts no result when the process it reached does not have the expected owner UID (shown with a stand-in endpoint and a configured UID that differs, and the credential decisions of both sides tested on their own); the owner process refuses to serve an endpoint whose directory or a parent is writable by others, is a link, or is not the owner's. A broken connection ends the session; the reconnection is verified again. Distinct accounts are not claimed here (configuration A is #48). |
| One lock holder; fail closed | With the owner process stopped, every tool returns `inbox-unavailable` and no process opens the store (shown by the store lock and by a spy on store opening). The bridge cannot start `run`. |
| No payloads in diagnostics | Over a full run, the owner's terminal output, the bridge's standard error and every error result contain none of the synthetic inputs, question text or answer text, and none of a marker placed in an extra, unknown input name and value and in an extra field of a peer reply (markers searched for, with a deliberate positive control). `invalid-input` names only inputs the template declares. On the answering side, a needs-approval reply to such a question shows the question only in the lines of `show`, as untrusted data (protocol A1). The question appears there (positive control) and in no other line, listing, alert or error. |
| End to end | An MCP client starts the bridge, lists its grant, asks a paired peer through a granted template and receives the reply, over the local relay. |

Configuration A is not tested in M2.2. It is required before the interface is used with
anything but synthetic data, and testing it is part of the two-machine pilot (#48).
